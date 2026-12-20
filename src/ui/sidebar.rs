use crate::*;
impl Player {
    pub(crate) fn sidebar(&mut self, ctx: &egui::Context) -> Option<Sort> {
        let mut requested_sort = None;
        egui::SidePanel::new(self.library.layout.sidebar.egui(), "playlists")
            .default_width(188.0)
            .min_width(125.0)
            .frame(desk_surface(&ctx.style().visuals))
            .show(ctx, |ui| {
                if self.display_theme().is_xp() {
                    let rect = ui.max_rect().expand2(egui::vec2(10.0, 6.0));
                    theme::gradient(
                        ui.painter(),
                        rect,
                        &[
                            (0.0, [216, 233, 255]),
                            (0.6, [196, 218, 249]),
                            (1.0, [176, 203, 242]),
                        ],
                    );
                    let visuals = ui.visuals_mut();
                    visuals.selection.bg_fill = egui::Color32::WHITE;
                    visuals.weak_text_color = Some(egui::Color32::from_rgb(34, 71, 133));
                }
                requested_sort = self.library_section(ui);
                self.playlists_section(ui);
            });
        requested_sort
    }

    /// Tracks, albums, the album list and Favorites.
    pub(crate) fn library_section(&mut self, ui: &mut egui::Ui) -> Option<Sort> {
        let mut requested_sort = None;
        let mut play = None;
        ui.add_space(6.0);
        ui.label(
            RichText::new("LIBRARY")
                .strong()
                .small()
                .color(ui.visuals().selection.stroke.color),
        );
        let album_list = self.album_list.open;
        let server = self.library.jellyfin == Some(self.library.selected);
        let web = self.dialogs.services.web_open;
        let normal =
            !web && !server && !album_list && self.library.favorites != Some(self.library.selected);
        let by_album = self.library.playlists[self.library.selected].sort == Sort::Album;
        if navigation_item(ui, normal && !by_album, "Tracks")
            .on_hover_text("Show this playlist sorted by track title")
            .clicked()
        {
            requested_sort = Some(Sort::Title);
            self.close_discovery();
            self.dialogs.services.web_open = false;
            self.album_list.open = false;
        }
        if navigation_item(ui, normal && by_album, "Albums")
            .on_hover_text("Browse albums in this playlist")
            .clicked()
        {
            self.album_grid.enabled = true;
            requested_sort = Some(Sort::Album);
            self.close_discovery();
            self.dialogs.services.web_open = false;
            self.album_list.open = false;
        }
        if navigation_item(ui, !web && album_list, "Album list")
            .on_hover_text("All your music as a tree: artist, album, track")
            .clicked()
        {
            self.album_list.open = true;
            self.close_discovery();
            self.dialogs.services.web_open = false;
        }
        let favorites_selected = self
            .library
            .favorites
            .is_some_and(|index| self.library.selected == index);
        let favorites = navigation_item(ui, !web && !album_list && favorites_selected, "Favorites");
        if let Some(list) = self.library.jellyfin
            && !self.library.jellyfin_hidden
        {
            let custom = matches!(
                self.library.playlists[list].cover,
                playlist_art::Choice::File(_)
            );
            let item = crate::ui::navigation::item_with_icon(
                ui,
                !web && server && !album_list,
                "Jellyfin",
                !custom,
            )
            .on_hover_text("Browse server music · Right-click to refresh or manage");
            if custom {
                let rect = egui::Rect::from_center_size(
                    item.rect.left_center() + egui::vec2(17., 0.),
                    egui::Vec2::splat(22.),
                );
                self.playlist_art.paint(
                    ui,
                    rect,
                    &self.library.playlists[list],
                    self.views.get(&list),
                    false,
                );
            }
            if let Some(c) = self.playlist_art.dropped(&item) {
                self.change_art(list, c);
            }
            if item.double_clicked() {
                self.close_discovery();
                self.dialogs.services.web_open = false;
                self.select_jellyfin(list);
                play = Some(list);
            } else if item.clicked() {
                self.close_discovery();
                self.dialogs.services.web_open = false;
                self.select_jellyfin(list);
                self.sync_jellyfin(ui.ctx());
            }
            item.context_menu(|ui| {
                if ui
                    .button("Change local cover…")
                    .on_hover_text("Only on this computer. Jellyfin is unchanged.")
                    .clicked()
                {
                    ui.close();
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("Artwork", crate::background::EXTENSIONS)
                        .pick_file()
                    {
                        self.change_art(list, playlist_art::Choice::File(path));
                    }
                }
                if ui.button("Generate cover").clicked() {
                    self.change_art(list, playlist_art::Choice::Generate);
                    ui.close();
                }
                if custom && ui.button("Reset local cover").clicked() {
                    self.change_art(list, playlist_art::Choice::Auto);
                    ui.close();
                }
                ui.separator();
                if self.dialogs.jellyfin.copy_button(ui) {
                    ui.close();
                }
                if ui.button("Refresh library").clicked() {
                    ui.close();
                    self.sync_jellyfin(ui.ctx());
                }
                if ui.button("Hide from sidebar").clicked() {
                    ui.close();
                    self.hide_jellyfin();
                }
                if ui.button("Media servers…").clicked() {
                    ui.close();
                    self.open_media_servers(ui.ctx());
                }
            });
        }
        if navigation_item(ui, self.dialogs.activity_open, "Activity")
            .on_hover_text("Listening history and statistics")
            .clicked()
        {
            self.dialogs.activity_open = true;
        }
        if let Some(i) = self.library.favorites
            && self.library.playlist_art.size > 0
        {
            let rect = egui::Rect::from_center_size(
                favorites.rect.left_center() + egui::vec2(17., 0.),
                egui::Vec2::splat(22.),
            );
            self.playlist_art.paint(
                ui,
                rect,
                &self.library.playlists[i],
                self.views.get(&i),
                true,
            );
        }
        let mut art = self.playlist_art.dropped(&favorites);
        favorites.context_menu(|ui| {
            crate::ui::navigation::menu(ui);
            if let Some(c) = playlist_art::menu(ui) {
                art = Some(c);
            }
        });
        if let Some(c) = art {
            let i = self.library.favorites_index_or_create();
            self.change_art(i, c);
        }
        if favorites.clicked() {
            self.close_discovery();
            self.dialogs.services.web_open = false;
            self.album_grid.enabled = false;
            self.album_list.open = false;
            let index = self.library.favorites_index_or_create();
            self.library.selected = index;
            self.save();
        }
        if favorites.double_clicked() {
            let index = self.library.favorites_index_or_create();
            self.library.selected = index;
            play = Some(index);
        }
        if let Some(index) = play {
            self.start_playlist(index, &ui.ctx().clone());
        }
        requested_sort
    }

