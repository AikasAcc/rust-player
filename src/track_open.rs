//! Track changes without file I/O on the UI thread.
//!
//! Opening a track resolves CUE sheets, probes the container and decodes a
//! first packet. On a slow disk or network share that can take long enough to
//! freeze the window. The UI thread therefore only collects the tracks it would
//! try, in order (queued entries, repeat, the next playlist rows), and a worker
//! opens the first one that works. Skipping unreadable tracks keeps the same
//! order and messages as the former synchronous loop.

use crate::{Player, audio, library::TrackId, relink};
use eframe::egui;
use std::{
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, Instant},
};

/// An open that takes longer than this shows a notice in the status line.
const NOTICE_AFTER: Duration = Duration::from_millis(300);

mod preload;
pub(crate) use preload::Preload;

/// What a successful open means for the playback state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Then {
    Quality(crate::quality::Quality),
    /// Start a new playback order at this track.
    Start,
    /// Restore the saved track paused at the saved position.
    Restore,
    /// Continue the current order at this cursor.
    Cursor(usize),
    /// Play this explicit queue entry.
    Queued(u64),
    /// Repeat the current track.
    Repeat,
    /// Return to the order anchor.
    Previous,
}

pub(crate) struct Candidate {
    id: TrackId,
    path: PathBuf,
    then: Then,
    youtube_fallback: bool,
    /// Prefix for the status line when this candidate cannot be opened.
    label: &'static str,
}

/// What to do when no candidate opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Exhausted {
    /// Only report the last error.
    Report,
    /// Report it and stop if the current track has already ended.
    StopIfEnded,
}

pub(crate) struct Request {
    candidates: Vec<Candidate>,
    restore: Option<Duration>,
    /// Start playing even though this is a restore (Play was pressed while
    /// the saved track was still opening).
    autoplay: bool,
    /// Set for Next/Previous style requests. Another step in the same
    /// direction while this one is still opening skips its first candidate.
    direction: Option<isize>,
    warning: Option<String>,
    exhausted: Exhausted,
    /// Queue entries that are dropped with the result: their track left the
    /// library, or a further Next skipped them while they were opening.
    dropped_queue: Vec<u64>,
}

impl Request {
    pub(crate) fn add_search_candidate(&mut self, id: TrackId, entry: u64, path: &std::path::Path) {
        self.candidates.push(Candidate {
            youtube_fallback: false,
            id,
            path: path.to_owned(),
            then: Then::Queued(entry),
            label: "Skipped queued track",
        });
    }
    pub(crate) fn new(exhausted: Exhausted) -> Self {
        Self {
            candidates: Vec::new(),
            restore: None,
            autoplay: false,
            direction: None,
            warning: None,
            exhausted,
            dropped_queue: Vec::new(),
        }
    }

    pub(crate) fn restoring(mut self, position: Duration) -> Self {
        self.restore = Some(position);
        self
    }

    pub(crate) fn stepping(mut self, direction: isize) -> Self {
        self.direction = Some(direction);
        self
    }

    pub(crate) fn drop_stale_queue_entry(&mut self, entry: u64) {
        self.dropped_queue.push(entry);
    }

    /// Skips the candidate that is currently opening. A skipped queue entry
    /// counts as played, like a second Next in the synchronous player.
    fn skip_first(&mut self) {
        if self.candidates.is_empty() {
            return;
        }
        let skipped = self.candidates.remove(0);
        if let Then::Queued(entry) = skipped.then {
            self.dropped_queue.push(entry);
        }
    }

