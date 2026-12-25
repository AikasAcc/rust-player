//! One speculative native decoder for Spotify playlists with matched local songs.
//! The regular open worker owns validation and remains the only consumer.
use super::{Player, Request, Then, TrackId, audio, egui, mpsc};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

type Stamp = (u64, SystemTime);
fn stamp(path: &Path) -> Option<Stamp> {
    let file = std::fs::metadata(path).ok()?;
    file.is_file()
        .then_some((file.len(), file.modified().ok()?))
}

pub(super) struct Buffered {
    path: PathBuf,
    stamp: Stamp,
    options: audio::OutputOptions,
    source: audio::PreparedSource,
}

impl Buffered {
    fn open(path: PathBuf, options: audio::OutputOptions) -> Option<Self> {
        let stamp = stamp(&path)?;
        let source = audio::PreparedSource::open(&path, options).ok()?;
        Some(Self {
            path,
            stamp,
            options,
            source,
        })
    }
    pub(super) fn consume(
        self,
        path: &Path,
        options: audio::OutputOptions,
    ) -> Option<audio::PreparedSource> {
        (self.path == path && self.options == options && Some(self.stamp) == stamp(path))
            .then_some(self.source)
    }
}

#[derive(Default)]
pub(crate) struct Preload {
    artwork: Option<TrackId>,
    target: Option<(TrackId, PathBuf, audio::OutputOptions)>,
    pending: Option<mpsc::Receiver<Option<Buffered>>>,
    ready: Option<Buffered>,
}

impl Preload {
    fn poll(&mut self) {
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return,
                result => self.ready = result.ok().flatten(),
            }
            self.pending = None;
        }
    }

    pub(super) fn take(
        &mut self,
        req: &Request,
        options: audio::OutputOptions,
    ) -> Option<Buffered> {
        self.poll();
        let first = req.candidates.first()?;
        let (id, path, opts) = self.target.as_ref()?;
        if first.id != *id
            || first.path != *path
            || *opts != options
            || req.restore.is_some()
            || matches!(first.then, Then::Quality(_))
        {
            return None;
        }
        let ready = self.ready.take()?;
        self.target = None;
        Some(ready)
    }

    fn schedule(&mut self, id: TrackId, path: &Path, options: audio::OutputOptions) {
        self.poll();
        // Never stack speculative reads when the user holds Next.
        if self.pending.is_some()
            || self
                .target
                .as_ref()
                .is_some_and(|(key, p, o)| *key == id && p == path && *o == options)
        {
            return;
        }
        self.ready = None;
        self.target = Some((id, path.to_owned(), options));
        let path = path.to_owned();
        let (tx, rx) = mpsc::sync_channel(1);
        if std::thread::Builder::new()
            .name("playlist-preload".into())
            .spawn(move || {
                let _ = tx.send(Buffered::open(path, options));
            })
            .is_ok()
        {
            self.pending = Some(rx);
        }
    }
}

fn local_audio(path: &Path) -> bool {
    !crate::stream::is_stream(path)
        && path.extension().is_some_and(|ext| {
            ["mp3", "flac", "wav", "m4a", "ogg", "opus", "aiff"]
                .iter()
                .any(|e| ext.eq_ignore_ascii_case(e))
        })
}

impl Player {
    pub(crate) fn preload_next(&mut self, ctx: &egui::Context) {
        if self.opening() {
            return;
        }
        let host = &self.dialogs.services.embedded;
        #[cfg(windows)]
        let spotify = host.spotify;
        #[cfg(not(windows))]
        let spotify = false;
        let next = if spotify && host.playing {
            host.row.and_then(|id| self.adjacent_embed_track(id, 1))
        } else if let Some(playing) = &self.playing
            && self
                .order_list
                .and_then(|list| self.library.playlists.get(list))
                .and_then(|list| list.service.as_ref())
                .is_some_and(|s| s.is_spotify())
            && !self.sleep.at_end(playing.id)
        {
            self.play_queue
                .next()
                .map(|(_, id)| id)
                .or_else(|| self.next_cursor().and_then(|i| self.order.get(i).copied()))
        } else {
            None
        };
        let Some((id, path)) = next.and_then(|id| self.video_path(id).map(|p| (id, p))) else {
            self.preload.poll();
            if self.preload.pending.is_none() {
                self.preload = Default::default();
            }
            return;
        };
        if !local_audio(path) {
            let art = crate::services::web_track(path).then_some(id);
            if art.is_some() && self.preload.artwork != art {
                let path = path.to_owned();
                self.thumbs.get(ctx, &path);
            }
            self.preload.artwork = art;
            self.preload.poll();
            if self.preload.pending.is_none() {
                self.preload.ready = None;
                self.preload.target = None;
            }
        } else {
            self.preload.artwork = None;
            let options = audio::OutputOptions {
                mode: self.output_mode(),
                effects_requested: self.library.audio_dsp.active(),
                ..self.library.audio_output
            };
            if let Some(path) = self.library.track_path(id) {
                self.preload.schedule(id, path, options);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn first_packet_is_reusable_only_for_the_same_unchanged_source() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("song.wav");
        let bytes = crate::test_servers::wav(0.25);
        std::fs::write(&file, &bytes).unwrap();
        let opts = audio::OutputOptions::default();
        let prepare = || Buffered::open(file.clone(), opts).unwrap();
        assert!(prepare().consume(&file, opts).is_some());
        assert!(
            prepare()
                .consume(&folder.path().join("other.wav"), opts)
                .is_none()
        );
        let changed = audio::OutputOptions {
            verify_flac: !opts.verify_flac,
            ..opts
        };
        assert!(prepare().consume(&file, changed).is_none());
        let old = prepare();
        std::fs::write(&file, b"new contents").unwrap();
        assert!(old.consume(&file, opts).is_none());
    }
    #[test]
    fn never_open_service_links_as_local_media() {
        assert!(!local_audio(Path::new(
            "https://music-service.invalid/spotify/web/test.mp3"
        )));
        assert!(!local_audio(Path::new("https://example.com/song.flac")));
        assert!(local_audio(Path::new("song.FLAC")));
    }
}
