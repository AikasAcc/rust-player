use crate::*;
impl Player {
    pub(crate) fn header(&mut self, ctx: &egui::Context) {
        let focus_search =
            ctx.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::K));
        let xp = self.display_theme().is_xp();
        egui::TopBottomPanel::top("header").show(ctx, |ui| {
            let [mut brand, mut search_ui, mut actions] =
                desk_sections(ui, 46.0, (ui.available_width() - 510.0).clamp(212.0, 356.0));
            let header = ui.max_rect().intersect(egui::Rect::from_min_max(
                egui::pos2(ui.clip_rect().left(), brand.max_rect().top()),
                egui::pos2(ui.clip_rect().right(), brand.max_rect().bottom()),
            ));
            if xp {
                let band = egui::Rect::from_min_max(
                    egui::pos2(ui.clip_rect().left(), header.top() - 2.0),
                    egui::pos2(ui.clip_rect().right(), header.bottom() + 2.0),
                );
                theme::gradient(
                    ui.painter(),
                    band,
                    &[
                        (0.0, [108, 174, 255]),
                        (0.09, [49, 134, 241]),
                        (0.52, [23, 100, 214]),
                        (0.93, [16, 83, 190]),
                        (1.0, [9, 61, 156]),
                    ],
                );
                search_ui.visuals_mut().window_fill = egui::Color32::WHITE;
                search_ui.visuals_mut().window_stroke.color = egui::Color32::from_rgb(10, 64, 158);
            }
            let show_update = self.update_controls.visible(&self.updater, &self.library);
            let mut update_rect = None;
            brand.horizontal_centered(|ui| {
                let show_name = !show_update || ui.available_width() >= 224.;
                let size = if xp {
                    egui::vec2(26., 26.)
                } else {
                    egui::vec2(14., 18.)
                };
                let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                let color = if xp {
                    ui.painter()
                        .circle_filled(rect.center(), 13., egui::Color32::WHITE);
                    ui.painter().circle_filled(
                        rect.center(),
                        11.5,
                        egui::Color32::from_rgb(54, 153, 49),
                    );
                    egui::Color32::WHITE
                } else {
                    ui.visuals().selection.stroke.color
                };
                if let Some(family) = fonts::brand_family(ctx) {
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        ">",
                        egui::FontId::new(if xp { 17. } else { 18. }, family),
                        color,
                    );
                } else {
                    let center = rect.center();
                    ui.painter().add(egui::Shape::line(
                        vec![
                            center + egui::vec2(-2.5, -5.),
                            center + egui::vec2(2.5, 0.),
                            center + egui::vec2(-2.5, 5.),
                        ],
                        egui::Stroke::new(2.8_f32, color),
                    ));
                }
                if show_name {
                    let title = RichText::new("Rust Player").size(16.);
                    ui.label(if xp {
                        title.color(egui::Color32::WHITE)
                    } else {
                        title.strong()
                    });
                }
                if show_update {
                    update_rect = Some(self.update_button(ui));
                }
            });
            let search_box = search_ui
                .horizontal_centered(|ui| {
                    egui::Frame::new()
                        .fill(ui.visuals().window_fill)
                        .stroke(ui.visuals().window_stroke)
                        .corner_radius(9)
                        .inner_margin(egui::Margin::symmetric(10, 5))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let (rect, _) = ui.allocate_exact_size(
                                    egui::vec2(14.0, 14.0),
                                    egui::Sense::hover(),
                                );
                                let center = rect.center() - egui::vec2(1.0, 1.0);
                                let stroke =
                                    egui::Stroke::new(1.0_f32, ui.visuals().weak_text_color());
                                ui.painter().circle_stroke(center, 4.0, stroke);
                                ui.painter().line_segment(
                                    [center + egui::vec2(3.0, 3.0), center + egui::vec2(6.0, 6.0)],
                                    stroke,
                                );
                                let search = ui
                                    .add(
                                        egui::TextEdit::singleline(&mut self.track_search)
                                            .frame(false)
                                            .desired_width((ui.available_width() - 57.0).max(80.0))
                                            .hint_text("Search tracks"),
                                    )
                                    .on_hover_text(
                                        "Search fields: artist:beatles album:\"help!\" \
                                         -album:live OR file:flac.\n\
                                         Conditions: artist HAS beatles AND (date AFTER 1965 \
                                         OR playcount GREATER 3) SORT BY title.\n\
                                         Ctrl+K to focus.",
                                    );
                                if search.changed() {
                                    self.lyrics_expanded = false;
                                    let wait = Duration::from_millis(80);
                                    self.search_deadline = Some(Instant::now() + wait);
                                    ctx.request_repaint_after(wait);
                                }
                                if focus_search {
                                    self.lyrics_expanded = false;
                                    search.request_focus();
                                }
                                if self.track_search.is_empty() {
                                    ui.label(RichText::new("Ctrl K").small().weak());
                                } else if ui
                                    .small_button("×")
                                    .on_hover_text("Clear search")
                                    .clicked()
                                {
                                    self.track_search.clear();
                                }
                            });
                        })
                        .response
                        .rect
                })
                .inner;
            let action_box = actions
                .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if cfg!(windows) {
                        window_chrome::buttons(ui, xp);
                        ui.separator();
                    }
                    self.header_actions(ui);
                    ui.min_rect()
                })
                .inner;
            // Dialogs (artwork, properties, …) drawn over the header last frame.
            let dialogs: Vec<egui::Rect> = ctx.memory(|memory| {
                memory
                    .areas()
                    .visible_layer_ids()
                    .into_iter()
                    .filter(|layer| {
                        matches!(layer.order, egui::Order::Middle | egui::Order::Foreground)
                    })
                    .filter_map(|layer| memory.area_rect(layer.id))
                    .collect()
            });
            let zones = window_chrome::drag_zones(
                header,
                [search_box, action_box]
                    .into_iter()
                    .chain(update_rect)
                    .chain(dialogs),
            );
            if let Some(chrome) = &self.window_chrome {
                chrome.set_captions(zones, ctx.pixels_per_point());
            } else if cfg!(windows) {
                for (i, rect) in zones.into_iter().enumerate() {
                    ui.push_id(i, |ui| window_chrome::title_drag(ui, rect));
                }
            }
        });
    }
    fn update_button(&mut self, ui: &mut egui::Ui) -> egui::Rect {
        use update::State;
        let version = self.update_controls.version.as_deref().unwrap_or_default();
        let pending = self.update_controls.restart_requested;
        let hint = match self.updater {
            State::Downloading(_) if pending => "Verifying the download. Rust Player will restart.",
            State::Downloading(_) => "Downloading in the background. Click to restart when ready.",
            State::Ready(_) => "Install the verified update and restart now.",
            _ => "Download, verify and restart Rust Player.",
        };
        let visuals = ui.visuals();
        let accent = visuals.selection.stroke.color;
        let fill = visuals.panel_fill.lerp_to_gamma(accent, 0.14);
        let mut clicked = false;
        let mut dismiss = false;
        let frame = egui::Frame::new()
            .fill(fill)
            .corner_radius(8)
            .inner_margin(2)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 0.;
                ui.spacing_mut().button_padding = egui::vec2(6., 3.);
                let label = if pending { "Updating…" } else { "Update" };
                clicked = ui
                    .add_enabled(
                        !pending,
                        egui::Button::new(RichText::new(label).color(accent)).frame(false),
                    )
                    .on_hover_text(format!("{version} · {hint}"))
                    .clicked();
                dismiss = ui
                    .add(
                        egui::Button::new("×")
                            .frame(false)
                            .min_size(egui::vec2(21., 21.)),
                    )
                    .on_hover_text("Hide this version. Update settings stay unchanged.")
                    .clicked();
            });
        if dismiss {
            self.library.dismissed_update = self.update_controls.version.clone();
            self.persist_library(false);
        } else if clicked {
            self.update_now(ui.ctx());
        }
        frame.response.rect
    }

    pub(crate) fn transport(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let xp = self.display_theme().is_xp();
        if xp {
            let rect = ui.max_rect().expand2(egui::vec2(11.0, 7.0));
            theme::gradient(
                ui.painter(),
                rect,
                &[
                    (0.0, [170, 190, 213]),
                    (0.035, [255, 255, 251]),
                    (0.5, [248, 247, 237]),
                    (1.0, [231, 228, 210]),
                ],
            );
        }
        let mut artist_filter = None;
        let buttons = self.taskbar_buttons();
        let active = self.playing.is_some();
        // Reserve room for the speaker, volume rail and both view toggles at minimum width.
        // Preserve the full volume rail and reserve space for the optional
        // analyser before expanding the timeline on medium-sized windows.
        let side = if self.library.spectrum {
            222. + self.library.spectrum_width.clamp(60, 220) as f32
                + if self.library.dock.is_some() { 30. } else { 0. }
        } else {
            200.
        };
        let center_width = (ui.available_width() - 2. * side).clamp(245.0, 440.0);
        let [mut track_ui, mut transport_ui, mut volume_ui] = desk_sections(ui, 62.0, center_width);
        let waveform = self.current_waveform(ctx);
        track_ui.horizontal_centered(|ui| {
            if let Some(cover) = self.playing.as_ref().and_then(Playing::cover) {
                let size = cover.texture.size_vec2();
                let side = if ui.available_width() > 200. {
                    46.
                } else {
                    34.
                };
                ui.add(
                    egui::Image::new((cover.texture.id(), size * (side / size.x.max(size.y))))
                        .corner_radius(6.),
                );
            } else if ui.available_width() > 196. {
                let (r, _) = ui.allocate_exact_size(egui::vec2(44., 44.), egui::Sense::hover());
                let painter = ui.painter();
                painter.rect_filled(r, 6., ui.visuals().panel_fill);
                painter.circle_stroke(r.center(), 14., ui.visuals().window_stroke);
                painter.circle_filled(r.center(), 6., ui.visuals().selection.bg_fill);
                painter.circle_filled(r.center(), 1.8, ui.visuals().selection.stroke.color);
            }
            let label_width = (ui.available_width() - 32.0).max(35.0);
            ui.allocate_ui_with_layout(
                egui::vec2(
                    label_width,
                    if active {
                        ui.text_style_height(&egui::TextStyle::Body)
                            + ui.text_style_height(&egui::TextStyle::Small) * 1.3
                            + 3.
                    } else {
                        ui.text_style_height(&egui::TextStyle::Body)
                    },
                ),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_max_width(label_width);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    if let Some(playing) = &self.playing {
                        ui.add(
                            egui::Label::new(RichText::new(&playing.media.title).strong())
                                .truncate(),
                        )
                        .on_hover_text(&playing.media.title);
                        let artist = &playing.media.artist;
                        if artist.is_empty() {
                            ui.weak("Unknown artist");
                        } else {
                            let font = egui::TextStyle::Small.resolve(ui.style());
                            let (rect, _) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), font.size * 1.3),
                                egui::Sense::hover(),
                            );
                            let active =
                                search::query_has_clause(&self.track_search, "artist", artist);
                            if artist_filter_link(
                                ui,
                                rect,
                                artist,
                                artist,
                                active,
                                egui::Id::new("transport-artist-filter"),
                                ArtistLinkStyle {
                                    font,
                                    align: egui::Align::Min,
                                },
                            ) {
                                artist_filter = Some(artist.clone());
                            }
                        }
                    } else {
                        ui.weak("Nothing playing");
                    }
                },
            );
            if active
                && ui
                    .add_enabled(
                        active,
                        egui::Button::new(if self.current_is_favorite() {
                            "♥"
                        } else {
                            "♡"
                        })
                        .frame(false),
                    )
                    .on_hover_text("Toggle favorite (F)")
                    .clicked()
            {
                self.toggle_favorite();
            }
        });
        if let Some(artist) = artist_filter {
            self.lyrics_expanded = false;
            self.track_search = search::toggle_clause(&self.track_search, "artist", &artist);
        }
        transport_ui.vertical_centered(|ui| {
            ui.spacing_mut().item_spacing.y = 4.;
            if !active {
                ui.add_space(10.);
            }
            // egui places earlier buttons before it sees the taller Play button.
            // Reserve the entire row up front so every icon has the same axis.
            ui.spacing_mut().interact_size.y = PLAYBACK_HEIGHT;
            ui.horizontal(|ui| {
                // Equal gutters keep the central play/pause control above the timeline.
                ui.add_space(((ui.available_width() - 156.) * 0.5 - 2.).max(0.));
                ui.spacing_mut().item_spacing.x = 3.0;
                if icon(ui, Icon::Stop, "Stop (S)", active, false) {
                    self.stop();
                }
                if icon(
                    ui,
                    Icon::Previous,
                    "Previous track (P)",
                    buttons.previous,
                    false,
                ) {
                    self.previous(ctx);
                }
                let show_pause = buttons.playing;
                let accent = ui.visuals().selection.stroke.color;
                if xp {
                    ui.visuals_mut().selection.stroke.color = egui::Color32::from_rgb(40, 139, 43);
                }
                if icon(
                    ui,
                    if show_pause { Icon::Pause } else { Icon::Play },
                    if show_pause {
                        "Pause (Space)"
                    } else {
                        "Play (Space)"
                    },
                    buttons.can_play,
                    false,
                ) {
                    if show_pause {
                        self.pause();
                    } else {
                        self.resume(ctx);
                    }
                }
                if xp {
                    ui.visuals_mut().selection.stroke.color = accent;
                }
                if icon(ui, Icon::Next, "Next track (N)", buttons.next, false) {
                    self.step(1, ctx);
                }
                if icon(
                    ui,
                    Icon::Shuffle,
                    "Shuffle (Ctrl+S)",
                    true,
                    self.library.shuffle,
                ) {
                    self.toggle_shuffle();
                }
            });
            if let Some(playing) = &self.playing {
                let elapsed = playing.sink.get_pos();
                if let Some(duration) = playing.duration.filter(|d| !d.is_zero()) {
                    let target = ui
                        .push_id(("seek", playing.id), |ui| {
                            seek_bar(ui, elapsed, duration, waveform.as_deref())
                        })
                        .inner;
                    if let Some(target) = target {
                        self.seek(target, ctx);
                    }
                } else {
                    ui.weak(time(elapsed));
                }
            }
        });
        volume_ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            if icon(
                ui,
                Icon::MiniPlayer,
                "Floating mini player",
                true,
                self.mini_player_open,
            ) {
                self.mini_player_open = !self.mini_player_open;
            }
            if self.library.dock.is_some()
                && icon(
                    ui,
                    Icon::Layout,
                    "Edit layout: move, add and close panels",
                    !self.lyrics_expanded,
                    self.dock.editing,
                )
            {
                self.dock.editing = !self.dock.editing;
            }
            if icon(ui, Icon::Lyrics, "Show lyrics", true, self.lyrics_expanded) {
                self.lyrics_expanded = !self.lyrics_expanded;
            }
            let volume = ui
                .add_enabled_ui(self.software_volume_available(), |ui| {
                    desk_volume(ui, &mut self.library.volume, self.library.muted)
                })
                .inner;
            if volume.speaker_clicked {
                self.toggle_mute();
            } else if volume.response.changed() {
                self.library.muted = false;
                self.volume_adjusted();
            }
            if self.library.spectrum && ui.available_width() >= 64.0 {
                ui.add_space(8.0);
                let width = (ui.available_width() - 8.0)
                    .min(self.library.spectrum_width.clamp(60, 220) as f32);
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(width, 30.0), egui::Sense::hover());
                self.spectrum_view(ui, rect);
            }
        });
    }

    /// The waveform of the playing track for the seekbar, if it is wanted
    /// and ready.
    fn current_waveform(&mut self, ctx: &egui::Context) -> Option<std::sync::Arc<[u8]>> {
        if !self.library.waveform_seekbar {
            self.waveforms.forget();
            return None;
        }
        let Some(path) = self
            .playing
            .as_ref()
            .and_then(|p| self.library.track_path(p.id))
        else {
            self.waveforms.forget();
            return None;
        };
        self.waveforms.get(path, ctx)
    }

    pub(crate) fn spectrum_view(&mut self, ui: &egui::Ui, rect: egui::Rect) {
        if rect.width() < 2.
            || rect.height() < 2.
            || !ui.is_rect_visible(rect)
            || ui.input(|i| i.viewport().minimized == Some(true))
        {
            return;
        }
        let pass = ui.ctx().cumulative_pass_nr();
        if self.spectrum_pass != pass {
            self.spectrum_pass = pass;
            self.analyse_spectrum(ui.ctx());
        }
        let color = self
            .library
            .spectrum_color
            .map_or(ui.visuals().selection.stroke.color, |[r, g, b]| {
                egui::Color32::from_rgb(r, g, b)
            });
        let slot = rect.width() / visualize::BANDS as f32;
        let painter = ui.painter_at(rect);
        use visualize::Mode;
        if self.library.spectrum_mode != Mode::Bars {
            let wave = self.library.spectrum_mode == Mode::Oscilloscope;
            let source: &[f32] = if wave {
                &self.spectrum.window
            } else {
                &self.spectrum.levels
            };
            let count = source.len().min(rect.width().max(2.) as usize);
            if count >= 2 {
                let points = (0..count)
                    .map(|i| {
                        let level = source[i * (source.len() - 1) / (count - 1)];
                        let y = if wave { 0.5 + level * 0.46 } else { level };
                        egui::pos2(
                            rect.left() + rect.width() * i as f32 / (count - 1) as f32,
                            rect.bottom() - 1. - y.clamp(0., 1.) * (rect.height() - 2.),
                        )
                    })
                    .collect();
                painter.add(egui::Shape::line(points, egui::Stroke::new(1.5_f32, color)));
            }
            return;
        }
        for (band, level) in self.spectrum.levels.iter().enumerate() {
            let height = (level * rect.height()).max(1.0);
            let left = rect.left() + band as f32 * slot;
            let bar = egui::Rect::from_min_max(
                egui::pos2(left, rect.bottom() - height),
                egui::pos2(left + (slot - 1.0).max(1.0), rect.bottom()),
            );
            painter.rect_filled(bar, 0.0, color.gamma_multiply(0.35 + 0.65 * level));
        }
    }

    /// Moves the bars on by the audio heard since the last frame.
    fn analyse_spectrum(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        let playing = self.playing.as_ref().filter(|p| !p.sink.is_paused());
        if playing.is_none() && self.spectrum.is_silent() {
            if self.spectrum_at.take().is_some() {
                self.spectrum.clear();
            }
            return;
        }
        let interval =
            Duration::from_secs_f64(1. / if self.library.spectrum_fast { 60. } else { 30. });
        if let Some(last) = self.spectrum_at
            && let Some(remaining) = interval.checked_sub(now.duration_since(last))
            && !remaining.is_zero()
        {
            ctx.request_repaint_after(remaining);
            return;
        }
        let seconds = self
            .spectrum_at
            .replace(now)
            .map_or(0.0, |at| (now - at).as_secs_f32().min(0.25));
        match playing.and_then(|p| p.sink.audible_window(&mut self.spectrum.window)) {
            Some(_) if self.library.spectrum_mode == visualize::Mode::Oscilloscope => {
                self.spectrum.levels.fill(0.)
            }
            Some(rate) => self.spectrum.analyse(
                rate,
                if self.library.spectrum_smooth {
                    seconds * 0.55
                } else {
                    seconds
                },
            ),
            None => {
                self.spectrum.window.fill(0.);
                self.spectrum.fall(seconds)
            }
        }
        if playing.is_some() || !self.spectrum.is_silent() {
            ctx.request_repaint_after(interval);
        }
    }

    pub(crate) fn current_is_favorite(&mut self) -> bool {
        let Some(playing) = &self.playing else {
            return false;
        };
        if let Some((id, value)) = self.cached_favorite
            && id == playing.id
        {
            return value;
        }
        let favorite = self.library.is_favorite_id(playing.id);
        self.cached_favorite = Some((playing.id, favorite));
        favorite
    }

    pub(crate) fn header_actions(&mut self, ui: &mut egui::Ui) {
        use HeaderAction::*;
        const ADD: &[(&str, HeaderAction)] = &[
            ("Audio files", Files),
            ("Folder", Folder),
            ("Stream or radio address", Stream),
        ];
        const TOOLS: &[(&str, HeaderAction)] = &[
            ("Undo playlist edit", Undo),
            ("Redo playlist edit", Redo),
            ("Undo last rename", UndoRename),
            ("Find duplicates…", Duplicates),
            ("Sleep timer…", Sleep),
            ("Large lyrics view", Lyrics),
            ("Media servers…", MediaServers),
            ("Rip audio CD…", RipCd),
            ("Theme editor", Theme),
            ("Plugins", Plugins),
            ("Discord", Discord),
            ("GitHub", GitHub),
        ];
        let mut selection = None;
        if ui.available_width() >= 185.0 {
            if ui.button("Settings").clicked() {
                selection = Some(Settings);
            }
            for (name, items) in [("Add…", ADD), ("Tools", TOOLS)] {
                ui.menu_button(name, |ui| {
                    super::navigation::menu(ui);
                    for &(label, action) in items {
                        if ui.button(label).clicked() {
                            selection = Some(action);
                            ui.close();
                        }
                    }
                });
            }
        } else {
            ui.menu_button("Menu", |ui| {
                super::navigation::menu(ui);
                for &(label, action) in [("Settings", Settings)].iter().chain(ADD).chain(TOOLS) {
                    if ui.button(label).clicked() {
                        selection = Some(action);
                        ui.close();
                    }
                }
            });
        }
        match selection {
            Some(Settings) => {
                self.dialogs
                    .settings_page
                    .get_or_insert_with(settings::Page::default);
            }
            Some(Files) => {
                if let Some(files) = rfd::FileDialog::new()
                    .add_filter("Audio and CUE sheets", &library::dialog_extensions(true))
                    .pick_files()
                {
                    self.import(files, ui.ctx());
                }
            }
            Some(Folder) => {
                if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                    self.import(vec![folder], ui.ctx());
                }
            }
            Some(Stream) => {
                self.dialogs
                    .stream_entry
                    .get_or_insert_with(crate::StreamEntry::default);
            }
            Some(Sleep) => self.sleep.open = true,
            Some(Duplicates) => self.finder.open = true,
            Some(Theme) => self.open_theme_editor(),
            Some(Plugins) => self.dialogs.plugins_open = true,
            Some(Discord) => self.dialogs.discord_settings = true,
            Some(GitHub) => ui
                .ctx()
                .open_url(egui::OpenUrl::new_tab(crate::PROJECT_URL)),
            Some(Undo) => self.undo_edit(),
            Some(Redo) => self.redo_edit(),
            Some(UndoRename) => self.undo_last_rename(ui.ctx()),
            Some(Lyrics) => self.lyrics_expanded = true,
            Some(RipCd) => self.open_rip_dialog(ui.ctx()),
            Some(MediaServers) => self.open_media_servers(ui.ctx()),
            None => {}
        }
    }
}
