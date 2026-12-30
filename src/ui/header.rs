use crate::*;
impl Player {
    pub(crate) fn compact_panels(&self, ctx: &egui::Context) -> bool {
        self.library.dock.is_none()
            && !self.lyrics_expanded
            && match self.library.compact_panels {
                1 => ctx.content_rect().width() < 940.,
                2 => true,
                _ => false,
            }
    }
    pub(crate) fn header(&mut self, root: &mut egui::Ui, ctx: &egui::Context) {
        let focus_search =
            ctx.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::K));
        let xp = self.display_theme().is_xp();
        egui::Panel::top("header").show_inside(root, |ui| {
            super::polish::band(ui, false);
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
            let mut name_rect = None;
            let mut panels_rect = None;
            let compact = self.compact_panels(ctx);
            brand.horizontal_centered(|ui| {
                if compact {
                    let controls = ui.horizontal(|ui| {
                        ui.spacing_mut().button_padding.x = 4.;
                        ui.spacing_mut().item_spacing.x = 3.;
                        for (i, label) in [(1, "Library"), (2, "Queue")] {
                            if i == 2
                                && (self.library.layout.inspector == layout::Panel::Hidden
                                    || self.dialogs.services.embedded.row.is_some())
                            {
                                continue;
                            }
                            let selected = self.dialogs.compact_panel == i;
                            if ui.selectable_label(selected, label).clicked() {
                                self.dialogs.compact_panel = if selected { 0 } else { i };
                            }
                        }
                    });
                    panels_rect = Some(controls.response.rect);
                    if show_update {
                        update_rect = Some(self.update_button(ui));
                    }
                    return;
                }
                let show_name = !show_update || ui.available_width() >= 224.;
                let size = if xp {
                    egui::vec2(26., 26.)
                } else {
                    egui::vec2(14., 18.)
                };
                let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                if self.library.dock.is_none() {
                    let hit = ui
                        .interact(
                            rect.expand2(egui::vec2(3., 7.)),
                            ui.id().with("sidebar toggle"),
                            egui::Sense::click(),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(if self.sidebar_hidden {
                            "Show sidebar"
                        } else {
                            "Hide sidebar"
                        });
                    panels_rect = Some(hit.rect);
                    if hit.clicked() {
                        self.sidebar_hidden = !self.sidebar_hidden;
                    }
                    if hit.hovered() || self.sidebar_hidden {
                        ui.painter().rect_filled(
                            rect.expand(3.),
                            5.,
                            ui.visuals().selection.bg_fill,
                        );
                    }
                }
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
                    let name = crate::branding::name(
                        self.theme_draft
                            .as_ref()
                            .filter(|_| {
                                self.dialogs.appearance_tab == settings::AppearanceTab::Header
                            })
                            .map_or(self.library.header_name.as_str(), |d| {
                                d.branding.title.as_str()
                            }),
                    );
                    let title = RichText::new(name)
                        .size(16.)
                        .family(super::polish::display(ui));
                    let width =
                        (ui.available_width() - if show_update { 115. } else { 0. }).max(1.);
                    ui.scope(|ui| {
                        ui.set_max_width(width);
                        let response = ui
                            .add(
                                egui::Label::new(if xp {
                                    title.color(egui::Color32::WHITE)
                                } else {
                                    title.strong()
                                })
                                .truncate()
                                .sense(egui::Sense::click()),
                            )
                            .on_hover_text("Edit header & icon");
                        name_rect = Some(response.rect);
                        if response.clicked() {
                            self.dialogs.settings_page = Some(settings::Page::Appearance);
                            self.dialogs.appearance_tab = settings::AppearanceTab::Header;
                        }
                    });
                }
                if show_update {
                    update_rect = Some(self.update_button(ui));
                }
            });
            let search_box = search_ui
                .horizontal_centered(|ui| self.online_box(ui, focus_search))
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
            if !cfg!(windows) {
                return;
            }
            // Reuse the native exclusion list instead of splitting rectangles every frame.
            let scale = ctx.pixels_per_point();
            let fallback = ctx.memory(|memory| {
                let dialogs = memory
                    .areas()
                    .visible_layer_ids()
                    .into_iter()
                    .filter(|layer| {
                        matches!(layer.order, egui::Order::Middle | egui::Order::Foreground)
                    })
                    .filter_map(|layer| memory.area_rect(layer.id));
                let controls = [search_box, action_box]
                    .into_iter()
                    .chain(name_rect)
                    .chain(panels_rect)
                    .chain(update_rect)
                    .chain(dialogs);
                if let Some(chrome) = &self.window_chrome {
                    chrome.set_caption(header, controls, scale);
                    None
                } else {
                    Some(window_chrome::drag_zones(header, controls))
                }
            });
            if let Some(zones) = fallback {
                for (i, rect) in zones.into_iter().enumerate() {
                    window_chrome::title_drag(ui, rect, i);
                }
            }
        });
    }
    fn update_button(&mut self, ui: &mut egui::Ui) -> egui::Rect {
        use update::State;
        let version = self.update_controls.version.as_deref().unwrap_or_default();
        let pending = self.update_controls.restart_requested;
        let hint = match self.updater {
            _ if crate::paths::appimage().is_some() => {
                "Open GitHub to download an updated AppImage."
            }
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
                let label = if crate::paths::appimage().is_some() {
                    "Releases"
                } else if pending {
                    "Updating…"
                } else {
                    "Update"
                };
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
        #[cfg(windows)]
        {
            let spotify = &mut self.dialogs.services.spotify_player;
            if spotify.active && !self.dialogs.services.embedded.spotify {
                let [mut left, mut center, mut right] = desk_sections(ui, 62., 190.);
                left.vertical_centered(|ui| {
                    ui.add_space(8.);
                    let s = &spotify.status;
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(if s.title.is_empty() {
                                "Spotify"
                            } else {
                                &s.title
                            })
                            .strong(),
                        )
                        .truncate(),
                    );
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(if spotify.message.is_empty() {
                                &s.artist
                            } else {
                                &spotify.message
                            })
                            .weak(),
                        )
                        .truncate(),
                    );
                });
                center.spacing_mut().interact_size.y = PLAYBACK_HEIGHT;
                center.horizontal_centered(|ui| {
                    ui.add_space(10.);
                    ui.spacing_mut().item_spacing.x = 3.;
                    if icon(ui, Icon::Stop, "Close Spotify", true, false) {
                        spotify.close();
                    }
                    if icon(
                        ui,
                        Icon::Previous,
                        "Previous on Spotify",
                        spotify.status.prev,
                        false,
                    ) {
                        spotify.command(-1);
                    }
                    if icon(
                        ui,
                        if spotify.status.playing {
                            Icon::Pause
                        } else {
                            Icon::Play
                        },
                        "Play / pause on Spotify",
                        spotify.status.toggle,
                        false,
                    ) {
                        spotify.command(0);
                    }
                    if icon(
                        ui,
                        Icon::Next,
                        "Next on Spotify",
                        spotify.status.next,
                        false,
                    ) {
                        spotify.command(1);
                    }
                    if icon(
                        ui,
                        Icon::Shuffle,
                        "Shuffle on Spotify",
                        spotify.status.can_shuffle,
                        spotify.status.shuffle,
                    ) {
                        spotify.command(2);
                    }
                });
                let volume = right
                    .horizontal_centered(|ui| {
                        if ui
                            .button(if spotify.shown {
                                "Hide Spotify"
                            } else {
                                "Show Spotify"
                            })
                            .clicked()
                        {
                            spotify.shown = !spotify.shown;
                        }
                        desk_volume(ui, &mut self.library.volume, self.library.muted)
                    })
                    .inner;
                if volume.speaker_clicked {
                    self.toggle_mute();
                } else if volume.response.changed() {
                    self.library.muted = false;
                    self.volume_adjusted();
                }
                return;
            }
            let current =
                if self.dialogs.services.embedded.row.is_none() && self.dialogs.services.web_open {
                    self.dialogs.services.web.track()
                } else {
                    None
                };
            if let Some((title, artist, playing)) = current {
                let [mut left, mut center, mut right] = desk_sections(ui, 62., 190.);
                left.vertical_centered(|ui| {
                    ui.add_space(8.);
                    ui.add(egui::Label::new(egui::RichText::new(title).strong()).truncate());
                    ui.add(egui::Label::new(egui::RichText::new(artist).weak()).truncate());
                });
                let mut action = None;
                center.horizontal_centered(|ui| {
                    ui.add_space(33.);
                    if icon(ui, Icon::Previous, "Previous in browser", true, false) {
                        action = Some(-1)
                    }
                    if icon(
                        ui,
                        if playing { Icon::Pause } else { Icon::Play },
                        "Play / pause in browser",
                        true,
                        false,
                    ) {
                        action = Some(0)
                    }
                    if icon(ui, Icon::Next, "Next in browser", true, false) {
                        action = Some(1)
                    }
                });
                right.horizontal_centered(|ui| {
                    ui.weak("Web Player");
                });
                if let Some(a) = action {
                    self.dialogs.services.web.transport(a);
                }
                return;
            }
        }
        let mut artist_filter = None;
        let buttons = self.taskbar_buttons();
        let active = self.transport_id().is_some();
        #[cfg(windows)]
        let ad = self.dialogs.services.embedded.spotify
            && self.dialogs.services.spotify_player.status.ad;
        #[cfg(not(windows))]
        let ad = false;
        let favorite = self.current_is_favorite();
        let remote = self
            .dialogs
            .services
            .embedded
            .row
            .and_then(|id| self.video_path(id))
            .and_then(crate::stream::media);
        #[cfg(windows)]
        let remote = remote.map(|mut song| {
            if self.dialogs.services.embedded.spotify
                && let Some(s) = self.dialogs.services.spotify_player.now()
            {
                song.title = s.title.clone();
                if !s.artist.is_empty() {
                    song.artist = s.artist.clone();
                }
            }
            song
        });
        let remote = if ad {
            Some(crate::stream::MediaTrack {
                title: "Advertisement".into(),
                ..Default::default()
            })
        } else {
            remote
        };
        // Reserve room for the speaker, volume rail and both view toggles at minimum width.
        // Preserve the full volume rail and reserve space for the optional
        // analyser before expanding the timeline on medium-sized windows.
        let side = if self.library.spectrum {
            222. + self.library.spectrum_width.clamp(60, 220) as f32
                + if self.library.dock.is_some() { 30. } else { 0. }
        } else {
            200.
        };
        let server_track = self
            .playing
            .as_ref()
            .and_then(|p| self.library.track_path(p.id))
            .is_some_and(|path| crate::stream::is_stream(path) && crate::stream::is_media(path));
        let side = side + if server_track { 150. } else { 0. };
        let center_width = (ui.available_width() - 2. * side).clamp(245.0, 440.0);
        let [mut track_ui, mut transport_ui, mut volume_ui] = desk_sections(ui, 62.0, center_width);
        let compact = volume_ui.available_width()
            < if self.library.dock.is_some() {
                360.
            } else {
                330.
            };
        if server_track && !compact {
            let mut rect = volume_ui.max_rect();
            rect.min.x += 10.;
            rect.set_width(120.);
            let mut sub = volume_ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("quality")
                    .max_rect(rect)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            self.stream_quality_menu(&mut sub, ctx, false);
            let mut rest = volume_ui.max_rect();
            rest.min.x = rect.right() + 3.;
            volume_ui = volume_ui.new_child(egui::UiBuilder::new().max_rect(rest));
        }
        let waveform = self.current_waveform(ctx);
        let mut destination = None;
        track_ui.horizontal_centered(|ui| {
            let start = ui.available_rect_before_wrap().min;
            let remote_cover = if ad { None } else { self.video_thumb(ctx) };
            if let Some(tex) = remote_cover {
                let side = if ui.available_width() > 200. {
                    46.
                } else {
                    34.
                };
                ui.add(egui::Image::new((tex, egui::Vec2::splat(side))).corner_radius(6.));
            } else if let Some(cover) = self.playing.as_ref().and_then(Playing::cover) {
                let texture = cover.texture(ctx);
                let size = texture.size_vec2();
                let side = if ui.available_width() > 200. {
                    46.
                } else {
                    34.
                };
                ui.add(
                    egui::Image::new((texture.id(), size * (side / size.x.max(size.y))))
                        .corner_radius(6.),
                );
            } else if ui.available_width() > 196. {
                let (r, _) = ui.allocate_exact_size(egui::vec2(44., 44.), egui::Sense::hover());
                let painter = ui.painter();
                if !ad
                    && let Some(title) = remote
                        .as_ref()
                        .map(|m| &m.title)
                        .or_else(|| self.playing.as_ref().map(|p| &p.media.title))
                {
                    super::polish::print_cover(painter, r, title);
                } else {
                    painter.rect_filled(r, 6., ui.visuals().panel_fill);
                    painter.circle_stroke(r.center(), 14., ui.visuals().window_stroke);
                    painter.circle_filled(r.center(), 6., ui.visuals().selection.bg_fill);
                    painter.circle_filled(r.center(), 1.8, ui.visuals().selection.stroke.color);
                }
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
                    if let Some((title, artist)) =
                        remote.as_ref().map(|m| (&m.title, &m.artist)).or_else(|| {
                            self.playing
                                .as_ref()
                                .map(|p| (&p.media.title, &p.media.artist))
                        })
                    {
                        transport_title(ui, title);
                        if ad {
                            #[cfg(windows)]
                            {
                                let web = &self.dialogs.services.spotify_player;
                                let remaining =
                                    web.status.duration.saturating_sub(web.status.position);
                                let label = if web.mute_ads {
                                    "Spotify · Muted"
                                } else {
                                    "Spotify"
                                };
                                if remaining > 0 && web.status.duration <= 120000 {
                                    ui.weak(format!("{label} · {}s", remaining.div_ceil(1000)));
                                } else {
                                    ui.weak(label);
                                }
                            }
                        } else if artist.is_empty() {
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
            if !ad && let Some(id) = self.transport_id() {
                // A hover-only region keeps the artist link and the heart independent.
                let rect = egui::Rect::from_min_max(
                    start,
                    egui::pos2(ui.min_rect().right(), ui.max_rect().bottom()),
                );
                let hit = ui.interact(
                    rect,
                    ui.id().with(("now-playing-menu", id)),
                    egui::Sense::hover(),
                );
                let open =
                    ui.rect_contains_pointer(rect) && ui.input(|i| i.pointer.secondary_clicked());
                egui::Popup::context_menu(&hit)
                    .open_memory(open.then_some(true.into()))
                    .show(|ui| {
                        ui.strong("Add to playlist");
                        ui.separator();
                        destination = super::playlist_destination::choose(ui, &self.library, None);
                    });
            }
            if active
                && !ad
                && ui
                    .add(crate::playlist_art::favorite_button(favorite, 16.))
                    .on_hover_text("Toggle favorite (F)")
                    .clicked()
            {
                self.toggle_favorite();
            }
        });
        if let Some(dest) = destination
            && let Some(id) = self.transport_id()
            && let Some(path) = self
                .library
                .track_path(id)
                .map(std::path::Path::to_path_buf)
                .or_else(|| self.discovery_favorite_path(id))
        {
            self.add_selected_songs(dest, vec![path], ctx);
        }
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
                let can_stop = active || self.video_pending();
                if icon(ui, Icon::Stop, "Stop (S)", can_stop, false) {
                    self.stop();
                }
                if icon(
                    ui,
                    Icon::Previous,
                    "Previous track (P)",
                    buttons.previous,
                    false,
                ) {
                    self.run_transport_command(crate::taskbar::Command::Previous, ctx);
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
                    self.run_transport_command(crate::taskbar::Command::PlayPause, ctx);
                }
                if xp {
                    ui.visuals_mut().selection.stroke.color = accent;
                }
                if icon(ui, Icon::Next, "Next track (N)", buttons.next, false) {
                    self.run_transport_command(crate::taskbar::Command::Next, ctx);
                }
                if icon(ui, Icon::Shuffle, "Shuffle (Ctrl+S)", true, buttons.shuffle) {
                    self.toggle_shuffle();
                }
                if server_track && compact {
                    self.stream_quality_menu(ui, ctx, true);
                }
            });
            if let host = &self.dialogs.services.embedded
                && let Some(id) = host.row
            {
                if host.duration.is_zero() {
                    ui.weak(if host.spotify {
                        "Spotify"
                    } else if host.video() {
                        "YouTube · press Play if needed"
                    } else {
                        "Starting SoundCloud…"
                    });
                } else {
                    #[cfg(windows)]
                    let allowed = !host.spotify
                        || (!ad
                            && (self.dialogs.services.spotify_player.status.can_seek
                                || self.dialogs.services.spotify_player.loading_track()));
                    #[cfg(not(windows))]
                    let allowed = true;
                    let response = ui.add_enabled_ui(allowed, |ui| {
                        ui.push_id(("seek", id), |ui| {
                            seek_bar(
                                ui,
                                host.display_position(),
                                host.duration,
                                waveform.as_deref(),
                            )
                        })
                        .inner
                    });
                    if !allowed {
                        response.response.on_disabled_hover_text(
                            "Spotify has disabled seeking for this playback.",
                        );
                    } else if let Some(target) = response.inner {
                        host.seek(target);
                    }
                }
            }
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
            let sc = self.dialogs.services.embedded.row.is_some();
            let volume = ui
                .add_enabled_ui(
                    sc || (remote.is_none() && self.software_volume_available()),
                    |ui| desk_volume(ui, &mut self.library.volume, self.library.muted),
                )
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
                let (rect, response) =
                    ui.allocate_exact_size(egui::vec2(width, 30.0), egui::Sense::hover());
                self.spectrum_view(ui, rect);
                if response.hovered() && self.spectrum.fps > 0. {
                    response.on_hover_text(format!("Spectrum · {:.0} FPS", self.spectrum.fps));
                }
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
        #[cfg(windows)]
        if self.dialogs.services.embedded.video() {
            self.waveforms.forget();
            return self.video_waveform();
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
        if matches!(self.library.spectrum_mode, Mode::Line | Mode::Oscilloscope) {
            let wave = self.library.spectrum_mode == Mode::Oscilloscope;
            let source: &[f32] = if wave {
                &self.spectrum.trace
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
            let ink = color.gamma_multiply(0.35 + 0.65 * level);
            match self.library.spectrum_mode {
                Mode::Mirror => painter.rect_filled(
                    egui::Rect::from_center_size(
                        egui::pos2(bar.center().x, rect.center().y),
                        bar.size(),
                    ),
                    bar.width() * 0.5,
                    ink,
                ),
                Mode::Dots => painter.circle_filled(
                    egui::pos2(
                        bar.center().x,
                        bar.top().clamp(rect.top() + 1., rect.bottom() - 1.),
                    ),
                    (slot * 0.34).clamp(0.8, 2.),
                    ink,
                ),
                _ => painter.rect_filled(bar, 0., ink),
            };
        }
    }

    /// Moves the bars on by the audio heard since the last frame.
    fn analyse_spectrum(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        let playing = self.playing.as_ref().filter(|p| !p.sink.is_paused());
        #[cfg(windows)]
        let video =
            self.dialogs.services.embedded.row.is_some() && self.dialogs.services.embedded.playing;
        #[cfg(not(windows))]
        let video = false;
        let active = playing.is_some() || video;
        if !active && self.spectrum.is_silent() {
            if self.spectrum_at.take().is_some() {
                self.spectrum.clear();
            }
            return;
        }
        // Windows uses the application frame clock. Other platforms use VSync.
        let interval = if self.library.spectrum_limit_30 {
            Duration::from_secs_f64(1. / 30.)
        } else {
            Duration::ZERO
        };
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
        self.spectrum.record_frame(seconds);
        let rate = playing.and_then(|p| p.sink.audible_window(&mut self.spectrum.window));
        #[cfg(windows)]
        let rate = rate.or_else(|| self.video_samples());
        match rate {
            Some(_) if self.library.spectrum_mode == visualize::Mode::Oscilloscope => {
                self.spectrum.animate_trace(seconds);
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
                self.spectrum.animate_trace(seconds);
                self.spectrum.fall(seconds)
            }
        }
        if active || !self.spectrum.is_silent() {
            if interval.is_zero() {
                ctx.request_repaint();
            } else {
                ctx.request_repaint_after(interval);
            }
        }
    }

    pub(crate) fn current_is_favorite(&mut self) -> bool {
        let Some(id) = self.transport_id() else {
            return false;
        };
        if let Some((cached, value)) = self.cached_favorite
            && cached == id
        {
            return value;
        }
        let favorite = self.library.is_favorite_id(id);
        let favorite = favorite
            || (self.library.track_path(id).is_none()
                && self
                    .video_path(id)
                    .is_some_and(|p| self.library.is_favorite(p)));
        self.cached_favorite = Some((id, favorite));
        favorite
    }

    pub(crate) fn header_actions(&mut self, ui: &mut egui::Ui) {
        use HeaderAction::*;
        const ADD: &[(&str, HeaderAction)] = &[
            ("Audio files", Files),
            ("Folder", Folder),
            ("Stream or radio address", Stream),
            ("Media servers…", MediaServers),
            ("Music services…", MusicServices),
        ];
        const TOOLS: &[(&str, HeaderAction)] = &[
            ("Undo playlist edit", Undo),
            ("Redo playlist edit", Redo),
            ("Undo last rename", UndoRename),
            ("Find duplicates…", Duplicates),
            ("Sleep timer…", Sleep),
            ("Large lyrics view", Lyrics),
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
            Some(MusicServices) => self.dialogs.services.open = true,
            Some(MediaServers) => self.open_media_servers(ui.ctx()),
            None => {}
        }
    }
}

impl Player {
    pub(crate) fn search_strip(
        ui: &mut egui::Ui,
        query: &mut String,
        online: bool,
        focus: bool,
    ) -> (egui::Rect, bool, bool) {
        let width = ui.available_width().min(if online { 356. } else { 342. });
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(width, if online { 36. } else { 32. }),
            egui::Sense::hover(),
        );
        let id = ui.make_persistent_id(("music-field", online));
        let active = focus || ui.memory(|m| m.has_focus(id));
        let visuals = ui.visuals();
        let ink = visuals.weak_text_color();
        let polished = super::polish::enabled(ui);
        let target = if active {
            1.
        } else if ui.rect_contains_pointer(rect) {
            0.34
        } else {
            0.
        };
        let t = if polished && ui.style().animation_time > 0. {
            ui.ctx().animate_value_with_time(
                id.with("highlight"),
                target,
                ui.style().animation_time,
            )
        } else {
            target
        };
        let stroke = if polished {
            egui::Stroke::new(
                1.0_f32,
                visuals
                    .window_stroke
                    .color
                    .lerp_to_gamma(visuals.selection.stroke.color, t),
            )
        } else if active {
            egui::Stroke::new(1_f32, visuals.selection.stroke.color)
        } else {
            visuals.window_stroke
        };
        ui.painter().rect(
            rect.shrink(0.5),
            if polished { rect.height() * 0.5 } else { 9. },
            if polished {
                visuals
                    .window_fill
                    .lerp_to_gamma(visuals.text_color(), 0.035 + t * 0.025)
            } else {
                visuals.window_fill
            },
            stroke,
            egui::StrokeKind::Inside,
        );
        if polished {
            super::polish::rim(ui, rect.shrink(1.), rect.height() * 0.5, 16);
            if t > 0. {
                ui.painter().rect_stroke(
                    rect.expand(1.),
                    rect.height() * 0.5,
                    egui::Stroke::new(
                        2.0_f32,
                        visuals.selection.stroke.color.gamma_multiply(t * 0.10),
                    ),
                    egui::StrokeKind::Middle,
                );
            }
        }
        let center = rect.left_center() + egui::vec2(16., -1.);
        let icon = egui::Stroke::new(1.35_f32, ink);
        ui.painter().circle_stroke(center, 4.6, icon);
        ui.painter().line_segment(
            [center + egui::vec2(3.2, 3.2), center + egui::vec2(6.7, 6.7)],
            icon,
        );
        let action = egui::Rect::from_center_size(
            rect.right_center() - egui::vec2(16., 0.),
            egui::vec2(26., 26.),
        );
        let mut area = rect.shrink2(egui::vec2(30., 4.));
        let hint = width > 248. && query.is_empty() && !active;
        if hint {
            area.max.x -= 28.;
        }
        let field = ui
            .place(
                area,
                egui::TextEdit::singleline(query)
                    .id(id)
                    .frame(egui::Frame::NONE)
                    .vertical_align(egui::Align::Center)
                    .margin(egui::Margin::ZERO)
                    .char_limit(if online { 120 } else { usize::MAX })
                    .desired_width(area.width())
                    .hint_text(if online {
                        "Songs or artists"
                    } else {
                        "Search this playlist"
                    }),
            )
            .on_hover_text(if online {
                "Search online · Ctrl+K · sc: SoundCloud · yt: YouTube Music"
            } else {
                "Filter this playlist · Ctrl+F · Try artist:beatles or rating GREATER 3"
            });
        if focus {
            field.request_focus();
        }
        let mut changed = field.changed();
        let mut submit = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if !query.is_empty() {
            if ui
                .place(action, egui::Button::new("×").frame(false))
                .on_hover_text("Clear search")
                .clicked()
            {
                query.clear();
                changed = true;
                field.request_focus();
            }
        } else if hint {
            ui.painter().text(
                rect.right_center() - egui::vec2(11., 0.),
                egui::Align2::RIGHT_CENTER,
                if online { "Ctrl+K" } else { "Ctrl+F" },
                egui::FontId::proportional(11.),
                ink,
            );
        }
        let magnifier = ui
            .interact(
                egui::Rect::from_center_size(center, egui::vec2(26., 26.)),
                id.with("submit"),
                egui::Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if magnifier.clicked() {
            if online && !query.trim().is_empty() {
                submit = true;
            } else {
                field.request_focus();
            }
        }
        (rect, changed, submit)
    }
}

#[cfg(all(test, windows))]
#[test]
fn search_text_and_placeholder_are_vertically_centered() {
    let ctx = egui::Context::default();
    for online in [false, true] {
        for mut query in [String::new(), "Test Suche".into()] {
            let label = if !query.is_empty() {
                "Test Suche"
            } else if online {
                "Songs or artists"
            } else {
                "Search this playlist"
            };
            let mut center = 0.;
            let output = ctx.run_ui(Default::default(), |root| {
                egui::CentralPanel::default().show_inside(root, |ui| {
                    center = Player::search_strip(ui, &mut query, online, false)
                        .0
                        .center()
                        .y;
                });
            });
            let y = output
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == label => {
                        Some(t.pos.y + t.galley.size().y * 0.5)
                    }
                    _ => None,
                })
                .expect("search label");
            assert!(
                (y - center).abs() <= 1.,
                "{label}: text {y}, center {center}"
            );
        }
    }
}

