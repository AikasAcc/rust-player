use crate::*;
impl Player {
    /// Collect background ReplayGain scans without blocking the UI thread.
    pub(crate) fn finish_gain_jobs(&mut self, ctx: &egui::Context) {
        let mut finished = Vec::new();
        self.gain_jobs.retain(|path, rx| match rx.try_recv() {
            Ok(result) => {
                finished.push((path.clone(), result));
                false
            }
            Err(mpsc::TryRecvError::Disconnected) => false,
            Err(mpsc::TryRecvError::Empty) => true,
        });
        for (path, result) in finished {
            let status = match result {
                Ok(report) => format!(
                    "Wrote {:+.2} dB (peak {:.6}, {:.1} LUFS)",
                    report.gain_db, report.peak, report.loudness_lufs
                ),
                Err(error) => format!("Scan failed: {error}"),
            };
            if self
                .dialogs
                .track_properties
                .as_ref()
                .is_some_and(|properties| properties.path == path)
                && let Some(properties) = &mut self.dialogs.track_properties
            {
                properties.status.clone_from(&status);
            }
            self.show_notice(&status);
            self.refresh_metadata(ctx);
            ctx.request_repaint();
        }
    }

    /// Apply the background tag read to the current track. The generation
    /// makes rapid track changes discard stale results; the cover texture and
    /// network lookups stay on the UI thread.
    /// Open the properties dialog immediately and read tags on a worker.
    pub(crate) fn open_track_properties(&mut self, path: PathBuf, ctx: &egui::Context) {
        let (send, receive) = mpsc::channel();
        self.property_jobs.insert(path.clone(), receive);
        self.dialogs.track_properties = Some(TrackProperties::loading(path.clone()));
        let paint = ctx.clone();
        std::thread::spawn(move || {
            let properties = TrackProperties::read(path);
            let _ = send.send(properties);
            paint.request_repaint();
        });
    }

    /// Fill a still-loading properties dialog with the worker's result.
    pub(crate) fn finish_property_jobs(&mut self) {
        let mut ready = Vec::new();
        self.property_jobs
            .retain(|path, receiver| match receiver.try_recv() {
                Ok(properties) => {
                    ready.push((path.clone(), properties));
                    false
                }
                Err(mpsc::TryRecvError::Disconnected) => false,
                Err(mpsc::TryRecvError::Empty) => true,
            });
        for (path, properties) in ready {
            if self
                .dialogs
                .track_properties
                .as_ref()
                .is_some_and(|open| open.path == path && open.loading)
            {
                self.dialogs.track_properties = Some(properties);
            }
        }
    }

    pub(crate) fn open_tag_editor(&mut self, paths: Vec<PathBuf>) {
        self.dialogs.tag_editor = Some(TagEditor {
            paths,
            ..TagEditor::default()
        });
    }

    /// Hand a bulk edit to a worker thread so hundreds of files never block
    /// the UI. Each field is independently Keep / Set / Clear.
    pub(crate) fn start_tag_job(&mut self, editor: TagEditor, ctx: &egui::Context) {
        let values = (
            editor.title.value(),
            editor.artist.value(),
            editor.album.value(),
            editor.album_artist.value(),
            editor.genre.value(),
            editor.year.value(),
        );
        let paths = editor.paths;
        if paths.is_empty() || values == (None, None, None, None, None, None) {
            self.status = "No tag fields selected".into();
            return;
        }
        let total = paths.len();
        let (tx, rx) = mpsc::channel();
        let paint = ctx.clone();
        std::thread::spawn(move || {
            for path in &paths {
                let result = tagging::write_batch(
                    path,
                    tagging::BatchEdit {
                        title: values.0.as_deref(),
                        artist: values.1.as_deref(),
                        album: values.2.as_deref(),
                        album_artist: values.3.as_deref(),
                        genre: values.4.as_deref(),
                        year: values.5.as_deref(),
                    },
                );
                let _ = tx.send(result);
            }
            paint.request_repaint();
        });
        self.tag_job = Some(TagJob {
            total,
            received: 0,
            errors: Vec::new(),
            rx,
            verb: "Tagged",
        });
        self.status = format!("Writing tags for {total} files…");
    }

