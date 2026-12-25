use crate::*;
impl Player {
    pub(crate) fn import(&mut self, paths: Vec<PathBuf>, ctx: &egui::Context) {
        self.import_into(self.library.selected, paths, ctx);
    }

    /// Reads `paths` on a worker thread and adds them to playlist `list`.
    pub(crate) fn import_into(&mut self, list: usize, paths: Vec<PathBuf>, ctx: &egui::Context) {
        if paths.is_empty() {
            return;
        }
        if self.library.jellyfin == Some(list) {
            self.play_first_import = false;
            self.status = "Choose a local playlist before adding tracks.".into();
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        self.imports.push((list, rx));
        self.status = "Importing audio…".into();
        std::thread::spawn(move || {
            let _ = tx.send(library::collect(paths));
            ctx.request_repaint();
        });
    }

    pub(crate) fn append_import(
        &mut self,
        list: usize,
        tracks: Vec<PathBuf>,
        skipped: usize,
        play: bool,
        ctx: &egui::Context,
    ) {
        let count = tracks.len();
        let playlist = &mut self.library.playlists[list];
        let first_new = playlist.tracks.len();
        playlist.tracks.extend(tracks);
        self.library.rebuild_locations();
        let new_tracks = &self.library.playlists[list].tracks[first_new..];
        if std::sync::Arc::make_mut(&mut self.listening)
            .mark_added(new_tracks.iter().map(PathBuf::as_path), listening::now())
        {
            self.save_listening();
        }
        let first_id = if play {
            self.library.playlists[list].ids.get(first_new).copied()
        } else {
            None
        };
        self.refresh_smart_playlists(ctx);
        let playlist = &self.library.playlists[list];
        if self.order_list == Some(list) {
            let mut extra: Vec<_> = playlist.ids.iter().skip(first_new).copied().collect();
            if self.library.shuffle {
                extra.shuffle(&mut rand::rng());
            }
            self.order.extend(extra);
        }
        self.status = if skipped == 0 {
            format!("Added {count} tracks")
        } else {
            format!("Added {count} tracks. Skipped {skipped} unsupported or unreadable items.")
        };
        self.save();
        if let Some(id) = first_id {
            self.library.selected = list;
            self.start(id, ctx);
        }
    }

    pub(crate) fn finish_imports(&mut self, ctx: &egui::Context) {
        let mut index = 0;
        while index < self.imports.len() {
            let (list, rx) = &self.imports[index];
            let list = *list;
            match rx.try_recv() {
                Ok((tracks, skipped)) => {
                    self.imports.remove(index);
                    let play = std::mem::take(&mut self.play_first_import);
                    self.append_import(list, tracks, skipped, play, ctx);
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.imports.remove(index);
                    self.status = "Import could not be completed.".into();
                }
                Err(mpsc::TryRecvError::Empty) => index += 1,
            }
        }
    }

    /// Re-read all playlist views after a tag or ReplayGain change.
    pub(crate) fn refresh_metadata(&mut self, ctx: &egui::Context) {
        for list in 0..self.library.playlists.len() {
            self.views.remove(&list);
            self.indexing.remove(&list);
            self.request_index(list, ctx);
        }
        self.invalidate_search();
        self.thumbs.invalidate_all();
        self.playlist_art.clear();
        if let Some(cache) = &mut self.album_grid.covers {
            cache.invalidate_all();
        }
    }

    pub(crate) fn smart_queries(&self) -> impl Iterator<Item = search::Query> + '_ {
        self.library
            .playlists
            .iter()
            .filter_map(|playlist| playlist.smart_query.as_deref())
            .map(search::Query::compile)
    }

    /// Starts another smart playlist update when plays were counted, when a
    /// `DURING LAST` query may have changed, or when the library changed
    /// while the last update ran; and applies finished updates.
    pub(crate) fn poll_smart_refresh(&mut self, ctx: &egui::Context) {
        self.finish_smart_refresh(ctx);
        if self.smart_refresh.job.is_some() {
            return;
        }
        let due = self
            .smart_refresh
            .started
            .is_some_and(|started| started.elapsed() >= Duration::from_secs(600))
            && self.smart_queries().any(|query| query.uses_time());
        if std::mem::take(&mut self.smart_refresh.again) || due {
            self.refresh_smart_playlists(ctx);
        }
    }

