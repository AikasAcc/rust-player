use crate::*;
impl Player {
    pub(crate) fn refresh_sorted_view(&mut self, list: usize, ctx: &egui::Context) {
        self.track_selection.clear();
        self.track_anchor = None;
        if let Some(view) = self.views.remove(&list) {
            self.views.insert(
                list,
                PlaylistView::for_list(view.tracks, &self.library, &self.listening, list),
            );
        }
        if !self.library.shuffle
            && self.order_list == Some(list)
            && let Some(id) = self.order_id()
        {
            self.plan(id);
        }
        self.request_index(list, ctx);
        self.save_view();
    }
    pub(crate) fn playlist_panel(&mut self, ctx: &egui::Context, requested_sort: Option<Sort>) {
        let background = self
            .theme_draft
            .as_ref()
            .map_or(&self.library.background, |draft| &draft.background)
            .clone();
        self.background.update(
            &background,
            self.playing.as_ref().and_then(Playing::cover),
            ctx,
        );
        let mut frame = egui::Frame::central_panel(&ctx.style());
        frame.inner_margin.bottom = 0;
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            self.playlist_view(ui, requested_sort, &background)
        });
    }

    /// The selected playlist with its columns, filter and rows.
    pub(crate) fn playlist_view(
        &mut self,
        ui: &mut egui::Ui,
        requested_sort: Option<Sort>,
        background: &background::Settings,
    ) {
        let ctx = &ui.ctx().clone();
        self.background
            .paint(background, ui, self.library.spectrum_limit_30);
        if self.home_open && requested_sort.is_none() {
            self.home_view(ui);
            return;
        }
        crate::ui::navigation::transition(
            ui,
            ("playlist", self.library.selected, self.album_grid.enabled),
        );

        let polished = super::polish::enabled(ui);
        let theme = self.display_theme();
        if theme.is_xp() {
            let visuals = ui.visuals_mut();
            visuals.window_stroke.color = egui::Color32::from_rgb(213, 227, 245);
            visuals.widgets.inactive.weak_bg_fill = egui::Color32::from_rgb(224, 238, 255);
        }
        let list = self.library.selected;
        if self.selection_list != Some(list) {
            self.track_selection.clear();
            self.track_anchor = None;
            self.selection_list = Some(list);
        }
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
        let running = self.taskbar_buttons().playing;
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
                    super::polish::rim(ui, r, 8., 38);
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
                                    super::polish::display(ui)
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
                            play = super::polish::playlist_play(ui, current, is_playing);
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
        let transport_id = self.transport_id();
        let playlist = &self.library.playlists[list];

        if self.indexing.contains_key(&list) {
            ui.weak("Reading track information…");
        }
        if self.library.jellyfin == Some(list) {
            if self.dialogs.jellyfin.syncing() {
                ui.weak("Refreshing Jellyfin library…");
            } else if playlist.tracks.is_empty() {
                ui.weak(
                    "No music found. Right-click Jellyfin to refresh or manage your connection.",
                );
            }
        } else if playlist.tracks.is_empty() {
            ui.label("Drop audio files or folders here.");
        }
        let mut play = None;
        let mut edit = None;
        let mut properties = None;
        let mut find_missing = false;
        #[cfg(windows)]
        let mut spotify_play = None;
        let mut link_audio = None;
        let mut video = None;
        let mut folder = None;
        let (album_fill, album_text) = theme.album_colors();
        let view = self.views.get(&list);
        if self.facets.as_ref().is_none_or(|cache| cache.list != list) {
            let values = view
                .map(|view| search::collect_facets(&view.tracks, usize::MAX))
                .unwrap_or_default();
            let mut shown = [0usize; search::FacetKind::ALL.len()];
            let preview = values
                .iter()
                .enumerate()
                .filter_map(|(i, f)| {
                    let count = &mut shown[f.kind.index()];
                    *count += 1;
                    (*count <= 6).then_some(i)
                })
                .collect();
            self.facets = Some(FacetCache {
                list,
                values,
                preview,
            });
        }
        let mut toggled = None;
        let mut expand = None;
        if let Some(cache) = self
            .facets
            .as_ref()
            .filter(|cache| !cache.values.is_empty())
        {
            let expanded = self.facets_expanded;
            let grid = self.album_grid.enabled && playlist.sort == Sort::Album;
            ui.horizontal(|ui| {
                let label = if expanded {
                    "Hide all filters"
                } else {
                    "All filters"
                };
                if ui
                    .selectable_label(expanded, label)
                    .on_hover_text(format!("{} filter values", cache.values.len()))
                    .clicked()
                {
                    expand = Some(!expanded);
                }
                if !expanded && !grid && ui.available_width() > 84.0 {
                    ui.separator();
                    // Only one axis is enabled here, so let a normal mouse wheel
                    // move the row sideways instead of requiring Shift + wheel.
                    ui.scope(|ui| {
                        ui.style_mut().always_scroll_the_only_direction = true;
                        egui::ScrollArea::horizontal()
                            .auto_shrink([false, false])
                            .max_height(26.0)
                            // Wheel and trackpad scrolling stay available; only
                            // the visible bar is removed from this one-line strip.
                            .scroll_bar_visibility(
                                egui::containers::scroll_area::ScrollBarVisibility::AlwaysHidden,
                            )
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    for &index in &cache.preview {
                                        let facet = &cache.values[index];
                                        if facet_chip(ui, facet, &self.track_search) {
                                            toggled =
                                                Some((facet.kind.field(), facet.value.clone()));
                                        }
                                    }
                                });
                            });
                    });
                }
            });
            if expanded {
                let row_height = ui
                    .spacing()
                    .interact_size
                    .y
                    .max(ui.text_style_height(&egui::TextStyle::Button) + 6.);
                egui::ScrollArea::vertical()
                    .id_salt(("all-facet-filters", list))
                    .max_height(
                        (ui.available_height() * 0.45).clamp(row_height, row_height.max(220.0)),
                    )
                    .show_rows(ui, row_height, cache.values.len(), |ui, rows| {
                        for i in rows {
                            let facet = &cache.values[i];
                            if filter_row(ui, facet, &self.track_search, row_height) {
                                toggled = Some((facet.kind.field(), facet.value.clone()));
                            }
                        }
                    });
            }
        }
        if let Some(value) = expand {
            self.facets_expanded = value;
        }
        if let Some((field, value)) = toggled {
            self.track_search = search::toggle_clause(&self.track_search, field, &value);
        }
        let query = self.track_search.trim();
        if query.is_empty() {
            self.search_results = None;
        } else {
            // Search rows are shadows of playlist entries; selecting them
            // would make bulk actions operate on unrelated tracks later.
            self.track_selection.clear();
            self.track_anchor = None;
        }
        if !query.is_empty()
            && self
                .search_deadline
                .is_none_or(|deadline| Instant::now() >= deadline)
            && !self
                .search_results
                .as_ref()
                .is_some_and(|cached| cached.list == list && cached.query == query)
        {
            self.search_results = Some(SearchResults::new(
                list,
                query,
                playlist,
                view,
                &self.listening,
            ));
        }
        let filtered_rows = self
            .search_results
            .as_ref()
            .filter(|cached| cached.list == list)
            .map(|results| {
                ui.weak(format!("{} matching tracks", results.count));
                &results.rows
            });
        if playlist.sort == Sort::Album && !playlist.tracks.is_empty() {
            if !wide && polished {
                ui.allocate_ui_with_layout(
                    egui::vec2(
                        ui.available_width().min(160.),
                        ui.spacing().interact_size.y + 4.,
                    ),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        if let Some(grid) =
                            super::polish::switch(ui, ["List", "Grid"], self.album_grid.enabled)
                        {
                            self.album_grid.enabled = grid;
                        }
                    },
                );
            } else if !wide {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.album_grid.enabled, false, "List");
                    ui.selectable_value(&mut self.album_grid.enabled, true, "Grid");
                });
            }
            if self.album_grid.enabled
                && let Some(view) = view
            {
                use super::grid::Action;
                let action = self.album_grid.draw(
                    ui,
                    &self.library,
                    view,
                    &self.listening,
                    self.search_results.as_ref().filter(|s| s.list == list),
                );
                let paths = |ids: Vec<usize>| {
                    ids.into_iter()
                        .filter_map(|i| playlist.tracks.get(i).cloned())
                        .collect()
                };
                match action {
                    Some(Action::Play(ids)) => self.play_album_list_paths(paths(ids), ctx),
                    Some(Action::Queue(ids, next)) => {
                        let old = self.play_queue.len();
                        self.enqueue_tracks(list, &ids);
                        if next {
                            self.play_queue.promote_tail(self.play_queue.len() - old);
                            self.save_queue();
                            self.refresh_gapless();
                        }
                    }
                    Some(Action::Add(ids, dest)) => self.append_to_playlist(dest, paths(ids), ctx),
                    None => {}
                }
                return;
            }
        }
        let show_art = self.library.track_artwork;
        // Reordering is only meaningful in "Date added" order, and only
        // when the visible rows map one-to-one to stored playlist entries.
        let can_reorder = playlist.smart_query.is_none()
            && playlist.sort == Sort::Added
            && filtered_rows.is_none()
            && view.is_none_or(|view| view.tracks.len() == playlist.tracks.len());
        let height = ui
            .spacing()
            .interact_size
            .y
            .max(ui.text_style_height(&egui::TextStyle::Body) + 4.0)
            .max(if show_art { 32.0 } else { 0.0 });
        let mut enqueue_many = None;
        let mut copy_tracks = None;
        let mut favorite_many = None;
        let mut rate_many: Option<(Vec<usize>, u8)> = None;
        let mut plugin_menu: Option<(usize, String, Vec<usize>)> = None;
        let mut tag_many = None;
        let mut rename_many = None;
        let mut convert_many = None;
        let mut tool_many: Option<(crate::ui::tools::Kind, Vec<usize>)> = None;
        let mut abx_pair: Option<Vec<usize>> = None;
        let mut musicbrainz_many = None;
        let mut cover_many = None;
        let mut extract_many = None;
        let mut remove_many = None;
        let header_columns: Vec<(String, f32, bool)> = self
            .library
            .columns
            .iter()
            .map(|column| (column.name.clone(), column.width, column.align_right))
            .collect();
        if theme.is_xp() {
            let rect = egui::Rect::from_min_size(
                ui.next_widget_position(),
                egui::vec2(ui.available_width(), height),
            );
            theme::gradient(
                ui.painter(),
                rect,
                &[
                    (0.0, [251, 253, 255]),
                    (0.5, [237, 245, 255]),
                    (1.0, [215, 230, 250]),
                ],
            );
        }
        let (header, _) = playlist_columns(
            ui,
            height,
            ["", "#", "Title", "Time"],
            &header_columns,
            RowFlags {
                header: true,
                ..RowFlags::default()
            },
            None,
            show_art.then_some(None),
            None,
        );
        let widths_changed = column_header(
            ui,
            header.rect,
            list,
            playlist,
            &mut self.library.columns,
            &mut self.header_sort,
        );
        egui::ScrollArea::vertical().show_rows(
            ui,
            height,
            filtered_rows.map_or_else(
                || {
                    view.map_or(playlist.tracks.len(), |view| {
                        view.row_count(playlist.tracks.len())
                    })
                },
                Vec::len,
            ),
            |ui, rows| {
                for row_index in rows {
                    let album = filtered_rows
                        .and_then(|rows| rows.get(row_index))
                        .or_else(|| view.and_then(|view| view.rows.get(row_index)))
                        .and_then(|row| match row {
                            PlaylistRow::Album(label) => Some(label),
                            PlaylistRow::Track(_) => None,
                        });
                    if let Some(album) = album {
                        let rows: &[PlaylistRow] = filtered_rows
                            .map(Vec::as_slice)
                            .or_else(|| view.map(|view| view.rows.as_slice()))
                            .unwrap_or(&[]);
                        let value = album_filter_value(view, rows, row_index, album);
                        let active = search::query_has_clause(&self.track_search, "album", &value);
                        let line_color = if active {
                            ui.visuals().selection.stroke.color
                        } else {
                            album_text
                        };
                        let (rect, _) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), height),
                            egui::Sense::hover(),
                        );
                        let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
                        if theme.is_xp() || active {
                            painter.rect_filled(rect, 3.0, album_fill);
                            painter.rect_filled(
                                egui::Rect::from_min_size(rect.min, egui::vec2(3.0, rect.height())),
                                1.0,
                                ui.visuals().selection.stroke.color,
                            );
                        }
                        if polished {
                            let mut line = ui.visuals().window_stroke;
                            line.color = line.color.gamma_multiply(0.65);
                            painter.hline(rect.x_range(), rect.bottom(), line);
                        } else {
                            painter.hline(
                                rect.x_range(),
                                rect.bottom(),
                                ui.visuals().window_stroke,
                            );
                        }
                        let cell = rect.shrink2(egui::vec2(9.0, 0.0));
                        if !cell.is_positive() {
                            continue;
                        }
                        let font = egui::TextStyle::Body.resolve(ui.style());
                        let mut job = egui::text::LayoutJob::simple_singleline(
                            album.clone(),
                            font,
                            album_text,
                        );
                        job.wrap = egui::text::TextWrapping::truncate_at_width(cell.width());
                        let galley = painter.layout_job(job);
                        let text_width = galley.size().x.min(cell.width());
                        let bounds =
                            egui::Align2::LEFT_CENTER.align_size_within_rect(galley.size(), cell);
                        painter
                            .with_clip_rect(cell)
                            .galley(bounds.min, galley, album_text);
                        let text_rect = egui::Rect::from_min_max(
                            cell.min,
                            egui::pos2(cell.left() + text_width, cell.bottom()),
                        );
                        let album_response = ui.interact(
                            text_rect,
                            ui.id().with((list, "album-filter", row_index)),
                            egui::Sense::click(),
                        );
                        if active || album_response.hovered() {
                            painter.line_segment(
                                [
                                    egui::pos2(text_rect.left(), text_rect.bottom() - 2.0),
                                    egui::pos2(text_rect.right(), text_rect.bottom() - 2.0),
                                ],
                                egui::Stroke::new(1.0_f32, line_color),
                            );
                        }
                        if album_response
                            .on_hover_text(format!("Filter: album:{value}\nClick again to remove"))
                            .clicked()
                        {
                            self.track_search =
                                search::toggle_clause(&self.track_search, "album", &value);
                        }
                        continue;
                    }
                    // A cached view can still describe rows of a shorter
                    // playlist after Favorites were pruned. Skip those
                    // rows instead of indexing past the end.
                    let Some(index) =
                        track_row_index(view, filtered_rows, row_index, playlist.tracks.len())
                    else {
                        continue;
                    };
                    let path = &playlist.tracks[index];
                    let active =
                        transport_id.is_some_and(|id| self.library.row_is_playing(list, index, id));
                    let metadata = view.and_then(|view| view.tracks.get(index));
                    let favorite = self
                        .library
                        .track_id((list, index))
                        .is_some_and(|id| self.library.is_favorite_id(id));
                    let fields = crate::title_format::Track::new(metadata, path)
                        .with_context(&self.listening, favorite);
                    let custom_title = self.library.title_format.trim();
                    use std::borrow::Cow;
                    let (title, artist) = if custom_title.is_empty() {
                        let title = metadata
                            .map(|track| Cow::Borrowed(track.title.as_str()))
                            .unwrap_or_else(|| Cow::Owned(file_title(path)));
                        let artist = metadata.and_then(|track| {
                            (!track.artist.is_empty() && track.artist != track.album_artist)
                                .then_some(track.artist.as_str())
                        });
                        (title, artist)
                    } else {
                        (
                            Cow::Owned(self.formats.get(custom_title).format(&fields)),
                            None,
                        )
                    };
                    let extra: Vec<(String, f32, bool)> = self
                        .library
                        .columns
                        .iter()
                        .map(|column| {
                            (
                                self.formats.get(&column.format).format(&fields),
                                column.width,
                                column.align_right,
                            )
                        })
                        .collect();
                    let youtube = crate::services::eligible(path)
                        || ((metadata.is_some_and(|t| t.missing)
                            || (active && self.dialogs.services.embedded.video()))
                            && playlist
                                .service
                                .as_ref()
                                .is_some_and(|s| s.youtube_fallbacks.contains_key(path)));
                    let title = if youtube || crate::services::web_track(path) {
                        title
                    } else if crate::services::unavailable(path)
                        && crate::services::widget_track(path).is_none()
                    {
                        Cow::Owned(format!("Unmatched · {title}"))
                    } else if metadata.is_some_and(|t| t.missing) {
                        Cow::Owned(format!("Missing · {title}"))
                    } else {
                        title
                    };
                    let artist_filter = artist.map(|value| {
                        (
                            value,
                            search::query_has_clause(&self.track_search, "artist", value),
                        )
                    });
                    let number = metadata.map(TrackInfo::track_number).unwrap_or_default();
                    let duration = metadata
                        .and_then(|track| track.duration)
                        .map(time)
                        .unwrap_or_default();
                    let marker = if active { "▶" } else { "" };
                    let selected = self.track_selection.contains(&index);
                    let (response, artist_clicked) = playlist_columns(
                        ui,
                        height,
                        [marker, &number, &title, &duration],
                        &extra,
                        RowFlags {
                            running,
                            power_save: self.library.spectrum_limit_30,
                            active,
                            selected,
                            header: false,
                            youtube,
                            soundcloud: crate::services::widget_track(path).is_some(),
                        },
                        Some(path),
                        show_art.then(|| self.thumbs.get(ctx, path)),
                        artist_filter,
                    );
                    if artist_clicked && let Some(value) = artist {
                        self.track_search =
                            search::toggle_clause(&self.track_search, "artist", value);
                    }
                    if can_reorder {
                        response.dnd_set_drag_payload(index);
                        if let Some(source) = response.dnd_hover_payload::<usize>()
                            && *source != index
                        {
                            ui.painter().rect_stroke(
                                response.rect,
                                3.0,
                                ui.visuals().selection.stroke,
                                egui::StrokeKind::Inside,
                            );
                            if response.dnd_release_payload::<usize>().is_some() {
                                // The dragged row is still present until the
                                // drop is applied, so compensate here.
                                let target = if *source < index { index - 1 } else { index };
                                edit = Some((*source, TrackEdit::Reorder(target)));
                            }
                        }
                    }
                    let mut heart_hit = false;
                    let heart_rect = favorite_column_rect(response.rect);
                    if ui.is_rect_visible(heart_rect)
                        && let Some(id) = self.library.track_id((list, index))
                    {
                        let heart_response = ui.place(
                            heart_rect,
                            crate::playlist_art::favorite_button(
                                self.library.is_favorite_id(id),
                                13.,
                            ),
                        );
                        heart_hit = heart_response.hovered();
                        if heart_response.on_hover_text("Toggle favorite").clicked() {
                            favorite_many = Some(vec![index]);
                        }
                    }
                    if response.clicked() && !heart_hit && !artist_clicked {
                        let modifiers = ui.ctx().input(|state| state.modifiers);
                        if modifiers.shift
                            && let Some(anchor) = self.track_anchor
                        {
                            self.track_selection.clear();
                            for target in anchor.min(index)..=anchor.max(index) {
                                self.track_selection.insert(target);
                            }
                        } else if modifiers.ctrl || modifiers.command {
                            if !self.track_selection.remove(&index) {
                                self.track_selection.insert(index);
                            }
                            self.track_anchor = Some(index);
                        } else {
                            self.track_selection.clear();
                            self.track_selection.insert(index);
                            self.track_anchor = Some(index);
                        }
                    }
                    if response.double_clicked() && !heart_hit && !artist_clicked {
                        play = Some(index);
                    }
                    // Selection can span the entire library. Resolve it only for the open menu.
                    response.context_menu(|ui| {
                        let mut targets: Vec<_> = if selected {
                            self.track_selection.iter().copied().collect()
                        } else {
                            vec![index]
                        };
                        targets.retain(|target| *target < playlist.tracks.len());
                        if targets.is_empty() {
                            targets.push(index);
                        }
                        let suffix = if targets.len() > 1 {
                            format!(" · {} tracks", targets.len())
                        } else {
                            String::new()
                        };
                        // File tools skip radio streams; a stream alone shows none.
                        let files: Vec<usize> = targets
                            .iter()
                            .copied()
                            .filter(|&target| !crate::stream::is_stream(&playlist.tracks[target]))
                            .collect();
                        let file_suffix = if files.len() > 1 {
                            format!(" · {} tracks", files.len())
                        } else {
                            String::new()
                        };
                        let row_is_stream = crate::stream::is_stream(path);
                        crate::ui::navigation::menu(ui);
                        let heading = if targets.len() > 1 {
                            format!("{} selected tracks", targets.len())
                        } else {
                            title.to_string()
                        };
                        ui.scope(|ui| {
                            ui.set_max_width(232.);
                            ui.add(egui::Label::new(RichText::new(heading).strong()).truncate());
                        });
                        ui.separator();
                        if youtube && ui.button("Link YouTube video…").clicked() {
                            video = self.library.track_id((list, index));
                            ui.close();
                        }
                        if let Some(url) = crate::services::track_link(path) {
                            #[cfg(windows)]
                            if ui.button("Play in Spotify Web Player").clicked() {
                                spotify_play = self.library.track_id((list, index));
                                ui.close();
                            }
                            ui.hyperlink_to("View on Spotify", url);
                        }
                        if crate::services::unavailable(path)
                            && ui.button("Link local audio file…").clicked()
                        {
                            ui.close();
                            if let Some(id) = self.library.track_id((list, index)) {
                                link_audio = Some((id, path.clone()));
                            }
                        }
                        if crate::ui::navigation::action(
                            ui,
                            &format!("Add to Play Queue{suffix}"),
                            "Queue",
                        )
                        .clicked()
                        {
                            enqueue_many = Some(targets.clone());
                            ui.close();
                        }
                        ui.menu_button(format!("Add to playlist{suffix}"), |ui| {
                            if let Some(dest) =
                                super::playlist_destination::choose(ui, &self.library, Some(list))
                            {
                                copy_tracks = Some((
                                    dest,
                                    targets
                                        .iter()
                                        .map(|&i| playlist.tracks[i].clone())
                                        .collect(),
                                ));
                            }
                        });
                        if crate::ui::navigation::action(
                            ui,
                            &format!("Toggle favorite{suffix}"),
                            "Favorites",
                        )
                        .clicked()
                        {
                            favorite_many = Some(targets.clone());
                            ui.close();
                        }
                        ui.menu_button(format!("Rating{suffix}"), |ui| {
                            for stars in (1..=5u8).rev() {
                                let label = format!(
                                    "{}{}",
                                    "★".repeat(usize::from(stars)),
                                    "☆".repeat(usize::from(5 - stars))
                                );
                                if ui.button(label).clicked() {
                                    rate_many = Some((targets.clone(), stars));
                                    ui.close();
                                }
                            }
                            if ui.button("No rating").clicked() {
                                rate_many = Some((targets.clone(), 0));
                                ui.close();
                            }
                        });
                        let mut plugin_entries = self.plugins.menus().peekable();
                        if plugin_entries.peek().is_some() {
                            ui.menu_button("Plugins", |ui| {
                                for (plugin, items) in plugin_entries {
                                    for item in items {
                                        if ui.button(item).clicked() {
                                            plugin_menu =
                                                Some((plugin, item.clone(), targets.clone()));
                                            ui.close();
                                        }
                                    }
                                }
                            });
                        }
                        if row_is_stream
                            && !crate::services::unavailable(path)
                            && ui.button("Copy stream address").clicked()
                        {
                            ui.ctx().copy_text(crate::stream::url(path).to_owned());
                            ui.close();
                        }
                        if !files.is_empty() {
                            ui.separator();
                            let suffix = &file_suffix;
                            let targets = &files;
                            if ui.button(format!("Edit tags…{suffix}")).clicked() {
                                tag_many = Some(targets.clone());
                                ui.close();
                            }
                            let idle = self.tag_job.is_none();
                            if ui
                                .add_enabled(
                                    idle,
                                    egui::Button::new(format!("Look up tags online…{suffix}")),
                                )
                                .clicked()
                            {
                                musicbrainz_many = Some(targets.clone());
                                ui.close();
                            }
                            ui.add_enabled_ui(idle, |ui| {
                                ui.menu_button("Cover", |ui| {
                                    if ui.button(format!("Embed image…{suffix}")).clicked() {
                                        cover_many = Some(targets.clone());
                                        ui.close();
                                    }
                                    if ui.button("Save embedded cover to folder").clicked() {
                                        extract_many = Some(targets.clone());
                                        ui.close();
                                    }
                                });
                            });
                            if ui
                                .add_enabled(
                                    self.rename_job.is_none(),
                                    egui::Button::new(format!("Rename / move files…{suffix}")),
                                )
                                .clicked()
                            {
                                rename_many = Some(targets.clone());
                                ui.close();
                            }
                            if ui
                                .add_enabled(
                                    self.convert_dialog
                                        .as_ref()
                                        .is_none_or(|dialog| !dialog.running()),
                                    egui::Button::new(format!("Convert…{suffix}")),
                                )
                                .clicked()
                            {
                                convert_many = Some(targets.clone());
                                ui.close();
                            }
                            ui.menu_button("Analyze", |ui| {
                                let idle = self
                                    .tool_dialog
                                    .as_ref()
                                    .is_none_or(|dialog| !dialog.running());
                                if ui
                                    .add_enabled(
                                        idle,
                                        egui::Button::new(format!("Dynamic range{suffix}")),
                                    )
                                    .clicked()
                                {
                                    tool_many = Some((
                                        crate::ui::tools::Kind::DynamicRange,
                                        targets.clone(),
                                    ));
                                    ui.close();
                                }
                                if ui
                                    .add_enabled(
                                        idle,
                                        egui::Button::new(format!("Check files{suffix}")),
                                    )
                                    .clicked()
                                {
                                    tool_many =
                                        Some((crate::ui::tools::Kind::Check, targets.clone()));
                                    ui.close();
                                }
                                let abx = if targets.len() == 1 {
                                    "ABX compare with…"
                                } else {
                                    "ABX compare"
                                };
                                if ui
                                    .add_enabled(targets.len() <= 2, egui::Button::new(abx))
                                    .on_disabled_hover_text("Select one or two files")
                                    .clicked()
                                {
                                    abx_pair = Some(targets.clone());
                                    ui.close();
                                }
                            });
                        }
                        ui.separator();
                        if ui
                            .add_enabled(
                                self.relink.is_none(),
                                egui::Button::new("Find missing files…"),
                            )
                            .clicked()
                        {
                            find_missing = true;
                            ui.close();
                        }
                        if !row_is_stream
                            && crate::ui::navigation::action(ui, "Properties", "About").clicked()
                        {
                            properties = Some(path.clone());
                            ui.close();
                        }
                        if !row_is_stream
                            && crate::ui::navigation::action(ui, "Open containing folder", "Folder")
                                .clicked()
                        {
                            folder = Some(path.clone());
                            ui.close();
                        }
                        ui.separator();
                        if playlist.smart_query.is_none()
                            && crate::ui::navigation::action(
                                ui,
                                &format!("Remove from playlist{suffix}"),
                                "Remove",
                            )
                            .clicked()
                        {
                            remove_many = Some(targets.clone());
                            ui.close();
                        }
                        if playlist.smart_query.is_none() && playlist.sort == Sort::Added {
                            if ui
                                .add_enabled(index > 0, egui::Button::new("Move up"))
                                .clicked()
                            {
                                edit = Some((index, TrackEdit::Move(index - 1)));
                                ui.close();
                            }
                            if ui
                                .add_enabled(
                                    index + 1 < playlist.tracks.len(),
                                    egui::Button::new("Move down"),
                                )
                                .clicked()
                            {
                                edit = Some((index, TrackEdit::Move(index + 1)));
                                ui.close();
                            }
                        }
                    });
                }
            },
        );
        let tag_paths = tag_many.map(|indices| {
            indices
                .iter()
                .filter_map(|&index| playlist.tracks.get(index).cloned())
                .collect::<Vec<_>>()
        });
        if widths_changed {
            self.save();
        }
        if let Some((dest, tracks)) = copy_tracks {
            self.add_selected_songs(dest, tracks, ui.ctx());
        }
        if let Some(indices) = enqueue_many {
            self.enqueue_tracks(list, &indices);
        }
        if let Some(indices) = favorite_many {
            let ids: Vec<_> = indices
                .iter()
                .filter_map(|&index| self.library.track_id((list, index)))
                .collect();
            for id in ids {
                self.toggle_favorite_id(id);
            }
        }
        if let Some((plugin, item, indices)) = plugin_menu {
            self.run_plugin_menu(plugin, &item, list, &indices, ui.ctx());
        }
        if let Some((indices, stars)) = rate_many {
            self.rate_tracks(list, &indices, stars, ui.ctx());
        }
        if let Some(paths) = tag_paths {
            self.open_tag_editor(paths);
        }
        if let Some(indices) = rename_many {
            self.open_rename_dialog(list, &indices);
        }
        if let Some(indices) = convert_many {
            self.open_convert_dialog(list, &indices, ui.ctx());
        }
        if let Some((kind, indices)) = tool_many {
            self.open_tool(kind, list, &indices, ui.ctx());
        }
        if let Some(indices) = abx_pair {
            self.open_abx(list, &indices);
        }
        if let Some(indices) = musicbrainz_many {
            self.open_musicbrainz(list, &indices, ui.ctx());
        }
        if let Some(indices) = cover_many {
            self.embed_cover_into(list, &indices, ui.ctx());
        }
        if let Some(indices) = extract_many {
            self.extract_covers(list, &indices, ui.ctx());
        }
        if let Some(indices) = remove_many {
            self.remove_tracks(list, &indices);
            self.clear_track_selection();
        }
        if let Some((index, change)) = edit {
            self.edit_track((list, index), change);
            if matches!(change, TrackEdit::Reorder(_)) {
                self.clear_track_selection();
            }
        } else if let Some(index) = play
            && let Some(id) = self.library.track_id((list, index))
        {
            self.start(id, ctx);
        }
        if let Some(path) = properties {
            self.open_track_properties(path, ctx);
        }
        if let Some(id) = video {
            self.edit_video(id);
        }
        #[cfg(windows)]
        if let Some(id) = spotify_play {
            self.start(id, ctx);
        }
        if let Some((id, old)) = link_audio
            && let Some(file) = rfd::FileDialog::new()
                .add_filter("Audio", &crate::library::dialog_extensions(true))
                .pick_file()
        {
            self.apply_relinks(vec![(id, old, file)], ctx);
        }
        if find_missing {
            self.find_missing(list, ctx);
        }
        if let Some(path) = folder {
            self.open_containing_folder(path);
        }
    }
}