    fn notice(&self) -> String {
        let name = self
            .candidates
            .first()
            .and_then(|candidate| candidate.path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        format!("Opening {name}…")
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    Missing,
    Error(String),
}

pub(crate) struct Outcome<S> {
    /// Index of the first candidate that opened, with its prepared source.
    opened: Option<(usize, S)>,
    /// Candidates tried before it, in order.
    failures: Vec<(usize, Failure)>,
}

impl<S> Outcome<S> {
    fn nothing() -> Self {
        Self {
            opened: None,
            failures: Vec::new(),
        }
    }
}

/// Tries `paths` in order and stops at the first one that opens.
#[cfg(test)]
pub(crate) fn first_openable<S>(
    paths: &[PathBuf],
    exists: impl Fn(&Path) -> bool,
    open: impl FnMut(&Path) -> Result<S, String>,
) -> Outcome<S> {
    open_until_cancelled(paths, exists, open, || false)
}
fn open_until_cancelled<S>(
    paths: &[PathBuf],
    exists: impl Fn(&Path) -> bool,
    mut open: impl FnMut(&Path) -> Result<S, String>,
    cancelled: impl Fn() -> bool,
) -> Outcome<S> {
    let mut outcome = Outcome::nothing();
    for (index, path) in paths.iter().enumerate() {
        if cancelled() {
            break;
        }
        if !exists(path) {
            outcome.failures.push((index, Failure::Missing));
            continue;
        }
        match open(path) {
            Ok(source) => {
                outcome.opened = Some((index, source));
                break;
            }
            Err(error) => outcome.failures.push((index, Failure::Error(error))),
        }
    }
    outcome
}

/// What the worker's result means, before anything touches the player.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Resolution {
    /// Candidate that opened.
    chosen: Option<usize>,
    /// Status line: the last failure, or the request's own warning.
    warning: Option<String>,
    /// Queue entries to remove: dropped ones, failed ones and the chosen one.
    consumed: Vec<u64>,
    /// Tracks whose file is gone, to mark in the playlist.
    missing: Vec<TrackId>,
}

pub(crate) fn resolve(
    request: &Request,
    failures: Vec<(usize, Failure)>,
    opened: Option<usize>,
) -> Resolution {
    let mut resolution = Resolution {
        chosen: opened,
        warning: request.warning.clone(),
        consumed: request.dropped_queue.clone(),
        missing: Vec::new(),
    };
    let queued = |index: usize| match request.candidates.get(index).map(|c| c.then) {
        Some(Then::Queued(entry)) => Some(entry),
        _ => None,
    };
    for (index, failure) in failures {
        let Some(candidate) = request.candidates.get(index) else {
            continue;
        };
        let message = match failure {
            Failure::Missing => {
                resolution.missing.push(candidate.id);
                format!("Missing file: {}", candidate.path.display())
            }
            Failure::Error(error) => error,
        };
        resolution.warning = Some(format!("{}: {message}", candidate.label));
        resolution.consumed.extend(queued(index));
    }
    if let Some(index) = opened {
        resolution.consumed.extend(queued(index));
    }
    resolution
}

/// A running open. Dropping it discards the result, so a newer request or
/// Stop simply replaces or clears it.
pub(crate) struct Job {
    _lifetime: std::sync::Arc<()>,
    request: Request,
    receiver: mpsc::Receiver<Outcome<Option<audio::PreparedSource>>>,

