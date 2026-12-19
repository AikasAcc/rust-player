//! System-wide hotkeys via `RegisterHotKey` on Windows and `XGrabKey` on
//! Linux (see `x11`). A background thread owns the
//! registrations and its message loop; the UI sends it the wanted bindings
//! and receives the triggered actions plus a per-binding status, so keys
//! already taken by another app show up as conflicts in Settings.

use crate::Player;
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::time::Duration;
#[cfg(windows)]
use std::{
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver},
    },
    thread::JoinHandle,
};
#[cfg(windows)]
use windows::Win32::{
    Foundation::{ERROR_HOTKEY_ALREADY_REGISTERED, LPARAM, WPARAM},
    System::Threading::GetCurrentThreadId,
    UI::{
        Input::KeyboardAndMouse::{
            HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey,
            UnregisterHotKey,
        },
        WindowsAndMessaging::{
            GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_APP, WM_HOTKEY,
            WM_QUIT,
        },
    },
};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub enum Action {
    PlayPause,
    Stop,
    Next,
    Previous,
    SeekForward,
    SeekBack,
    VolumeUp,
    VolumeDown,
    Mute,
    Favorite,
    Shuffle,
    ShowWindow,
    Lyrics,
    Activity,
}

impl Action {
    pub const ALL: [Action; 14] = [
        Action::PlayPause,
        Action::Stop,
        Action::Next,
        Action::Previous,
        Action::SeekForward,
        Action::SeekBack,
        Action::VolumeUp,
        Action::VolumeDown,
        Action::Mute,
        Action::Favorite,
        Action::Shuffle,
        Action::ShowWindow,
        Action::Lyrics,
        Action::Activity,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Action::PlayPause => "Play / Pause",
            Action::Stop => "Stop",
            Action::Next => "Next track",
            Action::Previous => "Previous track",
            Action::SeekForward => "Seek forward 5 s",
            Action::SeekBack => "Seek back 5 s",
            Action::VolumeUp => "Volume up",
            Action::VolumeDown => "Volume down",
            Action::Mute => "Mute",
            Action::Favorite => "Favorite current track",
            Action::Shuffle => "Shuffle on/off",
            Action::ShowWindow => "Show Rust Player",
            Action::Lyrics => "Toggle large lyrics",
            Action::Activity => "Toggle listening activity",
        }
    }
}

/// A key with modifiers. `key` is an egui key name such as `"F9"` or `"P"`,
/// so the saved settings stay readable.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct Hotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: String,
}

impl Hotkey {
    pub fn new(modifiers: egui::Modifiers, key: egui::Key) -> Self {
        Self {
            ctrl: modifiers.ctrl,
            alt: modifiers.alt,
            shift: modifiers.shift,
            key: key.name().to_owned(),
        }
    }

    pub fn egui_key(&self) -> Option<egui::Key> {
        egui::Key::from_name(&self.key)
    }

    pub fn modifiers(&self) -> egui::Modifiers {
        let mut modifiers = egui::Modifiers::NONE;
        modifiers.ctrl = self.ctrl;
        modifiers.command = self.ctrl;
        modifiers.alt = self.alt;
        modifiers.shift = self.shift;
        modifiers
    }

    fn has_modifier(&self) -> bool {
        self.ctrl || self.alt || self.shift
    }

    /// Without a modifier only keys nobody types into text fields are
    /// allowed, so a global hotkey never swallows ordinary typing.
    pub fn usable(&self) -> bool {
        let Some(key) = self.egui_key() else {
            return false;
        };
        virtual_key(key).is_some() && (self.has_modifier() || standalone(key))
    }

