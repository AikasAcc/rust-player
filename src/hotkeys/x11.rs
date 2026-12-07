//! System-wide hotkeys on X11 with `XGrabKey` on the root window. A
//! background thread owns the X connection; the UI sends it the wanted
//! bindings and gets back the triggered actions and a status per binding, as
//! on Windows. Wayland does not let programs grab keys, so there `start`
//! explains how to bind the desktop's own shortcuts to MPRIS instead.

use super::{Action, Binding, Hotkey, Status};
use eframe::egui;
use std::{
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, Sender},
    },
    thread::JoinHandle,
    time::Duration,
};
use x11rb::{
    connection::Connection,
    errors::ReplyError,
    protocol::{
        ErrorKind, Event,
        xproto::{ConnectionExt as _, GrabMode, Keycode, ModMask, Window},
    },
    rust_connection::RustConnection,
};

const SHIFT: u16 = 1;
const LOCK: u16 = 2;
const CONTROL: u16 = 4;
const ALT: u16 = 8;
/// Num Lock on almost every layout.
const NUM_LOCK: u16 = 16;
/// Grabs are exact about modifiers, so each binding is also grabbed with
/// Caps Lock and Num Lock on.
const LOCK_VARIANTS: [u16; 4] = [0, LOCK, NUM_LOCK, LOCK | NUM_LOCK];

enum Command {
    Apply,
    Retry,
    Quit,
}

#[derive(Default)]
struct Shared {
    wanted: Vec<(Action, Hotkey)>,
    statuses: Vec<Status>,
}

pub struct GlobalHotkeys {
    commands: Sender<Command>,
    shared: Arc<Mutex<Shared>>,
    actions: Receiver<Action>,
    thread: Option<JoinHandle<()>>,
}

pub const WAYLAND_HINT: &str = "Wayland does not let programs grab keys. Bind keys to \"playerctl play-pause\", \"playerctl next\" and \"playerctl previous\" in your desktop's keyboard settings instead; Rust Player answers over MPRIS";

fn wayland_session() -> bool {
    std::env::var("XDG_SESSION_TYPE").is_ok_and(|kind| kind == "wayland")
        || std::env::var_os("WAYLAND_DISPLAY").is_some()
}

/// One grabbed binding: its key code and modifier mask.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Grab {
    keycode: Keycode,
    modifiers: u16,
}

struct Grabber {
    connection: RustConnection,
    root: Window,
    /// Key codes for each keysym, read once from the keyboard map.
    keymap: Vec<(u32, Keycode)>,
}

impl Grabber {
    fn connect() -> Result<Self, String> {
        let (connection, screen) =
            x11rb::connect(None).map_err(|error| format!("no X11 display ({error})"))?;
        let setup = connection.setup();
        let root = setup.roots[screen].root;
        let (first, last) = (setup.min_keycode, setup.max_keycode);
        let mapping = connection
            .get_keyboard_mapping(first, last - first + 1)
            .map_err(|error| error.to_string())?
            .reply()
            .map_err(|error| error.to_string())?;
        let per_code = usize::from(mapping.keysyms_per_keycode).max(1);
        let keymap = mapping
            .keysyms
            .chunks(per_code)
            .enumerate()
            .flat_map(|(index, symbols)| {
                let code = first + index as u8;
                symbols
                    .iter()
                    .filter(|symbol| **symbol != 0)
                    .map(move |symbol| (*symbol, code))
            })
            .collect();
        Ok(Self {
            connection,
            root,
            keymap,
        })
    }

    fn grab_for(&self, hotkey: &Hotkey) -> Result<Grab, Status> {
        let symbol = hotkey
            .egui_key()
            .and_then(keysym)
            .ok_or_else(|| Status::Failed("Unsupported key".into()))?;
        let keycode = self
            .keymap
            .iter()
            .find(|(candidate, _)| *candidate == symbol)
            .map(|(_, code)| *code)
            .ok_or_else(|| Status::Failed("The keyboard layout has no such key".into()))?;
        Ok(Grab {
            keycode,
            modifiers: modifiers(hotkey),
        })
    }

