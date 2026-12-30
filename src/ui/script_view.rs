//! Draws script panels of the free layout and runs their clicks.

use crate::script_panel::{Action, Align, Now, Shape};
use crate::*;
use std::path::PathBuf;

impl Player {
    /// What script panels see of playback.
    pub(crate) fn script_now(&self) -> script_panel::Now {
        let Some(playing) = &self.playing else {
            return Now {
                state: "stopped",
                ..Now::default()
            };
        };
        let track = self.library.locate(playing.id).and_then(|(list, index)| {
            let path = self.library.playlists[list].tracks.get(index)?;
            let info = self
                .views
                .get(&list)
                .and_then(|view| view.tracks.get(index))
                .cloned();
            Some(plugins::Track {
                path: path.clone(),
                info,
                stats: self.listening.stats(path),
            })
        });
        Now {
            state: if playing.sink.is_paused() {
                "paused"
            } else {
                "playing"
            },
            position: playing.sink.get_pos(),
            length: playing.duration,
            track,
            media: [
                playing.media.title.clone(),
                playing.media.artist.clone(),
                playing.media.album.clone(),
            ],
        }
    }

    /// A script panel of the free layout. `script` is the file it runs.
    pub(crate) fn script_panel(
        &mut self,
        ui: &mut egui::Ui,
        id: u32,
        script: &mut Option<PathBuf>,
    ) {
        let Some(path) = script.clone() else {
            ui.add_space(8.0);
            ui.vertical_centered(|ui| {
                ui.weak("A script panel draws what a Rhai script tells it to.");
                if ui.button("Choose script…").clicked() {
                    *script = choose_script();
                }
            });
            return;
        };
        let ctx = ui.ctx().clone();
        self.script_panels
            .open(id, &path, move || ctx.request_repaint());
        if self.script_panels.loading(id) {
            ui.spinner();
            return;
        }
        let rect = ui.available_rect_before_wrap();
        let response = ui.allocate_rect(rect, egui::Sense::click());
        let now = self.script_now();
        let shapes = self
            .script_panels
            .paint(id, rect.width(), rect.height(), &now)
            .to_vec();
        let painter = ui.painter_at(rect);
        let visuals = ui.visuals().clone();
        let mut texts = Vec::new();
        for shape in &shapes {
            self.draw_script_shape(&painter, rect.min, &visuals, shape);
            if let Shape::Text { text, .. } = shape {
                texts.push(text.clone());
            }
        }
        if let Some(error) = self.script_panels.error(id) {
            let galley = painter.layout(
                error.to_owned(),
                egui::FontId::proportional(13.0),
                visuals.error_fg_color,
                rect.width() - 16.0,
            );
            painter.galley(
                rect.min + egui::vec2(8.0, 8.0),
                galley,
                visuals.error_fg_color,
            );
            texts.push(error.to_owned());
        }
        // Screen readers (and the UI tests) read what the script wrote.
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Other, true, texts.join("\n"))
        });
        response.context_menu(|ui| {
            if ui.button("Reload script").clicked() {
                self.script_panels.reload(id);
                ui.close();
            }
            if ui.button("Choose script…").clicked() {
                if let Some(chosen) = choose_script() {
                    *script = Some(chosen);
                }
                ui.close();
            }
        });
        if response.clicked()
            && let Some(pointer) = response.interact_pointer_pos()
        {
            let at = pointer - rect.min;
            if let Some(action) = self.script_panels.click(id, at.x, at.y, &now) {
                self.run_script_action(action, ui.ctx());
            }
            ui.ctx().request_repaint();
        }
        if now.state == "playing" {
            ui.ctx().request_repaint_after(Duration::from_millis(500));
        }
    }

    fn draw_script_shape(
        &self,
        painter: &egui::Painter,
        origin: egui::Pos2,
        visuals: &egui::Visuals,
        shape: &Shape,
    ) {
        let at = |x: f32, y: f32| origin + egui::vec2(x, y);
        match shape {
            Shape::Text {
                x,
                y,
                text,
                size,
                color,
                align,
            } => {
                let anchor = match align {
                    Align::Left => egui::Align2::LEFT_TOP,
                    Align::Center => egui::Align2::CENTER_TOP,
                    Align::Right => egui::Align2::RIGHT_TOP,
                };
                painter.text(
                    at(*x, *y),
                    anchor,
                    text,
                    egui::FontId::proportional(*size),
                    color.color(visuals),
                );
            }
            Shape::Rect {
                x,
                y,
                width,
                height,
                color,
                radius,
                filled,
            } => {
                let rect = egui::Rect::from_min_size(at(*x, *y), egui::vec2(*width, *height));
                let color = color.color(visuals);
                if *filled {
                    painter.rect_filled(rect, *radius, color);
                } else {
                    painter.rect_stroke(
                        rect,
                        *radius,
                        egui::Stroke::new(1.0_f32, color),
                        egui::StrokeKind::Inside,
                    );
                }
            }
            Shape::Line { from, to, color } => {
                painter.line_segment(
                    [at(from.0, from.1), at(to.0, to.1)],
                    egui::Stroke::new(1.0_f32, color.color(visuals)),
                );
            }
            Shape::Cover {
                x,
                y,
                width,
                height,
            } => {
                let Some(cover) = self.playing.as_ref().and_then(Playing::cover) else {
                    return;
                };
                let texture = cover.texture(painter.ctx());
                let size = texture.size_vec2();
                let scale = (width / size.x).min(height / size.y).max(0.0);
                let fitted = size * scale;
                let rect = egui::Rect::from_min_size(
                    at(x + (width - fitted.x) / 2.0, y + (height - fitted.y) / 2.0),
                    fitted,
                );
                painter.image(
                    texture.id(),
                    rect,
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    egui::Color32::WHITE,
                );
            }
        }
    }

    fn run_script_action(&mut self, action: Action, ctx: &egui::Context) {
        use hotkeys::Action as Hotkey;
        let hotkey = match action {
            Action::PlayPause => Hotkey::PlayPause,
            Action::Next => Hotkey::Next,
            Action::Previous => Hotkey::Previous,
            Action::Stop => Hotkey::Stop,
            Action::Mute => Hotkey::Mute,
            Action::Favorite => Hotkey::Favorite,
            Action::Shuffle => Hotkey::Shuffle,
            Action::Seek(to) => {
                let to = match self.playing.as_ref().and_then(|playing| playing.duration) {
                    Some(length) => to.min(length),
                    None => to,
                };
                self.seek(to, ctx);
                return;
            }
        };
        self.run_hotkey_action(hotkey, ctx);
    }
}

fn choose_script() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title("Choose a panel script")
        .add_filter("Rhai script", &["rhai"])
        .pick_file()
}
