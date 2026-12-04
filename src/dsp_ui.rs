//! The DSP chain in Settings → Audio: the effects in the order they run,
//! each switched on and off on its own, moved by dragging, and named
//! presets of the whole chain.

use crate::Player;
use crate::audio::dsp::{ChannelMode, Preset, Settings, Stage};
use eframe::egui;

impl Player {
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