// Only scroll a clipped title after a deliberate hover. The artist link and
// the parent context menu retain their own hit targets.
fn transport_title(ui: &mut egui::Ui, title: &str) {
    let font = egui::FontId::new(
        egui::TextStyle::Body.resolve(ui.style()).size,
        super::polish::display(ui),
    );
    let color = ui.visuals().text_color();
    let g = ui
        .painter()
        .layout_no_wrap(title.to_owned(), font.clone(), color);
    let width = ui.available_width().max(1.);
    let (r, response) = ui.allocate_exact_size(egui::vec2(width, g.size().y), egui::Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, title));
    let overflow = g.size().x - width;
    let p = ui.painter_at(r);
    let id = response.id.with("long title");
    if overflow <= 0. {
        p.galley(r.min, g, color);
        return;
    }
    if ui.rect_contains_pointer(r) && ui.style().animation_time > 0. {
        let now = ui.input(|i| i.time);
        let key = egui::Id::new(title);
        let start = ui.data_mut(|d| {
            let state = d.get_temp_mut_or_insert_with(id, || (key, now));
            if state.0 != key {
                *state = (key, now);
            }
            state.1
        });
        let elapsed = (now - start) as f32;
        let x = ((elapsed - 0.45) * 41.).clamp(0., overflow);
        p.galley(r.min - egui::vec2(x, 0.), g, color);
        if elapsed < 0.45 {
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f32(0.45 - elapsed));
        } else if x < overflow {
            ui.ctx().request_repaint();
        }
    } else {
        ui.data_mut(|d| d.remove::<(egui::Id, f64)>(id));
        let mut job = egui::text::LayoutJob::simple_singleline(title.to_owned(), font, color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(width);
        p.galley(r.min, p.layout_job(job), color);
        response.on_hover_text(title);
    }
}
