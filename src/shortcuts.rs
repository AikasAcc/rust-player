//! Keys that work while the player window has focus. They are separate from
//! the system-wide hotkeys and only fire when no text field has focus.

use eframe::egui;
use serde::{Deserialize, Serialize};

use crate::hotkeys::Hotkey;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Hash, Serialize)]
pub enum Command {
    PlayPause,
    Next,
    Previous,
    Stop,
    Mute,
    Favorite,
    Shuffle,
    Undo,
    Redo,
    SeekForward,
    SeekBack,
    VolumeUp,
    VolumeDown,
}

impl Command {
    pub const ALL: [Command; 13] = [
        Command::PlayPause,
        Command::Stop,
        Command::Next,
        Command::Previous,
        Command::SeekForward,
        Command::SeekBack,
        Command::VolumeUp,
        Command::VolumeDown,
        Command::Mute,
        Command::Favorite,
        Command::Shuffle,
        Command::Undo,
        Command::Redo,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Command::PlayPause => "Play / Pause",
            Command::Stop => "Stop",
            Command::Next => "Next track",
            Command::Previous => "Previous track",
            Command::SeekForward => "Seek forward 5 s",
            Command::SeekBack => "Seek back 5 s",
            Command::VolumeUp => "Volume up",
            Command::VolumeDown => "Volume down",
            Command::Mute => "Mute",
            Command::Favorite => "Favorite current track",
            Command::Shuffle => "Shuffle on/off",
            Command::Undo => "Undo playlist change",
            Command::Redo => "Redo playlist change",
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct Binding {
    pub command: Command,
    pub key: Hotkey,
}

/// The keys Rust Player always had.
pub fn defaults() -> Vec<Binding> {
    use egui::{Key, Modifiers};
    let ctrl_shift = Modifiers::CTRL | Modifiers::SHIFT;
    [
        (Command::PlayPause, Modifiers::NONE, Key::Space),
        (Command::Next, Modifiers::NONE, Key::N),
        (Command::Next, Modifiers::CTRL, Key::ArrowRight),
        (Command::Previous, Modifiers::NONE, Key::P),
        (Command::Previous, Modifiers::CTRL, Key::ArrowLeft),
        (Command::Stop, Modifiers::NONE, Key::S),
        (Command::Mute, Modifiers::NONE, Key::M),
        (Command::Favorite, Modifiers::NONE, Key::F),
        (Command::Shuffle, Modifiers::CTRL, Key::S),
        (Command::Undo, Modifiers::CTRL, Key::Z),
        (Command::Redo, ctrl_shift, Key::Z),
        (Command::Redo, Modifiers::CTRL, Key::Y),
    ]
    .into_iter()
    .map(|(command, modifiers, key)| Binding {
        command,
        key: Hotkey::new(modifiers, key),
    })
    .collect()
}

/// Keys the window uses for itself; a shortcut there would never fire.
const RESERVED: &[(bool, bool, bool, &str, &str)] = &[
    (true, false, false, "K", "focuses the search"),
    (false, false, false, "Escape", "closes dialogs"),
    (false, false, false, "Tab", "moves the keyboard focus"),
];

fn modifier_count(key: &Hotkey) -> usize {
    usize::from(key.ctrl) + usize::from(key.alt) + usize::from(key.shift)
}

/// Bindings in the order they must be tried: egui matches Ctrl+Z also when
/// Shift is held, so keys with more modifiers go first.
pub fn match_order(bindings: &[Binding]) -> Vec<&Binding> {
    let mut ordered: Vec<&Binding> = bindings.iter().collect();
    ordered.sort_by_key(|binding| std::cmp::Reverse(modifier_count(&binding.key)));
    ordered
}

/// Why the binding at `index` will not work as expected, if anything.
pub fn conflict(
    bindings: &[Binding],
    index: usize,
    global: &[crate::hotkeys::Binding],
) -> Option<String> {
    let binding = bindings.get(index)?;
    let key = &binding.key;
    if let Some((.., what)) = RESERVED.iter().find(|(ctrl, alt, shift, name, _)| {
        key.ctrl == *ctrl && key.alt == *alt && key.shift == *shift && key.key == *name
    }) {
        return Some(format!("{} {what}", key.text()));
    }
    if let Some(other) = global.iter().find(|other| other.hotkey == *key) {
        return Some(format!(
            "The global hotkey for “{}” takes this key first",
            other.action.label()
        ));
    }
    bindings
        .iter()
        .enumerate()
        .find(|(other, binding)| *other != index && binding.key == *key)
        .filter(|(_, other)| other.command != binding.command)
        .map(|(_, other)| format!("Also bound to “{}”", other.command.label()))
}

impl crate::Player {
    /// Settings → Hotkeys, second part: the keys inside the window. Each
    /// command can have several keys; conflicts are shown beside the key.
    pub(crate) fn window_shortcut_settings(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        ui.strong("Keys inside the window");
        ui.weak(
            "Work while Rust Player has focus and no text field is active. Plain letters are fine here.",
        );
        if let Some(command) = self.shortcut_recording {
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
                    self.shortcut_recording = None;
                }
                Some((modifiers, key)) => {
                    let bindings = self.library.window_shortcuts.get_or_insert_with(defaults);
                    let key = Hotkey::new(modifiers, key);
                    if !bindings
                        .iter()
                        .any(|binding| binding.command == command && binding.key == key)
                    {
                        bindings.push(Binding { command, key });
                        changed = true;
                    }
                    self.shortcut_recording = None;
                }
                None => {}
            }
        }
        let defaults_list;
        let bindings = match &self.library.window_shortcuts {
            Some(bindings) => bindings,
            None => {
                defaults_list = defaults();
                &defaults_list
            }
        };
        let mut remove = None;
        let mut record = None;
        let warn = ui.visuals().warn_fg_color;
        egui::Grid::new("window shortcuts")
            .num_columns(3)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                for command in Command::ALL {
                    ui.label(command.label());
                    ui.horizontal(|ui| {
                        for (index, binding) in bindings.iter().enumerate() {
                            if binding.command != command {
                                continue;
                            }
                            let problem = conflict(bindings, index, &self.library.global_hotkeys);
                            let text = egui::RichText::new(format!("{}  ✕", binding.key.text()));
                            let text = if problem.is_some() {
                                text.color(warn)
                            } else {
                                text
                            };
                            let mut button = ui
                                .add(egui::Button::new(text).wrap_mode(egui::TextWrapMode::Extend))
                                .on_hover_text("Remove this key");
                            if let Some(problem) = &problem {
                                button = button.on_hover_text(problem);
                            }
                            if button.clicked() {
                                remove = Some(index);
                            }
                        }
                    });
                    let recording = self.shortcut_recording == Some(command);
                    let label = if recording {
                        "Press a key… (Esc cancels)"
                    } else {
                        "Add key"
                    };
                    if ui.selectable_label(recording, label).clicked() {
                        record = Some(command);
                    }
                    ui.end_row();
                }
            });
        let problems: Vec<String> = (0..bindings.len())
            .filter_map(|index| {
                conflict(bindings, index, &self.library.global_hotkeys)
                    .map(|problem| format!("{}: {problem}", bindings[index].key.text()))
            })
            .collect();
        for problem in problems {
            ui.colored_label(warn, problem);
        }
        if let Some(index) = remove {
            let bindings = self.library.window_shortcuts.get_or_insert_with(defaults);
            if index < bindings.len() {
                bindings.remove(index);
                changed = true;
            }
        }
        if let Some(command) = record {
            self.shortcut_recording = if self.shortcut_recording == Some(command) {
                None
            } else {
                Some(command)
            };
            self.hotkey_recording = None;
        }
        if ui
            .add_enabled(
                self.library.window_shortcuts.is_some(),
                egui::Button::new("Restore default keys"),
            )
            .clicked()
        {
            self.library.window_shortcuts = None;
            self.shortcut_recording = None;
            changed = true;
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Key, Modifiers};

    fn bind(command: Command, modifiers: Modifiers, key: Key) -> Binding {
        Binding {
            command,
            key: Hotkey::new(modifiers, key),
        }
    }

    #[test]
    fn defaults_keep_the_old_keys() {
        let defaults = defaults();
        let find = |modifiers, key| {
            defaults
                .iter()
                .find(|binding| binding.key == Hotkey::new(modifiers, key))
                .map(|binding| binding.command)
        };
        assert_eq!(find(Modifiers::NONE, Key::Space), Some(Command::PlayPause));
        assert_eq!(find(Modifiers::CTRL, Key::S), Some(Command::Shuffle));
        assert_eq!(
            find(Modifiers::CTRL | Modifiers::SHIFT, Key::Z),
            Some(Command::Redo)
        );
        assert!((0..defaults.len()).all(|index| conflict(&defaults, index, &[]).is_none()));
    }

    #[test]
    fn keys_with_more_modifiers_are_tried_first() {
        let defaults = defaults();
        let order = match_order(&defaults);
        let redo = order
            .iter()
            .position(|binding| binding.key.shift && binding.key.key == "Z")
            .unwrap();
        let undo = order
            .iter()
            .position(|binding| binding.command == Command::Undo)
            .unwrap();
        assert!(redo < undo);
    }

    #[test]
    fn conflicts_are_explained() {
        let bindings = vec![
            bind(Command::Stop, Modifiers::NONE, Key::S),
            bind(Command::Mute, Modifiers::NONE, Key::S),
            bind(Command::Next, Modifiers::CTRL, Key::K),
            bind(Command::Previous, Modifiers::CTRL | Modifiers::ALT, Key::P),
        ];
        let global = vec![crate::hotkeys::Binding {
            action: crate::hotkeys::Action::Previous,
            hotkey: Hotkey::new(Modifiers::CTRL | Modifiers::ALT, Key::P),
        }];
        assert!(conflict(&bindings, 0, &global).unwrap().contains("Mute"));
        assert!(conflict(&bindings, 1, &global).unwrap().contains("Stop"));
        assert!(conflict(&bindings, 2, &global).unwrap().contains("search"));
        assert!(conflict(&bindings, 3, &global).unwrap().contains("global"));
    }

    #[test]
    fn the_same_key_twice_for_one_command_is_no_conflict() {
        let bindings = vec![
            bind(Command::Stop, Modifiers::NONE, Key::S),
            bind(Command::Stop, Modifiers::NONE, Key::S),
        ];
        assert_eq!(conflict(&bindings, 0, &[]), None);
    }
}