    pub(crate) fn finish_smart_refresh(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.smart_refresh.job else {
            return;
        };
        let results = match job.try_recv() {
            Ok(results) => results,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Vec::new(),
        };
        self.smart_refresh.job = None;
        let mut updates: Vec<(usize, Vec<PathBuf>, Vec<TrackId>)> = Vec::new();
        for (list, query_text, tracks) in results {
            let Some(playlist) = self.library.playlists.get(list) else {
                continue;
            };
            // The query was edited or the playlist moved meanwhile; the
            // next update has the right answer.
            if playlist.smart_query.as_deref() != Some(query_text.as_str()) {
                continue;
            }
            let mut old_ids = HashMap::new();
            for (path, id) in playlist.tracks.iter().zip(playlist.ids.iter()) {
                old_ids.insert(library::path_key(path), *id);
            }
            // Zero is replaced by `rebuild_locations` with a fresh,
            // collision-free identity.
            let ids: Vec<TrackId> = tracks
                .iter()
                .map(|path| {
                    old_ids
                        .get(&library::path_key(path))
                        .copied()
                        .unwrap_or(TrackId(0))
                })
                .collect();
            if tracks != playlist.tracks || ids != playlist.ids {
                updates.push((list, tracks, ids));
            }
        }
        let changed = !updates.is_empty();
        let mut selected_changed = false;
        for (list, tracks, ids) in updates {
            selected_changed |= list == self.library.selected;
            let playlist = &mut self.library.playlists[list];
            playlist.tracks = tracks;
            playlist.ids = ids;
            self.views.remove(&list);
            self.indexing.remove(&list);
        }
        if changed {
            self.library.rebuild_locations();
            self.invalidate_search();
            if selected_changed {
                self.track_selection.clear();
            }
            self.save();
            ctx.request_repaint();
        }
        if std::mem::take(&mut self.smart_refresh.report) {
            self.status = if changed {
                "Smart playlists updated".into()
            } else {
                "Smart playlists are already up to date".into()
            };
        }
    }

    /// Rebuild smart playlists from the ordinary library playlists. Membership
    /// is materialized so sorting, playback order and stable IDs keep working;
    /// only the query editor changes the list contents.
    /// The queries run on a background thread; `finish_smart_refresh` applies
    /// the result. Some(false) means there is no smart playlist, Some(true)
    /// that an update started (or will start after the running one).
    /// None means that source metadata is still being indexed. Retain the
    /// saved membership and IDs until every source playlist is ready.
    pub(crate) fn refresh_smart_playlists(&mut self, ctx: &egui::Context) -> Option<bool> {
        if !self
            .library
            .playlists
            .iter()
            .any(|p| p.smart_query.is_some())
        {
            return Some(false);
        }
        let mut waiting = false;
        for list in 0..self.library.playlists.len() {
            let playlist = &self.library.playlists[list];
            if playlist.smart_query.is_none()
                && self.views.get(&list).map_or(0, |v| v.tracks.len()) < playlist.tracks.len()
            {
                self.request_index(list, ctx);
                waiting = true;
            }
        }
        if waiting {
            return None;
        }
        if self.smart_refresh.job.is_some() {
            self.smart_refresh.again = true;
            return Some(true);
        }
        let queries: Vec<(usize, String)> = self
            .library
            .playlists
            .iter()
            .enumerate()
            .filter_map(|(list, playlist)| Some((list, playlist.smart_query.clone()?)))
            .collect();
        let stats = queries
            .iter()
            .any(|(_, query)| search::Query::compile(query).uses_stats());
        // Copying the metadata is the only part on this thread; matching and
        // sorting a large library happen in the background.
        let mut universe = Vec::new();
        let mut seen = HashSet::new();
        for (list, playlist) in self.library.playlists.iter().enumerate() {
            if playlist.smart_query.is_some() {
                continue;
            }
            if let Some(view) = self.views.get(&list) {
                for (path, info) in playlist.tracks.iter().zip(&view.tracks) {
                    if seen.insert(library::path_key(path)) {
                        universe.push(SmartSource {
                            path: path.clone(),
                            info: info.clone(),
                            stats: if stats {
                                self.listening.stats(path)
                            } else {
                                search::Stats::default()
                            },
                        });
                    }
                }
            }
        }
        let (tx, rx) = mpsc::channel();
        let repaint = ctx.clone();
        let now = listening::now();
        std::thread::spawn(move || {
            let results: SmartResult = queries
                .into_iter()
                .map(|(list, query)| {
                    let tracks = smart_query_members(&query, &universe, now);
                    (list, query, tracks)
                })
                .collect();
            let _ = tx.send(results);
            repaint.request_repaint();
        });
        self.smart_refresh.job = Some(rx);
        self.smart_refresh.started = Some(Instant::now());
        Some(true)
    }

