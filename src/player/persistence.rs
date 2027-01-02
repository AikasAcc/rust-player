use crate::*;
impl Player {
    pub(crate) fn sync_cache_paths(&self) {
        let paths = self
            .library
            .playlists
            .iter()
            .flat_map(|playlist| &playlist.tracks)
            .filter(|path| !crate::stream::is_stream(path))
            .cloned()
            .collect();
        self.indexer.set_paths(paths);
    }

    pub(crate) fn invalidate_search(&mut self) {
        self.album_grid.invalidate();
        self.search_results = None;
        self.facets = None;
    }

    pub(crate) fn save(&mut self) {
        self.cached_favorite = None;
        self.invalidate_search();
        self.volume_save_at = None;
        if self.library.prune_favorites() {
            // Favorites rows may have been removed or repointed to a relinked
            // source. A cached view would still contain the old rows and can
            // make the UI index past the end of the shorter playlist.
            invalidate_favorites_cache(self.library.favorites, &mut self.views, &mut self.indexing);
        }
        self.sync_cache_paths();
        self.persist_library(true);
    }

    /// Selection and sorting change the visible rows, but never the file set
    /// or queue. Do not copy all library paths to the indexer in that case.
    pub(crate) fn save_view(&mut self) {
        self.home_recent = None;
        self.invalidate_search();
        self.persist_library(false);
    }

    pub(crate) fn persist_library(&mut self, include_queue: bool) {
        let mut notices = Vec::new();
        if !self.prepare_backup(
            self.library_path.clone(),
            "library.invalid-",
            "settings",
            &mut notices,
        ) {
            return;
        }
        // listening.json is written by record_play(), which backs it up right
        // before its own enqueue. A failure there must not block settings.
        // Serialize on the UI thread, let the worker do the atomic write.
        // The snapshot belongs to the state right now, so a later save simply
        // replaces it in the worker's queue. The backup stays pending until the
        // worker confirms that the replacement reached the disk.
        match serde_json::to_vec(&self.library) {
            Ok(bytes) => {
                self.save_worker.enqueue(self.library_path.clone(), bytes);
                self.volume_changed = false;
                self.volume_save_at = None;
                if !notices.is_empty() {
                    self.status = notices.join(" ");
                }
            }
            Err(error) => {
                notices.push(format!("Could not save playlists or settings: {error}"));
                self.status = notices.join(" ");
            }
        }
        if include_queue {
            self.save_queue();
        }
    }

    /// Persist only the explicit "PLAY NEXT" entries. The playlist part of the
    /// queue is derived from the current order and is saved with playback.json.
    pub(crate) fn save_queue(&mut self) {
        let path = self.library_path.with_file_name("queue.json");
        let mut notices = Vec::new();
        if !self.prepare_backup(path.clone(), "queue.invalid-", "queue", &mut notices) {
            return;
        }
        match serde_json::to_vec(&self.play_queue) {
            Ok(bytes) => {
                self.save_worker.enqueue(path, bytes);
                if !notices.is_empty() {
                    self.status = notices.join(" ");
                }
            }
            Err(error) => {
                notices.push(format!("Could not save queue: {error}"));
                self.status = notices.join(" ");
            }
        }
    }

    /// Copy a corrupt file before its replacement is written. `false` aborts
    /// the save so the original stays untouched for a later retry.
    pub(crate) fn prepare_backup(
        &mut self,
        path: PathBuf,
        prefix: &str,
        label: &str,
        notices: &mut Vec<String>,
    ) -> bool {
        if !self.backup.should_back_up(&path) {
            return true;
        }
        match Library::back_up_invalid_json(&path, prefix) {
            Ok(backup) => {
                self.backup.mark_backed_up(path);
                notices.push(format!(
                    "Saved a copy of unreadable {label} to {}",
                    backup.display()
                ));
                true
            }
            Err(error) => {
                self.status = format!("Could not back up unreadable {label}: {error}");
                false
            }
        }
    }

