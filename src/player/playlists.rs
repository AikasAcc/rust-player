use crate::*;
impl Player {
    pub(crate) fn delete_playlist(&mut self, list: usize) {
        if self.library.jellyfin == Some(list) {
            self.dialogs.jellyfin.cancel_library_refresh();
            self.library.jellyfin_hidden = false;
        }
        let saved = self.previously_saved();
        let rebase = |index: usize| match index.cmp(&list) {
            std::cmp::Ordering::Less => Some(index),
            std::cmp::Ordering::Equal => None,
            std::cmp::Ordering::Greater => Some(index - 1),
        };
        self.navigation = Default::default();
        self.library.playlists.remove(list);
        self.library.favorites = self.library.favorites.and_then(rebase);
        self.library.jellyfin = self.library.jellyfin.and_then(rebase);
        if self.library.playlists.is_empty() {
            self.library.playlists = Library::default().playlists;
        }
        self.library.selected = rebase(self.library.selected)
            .unwrap_or_else(|| list.min(self.library.playlists.len() - 1));
        self.views.clear();
        self.indexing.clear();
        self.undo.clear();
        self.redo.clear();
        self.imports.retain_mut(|(index, _)| {
            if let Some(new) = rebase(*index) {
                *index = new;
                true
            } else {
                false
            }
        });
        self.library.rebuild_locations();
        self.save();
        self.refresh_playback_ids(saved);
    }

    pub(crate) fn unique_playlist_name(&self, name: &str) -> String {
        self.library.unique_playlist_name(name)
    }

    pub(crate) fn playlist_action(
        &mut self,
        index: usize,
        action: PlaylistAction,
        ctx: &egui::Context,
    ) {
        match action {
            PlaylistAction::TogglePin => {
                let playlist = &mut self.library.playlists[index];
                playlist.pinned = !playlist.pinned;
                self.save();
            }
            PlaylistAction::Rename => {
                self.dialogs.playlist_dialog = Some(PlaylistDialog::Name {
                    target: Some(index),
                    name: self.library.playlists[index].name.clone(),
                });
            }
            PlaylistAction::EditSmartQuery => {
                let playlist = &self.library.playlists[index];
                self.dialogs.playlist_dialog = Some(PlaylistDialog::Smart {
                    target: Some(index),
                    name: playlist.name.clone(),
                    query: playlist.smart_query.clone().unwrap_or_default(),
                });
            }
            PlaylistAction::RefreshSmart => {
                match self.refresh_smart_playlists(ctx) {
                    Some(_) => {
                        self.smart_refresh.report = true;
                        self.status = "Updating smart playlists…".into();
                    }
                    None => {
                        self.status = "Smart playlists will refresh when indexing finishes".into()
                    }
                }
                self.request_index(index, ctx);
            }
            PlaylistAction::MakeNormal => {
                self.library.playlists[index].smart_query = None;
                self.status = "Smart query removed; the current tracks were kept".into();
                self.save();
            }
            PlaylistAction::Copy => {
                let mut playlist = self.library.playlists[index].clone();
                playlist.ids.clear();
                playlist.pinned = false;
                playlist.watch_folder = None;
                playlist.album_list = false;
                playlist.sidebar_position = None;
                playlist.name = self.unique_playlist_name(&format!("{} (Copy)", playlist.name));
                self.library.playlists.push(playlist);
                self.library.rebuild_locations();
                self.library.selected = self.library.playlists.len() - 1;
                self.save();
            }
            PlaylistAction::Delete => {
                self.dialogs.playlist_dialog = Some(PlaylistDialog::Delete(index))
            }
            PlaylistAction::WatchFolder => self.choose_watch_folder(index),
            PlaylistAction::StopWatching => {
                self.library.playlists[index].watch_folder = None;
                self.save();
                self.show_notice("Stopped watching the folder. The tracks stay in the playlist.");
            }
            PlaylistAction::ExportAbsolute | PlaylistAction::ExportRelative => {
                let playlist = self.library.playlists[index].clone();
                let name = playlist
                    .name
                    .replace(['<', '>', ':', '"', '/', '\\', '|', '?', '*'], "_");
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("M3U8 playlist", &["m3u8"])
                    .set_file_name(format!("{name}.m3u8"))
                    .save_file()
                {
                    let mode = if matches!(action, PlaylistAction::ExportRelative) {
                        playlist_io::PathMode::Relative
                    } else {
                        playlist_io::PathMode::Absolute
                    };
                    let (send, receive) = mpsc::channel();
                    self.playlist_exports.push(receive);
                    let label = playlist.name.clone();
                    let ctx = ctx.clone();
                    std::thread::spawn(move || {
                        let result = playlist_io::export(&playlist, &path, mode)
                            .map_err(|error| error.to_string());
                        let _ = send.send((label, result));
                        ctx.request_repaint();
                    });
                    self.status = "Exporting playlist…".into();
                }
            }
        }
    }