    started: Instant,
    /// The "Opening …" notice currently shown, if any.
    notice: Option<String>,
}

impl Job {
    fn spawn(
        request: Request,
        options: audio::OutputOptions,
        default_quality: crate::quality::Quality,
        mut buffered: Option<preload::Buffered>,
        ctx: &egui::Context,
    ) -> Self {
        let quality = match request.candidates.first().map(|c| c.then) {
            Some(Then::Quality(q)) => q,
            _ => default_quality,
        };
        let position = request.restore.unwrap_or_default();
        let paths: Vec<PathBuf> = request
            .candidates
            .iter()
            .map(|candidate| candidate.path.clone())
            .collect();
        let fallback: std::collections::HashSet<_> = request
            .candidates
            .iter()
            .filter(|c| c.youtube_fallback)
            .map(|c| c.path.clone())
            .collect();
        let (send, receiver) = mpsc::channel();

        let paint = ctx.clone();
        let lifetime = std::sync::Arc::new(());
        let owner = std::sync::Arc::downgrade(&lifetime);
        let spawned = std::thread::Builder::new()
            .name("track-open".into())
            .spawn(move || {
                let outcome = open_until_cancelled(
                    &paths,
                    |path| {
                        if fallback.contains(path) || embedded_path(path) {
                            return true;
                        }
                        relink::exists(path)
                    },
                    |path| {
                        if embedded_path(path) || (fallback.contains(path) && !relink::exists(path))
                        {
                            return Ok(None);
                        }
                        if let Some(source) = buffered.take().and_then(|b| b.consume(path, options))
                        {
                            return Ok(Some(source));
                        }
                        audio::PreparedSource::open_stream_quality(path, options, quality, position)
                            .map(Some)
                    },
                    || owner.strong_count() == 0,
                );
                let _ = send.send(outcome);
                paint.request_repaint();
            });
        let receiver = match spawned {
            Ok(_) => receiver,
            Err(error) => {
                // Without a worker, report the failure through the normal path.
                let (send, failed) = mpsc::channel();
                let mut outcome = Outcome::nothing();
                if !request.candidates.is_empty() {
                    outcome
                        .failures
                        .push((0, Failure::Error(error.to_string())));
                }
                let _ = send.send(outcome);
                failed
            }
        };
        ctx.request_repaint_after(NOTICE_AFTER);
        Self {
            _lifetime: lifetime,
            request,
            receiver,
            started: Instant::now(),
            notice: None,
        }
    }

    fn poll(&self) -> Option<Outcome<Option<audio::PreparedSource>>> {
        match self.receiver.try_recv() {
            Ok(outcome) => Some(outcome),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Outcome::nothing()),
        }
    }
}

impl Player {
    pub(crate) fn switch_quality(&mut self, quality: crate::quality::Quality, ctx: &egui::Context) {
        let Some(p) = &self.playing else { return };
        let reconnect = p.sink.failed && p.quality == quality;
        if self.opening() || (p.quality == quality && !reconnect) {
            return;
        }
        let mut req = Request::new(Exhausted::Report).restoring(p.sink.get_pos());
        req.autoplay = reconnect;
        self.add_candidate(
            &mut req,
            p.id,
            Then::Quality(quality),
            if reconnect {
                "Could not reconnect. Press Play to retry"
            } else {
                "Could not change streaming quality"
            },
        );
        self.request_open(req, ctx);
    }
    pub(super) fn add_candidate(
        &self,
        request: &mut Request,
        id: TrackId,
        then: Then,
        label: &'static str,
    ) {
        match self
            .library
            .track_path(id)
            .or_else(|| self.play_queue.search_path(id))
        {
            Some(path) => request.candidates.push(Candidate {
                youtube_fallback: !self.library.youtube_audio_only
                    && self.youtube_fallback(id).is_some(),
                id,

                path: path.to_path_buf(),
                then,
                label,
            }),
            None => {
                request.warning = Some(format!("{label}: Track is no longer in the library"));
            }
        }
    }

    pub(super) fn opening(&self) -> bool {
        self.open_job.is_some()
    }

    /// Starts opening the first playable candidate. A pending open is
    /// replaced, unless the new request has nothing to open.
    pub(super) fn request_open(&mut self, request: Request, ctx: &egui::Context) {
        self.setup.stop_tone();
        if request.candidates.is_empty() {
            if self.opening() {
                // Keep the track that is already opening.
                if let Some(warning) = request.warning {
                    self.status = warning;
                }
            } else {
                self.finish_open(request, Outcome::nothing(), ctx);
            }
            return;
        }
        self.clear_open_notice();
        let options = self.output_request().options;
        let buffered = self.preload.take(&request, options);
        self.open_job = Some(Job::spawn(
            request,
            options,
            self.library.jellyfin_quality,
            buffered,
            ctx,
        ));
    }