    pub(crate) fn request_index(&mut self, list: usize, ctx: &egui::Context) {
        let playlist = &self.library.playlists[list];
        let cached = self.views.get(&list).map_or(0, |view| view.tracks.len());
        if cached >= playlist.tracks.len() || self.indexing.contains_key(&list) {
            return;
        }
        let tracks = playlist.tracks[cached..].to_vec();

        self.indexing
            .insert(list, self.indexer.request(tracks, ctx));
    }

    /// Title from the owning playlist view only. A different playlist can have
    /// a row at the same index, but that row is a different track; borrowing its
    /// title would silently relabel the queued entry.
    pub(crate) fn view_title(
        views: &HashMap<usize, PlaylistView>,
        list: usize,
        track: usize,
    ) -> Option<String> {
        views
            .get(&list)
            .and_then(|view| view.tracks.get(track))
            .filter(|info| !info.title.is_empty())
            .map(|info| info.title.clone())
    }

    /// Best-known title for a stable ID from indexed playlist views. Mirrors
    /// the lookup used by the queue panel so saved labels stay identical.
    pub(crate) fn queued_title(&self, id: TrackId) -> Option<String> {
        let (list, track) = self.library.locate(id)?;
        Self::view_title(&self.views, list, track)
    }

    /// Queued titles are snapshots taken when a row was added. Re-read them
    /// once fresh metadata arrives, e.g. after a tag edit or ReplayGain scan.
    pub(crate) fn refresh_queue_titles(&mut self) {
        let titles: HashMap<TrackId, String> = self
            .play_queue
            .queued_tracks()
            .into_iter()
            .filter_map(|id| self.queued_title(id).map(|title| (id, title)))
            .collect();
        if self.play_queue.refresh_titles(&titles) {
            self.save_queue();
        }
    }

    pub(crate) fn finish_indexes(&mut self, ctx: &egui::Context) {
        let mut changed = Vec::new();
        self.indexing.retain(|&list, rx| match rx.try_recv() {
            Ok(reply) => {
                let view = reply.finish(
                    self.views.remove(&list),
                    &self.library,
                    &self.listening,
                    list,
                );
                self.views.insert(list, view);
                changed.push(list);
                false
            }
            Err(mpsc::TryRecvError::Disconnected) => false,
            Err(mpsc::TryRecvError::Empty) => true,
        });
        if !changed.is_empty() {
            // Only the album list's own sources make it rebuild.
            if changed.iter().any(|&list| {
                self.library.playlists.get(list).is_some_and(|playlist| {
                    Some(list) != self.library.favorites
                        && playlist.smart_query.is_none()
                        && !playlist.album_list
                })
            }) {
                self.library_generation += 1;
            }
            self.invalidate_search();
            // Fresh metadata can change which tracks a saved query matches.
            self.refresh_smart_playlists(ctx);
            self.refresh_queue_titles();
        }
        if let Some(id) = self.order_id()
            && !self.queue_order_edited
            && !self.library.shuffle
            && self
                .library
                .locate(id)
                .is_some_and(|track| changed.contains(&track.0))
        {
            self.plan(id);
        }
    }

    /// Rebuild every cached playlist view, for example after the group
    /// format changed. Track information stays cached.
    pub(crate) fn rebuild_views(&mut self) {
        for list in self.views.keys().copied().collect::<Vec<_>>() {
            if list >= self.library.playlists.len() {
                continue;
            }
            if let Some(view) = self.views.remove(&list) {
                self.views.insert(
                    list,
                    PlaylistView::for_list(view.tracks, &self.library, &self.listening, list),
                );
            }
        }
    }
}