    pub(crate) fn import_playlists(&mut self, ctx: &egui::Context) {
        let Some(paths) = rfd::FileDialog::new()
            .add_filter("Playlist files", playlist_io::EXTENSIONS)
            .pick_files()
        else {
            return;
        };
        let (send, receive) = mpsc::channel();
        self.playlist_imports.push(receive);
        let ctx = ctx.clone();
        self.status = "Importing playlists…".into();
        std::thread::spawn(move || {
            let results = paths
                .into_iter()
                .map(|path| {
                    playlist_io::import(&path)
                        .map_err(|error| format!("{}: {error}", path.display()))
                })
                .collect();
            let _ = send.send(results);
            ctx.request_repaint();
        });
    }

    /// Apply playlist file I/O results on the UI thread. Parsing and writing
    /// happened on worker threads; only library mutation and status stay here.
    pub(crate) fn finish_playlist_io(&mut self) {
        let mut imports = Vec::new();
        self.playlist_imports.retain(|rx| match rx.try_recv() {
            Ok(results) => {
                imports.push(results);
                false
            }
            Err(mpsc::TryRecvError::Disconnected) => false,
            Err(mpsc::TryRecvError::Empty) => true,
        });
        for results in imports {
            let mut imported = 0;
            let mut skipped = 0;
            let mut errors = Vec::new();
            for result in results {
                match result {
                    Ok((mut playlist, ignored)) => {
                        playlist.name = self.unique_playlist_name(&playlist.name);
                        self.library.playlists.push(playlist);
                        imported += 1;
                        skipped += ignored;
                    }
                    Err(error) => errors.push(error),
                }
            }
            // Importing N playlists used to rebuild the whole location/ID map N
            // times. New playlists have no IDs yet, so one pass is equivalent.
            if imported > 0 {
                self.library.rebuild_locations();
                self.library.selected = self.library.playlists.len() - 1;
            }
            self.status = format!("Imported {imported} playlists");
            if skipped > 0 {
                self.status
                    .push_str(&format!(" · Skipped {skipped} unsupported entries"));
            }
            if !errors.is_empty() {
                self.status.push_str(&format!(" · {}", errors.join(" · ")));
            }
            if imported > 0 {
                self.save();
            }
        }

        let mut exports = Vec::new();
        self.playlist_exports.retain(|rx| match rx.try_recv() {
            Ok(result) => {
                exports.push(result);
                false
            }
            Err(mpsc::TryRecvError::Disconnected) => false,
            Err(mpsc::TryRecvError::Empty) => true,
        });
        for (name, result) in exports {
            self.status = match result {
                Ok(()) => format!("Exported “{name}”"),
                Err(error) => format!("Could not export playlist: {error}"),
            };
        }
    }

    pub(crate) fn toggle_favorite(&mut self) {
        if let Some(id) = self.transport_id() {
            self.toggle_favorite_id(id);
        }
    }

    /// Toggle a track by identity, whether it is currently playing or only a row.
    pub(crate) fn toggle_favorite_id(&mut self, id: TrackId) {
        let playing_in_favorites = self
            .playing
            .as_ref()
            .is_some_and(|playing| playing.id == id);
        let path = self
            .library
            .track_path(id)
            .map(std::path::Path::to_path_buf);
        let path = path.or_else(|| self.discovery_favorite_path(id));
        let Some(path) = path else {
            return;
        };
        let index = self.library.favorites_index_or_create();
        let matches = self.library.favorite_entries(&path);
        if matches.is_empty() {
            self.library.add_favorite(&path);
            invalidate_favorites_cache(Some(index), &mut self.views, &mut self.indexing);
            self.save();
            return;
        }

        if let Some(active) = self.dialogs.services.embedded.row
            && let Some((list, entry)) = self.library.locate(active)
            && list == index
            && matches.contains(&entry)
        {
            self.dialogs.services.embedded.detached_path = self
                .library
                .track_path(active)
                .map(std::path::Path::to_path_buf);
        }
        if playing_in_favorites
            && self
                .library
                .locate(id)
                .is_some_and(|(list, _)| list == index)
        {
            // The sink keeps playing the file. Point the identity at the same
            // path in another playlist before the favorite entry disappears.
            let replacement = self
                .library
                .playlists
                .iter()
                .enumerate()
                .filter(|(list, _)| *list != index)
                .find_map(|(list, playlist)| {
                    playlist
                        .tracks
                        .iter()
                        .position(|track| same_path(track, &path))
                        .map(|entry| (list, entry))
                })
                .and_then(|track| self.library.track_id(track));
            if let Some(new_id) = replacement {
                self.playing.as_mut().expect("active track").id = new_id;
                self.plan(new_id);
            }
        }
        let saved = self.previously_saved();
        self.library.remove_favorite_entries(&matches);
        self.indexing.remove(&index);
        if let Some(view) = self.views.remove(&index) {
            let mut metadata = view.tracks;
            for entry in matches.iter().rev() {
                if *entry < metadata.len() {
                    metadata.remove(*entry);
                }
            }
            self.views.insert(
                index,
                PlaylistView::for_list(metadata, &self.library, &self.listening, index),
            );
        }
        self.save();
        self.refresh_playback_ids(saved);
    }