fn sort_triangle(center: egui::Pos2, descending: bool) -> [egui::Pos2; 3] {
    let dy = if descending { 2.5 } else { -2.5 };
    [
        center + egui::vec2(-3.5, -dy),
        center + egui::vec2(3.5, -dy),
        center + egui::vec2(0., dy),
    ]
}

/// Clickable header cells that sort the playlist, a direction arrow on the
/// sorted column, and drag handles on the left edge of custom columns.
/// Returns true when a column width changed and should be saved.
fn column_header(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    list: usize,
    playlist: &Playlist,
    columns: &mut [crate::title_format::Column],
    header_sort: &mut Option<(Sort, String)>,
) -> bool {
    {
        let layout = column_layout(ui, rect, columns.iter().map(|c| c.width));
        let mut cells = vec![
            (
                layout.number,
                Sort::Album,
                String::new(),
                true,
                "disc and track number",
                "#".to_owned(),
            ),
            (
                layout.title,
                Sort::Title,
                String::new(),
                false,
                "title",
                String::new(),
            ),
            (
                layout.time,
                Sort::Duration,
                String::new(),
                true,
                "duration",
                "Time".to_owned(),
            ),
        ];
        for &(index, start, end) in &layout.extras {
            let column = &columns[index];
            cells.push((
                (start, end),
                Sort::Format,
                column.format.clone(),
                column.align_right,
                "this column",
                column.name.clone(),
            ));
        }
        let id = egui::Id::new("playlist-header").with(list);
        let arrow_color = ui.visuals().weak_text_color();
        for (range, sort, format, right, what, label) in cells {
            let cell = egui::Rect::from_x_y_ranges(range.0..=range.1, rect.y_range());
            if !cell.is_positive() {
                continue;
            }
            let sorted =
                playlist.sort == sort && (sort != Sort::Format || playlist.sort_format == format);
            let response = ui
                .interact(
                    cell,
                    id.with((range.0 as i32, &format)),
                    egui::Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(format!("Sort by {what}; click again to reverse"));
            if sorted {
                // Right-aligned labels get the arrow just before their text,
                // so it never reads as part of the column to the left.
                let x = if right {
                    let font = egui::TextStyle::Body.resolve(ui.style());
                    let width = ui
                        .painter()
                        .layout_no_wrap(label, font, arrow_color)
                        .size()
                        .x;
                    cell.right() - 7.0 - width - 4.0
                } else {
                    cell.right() - 4.0
                };
                if x >= cell.left() + 9.0 {
                    let center = egui::pos2(x - 3.5, cell.center().y);
                    ui.painter().add(egui::Shape::convex_polygon(
                        sort_triangle(center, playlist.descending).to_vec(),
                        arrow_color,
                        egui::Stroke::NONE,
                    ));
                }
            }
            if response.clicked() {
                *header_sort = Some((sort, format));
                ui.ctx().request_repaint();
            }
        }
        let mut changed = false;
        for &(index, start, _) in &layout.extras {
            let handle = egui::Rect::from_x_y_ranges(start - 3.0..=start + 3.0, rect.y_range());
            let response = ui
                .interact(handle, id.with(("resize", index)), egui::Sense::drag())
                .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
            if response.hovered() || response.dragged() {
                ui.painter().vline(
                    start,
                    rect.y_range(),
                    ui.visuals().widgets.hovered.fg_stroke,
                );
            }
            if response.dragged() {
                let column = &mut columns[index];
                column.width = (column.width - response.drag_delta().x).clamp(30.0, 600.0);
            }
            changed |= response.drag_stopped();
        }
        changed
    }
}

fn filter_row(ui: &mut egui::Ui, facet: &search::Facet, query: &str, height: f32) -> bool {
    let active = search::query_has_clause(query, facet.kind.field(), &facet.value);
    let font = egui::TextStyle::Button.resolve(ui.style());
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            true,
            active,
            format!("{}: {}", facet.kind.label(), facet.value),
        )
    });
    let painter = ui.painter_at(rect);
    let v = ui.visuals();
    if active || response.hovered() || response.has_focus() {
        painter.rect_filled(
            rect,
            v.widgets.inactive.corner_radius,
            if active {
                v.selection.bg_fill
            } else {
                v.widgets.hovered.weak_bg_fill
            },
        );
    }
    let small = egui::TextStyle::Small.resolve(ui.style());
    let mut x = rect.left() + 8.;
    let mut right = rect.right() - 8.;
    if width > font.size * 14. {
        painter.text(
            egui::pos2(x, rect.center().y),
            egui::Align2::LEFT_CENTER,
            facet.kind.label(),
            small.clone(),
            v.weak_text_color(),
        );
        x += font.size * 4.5;
        right = painter
            .text(
                egui::pos2(right, rect.center().y),
                egui::Align2::RIGHT_CENTER,
                facet.count.to_string(),
                small,
                v.weak_text_color(),
            )
            .left()
            - 10.;
    }
    let ink = if active {
        v.selection.stroke.color
    } else {
        v.text_color()
    };
    let mut job = egui::text::LayoutJob::simple_singleline(facet.value.clone(), font, ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width((right - x).max(1.));
    let text = painter.layout_job(job);
    painter.galley(
        egui::pos2(x, rect.center().y - text.size().y / 2.),
        text,
        ink,
    );
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_ui(|ui| {
            ui.label(facet.clause());
        })
        .clicked()
}

