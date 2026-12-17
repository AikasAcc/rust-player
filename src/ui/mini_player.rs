use crate::*;

const HIDE_AFTER: f64 = 2.5;

fn control_panel(art: egui::Rect, seekable: bool) -> egui::Rect {
    let height = if seekable { 80. } else { 56. };
    let size = egui::vec2(
        (art.width() - 20.).clamp(1., 300.),
        (art.height() - 20.).clamp(1., height),
    );
    egui::Rect::from_center_size(
        art.center_bottom() - egui::vec2(0., 10. + size.y / 2.),
        size,
    )
}

impl Player {
    pub(crate) fn mini_player(&mut self, root: &egui::Context) {
        let viewport = egui::ViewportId::from_hash_of("rust-player-mini");
        let builder = egui::ViewportBuilder::default()
            .with_title("Rust Player · Mini player")
            .with_inner_size([318.0, 380.0])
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
                let footer = 24.
                    + ui.text_style_height(&egui::TextStyle::Body)
                    + 3. * ui.spacing().item_spacing.y;
                let size = egui::vec2(
                    ui.available_width(),
                    (ui.available_height() - footer).max(32.0),
                );
                let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                let v = ui.visuals();
                let accent = v.selection.stroke.color;
                ui.painter()
                    .rect_filled(rect, 12., v.window_fill.lerp_to_gamma(accent, 0.12));
                if let Some(art) = playing.and_then(Playing::cover) {
                    let size = art.texture.size_vec2();
                    let factor = ((rect.width() - 12.).max(1.) / size.x)
                        .min((rect.height() - 12.).max(1.) / size.y);
                    egui::Image::new(&art.texture).corner_radius(9.).paint_at(
                        ui,
                        egui::Rect::from_center_size(rect.center(), size * factor),
                    );
                } else {
                    let radius = rect.width().min(rect.height()) * 0.36;
                    let p = ui.painter();
                    p.circle_filled(rect.center(), radius, egui::Color32::from_rgb(24, 25, 27));
                    for i in 0..7 {
                        p.circle_stroke(
                            rect.center(),
                            radius * (0.47 + i as f32 * 0.078),
                            egui::Stroke::new(1.0_f32, egui::Color32::from_white_alpha(20)),
                        );
                    }
                    p.circle_filled(rect.center(), radius * 0.36, accent);
                    p.circle_filled(rect.center(), radius * 0.06, ui.visuals().panel_fill);
                }
                ui.add_space(5.0);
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
                            )
                            .on_hover_text(&p.media.artist);
                        }
                    });
                    toggle_favorite = ui
                        .add_enabled(
                            playing.is_some(),
                            egui::Button::new(
                                RichText::new(if favorite { "♥" } else { "♡" })
                                    .size(19.)
                                    .color(if favorite {
                                        ui.visuals().selection.stroke.color
                                    } else {
                                        ui.visuals().text_color()
                                    }),
                            )
                            .frame(false),
                        )
                        .on_hover_text("Toggle favorite")
                        .clicked();
                });
                let duration = playing.and_then(|p| p.duration).filter(|d| !d.is_zero());
                let panel = control_panel(rect, duration.is_some());
                let now = ui.input(|i| i.time);
                let key = ui.id().with("last mini interaction");
                let over_controls = ui.rect_contains_pointer(panel);
                let active = over_controls
                    || ui.input(|i| {
                        i.pointer.any_down()
                            || i.pointer.delta() != egui::Vec2::ZERO
                            || !i.keys_down.is_empty()
                    })
                    || ui.memory(|m| m.focused().is_some())
                    || egui::Popup::is_any_open(ui.ctx());
                let elapsed = ui.data_mut(|d| {
                    let last = d.get_temp_mut_or_insert_with(key, || now);
                    if active {
                        *last = now;
                    }
                    now - *last
                });
                let show = self.library.mini_always_show || elapsed < HIDE_AFTER;
                // Even a paused viewport needs a wake-up after its last input.
                if show && !self.library.mini_always_show && !over_controls {
                    ui.ctx()
                        .request_repaint_after(Duration::from_secs_f64(HIDE_AFTER - elapsed));
                }
                let alpha = if self.library.reduce_motion {
                    if show { 1. } else { 0. }
                } else {
                    ui.ctx()
                        .animate_bool_with_time(key.with("fade"), show, 0.14)
                };
                if alpha > 0. {
                    let mut controls =
                        ui.new_child(egui::UiBuilder::new().max_rect(panel.shrink(6.)));
                    controls.set_opacity(alpha);
                    controls.spacing_mut().item_spacing.y = 5.;
                    let ui = &mut controls;
                    ui.painter().rect_filled(
                        panel,
                        10.,
                        ui.visuals().window_fill.gamma_multiply(0.94),
                    );
                    ui.painter().rect_stroke(
                        panel,
                        10.,
                        egui::Stroke::new(
                            1.0_f32,
                            accent.gamma_multiply(if over_controls { 0.52 } else { 0.18 }),
                        ),
                        egui::StrokeKind::Inside,
                    );
                    ui.spacing_mut().interact_size.y = PLAYBACK_HEIGHT;
                    ui.add_space(if duration.is_some() { 5. } else { 4. });
                    ui.horizontal(|ui| {
                        ui.add_space(((ui.available_width() - 129.0) * 0.5).max(0.0));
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
                        && let Some(duration) = duration
                    {
                        seek = ui
                            .push_id(p.id, |ui| seek_bar(ui, p.sink.get_pos(), duration, None))
                            .inner;
                    }
                }
            };
            if class == egui::ViewportClass::Embedded {
                egui::Window::new("Mini player")
                    .open(&mut open)
                    .default_size([318.0, 380.0])
                    .show(ctx, content);
            } else if ctx
                .input(|i| i.viewport().close_requested() || i.key_pressed(egui::Key::Escape))
            {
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

#[test]
fn mini_controls_fit_and_stay_centered() {
    for size in [[232., 140.], [302., 298.], [700., 500.]] {
        let r = egui::Rect::from_min_size(egui::pos2(5., 3.), size.into());
        for seekable in [false, true] {
            let controls = control_panel(r, seekable);
            assert!(r.contains_rect(controls));
            assert_eq!(controls.center().x, r.center().x);
            assert_eq!(r.bottom() - controls.bottom(), 10.);
            assert!(controls.width() >= 141.);
            assert_eq!(controls.height(), if seekable { 80. } else { 56. });
        }
    }
}