    fn snapshot_playlist(
        &self,
        list: usize,
        previous: Option<&PlaylistSnapshot>,
    ) -> PlaylistSnapshot {
        use std::sync::Arc;
        let playlist = &self.library.playlists[list];
        let view = self.views.get(&list);
        // Share only exact matches. Stable IDs survive reorders, but a relink
        // or a tag edit can change the data associated with the same ID.
        let mut positions = None;
        let mut prior = |index: usize| {
            let old = previous?;
            let id = playlist.ids.get(index)?;
            let pos = if old.ids.get(index) == Some(id) {
                index
            } else {
                *positions
                    .get_or_insert_with(|| {
                        old.ids
                            .iter()
                            .copied()
                            .enumerate()
                            .map(|(i, id)| (id, i))
                            .collect::<HashMap<_, _>>()
                    })
                    .get(id)?
            };
            Some((old, pos))
        };
        let tracks = playlist
            .tracks
            .iter()
            .enumerate()
            .map(|(i, path)| {
                prior(i)
                    .and_then(|(old, pos)| old.tracks.get(pos))
                    .filter(|p| p.as_os_str() == path.as_os_str())
                    .cloned()
                    .unwrap_or_else(|| Arc::from(path.as_path()))
            })
            .collect();
        let metadata = view
            .into_iter()
            .flat_map(|v| &v.tracks)
            .enumerate()
            .map(|(i, info)| {
                prior(i)
                    .and_then(|(old, pos)| old.metadata.get(pos))
                    .filter(|p| p.as_ref() == info)
                    .cloned()
                    .unwrap_or_else(|| Arc::new(info.clone()))
            })
            .collect();
        PlaylistSnapshot {
            list,
            tracks,
            ids: playlist.ids.clone(),
            metadata,
            has_view: view.is_some(),
            sort: playlist.sort,
            descending: playlist.descending,
            favorites: (Some(list) == self.library.favorites)
                .then(|| self.library.favorite_ids.clone()),
        }
    }