    fn grab(&self, grab: Grab) -> Status {
        for variant in LOCK_VARIANTS {
            let result = self
                .connection
                .grab_key(
                    false,
                    self.root,
                    ModMask::from(grab.modifiers | variant),
                    grab.keycode,
                    GrabMode::ASYNC,
                    GrabMode::ASYNC,
                )
                .map_err(ReplyError::from)
                .and_then(|cookie| cookie.check());
            match result {
                Ok(()) => {}
                Err(ReplyError::X11Error(error)) if error.error_kind == ErrorKind::Access => {
                    self.ungrab(grab);
                    return Status::Taken;
                }
                Err(error) => {
                    self.ungrab(grab);
                    return Status::Failed(error.to_string());
                }
            }
        }
        Status::Active
    }

    fn ungrab(&self, grab: Grab) {
        for variant in LOCK_VARIANTS {
            let _ = self.connection.ungrab_key(
                grab.keycode,
                self.root,
                ModMask::from(grab.modifiers | variant),
            );
        }
        let _ = self.connection.flush();
    }
}

fn modifiers(hotkey: &Hotkey) -> u16 {
    [
        (hotkey.ctrl, CONTROL),
        (hotkey.alt, ALT),
        (hotkey.shift, SHIFT),
    ]
    .into_iter()
    .filter(|(on, _)| *on)
    .fold(0, |mask, (_, bit)| mask | bit)
}

impl GlobalHotkeys {
    pub fn start(ctx: &egui::Context) -> Result<Self, String> {
        if wayland_session() {
            return Err(WAYLAND_HINT.into());
        }
        let grabber = Grabber::connect()?;
        let shared = Arc::new(Mutex::new(Shared::default()));
        let (action_tx, actions) = mpsc::channel();
        let (commands, command_rx) = mpsc::channel();
        let thread_shared = Arc::clone(&shared);
        let ctx = ctx.clone();
        let thread = std::thread::Builder::new()
            .name("global-hotkeys".into())
            .spawn(move || run(grabber, &command_rx, &thread_shared, &action_tx, &ctx))
            .map_err(|error| error.to_string())?;
        Ok(Self {
            commands,
            shared,
            actions,
            thread: Some(thread),
        })
    }

    pub fn apply(&self, bindings: &[Binding]) {
        if let Ok(mut shared) = self.shared.lock() {
            shared.wanted = bindings
                .iter()
                .filter(|binding| binding.hotkey.usable())
                .map(|binding| (binding.action, binding.hotkey.clone()))
                .collect();
            shared.statuses = vec![Status::Pending; shared.wanted.len()];
        }
        let _ = self.commands.send(Command::Apply);
    }

    pub fn any_taken(&self) -> bool {
        self.shared
            .lock()
            .is_ok_and(|shared| shared.statuses.contains(&Status::Taken))
    }

    pub fn retry_taken(&self) {
        let _ = self.commands.send(Command::Retry);
    }

    pub fn actions(&self) -> impl Iterator<Item = Action> + '_ {
        self.actions.try_iter()
    }

    pub fn status(&self, binding: &Binding) -> Option<Status> {
        let shared = self.shared.lock().ok()?;
        shared
            .wanted
            .iter()
            .position(|(action, hotkey)| *action == binding.action && *hotkey == binding.hotkey)
            .and_then(|index| shared.statuses.get(index).cloned())
    }
}

