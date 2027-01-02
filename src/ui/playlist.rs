mod header;
mod menu;
mod rows;

use crate::*;
/// Deferred until the table releases its borrows of the library and index.
#[derive(Default)]
struct RowActions {
    find_missing: bool,
    widths_changed: bool,
    play: Option<usize>,
    edit: Option<(usize, TrackEdit)>,
    properties: Option<PathBuf>,
    #[cfg(windows)]
    spotify_play: Option<TrackId>,
    link_audio: Option<(TrackId, PathBuf)>,
    video: Option<TrackId>,
    folder: Option<PathBuf>,
    copy_tracks: Option<(usize, Vec<PathBuf>)>,
    rate_many: Option<(Vec<usize>, u8)>,
    plugin_menu: Option<(usize, String, Vec<usize>)>,
    tool_many: Option<(crate::ui::tools::Kind, Vec<usize>)>,
    enqueue_many: Option<Vec<usize>>,
    favorite_many: Option<Vec<usize>>,
    tag_many: Option<Vec<usize>>,
    rename_many: Option<Vec<usize>>,
    convert_many: Option<Vec<usize>>,
    abx_pair: Option<Vec<usize>>,
    musicbrainz_many: Option<Vec<usize>>,
    cover_many: Option<Vec<usize>>,
    extract_many: Option<Vec<usize>>,
    remove_many: Option<Vec<usize>>,
}
struct RowMenu<'a> {
    library: &'a Library,
    plugins: &'a plugins::Host,
    selection: &'a HashSet<usize>,
    tag_idle: bool,
    rename_idle: bool,
    convert_idle: bool,
    tools_idle: bool,
    relink_idle: bool,
    list: usize,
    index: usize,
    selected: bool,
    youtube: bool,
    title: &'a str,
}
struct TableState {
    list: usize,
    running: bool,
    polished: bool,
    theme: theme::Theme,
    transport_id: Option<TrackId>,
}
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
    pub(crate) fn playlist_panel(
        &mut self,
        root: &mut egui::Ui,
        ctx: &egui::Context,
        requested_sort: Option<Sort>,
    ) {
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
        let mut frame = egui::Frame::central_panel(&ctx.global_style());
        if self.background.covers_panel(&background) {
            frame.fill = egui::Color32::TRANSPARENT;
        }
        frame.inner_margin.bottom = 0;
        egui::CentralPanel::default()
            .frame(frame)
            .show_inside(root, |ui| {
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
        let running = self.taskbar_buttons().playing;
        let wide = self.playlist_header(ui, list, requested_sort, background, polished, running);
        let transport_id = self.transport_id();
        self.playlist_filters(ui, list);
        if self.playlist_grid(ui, list, wide, polished) {
            return;
        }
        let actions = self.playlist_rows(
            ui,
            TableState {
                list,
                running,
                polished,
                theme,
                transport_id,
            },
        );
        self.apply_row_actions(list, actions, ctx);
    }
    fn playlist_filters(&mut self, ui: &mut egui::Ui, list: usize) {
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

        self.filter_tracks(list);
    }
    fn filter_tracks(&mut self, list: usize) {
        let playlist = &self.library.playlists[list];
        let view = self.views.get(&list);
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
    }
    fn playlist_grid(
        &mut self,
        ui: &mut egui::Ui,
        list: usize,
        wide: bool,
        polished: bool,
    ) -> bool {
        let playlist = &self.library.playlists[list];
        let view = self.views.get(&list);
        let ctx = &ui.ctx().clone();
        if let Some(results) = self.search_results.as_ref().filter(|s| s.list == list) {
            ui.weak(format!("{} matching tracks", results.count));
        }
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
                return true;
            }
        }

        false
    }
    fn apply_row_actions(&mut self, list: usize, actions: RowActions, ctx: &egui::Context) {
        let playlist = &self.library.playlists[list];
        let tag_paths = actions.tag_many.map(|indices| {
            indices
                .iter()
                .filter_map(|&index| playlist.tracks.get(index).cloned())
                .collect::<Vec<_>>()
        });
        if actions.widths_changed {
            self.save();
        }
        if let Some((dest, tracks)) = actions.copy_tracks {
            self.add_selected_songs(dest, tracks, ctx);
        }
        if let Some(indices) = actions.enqueue_many {
            self.enqueue_tracks(list, &indices);
        }
        if let Some(indices) = actions.favorite_many {
            let ids: Vec<_> = indices
                .iter()
                .filter_map(|&index| self.library.track_id((list, index)))
                .collect();
            for id in ids {
                self.toggle_favorite_id(id);
            }
        }
        if let Some((plugin, item, indices)) = actions.plugin_menu {
            self.run_plugin_menu(plugin, &item, list, &indices, ctx);
        }
        if let Some((indices, stars)) = actions.rate_many {
            self.rate_tracks(list, &indices, stars, ctx);
        }
        if let Some(paths) = tag_paths {
            self.open_tag_editor(paths);
        }
        if let Some(indices) = actions.rename_many {
            self.open_rename_dialog(list, &indices);
        }
        if let Some(indices) = actions.convert_many {
            self.open_convert_dialog(list, &indices, ctx);
        }
        if let Some((kind, indices)) = actions.tool_many {
            self.open_tool(kind, list, &indices, ctx);
        }
        if let Some(indices) = actions.abx_pair {
            self.open_abx(list, &indices);
        }
        if let Some(indices) = actions.musicbrainz_many {
            self.open_musicbrainz(list, &indices, ctx);
        }
        if let Some(indices) = actions.cover_many {
            self.embed_cover_into(list, &indices, ctx);
        }
        if let Some(indices) = actions.extract_many {
            self.extract_covers(list, &indices, ctx);
        }
        if let Some(indices) = actions.remove_many {
            self.remove_tracks(list, &indices);
            self.clear_track_selection();
        }
        if let Some((index, change)) = actions.edit {
            self.edit_track((list, index), change);
            if matches!(change, TrackEdit::Reorder(_)) {
                self.clear_track_selection();
            }
        } else if let Some(index) = actions.play
            && let Some(id) = self.library.track_id((list, index))
        {
            self.start(id, ctx);
        }
        if let Some(path) = actions.properties {
            self.open_track_properties(path, ctx);
        }
        if let Some(id) = actions.video {
            self.edit_video(id);
        }
        #[cfg(windows)]
        if let Some(id) = actions.spotify_play {
            self.start(id, ctx);
        }
        if let Some((id, old)) = actions.link_audio
            && let Some(file) = rfd::FileDialog::new()
                .add_filter("Audio", &crate::library::dialog_extensions(true))
                .pick_file()
        {
            self.apply_relinks(vec![(id, old, file)], ctx);
        }
        if actions.find_missing {
            self.find_missing(list, ctx);
        }
        if let Some(path) = actions.folder {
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