    pub(crate) fn record_edit(&mut self, list: usize) {
        let prior = self.undo.iter().rev().find(|s| s.list == list);
        self.undo.push(self.snapshot_playlist(list, prior));
        if self.undo.len() > 64 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub(crate) fn apply_playlist_snapshot(&mut self, snapshot: PlaylistSnapshot) {
        let saved = self.previously_saved();
        {
            let playlist = &mut self.library.playlists[snapshot.list];
            playlist.tracks = snapshot
                .tracks
                .into_iter()
                .map(|path| path.to_path_buf())
                .collect();
            playlist.ids = snapshot.ids;
            playlist.sort = snapshot.sort;
            playlist.descending = snapshot.descending;
        }
        if let Some(favorites) = snapshot.favorites {
            self.library.favorite_ids = favorites;
        }
        self.indexing.remove(&snapshot.list);
        self.views.remove(&snapshot.list);
        if snapshot.has_view {
            self.views.insert(
                snapshot.list,
                PlaylistView::for_list(
                    snapshot
                        .metadata
                        .into_iter()
                        .map(std::sync::Arc::unwrap_or_clone)
                        .collect(),
                    &self.library,
                    &self.listening,
                    snapshot.list,
                ),
            );
        }
        self.cached_favorite = None;
        self.invalidate_search();
        self.library.rebuild_locations();
        self.save();
        self.refresh_playback_ids(saved);
        self.clear_track_selection();
    }

    pub(crate) fn undo_edit(&mut self) {
        let Some(snapshot) = self.undo.pop() else {
            self.status = "Nothing to undo.".into();
            return;
        };
        self.redo
            .push(self.snapshot_playlist(snapshot.list, Some(&snapshot)));
        self.apply_playlist_snapshot(snapshot);
        self.status = "Undid playlist edit.".into();
    }

    pub(crate) fn redo_edit(&mut self) {
        let Some(snapshot) = self.redo.pop() else {
            self.status = "Nothing to redo.".into();
            return;
        };
        self.undo
            .push(self.snapshot_playlist(snapshot.list, Some(&snapshot)));
        self.apply_playlist_snapshot(snapshot);
        self.status = "Redid playlist edit.".into();
    }

    pub(crate) fn edit_track(&mut self, (list, index): Track, edit: TrackEdit) {
        if self.library.jellyfin == Some(list) {
            return;
        }
        let len = self.library.playlists[list].tracks.len();
        let changed = match edit {
            TrackEdit::Move(other) => index.max(other) < len,
            TrackEdit::Reorder(target) => index < len && target != index,
        };
        if changed {
            self.record_edit(list);
        }
        let saved = self.previously_saved();
        let playlist = &mut self.library.playlists[list];
        apply_track_edit(&mut playlist.ids, index, edit);
        apply_track_edit(&mut playlist.tracks, index, edit);
        if Some(list) == self.library.favorites {
            apply_track_edit(&mut self.library.favorite_ids, index, edit);
        }
        self.indexing.remove(&list);
        if let Some(view) = self.views.remove(&list) {
            let mut metadata = view.tracks;
            apply_track_edit(&mut metadata, index, edit);
            self.views.insert(
                list,
                PlaylistView::for_list(metadata, &self.library, &self.listening, list),
            );
        }
        self.library.rebuild_locations();
        self.save();
        self.refresh_playback_ids(saved);
        if matches!(edit, TrackEdit::Move(_) | TrackEdit::Reorder(_))
            && !self.library.shuffle
            && self.order_list == Some(list)
            && let Some(id) = self.order_id()
        {
            self.plan(id);
        }
    }

    pub(crate) fn enqueue_tracks(&mut self, list: usize, indices: &[usize]) {
        let mut added = 0;
        for &index in indices {
            let Some(id) = self.library.track_id((list, index)) else {
                continue;
            };
            let title = self
                .views
                .get(&list)
                .and_then(|view| view.tracks.get(index))
                .map(|track| track.title.clone())
                .filter(|title| !title.is_empty())
                .unwrap_or_else(|| file_title(&self.library.playlists[list].tracks[index]));
            self.play_queue.push(id, title);
            added += 1;
        }
        if added > 0 {
            self.save_queue();
            self.status = if added == 1 {
                "Added 1 track to the queue.".into()
            } else {
                format!("Added {added} tracks to the queue.")
            };
        }
    }

    pub(crate) fn remove_tracks(&mut self, list: usize, indices: &[usize]) {
        if self.library.jellyfin == Some(list) {
            self.status = "Jellyfin is read-only. Manage tracks on your server.".into();
            return;
        }
        let total = self.library.playlists[list].tracks.len();
        let mut unique: Vec<_> = indices
            .iter()
            .copied()
            .filter(|index| *index < total)
            .collect();
        unique.sort_unstable();
        unique.dedup();
        if unique.is_empty() {
            return;
        }
        self.record_edit(list);
        let saved = self.previously_saved();
        let favorites = Some(list) == self.library.favorites;
        {
            let playlist = &mut self.library.playlists[list];
            for &index in unique.iter().rev() {
                if index < playlist.ids.len() {
                    playlist.ids.remove(index);
                }
                if index < playlist.tracks.len() {
                    playlist.tracks.remove(index);
                }
            }
        }
        if favorites {
            for &index in unique.iter().rev() {
                if index < self.library.favorite_ids.len() {
                    self.library.favorite_ids.remove(index);
                }
            }
        }
        self.indexing.remove(&list);
        if let Some(view) = self.views.remove(&list) {
            let mut metadata = view.tracks;
            for &index in unique.iter().rev() {
                if index < metadata.len() {
                    metadata.remove(index);
                }
            }
            self.views.insert(
                list,
                PlaylistView::for_list(metadata, &self.library, &self.listening, list),
            );
        }
        self.library.rebuild_locations();
        self.save();
        self.refresh_playback_ids(saved);
        self.status = if unique.len() == 1 {
            "Removed 1 track.".into()
        } else {
            format!("Removed {} tracks.", unique.len())
        };
    }

    pub(crate) fn clear_track_selection(&mut self) {
        self.track_selection.clear();
        self.track_anchor = None;
    }

    pub(crate) fn open_containing_folder(&mut self, path: PathBuf) {
        let folder = path.parent().map(PathBuf::from).unwrap_or(path);
        let result = std::process::Command::new("explorer.exe")
            .arg(folder)
            .spawn()
            .map(|_| ());
        if let Err(error) = result {
            self.status = format!("Could not open the containing folder: {error}");
        }
    }
}
