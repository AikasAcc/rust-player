//! CLAP plugins in the DSP chain. Every plugin runs in a host process of
//! its own: this program, started again with `--clap-host`. A plugin that
//! crashes or hangs takes only that process down, and the chain then plays
//! on without it.

mod child;
mod wire;

pub use child::child_main;

use base64::{Engine, engine::general_purpose::STANDARD};
use eframe::egui;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, OnceLock, Weak};
use std::thread;
use std::time::{Duration, Instant};

/// The largest block sent to a plugin at once, in frames.
const MAX_FRAMES: usize = 4096;
const OPEN_TIMEOUT: Duration = Duration::from_secs(30);
const ACTIVATE_TIMEOUT: Duration = Duration::from_secs(10);
/// A plugin that needs longer than this for one block counts as hung.
const PROCESS_TIMEOUT: Duration = Duration::from_secs(3);
const SCAN_TIMEOUT: Duration = Duration::from_secs(20);

/// One plugin in the chain, as saved in the settings.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Slot {
    /// Tells slots apart, also two of the same plugin.
    pub key: u64,
    pub path: PathBuf,
    pub id: String,
    pub name: String,
    pub enabled: bool,
    /// The plugin's own saved state: its parameters and settings.
    #[serde(serialize_with = "state_out", deserialize_with = "state_in")]
    pub state: Vec<u8>,
}

fn state_out<S: Serializer>(state: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&STANDARD.encode(state))
}

fn state_in<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
    let text = String::deserialize(deserializer)?;
    // A damaged state only costs the plugin's settings, not the library.
    Ok(STANDARD.decode(text).unwrap_or_default())
}

/// A plugin a `.clap` file offers.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Descriptor {
    pub id: String,
    pub name: String,
    pub vendor: String,
    pub effect: bool,
}

/// Lists the plugins in a `.clap` file. The file is loaded by a host process,
/// so a plugin that crashes while loading cannot take the player down.
pub fn scan(path: &Path) -> Result<Vec<Descriptor>, String> {
    let mut child = spawn("--clap-scan", Some(path))?;
    let mut stdout = child.stdout.take().ok_or("The plugin host has no output")?;
    let reader = thread::spawn(move || {
        let mut text = String::new();
        stdout.read_to_string(&mut text).map(|_| text)
    });
    let deadline = Instant::now() + SCAN_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("The plugin file did not finish loading.".into());
            }
        }
    }
    let text = reader.join().ok().and_then(Result::ok).unwrap_or_default();
    match serde_json::from_str::<Result<Vec<Descriptor>, String>>(&text) {
        Ok(result) => result,
        Err(_) => Err("The plugin crashed while loading.".into()),
    }
}

fn spawn(mode: &str, path: Option<&Path>) -> Result<Child, String> {
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let mut command = Command::new(exe);
    command.arg(mode);
    if let Some(path) = path {
        command.arg(path);
    }
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("The plugin host could not start: {error}"))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Status {
    /// Not loaded yet. It loads when it is first used.
    #[default]
    Idle,
    Running {
        /// Frames the plugin delays the audio by.
        latency: u32,
        editor: bool,
    },
    Failed(String),
}

/// The plugin host processes, one per slot, shared by the settings UI and
/// the audio thread.
#[derive(Default)]
pub struct Rack {
    hosts: Mutex<Vec<Arc<Host>>>,
    notices: Mutex<Vec<String>>,
    repaint: OnceLock<egui::Context>,
}

static RACK: LazyLock<Rack> = LazyLock::new(Rack::default);