    pub(crate) fn read_playback(&mut self) -> Option<SavedTrack> {
        let path = self.library_path.with_file_name("playback.json");
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
            Err(error) => {
                self.status = format!("Could not read saved playback: {error}");
                return None;
            }
        };
        let saved: SavedTrack = match serde_json::from_slice(&bytes) {
            Ok(Some(saved)) => saved,
            Ok(None) => return None,
            Err(error) => {
                self.status = format!("Could not read saved playback: {error}");
                self.backup.need(path.clone());
                self.back_up_invalid_playback(&path);
                return None;
            }
        };
        let missing_id = saved.id.is_none();
        let saved = self.normalize_saved(saved)?;
        if missing_id {
            self.write_playback(Some(saved.clone()));
        }
        Some(saved)
    }

    /// Refresh identity, coordinates and path of a persisted track together.
    /// Both restore paths use this so a reorder cannot leave them disagreeing.
    pub(crate) fn normalize_saved(&self, mut saved: SavedTrack) -> Option<SavedTrack> {
        let id = saved.resolve(&self.library)?;
        saved.id = Some(id);
        if let Some(track) = self.library.locate(id) {
            saved.track = track;
        }
        if let Some(path) = self.library.track_path(id) {
            saved.path = path.to_path_buf();
        }
        Some(saved)
    }

    pub(crate) fn restore_playback(&mut self, ctx: &egui::Context) {
        let Some(saved) = self.read_playback() else {
            return;
        };
        let Some(id) = saved.id else {
            return;
        };
        if self.library.locate(id).is_none() {
            return;
        }
        let mut request =
            track_open::Request::new(track_open::Exhausted::Report).restoring(saved.position);
        self.add_candidate(
            &mut request,
            id,
            track_open::Then::Restore,
            "Could not restore last track",
        );
        self.request_open(request, ctx);
    }

    pub(crate) fn back_up_invalid_playback(&mut self, path: &std::path::Path) {
        if !self.backup.should_back_up(path) {
            return;
        }
        match Library::back_up_invalid_json(path, "playback.invalid-") {
            Ok(backup) => {
                self.backup.mark_backed_up(path.to_path_buf());
                self.status = format!(
                    "Saved a copy of unreadable playback state to {}",
                    backup.display()
                );
            }
            Err(error) => {
                self.status = format!("Could not back up unreadable playback state: {error}");
            }
        }
    }

    pub(crate) fn save_playback(&mut self, position: Duration) {
        let Some(playing) = &self.playing else { return };
        let id = playing.id;
        // The coordinates are only written for older builds; identity is the ID.
        let track = self.library.locate(id).unwrap_or((0, 0));
        let saved = SavedTrack {
            id: Some(id),
            track,
            path: self
                .library
                .track_path(id)
                .map(PathBuf::from)
                .unwrap_or_default(),
            position,
        };
        self.write_playback(Some(saved));
    }

    pub(crate) fn write_playback(&mut self, saved: Option<SavedTrack>) {
        let path = self.library_path.with_file_name("playback.json");
        let mut notices = Vec::new();
        if !self.prepare_backup(
            path.clone(),
            "playback.invalid-",
            "playback state",
            &mut notices,
        ) {
            return;
        }
        match serde_json::to_vec(&saved) {
            Ok(bytes) => {
                self.save_worker.enqueue(path, bytes);
                if !notices.is_empty() {
                    self.status = notices.join(" ");
                }
            }
            Err(error) => {
                notices.push(format!("Could not save playback: {error}"));
                self.status = notices.join(" ");
            }
        }
    }

    pub(crate) fn previously_saved(&mut self) -> Option<SavedTrack> {
        self.read_playback()
    }

    pub(crate) fn refresh_playback_ids(&mut self, saved: Option<SavedTrack>) {
        let locations = &self.library.locations;
        self.play_queue.retain(|id| locations.contains_key(&id));
        let cursor = self.cursor;
        self.cursor = remap_order(&mut self.order, locations, cursor);
        self.order_list = self
            .order
            .first()
            .and_then(|id| locations.get(id))
            .map(|loc| loc.0);
        if let Some(playing) = &mut self.playing {
            if locations.contains_key(&playing.id) {
                // The ID survives the reorder; no coordinate rebase is needed.
                let position = playing.sink.get_pos();
                self.save_playback(position);
                return;
            }
            self.observe_lastfm();
            self.lastfm.track_changed();
            self.playing = None;
            self.clear_order();
            self.sync_presence();
            self.write_playback(None);
        } else if let Some(saved) = saved {
            let saved = self.normalize_saved(saved);
            self.write_playback(saved);
        }
    }

    pub(crate) fn save_listening(&mut self) {
        let path = self.library_path.with_file_name("listening.json");
        let mut notices = Vec::new();
        if !self.prepare_backup(
            path.clone(),
            "listening.invalid-",
            "listening activity",
            &mut notices,
        ) {
            return;
        }
        // Serializing takes about 0.13 s with 250,000 songs, so the save
        // worker does it from a shared snapshot instead of the UI thread.
        let listening = std::sync::Arc::clone(&self.listening);
        self.save_worker.enqueue_with(path, move || {
            serde_json::to_vec(&*listening)
                .map_err(|error| format!("Could not save listening activity: {error}"))
        });
        if !notices.is_empty() {
            self.status = notices.join(" ");
        }
    }

    /// Report disk failures and retire pending backups on the next frame.
    pub(crate) fn finish_saves(&mut self) {
        for report in self.save_worker.take_reports() {
            match report.error {
                Some(error) => {
                    // The corrupt original is still on disk. Require a fresh
                    // backup before the next attempt can overwrite it.
                    self.backup.failed(report.path);
                    self.status = error;
                }
                None => self.backup.written(&report.path),
            }
        }
    }
}
