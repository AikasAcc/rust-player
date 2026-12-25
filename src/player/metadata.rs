use crate::*;
impl Player {
    pub(crate) fn lookup_lyrics(&mut self, ctx: &egui::Context) {
        self.request_lyrics(ctx, true, false);
    }
    pub(crate) fn request_lyrics(&mut self, ctx: &egui::Context, online: bool, from_server: bool) {
        let Some(playing) = &mut self.playing else {
            return;
        };
        let Some(path) = self.library.track_path(playing.id) else {
            return;
        };
        if stream::is_stream(path) && !jellyfin::is_entry(path) {
            return;
        }
        let server = from_server.then(|| path.to_owned());
        if playing.lyrics_lookup.is_some() {
            return;
        }
        let title = playing.media.title.clone();
        let artist = playing.media.artist.clone();
        let album = playing.media.album.clone();
        let duration = playing.duration;
        let (tx, rx) = mpsc::channel();
        playing.lyrics_lookup = Some(rx);
        playing.lyrics_status = if from_server {
            "Loading Jellyfin lyrics…"
        } else {
            "Searching lyrics online…"
        }
        .into();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = match server.as_deref().map(jellyfin::lyrics) {
                Some(Ok(Some(found))) => Ok(Some(found)),
                _ if online => lyrics::lookup(&title, &artist, &album, duration),
                Some(Err(e)) => Err(e),
                _ => Err("No lyrics on Jellyfin. Use Search to look online.".into()),
            };
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }

    pub(crate) fn finish_lyrics(&mut self) {
        let Some(playing) = &mut self.playing else {
            return;
        };
        let Some(rx) = &playing.lyrics_lookup else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Disconnected) => Err("Lyrics search stopped.".into()),
            Err(mpsc::TryRecvError::Empty) => return,
        };
        playing.lyrics_lookup = None;
        playing.lyrics_status = match result {
            Ok(Some(found)) => {
                playing.timed_lyrics = library::timed_lyrics(&found.text);
                playing.media.lyrics = found.text;
                playing.lyrics_online = self
                    .library
                    .track_path(playing.id)
                    .is_some_and(|p| !stream::is_stream(p));
                let source = format!("Source: {}", found.source);
                match (self.library.auto_save_lyrics && playing.lyrics_online)
                    .then(|| self.library.track_path(playing.id))
                    .flatten()
                {
                    Some(track) => {
                        let synced = !playing.timed_lyrics.is_empty();
                        let path = lyrics::sidecar(track, synced);
                        let kind = if synced { "lrc" } else { "txt" };
                        match lyrics::save_new(&path, &playing.media.lyrics) {
                            Ok(()) => {
                                playing.lyrics_online = false;
                                format!("{source} · Saved .{kind} next to the track.")
                            }
                            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                                format!("{source} · Kept the existing .{kind} file.")
                            }
                            Err(error) => format!("{source} · Could not save lyrics: {error}"),
                        }
                    }
                    None => source,
                }
            }
            Ok(None) => format!("No matching lyrics found on {}.", lyrics::SERVICES),
            Err(error) => error,
        };
    }

    pub(crate) fn save_lyrics(&mut self) {
        let Some(playing) = &mut self.playing else {
            return;
        };
        let Some(track) = self.library.track_path(playing.id) else {
            return;
        };
        let synced = !playing.timed_lyrics.is_empty();
        let extension = if synced { "lrc" } else { "txt" };
        playing.lyrics_status =
            match lyrics::overwrite(&lyrics::sidecar(track, synced), &playing.media.lyrics) {
                Ok(()) => {
                    playing.lyrics_online = false;
                    format!("Saved .{extension} next to the track.")
                }
                Err(error) => format!("Could not save lyrics: {error}"),
            };
    }

    pub(crate) fn presence_credits(&self) -> Option<(&str, &str, &str)> {
        let playing = self.playing.as_ref()?;
        let path = self.library.track_path(playing.id)?;
        if stream::is_stream(path) {
            return Some(presence::credits(&playing.media, None));
        }
        let indexed = self
            .library
            .locate(playing.id)
            .and_then(|(list, row)| self.views.get(&list)?.tracks.get(row));
        Some(presence::credits(&playing.media, indexed))
    }

    pub(crate) fn refresh_artwork(&mut self, ctx: &egui::Context) {
        if let Some(p) = &mut self.playing {
            p.lookup = None;
            p.online_url = None;
            p.online_cover = None;
            p.local_cover_attempted = false;
            p.artwork_wait = None;
            p.artwork_status = "";
        }
        self.lookup_artwork(ctx);
        self.try_local_cover(ctx);
    }

    pub(crate) fn lookup_artwork(&mut self, ctx: &egui::Context) {
        let sources = artwork::Sources {
            apple: self.library.online_artwork,
            deezer: self.library.deezer_artwork,
        };
        let Some(playing) = &mut self.playing else {
            return;
        };
        if !sources.apple && !sources.deezer {
            playing.lookup = None;
            playing.online_url = None;
            playing.online_cover = None;
            playing.artwork_status = "";
            return;
        }
        if playing.lookup.is_some() || playing.online_url.is_some() || self.media_job.is_some() {
            return;
        }
        let duration = playing.duration;
        let download_image = playing.cover.is_none();
        let album_artist = playing.media.album_artist.clone();
        let Some((title, artist, album)) = self.presence_credits() else {
            return;
        };
        if artist.trim().is_empty() {
            return;
        }
        let (title, artist, album) = (title.to_owned(), artist.to_owned(), album.to_owned());
        let Some(playing) = &mut self.playing else {
            return;
        };
        let ctx = ctx.clone();
        let (tx, rx) = mpsc::channel();
        playing.artwork_wait = Some(Instant::now());
        ctx.request_repaint_after(Duration::from_millis(1500));
        playing.lookup = Some(rx);
        playing.artwork_status = "Looking up artwork…";
        std::thread::spawn(move || {
            let _ = tx.send(artwork::lookup(
                &title,
                &artist,
                &album,
                &album_artist,
                duration,
                download_image,
                sources,
            ));
            ctx.request_repaint();
        });
    }

    // Decide on the UI thread after the public lookup finishes. A skipped
    // song's catalog worker must never initiate an upload on its own.
    pub(crate) fn try_local_cover(&mut self, ctx: &egui::Context) -> bool {
        if !self.library.discord_local_upload
            || !self.library.discord_enabled
            || self.media_job.is_some()
        {
            return false;
        }
        let Some(p) = &mut self.playing else {
            return false;
        };
        if p.local_cover_attempted
            || p.lookup.is_some()
            || p.online_url.is_some()
            || p.sink.is_paused()
        {
            return false;
        }
        let Some(cover) = &p.cover else {
            return false;
        };
        let Some(path) = self.library.track_path(p.id) else {
            return false;
        };
        let id = self.library.discord_id.trim();
        if id.parse::<u64>().ok().is_none_or(|id| id == 0)
            || !id.bytes().all(|b| b.is_ascii_digit())
            || stream::is_stream(path)
            || self
                .library
                .artwork_urls
                .get(path)
                .is_some_and(|url| presence::public_artwork_url(url))
        {
            return false;
        }
        let pixels = cover.pixels();
        let (tx, rx) = mpsc::channel();
        p.local_cover_attempted = true;
        p.lookup = Some(rx);
        p.artwork_wait = Some(Instant::now());
        p.artwork_status = "Sharing local cover via Litterbox…";
        ctx.request_repaint_after(Duration::from_millis(1500));
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(local_art::share(&pixels));
            ctx.request_repaint();
        });
        true
    }

    pub(crate) fn finish_artwork(&mut self, ctx: &egui::Context) {
        let Some(playing) = &mut self.playing else {
            return;
        };
        let Some(lookup) = &playing.lookup else {
            self.try_local_cover(ctx);
            return;
        };
        match lookup.try_recv() {
            Ok(result) => {
                playing.lookup = None;
                if let Ok(Some(result)) = result {
                    playing.online_url = Some(result.url);
                    playing.artwork_status = result.status;
                    playing.online_cover = result
                        .image
                        .as_deref()
                        .and_then(cover_image)
                        .map(|image| background::Cover::new(ctx, image));
                } else {
                    playing.artwork_status =
                        result.err().unwrap_or("No matching public artwork found.");
                }
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                playing.lookup = None;
                playing.artwork_status = "Artwork search interrupted.";
            }
            Err(mpsc::TryRecvError::Empty) => {
                if playing
                    .artwork_wait
                    .is_none_or(|t| t.elapsed() < Duration::from_millis(1500))
                {
                    return;
                }
            }
        }
        playing.artwork_wait = None;
        self.try_local_cover(ctx);
        self.sync_presence();
    }
}