pub fn rack() -> &'static Rack {
    &RACK
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Rack {
    pub fn set_context(&self, ctx: &egui::Context) {
        let _ = self.repaint.set(ctx.clone());
    }

    fn repaint(&self) {
        if let Some(ctx) = self.repaint.get() {
            ctx.request_repaint();
        }
    }

    fn notice(&self, text: String) {
        lock(&self.notices).push(text);
        self.repaint();
    }

    pub fn take_notices(&self) -> Vec<String> {
        std::mem::take(&mut *lock(&self.notices))
    }

    /// The host of a slot, started on first use.
    pub fn host(&self, slot: &Slot) -> Arc<Host> {
        let mut hosts = lock(&self.hosts);
        if let Some(host) = hosts.iter().find(|host| host.key == slot.key) {
            return Arc::clone(host);
        }
        let host = Arc::new(Host::new(slot));
        hosts.push(Arc::clone(&host));
        host
    }

    /// The hosts of the enabled slots, in chain order.
    pub fn enabled(&self, slots: &[Slot]) -> Vec<Arc<Host>> {
        slots
            .iter()
            .filter(|slot| slot.enabled)
            .map(|slot| self.host(slot))
            .collect()
    }

    pub fn status(&self, key: u64) -> Status {
        lock(&self.hosts)
            .iter()
            .find(|host| host.key == key)
            .map(|host| lock(&host.status).clone())
            .unwrap_or_default()
    }

    /// Ends the hosts of removed slots, and of slots whose saved state was
    /// replaced, such as by loading a preset.
    pub fn retain(&self, slots: &[Slot]) {
        let removed: Vec<_> = {
            let mut hosts = lock(&self.hosts);
            let (keep, removed) = std::mem::take(&mut *hosts).into_iter().partition(|host| {
                slots.iter().any(|slot| {
                    slot.key == host.key
                        && slot.path == host.path
                        && slot.id == host.id
                        && *lock(&host.state) == slot.state
                })
            });
            *hosts = keep;
            removed
        };
        // Killing a host waits for a block in progress, so it happens
        // outside the rack's lock.
        if !removed.is_empty() {
            thread::spawn(move || removed.iter().for_each(|host| host.stop()));
        }
    }

    /// States the plugins saved since the last call, by slot key.
    pub fn take_states(&self) -> Vec<(u64, Vec<u8>)> {
        lock(&self.hosts)
            .iter()
            .filter(|host| host.state_changed.swap(false, Relaxed))
            .map(|host| (host.key, lock(&host.state).clone()))
            .collect()
    }
}

/// One plugin host process.
pub struct Host {
    key: u64,
    path: PathBuf,
    id: String,
    name: String,
    link: Mutex<Link>,
    status: Mutex<Status>,
    /// The latest state the plugin saved, restored when the host restarts.
    state: Mutex<Vec<u8>>,
    state_changed: AtomicBool,
}

#[derive(Default)]
struct Link {
    child: Option<Child>,
    input: Option<ChildStdin>,
    replies: Option<Receiver<(u8, Vec<u8>)>>,
    /// The sample rate and channel count the plugin is active with.
    config: Option<(u32, usize)>,
    /// The last request's buffer, reused for the next block.
    block: Vec<u8>,
}