    pub fn text(&self) -> String {
        let mut text = String::new();
        for (on, name) in [
            (self.ctrl, "Ctrl+"),
            (self.alt, "Alt+"),
            (self.shift, "Shift+"),
        ] {
            if on {
                text.push_str(name);
            }
        }
        text.push_str(&self.key);
        text
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct Binding {
    pub action: Action,
    pub hotkey: Hotkey,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Pending,
    Active,
    /// Another program already registered this combination.
    Taken,
    Failed(String),
}

#[cfg(windows)]
#[derive(Default)]
struct Shared {
    wanted: Vec<(Action, Hotkey)>,
    statuses: Vec<Status>,
}

#[cfg(windows)]
const APPLY: u32 = WM_APP + 1;
/// Retries bindings another program held, which may have been released.
#[cfg(windows)]
const RETRY: u32 = WM_APP + 2;
pub const RETRY_EVERY: Duration = Duration::from_secs(5);

#[cfg(windows)]
pub struct GlobalHotkeys {
    thread_id: u32,
    shared: Arc<Mutex<Shared>>,
    actions: Receiver<Action>,
    thread: Option<JoinHandle<()>>,
}

#[cfg(windows)]
impl GlobalHotkeys {
    pub fn start(ctx: &egui::Context) -> Result<Self, String> {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let (action_tx, actions) = mpsc::channel();
        let (ready_tx, ready) = mpsc::channel();
        let thread_shared = Arc::clone(&shared);
        let ctx = ctx.clone();
        let thread = std::thread::Builder::new()
            .name("global-hotkeys".into())
            .spawn(move || {
                let mut message = MSG::default();
                // SAFETY: Creates this thread's message queue before the UI posts to it.
                unsafe {
                    let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
                }
                // SAFETY: Plain query of the calling thread's id.
                let _ = ready_tx.send(unsafe { GetCurrentThreadId() });
                let mut registered: Vec<Action> = Vec::new();
                // SAFETY: Standard message loop on the thread that owns the queue.
                while unsafe { GetMessageW(&mut message, None, 0, 0) }.as_bool() {
                    match message.message {
                        WM_HOTKEY => {
                            let index = message.wParam.0.wrapping_sub(1);
                            if let Some(&action) = registered.get(index)
                                && action_tx.send(action).is_ok()
                            {
                                ctx.request_repaint();
                            }
                        }
                        APPLY => {
                            unregister(registered.len());
                            let wanted = thread_shared
                                .lock()
                                .map(|shared| shared.wanted.clone())
                                .unwrap_or_default();
                            let statuses = wanted
                                .iter()
                                .enumerate()
                                .map(|(index, (_, hotkey))| register(index + 1, hotkey))
                                .collect();
                            registered = wanted.into_iter().map(|(action, _)| action).collect();
                            if let Ok(mut shared) = thread_shared.lock() {
                                shared.statuses = statuses;
                            }
                            ctx.request_repaint();
                        }
                        RETRY => {
                            if let Ok(mut shared) = thread_shared.lock() {
                                let Shared { wanted, statuses } = &mut *shared;
                                for (index, status) in statuses.iter_mut().enumerate() {
                                    if *status == Status::Taken
                                        && let Some((_, hotkey)) = wanted.get(index)
                                    {
                                        *status = register(index + 1, hotkey);
                                    }
                                }
                            }
                            ctx.request_repaint();
                        }
                        _ => {}
                    }
                }
                unregister(registered.len());
            })
            .map_err(|error| error.to_string())?;
        let thread_id = ready
            .recv_timeout(Duration::from_secs(2))
            .map_err(|_| "Hotkey thread did not start".to_owned())?;
        Ok(Self {
            thread_id,
            shared,
            actions,
            thread: Some(thread),
        })
    }

    /// Registers exactly these bindings, replacing the previous set.
    pub fn apply(&self, bindings: &[Binding]) {
        if let Ok(mut shared) = self.shared.lock() {
            shared.wanted = bindings
                .iter()
                .filter(|binding| binding.hotkey.usable())
                .map(|binding| (binding.action, binding.hotkey.clone()))
                .collect();
            shared.statuses = vec![Status::Pending; shared.wanted.len()];
        }
        // SAFETY: Posting to the hotkey thread's queue; it ignores unknown ids.
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, APPLY, WPARAM(0), LPARAM(0));
        }
    }

    /// Whether a binding is waiting for another program to free its keys.
    pub fn any_taken(&self) -> bool {
        self.shared
            .lock()
            .is_ok_and(|shared| shared.statuses.contains(&Status::Taken))
    }

    pub fn retry_taken(&self) {
        // SAFETY: Posting to the hotkey thread's queue.
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, RETRY, WPARAM(0), LPARAM(0));
        }
    }

    pub fn actions(&self) -> impl Iterator<Item = Action> + '_ {
        self.actions.try_iter()
    }

    /// Registration result of a binding, matched by action and keys.
    pub fn status(&self, binding: &Binding) -> Option<Status> {
        let shared = self.shared.lock().ok()?;
        shared
            .wanted
            .iter()
            .position(|(action, hotkey)| *action == binding.action && *hotkey == binding.hotkey)
            .and_then(|index| shared.statuses.get(index).cloned())
    }
}