fn facet_chip(ui: &mut egui::Ui, facet: &search::Facet, query: &str) -> bool {
    let active = search::query_has_clause(query, facet.kind.field(), &facet.value);
    let label = format!("{}: {} · {}", facet.kind.label(), facet.value, facet.count);
    ui.selectable_label(active, label)
        .on_hover_ui(|ui| {
            ui.label(format!("Filter: {}\nClick again to remove", facet.clause()));
        })
        .clicked()
}

/// Album headers display `album artist · album`, but the search clause needs
/// the plain album name from the first track of that group.
fn album_filter_value(
    view: Option<&PlaylistView>,
    rows: &[PlaylistRow],
    row: usize,
    label: &str,
) -> String {
    rows.iter()
        .skip(row + 1)
        .find_map(|entry| match entry {
            PlaylistRow::Album(_) => None,
            PlaylistRow::Track(index) => view
                .and_then(|view| view.tracks.get(*index))
                .map(|track| track.album.clone()),
        })
        .unwrap_or_else(|| label.to_owned())
}

/// Resolve a visible row to a playlist index. `None` means an album header or
/// a stale row left by a cached view that no longer matches the playlist.
fn track_row_index(
    view: Option<&PlaylistView>,
    filtered: Option<&Vec<PlaylistRow>>,
    row: usize,
    total: usize,
) -> Option<usize> {
    let index = if let Some(rows) = filtered {
        match rows.get(row) {
            Some(PlaylistRow::Track(index)) => *index,
            Some(PlaylistRow::Album(_)) | None => return None,
        }
    } else if let Some(view) = view {
        match view.rows.get(row) {
            Some(PlaylistRow::Album(_)) => return None,
            Some(PlaylistRow::Track(index)) => *index,
            None => row
                .checked_sub(view.rows.len())?
                .checked_add(view.tracks.len())?,
        }
    } else {
        row
    };
    (index < total).then_some(index)
}

