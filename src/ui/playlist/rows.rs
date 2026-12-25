use super::*;

impl Player {
    pub(super) fn playlist_rows(&mut self, ui: &mut egui::Ui, state: TableState) -> RowActions {
        let TableState {
            list,
            running,
            polished,
            theme,
            transport_id,
        } = state;
        let mut actions = RowActions::default();
        let ctx = &ui.ctx().clone();
        let playlist = &self.library.playlists[list];
        let filtered_rows = self
            .search_results
            .as_ref()
            .filter(|s| s.list == list)
            .map(|results| &results.rows);
        let (album_fill, album_text) = theme.album_colors();
        let view = self.views.get(&list);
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
                                actions.edit = Some((*source, TrackEdit::Reorder(target)));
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
                            actions.favorite_many = Some(vec![index]);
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
                        actions.play = Some(index);
                    }
                    // Selection can span the entire library. Resolve it only for the open menu.
                    response.context_menu(|ui| {
                        Self::track_menu(
                            ui,
                            RowMenu {
                                library: &self.library,
                                plugins: &self.plugins,
                                selection: &self.track_selection,
                                tag_idle: self.tag_job.is_none(),
                                rename_idle: self.rename_job.is_none(),
                                convert_idle: self
                                    .convert_dialog
                                    .as_ref()
                                    .is_none_or(|d| !d.running()),
                                tools_idle: self.tool_dialog.as_ref().is_none_or(|d| !d.running()),
                                relink_idle: self.relink.is_none(),
                                list,
                                index,
                                selected,
                                youtube,
                                title: &title,
                            },
                            &mut actions,
                        )
                    });
                }
            },
        );

        actions.widths_changed = widths_changed;
        actions
    }
}