#[cfg(windows)]
impl Drop for GlobalHotkeys {
    fn drop(&mut self) {
        // SAFETY: Ends the hotkey thread's message loop.
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(windows)]
fn register(id: usize, hotkey: &Hotkey) -> Status {
    let Some(key) = hotkey.egui_key().and_then(virtual_key) else {
        return Status::Failed("Unsupported key".into());
    };
    let mut modifiers = MOD_NOREPEAT;
    for (on, flag) in [
        (hotkey.ctrl, MOD_CONTROL),
        (hotkey.alt, MOD_ALT),
        (hotkey.shift, MOD_SHIFT),
    ] {
        if on {
            modifiers |= flag;
        }
    }
    // SAFETY: Thread-level registration (no window) on the hotkey thread.
    match unsafe { RegisterHotKey(None, id as i32, HOT_KEY_MODIFIERS(modifiers.0), key) } {
        Ok(()) => Status::Active,
        Err(error) if error.code() == ERROR_HOTKEY_ALREADY_REGISTERED.to_hresult() => Status::Taken,
        Err(error) => Status::Failed(error.message()),
    }
}

#[cfg(windows)]
fn unregister(count: usize) {
    for id in 1..=count {
        // SAFETY: Ids were registered on this thread; unknown ids just fail.
        unsafe {
            let _ = UnregisterHotKey(None, id as i32);
        }
    }
}

#[cfg(not(windows))]
mod x11;
#[cfg(not(windows))]
pub use x11::GlobalHotkeys;

/// Keys that are fine as a global hotkey without Ctrl/Alt/Shift.
fn standalone(key: egui::Key) -> bool {
    use egui::Key;
    let name = key.name();
    (name.len() >= 2 && name.starts_with('F') && name[1..].bytes().all(|b| b.is_ascii_digit()))
        || matches!(
            key,
            Key::Insert | Key::Home | Key::End | Key::PageUp | Key::PageDown
        )
}

/// Windows virtual-key code for an egui key.
pub fn virtual_key(key: egui::Key) -> Option<u32> {
    use egui::Key;
    let name = key.name();
    if let [letter] = name.as_bytes()
        && letter.is_ascii_uppercase()
    {
        return Some(u32::from(*letter));
    }
    if let [digit] = name.as_bytes()
        && digit.is_ascii_digit()
    {
        return Some(u32::from(*digit));
    }
    if let Some(number) = name.strip_prefix('F').and_then(|n| n.parse::<u32>().ok())
        && (1..=24).contains(&number)
    {
        return Some(0x6F + number);
    }
    Some(match key {
        Key::Space => 0x20,
        Key::PageUp => 0x21,
        Key::PageDown => 0x22,
        Key::End => 0x23,
        Key::Home => 0x24,
        Key::ArrowLeft => 0x25,
        Key::ArrowUp => 0x26,
        Key::ArrowRight => 0x27,
        Key::ArrowDown => 0x28,
        Key::Insert => 0x2D,
        Key::Delete => 0x2E,
        Key::Enter => 0x0D,
        Key::Backspace => 0x08,
        Key::Semicolon => 0xBA,
        Key::Equals | Key::Plus => 0xBB,
        Key::Comma => 0xBC,
        Key::Minus => 0xBD,
        Key::Period => 0xBE,
        Key::Slash => 0xBF,
        Key::Backtick => 0xC0,
        Key::OpenBracket => 0xDB,
        Key::Backslash => 0xDC,
        Key::CloseBracket => 0xDD,
        Key::Quote => 0xDE,
        _ => return None,
    })
}

/// The first other action that uses the same keys, if any.
pub fn duplicate_of(bindings: &[Binding], index: usize) -> Option<Action> {
    let binding = bindings.get(index)?;
    bindings
        .iter()
        .enumerate()
        .find(|(other, candidate)| *other != index && candidate.hotkey == binding.hotkey)
        .map(|(_, candidate)| candidate.action)
}

impl Player {
    /// Keeps the registered set in sync with the settings; paused while a
    /// new key is being recorded so the old binding cannot swallow it.
    pub(crate) fn sync_global_hotkeys(&mut self, ctx: &egui::Context) {
        let wanted: &[Binding] = if self.hotkey_recording.is_some() {
            &[]
        } else {
            &self.library.global_hotkeys
        };
        if self.hotkeys_applied.as_deref() == Some(wanted) {
            if let Some(hotkeys) = &self.global_hotkeys
                && hotkeys.any_taken()
            {
                let now = std::time::Instant::now();
                if self.hotkeys_retry_at.is_none_or(|at| now >= at) {
                    hotkeys.retry_taken();
                    self.hotkeys_retry_at = Some(now + RETRY_EVERY);
                }
                ctx.request_repaint_after(RETRY_EVERY);
            }
            return;
        }
        if self.global_hotkeys.is_none() {
            if wanted.is_empty() {
                self.hotkeys_applied = Some(Vec::new());
                return;
            }
            match GlobalHotkeys::start(ctx) {
                Ok(hotkeys) => self.global_hotkeys = Some(hotkeys),
                Err(error) => {
                    self.hotkeys_applied = Some(wanted.to_vec());
                    self.show_notice(format!("Global hotkeys unavailable: {error}"));
                    return;
                }
            }
        }
        if let Some(hotkeys) = &self.global_hotkeys {
            hotkeys.apply(wanted);
        }
        self.hotkeys_applied = Some(wanted.to_vec());
    }