fn playlist_controls(
    ui: &mut egui::Ui,
    playlist: &mut library::Playlist,
    grid_enabled: &mut bool,
    wide: bool,
    polished: bool,
) {
    let switch = playlist.sort == Sort::Album && !playlist.tracks.is_empty();
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if sort_direction_button(ui, playlist.sort != Sort::Added, playlist.descending) {
            playlist.descending = !playlist.descending;
        }
        egui::ComboBox::from_id_salt("playlist sort")
            .width(88.0)
            .selected_text(playlist.sort.label())
            .show_ui(ui, |ui| {
                for sort in [
                    Sort::Added,
                    Sort::Title,
                    Sort::Artist,
                    Sort::Album,
                    Sort::Duration,
                ] {
                    ui.selectable_value(&mut playlist.sort, sort, sort.label());
                }
            });
        if switch && wide && polished {
            ui.allocate_ui_with_layout(
                egui::vec2(105., ui.spacing().interact_size.y + 4.),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    if let Some(grid) = super::polish::switch(ui, ["List", "Grid"], *grid_enabled) {
                        *grid_enabled = grid;
                    }
                },
            );
        } else if switch && wide {
            ui.separator();
            ui.selectable_value(grid_enabled, true, "Grid");
            ui.selectable_value(grid_enabled, false, "List");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sort_triangle_flips_in_place() {
        let center = egui::pos2(45., 15.);
        let up = sort_triangle(center, false);
        let down = sort_triangle(center, true);
        assert!(up[2].y < up[0].y && down[2].y > down[0].y);
        for triangle in [up, down] {
            assert_eq!(egui::Rect::from_points(&triangle).center(), center);
        }
    }

    fn info(album: &str) -> TrackInfo {
        TrackInfo {
            album: album.into(),
            ..Default::default()
        }
    }

    #[test]
    fn album_filter_value_uses_the_plain_album_name() {
        let track = TrackInfo {
            album: "$outh $ide $uicide".into(),
            album_artist: "$uicideboy$".into(),
            ..Default::default()
        };
        let view = PlaylistView::build(vec![track], Sort::Album, false);
        let PlaylistRow::Album(label) = &view.rows[0] else {
            panic!("expected an album header");
        };
        assert_eq!(label, "$uicideboy$ · $outh $ide $uicide");
        assert_eq!(
            album_filter_value(Some(&view), &view.rows, 0, label),
            "$outh $ide $uicide"
        );
    }

    #[test]
    fn stale_view_rows_are_not_resolved_past_the_playlist() {
        let view = PlaylistView::build(vec![info("A"), info("A")], Sort::Album, false);
        assert_eq!(view.rows.len(), 3);
        assert!(matches!(view.rows[0], PlaylistRow::Album(_)));
        // Album header, then the two tracks of the cached view.
        assert_eq!(track_row_index(Some(&view), None, 0, 2), None);
        assert_eq!(track_row_index(Some(&view), None, 1, 2), Some(0));
        assert_eq!(track_row_index(Some(&view), None, 2, 2), Some(1));
        // A row for a track added after the view was built...
        assert_eq!(track_row_index(Some(&view), None, 3, 3), Some(2));
        // ...but not when the playlist was shortened instead.
        assert_eq!(track_row_index(Some(&view), None, 3, 2), None);
        assert_eq!(track_row_index(None, None, 1, 3), Some(1));
    }

    #[test]
    fn filtered_rows_win_over_a_stale_view() {
        let view = PlaylistView::build(vec![info("A"), info("B")], Sort::Album, false);
        let filtered = vec![PlaylistRow::Track(1), PlaylistRow::Track(0)];
        assert_eq!(track_row_index(Some(&view), Some(&filtered), 0, 2), Some(1));
        assert_eq!(track_row_index(Some(&view), Some(&filtered), 1, 2), Some(0));
        assert_eq!(track_row_index(Some(&view), Some(&filtered), 2, 2), None);
    }
}