    /// Next/Previous while a step in the same direction is still opening
    /// moves one further instead of landing on the same track again.
    /// Returns whether the step was handled here.
    pub(super) fn step_pending(&mut self, direction: isize, ctx: &egui::Context) -> bool {
        let Some(job) = &self.open_job else {
            return false;
        };
        if job.request.direction != Some(direction) {
            return false;
        }
        if job.request.candidates.len() < 2 {
            // Nothing beyond the track that is opening; let it finish.
            return true;
        }
        self.clear_open_notice();
        if let Some(job) = self.open_job.take() {
            let mut request = job.request;
            request.skip_first();
            self.request_open(request, ctx);
        }
        true
    }

    /// Play pressed while the saved track is still being restored.
    pub(super) fn play_when_opened(&mut self) {
        if let Some(job) = &mut self.open_job {
            job.request.autoplay = true;
        }
    }

    /// Shows "Opening …" once an open has taken noticeably long.
    pub(super) fn announce_open(&mut self, ctx: &egui::Context) {
        let Some(job) = &mut self.open_job else {
            return;
        };
        if job.notice.is_some() {
            return;
        }
        let elapsed = job.started.elapsed();
        if elapsed < NOTICE_AFTER {
            ctx.request_repaint_after(NOTICE_AFTER - elapsed);
            return;
        }
        let notice = job.request.notice();
        job.notice = Some(notice.clone());
        self.status = notice;
    }

    pub(super) fn clear_open_notice(&mut self) {
        if let Some(notice) = self.open_job.as_ref().and_then(|job| job.notice.as_ref())
            && *notice == self.status
        {
            self.status.clear();
        }
    }

    pub(super) fn finish_open_job(&mut self, ctx: &egui::Context) {
        let Some(outcome) = self.open_job.as_ref().and_then(Job::poll) else {
            return;
        };
        self.clear_open_notice();
        if let Some(job) = self.open_job.take() {
            self.finish_open(job.request, outcome, ctx);
        }
    }

