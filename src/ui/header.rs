use crate::*;
impl Player {
    pub(crate) fn header(&mut self, ctx: &egui::Context) {
        let focus_search =
            ctx.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::K));
        egui::TopBottomPanel::top("header").show(ctx, |ui| {
            let [mut brand, mut search_ui, mut actions] = desk_sections(ui, 48.0, 244.0);
            let header = ui.max_rect().intersect(egui::Rect::from_min_max(
                egui::pos2(ui.clip_rect().left(), brand.max_rect().top()),
                egui::pos2(ui.clip_rect().right(), brand.max_rect().bottom()),
            ));
            brand.horizontal_centered(|ui| {
                let (mark, family) = fonts::brand_mark();
                ui.label(
                    RichText::new(mark)
                        .font(egui::FontId::new(18.0, family))
                        .color(ui.visuals().selection.stroke.color),
                );
                ui.strong("Rust Player");
            });
            let search_box = search_ui
                .horizontal_centered(|ui| {
                    egui::Frame::new()
                        .fill(ui.visuals().window_fill)
                        .stroke(ui.visuals().window_stroke)
                        .corner_radius(4)
                        .inner_margin(egui::Margin::symmetric(7, 2))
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
                                            .desired_width(142.0)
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
                        window_chrome::buttons(ui);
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
                [search_box, action_box].into_iter().chain(dialogs),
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
    pub(crate) fn transport(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let mut artist_filter = None;
        let buttons = self.taskbar_buttons();
        let active = self.playing.is_some();
        // Reserve room for the speaker, volume rail and both view toggles at minimum width.
        let center_width = (ui.available_width() - 400.0).clamp(245.0, 440.0);
        let [mut track_ui, mut transport_ui, mut volume_ui] = desk_sections(ui, 56.0, center_width);
        let waveform = self.current_waveform(ctx);
        track_ui.horizontal_centered(|ui| {
            if let Some(cover) = self.playing.as_ref().and_then(Playing::cover) {
                let size = cover.texture.size_vec2();
                ui.add(egui::Image::new((
                    cover.texture.id(),
                    size * (35.0 / size.x.max(size.y)),
                )));
            }
            let label_width = (ui.available_width() - 32.0).max(35.0);
            ui.allocate_ui_with_layout(
                egui::vec2(label_width, 34.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_max_width(label_width);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    if let Some(playing) = &self.playing {
                        ui.add(
                            egui::Label::new(RichText::new(&playing.media.title).strong())
                                .truncate(),
                        );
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
            if ui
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
            ui.horizontal(|ui| {
                // Equal gutters keep the central play/pause control above the timeline.
                ui.add_space((ui.available_width() - 158.0).max(0.0) * 0.5);
                ui.spacing_mut().item_spacing.x = 2.0;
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
                let width = (ui.available_width() - 8.0).min(150.0);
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
        let id = self.playing.as_ref()?.id;
        let path = self.library.track_path(id)?.to_path_buf();
        self.waveforms.get(&path, ctx)
    }

    pub(crate) fn spectrum_view(&mut self, ui: &egui::Ui, rect: egui::Rect) {
        let pass = ui.ctx().cumulative_pass_nr();
        if self.spectrum_pass != pass {
            self.spectrum_pass = pass;
            self.analyse_spectrum(ui.ctx());
        }
        let color = ui.visuals().selection.stroke.color;
        let slot = rect.width() / visualize::BANDS as f32;
        let painter = ui.painter_at(rect);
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
        let seconds = self
            .spectrum_at
            .replace(now)
            .map_or(0.0, |at| (now - at).as_secs_f32().min(0.25));
        let playing = self.playing.as_ref().filter(|p| !p.sink.is_paused());
        match playing.and_then(|p| p.sink.audible_window(&mut self.spectrum.window)) {
            Some(rate) => self.spectrum.analyse(rate, seconds),
            None => self.spectrum.fall(seconds),
        }
        if playing.is_some() || !self.spectrum.is_silent() {
            // About 30 frames a second, only while the bars move.
            ctx.request_repaint_after(Duration::from_millis(33));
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