impl Drop for Host {
    fn drop(&mut self) {
        if let Some(mut child) = lock(&self.link).child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Host {
    fn new(slot: &Slot) -> Self {
        Self {
            key: slot.key,
            path: slot.path.clone(),
            id: slot.id.clone(),
            name: slot.name.clone(),
            link: Mutex::default(),
            status: Mutex::default(),
            state: Mutex::new(slot.state.clone()),
            state_changed: AtomicBool::new(false),
        }
    }

    fn failed(&self) -> bool {
        matches!(*lock(&self.status), Status::Failed(_))
    }

    /// Lets a failed plugin load again on its next use.
    pub fn restart(&self) {
        let mut status = lock(&self.status);
        if matches!(*status, Status::Failed(_)) {
            *status = Status::Idle;
        }
    }

    fn stop(&self) {
        let mut link = lock(&self.link);
        if let Some(mut child) = link.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        *link = Link::default();
    }

    fn fail(&self, link: &mut Link, error: String) {
        // A crashed host may close its pipe a moment before Windows reports
        // its exit.
        let deadline = Instant::now() + Duration::from_millis(300);
        let crashed = link.child.as_mut().is_some_and(|child| {
            loop {
                match child.try_wait() {
                    Ok(Some(status)) => break !status.success(),
                    Ok(None) if Instant::now() < deadline => {
                        thread::sleep(Duration::from_millis(10))
                    }
                    _ => break false,
                }
            }
        });
        if let Some(mut child) = link.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        *link = Link::default();
        let error = if crashed {
            "The plugin crashed.".to_owned()
        } else {
            error
        };
        *lock(&self.status) = Status::Failed(error.clone());
        rack().notice(format!("{} was turned off: {error}", self.name));
    }

    fn start(self: &Arc<Self>, link: &mut Link) -> Result<(), String> {
        let mut child = spawn("--clap-host", None)?;
        let input = child.stdin.take();
        let mut output = child.stdout.take().ok_or("The plugin host has no output")?;
        let (sender, replies) = mpsc::channel();
        let host = Arc::downgrade(self);
        thread::Builder::new()
            .name("clap-replies".into())
            .spawn(move || listen(&host, &mut output, &sender))
            .map_err(|error| error.to_string())?;
        *link = Link {
            child: Some(child),
            input,
            replies: Some(replies),
            ..Link::default()
        };
        let state = lock(&self.state).clone();
        let path = self.path.to_string_lossy();
        let request = wire::Writer::default()
            .str(&path)
            .str(&self.id)
            .bytes(&state)
            .str(&self.name);
        let reply = request_reply(link, wire::OPEN, &request.0, wire::OPENED, OPEN_TIMEOUT)?;
        let editor = wire::Reader(&reply).u32().unwrap_or(0) != 0;
        *lock(&self.status) = Status::Running { latency: 0, editor };
        Ok(())
    }

    /// Loads the plugin if needed and makes it ready for this format. An
    /// already active plugin only forgets its past audio, as after a seek.
    pub fn prepare(self: &Arc<Self>, rate: u32, channels: usize) -> bool {
        let mut link = lock(&self.link);
        match self.prepare_locked(&mut link, rate, channels) {
            Ok(()) => true,
            Err(error) => {
                if !self.failed() {
                    self.fail(&mut link, error);
                }
                false
            }
        }
    }

    fn prepare_locked(
        self: &Arc<Self>,
        link: &mut Link,
        rate: u32,
        channels: usize,
    ) -> Result<(), String> {
        if let Status::Failed(error) = &*lock(&self.status) {
            return Err(error.clone());
        }
        if link.child.is_none() {
            self.start(link)?;
        }
        if link.config == Some((rate, channels)) {
            return send(link, wire::RESET, &[]);
        }
        let request = wire::Writer::default().u32(rate).u32(channels as u32);
        let reply = request_reply(
            link,
            wire::ACTIVATE,
            &request.0,
            wire::ACTIVATED,
            ACTIVATE_TIMEOUT,
        )?;
        link.config = Some((rate, channels));
        let latency = wire::Reader(&reply).u32().unwrap_or(0);
        if let Status::Running {
            latency: frames, ..
        } = &mut *lock(&self.status)
        {
            *frames = latency;
        }
        Ok(())
    }

    /// Runs interleaved samples through the plugin. A plugin that failed
    /// leaves them unchanged.
    pub fn process(self: &Arc<Self>, samples: &mut [f32], rate: u32, channels: usize) {
        if channels == 0 || self.failed() {
            return;
        }
        let mut link = lock(&self.link);
        if link.config != Some((rate, channels))
            && let Err(error) = self.prepare_locked(&mut link, rate, channels)
        {
            self.fail(&mut link, error);
            return;
        }
        for block in samples.chunks_mut(MAX_FRAMES * channels) {
            if let Err(error) = process_block(&mut link, block) {
                self.fail(&mut link, error);
                return;
            }
        }
    }

    /// Opens the plugin's editor, loading the plugin first if needed. Runs
    /// in the background, as loading can take a moment.
    pub fn edit(self: &Arc<Self>) {
        let host = Arc::clone(self);
        thread::spawn(move || {
            let mut link = lock(&host.link);
            if link.child.is_none() {
                if host.failed() {
                    return;
                }
                if let Err(error) = host.start(&mut link) {
                    host.fail(&mut link, error);
                    return;
                }
            }
            if let Some(child) = &link.child {
                allow_foreground(child.id());
            }
            if let Err(error) = send(&mut link, wire::EDIT, &[]) {
                host.fail(&mut link, error);
            }
        });
    }
}

fn process_block(link: &mut Link, block: &mut [f32]) -> Result<(), String> {
    let request = wire::Writer(std::mem::take(&mut link.block)).samples(block);
    let result = request_reply(
        link,
        wire::PROCESS,
        &request.0,
        wire::AUDIO,
        PROCESS_TIMEOUT,
    )
    .and_then(|reply| {
        wire::Reader(&reply)
            .samples(block)
            .then_some(())
            .ok_or_else(|| "The plugin returned a damaged block.".to_owned())
    });
    let mut buffer = request.0;
    buffer.clear();
    link.block = buffer;
    result
}

fn send(link: &mut Link, tag: u8, payload: &[u8]) -> Result<(), String> {
    let input = link
        .input
        .as_mut()
        .ok_or("The plugin host is not running.")?;
    wire::send(input, tag, payload).map_err(|_| "The plugin host stopped.".to_owned())
}

fn request_reply(
    link: &mut Link,
    tag: u8,
    payload: &[u8],
    expected: u8,
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    send(link, tag, payload)?;
    let replies = link
        .replies
        .as_ref()
        .ok_or("The plugin host is not running.")?;
    match replies.recv_timeout(timeout) {
        Ok((tag, reply)) if tag == expected => Ok(reply),
        Ok((wire::ERROR, reply)) => Err(String::from_utf8_lossy(&reply).into_owned()),
        Ok(_) => Err("The plugin host answered out of turn.".into()),
        Err(RecvTimeoutError::Timeout) => Err("The plugin stopped responding.".into()),
        Err(RecvTimeoutError::Disconnected) => Err("The plugin host stopped.".into()),
    }
}

/// Reads the host's messages. Saved states and notices are kept on the
/// host; replies go to the request waiting for them.
fn listen(host: &Weak<Host>, output: &mut impl Read, replies: &mpsc::Sender<(u8, Vec<u8>)>) {
    while let Ok((tag, payload)) = wire::receive(output) {
        match tag {
            wire::STATE => {
                let Some(host) = host.upgrade() else { return };
                *lock(&host.state) = payload;
                host.state_changed.store(true, Relaxed);
                rack().repaint();
            }
            wire::NOTICE => {
                let name = host
                    .upgrade()
                    .map(|host| host.name.clone())
                    .unwrap_or_default();
                rack().notice(format!("{name}: {}", String::from_utf8_lossy(&payload)));
            }
            wire::EDITOR_CLOSED => rack().repaint(),
            _ => {
                if replies.send((tag, payload)).is_err() {
                    return;
                }
            }
        }
    }
}

/// Lets the host process bring its editor window to the front.
fn allow_foreground(process: u32) {
    #[cfg(not(windows))]
    let _ = process;
    // SAFETY: plain Win32 call without pointers.
    #[cfg(windows)]
    let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(process) };
}

/// A `.clap` file and what reading it found.
type Scanned = (PathBuf, Result<Vec<Descriptor>, String>);

/// Reads a `.clap` file in the background for the settings UI.
#[derive(Default)]
pub struct Picker {
    pending: Option<Receiver<Scanned>>,
    pub found: Option<(PathBuf, Vec<Descriptor>)>,
    pub error: Option<String>,
}

impl Picker {
    pub fn scan(&mut self, path: PathBuf, ctx: &egui::Context) {
        let (sender, receiver) = mpsc::channel();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = scan(&path);
            let _ = sender.send((path, result));
            ctx.request_repaint();
        });
        self.pending = Some(receiver);
        self.found = None;
        self.error = None;
    }

    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub fn poll(&mut self) {
        let Some(pending) = &self.pending else { return };
        match pending.try_recv() {
            Ok((path, Ok(plugins))) if plugins.is_empty() => {
                self.error = Some(format!("{} holds no plugins.", path.display()));
                self.pending = None;
            }
            Ok((path, Ok(plugins))) => {
                self.found = Some((path, plugins));
                self.pending = None;
            }
            Ok((_, Err(error))) => {
                self.error = Some(error);
                self.pending = None;
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => self.pending = None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_states_round_trip_through_the_settings() {
        let slot = Slot {
            key: 7,
            path: PathBuf::from("Plugin.clap"),
            id: "com.example.plugin".into(),
            name: "Plugin".into(),
            enabled: true,
            state: vec![0, 1, 2, 255],
        };
        let text = serde_json::to_string(&slot).unwrap();
        assert!(text.contains("\"AAEC/w==\""));
        assert_eq!(serde_json::from_str::<Slot>(&text).unwrap(), slot);
        let damaged = text.replace("AAEC/w==", "not base64!");
        assert!(
            serde_json::from_str::<Slot>(&damaged)
                .unwrap()
                .state
                .is_empty()
        );
    }

    #[test]
    fn removed_or_replaced_slots_end_their_hosts() {
        let rack = Rack::default();
        let slot = Slot {
            key: 1,
            enabled: true,
            ..Slot::default()
        };
        let other = Slot {
            key: 2,
            ..slot.clone()
        };
        let first = rack.host(&slot);
        rack.host(&other);
        assert_eq!(rack.enabled(&[slot.clone(), other.clone()]).len(), 2);
        rack.retain(std::slice::from_ref(&slot));
        assert_eq!(lock(&rack.hosts).len(), 1);
        assert!(Arc::ptr_eq(&rack.host(&slot), &first));
        let loaded = Slot {
            state: vec![9],
            ..slot
        };
        rack.retain(std::slice::from_ref(&loaded));
        assert!(lock(&rack.hosts).is_empty());
    }
}