    fn finish_open(
        &mut self,
        request: Request,
        outcome: Outcome<Option<audio::PreparedSource>>,

        ctx: &egui::Context,
    ) {
        // Handle embedded rows in playback order, without sending a pseudo-URL to the decoder.
        if let Some((index, None)) = &outcome.opened {
            let candidate = &request.candidates[*index];
            if request.restore.is_some() && !request.autoplay
                || self
                    .library
                    .track_path(candidate.id)
                    .or_else(|| self.play_queue.search_path(candidate.id))
                    != Some(candidate.path.as_path())
            {
                return;
            }
            let resolved = resolve(&request, outcome.failures, Some(*index));
            for id in resolved.missing {
                self.mark_missing(id);
            }
            if candidate.youtube_fallback {
                self.mark_missing(candidate.id);
            }
            // The selected search row owns its URL until the service starts.
            let search = self.play_queue.search_path(candidate.id).is_some();
            let mut changed = false;
            for entry in resolved.consumed {
                if !search || candidate.then != Then::Queued(entry) {
                    changed |= self.play_queue.take(entry).is_some();
                }
            }
            if changed {
                self.save_queue();
            }
            self.cancel_video_request();
            if candidate.youtube_fallback || crate::services::eligible(&candidate.path) {
                self.request_video(candidate.id, ctx);
            } else {
                self.start(candidate.id, ctx);
            }
            return;
        }
        let (opened, source) = match outcome.opened {
            Some((index, source)) => (Some(index), source),
            None => (None, None),
        };
        let Resolution {
            chosen,
            mut warning,
            consumed,
            missing,
        } = resolve(&request, outcome.failures, opened);
        for id in missing {
            self.mark_missing(id);
        }
        let started = chosen.zip(source).and_then(|(index, source)| {
            let candidate = &request.candidates[index];
            // The library can change while the worker runs.
            if self.library.track_path(candidate.id) != Some(candidate.path.as_path()) {
                warning = Some(format!(
                    "{}: Track is no longer in the library",
                    candidate.label
                ));
                return None;
            }
            if let Then::Quality(q) = candidate.then {
                let p = self.playing.as_ref().filter(|p| p.id == candidate.id)?;
                let paused = p.sink.is_paused() && !request.autoplay;
                let pos = request.restore.unwrap_or_default();
                match audio::AudioTrack::start(
                    source,
                    self.output_request(),
                    pos,
                    self.effective_volume(),
                    true,
                    ctx,
                ) {
                    Ok(sink) => {
                        self.audio_release = Some(sink.release_gate());
                        let p = self.playing.as_mut()?;
                        p.sink.pause();
                        p.duration = sink.duration.or(p.duration);
                        if q == crate::quality::Quality::Original {
                            p.original_info = Some(crate::quality::original(
                                &candidate.path,
                                Some(sink.source.codec),
                                sink.media_bytes,
                                p.duration,
                            ));
                        }
                        p.sink = sink;
                        p.quality = q;
                        if !paused {
                            p.sink.play();
                        }
                        if crate::jellyfin::is_entry(&candidate.path)
                            && self.library.jellyfin_quality != q
                        {
                            self.library.jellyfin_quality = q;
                            self.save_view();
                        }
                        return Some((candidate.id, candidate.then));
                    }
                    Err(error) => {
                        warning = Some(error);
                        return None;
                    }
                }
            }
            let play = request.restore.is_none() || request.autoplay;
            match self.start_prepared(candidate.id, source, request.restore, play, ctx) {
                Ok(()) => Some((candidate.id, candidate.then)),
                Err(error) => {
                    warning = Some(format!("{}: {error}", candidate.label));
                    None
                }
            }
        });
        let mut queue_changed = false;
        for entry in consumed {
            queue_changed |= self.play_queue.take(entry).is_some();
        }
        if queue_changed {
            self.save_queue();
        }
        let Some((id, then)) = started else {
            if let Some(warning) = warning {
                self.status = warning;
            }
            if request.exhausted == Exhausted::StopIfEnded
                && self.playing.as_ref().is_some_and(|p| p.sink.empty())
            {
                self.stop();
            }
            return;
        };
        match then {
            Then::Quality(_) => {
                self.status.clear();
                self.sync_presence();
                return;
            }
            Then::Restore => {
                if let Some((list, _)) = self.library.locate(id) {
                    self.library.selected = list;
                }
                self.plan(id);
                if let Some(warning) = warning {
                    self.status = warning;
                }
                if request.autoplay {
                    self.sync_presence();
                }
                return;
            }
            Then::Start => self.plan(id),
            Then::Cursor(cursor) => {
                // Fresh indexes can rebuild the order while the worker runs.
                self.cursor = self
                    .order
                    .iter()
                    .position(|&planned| planned == id)
                    .unwrap_or(cursor);
            }
            Then::Queued(_) | Then::Repeat | Then::Previous => {}
        }
        self.status = warning.unwrap_or_default();
        self.save_playback(Duration::ZERO);
        self.sync_presence();
        self.refresh_gapless();
    }

    fn mark_missing(&mut self, id: TrackId) {
        if let Some((list, index)) = self.library.locate(id)
            && let Some(info) = self
                .views
                .get_mut(&list)
                .and_then(|view| view.tracks.get_mut(index))
        {
            info.missing = true;
        }
    }

