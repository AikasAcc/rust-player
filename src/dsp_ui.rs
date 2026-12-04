//! The DSP chain in Settings → Audio: the effects in the order they run,
//! each switched on and off on its own, moved by dragging, and named
//! presets of the whole chain.

use crate::Player;
use crate::audio::clap::{self, Slot, Status};
use crate::audio::dsp::{ChannelMode, Preset, Settings, Stage};
use eframe::egui;

enum PluginAction {
    Edit(usize),
    Retry(usize),
    Move(usize, usize),
    Remove(usize),
}

impl Player {
    /// Takes the states the plugins saved into the settings, and shows what
    /// went wrong with them.
    pub(crate) fn sync_plugins(&mut self, ctx: &egui::Context) {
        let rack = clap::rack();
        rack.set_context(ctx);
        let mut changed = false;
        for (key, state) in rack.take_states() {
            if let Some(slot) = self
                .library
                .audio_dsp
                .plugins
                .iter_mut()
                .find(|slot| slot.key == key)
                && slot.state != state
            {
                slot.state = state;
                changed = true;
            }
        }
        if changed {
            self.save();
        }
        if let Some(notice) = rack.take_notices().pop() {
            self.status = notice;
        }
    }

    pub(crate) fn dsp_chain(&mut self, ui: &mut egui::Ui, dsp: &mut Settings) {
        self.dsp_presets(ui, dsp);
        ui.separator();
        let direct = self
            .playing
            .as_ref()
            .and_then(|playing| playing.sink.output.as_ref())
            .is_some_and(|output| output.direct.is_some());
        if direct {
            ui.weak("Bit-perfect output: the DSP chain is off while the original samples play unchanged. Turning an effect on converts the output.");
        }
        ui.weak("The resampler always runs first, when the output rate differs. Then the effects run from top to bottom. Drag them by the handle to change the order.");
        let mut chain = dsp.chain();
        let mut moved = None;
        let last = chain.len() - 1;
        for (index, stage) in chain.iter().copied().enumerate() {
            let row = egui::Frame::group(ui.style())
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.dnd_drag_source(egui::Id::new(("dsp stage", stage)), index, |ui| {
                            ui.label("≡");
                        })
                        .response
                        .on_hover_text("Drag to move");
                        if ui
                            .add_enabled(index > 0, egui::Button::new("↑").small())
                            .on_hover_text("Move up")
                            .clicked()
                        {
                            moved = Some((index, index - 1));
                        }
                        if ui
                            .add_enabled(index < last, egui::Button::new("↓").small())
                            .on_hover_text("Move down")
                            .clicked()
                        {
                            moved = Some((index, index + 1));
                        }
                        self.stage_controls(ui, stage, dsp);
                    });
                })
                .response;
            if let Some(from) = row.dnd_hover_payload::<usize>()
                && *from != index
            {
                let y = if *from < index {
                    row.rect.bottom()
                } else {
                    row.rect.top()
                };
                ui.painter()
                    .hline(row.rect.x_range(), y, ui.visuals().selection.stroke);
            }
            if let Some(from) = row.dnd_release_payload::<usize>() {
                moved = Some((*from, index));
            }
        }
        if let Some((from, to)) = moved
            && from != to
        {
            let stage = chain.remove(from);
            chain.insert(to, stage);
            dsp.order = chain;
        }
        ui.weak("Active DSP modifies the PCM samples.");
    }

    fn stage_controls(&mut self, ui: &mut egui::Ui, stage: Stage, dsp: &mut Settings) {
        ui.vertical(|ui| match stage {
            Stage::Leveler => {
                ui.checkbox(&mut dsp.leveler, stage.title())
                    .on_hover_text("Slowly evens out loud and quiet tracks, by up to 12 dB either way. Silence is left alone.");
                if dsp.leveler {
                    ui.add(
                        egui::Slider::new(&mut dsp.leveler_target, -30.0..=-10.0)
                            .suffix(" dBFS")
                            .text("Target level"),
                    );
                }
            }
            Stage::Channels => {
                ui.horizontal(|ui| {
                    ui.label(stage.title());
                    egui::ComboBox::from_id_salt("dsp-channels")
                        .selected_text(dsp.channels.label())
                        .show_ui(ui, |ui| {
                            for mode in [ChannelMode::Off, ChannelMode::Mono, ChannelMode::Swap] {
                                ui.selectable_value(&mut dsp.channels, mode, mode.label());
                            }
                        });
                });
            }
            Stage::Eq => {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut dsp.eq, stage.title());
                    if ui.button("Import AutoEQ profile…").clicked()
                        && let Some(path) = rfd::FileDialog::new()
                            .add_filter("AutoEQ preset", &["txt"])
                            .pick_file()
                        && let Err(error) = dsp.import_eq(&path)
                    {
                        self.status = format!("Could not import the EQ profile: {error}");
                    }
                });
                if dsp.eq {
                    ui.add(
                        egui::Slider::new(&mut dsp.preamp, -40.0..=20.0)
                            .suffix(" dB")
                            .text("EQ preamp"),
                    );
                    ui.weak(format!("{} imported bands", dsp.bands.len()));
                }
            }
            Stage::Fir => {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut dsp.fir, stage.title());
                    if ui.button("Choose WAV impulse…").clicked()
                        && let Some(path) = rfd::FileDialog::new()
                            .add_filter("WAV", &["wav"])
                            .pick_file()
                    {
                        dsp.impulse = Some(path);
                        dsp.fir = true;
                    }
                });
                if let Some(path) = &dsp.impulse {
                    ui.weak(
                        path.file_name()
                            .unwrap_or(path.as_os_str())
                            .to_string_lossy(),
                    );
                }
            }
            Stage::Crossfeed => {
                ui.checkbox(&mut dsp.crossfeed, stage.title())
                    .on_hover_text("Blends a little of each side into the other, for headphones.");
            }
            Stage::Plugins => self.plugin_controls(ui, dsp),
            Stage::Limiter => {
                ui.checkbox(&mut dsp.limiter, stage.title())
                    .on_hover_text("Keeps every peak under the ceiling, so gain earlier in the chain cannot clip.");
                if dsp.limiter {
                    ui.add(
                        egui::Slider::new(&mut dsp.limiter_ceiling, -12.0..=0.0)
                            .suffix(" dBFS")
                            .text("Ceiling"),
                    );
                }
            }
        });
    }

    fn plugin_controls(&mut self, ui: &mut egui::Ui, dsp: &mut Settings) {
        self.clap_picker.poll();
        ui.horizontal(|ui| {
            ui.label(Stage::Plugins.title());
            let busy = self.clap_picker.busy();
            if ui
                .add_enabled(!busy, egui::Button::new("Add plugin…"))
                .on_hover_text("Each plugin runs in a process of its own. If it crashes or hangs, it is turned off and playback goes on.")
                .clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .add_filter("CLAP plugin", &["clap"])
                    .pick_file()
            {
                self.clap_picker.scan(path, ui.ctx());
            }
            if busy {
                ui.spinner();
            }
        });
        let warn = ui.visuals().warn_fg_color;
        if let Some(error) = &self.clap_picker.error {
            ui.colored_label(warn, error);
        }
        if let Some((path, found)) = self.clap_picker.found.clone() {
            ui.horizontal_wrapped(|ui| {
                ui.weak("Add:");
                for plugin in &found {
                    let label = if plugin.vendor.is_empty() {
                        plugin.name.clone()
                    } else {
                        format!("{} ({})", plugin.name, plugin.vendor)
                    };
                    let mut button = ui.button(label);
                    if !plugin.effect {
                        button = button
                            .on_hover_text("This plugin does not call itself an audio effect.");
                    }
                    if button.clicked() {
                        dsp.plugins.push(Slot {
                            key: rand::random(),
                            path: path.clone(),
                            id: plugin.id.clone(),
                            name: plugin.name.clone(),
                            enabled: true,
                            state: Vec::new(),
                        });
                        self.clap_picker.found = None;
                    }
                }
                if ui.button("Cancel").clicked() {
                    self.clap_picker.found = None;
                }
            });
        }
        let mut action = None;
        let last = dsp.plugins.len().saturating_sub(1);
        for (index, slot) in dsp.plugins.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.checkbox(&mut slot.enabled, &slot.name)
                    .on_hover_text(slot.path.display().to_string());
                let status = clap::rack().status(slot.key);
                let failed = matches!(status, Status::Failed(_));
                if ui
                    .add_enabled(!failed, egui::Button::new("Edit").small())
                    .on_hover_text("Opens the plugin's own window")
                    .clicked()
                {
                    action = Some(PluginAction::Edit(index));
                }
                if ui
                    .add_enabled(index > 0, egui::Button::new("↑").small())
                    .clicked()
                {
                    action = Some(PluginAction::Move(index, index - 1));
                }
                if ui
                    .add_enabled(index < last, egui::Button::new("↓").small())
                    .clicked()
                {
                    action = Some(PluginAction::Move(index, index + 1));
                }
                if ui
                    .small_button("✕")
                    .on_hover_text("Remove the plugin and its settings")
                    .clicked()
                {
                    action = Some(PluginAction::Remove(index));
                }
                match status {
                    Status::Failed(error) => {
                        ui.colored_label(warn, "Turned off").on_hover_text(error);
                        if ui.small_button("Retry").clicked() {
                            action = Some(PluginAction::Retry(index));
                        }
                    }
                    Status::Running { latency, .. } if latency > 0 => {
                        ui.weak(format!("Delays the audio by {latency} frames"));
                    }
                    _ => {}
                }
            });
        }
        match action {
            Some(PluginAction::Edit(index)) => clap::rack().host(&dsp.plugins[index]).edit(),
            Some(PluginAction::Retry(index)) => {
                clap::rack().host(&dsp.plugins[index]).restart();
                self.reopen_audio(ui.ctx(), true);
            }
            Some(PluginAction::Move(from, to)) => dsp.plugins.swap(from, to),
            Some(PluginAction::Remove(index)) => {
                dsp.plugins.remove(index);
            }
            None => {}
        }
    }

    /// Load, save and delete named presets of the whole chain.
    fn dsp_presets(&mut self, ui: &mut egui::Ui, dsp: &mut Settings) {
        ui.horizontal_wrapped(|ui| {
            let current = self
                .library
                .dsp_presets
                .iter()
                .find(|preset| preset.settings == *dsp)
                .map_or("Presets", |preset| preset.name.as_str());
            egui::ComboBox::from_id_salt("dsp-presets")
                .selected_text(current)
                .show_ui(ui, |ui| {
                    if self.library.dsp_presets.is_empty() {
                        ui.weak("No presets saved yet");
                    }
                    for preset in &self.library.dsp_presets {
                        if ui
                            .selectable_label(preset.settings == *dsp, &preset.name)
                            .clicked()
                        {
                            *dsp = preset.settings.clone();
                        }
                    }
                });
            ui.add(
                egui::TextEdit::singleline(&mut self.dsp_preset_name)
                    .hint_text("Preset name")
                    .desired_width(120.0),
            );
            let name = self.dsp_preset_name.trim().to_owned();
            let exists = self
                .library
                .dsp_presets
                .iter()
                .position(|preset| preset.name == name);
            let save = if exists.is_some() { "Replace" } else { "Save" };
            if ui
                .add_enabled(!name.is_empty(), egui::Button::new(save))
                .clicked()
            {
                let preset = Preset {
                    name,
                    settings: dsp.clone(),
                };
                match exists {
                    Some(index) => self.library.dsp_presets[index] = preset,
                    None => self.library.dsp_presets.push(preset),
                }
                self.dsp_preset_name.clear();
                self.save();
            }
            if ui
                .add_enabled(exists.is_some(), egui::Button::new("Delete"))
                .on_hover_text("Deletes the preset named in the field")
                .clicked()
                && let Some(index) = exists
            {
                self.library.dsp_presets.remove(index);
                self.dsp_preset_name.clear();
                self.save();
            }
        });
    }
}
