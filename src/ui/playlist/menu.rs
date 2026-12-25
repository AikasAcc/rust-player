use super::*;

impl Player {
    pub(super) fn track_menu(ui: &mut egui::Ui, row: RowMenu<'_>, actions: &mut RowActions) {
        let RowMenu {
            list,
            index,
            selected,
            youtube,
            title,
            library,
            plugins,
            selection,
            tag_idle,
            rename_idle,
            convert_idle,
            tools_idle,
            relink_idle,
        } = row;
        let playlist = &library.playlists[list];
        let path = &playlist.tracks[index];
        let mut targets: Vec<_> = if selected {
            selection.iter().copied().collect()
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
            actions.video = library.track_id((list, index));
            ui.close();
        }
        if let Some(url) = crate::services::track_link(path) {
            #[cfg(windows)]
            if ui.button("Play in Spotify Web Player").clicked() {
                actions.spotify_play = library.track_id((list, index));
                ui.close();
            }
            ui.hyperlink_to("View on Spotify", url);
        }
        if crate::services::unavailable(path) && ui.button("Link local audio file…").clicked() {
            ui.close();
            if let Some(id) = library.track_id((list, index)) {
                actions.link_audio = Some((id, path.clone()));
            }
        }
        if crate::ui::navigation::action(ui, &format!("Add to Play Queue{suffix}"), "Queue")
            .clicked()
        {
            actions.enqueue_many = Some(targets.clone());
            ui.close();
        }
        ui.menu_button(format!("Add to playlist{suffix}"), |ui| {
            if let Some(dest) = super::super::playlist_destination::choose(ui, library, Some(list))
            {
                actions.copy_tracks = Some((
                    dest,
                    targets
                        .iter()
                        .map(|&i| playlist.tracks[i].clone())
                        .collect(),
                ));
            }
        });
        if crate::ui::navigation::action(ui, &format!("Toggle favorite{suffix}"), "Favorites")
            .clicked()
        {
            actions.favorite_many = Some(targets.clone());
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
                    actions.rate_many = Some((targets.clone(), stars));
                    ui.close();
                }
            }
            if ui.button("No rating").clicked() {
                actions.rate_many = Some((targets.clone(), 0));
                ui.close();
            }
        });
        let mut plugin_entries = plugins.menus().peekable();
        if plugin_entries.peek().is_some() {
            ui.menu_button("Plugins", |ui| {
                for (plugin, items) in plugin_entries {
                    for item in items {
                        if ui.button(item).clicked() {
                            actions.plugin_menu = Some((plugin, item.clone(), targets.clone()));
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
                actions.tag_many = Some(targets.clone());
                ui.close();
            }
            let idle = tag_idle;
            if ui
                .add_enabled(
                    idle,
                    egui::Button::new(format!("Look up tags online…{suffix}")),
                )
                .clicked()
            {
                actions.musicbrainz_many = Some(targets.clone());
                ui.close();
            }
            ui.add_enabled_ui(idle, |ui| {
                ui.menu_button("Cover", |ui| {
                    if ui.button(format!("Embed image…{suffix}")).clicked() {
                        actions.cover_many = Some(targets.clone());
                        ui.close();
                    }
                    if ui.button("Save embedded cover to folder").clicked() {
                        actions.extract_many = Some(targets.clone());
                        ui.close();
                    }
                });
            });
            if ui
                .add_enabled(
                    rename_idle,
                    egui::Button::new(format!("Rename / move files…{suffix}")),
                )
                .clicked()
            {
                actions.rename_many = Some(targets.clone());
                ui.close();
            }
            if ui
                .add_enabled(convert_idle, egui::Button::new(format!("Convert…{suffix}")))
                .clicked()
            {
                actions.convert_many = Some(targets.clone());
                ui.close();
            }
            ui.menu_button("Analyze", |ui| {
                let idle = tools_idle;
                if ui
                    .add_enabled(idle, egui::Button::new(format!("Dynamic range{suffix}")))
                    .clicked()
                {
                    actions.tool_many =
                        Some((crate::ui::tools::Kind::DynamicRange, targets.clone()));
                    ui.close();
                }
                if ui
                    .add_enabled(idle, egui::Button::new(format!("Check files{suffix}")))
                    .clicked()
                {
                    actions.tool_many = Some((crate::ui::tools::Kind::Check, targets.clone()));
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
                    actions.abx_pair = Some(targets.clone());
                    ui.close();
                }
            });
        }
        ui.separator();
        if ui
            .add_enabled(relink_idle, egui::Button::new("Find missing files…"))
            .clicked()
        {
            actions.find_missing = true;
            ui.close();
        }
        if !row_is_stream && crate::ui::navigation::action(ui, "Properties", "About").clicked() {
            actions.properties = Some(path.clone());
            ui.close();
        }
        if !row_is_stream
            && crate::ui::navigation::action(ui, "Open containing folder", "Folder").clicked()
        {
            actions.folder = Some(path.clone());
            ui.close();
        }
        ui.separator();
        if playlist.smart_query.is_none()
            && crate::ui::navigation::action(ui, &format!("Remove from playlist{suffix}"), "Remove")
                .clicked()
        {
            actions.remove_many = Some(targets.clone());
            ui.close();
        }
        if playlist.smart_query.is_none() && playlist.sort == Sort::Added {
            if ui
                .add_enabled(index > 0, egui::Button::new("Move up"))
                .clicked()
            {
                actions.edit = Some((index, TrackEdit::Move(index - 1)));
                ui.close();
            }
            if ui
                .add_enabled(
                    index + 1 < playlist.tracks.len(),
                    egui::Button::new("Move down"),
                )
                .clicked()
            {
                actions.edit = Some((index, TrackEdit::Move(index + 1)));
                ui.close();
            }
        }
    }
}
