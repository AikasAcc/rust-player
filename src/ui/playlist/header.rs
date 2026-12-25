use super::*;

impl Player {
    pub(super) fn playlist_header(
        &mut self,
        ui: &mut egui::Ui,
        list: usize,
        requested_sort: Option<Sort>,
        background: &background::Settings,
        polished: bool,
        running: bool,
    ) -> bool {
        let ctx = &ui.ctx().clone();
        let showcase = polished
            && self.library.playlist_art.header
            && ui.available_width() >= 484.
            && ui.available_height() >= 382.
            && ui.text_style_height(&egui::TextStyle::Button) < 19.;
        let current = showcase
            && self
                .transport_id()
                .and_then(|id| self.library.locate(id))
                .is_some_and(|(l, _)| l == list);
        let is_playing = current && running;
        let mut play = false;
        let mut shuffle_click = false;
        let mut art = None;
        let playlist = &mut self.library.playlists[list];
        let old_sort = (
            playlist.sort,
            playlist.descending,
            playlist.sort_format.clone(),
        );
        if let Some(sort) = requested_sort {
            playlist.sort = sort;
            playlist.descending = false;
        }
        if let Some((sort, format)) = self.header_sort.take() {
            // A second click on the sorted column reverses it.
            if playlist.sort == sort && (sort != Sort::Format || playlist.sort_format == format) {
                playlist.descending = !playlist.descending;
            } else {
                playlist.sort = sort;
                playlist.descending = false;
                playlist.sort_format = format;
            }
        }
        let mut wide = false;
        let large = ui.available_width() > 760. && ui.available_height() > 510.;
        let banner = egui::Rect::from_min_size(
            ui.cursor().min,
            egui::vec2(ui.available_width(), if large { 194. } else { 170. }),
        );
        if showcase && !background.enabled {
            let hue = self.playlist_art.accent(
                ctx,
                playlist,
                self.views.get(&list),
                self.library.favorites == Some(list),
            );
            if let Some([r, g, b]) = hue {
                let ink = egui::Color32::from_rgb(r, g, b);
                let mut m = egui::Mesh::default();
                let area = banner.expand2(egui::vec2(8., 8.));
                for (pos, opacity) in [
                    (area.left_top(), 0.32),
                    (area.right_top(), 0.07),
                    (area.right_bottom(), 0.),
                    (area.left_bottom(), 0.),
                ] {
                    m.colored_vertex(pos, ink.gamma_multiply(opacity));
                }
                m.add_triangle(0, 1, 2);
                m.add_triangle(0, 2, 3);
                ui.painter().add(m);
            }
        }
        let mut hero = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(banner.shrink2(egui::vec2(6., 12.)))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        if !showcase {
            ui.add_space(if polished { 10. } else { 5. });
        }
        let mut header = |ui: &mut egui::Ui| {
            if polished {
                ui.spacing_mut().item_spacing.x = 11.;
            }
            let details = self.library.playlist_art.header;
            if details && ui.available_width() >= 315. {
                let side = if showcase {
                    if large { 152. } else { 128. }
                } else if polished && ui.available_width() >= 555. {
                    74.
                } else if ui.available_width() >= 490. {
                    64.
                } else {
                    42.
                };
                let (r, response) =
                    ui.allocate_exact_size(egui::Vec2::splat(side), egui::Sense::click());
                if showcase {
                    ui.add_space(7.);
                }
                if polished {
                    for i in 1..=4 {
                        ui.painter().rect_filled(
                            r.translate(egui::vec2(0., 2.)).expand(i as f32),
                            9. + i as f32,
                            egui::Color32::from_black_alpha(10),
                        );
                    }
                }
                if playlist.cover == playlist_art::Choice::Auto
                    && let Some(path) = playlist.service.as_ref().and_then(|s| s.spotify_cover())
                    && let Some(texture) = self.thumbs.get(ui.ctx(), &path)
                {
                    egui::Image::new((texture, r.size()))
                        .corner_radius(if polished { 8. } else { 0. })
                        .paint_at(ui, r);
                } else {
                    self.playlist_art.paint(
                        ui,
                        r,
                        playlist,
                        self.views.get(&list),
                        self.library.favorites == Some(list),
                    );
                }
                if polished {
                    super::super::polish::rim(ui, r, 8., 38);
                }
                art = self.playlist_art.dropped(&response);
                response.context_menu(|ui| {
                    crate::ui::navigation::menu(ui);
                    if let Some(c) = playlist_art::menu(ui) {
                        art = Some(c)
                    }
                });
                response.on_hover_text("Drop an image or right-click to change cover");
            }
            wide = showcase
                || ui.available_width() >= 350.
                    && ui.text_style_height(&egui::TextStyle::Button) < 19.;
            let switch = playlist.sort == Sort::Album && !playlist.tracks.is_empty();
            let name_width = if showcase {
                (ui.available_width() - 5.).max(60.)
            } else {
                (ui.available_width()
                    - if wide && switch {
                        if polished { 268. } else { 252. }
                    } else {
                        if polished { 148. } else { 137. }
                    })
                .max(45.)
            };
            ui.allocate_ui_with_layout(
                egui::vec2(
                    name_width,
                    if showcase {
                        if large { 152. } else { 134. }
                    } else if polished && name_width > 200. {
                        56.
                    } else {
                        48.
                    },
                ),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_max_width(name_width);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    if showcase {
                        let kind = if self.library.favorites == Some(list) {
                            "FAVORITES"
                        } else if playlist.smart_query.is_some() {
                            "SMART PLAYLIST"
                        } else {
                            "PLAYLIST"
                        };
                        ui.label(
                            RichText::new(kind)
                                .size(10.5)
                                .extra_letter_spacing(1.6)
                                .color(ui.visuals().weak_text_color()),
                        );
                    }
                    ui.add(
                        egui::Label::new(
                            RichText::new(&playlist.name)
                                .strong()
                                .family(if showcase {
                                    super::super::polish::display(ui)
                                } else {
                                    egui::FontFamily::Proportional
                                })
                                .extra_letter_spacing(if showcase { -1. } else { 0. })
                                .size(if showcase {
                                    (name_width * 0.145).clamp(29., if large { 49. } else { 39. })
                                } else if polished && name_width > 200. {
                                    28.
                                } else {
                                    23.
                                }),
                        )
                        .truncate(),
                    )
                    .on_hover_text(&playlist.name);
                    let mut text = format!("{} tracks", playlist.tracks.len());
                    if details
                        && let Some(view) = self.views.get(&list)
                        && view.art.known > 0
                    {
                        text.push_str(&format!(
                            " · {}{}",
                            title_format::duration_text(view.art.duration.as_secs()),
                            if view.art.known < playlist.tracks.len() {
                                "+"
                            } else {
                                ""
                            }
                        ));
                    }
                    if let Some(folder) = &playlist.watch_folder {
                        text.push_str(&format!(" · watching {}", folder.display()));
                    }
                    let hint = self
                        .folder_watch
                        .error
                        .as_deref()
                        .filter(|_| playlist.watch_folder.is_some())
                        .unwrap_or(&text);
                    ui.add(egui::Label::new(RichText::new(&text).weak()).truncate())
                        .on_hover_text(hint);
                    if showcase && !playlist.tracks.is_empty() {
                        ui.add_space(if large { 12. } else { 8. });
                        ui.horizontal(|ui| {
                            play = super::super::polish::playlist_play(ui, current, is_playing);
                            shuffle_click = icon(
                                ui,
                                Icon::Shuffle,
                                "Shuffle playlist",
                                true,
                                self.library.shuffle,
                            );
                        });
                    }
                },
            );
            if !showcase {
                playlist_controls(ui, playlist, &mut self.album_grid.enabled, wide, polished);
            }
        };
        if showcase {
            header(&mut hero);
            ui.advance_cursor_after_rect(banner);
        } else {
            ui.horizontal(header);
        }
        ui.add_space(if showcase { 9. } else { 6. });
        let focus = ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::F));
        let changed = if showcase {
            ui.horizontal(|ui| {
                let reserve = if playlist.sort == Sort::Album && !playlist.tracks.is_empty() {
                    268.
                } else {
                    148.
                };
                let w = (ui.available_width() - reserve).min(342.);
                let changed = ui
                    .allocate_ui_with_layout(
                        egui::vec2(w, 32.),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| Self::search_strip(ui, &mut self.track_search, false, focus).1,
                    )
                    .inner;
                playlist_controls(ui, playlist, &mut self.album_grid.enabled, true, true);
                changed
            })
            .inner
        } else {
            Self::search_strip(ui, &mut self.track_search, false, focus).1
        };
        if changed {
            let wait = Duration::from_millis(80);
            self.search_deadline = Some(Instant::now() + wait);
            ctx.request_repaint_after(wait);
        }
        if old_sort.0 != playlist.sort
            || old_sort.1 != playlist.descending
            || old_sort.2 != playlist.sort_format
        {
            self.refresh_sorted_view(list, ctx);
        }
        if let Some(c) = art {
            self.change_art(list, c);
        }
        if shuffle_click {
            self.toggle_shuffle();
        }
        if play {
            if current {
                self.run_transport_command(crate::taskbar::Command::PlayPause, ctx);
            } else {
                self.start_playlist(list, ctx);
            }
        }

        wide
    }
}