    /// Starts playback of a prepared source. Only cheap work happens here.
    fn start_prepared(
        &mut self,
        id: TrackId,
        source: audio::PreparedSource,
        restore: Option<Duration>,
        play: bool,
        ctx: &egui::Context,
    ) -> Result<(), String> {
        let overlap = play && restore.is_none() && self.shared_fades() && self.can_overlap(id);
        let mut output = self.output_request();
        if overlap && self.playing.is_some() {
            // Waiting for our own outgoing sink to drop would serialize the fades.
            output.after = None;
        }
        let sink = audio::AudioTrack::start(
            source,
            output,
            restore.unwrap_or_default(),
            if overlap { 0. } else { self.effective_volume() },
            true,
            ctx,
        )?;
        if overlap {
            self.dialogs.levels = self.take_transition(id, false);
            sink.set_volume(self.effective_volume());
        } else {
            self.dialogs.levels = Default::default();
            #[cfg(windows)]
            if self.dialogs.services.spotify_player.active {
                self.dialogs.services.spotify_player.close();
            }
        }
        self.audio_release = Some(sink.release_gate());
        self.audio_retry_after = None;
        if let Some(previous) = &self.playing {
            previous.sink.pause();
        }
        self.observe_lastfm();
        // The file opened, so a "Missing" mark from an earlier scan is stale.
        self.clear_missing(id);
        self.show_track(id, sink, ctx);
        if !overlap {
            if self.library.match_levels {
                self.tick_levels(ctx);
            }
            if let Some(playing) = &self.playing {
                playing.sink.set_volume(self.effective_volume());
            }
        }
        if play && let Some(playing) = &self.playing {
            playing.sink.play();
        }
        Ok(())
    }
}