impl Drop for GlobalHotkeys {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Quit);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The hotkey thread: applies bindings and turns key presses into actions.
fn run(
    grabber: Grabber,
    commands: &Receiver<Command>,
    shared: &Mutex<Shared>,
    actions: &Sender<Action>,
    ctx: &egui::Context,
) {
    // (action, grab) for every binding that is currently grabbed.
    let mut active: Vec<(Action, Grab)> = Vec::new();
    // Holding a key makes X repeat press and release with the same time
    // stamp; such a press is skipped, like MOD_NOREPEAT on Windows.
    let mut released: Option<(Keycode, u32)> = None;
    let relevant = SHIFT | CONTROL | ALT;
    loop {
        let mut changed = false;
        loop {
            match commands.try_recv() {
                Ok(Command::Apply) => {
                    for (_, grab) in active.drain(..) {
                        grabber.ungrab(grab);
                    }
                    let Ok(mut shared) = shared.lock() else {
                        return;
                    };
                    let Shared { wanted, statuses } = &mut *shared;
                    *statuses = wanted
                        .iter()
                        .map(|(action, hotkey)| match grabber.grab_for(hotkey) {
                            Ok(grab) => {
                                let status = grabber.grab(grab);
                                if status == Status::Active {
                                    active.push((*action, grab));
                                }
                                status
                            }
                            Err(status) => status,
                        })
                        .collect();
                    changed = true;
                }
                Ok(Command::Retry) => {
                    let Ok(mut shared) = shared.lock() else {
                        return;
                    };
                    let Shared { wanted, statuses } = &mut *shared;
                    for (index, status) in statuses.iter_mut().enumerate() {
                        if *status == Status::Taken
                            && let Some((action, hotkey)) = wanted.get(index)
                            && let Ok(grab) = grabber.grab_for(hotkey)
                        {
                            *status = grabber.grab(grab);
                            if *status == Status::Active {
                                active.push((*action, grab));
                            }
                        }
                    }
                    changed = true;
                }
                Ok(Command::Quit) | Err(mpsc::TryRecvError::Disconnected) => {
                    for (_, grab) in active.drain(..) {
                        grabber.ungrab(grab);
                    }
                    return;
                }
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }
        if changed {
            ctx.request_repaint();
        }
        while let Ok(Some(event)) = grabber.connection.poll_for_event() {
            match event {
                Event::KeyRelease(event) => released = Some((event.detail, event.time)),
                Event::KeyPress(event) => {
                    if released == Some((event.detail, event.time)) {
                        continue;
                    }
                    let state = u16::from(event.state) & relevant;
                    let hit = active
                        .iter()
                        .find(|(_, grab)| grab.keycode == event.detail && grab.modifiers == state);
                    if let Some((action, _)) = hit
                        && actions.send(*action).is_ok()
                    {
                        ctx.request_repaint();
                    }
                }
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}

/// The X11 keysym of an egui key.
pub fn keysym(key: egui::Key) -> Option<u32> {
    use egui::Key;
    let name = key.name();
    if let [letter] = name.as_bytes()
        && letter.is_ascii_uppercase()
    {
        return Some(u32::from(letter.to_ascii_lowercase()));
    }
    if let [digit] = name.as_bytes()
        && digit.is_ascii_digit()
    {
        return Some(u32::from(*digit));
    }
    if let Some(number) = name.strip_prefix('F').and_then(|n| n.parse::<u32>().ok())
        && (1..=24).contains(&number)
    {
        return Some(0xFFBD + number);
    }
    Some(match key {
        Key::Space => 0x20,
        Key::PageUp => 0xFF55,
        Key::PageDown => 0xFF56,
        Key::End => 0xFF57,
        Key::Home => 0xFF50,
        Key::ArrowLeft => 0xFF51,
        Key::ArrowUp => 0xFF52,
        Key::ArrowRight => 0xFF53,
        Key::ArrowDown => 0xFF54,
        Key::Insert => 0xFF63,
        Key::Delete => 0xFFFF,
        Key::Enter => 0xFF0D,
        Key::Backspace => 0xFF08,
        Key::Semicolon => 0x3B,
        Key::Equals | Key::Plus => 0x3D,
        Key::Comma => 0x2C,
        Key::Minus => 0x2D,
        Key::Period => 0x2E,
        Key::Slash => 0x2F,
        Key::Backtick => 0x60,
        Key::OpenBracket => 0x5B,
        Key::Backslash => 0x5C,
        Key::CloseBracket => 0x5D,
        Key::Quote => 0x27,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Key, Modifiers};

    #[test]
    fn maps_keys_to_x11_keysyms() {
        assert_eq!(keysym(Key::A), Some(0x61));
        assert_eq!(keysym(Key::Num7), Some(0x37));
        assert_eq!(keysym(Key::F1), Some(0xFFBE));
        assert_eq!(keysym(Key::F12), Some(0xFFC9));
        assert_eq!(keysym(Key::ArrowRight), Some(0xFF53));
        assert_eq!(keysym(Key::Escape), None);
        // Every key a Windows hotkey can use also has a keysym.
        for key in Key::ALL {
            assert_eq!(
                keysym(*key).is_some(),
                super::super::virtual_key(*key).is_some(),
                "{key:?}"
            );
        }
    }

    #[test]
    fn modifier_masks_match_x11() {
        let hotkey = Hotkey::new(Modifiers::CTRL | Modifiers::ALT, Key::P);
        assert_eq!(modifiers(&hotkey), CONTROL | ALT);
        assert_eq!(modifiers(&Hotkey::new(Modifiers::NONE, Key::F9)), 0);
    }
}
