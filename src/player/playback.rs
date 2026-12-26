use crate::*;
impl Player {
    pub(crate) fn volume_adjusted(&mut self) {
        self.volume_changed = true;
        self.volume_save_at = Some(Instant::now() + Duration::from_millis(300));
        if let Some(playing) = &self.playing {
            playing.sink.set_volume(self.effective_volume());
        }
    }

    pub(crate) fn effective_volume(&self) -> f32 {
        if !self.library.muted {
            (self.library.volume
                * self.sleep.multiplier(self.playing.as_ref())
                * self.dialogs.levels.gain())
            .min(1.0)
        } else {
            Default::default()
        }
    }

    pub(crate) fn toggle_mute(&mut self) {
        self.library.toggle_mute();
        self.volume_adjusted();
    }

    pub(crate) fn flush_volume(&mut self, ctx: &egui::Context) {
        if let Some(deadline) = self.volume_save_at {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                self.volume_save_at = None;
                self.persist_library(false);
            } else {
                ctx.request_repaint_after(remaining);
            }
        }
    }

    pub(crate) fn record_play(&mut self) {
        let Some(playing) = &mut self.playing else {
            return;
        };
        if playing.counted || playing.sink.is_paused() || playing.sink.output.is_none() {
            return;
        }
        playing.counted = true;
        if self.listening.stats.paused {
            return;
        }
        let Some(path) = self
            .library
            .track_path(playing.id)
            .map(|path| path.to_path_buf())
        else {
            return;
        };
        let title = playing.media.title.clone();
        let artist = playing.media.artist.clone();
        self.record_activity(path, &title, &artist);
    }

    pub(crate) fn record_activity(&mut self, path: PathBuf, title: &str, artist: &str) {
        self.overview.invalidate();
        let log = std::sync::Arc::make_mut(&mut self.listening);
        log.stats.record(listening::now(), title, artist);
        log.record(path, title, artist);
        self.home_recent = None;
        self.listening_ranks = None;
        self.save_listening();
        if self.smart_queries().any(|query| query.uses_stats()) {
            self.smart_refresh.again = true;
        }
    }

    /// Build the playback order around a track identity. Coordinates are
    /// looked up once here; no caller has to keep a `(list, index)` in sync
    /// with the library after a reorder.
    pub(crate) fn plan(&mut self, id: TrackId) {
        let Some((list, index)) = self.library.locate(id) else {
            return;
        };
        self.queue_order_edited = false;
        self.order_list = Some(list);
        let ids = &self.library.playlists[list].ids;
        let len = ids.len();
        self.order.clear();
        if self.library.shuffle {
            self.order
                .extend(ids.iter().copied().filter(|&item| item != id));
            self.order.shuffle(&mut rand::rng());
            self.order.insert(0, id);
            self.cursor = 0;
        } else if let Some(view) = self.views.get(&list) {
            self.order.extend(view.order.iter().map(|&i| ids[i]));
            self.order.extend_from_slice(&ids[view.tracks.len()..len]);
            self.cursor = self
                .order
                .iter()
                .position(|&item| item == id)
                .unwrap_or(index);
        } else {
            self.order.extend_from_slice(ids);
            self.cursor = index;
        }
    }

    pub(crate) fn show_track(&mut self, id: TrackId, sink: audio::AudioTrack, ctx: &egui::Context) {
        self.dialogs.services.embedded.close();
        let Some(track) = self.library.locate(id) else {
            return;
        };
        let duration = sink.duration;
        let path = &self.library.playlists[track.0].tracks[track.1];
        // Tags, embedded cover and sidecar artwork are the slow part of a
        // track change. Show a title-only snapshot now; finish_media_job()
        // replaces it as soon as the worker returns.
        let media = Media::placeholder(path);
        self.artwork_url = self
            .library
            .artwork_urls
            .get(path)
            .cloned()
            .unwrap_or_default();
        self.gapless_generation = self.gapless_generation.wrapping_add(1);
        self.media_generation = self.media_generation.wrapping_add(1);
        let generation = self.media_generation;
        let (send, receive) = mpsc::channel();
        self.media_job = Some((generation, receive));
        let quality = if jellyfin::is_entry(path) {
            self.library.jellyfin_quality
        } else {
            Default::default()
        };
        let original_info = if quality == quality::Quality::Original && stream::is_media(path) {
            Some(quality::original(
                path,
                Some(sink.source.codec),
                sink.media_bytes,
                duration.or_else(|| stream::media(path)?.duration),
            ))
        } else {
            None
        };
        let (probe, original_pending) = if quality.bitrate().is_some() {
            let (tx, rx) = mpsc::channel();
            (Some(tx), Some(rx))
        } else {
            (None, None)
        };
        let read_path = path.clone();
        let paint = ctx.clone();
        std::thread::spawn(move || {
            let mut media = Media::read(&read_path);
            if media.cover.is_none() {
                media.cover = jellyfin::cover(&read_path, 1024);
            }
            let _ = send.send(media);
            paint.request_repaint();
            // For a track opened directly as MP3, probe just byte zero of the original.
            if let Some(tx) = probe {
                let bytes = crate::http_file::HttpFile::open(stream::url(&read_path))
                    .ok()
                    .and_then(|file| symphonia::core::io::MediaSource::byte_len(&file));
                let _ = tx.send(quality::original(&read_path, None, bytes, duration));
                paint.request_repaint();
            }
        });
        self.lastfm.track_changed();
        self.account_audio(true);
        if self.spectrum_at.take().is_some() {
            self.spectrum.clear();
        }
        self.playing = Some(Playing {
            original_info,
            original_pending,
            quality,
            id,
            counted: false,
            stats_pos: Duration::ZERO,
            lastfm: lastfm::Listen::default(),
            sink,
            duration,
            media,
            cover: None,
            online_cover: None,
            online_url: None,
            local_cover_attempted: false,
            artwork_wait: None,
            lookup: None,
            artwork_status: "",
            timed_lyrics: Vec::new(),
            lyrics_lookup: None,
            lyrics_status: String::new(),
            lyrics_online: false,
        });
        if let Ok(media_keys) = &mut self.media_keys {
            media_keys.track_changed();
        }
        // Plugins, artwork and online lyrics need the real tags, so they
        // start in finish_media_job() instead of seeing the placeholder.
    }

    /// Playback entry point. Locations are derived and may move, the ID is not.
    pub(crate) fn start(&mut self, id: TrackId, ctx: &egui::Context) {
        #[cfg(windows)]
        if self.dialogs.services.spotify_player.owns_transport()
            || self.video_path(id).is_some_and(services::web_track)
        {
            if let Some(link) = self.video_path(id).and_then(services::track_link) {
                self.play_embedded(id, "spotify".into(), ctx);
                self.dialogs.services.spotify_player.request(&link);
                return;
            }
            if !self.can_overlap(id) {
                self.dialogs.services.spotify_player.close();
            }
        }
        {
            self.cancel_video_request();
            if self
                .library
                .track_path(id)
                .or_else(|| self.video_path(id))
                .is_some_and(services::eligible)
            {
                self.request_video(id, ctx);
                return;
            }
        }
        if self
            .library
            .track_path(id)
            .is_some_and(|p| services::unavailable(p) && services::widget_track(p).is_none())
        {
            self.show_notice(
                "No playable audio. Right-click the track and choose Link local audio file…",
            );
            return;
        }
        if let Some(key) = self.video_path(id).and_then(services::widget_track) {
            self.play_embedded(id, key, ctx);
            return;
        }
        let mut request = track_open::Request::new(track_open::Exhausted::Report);
        self.add_candidate(
            &mut request,
            id,
            {
                if (self.library.shuffle || self.queue_order_edited)
                    && self.order_list.is_some()
                    && self.order.contains(&id)
                    && (self.dialogs.services.embedded.row.is_some() || self.playing.is_none())
                {
                    track_open::Then::Cursor(self.cursor)
                } else {
                    track_open::Then::Start
                }
            },
            "Could not play track",
        );
        self.request_open(request, ctx);
    }

    /// Start a whole playlist: a random entry when shuffle is on, otherwise
    /// the first entry in the current sort order.
    pub(crate) fn start_playlist(&mut self, list: usize, ctx: &egui::Context) {
        if let Some(id) = self.playlist_first(list) {
            // Starting a shuffled playlist is a fresh queue. A plain skip
            // retains its existing permutation.
            if self.library.shuffle && self.video_path(id).is_some_and(services::web_track) {
                self.plan(id);
            }
            self.start(id, ctx);
        }
    }
    pub(crate) fn playlist_first(&self, list: usize) -> Option<TrackId> {
        let len = self.library.playlists[list].tracks.len();
        let order = self.views.get(&list).map(|view| view.order.as_slice());
        let index = playlist_entry(len, self.library.shuffle, order)?;
        self.library.track_id((list, index))
    }

    // A queued library track must go through the normal open request so that
    // its entry is consumed exactly once, including after an embedded song.
    pub(crate) fn advance_embedded(&mut self, next: TrackId, ctx: &egui::Context) {
        if self.play_queue.next().is_some_and(|(_, id)| id == next)
            && self.library.locate(next).is_some()
        {
            self.step(1, ctx);
        } else {
            self.start(next, ctx);
        }
    }

    pub(crate) fn step(&mut self, offset: isize, ctx: &egui::Context) {
        if self.step_pending(offset, ctx) {
            return;
        }
        let mut request =
            track_open::Request::new(track_open::Exhausted::StopIfEnded).stepping(offset);
        if offset > 0 {
            self.queue_candidates(&mut request);
        }
        self.playlist_candidates(&mut request, offset);
        self.request_open(request, ctx);
    }

    /// Rows after (or before) the order cursor, in the order they are tried.
    pub(crate) fn playlist_candidates(&self, request: &mut track_open::Request, offset: isize) {
        if self.order_list.is_none() {
            return;
        }
        // Manual Next (button, taskbar, media key) must honour Repeat::All just
        // like the automatic transition does.
        let mut candidate = gapless_ui::step_cursor(
            self.library.repeat,
            self.adjacent_cursor(offset),
            self.order.len(),
            offset,
        );
        while let Some(cursor) = candidate
            && let Some(&id) = self.order.get(cursor)
            && self.library.locate(id).is_some()
        {
            self.add_candidate(
                request,
                id,
                track_open::Then::Cursor(cursor),
                "Skipped unreadable track",
            );
            candidate = cursor.checked_add_signed(offset);
        }
    }

    pub(crate) fn previous_restarts_track(&self) -> bool {
        self.library.restart_track_on_previous
            && self
                .playing
                .as_ref()
                .is_some_and(|playing| playing.sink.get_pos() > Duration::from_secs(3))
    }

    pub(crate) fn previous(&mut self, ctx: &egui::Context) {
        if self.previous_restarts_track() && self.seek(Duration::ZERO, ctx) {
            return;
        }
        if let Some(anchor) = self.order_id()
            && self.playing.as_ref().is_some_and(|p| p.id != anchor)
        {
            let mut request = track_open::Request::new(track_open::Exhausted::Report);
            self.add_candidate(
                &mut request,
                anchor,
                track_open::Then::Previous,
                "Could not play previous track",
            );
            self.request_open(request, ctx);
        } else {
            self.step(-1, ctx);
        }
    }

    pub(crate) fn seek(&mut self, target: Duration, ctx: &egui::Context) -> bool {
        let Some(playing) = &self.playing else {
            return false;
        };
        match playing.sink.try_seek(target) {
            Ok(()) => {
                self.status.clear();
                self.sync_presence();
                ctx.request_repaint();
                true
            }
            Err(error) => {
                self.status = format!("Could not seek: {error}");
                false
            }
        }
    }

    pub(crate) fn resume(&mut self, ctx: &egui::Context) {
        if let Some(p) = self.playing.as_ref().filter(|p| p.sink.failed) {
            if self
                .library
                .track_path(p.id)
                .is_some_and(jellyfin::is_entry)
            {
                self.switch_quality(p.quality, ctx);
                return;
            }
            self.reopen_audio(ctx, false);
            return;
        }
        if let Some(playing) = &self.playing {
            playing.sink.play();
            self.record_play();
            self.sync_presence();
        } else if self.opening() {
            self.play_when_opened();
        } else {
            let mut request = track_open::Request::new(track_open::Exhausted::Report);
            self.queue_candidates(&mut request);
            if let Some(id) = self.playlist_first(self.library.selected) {
                if self.play_queue.is_empty()
                    && self.library.track_path(id).is_some_and(|p| {
                        services::eligible(p) || services::widget_track(p).is_some()
                    })
                {
                    self.start(id, ctx);
                    return;
                }
                self.add_candidate(
                    &mut request,
                    id,
                    track_open::Then::Start,
                    "Could not play track",
                );
            }
            self.request_open(request, ctx);
        }
    }

    pub(crate) fn stop(&mut self) {
        self.stop_playback(false);
    }
    pub(crate) fn stop_playback(&mut self, keep_order: bool) {
        self.dialogs.levels = Default::default();
        #[cfg(windows)]
        if self.dialogs.services.spotify_player.owns_transport() {
            self.dialogs.services.spotify_player.close();
        }
        self.account_audio(true);
        self.cancel_video_request();
        self.dialogs.services.embedded.close();
        self.sleep.clear_track();
        self.clear_open_notice();
        self.open_job = None;
        self.observe_lastfm();
        self.lastfm.track_changed();
        self.save_playback(Duration::ZERO);
        self.playing = None;
        self.waveforms.forget();
        if !keep_order {
            self.clear_order();
        }
        self.sync_presence();
    }

    pub(crate) fn pause(&self) {
        if let Some(playing) = &self.playing {
            playing.sink.pause();
            self.sync_presence();
        }
    }

    #[cfg(windows)]
    pub(crate) fn spotify_queue_row(&self) -> Option<TrackId> {
        let host = &self.dialogs.services.embedded;
        let id = host.spotify_anchor.or(host.row).filter(|_| host.spotify)?;
        (self.order_id() == Some(id)
            || self.library.locate(id).is_some()
            || self.play_queue.current_search == Some(id)
            || self.discovery_neighbor(id, 0).is_some())
        .then_some(id)
    }
    pub(crate) fn toggle_shuffle(&mut self) {
        #[cfg(windows)]
        if self.dialogs.services.spotify_player.active && self.spotify_queue_row().is_none() {
            if self.dialogs.services.spotify_player.status.can_shuffle {
                self.dialogs.services.spotify_player.command(2);
            }
            return;
        }
        self.library.shuffle = !self.library.shuffle;
        #[cfg(windows)]
        let anchor = self
            .spotify_queue_row()
            .or(self.dialogs.services.embedded.row);
        #[cfg(not(windows))]
        let anchor = self.dialogs.services.embedded.row;
        if let Some(id) = anchor
            && self.library.locate(id).is_none()
        {
            self.plan_discovery(id);
        }
        if let Some(id) = self.order_id() {
            self.plan(id);
        }
        self.save();
    }

    pub(crate) fn transport_id(&self) -> Option<TrackId> {
        if let Some(id) = self.dialogs.services.embedded.row {
            return Some(id);
        }
        self.playing.as_ref().map(|p| p.id)
    }
}