    /// Settings → Hotkeys: one row per action with its keys, a Set button
    /// that records the next key press, and the registration status.
    pub(crate) fn hotkey_settings(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        ui.weak(
            "Work even while Rust Player is minimized or another program has focus. Use Ctrl, Alt or Shift with letters and digits; F-keys also work alone.",
        );
        if let Some(action) = self.hotkey_recording {
            let pressed = ui.input_mut(|input| {
                let mut pressed = None;
                input.events.retain(|event| match event {
                    egui::Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } if pressed.is_none() => {
                        pressed = Some((*modifiers, *key));
                        false
                    }
                    _ => true,
                });
                pressed
            });
            match pressed {
                Some((modifiers, egui::Key::Escape)) if modifiers.is_none() => {
                    self.hotkey_recording = None;
                }
                Some((modifiers, key)) => {
                    let hotkey = Hotkey::new(modifiers, key);
                    if hotkey.usable() {
                        let bindings = &mut self.library.global_hotkeys;
                        bindings.retain(|binding| binding.action != action);
                        bindings.push(Binding { action, hotkey });
                        bindings.sort_by_key(|binding| {
                            Action::ALL.iter().position(|a| *a == binding.action)
                        });
                        self.hotkey_recording = None;
                        changed = true;
                    } else {
                        self.show_notice(format!(
                            "{} cannot be a global hotkey. Add Ctrl, Alt or Shift.",
                            hotkey.text()
                        ));
                    }
                }
                None => {}
            }
        }
        let mut clear = None;
        egui::Grid::new("global hotkeys")
            .num_columns(4)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                for action in Action::ALL {
                    ui.label(action.label());
                    let index = self
                        .library
                        .global_hotkeys
                        .iter()
                        .position(|binding| binding.action == action);
                    let recording = self.hotkey_recording == Some(action);
                    let text = if recording {
                        "Press keys… (Esc cancels)".to_owned()
                    } else {
                        index.map_or_else(
                            || "—".to_owned(),
                            |index| self.library.global_hotkeys[index].hotkey.text(),
                        )
                    };
                    if ui.selectable_label(recording, text).clicked() {
                        self.hotkey_recording = (!recording).then_some(action);
                    }
                    if let Some(index) = index {
                        if ui.small_button("Clear").clicked() {
                            clear = Some(index);
                        }
                        self.hotkey_status(ui, index);
                    } else {
                        ui.label("");
                        ui.label("");
                    }
                    ui.end_row();
                }
            });
        if let Some(index) = clear {
            self.library.global_hotkeys.remove(index);
            changed = true;
        }
        if self.hotkey_recording.is_some() {
            ui.weak("Nothing happens? Another program already uses those keys.");
            ui.ctx().request_repaint();
        }
        changed
    }

    fn hotkey_status(&self, ui: &mut egui::Ui, index: usize) {
        let bindings = &self.library.global_hotkeys;
        let warn = ui.visuals().warn_fg_color;
        if let Some(other) = duplicate_of(bindings, index) {
            ui.colored_label(warn, format!("Also set for {}", other.label()));
            return;
        }
        let status = self
            .global_hotkeys
            .as_ref()
            .and_then(|hotkeys| hotkeys.status(&bindings[index]));
        match status {
            Some(Status::Active) => {
                let binding = &bindings[index];
                let defaults;
                let window = match &self.library.window_shortcuts {
                    Some(window) => window,
                    None => {
                        defaults = crate::shortcuts::defaults();
                        &defaults
                    }
                };
                if window.iter().any(|local| local.key == binding.hotkey) {
                    ui.weak("Active; replaces the in-app shortcut")
                } else {
                    ui.weak("Active")
                };
            }
            Some(Status::Taken) => {
                ui.colored_label(warn, "Used by another program").on_hover_text(
                    "The system refused the keys. Rust Player keeps retrying in case the other program releases them, or choose another combination.",
                );
            }
            Some(Status::Failed(error)) => {
                ui.colored_label(warn, "Not registered")
                    .on_hover_text(error);
            }
            Some(Status::Pending) | None => {
                ui.weak("…");
            }
        }
    }

    pub(crate) fn run_global_hotkeys(&mut self, ctx: &egui::Context) {
        let Some(hotkeys) = &self.global_hotkeys else {
            return;
        };
        let actions: Vec<Action> = hotkeys.actions().collect();
        for action in actions {
            self.run_hotkey_action(action, ctx);
        }
    }

    pub(crate) fn run_hotkey_action(&mut self, action: Action, ctx: &egui::Context) {
        const SEEK: Duration = Duration::from_secs(5);
        const VOLUME_STEP: f32 = 0.05;
        #[cfg(windows)]
        if self.dialogs.services.embedded.row.is_some() {
            use crate::taskbar::Command;
            match action {
                Action::PlayPause => return self.run_transport_command(Command::PlayPause, ctx),
                Action::Next => return self.run_transport_command(Command::Next, ctx),
                Action::Previous => return self.run_transport_command(Command::Previous, ctx),
                Action::SeekForward | Action::SeekBack => {
                    let host = &self.dialogs.services.embedded;
                    return host.seek(if action == Action::SeekForward {
                        host.elapsed + SEEK
                    } else {
                        host.elapsed.saturating_sub(SEEK)
                    });
                }
                _ => {}
            }
        }
        match action {
            Action::PlayPause => {
                if self
                    .playing
                    .as_ref()
                    .is_some_and(|playing| !playing.sink.is_paused())
                {
                    self.pause();
                } else {
                    self.resume(ctx);
                }
            }
            Action::Stop => self.stop(),
            Action::Next => self.step(1, ctx),
            Action::Previous => self.previous(ctx),
            Action::SeekForward | Action::SeekBack => {
                if let Some(position) = self.playing.as_ref().map(|p| p.sink.get_pos()) {
                    let target = if action == Action::SeekForward {
                        position + SEEK
                    } else {
                        position.saturating_sub(SEEK)
                    };
                    self.seek(target, ctx);
                }
            }
            Action::VolumeUp | Action::VolumeDown => {
                let step = if action == Action::VolumeUp {
                    VOLUME_STEP
                } else {
                    -VOLUME_STEP
                };
                self.library.volume = (self.library.volume + step).clamp(0.0, 1.0);
                if self.library.muted {
                    self.library.toggle_mute();
                }
                self.volume_adjusted();
            }
            Action::Mute => self.toggle_mute(),
            Action::Favorite => self.toggle_favorite(),
            Action::Shuffle => self.toggle_shuffle(),
            Action::Lyrics => self.lyrics_expanded = !self.lyrics_expanded,
            Action::Activity => self.dialogs.activity_open = !self.dialogs.activity_open,
            Action::ShowWindow => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
        }
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Key, Modifiers};

    #[test]
    fn maps_keys_to_windows_virtual_keys() {
        assert_eq!(virtual_key(Key::A), Some(0x41));
        assert_eq!(virtual_key(Key::Num7), Some(0x37));
        assert_eq!(virtual_key(Key::F1), Some(0x70));
        assert_eq!(virtual_key(Key::F24), Some(0x87));
        assert_eq!(virtual_key(Key::ArrowRight), Some(0x27));
        assert_eq!(virtual_key(Key::Escape), None);
    }

    #[test]
    fn plain_typing_keys_need_a_modifier() {
        assert!(!Hotkey::new(Modifiers::NONE, Key::P).usable());
        assert!(Hotkey::new(Modifiers::CTRL | Modifiers::ALT, Key::P).usable());
        assert!(Hotkey::new(Modifiers::NONE, Key::F9).usable());
        assert!(!Hotkey::new(Modifiers::CTRL, Key::Escape).usable());
        assert_eq!(
            Hotkey::new(Modifiers::CTRL | Modifiers::SHIFT, Key::ArrowRight).text(),
            "Ctrl+Shift+Right"
        );
    }

    #[test]
    fn reports_keys_assigned_twice() {
        let key = Hotkey::new(Modifiers::CTRL | Modifiers::ALT, Key::P);
        let bindings = [
            Binding {
                action: Action::PlayPause,
                hotkey: key.clone(),
            },
            Binding {
                action: Action::Next,
                hotkey: Hotkey::new(Modifiers::CTRL | Modifiers::ALT, Key::N),
            },
            Binding {
                action: Action::Stop,
                hotkey: key,
            },
        ];
        assert_eq!(duplicate_of(&bindings, 0), Some(Action::Stop));
        assert_eq!(duplicate_of(&bindings, 1), None);
    }
}