    pub(crate) fn finish_tag_jobs(&mut self, ctx: &egui::Context) {
        let mut done = false;
        if let Some(job) = &mut self.tag_job {
            loop {
                match job.rx.try_recv() {
                    Ok(Ok(())) => job.received += 1,
                    Ok(Err(error)) => {
                        job.received += 1;
                        if !job.errors.contains(&error) {
                            job.errors.push(error);
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        done = true;
                        break;
                    }
                }
            }
            done |= job.received >= job.total;
            if done {
                let ok = job.received.saturating_sub(job.errors.len());
                let errors = job.errors.clone();
                let verb = job.verb;
                let files = if ok == 1 { "file" } else { "files" };
                self.status = if errors.is_empty() {
                    format!("{verb} {ok} {files}")
                } else {
                    format!(
                        "{verb} {ok} {files} · {} failed: {}",
                        errors.len(),
                        errors.first().map_or("", String::as_str)
                    )
                };
            } else {
                self.status = format!("Writing tags… {}/{}", job.received, job.total);
            }
        }
        if done {
            self.tag_job = None;
            self.refresh_metadata(ctx);
        }
    }

    pub(crate) fn finish_media_job(&mut self, ctx: &egui::Context) {
        if let Some(p) = &mut self.playing
            && let Some(rx) = &p.original_pending
        {
            match rx.try_recv() {
                Ok(info) => {
                    p.original_info.get_or_insert(info);
                    p.original_pending = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => p.original_pending = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let ready = match &self.media_job {
            Some((generation, receiver)) => match receiver.try_recv() {
                Ok(media) => Some((*generation, media)),
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.media_job = None;
                    self.sync_presence();
                    return;
                }
            },
            None => return,
        };
        self.media_job = None;
        let Some((generation, mut media)) = ready else {
            return;
        };
        if generation != self.media_generation {
            return;
        }
        let cover = media
            .cover
            .as_deref()
            .and_then(cover_image)
            .map(|image| background::Cover::new(ctx, image));
        if cover.is_none()
            || media
                .cover
                .as_ref()
                .is_some_and(|data| data.len() > media_keys::MAX_COVER_BYTES)
        {
            media.cover = None;
        }
        let timed_lyrics = library::timed_lyrics(&media.lyrics);
        let Some(playing) = &mut self.playing else {
            return;
        };
        playing.media = media;
        playing.cover = cover;
        playing.timed_lyrics = timed_lyrics;
        self.notify_plugins_of_track();
        if let Ok(media_keys) = &mut self.media_keys {
            media_keys.track_changed();
        }
        self.lookup_artwork(ctx);
        self.try_local_cover(ctx);
        self.sync_presence();
        let server = self
            .playing
            .as_ref()
            .and_then(|p| self.library.track_path(p.id))
            .is_some_and(jellyfin::is_entry);
        if (server || self.library.online_lyrics)
            && self
                .playing
                .as_ref()
                .is_some_and(|p| p.media.lyrics.trim().is_empty())
        {
            self.request_lyrics(ctx, self.library.online_lyrics, server);
        }
    }

    /// Picks up the song title a radio station sends and shows it like a
    /// track change: in the player, the taskbar media controls, Discord and
    /// plugins. Reading it is a lock on a small shared value, no I/O.
    pub(crate) fn poll_stream_title(&mut self, ctx: &egui::Context) {
        // A pending initial snapshot must not overwrite a newer radio title.
        if self.media_job.is_some() {
            return;
        }
        let Some(playing) = &mut self.playing else {
            self.stream_title = None;
            return;
        };
        let Some(path) = self
            .library
            .track_path(playing.id)
            .filter(|path| stream::is_stream(path))
        else {
            self.stream_title = None;
            return;
        };
        let title = stream::now_playing(path);
        if title == self.stream_title {
            return;
        }
        let media = Media::stream(path);
        self.stream_title = title;
        if playing.media.title == media.title
            && playing.media.artist == media.artist
            && playing.media.album == media.album
        {
            return;
        }
        playing.media.title = media.title;
        playing.media.artist = media.artist;
        playing.media.album = media.album;
        // A station reuses one TrackId. Discard the previous song's receiver
        // before starting another request, even if it is still in flight.
        self.refresh_artwork(ctx);
        self.sync_presence();
        self.notify_plugins_of_track();
        if let Ok(media_keys) = &mut self.media_keys {
            media_keys.track_changed();
        }
    }

    /// Adds the stream typed into the "Add stream" dialog.
    pub(crate) fn add_stream(
        &mut self,
        play: bool,
        ctx: &egui::Context,
    ) -> Result<(), &'static str> {
        let Some(entry) = &self.dialogs.stream_entry else {
            return Ok(());
        };
        let path = stream::parse(&entry.address, &entry.name)?;
        self.play_first_import |= play;
        self.import(vec![path], ctx);
        Ok(())
    }

    pub(crate) fn queue_origin(&self, id: TrackId) -> Option<TrackId> {
        (self.play_queue.current_search == Some(id))
            .then(|| self.order_id().or(self.play_queue.resume_search))
            .flatten()
    }

    pub(crate) fn adjacent_embed_track(&self, id: TrackId, delta: isize) -> Option<TrackId> {
        if delta == 1
            && let Some((_, track)) = self.play_queue.next()
        {
            return Some(track);
        }
        let id = if let Some(origin) = self.queue_origin(id) {
            if delta < 0 {
                return Some(origin);
            }
            if delta == 0 {
                return Some(id);
            }
            origin
        } else {
            id
        };
        if self.order_id() == Some(id) {
            #[cfg(windows)]
            if delta == 1 && self.dialogs.services.embedded.spotify {
                return self.next_cursor().and_then(|i| self.order.get(i).copied());
            }
            return self
                .adjacent_cursor(delta)
                .and_then(|i| self.order.get(i).copied());
        }
        if let Some(next) = self.discovery_neighbor(id, delta) {
            return Some(next);
        }
        let (list, index) = self.library.locate(id)?;

        let order = self.views.get(&list).map(|view| view.order.as_slice());
        let next = if let Some(order) = order
            && let Some(n) = order.iter().position(|&i| i == index)
        {
            *order.get(n.checked_add_signed(delta)?)?
        } else {
            index.checked_add_signed(delta)?
        };
        self.library.track_id((list, next))
    }
}