    /// The user's playlists with their buttons and context menus.
    pub(crate) fn playlists_section(&mut self, ui: &mut egui::Ui) {
        let mut leave_search = false;
        let ctx = &ui.ctx().clone();

        let album_list = self.album_list.open;
        let mut play = None;
        ui.add_space(2.0);
        ui.separator();
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("PLAYLISTS")
                    .strong()
                    .small()
                    .color(ui.visuals().selection.stroke.color),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add(egui::Button::new(RichText::new("+").size(18.)).frame(false))
                    .on_hover_text("New playlist")
                    .clicked()
                {
                    self.dialogs.playlist_dialog = Some(PlaylistDialog::Name {
                        target: None,
                        name: String::new(),
                    });
                }
            });
        });
        let mut selected = self.library.selected;
        ui.horizontal_wrapped(|ui| {
            if ui
                .small_button("Smart")
                .on_hover_text("New smart playlist from a saved query")
                .clicked()
            {
                self.dialogs.playlist_dialog = Some(PlaylistDialog::Smart {
                    target: None,
                    name: String::new(),
                    query: String::new(),
                });
            }
            if ui
                .small_button("Import…")
                .on_hover_text("Import playlists")
                .clicked()
            {
                self.import_playlists(ctx);
                selected = self.library.selected;
            }
        });
        ui.add_space(3.);
        let mut action = None;
        let mut reorder = None;
        let mut art = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            let indices = self.library.sidebar_playlists();
            for &index in &indices {
                if crate::services::grouped(&self.library.playlists[index]) { continue; }
                let list = &self.library.playlists[index];
                let pinned = list.pinned || Some(index) == self.library.favorites;
                let response = ui
                    .horizontal(|ui| {
                        let (rect, gutter) = ui.allocate_exact_size(
                            egui::vec2(13.0, ui.spacing().interact_size.y),
                            if pinned {
                                egui::Sense::click()
                            } else {
                                egui::Sense::hover()
                            },
                        );
                        if pinned {
                            let center = rect.center();
                            let stroke =
                                egui::Stroke::new(1.3_f32, ui.visuals().text_color());
                            for ((x1, y1), (x2, y2)) in [
                                ((0.0, -5.0), (5.0, 0.0)),
                                ((2.5, -2.5), (0.0, 0.0)),
                                ((-2.5, -2.5), (2.5, 2.5)),
                                ((0.0, 0.0), (-4.5, 4.5)),
                            ] {
                                ui.painter().line_segment(
                                    [
                                        center + egui::vec2(x1, y1),
                                        center + egui::vec2(x2, y2),
                                    ],
                                    stroke,
                                );
                            }
                        }
                        let size = (self.library.playlist_art.size.min(48) as f32)
                            .min((ui.available_width() - 50.).max(0.));
                        let cover = if size > 0. {
                            let (r, resp) = ui.allocate_exact_size(
                                egui::Vec2::splat(size), egui::Sense::click_and_drag()
                            );
                            self.playlist_art.paint(ui, r, list, self.views.get(&index), false);
                            Some(resp)
                        } else {
                            None
                        };
                        let button = ui.add_sized(
                            [ui.available_width(), ui.spacing().interact_size.y.max(size)],
                            egui::Button::selectable(
                                !self.dialogs.services.web_open && !album_list && selected == index,
                                (list.name.as_str(), egui::Atom::grow()),
                            )
                            .wrap_mode(egui::TextWrapMode::Truncate)
                            .sense(egui::Sense::click_and_drag()),
                        )
                        .on_hover_text(&list.name)
                        .union(gutter);
                        if let Some(c) = cover { button.union(c) } else { button }
                    })
                    .inner;
                if response.clicked() {
leave_search=true;self.dialogs.services.web_open=false;
                    selected = index;
                    self.album_list.open = false;
                }
                if response.double_clicked() {
                    selected = index;
                    play = Some(index);
                }
                if response.drag_started_by(egui::PointerButton::Primary) {
                    response.dnd_set_drag_payload(index);
                }
                if let Some(from) = response.dnd_hover_payload::<usize>()
                    && self.library.can_move_playlist(*from, index)
                    && let Some(pointer) = ctx.pointer_interact_pos()
                {
                    let after = pointer.y >= response.rect.center().y;
                    let y = if after {
                        response.rect.bottom()
                    } else {
                        response.rect.top()
                    };
                    ui.painter().hline(
                        response.rect.left()..=ui.max_rect().right(),
                        y,
                        egui::Stroke::new(2.0_f32, ui.visuals().selection.stroke.color),
                    );
                    if response.dnd_release_payload::<usize>().is_some() {
                        reorder = Some((*from, index, after));
                    }
                }
                if let Some(choice) = self.playlist_art.dropped(&response) {
                    art = Some((index, choice));
                }
                response.context_menu(|ui| {
                    crate::ui::navigation::menu(ui);
                    if let Some(choice) = playlist_art::menu(ui) {
                        art = Some((index, choice));
                    }
                    ui.separator();
                    if Some(index) != self.library.favorites {
                        let label = if list.pinned { "Unpin" } else { "Pin" };
                        if ui.button(label).clicked() {
                            action = Some((index, PlaylistAction::TogglePin));
                            ui.close();
                        }
                        ui.separator();
                    }
                    if list.smart_query.is_some() {
                        if ui.button("Edit smart query").clicked() {
                            action = Some((index, PlaylistAction::EditSmartQuery));
                            ui.close();
                        }
                        if ui.button("Refresh from query").clicked() {
                            action = Some((index, PlaylistAction::RefreshSmart));
                            ui.close();
                        }
                        if ui.button("Make normal playlist").clicked() {
                            action = Some((index, PlaylistAction::MakeNormal));
                            ui.close();
                        }
                        ui.separator();
                    } else {
                        if ui.button("Make smart playlist").clicked() {
                            action = Some((index, PlaylistAction::EditSmartQuery));
                            ui.close();
                        }
                        if list.watch_folder.is_some() {
                            if ui
                                .button("Stop watching folder")
                                .on_hover_text(
                                    list.watch_folder
                                        .as_deref()
                                        .map(|f| f.display().to_string())
                                        .unwrap_or_default(),
                                )
                                .clicked()
                            {
                                action = Some((index, PlaylistAction::StopWatching));
                                ui.close();
                            }
                        } else if ui
                            .button("Watch folder…")
                            .on_hover_text(
                                "Add new audio files from a folder to this playlist automatically and re-read changed tags",
                            )
                            .clicked()
                        {
                            action = Some((index, PlaylistAction::WatchFolder));
                            ui.close();
                        }
                        ui.separator();
                    }
                    for (label, item) in [
                        ("Rename", PlaylistAction::Rename),
                        ("Duplicate", PlaylistAction::Copy),
                        ("Delete", PlaylistAction::Delete),
                        ("Export (absolute paths)", PlaylistAction::ExportAbsolute),
                        ("Export (relative paths)", PlaylistAction::ExportRelative),
                    ] {
                        if ui.button(label).clicked() {
                            action = Some((index, item));
                            ui.close();
                        }
                    }
                });
            }
            self.service_groups(ui, &indices, &mut selected, &mut play, &mut action);
if selected!=self.library.selected{leave_search=true;}
        });
        if leave_search {
            self.close_discovery();
        }
        if let Some((index, choice)) = art {
            self.change_art(index, choice);
        }
        let order_changed =
            reorder.is_some_and(|(from, to, after)| self.library.move_playlist(from, to, after));
        if selected != self.library.selected || order_changed {
            self.library.selected = selected;
            self.save_view();
        }
        if order_changed {
            // Snapshots refer to playlist positions, which just moved.
            self.undo.clear();
            self.redo.clear();
        }
        if let Some((index, action)) = action {
            self.playlist_action(index, action, ctx);
        }
        if let Some(index) = play {
            self.start_playlist(index, ctx);
        }
    }
}