pub(crate) fn embedded_path(path: &std::path::Path) -> bool {
    crate::services::eligible(path)
        || crate::services::widget_track(path).is_some()
        || (cfg!(windows) && crate::services::web_track(path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn superseded_open_stops_before_the_next_file() {
        let count = std::cell::Cell::new(0);
        let result = open_until_cancelled(
            &paths(&["a", "b", "c"]),
            |_| true,
            |_| {
                count.set(count.get() + 1);
                Err::<(), _>("bad".into())
            },
            || count.get() > 0,
        );
        assert_eq!(result.failures.len(), 1);
        assert_eq!(count.get(), 1);
    }

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    fn candidate(id: u64, name: &str, then: Then, label: &'static str) -> Candidate {
        Candidate {
            youtube_fallback: false,
            id: TrackId(id),

            path: PathBuf::from(name),
            then,
            label,
        }
    }

    /// Two queue entries, then two playlist rows, like Next with a queue.
    fn next_with_queue() -> Request {
        let mut request = Request::new(Exhausted::StopIfEnded).stepping(1);
        request.drop_stale_queue_entry(7);
        request.candidates = vec![
            candidate(1, "q1.flac", Then::Queued(10), "Skipped queued track"),
            candidate(2, "q2.flac", Then::Queued(11), "Skipped queued track"),
            candidate(3, "p1.flac", Then::Cursor(4), "Skipped unreadable track"),
            candidate(4, "p2.flac", Then::Cursor(5), "Skipped unreadable track"),
        ];
        request
    }

    #[test]
    fn the_first_openable_candidate_wins_and_later_ones_are_not_touched() {
        let tried = RefCell::new(Vec::new());
        let outcome = first_openable(
            &paths(&["a.flac", "b.flac", "c.flac"]),
            |_| true,
            |path| {
                tried.borrow_mut().push(path.to_path_buf());
                Ok::<_, String>(path.to_path_buf())
            },
        );
        assert_eq!(outcome.opened, Some((0, PathBuf::from("a.flac"))));
        assert!(outcome.failures.is_empty());
        assert_eq!(*tried.borrow(), paths(&["a.flac"]));
    }

    #[test]
    fn unreadable_and_missing_candidates_are_skipped_in_order() {
        let outcome = first_openable(
            &paths(&["gone.flac", "broken.flac", "good.flac", "later.flac"]),
            |path| path != Path::new("gone.flac"),
            |path| {
                if path == Path::new("broken.flac") {
                    Err("No supported audio track".to_string())
                } else {
                    Ok(path.to_path_buf())
                }
            },
        );
        assert_eq!(outcome.opened, Some((2, PathBuf::from("good.flac"))));
        assert_eq!(
            outcome.failures,
            vec![
                (0, Failure::Missing),
                (1, Failure::Error("No supported audio track".into())),
            ]
        );
    }

    #[test]
    fn missing_files_are_not_opened() {
        let outcome = first_openable(
            &paths(&["gone.flac"]),
            |_| false,
            |_| -> Result<(), String> { panic!("a missing file must not be probed") },
        );
        assert!(outcome.opened.is_none());
        assert_eq!(outcome.failures, vec![(0, Failure::Missing)]);
    }

    #[test]
    fn nothing_opens_when_every_candidate_fails() {
        let outcome = first_openable(
            &paths(&["a.flac", "b.flac"]),
            |_| true,
            |_| Err::<(), _>("bad".to_string()),
        );
        assert!(outcome.opened.is_none());
        assert_eq!(outcome.failures.len(), 2);
    }

    #[test]
    fn a_new_request_starts_without_candidates_or_warning() {
        let request = Request::new(Exhausted::Report).restoring(Duration::from_secs(4));
        assert!(request.candidates.is_empty());
        assert!(request.warning.is_none());
        assert!(!request.autoplay);
        assert_eq!(request.direction, None);
        assert_eq!(request.restore, Some(Duration::from_secs(4)));
    }

    #[test]
    fn a_queued_success_consumes_failed_and_stale_entries_but_not_later_ones() {
        let request = next_with_queue();
        let resolution = resolve(
            &request,
            vec![(0, Failure::Error("bad header".into()))],
            Some(1),
        );
        assert_eq!(resolution.chosen, Some(1));
        assert_eq!(resolution.consumed, vec![7, 10, 11]);
        assert_eq!(
            resolution.warning.as_deref(),
            Some("Skipped queued track: bad header")
        );
        assert!(resolution.missing.is_empty());
    }

    #[test]
    fn a_playlist_success_after_a_failed_queue_reports_the_last_failure() {
        let request = next_with_queue();
        let resolution = resolve(
            &request,
            vec![
                (0, Failure::Error("bad header".into())),
                (1, Failure::Missing),
            ],
            Some(2),
        );
        assert_eq!(resolution.chosen, Some(2));
        assert_eq!(resolution.consumed, vec![7, 10, 11]);
        assert_eq!(resolution.missing, vec![TrackId(2)]);
        assert_eq!(
            resolution.warning.as_deref(),
            Some("Skipped queued track: Missing file: q2.flac")
        );
    }

    #[test]
    fn a_request_warning_survives_when_nothing_fails() {
        let mut request = Request::new(Exhausted::Report);
        request.warning = Some("Could not play track: Track is no longer in the library".into());
        let resolution = resolve(&request, Vec::new(), None);
        assert_eq!(resolution.chosen, None);
        assert_eq!(resolution.warning, request.warning);
        assert!(resolution.consumed.is_empty());
    }

    #[test]
    fn exhausting_every_candidate_consumes_every_queue_entry() {
        let request = next_with_queue();
        let failures = (0..4).map(|i| (i, Failure::Error("bad".into()))).collect();
        let resolution = resolve(&request, failures, None);
        assert_eq!(resolution.chosen, None);
        assert_eq!(resolution.consumed, vec![7, 10, 11]);
        assert_eq!(
            resolution.warning.as_deref(),
            Some("Skipped unreadable track: bad")
        );
    }

    #[test]
    fn a_second_next_skips_the_opening_track_and_drops_its_queue_entry() {
        let mut request = next_with_queue();
        request.skip_first();
        assert_eq!(request.candidates.len(), 3);
        assert_eq!(request.candidates[0].then, Then::Queued(11));
        assert_eq!(request.dropped_queue, vec![7, 10]);
        request.skip_first();
        request.skip_first();
        assert_eq!(request.candidates[0].then, Then::Cursor(5));
        assert_eq!(request.dropped_queue, vec![7, 10, 11]);
    }

    #[test]
    fn the_notice_names_the_file_being_opened() {
        let request = next_with_queue();
        assert_eq!(request.notice(), "Opening q1.flac…");
        assert_eq!(Request::new(Exhausted::Report).notice(), "Opening …");
    }
}
