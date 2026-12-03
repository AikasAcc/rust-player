use crate::*;

impl Player {
    pub(crate) fn mini_player(&mut self, root: &egui::Context) {
        let viewport = egui::ViewportId::from_hash_of("rust-player-mini");
        let builder = egui::ViewportBuilder::default()
            .with_title("Rust Player · Mini player")
            .with_inner_size([296.0, 344.0])
            .with_min_inner_size([248.0, 226.0])
            .with_always_on_top();
        let buttons = self.taskbar_buttons();
        let favorite = self.current_is_favorite();
        let mut command = None;
        let mut seek = None;
        let mut toggle_favorite = false;
        let mut open = true;
        root.show_viewport_immediate(viewport, builder, |ctx, class| {
            let mut content = |ui: &mut egui::Ui| {
                let playing = self.playing.as_ref();
                let footer = 2.0 * ui.spacing().interact_size.y + 56.0;
                let size = egui::vec2(
                    ui.available_width(),
                    (ui.available_height() - footer).max(32.0),
                );
                let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                ui.painter()
                    .rect_filled(rect, 5.0, ui.visuals().faint_bg_color);
                if let Some(art) = playing.and_then(Playing::cover) {
                    let size = art.texture.size_vec2();
                    let factor = (rect.width() / size.x).min(rect.height() / size.y);
                    egui::Image::new(&art.texture).paint_at(
                        ui,
                        egui::Rect::from_center_size(rect.center(), size * factor),
                    );
                } else {
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "No cover artwork",
                        egui::TextStyle::Small.resolve(ui.style()),
                        ui.visuals().weak_text_color(),
                    );
                }
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width((ui.available_width() - 42.0).max(1.0));
                        let title = playing.map_or("Nothing playing", |p| p.media.title.as_str());
                        ui.add(
                            egui::Label::new(RichText::new(title).strong().size(17.0)).truncate(),
                        )
                        .on_hover_text(title);
                        if let Some(p) = playing {
                            ui.add(
                                egui::Label::new(RichText::new(&p.media.artist).weak()).truncate(),
                            );
                        }
                    });
                    toggle_favorite = ui
                        .add_enabled(
                            playing.is_some(),
                            egui::Button::new(if favorite { "♥" } else { "♡" }).frame(false),
                        )
                        .on_hover_text("Toggle favorite")
                        .clicked();
                });
                ui.horizontal(|ui| {
                    ui.add_space(((ui.available_width() - 118.0) * 0.5).max(0.0));
                    ui.spacing_mut().item_spacing.x = 4.0;
                    use taskbar::Command;
                    if icon(
                        ui,
                        Icon::Previous,
                        "Previous track",
                        buttons.previous,
                        false,
                    ) {
                        command = Some(Command::Previous);
                    }
                    let (play_icon, label) = if buttons.playing {
                        (Icon::Pause, "Pause")
                    } else {
                        (Icon::Play, "Play")
                    };
                    if icon(ui, play_icon, label, buttons.can_play, false) {
                        command = Some(Command::PlayPause);
                    }
                    if icon(ui, Icon::Next, "Next track", buttons.next, false) {
                        command = Some(Command::Next);
                    }
                    if icon(ui, Icon::Shuffle, "Shuffle", true, buttons.shuffle) {
                        command = Some(Command::Shuffle);
                    }
                });
                if let Some(p) = playing
                    && let Some(duration) = p.duration.filter(|d| !d.is_zero())
                {
                    seek = ui
                        .push_id(p.id, |ui| seek_bar(ui, p.sink.get_pos(), duration, None))
                        .inner;
                }
            };
            if class == egui::ViewportClass::Embedded {
                egui::Window::new("Mini player")
                    .open(&mut open)
                    .default_size([296.0, 344.0])
                    .show(ctx, content);
            } else if ctx.input(|i| i.viewport().close_requested()) {
                open = false;
            } else {
                egui::CentralPanel::default().show(ctx, &mut content);
            }
        });
        self.mini_player_open = open;
        if let Some(command) = command {
            self.run_transport_command(command, root);
        }
        if let Some(position) = seek {
            self.seek(position, root);
        }
        if toggle_favorite {
            self.toggle_favorite();
        }
    }
}
