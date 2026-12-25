#![windows_subsystem = "windows"]

mod acoustid;
mod album_labels;
mod album_tree;
mod analysis;
mod archive;
mod artwork;
mod audio;
mod audio_setup;
mod audio_ui;
mod background;
#[cfg(test)]
mod benchmarks;
mod branding;
mod cd;
mod convert;
mod credentials;
mod cue;
mod diagnostics;
mod digest;
mod discogs;
mod dlna;
mod dock;
mod dsp_ui;
mod file_assoc;
mod folder_watch;
mod fonts;
#[cfg(windows)]
mod frame_clock;
mod gain;
mod gapless_ui;
mod hotkeys;
mod http_file;
mod http_server;
mod jellyfin;
mod lastfm;
mod layout;
mod library;
mod listening;
mod local_art;
mod lyrics;
mod media_keys;
mod metadata_cache;
mod mouse_navigation;
mod musicbrainz;
mod paths;
mod play_queue;
mod playlist_art;
mod playlist_io;
mod plugins;
mod presence;
mod profile;
mod quality;
mod relink;
mod remote;
mod rename;
mod sacd;
mod save_worker;
mod script_panel;
mod search;
mod services;
mod settings;
mod shortcuts;
mod stream;
mod tag_sources;
mod tagging;
mod taskbar;
#[cfg(test)]
mod test_servers;
mod theme;
mod thumbnails;
mod title_format;
#[cfg(test)]
mod track_id_tests;
mod track_open;
mod ui;
#[cfg(test)]
mod ui_tests;
mod update;
mod upnp;
mod visualize;
mod window_chrome;

use eframe::egui::{self, RichText};
use library::{
    Library, Media, Playlist, PlaylistRow, PlaylistView, Sort, TrackInfo, file_title, same_path,
};
use rand::seq::SliceRandom;
use std::{
    collections::{HashMap, HashSet},
    io::Write,
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant},
};

use library::TrackId;
pub(crate) const PROJECT_URL: &str = "https://github.com/AikasAcc/rust-player";
type Track = (usize, usize);
type ImportResult = (Vec<PathBuf>, usize);
type PlaylistImportResult = Result<(Playlist, usize), String>;
type PlaylistExportResult = (String, Result<(), String>);

struct Playing {
    original_info: Option<String>,
    original_pending: Option<mpsc::Receiver<String>>,
    quality: quality::Quality,
    id: TrackId,
    counted: bool,
    stats_pos: Duration,
    lastfm: lastfm::Listen,
    sink: audio::AudioTrack,
    duration: Option<Duration>,
    media: Media,
    cover: Option<background::Cover>,
    online_cover: Option<background::Cover>,
    online_url: Option<String>,
    local_cover_attempted: bool,
    artwork_wait: Option<Instant>,
    lookup: Option<mpsc::Receiver<Result<Option<artwork::Artwork>, &'static str>>>,
    artwork_status: &'static str,
    timed_lyrics: Vec<(Duration, String)>,
    lyrics_lookup: Option<mpsc::Receiver<Result<Option<lyrics::Found>, String>>>,
    lyrics_status: String,
    lyrics_online: bool,
}

impl Playing {
    fn cover(&self) -> Option<&background::Cover> {
        self.cover.as_ref().or(self.online_cover.as_ref())
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct SavedTrack {
    #[serde(default)]
    id: Option<TrackId>,
    track: Track,
    path: PathBuf,
    position: Duration,
}

enum PlaylistDialog {
    Name {
        target: Option<usize>,
        name: String,
    },
    Smart {
        target: Option<usize>,
        name: String,
        query: String,
    },
    Delete(usize),
}

#[derive(Clone, Copy)]
enum TrackEdit {
    /// Swap adjacent rows (context menu).
    Move(usize),
    /// Remove a row and insert it before the target (drag and drop).
    Reorder(usize),
}

/// One library track as a smart playlist query sees it.
struct SmartSource {
    path: PathBuf,
    info: TrackInfo,
    stats: search::Stats,
}

impl SmartSource {
    fn item(&self) -> search::Item<'_> {
        search::Item {
            track: Some(&self.info),
            path: &self.path,
            stats: self.stats,
        }
    }
}

/// Evaluate the saved query in source order (or its `SORT BY` order), using
/// already indexed metadata.
fn smart_query_members(query: &str, universe: &[SmartSource], now: u64) -> Vec<PathBuf> {
    let query = search::Query::compile_at(query, now);
    let mut members: Vec<&SmartSource> = universe
        .iter()
        .filter(|source| query.matches_item(&source.item()))
        .collect();
    if query.sorts() {
        members.sort_by(|a, b| query.compare(&a.item(), &b.item()));
    }
    members
        .into_iter()
        .map(|source| source.path.clone())
        .collect()
}

/// Smart playlist members computed in the background: (list, query, tracks).
type SmartResult = Vec<(usize, String, Vec<PathBuf>)>;

#[derive(Default)]
struct SmartRefresh {
    job: Option<mpsc::Receiver<SmartResult>>,
    /// The library changed while a job ran; start another one after it.
    again: bool,
    /// Report the outcome in the status line (Refresh now).
    report: bool,
    /// When the last job started, for queries that depend on the clock.
    started: Option<Instant>,
}

fn apply_track_edit<T>(items: &mut Vec<T>, index: usize, edit: TrackEdit) {
    match edit {
        TrackEdit::Move(other) if index.max(other) < items.len() => items.swap(index, other),
        TrackEdit::Reorder(target) if index < items.len() => {
            let item = items.remove(index);
            items.insert(target.min(items.len()), item);
        }
        _ => {}
    }
}

/// Enough state to restore one playlist after a track-level edit. The metadata
/// copy is in-memory only; it is rebuilt from the cache when absent.
#[derive(Clone)]
struct PlaylistSnapshot {
    list: usize,
    tracks: Vec<PathBuf>,
    ids: Vec<TrackId>,
    metadata: Vec<TrackInfo>,
    has_view: bool,
    sort: Sort,
    descending: bool,
    favorites: Option<Vec<Option<TrackId>>>,
}

enum PlaylistAction {
    TogglePin,
    Rename,
    EditSmartQuery,
    RefreshSmart,
    MakeNormal,
    Copy,
    Delete,
    ExportAbsolute,
    ExportRelative,
    WatchFolder,
    StopWatching,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum ActivityTab {
    Overview,
    #[default]
    History,
    Songs,
    Artists,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InspectorTab {
    Queue,
    Track,
}

#[derive(Clone, Copy)]
enum HeaderAction {
    Duplicates,
    Sleep,
    UndoRename,
    Settings,
    Files,
    Folder,
    Stream,
    Theme,
    Plugins,
    Discord,
    GitHub,
    Undo,
    Redo,
    Lyrics,
    RipCd,
    MediaServers,
    MusicServices,
}

#[cfg(test)]
mod queue_title_tests {
    use super::*;

    fn info(title: &str) -> TrackInfo {
        TrackInfo {
            title: title.into(),
            ..TrackInfo::default()
        }
    }

    #[test]
    fn a_missing_owning_view_does_not_borrow_a_title_from_another_playlist() {
        let views = HashMap::from([(
            1,
            PlaylistView::build(vec![info("Unrelated track")], Sort::Added, false),
        )]);

        assert_eq!(Player::view_title(&views, 0, 0), None);
        assert_eq!(
            Player::view_title(&views, 1, 0).as_deref(),
            Some("Unrelated track")
        );
    }

    #[test]
    fn an_empty_title_is_not_used_for_a_queued_label() {
        let views = HashMap::from([(0, PlaylistView::build(vec![info("")], Sort::Added, false))]);
        assert_eq!(Player::view_title(&views, 0, 0), None);
    }
}

struct ThemeDraft {
    branding: branding::Draft,
    theme: theme::Theme,
    font: Option<PathBuf>,
    font_error: String,
    background: background::Settings,
    themes: Vec<theme::NamedTheme>,
    saved_themes_changed: bool,
    selected: Option<usize>,
    name: String,
    theme_error: String,
    copy_background: bool,
}

struct TrackProperties {
    path: PathBuf,
    title: String,
    artist: String,
    album: String,
    album_artist: String,
    track: String,
    duration: String,
    format: String,
    size: String,
    status: String,
    loading: bool,
}

struct CoverViewer {
    cover: background::Cover,
    title: String,
    artist: String,
    source: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum TagAction {
    #[default]
    Keep,
    Set,
    Clear,
}

impl TagAction {
    const ALL: [Self; 3] = [Self::Keep, Self::Set, Self::Clear];

    fn label(self) -> &'static str {
        match self {
            Self::Keep => "Keep",
            Self::Set => "Set",
            Self::Clear => "Clear",
        }
    }
}

#[derive(Default)]
struct TagField {
    action: TagAction,
    value: String,
}

impl TagField {
    fn value(&self) -> Option<String> {
        match self.action {
            TagAction::Keep => None,
            TagAction::Clear => Some(String::new()),
            TagAction::Set => Some(self.value.trim().to_owned()),
        }
    }
}

/// One bulk-edit dialog for a multi-row playlist selection.
#[derive(Default)]
struct TagEditor {
    paths: Vec<PathBuf>,
    title: TagField,
    artist: TagField,
    album: TagField,
    album_artist: TagField,
    genre: TagField,
    year: TagField,
}

struct TagJob {
    total: usize,
    received: usize,
    errors: Vec<String>,
    rx: mpsc::Receiver<Result<(), String>>,
    /// Start of the status line, such as "Tagged".
    verb: &'static str,
}

const STATUS_VISIBLE: Duration = Duration::from_secs(3);
const STATUS_FADE: Duration = Duration::from_millis(450);

/// Tracks how long the current `Player.status` text has been on screen.
///
/// The status text itself stays a plain `String`, so every existing write site
/// keeps working. One-shot messages (`"Audio output changed. Playback paused."`)
/// disappear after three seconds. Messages ending in an ellipsis are progress
/// reports and stay until a worker replaces them, so a long import does not
/// vanish while it is still running.
#[derive(Debug)]
struct StatusTimer {
    shown: String,
    started: Instant,
    hold: bool,
}

impl StatusTimer {
    fn new() -> Self {
        Self {
            shown: String::new(),
            started: Instant::now(),
            hold: false,
        }
    }

    /// Progress reports and state-bearing errors must not fade away while
    /// they are still true. The signal-path panel reads the audio error text
    /// from `status`, so it has to stay until the sink recovers.
    fn is_held(message: &str) -> bool {
        message.contains('…')
            || message.contains("...")
            || message.starts_with("Audio output:")
            || message.starts_with("Could not reopen the audio output:")
            || message.starts_with("Could not load playlists:")
    }

    /// Restarts the timer unconditionally, used by explicit notices.
    fn arm(&mut self, message: &str) {
        self.shown = message.to_owned();
        self.started = Instant::now();
        self.hold = Self::is_held(message);
    }

    /// Restarts only when the status text changed, used once per UI frame.
    fn observe(&mut self, message: &str) {
        if self.shown != message {
            self.arm(message);
        }
    }

    fn clear(&mut self) {
        self.shown.clear();
        self.started = Instant::now();
        self.hold = false;
    }

    fn alpha_at(&self, now: Instant) -> f32 {
        if self.shown.is_empty() || self.hold {
            return 1.0;
        }
        let elapsed = now.saturating_duration_since(self.started);
        (STATUS_VISIBLE.saturating_sub(elapsed).as_secs_f32() / STATUS_FADE.as_secs_f32())
            .clamp(0.0, 1.0)
    }

    fn expired_at(&self, now: Instant) -> bool {
        !self.shown.is_empty()
            && !self.hold
            && now.saturating_duration_since(self.started) >= STATUS_VISIBLE
    }

    fn repaint_after(&self, now: Instant) -> Option<Duration> {
        if self.shown.is_empty() || self.hold {
            return None;
        }
        let elapsed = now.saturating_duration_since(self.started);
        let fade_start = STATUS_VISIBLE.saturating_sub(STATUS_FADE);
        Some(if elapsed < fade_start {
            fade_start - elapsed
        } else {
            Duration::from_millis(16)
        })
    }
}

#[cfg(test)]
mod status_tests {
    use super::*;

    fn timer(message: &str) -> StatusTimer {
        let mut timer = StatusTimer::new();
        timer.arm(message);
        timer
    }

    #[test]
    fn one_shot_status_fades_and_expires() {
        let timer = timer("Audio output changed. Playback paused.");
        let started = timer.started;
        assert_eq!(timer.alpha_at(started + Duration::from_secs(2)), 1.0);
        let fading = timer.alpha_at(started + Duration::from_millis(2700));
        assert!((0.0..1.0).contains(&fading), "unexpected alpha {fading}");
        assert_eq!(timer.alpha_at(started + STATUS_VISIBLE), 0.0);
        assert!(timer.expired_at(started + STATUS_VISIBLE));
    }

    #[test]
    fn progress_status_stays_until_it_is_replaced() {
        let timer = timer("Importing audio…");
        let late = timer.started + Duration::from_secs(30);
        assert!(timer.hold);
        assert_eq!(timer.alpha_at(late), 1.0);
        assert!(!timer.expired_at(late));
        assert_eq!(timer.repaint_after(late), None);
    }

    #[test]
    fn audio_failure_stays_visible_but_the_pause_notice_fades() {
        let failure = timer("Audio output: device is in use");
        let late = failure.started + Duration::from_secs(30);
        assert!(failure.hold);
        assert!(!failure.expired_at(late));

        let paused = timer("Audio output changed. Playback paused.");
        assert!(!paused.hold);
        assert!(paused.expired_at(paused.started + STATUS_VISIBLE));
    }

    #[test]
    fn repaint_wakes_for_the_fade_window() {
        let timer = timer("Undid playlist edit.");
        assert_eq!(
            timer.repaint_after(timer.started),
            Some(STATUS_VISIBLE - STATUS_FADE)
        );
        assert_eq!(
            timer.repaint_after(timer.started + Duration::from_millis(2600)),
            Some(Duration::from_millis(16))
        );
    }

    #[test]
    fn observing_restarts_only_for_a_new_message() {
        let mut timer = timer("Old message");
        let old = timer.started;
        timer.observe("Old message");
        assert_eq!(timer.started, old);
        timer.observe("Audio output changed. Playback paused.");
        assert!(timer.started >= old);
        assert!(!timer.expired_at(timer.started + Duration::from_secs(2)));
        assert!(!timer.hold);
    }
}

impl TrackProperties {
    /// Shown immediately while the tag read runs on a worker thread.
    fn loading(path: PathBuf) -> Self {
        Self {
            path,
            title: String::new(),
            artist: String::new(),
            album: String::new(),
            album_artist: String::new(),
            track: String::new(),
            duration: String::new(),
            format: String::new(),
            size: String::new(),
            status: "Reading tags…".into(),
            loading: true,
        }
    }

    fn read(path: PathBuf) -> Self {
        let info = TrackInfo::read(&path);
        let track = info.track_number();
        let duration = info.duration.map(time).unwrap_or_else(|| "Unknown".into());
        let size = std::fs::metadata(&path)
            .map(|metadata| format_bytes(metadata.len()))
            .unwrap_or_else(|_| "Unavailable".into());
        let format = path
            .extension()
            .and_then(|extension| extension.to_str())
            .map(|extension| extension.to_ascii_uppercase())
            .unwrap_or_else(|| "Unknown".into());
        Self {
            path,
            title: info.title,
            artist: info.artist,
            album: info.album,
            album_artist: info.album_artist,
            track,
            duration,
            format,
            size,
            status: String::new(),
            loading: false,
        }
    }
}

impl SavedTrack {
    /// Resolve a saved track to its stable identity. A stored ID always wins,
    /// so renames and reorders keep the same track. Old saves without a usable
    /// ID are matched by their original location and path; duplicates keep
    /// their own IDs.
    fn resolve(&self, library: &Library) -> Option<TrackId> {
        if let Some(id) = self.id
            && library.locate(id).is_some()
        {
            return Some(id);
        }
        let (list, _) = self.track;
        library
            .track_id(self.track)
            .filter(|&id| {
                library
                    .track_path(id)
                    .is_some_and(|path| same_path(path, &self.path))
            })
            .or_else(|| {
                library
                    .playlists
                    .get(list)
                    .and_then(|playlist| {
                        playlist
                            .tracks
                            .iter()
                            .position(|path| same_path(path, &self.path))
                            .map(|index| (list, index))
                    })
                    .and_then(|track| library.track_id(track))
            })
            .or_else(|| {
                library
                    .playlists
                    .iter()
                    .enumerate()
                    .find_map(|(list, playlist)| {
                        playlist
                            .tracks
                            .iter()
                            .position(|path| same_path(path, &self.path))
                            .and_then(|index| library.track_id((list, index)))
                    })
            })
    }
}

/// Keep only IDs that still exist and point the cursor at the same entry, or
/// at the next entry when the playing track itself was removed.
fn remap_order(
    order: &mut Vec<TrackId>,
    locations: &HashMap<TrackId, Track>,
    cursor: usize,
) -> usize {
    let mut position = 0usize;
    let mut preceding = 0usize;
    order.retain(|id| {
        let keep = locations.contains_key(id);
        if keep && cursor != usize::MAX && position < cursor {
            preceding += 1;
        }
        position += 1;
        keep
    });
    if order.is_empty() {
        usize::MAX
    } else {
        preceding.min(order.len() - 1)
    }
}

struct SearchResults {
    list: usize,
    query: String,
    rows: Vec<PlaylistRow>,
    count: usize,
}

impl SearchResults {
    fn new(
        list: usize,
        text: &str,
        playlist: &Playlist,
        view: Option<&PlaylistView>,
        listening: &listening::Listening,
    ) -> Self {
        let query = search::Query::compile(text);
        let needs_stats = query.uses_stats();
        let stats = |path: &std::path::Path| {
            if needs_stats {
                listening.stats(path)
            } else {
                search::Stats::default()
            }
        };
        let mut rows = Vec::new();
        let mut count = 0;
        let mut indexed = 0;
        if query.sorts() {
            // A sorted result is one flat list without album headers.
            let mut found: Vec<(usize, search::Stats)> = Vec::new();
            for (index, path) in playlist.tracks.iter().enumerate() {
                let item = search::Item {
                    track: view.and_then(|view| view.tracks.get(index)),
                    path,
                    stats: stats(path),
                };
                if query.matches_item(&item) {
                    found.push((index, item.stats));
                }
            }
            let item = |&(index, stats): &(usize, search::Stats)| search::Item {
                track: view.and_then(|view| view.tracks.get(index)),
                path: &playlist.tracks[index],
                stats,
            };
            found.sort_by(|a, b| query.compare(&item(a), &item(b)));
            return Self {
                list,
                query: text.into(),
                count: found.len(),
                rows: found
                    .into_iter()
                    .map(|(index, _)| PlaylistRow::Track(index))
                    .collect(),
            };
        }
        if let Some(view) = view {
            indexed = view.tracks.len();
            let prepared = query.prepared_text();
            let required = prepared.as_ref().and_then(|(finder, negate)| {
                (!negate).then(|| library::byte_mask(finder.needle()))
            });
            let mut album = None;
            for (position, row) in view.rows.iter().enumerate() {
                if let Some(bits) = required
                    && view
                        .search_masks
                        .get(position)
                        .is_some_and(|mask| mask & bits != bits)
                {
                    continue;
                }
                match row {
                    PlaylistRow::Album(label) => album = Some(label),
                    PlaylistRow::Track(index) => {
                        if *index >= playlist.tracks.len() {
                            continue;
                        }
                        let track = &view.tracks[*index];
                        let matched = if let Some((finder, negate)) = &prepared
                            && !track.search_key.is_empty()
                        {
                            finder.find(track.search_key.as_bytes()).is_some() != *negate
                        } else {
                            let path = &playlist.tracks[*index];
                            query.matches_item(&search::Item {
                                track: Some(track),
                                path,
                                stats: stats(path),
                            })
                        };
                        if matched {
                            if let Some(label) = album.take() {
                                rows.push(PlaylistRow::Album(label.clone()));
                            }
                            rows.push(PlaylistRow::Track(*index));
                            count += 1;
                        }
                    }
                }
            }
        }
        for (index, path) in playlist.tracks.iter().enumerate().skip(indexed) {
            let item = search::Item {
                track: None,
                path,
                stats: stats(path),
            };
            if query.matches_item(&item) {
                rows.push(PlaylistRow::Track(index));
                count += 1;
            }
        }
        Self {
            list,
            query: text.into(),
            rows,
            count,
        }
    }
}

#[cfg(test)]
mod search_results_tests {
    use super::*;

    fn playlist() -> Playlist {
        Playlist {
            name: "Test".into(),
            tracks: vec![
                PathBuf::from("Music/A/Help.flac"),
                PathBuf::from("Music/B/Other.flac"),
            ],
            ids: vec![],
            pinned: false,
            sidebar_position: None,
            sort: Sort::Added,
            descending: false,
            sort_format: String::new(),
            smart_query: None,
            album_list: false,
            watch_folder: None,
            service: None,
            cover: Default::default(),
        }
    }

    #[test]
    fn prepared_mask_preserves_results_in_sorted_large_views() {
        let mut list = playlist();
        list.tracks = (0..512)
            .map(|i| PathBuf::from(format!("music/{i}.flac")))
            .collect();
        let tracks = list
            .tracks
            .iter()
            .enumerate()
            .map(|(i, path)| {
                let mut t = TrackInfo {
                    title: if i % 17 == 0 {
                        "Été à Köln".into()
                    } else {
                        format!("Track {i}")
                    },
                    album: format!("Album {}", i % 7),
                    ..Default::default()
                };
                if i != 7 {
                    t.prepare_search(path);
                }
                t
            })
            .collect();
        let view = PlaylistView::build(tracks, Sort::Album, true);
        assert_eq!(view.rows.len(), view.search_masks.len());
        for text in [
            r#""Été à""#,
            "-Köln",
            "missing",
            "7.flac",
            "track",
            "album:Album",
            "music",
        ] {
            let q = search::Query::compile(text);
            let expected: Vec<_> = view
                .order
                .iter()
                .copied()
                .filter(|&i| q.matches(Some(&view.tracks[i]), &list.tracks[i]))
                .collect();
            let found = SearchResults::new(0, text, &list, Some(&view), &Default::default());
            assert_eq!(
                found
                    .rows
                    .iter()
                    .filter_map(|row| match row {
                        PlaylistRow::Track(i) => Some(*i),
                        _ => None,
                    })
                    .collect::<Vec<_>>(),
                expected,
                "{text}"
            );
        }
    }

    #[test]
    fn prepared_search_agrees_with_general_matching() {
        let list = playlist();
        let mut indexed = TrackInfo {
            title: "Grüße aus Köln".into(),
            ..Default::default()
        };
        indexed.prepare_search(&list.tracks[0]);
        let view = PlaylistView::build(vec![indexed, TrackInfo::default()], Sort::Added, false);
        for text in [
            r#""GRÜßE aus""#,
            "-Köln",
            "other",
            "music",
            "-music",
            "title:Köln",
            "Köln OR other",
            "x",
        ] {
            let query = search::Query::compile(text);
            let expected: Vec<_> = list
                .tracks
                .iter()
                .enumerate()
                .filter(|(i, path)| query.matches(view.tracks.get(*i), path))
                .map(|(i, _)| i)
                .collect();
            let result = SearchResults::new(0, text, &list, Some(&view), &Default::default());
            let actual: Vec<_> = result
                .rows
                .iter()
                .filter_map(|r| {
                    if let PlaylistRow::Track(i) = r {
                        Some(*i)
                    } else {
                        None
                    }
                })
                .collect();
            assert_eq!(actual, expected, "{text}");
        }
    }

    #[test]
    fn search_skips_rows_removed_while_the_view_is_being_rebuilt() {
        let mut list = playlist();
        let view = PlaylistView::build(vec![TrackInfo::default(); 2], Sort::Added, false);
        list.tracks.pop();
        let result = SearchResults::new(0, "file:flac", &list, Some(&view), &Default::default());
        assert_eq!(result.count, 1);
        assert!(matches!(result.rows.as_slice(), [PlaylistRow::Track(0)]));
    }

    #[test]
    fn field_queries_filter_indexed_rows_and_unindexed_paths() {
        let list = playlist();
        let mut info = TrackInfo {
            title: "Help!".into(),
            artist: "The Beatles".into(),
            ..Default::default()
        };
        info.prepare_search(&list.tracks[0]);
        let view = PlaylistView::build(vec![info], Sort::Added, false);

        let none = listening::Listening::default();
        let by_artist = SearchResults::new(0, "artist:beatles", &list, Some(&view), &none);
        assert_eq!(by_artist.count, 1);
        assert!(matches!(by_artist.rows.as_slice(), [PlaylistRow::Track(0)]));

        let by_file = SearchResults::new(0, "file:other.flac", &list, Some(&view), &none);
        assert_eq!(by_file.count, 1);
        assert!(matches!(by_file.rows.as_slice(), [PlaylistRow::Track(1)]));

        let no_match = SearchResults::new(0, "-path:music", &list, Some(&view), &none);
        assert_eq!(no_match.count, 0);

        let sorted =
            SearchResults::new(0, "ALL SORT DESCENDING BY path", &list, Some(&view), &none);
        assert_eq!(sorted.count, 2);
        assert!(matches!(
            sorted.rows.as_slice(),
            [PlaylistRow::Track(1), PlaylistRow::Track(0)]
        ));
    }
}

#[cfg(test)]
mod smart_playlist_tests {
    use super::*;
    use std::path::Path;

    fn source(path: &str, title: &str, artist: &str, plays: u64) -> SmartSource {
        let mut info = TrackInfo {
            title: title.into(),
            artist: artist.into(),
            ..Default::default()
        };
        info.prepare_search(Path::new(path));
        SmartSource {
            path: PathBuf::from(path),
            info,
            stats: search::Stats {
                plays,
                ..Default::default()
            },
        }
    }

    #[test]
    fn saved_query_filters_the_library_universe() {
        let sources = [
            source("Music/A/Help.flac", "Help!", "The Beatles", 2),
            source("Music/B/Other.flac", "Other", "Miles Davis", 7),
            source("Music/C/Yesterday.flac", "Yesterday", "The Beatles", 9),
        ];
        let members = smart_query_members("artist:beatles", &sources, 0);
        assert_eq!(
            members,
            vec![sources[0].path.clone(), sources[2].path.clone()]
        );
        let members = smart_query_members(
            "playcount GREATER 1 SORT DESCENDING BY playcount",
            &sources,
            0,
        );
        assert_eq!(
            members,
            vec![
                sources[2].path.clone(),
                sources[1].path.clone(),
                sources[0].path.clone()
            ]
        );
    }

    #[test]
    fn path_terms_work_without_cached_metadata() {
        let sources = [SmartSource {
            path: PathBuf::from("Music/B/Other.flac"),
            info: TrackInfo::default(),
            stats: Default::default(),
        }];
        let members = smart_query_members("file:other.flac", &sources, 0);
        assert_eq!(members, vec![sources[0].path.clone()]);
    }

    #[test]
    fn old_saved_playlists_default_to_a_normal_playlist() {
        let playlist: Playlist = serde_json::from_str(
            r#"{"name":"Old","tracks":[],"ids":[],"pinned":false,
                "sidebar_position":null,"sort":"Album","descending":false}"#,
        )
        .expect("old playlist loads");
        assert_eq!(playlist.smart_query, None);
    }
}

#[derive(Default)]
struct FacetCache {
    list: usize,
    values: Vec<search::Facet>,
    preview: Vec<usize>,
}

#[derive(Default)]
struct StreamEntry {
    address: String,
    name: String,
    problem: Option<&'static str>,
}

#[derive(Default)]
struct Dialogs {
    compact_panel: u8,
    settings_query: String,
    levels: services::levels::Levels,
    profile: profile::Transfer,
    services: services::Services,
    jellyfin: jellyfin::Browser,
    playlist_dialog: Option<PlaylistDialog>,
    track_properties: Option<TrackProperties>,
    tag_editor: Option<TagEditor>,
    cover_viewer: Option<CoverViewer>,
    activity_open: bool,
    plugins_open: bool,
    settings_page: Option<settings::Page>,
    appearance_tab: settings::AppearanceTab,
    activity_tab: ActivityTab,
    discord_settings: bool,
    /// The "Add stream" dialog: address, station name and the last problem.
    stream_entry: Option<StreamEntry>,
    /// Missing tracks waiting for the listener to pick their file.
    relink_choices: std::collections::VecDeque<relink::Ambiguous>,
}

struct Player {
    relink: Option<mpsc::Receiver<relink::ResultSet>>,
    /// Background check whether files marked missing have come back.
    missing_check: Option<mpsc::Receiver<Vec<TrackId>>>,
    /// Window focus in the previous frame, to notice the user coming back.
    window_focused: bool,
    gain_jobs: HashMap<PathBuf, mpsc::Receiver<Result<gain::Report, String>>>,
    media_job: Option<(u64, mpsc::Receiver<Media>)>,
    media_generation: u64,
    property_jobs: HashMap<PathBuf, mpsc::Receiver<TrackProperties>>,
    tag_job: Option<TagJob>,
    cached_favorite: Option<(TrackId, bool)>,
    search_deadline: Option<Instant>,
    smart_refresh: SmartRefresh,
    facets: Option<FacetCache>,
    navigation: mouse_navigation::History,
    album_grid: ui::grid::Grid,
    facets_expanded: bool,
    dialogs: Dialogs,
    indexer: metadata_cache::Indexer,
    save_worker: save_worker::SaveWorker,
    background: background::Preview,
    setup: audio_setup::Setup,
    audio_devices: Option<audio::DeviceMonitor>,
    asio_drivers: audio::AsioDrivers,
    clap_picker: audio::clap::Picker,
    dsp_preset_name: String,
    audio_retry_after: Option<Instant>,
    gapless_generation: u64,
    audio_release: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// Track change whose file is still being opened on a worker thread.
    open_job: Option<track_open::Job>,
    preload: track_open::Preload,
    playing: Option<Playing>,
    library: Library,
    library_path: PathBuf,
    backup: save_worker::BackupTracker,
    restore_track: bool,
    volume_changed: bool,
    volume_save_at: Option<Instant>,
    status: String,
    status_timer: StatusTimer,
    updater: update::State,
    update_controls: update::Controls,
    thumbs: thumbnails::Cache,
    playlist_art: playlist_art::Cache,
    formats: title_format::Cache,
    /// Sort chosen by clicking a column header; applied next frame.
    header_sort: Option<(Sort, String)>,
    /// Last window title sent to Windows, to send only changes.
    window_title: String,

    /// Shared with the save worker, which serializes it off the UI thread;
    /// edits go through `Arc::make_mut`, which copies only while a save of
    /// the previous state is still running.
    listening: std::sync::Arc<listening::Listening>,
    overview: ui::stats::Overview,
    listening_ranks: Option<listening::Rankings>,

    theme_draft: Option<ThemeDraft>,
    plugins: plugins::Host,
    /// Playback state plugins were last told about.
    plugin_playback: &'static str,

    taskbar: Option<taskbar::Taskbar>,
    window_chrome: Option<window_chrome::NativeChrome>,
    media_keys: Result<media_keys::MediaKeys, String>,
    #[cfg(windows)]
    media_keys_pending: bool,
    #[cfg(windows)]
    devices_pending: bool,
    /// HTTP remote control while it is turned on in Settings.
    remote: Option<remote::Server>,
    /// Replace the saved remote access token when the server starts next.
    remote_renew_token: bool,
    /// UPnP media server and renderer while one is turned on in Settings.
    dlna: Option<dlna::Server>,
    /// The device name while it is being edited in Settings.
    dlna_name_draft: Option<String>,
    /// The entry a UPnP control point sent with SetAVTransportURI; it stops
    /// at its end, because the sender keeps the queue.
    dlna_sent: Option<TrackId>,
    /// The OpenHome queue entry that played last.
    dlna_last: Option<TrackId>,
    global_hotkeys: Option<hotkeys::GlobalHotkeys>,
    /// Bindings last sent to the hotkey thread.
    hotkeys_applied: Option<Vec<hotkeys::Binding>>,
    /// Action whose new keys Settings is waiting for.
    hotkey_recording: Option<hotkeys::Action>,
    /// Window command whose new key Settings is waiting for.
    shortcut_recording: Option<shortcuts::Command>,
    hotkeys_retry_at: Option<Instant>,

    artwork_url: String,
    track_search: String,
    search_results: Option<SearchResults>,
    track_selection: HashSet<usize>,
    track_anchor: Option<usize>,
    selection_list: Option<usize>,
    undo: Vec<PlaylistSnapshot>,
    redo: Vec<PlaylistSnapshot>,
    rpc: presence::Presence,
    lastfm: lastfm::Client,
    order: Vec<TrackId>,
    cursor: usize,
    order_list: Option<usize>,
    queue_order_edited: bool,
    play_queue: play_queue::PlayQueue,
    inspector_tab: InspectorTab,
    #[cfg(windows)]
    frame_clock: frame_clock::Clock,
    sidebar_hidden: bool,
    home_recent: Option<ui::home::Picks>,
    home_open: bool,
    lyrics_expanded: bool,
    sleep: ui::sleep::Timer,
    finder: ui::duplicates::Finder,
    mini_player_open: bool,
    imports: Vec<(usize, mpsc::Receiver<ImportResult>)>,
    /// Files handed over by Windows on a double-click. Imported and played on
    /// the first frame once the UI is ready.
    startup_files: Vec<PathBuf>,
    play_first_import: bool,
    /// The last song title a radio station sent, to notice changes.
    stream_title: Option<String>,
    file_assoc_status: String,
    playlist_imports: Vec<mpsc::Receiver<Vec<PlaylistImportResult>>>,
    playlist_exports: Vec<mpsc::Receiver<PlaylistExportResult>>,
    views: HashMap<usize, PlaylistView>,
    album_list: album_tree::State,
    /// Further album lists of the free layout by panel id, each with its own
    /// levels; the shared one above follows Settings.
    album_lists: HashMap<u32, album_tree::State>,
    script_panels: script_panel::Panels,
    /// Levels of the album list being drawn when it is not the shared one.
    album_format_override: Option<String>,
    /// Edit mode and pending work of the free layout.
    dock: dock::Session,
    folder_watch: folder_watch::FolderWatch,
    rename_dialog: Option<ui::rename_dialog::RenameDialog>,
    rename_job: Option<ui::rename_dialog::RenameJob>,
    convert_dialog: Option<ui::convert_dialog::ConvertDialog>,
    /// Dynamic range meter or file check.
    tool_dialog: Option<ui::tools::ToolDialog>,
    abx: Option<ui::abx::Abx>,
    musicbrainz: Option<ui::tag_tools::MusicBrainzDialog>,
    rip: Option<ui::rip_dialog::RipDialog>,
    media_servers: Option<ui::media_servers::MediaServers>,
    /// Discogs token and AcoustID key.
    tag_keys: tag_sources::Keys,
    spectrum: visualize::Spectrum,
    /// When the spectrum was last updated, to let its bars fall smoothly.
    spectrum_at: Option<Instant>,
    /// The frame the spectrum was last analysed in; several views share it.
    spectrum_pass: u64,
    waveforms: visualize::Waveforms,
    encoders: ui::convert_dialog::EncoderScan,
    /// The last rename, until it is undone.
    last_rename: Option<rename::Journal>,
    /// Bumped when indexed metadata or playlist contents change, so the
    /// album list knows to rebuild.
    library_generation: u64,
    indexing: HashMap<usize, mpsc::Receiver<metadata_cache::Indexed>>,
    /// Opt-in UI frame timing: set RUST_PLAYER_FRAME_LOG to a CSV path.
    frame_log: Option<std::io::BufWriter<std::fs::File>>,
    frame_log_count: usize,
    startup_trace: Option<StartupTrace>,
}

/// `prune_favorites()` rewrites the Favorites playlist when a source is
/// deleted, renamed or relinked. Cached rows and a running index job belong to
/// the old list and must be dropped together with it.
fn invalidate_favorites_cache(
    favorites: Option<usize>,
    views: &mut HashMap<usize, PlaylistView>,
    indexing: &mut HashMap<usize, mpsc::Receiver<metadata_cache::Indexed>>,
) {
    if let Some(index) = favorites {
        views.remove(&index);
        indexing.remove(&index);
    }
}

type LibraryFiles = (
    std::io::Result<Library>,
    std::io::Result<listening::Listening>,
);

/// Read the two independent files concurrently.
fn read_library_files(library_path: &std::path::Path) -> LibraryFiles {
    let listening_path = library_path.with_file_name("listening.json");
    std::thread::scope(|scope| {
        let listening = scope.spawn(|| listening::Listening::load(&listening_path));
        let library = Library::load(library_path);
        let listening = listening
            .join()
            .unwrap_or_else(|_| Err(std::io::Error::other("reading it failed")));
        (library, listening)
    })
}

fn load_startup(path: &std::path::Path) -> (LibraryFiles, metadata_cache::StartupPaths) {
    let files = read_library_files(path);
    let paths = files
        .0
        .as_ref()
        .map(metadata_cache::StartupPaths::collect)
        .unwrap_or_default();
    (files, paths)
}

impl Player {
    #[cfg(test)]
    fn open(ctx: &egui::Context, folder: &std::path::Path, problem: Option<String>) -> Self {
        let files = load_startup(&folder.join("library.json"));
        Self::from_files(ctx, folder, problem, files)
    }

    fn from_files(
        ctx: &egui::Context,
        folder: &std::path::Path,
        problem: Option<String>,
        ((loaded_library, loaded_listening), paths): (LibraryFiles, metadata_cache::StartupPaths),
    ) -> Self {
        ctx.add_plugin(mouse_navigation::SideButtons::default());
        let library_path = folder.join("library.json");
        let (library, library_needs_backup, mut status) = match loaded_library {
            Ok(library) => (library, false, problem.unwrap_or_default()),
            Err(error) => (
                Library::default(),
                true,
                format!("Could not load playlists: {error}"),
            ),
        };
        analysis::share(&library.dynamic_range);
        let (listening, listening_needs_backup) = match loaded_listening {
            Ok(data) => (data, false),
            Err(error) => {
                let message = format!("Could not load listening activity: {error}");
                if status.is_empty() {
                    status = message;
                } else {
                    // Both files can be corrupt; do not hide the more
                    // important playlist error behind the listening one.
                    status = format!("{status} · {message}");
                }
                (listening::Listening::default(), true)
            }
        };
        let queue_path = library_path.with_file_name("queue.json");
        let (play_queue, queue_needs_backup) = match play_queue::PlayQueue::load(&queue_path) {
            Ok(mut queue) => {
                queue.retain(|id| library.locations.contains_key(&id));
                (queue, false)
            }
            Err(play_queue::LoadError::Missing) => (play_queue::PlayQueue::default(), false),
            Err(play_queue::LoadError::Invalid(error)) => {
                let message = format!("Could not load queue: {error}");
                if status.is_empty() {
                    status = message;
                } else {
                    status = format!("{status} · {message}");
                }
                (play_queue::PlayQueue::default(), true)
            }
        };
        archive::set_enabled(library.archives);
        audio::ffmpeg::apply(library.ffmpeg_decoding, &library.converter);
        let plugins = plugins::Host::load(&library.plugins);
        let lastfm = lastfm::Client::new(ctx, &library_path, &library);
        let setup = audio_setup::Setup::new(!library_path.exists() && !library.audio_setup_done);
        let waveform_folder = library_path.with_file_name("waveforms");
        let mut updater = update::State::default();
        if library.check_for_updates && !credentials::sandboxed() {
            updater.check(ctx, env!("CARGO_PKG_VERSION"));
        }
        let mut backup = save_worker::BackupTracker::default();
        if library_needs_backup {
            backup.need(library_path.clone());
        }
        if listening_needs_backup {
            backup.need(library_path.with_file_name("listening.json"));
        }
        if queue_needs_backup {
            backup.need(queue_path);
        }
        let mut frame_log = std::env::var_os("RUST_PLAYER_FRAME_LOG").and_then(|path| {
            std::fs::File::create(path)
                .ok()
                .map(|file| std::io::BufWriter::with_capacity(64 * 1024, file))
        });
        if let Some(log) = &mut frame_log {
            let _ = writeln!(log, "frame,micros");
        }
        let mut player = Self {
            relink: None,
            missing_check: None,
            window_focused: true,
            gain_jobs: HashMap::new(),
            media_job: None,
            media_generation: 0,
            property_jobs: HashMap::new(),
            tag_job: None,
            cached_favorite: None,
            search_deadline: None,
            smart_refresh: SmartRefresh::default(),
            facets: None,
            navigation: Default::default(),
            album_grid: Default::default(),
            facets_expanded: false,
            background: background::Preview::default(),
            indexer: metadata_cache::Indexer::new(
                library_path.with_file_name("metadata-cache.json"),
            ),
            save_worker: save_worker::SaveWorker::new(),
            dialogs: Default::default(),
            setup,
            audio_devices: None,
            asio_drivers: Default::default(),
            clap_picker: Default::default(),
            dsp_preset_name: String::new(),
            audio_retry_after: None,
            gapless_generation: 0,
            search_results: None,
            order_list: None,
            queue_order_edited: false,
            play_queue,
            inspector_tab: InspectorTab::Queue,
            #[cfg(windows)]
            frame_clock: Default::default(),
            sidebar_hidden: false,
            home_recent: None,
            home_open: false,
            lyrics_expanded: false,
            sleep: Default::default(),
            finder: Default::default(),
            mini_player_open: false,
            audio_release: None,
            open_job: None,
            preload: Default::default(),
            playing: None,
            library,
            library_path,
            backup,
            restore_track: true,
            volume_changed: false,
            volume_save_at: None,
            status,
            status_timer: StatusTimer::new(),
            updater,
            update_controls: Default::default(),
            thumbs: thumbnails::Cache::new(ctx),
            playlist_art: Default::default(),
            formats: title_format::Cache::default(),
            header_sort: None,
            window_title: "Rust Player".into(),

            listening: std::sync::Arc::new(listening),
            overview: Default::default(),
            listening_ranks: None,

            theme_draft: None,
            plugins,
            plugin_playback: "stopped",

            taskbar: None,
            window_chrome: None,
            media_keys: Err("Windows media session not initialized".into()),
            #[cfg(windows)]
            media_keys_pending: true,
            #[cfg(windows)]
            devices_pending: true,
            remote: None,
            remote_renew_token: false,
            dlna: None,
            dlna_name_draft: None,
            dlna_sent: None,
            dlna_last: None,
            global_hotkeys: None,
            hotkeys_applied: None,
            hotkey_recording: None,
            shortcut_recording: None,
            hotkeys_retry_at: None,

            artwork_url: String::new(),
            track_search: String::new(),
            track_selection: HashSet::new(),
            track_anchor: None,
            selection_list: None,
            undo: Vec::new(),
            redo: Vec::new(),
            rpc: presence::Presence::new(),
            lastfm,
            order: Vec::new(),
            cursor: usize::MAX,
            imports: Vec::new(),
            startup_files: Vec::new(),
            play_first_import: false,
            stream_title: None,
            file_assoc_status: String::new(),
            playlist_imports: Vec::new(),
            playlist_exports: Vec::new(),
            views: HashMap::new(),
            album_list: album_tree::State::default(),
            album_lists: HashMap::new(),
            script_panels: script_panel::Panels::new(),
            album_format_override: None,
            dock: Default::default(),
            folder_watch: folder_watch::FolderWatch::default(),
            rename_dialog: None,
            rename_job: None,
            convert_dialog: None,
            tool_dialog: None,
            abx: None,
            musicbrainz: None,
            rip: None,
            media_servers: None,
            tag_keys: tag_sources::Keys::load(ctx),
            spectrum: Default::default(),
            spectrum_at: None,
            spectrum_pass: u64::MAX,
            waveforms: visualize::Waveforms::new(waveform_folder),
            encoders: Default::default(),
            last_rename: None,
            library_generation: 0,
            indexing: HashMap::new(),
            frame_log,
            frame_log_count: 0,
            startup_trace: None,
        };
        if let Some(rx) = player.indexer.startup(paths, ctx) {
            player.indexing.insert(player.library.selected, rx);
        }
        player.refresh_smart_playlists(ctx);
        player.last_rename = ui::rename_dialog::load_journal(&player.library_path);
        player
    }

    fn sync_cache_paths(&self) {
        let paths = self
            .library
            .playlists
            .iter()
            .flat_map(|playlist| playlist.tracks.iter().cloned())
            .collect();
        self.indexer.set_paths(paths);
    }

    fn invalidate_search(&mut self) {
        self.album_grid.invalidate();
        self.search_results = None;
        self.facets = None;
    }

    fn save(&mut self) {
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
    fn save_view(&mut self) {
        self.home_recent = None;
        self.invalidate_search();
        self.persist_library(false);
    }

    fn persist_library(&mut self, include_queue: bool) {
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
    fn save_queue(&mut self) {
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
    fn prepare_backup(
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

    fn volume_adjusted(&mut self) {
        self.volume_changed = true;
        self.volume_save_at = Some(Instant::now() + Duration::from_millis(300));
        if let Some(playing) = &self.playing {
            playing.sink.set_volume(self.effective_volume());
        }
    }

    fn effective_volume(&self) -> f32 {
        if !self.library.muted {
            (self.library.volume
                * self.sleep.multiplier(self.playing.as_ref())
                * self.dialogs.levels.gain())
            .min(1.0)
        } else {
            Default::default()
        }
    }

    fn toggle_mute(&mut self) {
        self.library.toggle_mute();
        self.volume_adjusted();
    }

    fn show_notice(&mut self, message: impl Into<String>) {
        self.status = message.into();
        self.status_timer.arm(&self.status);
    }

    fn status_overlay(&self, ctx: &egui::Context) {
        if self.status.is_empty() {
            return;
        }
        // Use the space left after the header and transport, on either layout.
        let bounds = ctx.available_rect().shrink(12.0);
        let fade = self.status_timer.alpha_at(Instant::now());
        egui::Area::new(egui::Id::new("player-status"))
            .order(egui::Order::Foreground)
            .interactable(false)
            .pivot(egui::Align2::CENTER_BOTTOM)
            .fixed_pos(bounds.center_bottom())
            .show(ctx, |ui| {
                ui.set_opacity(fade);
                ui.set_max_width(bounds.width().clamp(100.0, 480.0));
                egui::Frame::popup(ui.style())
                    .inner_margin(egui::Margin::symmetric(12, 6))
                    .show(ui, |ui| {
                        ui.add(egui::Label::new(&self.status).wrap().selectable(false));
                    });
            });
    }

    fn flush_volume(&mut self, ctx: &egui::Context) {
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

    fn read_playback(&mut self) -> Option<SavedTrack> {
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
    fn normalize_saved(&self, mut saved: SavedTrack) -> Option<SavedTrack> {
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

    fn restore_playback(&mut self, ctx: &egui::Context) {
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

    fn back_up_invalid_playback(&mut self, path: &std::path::Path) {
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

    fn save_playback(&mut self, position: Duration) {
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

    fn write_playback(&mut self, saved: Option<SavedTrack>) {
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

    fn previously_saved(&mut self) -> Option<SavedTrack> {
        self.read_playback()
    }

    fn refresh_playback_ids(&mut self, saved: Option<SavedTrack>) {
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

    fn delete_playlist(&mut self, list: usize) {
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

    fn unique_playlist_name(&self, name: &str) -> String {
        self.library.unique_playlist_name(name)
    }

    fn playlist_action(&mut self, index: usize, action: PlaylistAction, ctx: &egui::Context) {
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

    fn import_playlists(&mut self, ctx: &egui::Context) {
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
    fn finish_playlist_io(&mut self) {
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

    fn toggle_favorite(&mut self) {
        if let Some(id) = self.transport_id() {
            self.toggle_favorite_id(id);
        }
    }

    /// Toggle a track by identity, whether it is currently playing or only a row.
    fn toggle_favorite_id(&mut self, id: TrackId) {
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

    fn record_play(&mut self) {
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

    fn record_activity(&mut self, path: PathBuf, title: &str, artist: &str) {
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

    fn save_listening(&mut self) {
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

    fn snapshot_playlist(&self, list: usize) -> PlaylistSnapshot {
        let playlist = &self.library.playlists[list];
        let view = self.views.get(&list);
        PlaylistSnapshot {
            list,
            tracks: playlist.tracks.clone(),
            ids: playlist.ids.clone(),
            metadata: view.map(|view| view.tracks.clone()).unwrap_or_default(),
            has_view: view.is_some(),
            sort: playlist.sort,
            descending: playlist.descending,
            favorites: (Some(list) == self.library.favorites)
                .then(|| self.library.favorite_ids.clone()),
        }
    }

    fn record_edit(&mut self, list: usize) {
        self.undo.push(self.snapshot_playlist(list));
        if self.undo.len() > 64 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    fn apply_playlist_snapshot(&mut self, snapshot: PlaylistSnapshot) {
        let saved = self.previously_saved();
        {
            let playlist = &mut self.library.playlists[snapshot.list];
            playlist.tracks = snapshot.tracks;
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
                    snapshot.metadata,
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

    fn undo_edit(&mut self) {
        let Some(snapshot) = self.undo.pop() else {
            self.status = "Nothing to undo.".into();
            return;
        };
        self.redo.push(self.snapshot_playlist(snapshot.list));
        self.apply_playlist_snapshot(snapshot);
        self.status = "Undid playlist edit.".into();
    }

    fn redo_edit(&mut self) {
        let Some(snapshot) = self.redo.pop() else {
            self.status = "Nothing to redo.".into();
            return;
        };
        self.undo.push(self.snapshot_playlist(snapshot.list));
        self.apply_playlist_snapshot(snapshot);
        self.status = "Redid playlist edit.".into();
    }

    fn edit_track(&mut self, (list, index): Track, edit: TrackEdit) {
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

    fn enqueue_tracks(&mut self, list: usize, indices: &[usize]) {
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

    fn remove_tracks(&mut self, list: usize, indices: &[usize]) {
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

    fn clear_track_selection(&mut self) {
        self.track_selection.clear();
        self.track_anchor = None;
    }

    fn open_containing_folder(&mut self, path: PathBuf) {
        let folder = path.parent().map(PathBuf::from).unwrap_or(path);
        let result = std::process::Command::new("explorer.exe")
            .arg(folder)
            .spawn()
            .map(|_| ());
        if let Err(error) = result {
            self.status = format!("Could not open the containing folder: {error}");
        }
    }

    fn import(&mut self, paths: Vec<PathBuf>, ctx: &egui::Context) {
        self.import_into(self.library.selected, paths, ctx);
    }

    /// Reads `paths` on a worker thread and adds them to playlist `list`.
    fn import_into(&mut self, list: usize, paths: Vec<PathBuf>, ctx: &egui::Context) {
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

    fn append_import(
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

    fn finish_imports(&mut self, ctx: &egui::Context) {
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

    /// Build the playback order around a track identity. Coordinates are
    /// looked up once here; no caller has to keep a `(list, index)` in sync
    /// with the library after a reorder.
    fn plan(&mut self, id: TrackId) {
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

    /// Re-read all playlist views after a tag or ReplayGain change.
    fn refresh_metadata(&mut self, ctx: &egui::Context) {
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

    fn smart_queries(&self) -> impl Iterator<Item = search::Query> + '_ {
        self.library
            .playlists
            .iter()
            .filter_map(|playlist| playlist.smart_query.as_deref())
            .map(search::Query::compile)
    }

    /// Starts another smart playlist update when plays were counted, when a
    /// `DURING LAST` query may have changed, or when the library changed
    /// while the last update ran; and applies finished updates.
    fn poll_smart_refresh(&mut self, ctx: &egui::Context) {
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

    fn finish_smart_refresh(&mut self, ctx: &egui::Context) {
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
    fn refresh_smart_playlists(&mut self, ctx: &egui::Context) -> Option<bool> {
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

    /// Collect background ReplayGain scans without blocking the UI thread.
    fn finish_gain_jobs(&mut self, ctx: &egui::Context) {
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

    /// Report disk failures and retire pending backups on the next frame.
    fn finish_saves(&mut self) {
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

    fn request_index(&mut self, list: usize, ctx: &egui::Context) {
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
    fn view_title(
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
    fn queued_title(&self, id: TrackId) -> Option<String> {
        let (list, track) = self.library.locate(id)?;
        Self::view_title(&self.views, list, track)
    }

    /// Queued titles are snapshots taken when a row was added. Re-read them
    /// once fresh metadata arrives, e.g. after a tag edit or ReplayGain scan.
    fn refresh_queue_titles(&mut self) {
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

    fn finish_indexes(&mut self, ctx: &egui::Context) {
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

    fn show_track(&mut self, id: TrackId, sink: audio::AudioTrack, ctx: &egui::Context) {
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

    fn lookup_lyrics(&mut self, ctx: &egui::Context) {
        self.request_lyrics(ctx, true, false);
    }
    fn request_lyrics(&mut self, ctx: &egui::Context, online: bool, from_server: bool) {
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

    fn finish_lyrics(&mut self) {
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

    fn save_lyrics(&mut self) {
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

    fn presence_credits(&self) -> Option<(&str, &str, &str)> {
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

    fn refresh_artwork(&mut self, ctx: &egui::Context) {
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

    fn lookup_artwork(&mut self, ctx: &egui::Context) {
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
    fn try_local_cover(&mut self, ctx: &egui::Context) -> bool {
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

    fn finish_artwork(&mut self, ctx: &egui::Context) {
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

    /// Apply the background tag read to the current track. The generation
    /// makes rapid track changes discard stale results; the cover texture and
    /// network lookups stay on the UI thread.
    /// Open the properties dialog immediately and read tags on a worker.
    fn open_track_properties(&mut self, path: PathBuf, ctx: &egui::Context) {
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
    fn finish_property_jobs(&mut self) {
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

    fn open_tag_editor(&mut self, paths: Vec<PathBuf>) {
        self.dialogs.tag_editor = Some(TagEditor {
            paths,
            ..TagEditor::default()
        });
    }

    /// Hand a bulk edit to a worker thread so hundreds of files never block
    /// the UI. Each field is independently Keep / Set / Clear.
    fn start_tag_job(&mut self, editor: TagEditor, ctx: &egui::Context) {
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

    fn finish_tag_jobs(&mut self, ctx: &egui::Context) {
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

    fn finish_media_job(&mut self, ctx: &egui::Context) {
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
    fn poll_stream_title(&mut self, ctx: &egui::Context) {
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
    fn add_stream(&mut self, play: bool, ctx: &egui::Context) -> Result<(), &'static str> {
        let Some(entry) = &self.dialogs.stream_entry else {
            return Ok(());
        };
        let path = stream::parse(&entry.address, &entry.name)?;
        self.play_first_import |= play;
        self.import(vec![path], ctx);
        Ok(())
    }

    fn adjacent_embed_track(&self, id: TrackId, delta: isize) -> Option<TrackId> {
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

    /// Playback entry point. Locations are derived and may move, the ID is not.
    fn start(&mut self, id: TrackId, ctx: &egui::Context) {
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
    fn start_playlist(&mut self, list: usize, ctx: &egui::Context) {
        if let Some(id) = self.playlist_first(list) {
            // Starting a shuffled playlist is a fresh queue. A plain skip
            // retains its existing permutation.
            if self.library.shuffle && self.video_path(id).is_some_and(services::web_track) {
                self.plan(id);
            }
            self.start(id, ctx);
        }
    }
    fn playlist_first(&self, list: usize) -> Option<TrackId> {
        let len = self.library.playlists[list].tracks.len();
        let order = self.views.get(&list).map(|view| view.order.as_slice());
        let index = playlist_entry(len, self.library.shuffle, order)?;
        self.library.track_id((list, index))
    }

    fn step(&mut self, offset: isize, ctx: &egui::Context) {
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
    fn playlist_candidates(&self, request: &mut track_open::Request, offset: isize) {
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

    fn previous_restarts_track(&self) -> bool {
        self.library.restart_track_on_previous
            && self
                .playing
                .as_ref()
                .is_some_and(|playing| playing.sink.get_pos() > Duration::from_secs(3))
    }

    fn previous(&mut self, ctx: &egui::Context) {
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

    fn seek(&mut self, target: Duration, ctx: &egui::Context) -> bool {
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

    fn resume(&mut self, ctx: &egui::Context) {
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

    fn stop(&mut self) {
        self.stop_playback(false);
    }
    fn stop_playback(&mut self, keep_order: bool) {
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

    fn pause(&self) {
        if let Some(playing) = &self.playing {
            playing.sink.pause();
            self.sync_presence();
        }
    }

    #[cfg(windows)]
    fn spotify_queue_row(&self) -> Option<TrackId> {
        let host = &self.dialogs.services.embedded;
        let id = host.spotify_anchor.or(host.row).filter(|_| host.spotify)?;
        (self.order_id() == Some(id)
            || self.library.locate(id).is_some()
            || self.discovery_neighbor(id, 0).is_some())
        .then_some(id)
    }
    fn toggle_shuffle(&mut self) {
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

    /// foobar-style window keys, freely bindable in Settings. Skipped while a
    /// widget has keyboard focus so typing in the search box or a settings
    /// field never changes playback.
    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if self.hotkey_recording.is_some()
            || self.shortcut_recording.is_some()
            || ctx.memory(|memory| memory.focused().is_some())
        {
            return;
        }
        let defaults;
        let bindings = match &self.library.window_shortcuts {
            Some(bindings) => bindings,
            None => {
                defaults = shortcuts::defaults();
                &defaults
            }
        };
        let mut commands = Vec::new();
        ctx.input_mut(|input| {
            for binding in shortcuts::match_order(bindings) {
                let Some(key) = binding.key.egui_key() else {
                    continue;
                };
                if input.consume_key(binding.key.modifiers(), key)
                    && !commands.contains(&binding.command)
                {
                    commands.push(binding.command);
                }
            }
        });
        for command in commands {
            use hotkeys::Action;
            use shortcuts::Command;
            let action = match command {
                Command::Undo => {
                    self.undo_edit();
                    continue;
                }
                Command::Redo => {
                    self.redo_edit();
                    continue;
                }
                Command::PlayPause => Action::PlayPause,
                Command::Next => Action::Next,
                Command::Previous => Action::Previous,
                Command::Stop => Action::Stop,
                Command::Mute => Action::Mute,
                Command::Favorite => Action::Favorite,
                Command::Shuffle => Action::Shuffle,
                Command::SeekForward => Action::SeekForward,
                Command::SeekBack => Action::SeekBack,
                Command::VolumeUp => Action::VolumeUp,
                Command::VolumeDown => Action::VolumeDown,
            };
            self.run_hotkey_action(action, ctx);
        }
    }

    fn transport_id(&self) -> Option<TrackId> {
        if let Some(id) = self.dialogs.services.embedded.row {
            return Some(id);
        }
        self.playing.as_ref().map(|p| p.id)
    }
    fn taskbar_buttons(&self) -> taskbar::Buttons {
        #[cfg(windows)]
        if self.dialogs.services.spotify_player.owns_transport() {
            let state = &self.dialogs.services.spotify_player.status;
            if let Some(id) = self.spotify_queue_row() {
                return taskbar::Buttons {
                    previous: self.adjacent_embed_track(id, -1).is_some(),
                    next: self.adjacent_embed_track(id, 1).is_some(),
                    can_play: self.dialogs.services.spotify_player.can_toggle(),
                    playing: self.dialogs.services.spotify_player.transport_playing(),
                    shuffle: self.library.shuffle,
                };
            }
            return taskbar::Buttons {
                previous: state.prev,
                next: state.next,
                can_play: state.toggle,
                playing: state.playing,
                shuffle: state.shuffle,
            };
        }
        if let Some(id) = self.dialogs.services.embedded.row {
            return taskbar::Buttons {
                previous: self.adjacent_embed_track(id, -1).is_some(),
                next: self.adjacent_embed_track(id, 1).is_some(),
                can_play: true,
                playing: self.dialogs.services.embedded.playing,
                shuffle: self.library.shuffle,
            };
        }
        let loaded = self.playing.is_some();
        taskbar::Buttons {
            previous: (loaded
                && (self.adjacent_cursor(-1).is_some()
                    || self.order_id().is_some_and(|anchor| {
                        self.playing.as_ref().is_some_and(|p| p.id != anchor)
                    })))
                || self.previous_restarts_track(),
            can_play: loaded
                || !self.play_queue.is_empty()
                || !self.library.playlists[self.library.selected]
                    .tracks
                    .is_empty(),
            playing: self.playing.as_ref().is_some_and(|p| !p.sink.is_paused()),
            next: !self.play_queue.is_empty() || (loaded && self.next_cursor().is_some()),
            shuffle: self.library.shuffle,
        }
    }

    fn sync_presence(&self) {
        let app_id = self.library.discord_id.trim();
        let enabled = self.library.discord_enabled
            && !app_id.is_empty()
            && app_id.bytes().all(|byte| byte.is_ascii_digit());
        // A local file first has only a filename. Wait for its tags instead
        // of publishing that transient snapshot, even if artwork is disabled.
        if enabled
            && self.media_job.is_some()
            && self.playing.as_ref().is_some_and(|p| !p.sink.is_paused())
        {
            return;
        }
        // Coalesce fast cover results into the initial activity. Never hold
        // pause/stop or a manual image, and bound the wait for slow searches.
        if enabled
            && self.playing.as_ref().is_some_and(|p| {
                !p.sink.is_paused()
                    && p.artwork_wait.is_some()
                    && p.lookup.is_some()
                    && !self
                        .library
                        .track_path(p.id)
                        .and_then(|path| self.library.artwork_urls.get(path))
                        .is_some_and(|url| presence::public_artwork_url(url))
            })
        {
            return;
        }
        let activity = self
            .playing
            .as_ref()
            .filter(|p| !p.sink.is_paused())
            .and_then(|playing| {
                let path = self.library.track_path(playing.id)?;
                let artwork = self
                    .library
                    .artwork_urls
                    .get(path)
                    .map(String::as_str)
                    .filter(|url| presence::public_artwork_url(url))
                    .or(playing.online_url.as_deref())
                    .unwrap_or_default();
                let (title, artist, album) = self.presence_credits()?;
                Some(presence::Activity {
                    title: title.into(),
                    artist: artist.into(),
                    album: album.into(),
                    artwork: artwork.into(),
                    fallback_artwork: if playing.lookup.is_some() && artwork.is_empty() {
                        String::new()
                    } else {
                        presence::fallback(&self.library.fallback_asset).into()
                    },
                    elapsed: playing.sink.get_pos(),
                    duration: playing.duration,
                })
            });
        let activity = activity.or_else(|| self.video_activity());
        self.rpc
            .update(enabled.then(|| app_id.to_owned()), activity);
    }
}

impl Player {
    /// The OS title is independent of the custom header label.
    fn update_window_title(&mut self, ctx: &egui::Context) {
        let format = self.library.window_title_format.trim();
        let title = self
            .playing
            .as_ref()
            .filter(|_| !format.is_empty())
            .and_then(|playing| {
                let path = self.library.track_path(playing.id)?;
                let info = self
                    .library
                    .locate(playing.id)
                    .and_then(|(list, index)| self.views.get(&list)?.tracks.get(index));
                let favorite = self.library.is_favorite_id(playing.id);
                let fields =
                    title_format::Track::new(info, path).with_context(&self.listening, favorite);
                Some(self.formats.get(format).format(&fields))
            })
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| {
                let host = &self.dialogs.services.embedded;
                #[cfg(windows)]
                if host.spotify {
                    let web = &self.dialogs.services.spotify_player;
                    if web.status.ad {
                        return "Advertisement".into();
                    }
                    if let Some(s) = web.now() {
                        return branding::song_title(&s.title, &s.artist);
                    }
                }
                host.tags
                    .as_ref()
                    .filter(|_| host.row.is_some())
                    .or_else(|| self.playing.as_ref().map(|p| &p.media))
                    .map(|m| branding::song_title(&m.title, &m.artist))
                    .unwrap_or_else(|| "Rust Player".into())
            });
        if title != self.window_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.window_title = title;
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

impl eframe::App for Player {
    #[cfg(windows)]
    fn raw_input_hook(&mut self, _: &egui::Context, input: &mut egui::RawInput) {
        if input.viewport_id == egui::ViewportId::ROOT {
            self.frame_clock.pace(input);
        }
        // egui uses the driver's maximum texture width for the initial font
        // atlas, even for an almost empty window. Let it grow vertically.
        if let Some(side) = &mut input.max_texture_side {
            *side = (*side).min(4096);
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // WinRT, device notifications and taskbar bitmaps are not needed
        // to draw the first frame. Keep the same UI thread for shell APIs.
        #[cfg(windows)]
        if ctx.cumulative_frame_nr() == 0 {
            ctx.request_repaint();
        } else {
            if self.devices_pending {
                self.devices_pending = false;
                self.start_device_monitor(ctx);
                if let Some(t) = &mut self.startup_trace {
                    t.mark("devices_attempted");
                }
            }
            if self.media_keys_pending && self.library.media_keys {
                self.media_keys_pending = false;
                self.media_keys = media_keys::MediaKeys::new(_frame, ctx);
                if let Some(t) = &mut self.startup_trace {
                    t.mark("media_keys_attempted");
                }
            }
        }
        #[cfg(feature = "ui-capture")]
        if paths::data_dir().portable && std::env::var_os("RUST_PLAYER_CAPTURE_GRID").is_some() {
            self.album_grid.enabled = true;
        }
        let first = self
            .startup_trace
            .as_ref()
            .is_some_and(|t| t.marks.last().is_some_and(|m| m.0 == "fonts_ready"));
        self.frame(ctx);
        #[cfg(windows)]
        if self.dialogs.services.spotify_player.requested {
            if !self.dialogs.services.spotify_player.active
                && !self.dialogs.services.embedded.spotify
            {
                // A pasted Spotify link belongs to the new source, not the
                // transport we are about to stop.
                let incoming = std::mem::take(&mut self.dialogs.services.spotify_player);
                self.stop();
                self.dialogs.services.spotify_player = incoming;
                self.dialogs.services.web_open = false;
            }
            self.dialogs.services.open = false;
        }
        #[cfg(windows)]
        {
            self.dialogs.services.spotify_player.skip_ads = self.library.spotify_block_ads;
            self.dialogs.services.spotify_player.mute_ads = self.library.spotify_mute_ads;
        }
        self.dialogs.services.sync_widgets(
            _frame,
            ctx,
            if self.library.muted {
                0.
            } else {
                (self.library.volume * self.dialogs.levels.gain()).min(1.)
            },
        );
        #[cfg(windows)]
        self.follow_spotify(ctx);
        #[cfg(windows)]
        self.prepare_spotify_next(_frame, ctx);
        #[cfg(windows)]
        if let Some(chrome) = &mut self.window_chrome {
            chrome.apply_corners(self.library.window_corners);
        }
        if first && let Some(t) = &mut self.startup_trace {
            t.mark("first_ui_built");
        }
        #[cfg(feature = "ui-capture")]
        ui::capture::record(ctx, self);
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        #[cfg(windows)]
        if let Some(chrome) = &self.window_chrome
            && !self.video_is_fullscreen()
        {
            chrome.save_placement(&paths::data_dir().folder);
        }
        self.exit();
    }
}

impl Player {
    fn start_device_monitor(&mut self, ctx: &egui::Context) {
        match audio::DeviceMonitor::new(ctx) {
            Ok(monitor) => self.audio_devices = Some(monitor),
            Err(error) => self.status = format!("Device monitor unavailable: {error}"),
        }
    }

    /// One frame of the whole window; the headless UI tests call it directly.
    fn frame(&mut self, ctx: &egui::Context) {
        let frame_started = self.frame_log.as_ref().map(|_| Instant::now());
        let motion = if self.library.reduce_motion {
            0.0
        } else {
            0.12
        };
        if ctx.style().animation_time != motion {
            ctx.style_mut(|s| s.animation_time = motion);
        }
        self.sleep_tick(ctx);
        self.setup.update(ctx);
        self.lastfm.poll(ctx);
        self.poll_updates(ctx);
        self.status_timer.observe(&self.status);
        let now = Instant::now();
        if self.status_timer.expired_at(now) {
            self.status.clear();
            self.status_timer.clear();
        } else if let Some(delay) = self.status_timer.repaint_after(now) {
            ctx.request_repaint_after(delay);
        }
        if !self.startup_files.is_empty() {
            // A file opened from Explorer takes precedence over a restored
            // session; otherwise the old song would start before the new one.
            self.restore_track = false;
            self.play_first_import = true;
            let files = std::mem::take(&mut self.startup_files);
            self.import(files, ctx);
        }
        if std::mem::take(&mut self.restore_track) && self.library.restore_last_track {
            self.restore_playback(ctx);
        }
        self.account_audio(false);
        self.update_audio(ctx);
        self.sync_plugins(ctx);
        self.update_window_title(ctx);
        self.run_transport_commands(ctx);
        self.sync_remote(ctx);
        self.sync_dlna(ctx);
        self.sync_global_hotkeys(ctx);
        self.run_global_hotkeys(ctx);
        self.mouse_navigation(ctx);
        self.handle_shortcuts(ctx);
        self.handle_plugin_keys(ctx);
        self.poll_plugin_playback();
        let mut dropped: Vec<PathBuf> = ctx.input(|input| {
            input
                .raw
                .dropped_files
                .iter()
                .filter_map(|file| file.path.clone())
                .collect()
        });
        if self.dialogs.settings_page == Some(settings::Page::Appearance)
            && let Some(draft) = &mut self.theme_draft
        {
            dropped.retain(|path| {
                if !background::supported(path) {
                    return true;
                }
                draft.background.select_file(path.clone());
                false
            });
        }
        if let Some(path) = dropped.iter().find(|p| background::supported(p)) {
            self.playlist_art.drop_path = Some(path.clone());
            dropped.retain(|p| !background::supported(p));
        } else {
            self.playlist_art.drop_path = None;
        }
        self.import(dropped, ctx);
        self.finish_imports(ctx);
        self.poll_smart_refresh(ctx);
        self.finish_playlist_io();
        self.finish_property_jobs();
        self.finish_tag_jobs(ctx);
        self.finish_open_job(ctx);
        self.announce_open(ctx);
        self.finish_media_job(ctx);
        self.finish_artwork(ctx);
        self.finish_mosaics(ctx);
        self.finish_lyrics();
        self.finish_relink(ctx);
        self.recheck_missing_on_focus(ctx);
        self.finish_missing_check();
        self.finish_indexes(ctx);
        self.update_folder_watch(ctx);
        self.finish_rename_job(ctx);
        self.finish_gain_jobs(ctx);
        self.finish_saves();
        self.request_index(self.library.selected, ctx);
        if let Some(playing) = &self.playing
            && let Some((list, _)) = self.library.locate(playing.id)
        {
            self.request_index(list, ctx);
        }
        if let Some(p) = self.playing.as_mut()
            && (p.sink.failed || p.sink.empty())
            && self
                .library
                .track_path(p.id)
                .is_some_and(jellyfin::is_entry)
            && (p.sink.failed || jellyfin::ended_early(p.duration, p.sink.get_pos()))
        {
            if !p.sink.failed || !p.sink.is_paused() {
                p.sink.pause();
                p.sink.failed = true;
                self.status = "Jellyfin playback interrupted. Press Play to reconnect.".into();
                self.sync_presence();
            }
        } else if self
            .playing
            .as_ref()
            .is_some_and(|playing| playing.sink.empty())
        {
            if self.playing_sent_track()
                || self
                    .playing
                    .as_ref()
                    .is_some_and(|p| self.sleep.at_end(p.id))
            {
                self.stop();
            } else {
                self.advance_automatic(ctx);
            }
        }
        self.poll_stream_title(ctx);
        if self.playing.as_ref().is_some_and(|p| !p.sink.is_paused()) {
            ctx.request_repaint_after(Duration::from_millis(200));
        } else if self.dialogs.discord_settings && self.library.discord_enabled {
            ctx.request_repaint_after(Duration::from_secs(1));
        }

        self.update_accent(ctx);
        let style = self.display_theme();
        ui::polish::set_liquid(ctx, !self.library.satin_only);
        ui::polish::configure(
            ctx,
            !self.library.flat_surfaces && !style.high_contrast && !style.is_xp(),
        );
        if let Some(message) = self.dialogs.services.embedded.poll(ctx) {
            self.show_notice(message);
        }
        if self.dialogs.services.embedded.ended
            && let Some(id) = self.dialogs.services.embedded.row
        {
            self.account_audio(true);
            #[cfg(windows)]
            let was_spotify = self.dialogs.services.embedded.spotify;
            let next = self.adjacent_embed_track(id, 1);
            self.dialogs.services.embedded.close();
            if let Some(next) = next {
                self.start(next, ctx);
            } else {
                #[cfg(windows)]
                if was_spotify {
                    self.dialogs.services.spotify_player.close();
                }
            }
        }
        self.sync_video_state();
        self.tick_levels(ctx);
        if self.fullscreen_video(ctx) {
            self.observe_lastfm();
            self.flush_volume(ctx);
            self.refresh_windows_controls();
            return;
        }
        if !self.library.flat_surfaces && !style.high_contrast && !style.is_xp() {
            let surface = ctx.style().visuals.panel_fill;
            ctx.layer_painter(egui::LayerId::background()).rect_filled(
                ctx.content_rect(),
                0.,
                surface.lerp_to_gamma(egui::Color32::BLACK, 0.24),
            );
        }
        self.header(ctx);
        self.sleep_window(ctx);

        self.duplicates_ui(ctx);

        let controls = match self.library.layout.controls {
            layout::Edge::Top => egui::TopBottomPanel::top("transport"),
            layout::Edge::Bottom => egui::TopBottomPanel::bottom("transport"),
        };
        controls.frame(desk_surface(ctx)).show(ctx, |ui| {
            ui::polish::band(ui, true);
            self.transport(ui, ctx);
            self.sleep_controls(ui);
        });
        self.status_overlay(ctx);

        {
            self.video_ui(ctx);
            if self.search_open()
                && (ctx.input(|i| {
                    i.key_pressed(egui::Key::Escape)
                        || i.modifiers.ctrl && i.key_pressed(egui::Key::F)
                }))
            {
                self.close_discovery();
            }
        }
        if self.lyrics_expanded {
            self.expanded_lyrics(ctx);
        } else if self.library.dock.is_some() && self.search_open() {
            self.discovery_panel(ctx);
        } else if self.library.dock.is_some() {
            self.dock_area(ctx);
        } else {
            let compact = self.compact_panels(ctx);
            let requested_sort = if (!compact && !self.sidebar_hidden)
                || (compact && self.dialogs.compact_panel == 1)
            {
                self.sidebar(ctx)
            } else {
                None
            };
            let video = self.dialogs.services.embedded.row.is_some();
            if !video && (!compact || self.dialogs.compact_panel == 2) {
                self.inspector(ctx);
            }
            if self.search_open() {
                self.discovery_panel(ctx);
            } else if self.dialogs.services.web_open {
                self.dialogs.services.browser_panel(ctx);
            } else if self.album_list.open {
                self.album_list_panel(ctx);
            } else {
                self.playlist_panel(ctx, requested_sort);
            }
        }

        self.dialogs(ctx);
        self.rename_dialog(ctx);
        self.convert_dialog(ctx);
        self.tool_dialog(ctx);
        self.abx_dialog(ctx);
        self.musicbrainz_dialog(ctx);
        self.rip_dialog(ctx);
        self.media_servers_window(ctx);
        self.dialogs.services.show(ctx);
        self.poll_music_services(ctx);
        self.poll_jellyfin(ctx);
        self.jellyfin_copy_window(ctx);
        // Decide after layout. Hidden dock tabs and narrow transports don't
        // draw the spectrum even when their settings are enabled.
        let visible = self.spectrum_pass == ctx.cumulative_pass_nr();
        if let Some(playing) = &self.playing {
            playing.sink.set_tap(
                visible
                    || (self.library.match_levels && self.dialogs.levels.needs_samples(playing.id)),
            );
        }
        if !visible && self.spectrum_at.take().is_some() {
            self.spectrum.clear();
        }
        if self.mini_player_open {
            self.mini_player(ctx);
        }
        self.refresh_gapless();
        self.preload_next(ctx);
        self.flush_volume(ctx);
        if !cfg!(windows) || ctx.cumulative_frame_nr() != 0 {
            self.refresh_windows_controls();
        }
        if let (Some(log), Some(started)) = (&mut self.frame_log, frame_started) {
            let _ = writeln!(
                log,
                "{},{}",
                self.frame_log_count,
                started.elapsed().as_micros()
            );
            self.frame_log_count += 1;
            if self.frame_log_count.is_multiple_of(120) {
                let _ = log.flush();
            }
        }
    }

    fn exit(&mut self) {
        self.account_audio(true);
        self.remote = None;
        self.dlna = None;
        self.observe_lastfm();
        if self.volume_changed {
            self.persist_library(false);
        }
        if let Some(playing) = &self.playing {
            self.save_playback(playing.sink.get_pos());
        }
        // Drain and join: graceful exit must never lose a queued snapshot or
        // the outcome of its final write. The window is gone, so persist any
        // failure to the diagnostic log instead of showing a status message.
        let (reports, panicked) = self.save_worker.finish();
        if panicked {
            crate::diagnostics::append_shutdown("Save worker stopped unexpectedly.");
        }
        for report in reports {
            if let Some(error) = report.error {
                crate::diagnostics::append_shutdown(&error);
            }
        }
        if let Some(stage) = self.dialogs.profile.ready.take() {
            if let Err(e) = profile::install(stage) {
                crate::diagnostics::append_shutdown(&format!("Profile import failed: {e}"));
            }
        } else if self.library.auto_install_enabled()
            && !credentials::sandboxed()
            && matches!(self.updater, update::State::Ready(_))
            && let Err(error) = self.updater.install(false)
        {
            crate::diagnostics::append_shutdown(&error);
        }
        if let Some(log) = &mut self.frame_log {
            let _ = log.flush();
        }
    }
}

fn desk_sections(ui: &mut egui::Ui, height: f32, center_width: f32) -> [egui::Ui; 3] {
    let (row, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        egui::Sense::hover(),
    );
    let edge = (row.width() - center_width).max(0.0) * 0.5;
    let stops = [
        row.left(),
        row.left() + edge,
        row.right() - edge,
        row.right(),
    ];
    std::array::from_fn(|index| {
        let rect = egui::Rect::from_min_max(
            egui::pos2(stops[index], row.top()),
            egui::pos2(stops[index + 1], row.bottom()),
        )
        .shrink2(egui::vec2(3.0, 0.0));
        let mut child = ui.new_child(egui::UiBuilder::new().id_salt(index).max_rect(rect));
        child.set_clip_rect(rect.intersect(ui.clip_rect()));
        child
    })
}

use ui::navigation::item as navigation_item;

fn desk_surface(ctx: &egui::Context) -> egui::Frame {
    let style = ctx.style();
    let visuals = &style.visuals;
    if ctx.data(|d| {
        d.get_temp::<bool>(egui::Id::new("desk finish"))
            .unwrap_or(false)
    }) {
        return egui::Frame::new()
            .fill(visuals.window_fill.lerp_to_gamma(visuals.panel_fill, 0.42))
            .corner_radius(9.)
            .outer_margin(egui::Margin::symmetric(4, 3))
            .inner_margin(egui::Margin::symmetric(11, 7));
    }
    egui::Frame::new()
        .fill(visuals.window_fill)
        .stroke(visuals.window_stroke)
        .inner_margin(egui::Margin::symmetric(11, 7))
}

fn sort_direction_button(ui: &mut egui::Ui, enabled: bool, descending: bool) -> bool {
    let response = ui
        .add_enabled(
            enabled,
            egui::Button::new("")
                .frame(false)
                .min_size(egui::vec2(22.0, ui.spacing().interact_size.y)),
        )
        .on_hover_text("Reverse sort order");
    let center = response.rect.center();
    let direction = if descending { -1.0 } else { 1.0 };
    let tip = center + egui::vec2(0.0, 4.0 * direction);
    let tint = if enabled {
        ui.visuals().text_color()
    } else {
        ui.visuals().weak_text_color()
    };
    let stroke = egui::Stroke::new(1.0_f32, tint);
    ui.painter()
        .line_segment([center - egui::vec2(0.0, 4.0 * direction), tip], stroke);
    for side in [-1.0, 1.0] {
        ui.painter().line_segment(
            [tip, tip + egui::vec2(side * 3.0, -3.0 * direction)],
            stroke,
        );
    }
    response.clicked()
}

/// Which entry of a playlist to start: random when shuffled, otherwise the
/// first entry of the visible sort order (or the first track if no view yet).
fn playlist_entry(len: usize, shuffle: bool, order: Option<&[usize]>) -> Option<usize> {
    if len == 0 {
        return None;
    }
    if shuffle {
        Some(rand::random_range(0..len))
    } else {
        Some(
            order
                .and_then(|entries| entries.first().copied())
                .unwrap_or(0),
        )
    }
}

#[cfg(test)]
mod track_edit_tests {
    use super::{TrackEdit, apply_track_edit};

    #[test]
    fn reorder_moves_a_row_before_the_target() {
        let mut items = vec!["A", "B", "C", "D"];
        // A onto C: the UI compensates to target index 1.
        apply_track_edit(&mut items, 0, TrackEdit::Reorder(1));
        assert_eq!(items, ["B", "A", "C", "D"]);
        apply_track_edit(&mut items, 3, TrackEdit::Reorder(0));
        assert_eq!(items, ["D", "B", "A", "C"]);
    }

    #[test]
    fn reorder_ignores_stale_indices() {
        let mut items = vec!["A", "B"];
        apply_track_edit(&mut items, 5, TrackEdit::Reorder(0));
        apply_track_edit(&mut items, 0, TrackEdit::Reorder(9));
        assert_eq!(items, ["B", "A"]);
    }
}

#[cfg(test)]
mod playlist_entry_tests {
    use super::playlist_entry;

    #[test]
    fn empty_playlist_has_no_entry() {
        assert_eq!(playlist_entry(0, false, None), None);
        assert_eq!(playlist_entry(0, true, None), None);
    }

    #[test]
    fn without_shuffle_uses_first_visible_entry() {
        assert_eq!(playlist_entry(5, false, Some(&[3, 1, 2])), Some(3));
        assert_eq!(playlist_entry(5, false, None), Some(0));
    }

    #[test]
    fn with_shuffle_stays_within_bounds() {
        for _ in 0..32 {
            assert!(playlist_entry(5, true, Some(&[3, 1, 2])).unwrap() < 5);
        }
    }
}

/// The favorites heart lives between the track number and the title.
fn favorite_column_rect(row: egui::Rect) -> egui::Rect {
    egui::Rect::from_min_max(
        egui::pos2(row.left() + 70.0, row.top()),
        egui::pos2(row.left() + 92.0, row.bottom()),
    )
}

#[derive(Clone, Copy, Default)]
pub(crate) struct RowFlags {
    pub running: bool,
    pub power_save: bool,
    pub active: bool,
    pub selected: bool,
    pub header: bool,
    pub youtube: bool,
    pub soundcloud: bool,
}

/// Elide to the column width before clipping the result to the scroll viewport.
fn playlist_text(
    ui: &egui::Ui,
    cell: egui::Rect,
    text: &str,
    align: egui::Align,
    color: egui::Color32,
) {
    if text.is_empty() || !cell.is_positive() || !ui.is_rect_visible(cell) {
        return;
    }
    let font = egui::TextStyle::Body.resolve(ui.style());
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(cell.width());
    let galley = ui.painter().layout_job(job);
    let bounds =
        egui::Align2([align, egui::Align::Center]).align_size_within_rect(galley.size(), cell);
    ui.painter()
        .with_clip_rect(cell)
        .galley(bounds.min, galley, color);
}

struct ArtistLinkStyle {
    font: egui::FontId,
    align: egui::Align,
}

/// Draw a clickable artist filter inside `rect`; returns true when clicked.
fn artist_filter_link(
    ui: &egui::Ui,
    rect: egui::Rect,
    label: &str,
    artist: &str,
    active: bool,
    id: egui::Id,
    style: ArtistLinkStyle,
) -> bool {
    if !rect.is_positive() || !ui.is_rect_visible(rect) {
        return false;
    }
    let color = if active {
        ui.visuals().selection.stroke.color
    } else {
        ui.visuals().weak_text_color()
    };
    let mut job = egui::text::LayoutJob::simple_singleline(label.to_owned(), style.font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width());
    let galley = ui.painter().layout_job(job);
    let text_size = egui::vec2(galley.size().x.min(rect.width()), rect.height());
    let bounds =
        egui::Align2([style.align, egui::Align::Center]).align_size_within_rect(text_size, rect);
    let painter = ui.painter().with_clip_rect(rect);
    let text = egui::Align2([style.align, egui::Align::Center])
        .align_size_within_rect(galley.size(), rect);
    let response = ui
        .interact(bounds, id, egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(format!("Filter: artist:{artist}\nClick again to remove"));
    let color = if response.hovered() {
        ui.visuals().selection.stroke.color
    } else {
        color
    };
    painter.galley_with_override_text_color(text.min, galley, color);
    if active || response.hovered() {
        painter.line_segment(
            [
                egui::pos2(bounds.left(), text.bottom() - 1.0),
                egui::pos2(bounds.right(), text.bottom() - 1.0),
            ],
            egui::Stroke::new(1.0_f32, color),
        );
    }
    response.clicked()
}

/// Horizontal ranges of the playlist columns inside a row.
pub(crate) struct ColumnLayout {
    pub number: (f32, f32),
    pub title: (f32, f32),
    pub time: (f32, f32),
    /// Visible custom columns: index into the column list, left, right.
    pub extras: Vec<(usize, f32, f32)>,
}

/// Custom columns take room from the title, which keeps at least 120 px;
/// the leftmost ones are dropped first when the window is narrow.
pub(crate) fn column_layout(
    ui: &egui::Ui,
    rect: egui::Rect,
    widths: impl DoubleEndedIterator<Item = f32> + ExactSizeIterator,
) -> ColumnLayout {
    let left = rect.left();
    // Leave room for an hours field and both gutters at the selected font size.
    let time_width = 14.0 + egui::TextStyle::Body.resolve(ui.style()).size * 4.1;
    let time_start = (rect.right() - time_width).max(left + 92.0);
    let count = widths.len();
    let mut title_end = time_start;
    let mut extras = Vec::new();
    for (offset, width) in widths.rev().enumerate() {
        if title_end - width < left + 92.0 + 120.0 {
            break;
        }
        extras.push((count - 1 - offset, title_end - width, title_end));
        title_end -= width;
    }
    extras.reverse();
    ColumnLayout {
        number: (left + 22.0, left + 70.0),
        title: (left + 92.0, title_end),
        time: (time_start, rect.right()),
        extras,
    }
}
fn music_source_icon(cell: egui::Rect, title_width: f32) -> Option<egui::Rect> {
    if cell.width() < 40. || cell.height() < 14. {
        return None;
    }
    let x = (cell.left() + title_width + 7.).min(cell.right() - 14.);
    Some(egui::Rect::from_center_size(
        egui::pos2(x + 7., cell.center().y),
        egui::Vec2::splat(14.),
    ))
}

#[test]
fn music_source_stays_after_title_and_inside_column() {
    let cell = egui::Rect::from_min_size(egui::pos2(130., 20.), egui::vec2(120., 30.));
    let icon = music_source_icon(cell, 53.).unwrap();
    assert_eq!(icon.left(), cell.left() + 60.);
    assert_eq!(icon.center().y, cell.center().y);
    assert!(cell.contains_rect(music_source_icon(cell, 500.).unwrap()));
    assert!(music_source_icon(cell.shrink(41.), 0.).is_none());
}

/// `artist` carries the value and whether its filter clause is already active.
/// `extra` holds the custom columns (text, width, right-aligned) drawn
/// between title and time. The returned bool is true when the artist link was
/// clicked.
#[allow(clippy::too_many_arguments)]
fn playlist_columns(
    ui: &mut egui::Ui,
    height: f32,
    text: [&str; 4],
    extra: &[(String, f32, bool)],
    flags: RowFlags,
    tooltip: Option<&std::path::Path>,
    artwork: Option<Option<egui::TextureId>>,
    artist: Option<(&str, bool)>,
) -> (egui::Response, bool) {
    use egui::{Align, Rect, Sense, pos2, vec2};
    let spotify = tooltip.is_some_and(services::web_track);
    let mut artist_clicked = false;
    let sense = if flags.header {
        Sense::hover()
    } else {
        Sense::click()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), sense);
    if !flags.header {
        // The row is painted, not built from widgets; name it for screen
        // readers (and the headless UI tests) after its number and title.
        response.widget_info(|| {
            let name = format!(
                "{} {}{}",
                text[1],
                text[2],
                if spotify {
                    " · Spotify"
                } else if flags.soundcloud {
                    " · SoundCloud"
                } else if flags.youtube {
                    " · YouTube Music"
                } else {
                    ""
                }
            );
            egui::WidgetInfo::selected(
                egui::WidgetType::SelectableLabel,
                ui.is_enabled(),
                flags.selected,
                name.trim(),
            )
        });
    }
    let painter = ui.painter();
    let polished = ui::polish::enabled(ui);
    if !flags.header {
        let v = ui.visuals();
        if flags.active || flags.selected {
            painter.rect_filled(
                rect,
                if polished { 7. } else { 0. },
                if flags.active {
                    v.selection.bg_fill
                } else {
                    v.widgets.hovered.weak_bg_fill
                },
            );
            if flags.active {
                if polished {
                    ui::polish::rim(ui, rect, 7., 24);
                }
                painter.rect_filled(
                    if polished {
                        Rect::from_center_size(
                            rect.left_center() + vec2(3., 0.),
                            vec2(2., rect.height() * 0.55),
                        )
                    } else {
                        Rect::from_min_size(rect.min + vec2(0., 3.), vec2(3., rect.height() - 6.))
                    },
                    1.,
                    v.selection.stroke.color,
                );
            }
        } else if polished {
            let t = ui::navigation::hover(ui, &response);
            if t > 0. {
                painter.rect_filled(
                    rect,
                    7.,
                    v.widgets.hovered.weak_bg_fill.gamma_multiply(t * 0.58),
                );
            }
        } else if response.hovered() {
            painter.rect_filled(
                rect,
                3.,
                v.widgets.hovered.weak_bg_fill.gamma_multiply(0.55),
            );
        }
    }
    if !polished || flags.header {
        painter.hline(rect.x_range(), rect.bottom(), ui.visuals().window_stroke);
    }
    let left = rect.left();
    let layout = column_layout(ui, rect, extra.iter().map(|(_, width, _)| *width));
    let (title_end, time_start) = (layout.title.1, layout.time.0);
    let boundaries = [
        left,
        left + 22.0,
        left + 70.0,
        left + 92.0,
        time_start,
        rect.right(),
    ];
    let color = if flags.header {
        ui.visuals().weak_text_color()
    } else if flags.active {
        ui.visuals().selection.stroke.color
    } else {
        ui.visuals().text_color()
    };
    for &(index, start, end) in &layout.extras {
        let (content, _, right) = &extra[index];
        let cell = Rect::from_min_max(
            pos2(start + 7.0, rect.top()),
            pos2(end - 7.0, rect.bottom()),
        );
        let align = if *right { Align::Max } else { Align::Min };
        playlist_text(ui, cell, content, align, color);
    }
    for (column, content) in text.into_iter().enumerate() {
        // Skip the heart gap reserved between number and title.
        let start = if column >= 2 { column + 1 } else { column };
        if boundaries[start + 1] <= boundaries[start] {
            continue;
        }
        let end = if column == 2 {
            title_end
        } else {
            boundaries[start + 1]
        };
        let clip = Rect::from_min_max(
            pos2(boundaries[start], rect.top()),
            pos2(end, rect.bottom()),
        );
        if column == 0 && flags.active && polished {
            let c = clip.center() + vec2(1., 0.);
            let animated = flags.running && ui.style().animation_time > 0.;
            let phase = if animated {
                ui.input(|i| (i.time % 30.) as f32) * 7.
            } else {
                0.
            };
            for (i, h) in [5., 10., 7.].into_iter().enumerate() {
                let height = if animated {
                    8. + 4. * (phase * (1. + i as f32 * 0.25) + i as f32 * 2.).sin()
                } else {
                    h
                };
                painter.rect_filled(
                    Rect::from_center_size(c + vec2(i as f32 * 4. - 4., 0.), vec2(2., height)),
                    1.,
                    color,
                );
            }
            if animated
                && ui.is_rect_visible(clip)
                && !ui.input(|i| i.viewport().minimized.unwrap_or(false))
            {
                if flags.power_save {
                    ui.ctx()
                        .request_repaint_after(Duration::from_secs_f64(1. / 30.));
                } else {
                    ui.ctx().request_repaint();
                }
            }
            continue;
        }
        let x = boundaries[start] + 7.0;
        let x = if column == 2
            && let Some(texture) = artwork
        {
            let size = (height - 4.0).min(28.0);
            let cover =
                Rect::from_min_size(pos2(x, rect.center().y - size * 0.5), vec2(size, size));
            if !flags.header {
                let p = painter.with_clip_rect(clip);
                if let Some(texture) = texture {
                    egui::Image::new((texture, cover.size()))
                        .corner_radius(if polished { 4. } else { 0. })
                        .paint_at(ui, cover);
                } else if polished {
                    ui::polish::print_cover(&p, cover, content);
                } else {
                    p.rect_filled(cover, 2, ui.visuals().widgets.inactive.bg_fill);
                }
            }
            x + size + 6.0
        } else {
            x
        };
        let cell = Rect::from_min_max(pos2(x, rect.top()), pos2(clip.right() - 7.0, rect.bottom()));
        if column == 2 && (artist.is_some() || spotify || flags.youtube || flags.soundcloud) {
            let font = egui::TextStyle::Body.resolve(ui.style());
            let max_link = if artist.is_some() {
                (cell.width() * 0.35).clamp(12., 240.)
            } else {
                0.
            };
            let link_rect = Rect::from_min_max(
                pos2(cell.right() - max_link, cell.top()),
                pos2(cell.right(), cell.bottom()),
            );
            let gap = if artist.is_some() { 10. } else { 0. };
            let title_cell = Rect::from_min_max(
                cell.min,
                pos2((link_rect.left() - gap).max(cell.left()), cell.bottom()),
            );
            let badge = (spotify || flags.youtube || flags.soundcloud)
                && music_source_icon(title_cell, 0.).is_some();
            let mut title_job =
                egui::text::LayoutJob::simple_singleline(content.to_owned(), font.clone(), color);
            title_job.wrap = egui::text::TextWrapping::truncate_at_width(
                (title_cell.width() - if badge { 21. } else { 0. }).max(0.),
            );
            let title_galley = ui.painter().layout_job(title_job);
            let title_bounds =
                egui::Align2::LEFT_CENTER.align_size_within_rect(title_galley.size(), cell);
            if badge && let Some(icon) = music_source_icon(title_cell, title_galley.size().x) {
                let center = icon.center();
                let p = painter.with_clip_rect(title_cell);
                let accent = ui.visuals().selection.stroke.color;
                if spotify {
                    let ink = if accent.intensity() > 0.57 {
                        egui::Color32::BLACK
                    } else {
                        egui::Color32::WHITE
                    };
                    p.circle_filled(center, 7., accent);
                    for i in 0..3 {
                        let y = i as f32 * 2.35 - 2.1;
                        let w = 4.4 - i as f32 * 0.55;
                        p.add(egui::Shape::line(
                            vec![
                                center + vec2(-w, y),
                                center + vec2(-1., y - 0.55),
                                center + vec2(1.7, y - 0.3),
                                center + vec2(w, y + 0.65),
                            ],
                            egui::Stroke::new(1.4 - i as f32 * 0.16, ink),
                        ));
                    }
                } else if flags.soundcloud {
                    for (i, h) in [1.4, 2.4, 3.8, 3.1].iter().enumerate() {
                        let x = center.x - 6.5 + i as f32 * 1.7;
                        p.line_segment(
                            [pos2(x, center.y + 4. - 2. * h), pos2(x, center.y + 4.)],
                            egui::Stroke::new(1.15_f32, accent),
                        );
                    }
                    p.circle_filled(center + vec2(1.65, -0.35), 3.65, accent);
                    p.circle_filled(center + vec2(4.85, 1.65), 2.35, accent);
                    p.rect_filled(
                        Rect::from_min_max(center + vec2(-0.9, 0.), center + vec2(5., 4.)),
                        0.,
                        accent,
                    );
                } else {
                    let ink = if accent.intensity() > 0.57 {
                        egui::Color32::BLACK
                    } else {
                        egui::Color32::WHITE
                    };
                    p.circle_filled(center, 7., accent);
                    p.circle_stroke(center, 4.7, egui::Stroke::new(0.85_f32, ink));
                    p.add(egui::Shape::convex_polygon(
                        vec![
                            center + vec2(-1.45, -2.55),
                            center + vec2(2.6, 0.),
                            center + vec2(-1.45, 2.55),
                        ],
                        ink,
                        egui::Stroke::NONE,
                    ));
                }
            }
            ui.painter()
                .with_clip_rect(cell)
                .galley(title_bounds.min, title_galley, color);
            let Some((name, active)) = artist else {
                continue;
            };
            artist_clicked = artist_filter_link(
                ui,
                link_rect,
                name,
                name,
                active,
                response.id.with("artist-filter"),
                ArtistLinkStyle {
                    font,
                    align: Align::Max,
                },
            );
            continue;
        }
        playlist_text(
            ui,
            cell,
            content,
            if column == 1 || column == 3 {
                Align::Max
            } else {
                Align::Min
            },
            color,
        );
    }
    let response = if spotify {
        response.on_hover_text("Spotify")
    } else if flags.soundcloud {
        response.on_hover_text("SoundCloud")
    } else if flags.youtube {
        response.on_hover_text("YouTube Music")
    } else if let Some(path) = tooltip {
        response.on_hover_ui(|ui| {
            ui.label(path.display().to_string());
        })
    } else {
        response
    };
    (response, artist_clicked)
}

fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.2} {}", UNITS[unit])
    }
}

fn cover_image(bytes: &[u8]) -> Option<image::RgbaImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    Some(reader.decode().ok()?.thumbnail(600, 600).into_rgba8())
}

#[derive(Clone, Copy)]
enum Icon {
    Layout,
    Lyrics,
    MiniPlayer,
    Stop,
    Play,
    Pause,
    Previous,
    Next,
    Shuffle,
}

const PLAYBACK_HEIGHT: f32 = 36.0;

// Snap the circle and both bars to the same physical pixel grid. Rounding
// each half-pixel edge independently shifts the pause glyph to the right.
fn playback_center(center: egui::Pos2, scale: f32) -> egui::Pos2 {
    egui::pos2((center.x * scale).round(), (center.y * scale).round()) / scale
}

fn pause_bars(center: egui::Pos2, scale: f32) -> [egui::Rect; 2] {
    let width = (2.0 * scale).round().max(1.0);
    let half_gap = (1.5 * scale).round().max(1.0);
    let half_height = (5.0 * scale).round().max(1.0);
    [-1.0, 1.0].map(|side| {
        let offset = side * (half_gap + width * 0.5);
        egui::Rect::from_center_size(
            center + egui::vec2(offset, 0.0) / scale,
            egui::vec2(width, 2.0 * half_height) / scale,
        )
    })
}

#[test]
fn pause_bars_are_pixel_aligned_and_centered() {
    for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
        let center = playback_center(egui::pos2(42.5, 26.25), scale);
        let [left, right] = pause_bars(center, scale);
        for bar in [left, right] {
            for edge in [bar.left(), bar.right(), bar.top(), bar.bottom()] {
                assert!((edge * scale - (edge * scale).round()).abs() < 0.001);
            }
            assert!((bar.center().y - center.y).abs() < 0.001);
        }
        assert!(((left.left() + right.right()) * 0.5 - center.x).abs() < 0.001);
        assert!((left.width() - right.width()).abs() < 0.001);
    }
}

fn icon(ui: &mut egui::Ui, icon: Icon, label: &str, enabled: bool, selected: bool) -> bool {
    use egui::{Rect, Shape, Stroke, vec2};
    let main = matches!(icon, Icon::Play | Icon::Pause);
    let response = ui
        .add_enabled(
            enabled,
            egui::Button::new("")
                .frame(false)
                .selected(selected)
                .min_size(if main {
                    vec2(PLAYBACK_HEIGHT, PLAYBACK_HEIGHT)
                } else {
                    vec2(27., 28.)
                }),
        )
        .on_hover_text(label);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    let accent = ui.visuals().selection.stroke.color;
    let hover = ui.ctx().animate_bool_with_time(
        response.id.with("hover"),
        response.hovered() && enabled,
        ui.style().animation_time,
    );
    let center = response.rect.center();
    let scale = ui.ctx().pixels_per_point();
    let center = if main {
        playback_center(center, scale)
    } else {
        center
    };
    if main && enabled {
        let radius = if response.is_pointer_button_down_on() {
            14.5
        } else {
            16. + hover
        };
        if ui::polish::enabled(ui) {
            ui::polish::disc(ui, center, radius, accent, hover);
        } else {
            ui.painter().circle_filled(center, radius, accent);
        }
    } else if hover > 0.0 || selected {
        let fill = ui.visuals().widgets.hovered.bg_fill;
        ui.painter().rect_filled(
            response.rect,
            5.0,
            fill.gamma_multiply(if selected { 1.0 } else { hover }),
        );
    }
    let color = if main && enabled {
        if accent.intensity() > 0.57 {
            egui::Color32::BLACK
        } else {
            egui::Color32::WHITE
        }
    } else if enabled && selected {
        accent
    } else if enabled {
        ui.visuals().text_color()
    } else {
        ui.visuals().weak_text_color().gamma_multiply(0.55)
    };
    let stroke = Stroke::new(1.5_f32, color);
    let rect = |x, y, w, h| {
        ui.painter().rect_filled(
            Rect::from_center_size(center + vec2(x, y), vec2(w, h)),
            0.5,
            color,
        )
    };
    let triangle = |x: f32, sign: f32| {
        ui.painter().add(Shape::convex_polygon(
            vec![
                center + vec2(x - sign * 4.0, -5.0),
                center + vec2(x + sign * 4.5, 0.0),
                center + vec2(x - sign * 4.0, 5.0),
            ],
            color,
            Stroke::NONE,
        ))
    };
    let line = |a, b| ui.painter().line_segment([center + a, center + b], stroke);
    match icon {
        Icon::Layout => {
            ui.painter().rect_stroke(
                Rect::from_center_size(center, vec2(16.0, 12.0)),
                2.0,
                stroke,
                egui::StrokeKind::Inside,
            );
            line(vec2(-2.0, -6.0), vec2(-2.0, 6.0));
            line(vec2(-2.0, 0.0), vec2(8.0, 0.0));
        }
        Icon::Lyrics => {
            for (y, width) in [(-4.0, 6.0), (0.0, 3.0), (4.0, 5.0)] {
                line(vec2(-6.0, y), vec2(width, y));
            }
        }
        Icon::MiniPlayer => {
            ui.painter().rect_stroke(
                Rect::from_center_size(center, vec2(16.0, 12.0)),
                2.0,
                stroke,
                egui::StrokeKind::Inside,
            );
            rect(3.0, 2.0, 6.0, 4.0);
        }
        Icon::Stop => {
            rect(0.0, 0.0, 10.0, 10.0);
        }
        Icon::Play | Icon::Pause if enabled && ui::polish::enabled(ui) => {
            let t = ui.ctx().animate_bool_with_time(
                response.id.with("paused glyph"),
                matches!(icon, Icon::Pause),
                ui.style().animation_time.min(0.15),
            );
            if t == 0. {
                triangle(0., 1.);
            } else {
                for (i, bar) in pause_bars(center, scale).into_iter().enumerate() {
                    let from = if i == 0 {
                        [-4., 0., 5., 2.65]
                    } else {
                        [0., 4.5, 2.65, 0.]
                    };
                    let left = egui::lerp(center.x + from[0]..=bar.left(), t);
                    let right = egui::lerp(center.x + from[1]..=bar.right(), t);
                    let a = egui::lerp(from[2]..=bar.height() / 2., t);
                    let b = egui::lerp(from[3]..=bar.height() / 2., t);
                    if t >= 1. {
                        ui.painter().rect_filled(bar, 0.5, color);
                    } else {
                        ui.painter().add(Shape::convex_polygon(
                            vec![
                                egui::pos2(left, center.y - a),
                                egui::pos2(right, center.y - b),
                                egui::pos2(right, center.y + b),
                                egui::pos2(left, center.y + a),
                            ],
                            color,
                            Stroke::NONE,
                        ));
                    }
                }
            }
        }
        Icon::Play => {
            triangle(0.0, 1.0);
        }
        Icon::Pause => {
            for bar in pause_bars(center, scale) {
                ui.painter().rect_filled(bar, 0.5, color);
            }
        }
        Icon::Previous => {
            rect(-5.0, 0.0, 1.6, 10.0);
            triangle(1.0, -1.0);
        }
        Icon::Next => {
            triangle(-1.0, 1.0);
            rect(5.0, 0.0, 1.6, 10.0);
        }
        Icon::Shuffle => {
            for sign in [-1.0, 1.0] {
                let y = 4.0 * sign;
                line(vec2(-6.0, -y), vec2(-3.0, -y));
                line(vec2(-3.0, -y), vec2(3.0, y));
                line(vec2(3.0, y), vec2(7.0, y));
                line(vec2(7.0, y), vec2(4.5, y - 2.0));
                line(vec2(7.0, y), vec2(4.5, y + 2.0));
            }
        }
    }
    response.clicked()
}

fn volume_slider(ui: &mut egui::Ui, volume: &mut f32) -> egui::Response {
    let mut response = ui.add_sized(
        egui::vec2(190.0, ui.spacing().interact_size.y),
        egui::Slider::new(volume, 0.0..=1.0)
            .text("Volume")
            .custom_formatter(|value, decimals| {
                let mut label = egui::emath::format_with_decimals_in_range(value, decimals);
                // Wheel steps can leave a value just below 1 that still rounds to 1.000.
                if let Some((whole @ ("0" | "1"), fractional)) = label.split_once('.')
                    && fractional.bytes().all(|digit| digit == b'0')
                {
                    label.truncate(whole.len());
                }
                label
            }),
    );
    volume_wheel(ui, volume, &mut response);
    response
}

struct VolumeResponse {
    response: egui::Response,
    speaker_clicked: bool,
}

fn desk_volume(ui: &mut egui::Ui, volume: &mut f32, is_muted: bool) -> VolumeResponse {
    use egui::{Align2, Sense, Stroke, pos2, vec2};

    let (label, label_response) = ui.allocate_exact_size(vec2(35.0, 24.0), Sense::hover());
    let slider = ui
        .scope(|ui| {
            ui.spacing_mut().slider_width = (ui.available_width() - 25.0).clamp(52.0, 85.0);
            ui.spacing_mut().interact_size.y = 20.0;
            // Keep egui's mouse and keyboard handling; paint the compact track separately.
            ui.set_opacity(0.0);
            ui.add(
                egui::Slider::new(volume, 0.0..=1.0)
                    .show_value(false)
                    .step_by(0.01)
                    .handle_shape(egui::style::HandleShape::Circle),
            )
        })
        .inner;
    let (speaker, speaker_response) = ui.allocate_exact_size(vec2(16.0, 20.0), Sense::click());
    let mut response = slider
        .clone()
        .union(label_response)
        .union(speaker_response.clone())
        .on_hover_text(if is_muted {
            "Unmute"
        } else {
            "Mute · scroll to adjust"
        });
    volume_wheel(ui, volume, &mut response);

    let mut accent = ui.visuals().selection.stroke.color;
    let muted = ui.visuals().weak_text_color();
    if !response.enabled() {
        accent = muted;
    }
    let painter = ui.painter();
    painter.text(
        label.right_center(),
        Align2::RIGHT_CENTER,
        format!("{:.0}%", *volume * 100.0),
        egui::TextStyle::Small.resolve(ui.style()),
        ui.visuals().text_color(),
    );
    let track = slider.rect.x_range().shrink(slider.rect.height() / 2.5);
    let y = slider.rect.center().y;
    let knob = pos2(egui::lerp(track, *volume), y);
    painter.hline(
        track,
        y,
        Stroke::new(3.0_f32, ui.visuals().window_stroke.color),
    );
    if *volume > 0.0 && !is_muted {
        painter.hline(track.min..=knob.x, y, Stroke::new(3.0_f32, accent));
    }
    painter.circle_filled(
        knob,
        if slider.hovered() || slider.dragged() {
            4.5
        } else {
            3.5
        },
        accent,
    );
    if slider.has_focus() {
        painter.circle_stroke(knob, 6.0, Stroke::new(1.0_f32, accent));
    }

    let center = speaker.center();
    let outline = [
        (-6.0, -2.0),
        (-3.0, -2.0),
        (0.0, -5.0),
        (0.0, 5.0),
        (-3.0, 2.0),
        (-6.0, 2.0),
        (-6.0, -2.0),
    ];
    painter.add(egui::Shape::line(
        outline
            .into_iter()
            .map(|(x, y)| center + vec2(x, y))
            .collect(),
        Stroke::new(1.0_f32, muted),
    ));
    if *volume > 0.0 && !is_muted {
        painter.add(egui::Shape::line(
            vec![
                center + vec2(3.0, -3.0),
                center + vec2(5.0, 0.0),
                center + vec2(3.0, 3.0),
            ],
            Stroke::new(1.0_f32, muted),
        ));
    }
    if is_muted {
        painter.line_segment(
            [center + vec2(-7.0, -7.0), center + vec2(7.0, 7.0)],
            Stroke::new(1.6_f32, ui.visuals().text_color()),
        );
    }
    VolumeResponse {
        response,
        speaker_clicked: speaker_response.clicked(),
    }
}

fn volume_wheel(ui: &egui::Ui, volume: &mut f32, response: &mut egui::Response) {
    if response.enabled() && response.hovered() {
        let steps: f32 = ui.input(|input| {
            input
                .events
                .iter()
                .filter_map(|event| match event {
                    egui::Event::MouseWheel { unit, delta, .. } => Some(match unit {
                        egui::MouseWheelUnit::Point => delta.y / 24.0,
                        egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => delta.y,
                    }),
                    _ => None,
                })
                .sum()
        });
        let adjusted = (*volume + steps * 0.02).clamp(0.0, 1.0);
        if adjusted != *volume {
            *volume = adjusted;
            response.mark_changed();
            ui.ctx().request_repaint();
        }
    }
}

fn seek_bar(
    ui: &mut egui::Ui,
    elapsed: Duration,
    duration: Duration,
    waveform: Option<&[u8]>,
) -> Option<Duration> {
    use egui::{Align2, CursorIcon, FontId, PointerButton, Sense, vec2};

    let height = if waveform.is_some() { 20.0 } else { 14.0 };
    let (rect, response) = ui.allocate_exact_size(
        vec2(ui.available_width().max(1.0), height),
        Sense::click_and_drag(),
    );
    let rail = if waveform.is_some() {
        rect.shrink2(vec2(38.0, 1.0))
    } else {
        rect.shrink2(vec2(38.0, (height - 3.0) * 0.5))
    };
    let position = response.interact_pointer_pos().map(|pointer| {
        let fraction = ((pointer.x - rail.left()) / rail.width().max(1.0)).clamp(0.0, 1.0);
        duration.mul_f64(f64::from(fraction))
    });
    let button = PointerButton::Primary;
    let commit = response.clicked_by(button) || response.drag_stopped_by(button);
    let preview = if commit || response.dragged_by(button) {
        position.unwrap_or(elapsed)
    } else {
        elapsed
    };
    let fraction = (preview.as_secs_f64() / duration.as_secs_f64()).clamp(0.0, 1.0) as f32;
    let painter = ui.painter();
    if let Some(peaks) = waveform {
        draw_waveform(
            painter,
            rail,
            peaks,
            fraction,
            ui.visuals().selection.stroke.color,
            ui.visuals().weak_text_color().gamma_multiply(0.55),
        );
    } else {
        painter.rect_filled(rail, 2.0, ui.visuals().window_stroke.color);
    }
    if waveform.is_none() && fraction > 0.0 {
        let mut fill = rail;
        fill.max.x = rail.left() + rail.width() * fraction;
        painter.rect_filled(fill, 2.0, ui.visuals().selection.stroke.color);
    }
    if response.hovered() || response.dragged() || response.has_focus() {
        painter.circle_filled(
            egui::pos2(rail.left() + rail.width() * fraction, rail.center().y),
            4.5,
            ui.visuals().selection.stroke.color,
        );
    }
    painter.text(
        rect.left_center(),
        Align2::LEFT_CENTER,
        time(preview),
        FontId::proportional(10.5),
        ui.visuals().weak_text_color(),
    );
    painter.text(
        rect.right_center(),
        Align2::RIGHT_CENTER,
        time(duration),
        FontId::proportional(10.5),
        ui.visuals().weak_text_color(),
    );
    if let Some(mouse) = response
        .hover_pos()
        .filter(|m| rail.x_range().contains(m.x))
    {
        let t = ((mouse.x - rail.left()) / rail.width().max(1.)).clamp(0., 1.);
        let at = duration.mul_f64(f64::from(t));
        let color = ui.visuals().text_color();
        painter.vline(
            mouse.x,
            rail.top() - 3.0..=rail.bottom() + 3.,
            egui::Stroke::new(1.0_f32, color),
        );
        let hint =
            egui::Rect::from_center_size(egui::pos2(mouse.x, rail.top() - 16.), vec2(60., 21.));
        let front = ui
            .ctx()
            .layer_painter(egui::LayerId::new(egui::Order::Tooltip, response.id));
        front.rect_filled(hint, 5., color);
        front.text(
            hint.center(),
            Align2::CENTER_CENTER,
            time(at),
            FontId::proportional(11.5),
            ui.visuals().panel_fill,
        );
    }
    response.on_hover_cursor(CursorIcon::PointingHand);
    if commit { position } else { None }
}

/// Mirrored peak bars, 2 px wide with a 1 px gap; the played part in `played`.
fn draw_waveform(
    painter: &egui::Painter,
    rail: egui::Rect,
    peaks: &[u8],
    fraction: f32,
    played: egui::Color32,
    rest: egui::Color32,
) {
    const STEP: f32 = 3.0;
    if peaks.is_empty() {
        return;
    }
    // Quiet recordings still fill the bar: scale to the loudest peak.
    let loudest = f32::from(peaks.iter().copied().max().unwrap_or(0).max(1));
    let columns = (rail.width() / STEP).floor().max(1.0) as usize;
    let split = rail.left() + rail.width() * fraction;
    for column in 0..columns {
        let first = (column * peaks.len() / columns).min(peaks.len() - 1);
        let end = ((column + 1) * peaks.len() / columns).clamp(first + 1, peaks.len());
        let peak = f32::from(peaks[first..end].iter().copied().max().unwrap_or(0)) / loudest;
        let x = rail.left() + column as f32 * STEP;
        let bar = egui::Rect::from_center_size(
            egui::pos2(x + 1.0, rail.center().y),
            egui::vec2(2.0, (peak * rail.height()).max(1.0)),
        );
        painter.rect_filled(bar, 0.0, if x + 1.0 <= split { played } else { rest });
    }
}

fn time(duration: Duration) -> String {
    let seconds = duration.as_secs();
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn apply_ui_chrome(ctx: &egui::Context, theme: theme::Theme) {
    ctx.set_visuals(theme.visuals());
    ctx.style_mut(|style| {
        let (item_spacing, button_padding, interact_height) = match theme.density {
            theme::Density::Compact => (6.0, egui::vec2(8.0, 3.0), 27.0),
            theme::Density::Comfortable => (7.0, egui::vec2(9.0, 4.0), 28.0),
            theme::Density::Relaxed => (11.0, egui::vec2(12.0, 7.0), 36.0),
        };
        let scale = f32::from(theme.font_scale_percent.clamp(85, 135)) / 100.0;
        style.spacing.item_spacing = egui::vec2(item_spacing, item_spacing);
        style.spacing.button_padding = button_padding;
        style.spacing.interact_size = egui::vec2(34.0, interact_height);
        style.spacing.slider_rail_height = 5.0;
        style.spacing.window_margin = egui::Margin::symmetric(10, 10);
        style.spacing.menu_margin = egui::Margin::symmetric(7, 7);
        style.spacing.scroll.bar_width = 10.0;
        style.spacing.scroll.handle_min_length = 28.0;
        style.text_styles.insert(
            egui::TextStyle::Small,
            egui::FontId::proportional(11.0 * scale),
        );
        style.text_styles.insert(
            egui::TextStyle::Body,
            egui::FontId::proportional(13.5 * scale),
        );
        style.text_styles.insert(
            egui::TextStyle::Button,
            egui::FontId::proportional(13.0 * scale),
        );
        style.text_styles.insert(
            egui::TextStyle::Heading,
            egui::FontId::proportional(18.0 * scale),
        );
    });
}

/// Optional timing of milestones before and during the first GUI frame.
/// Retain the samples until shutdown so logging never delays the first paint.
struct StartupTrace {
    start: Instant,
    marks: Vec<(&'static str, Duration)>,
}
impl StartupTrace {
    fn mark(&mut self, stage: &'static str) {
        self.marks.push((stage, self.start.elapsed()));
    }
}
impl Drop for StartupTrace {
    fn drop(&mut self) {
        if let Ok(mut f) =
            std::fs::File::create(paths::data_dir().folder.join("startup-timing.csv"))
        {
            let _ = writeln!(f, "stage,micros");
            for (stage, elapsed) in &self.marks {
                let _ = writeln!(f, "{stage},{}", elapsed.as_micros());
            }
        }
    }
}

fn main() -> eframe::Result {
    let entered = Instant::now();
    #[cfg(windows)]
    update::windows::startup();
    // The player also runs as the host process of a CLAP plugin.
    if let Some(code) = audio::clap::child_main() {
        std::process::exit(code);
    }
    diagnostics::install();
    // Start disk reads while eframe creates the window and graphics context.
    let data = paths::data_dir();
    let mut trace = (data.portable && std::env::var_os("RUST_PLAYER_STARTUP_TIMING").is_some())
        .then(|| StartupTrace {
            start: entered,
            marks: Vec::new(),
        });
    // Build the default font set independently of both the graphics driver and
    // the profile. A custom face still comes from the user's saved settings.
    let defaults = std::thread::Builder::new()
        .name("startup-fonts".into())
        .spawn(fonts::defaults);
    let load = move || load_startup(&data.folder.join("library.json"));
    let startup = std::thread::Builder::new()
        .name("library-startup".into())
        .spawn(load);
    let viewport = egui::ViewportBuilder::default()
        .with_icon(branding::startup_icon(&paths::data_dir().folder))
        // Windows draws its own title bar; other systems keep their window frame.
        .with_decorations(!cfg!(windows))
        .with_inner_size([1120.0, 680.0])
        .with_min_inner_size([680.0, 420.0]);
    #[cfg(feature = "ui-capture")]
    let viewport = if data.portable
        && std::env::var_os("RUST_PLAYER_CAPTURE").is_some()
        && let Some(pos) = ui::capture::position()
    {
        viewport.with_position(pos)
    } else {
        viewport
    };
    let options = eframe::NativeOptions {
        #[cfg(windows)]
        vsync: false,
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "Rust Player",
        options,
        Box::new(move |creation| {
            if let Some(t) = &mut trace {
                t.mark("graphics_ready");
            }
            let files = startup
                .ok()
                .and_then(|worker| worker.join().ok())
                .unwrap_or_else(load);
            if let Some(t) = &mut trace {
                t.mark("library_joined");
            }
            let mut player = Player::from_files(
                &creation.egui_ctx,
                &data.folder,
                data.problem.clone(),
                files,
            );
            if let Some(t) = &mut trace {
                t.mark("player_created");
            }
            player.startup_files = file_assoc::startup_paths();
            #[cfg(not(windows))]
            player.start_device_monitor(&creation.egui_ctx);
            player.taskbar = taskbar::Taskbar::new(creation, &creation.egui_ctx);
            player.apply_brand_icon(&creation.egui_ctx, false);
            player.window_chrome = window_chrome::NativeChrome::new(creation);
            #[cfg(windows)]
            if let Some(chrome) = &player.window_chrome {
                chrome.restore_placement(&data.folder, &creation.egui_ctx);
            }
            #[cfg(not(windows))]
            {
                player.media_keys = media_keys::MediaKeys::new(creation, &creation.egui_ctx);
            }
            apply_ui_chrome(&creation.egui_ctx, player.library.theme);
            if let Some(t) = &mut trace {
                t.mark("native_ready");
            }
            let mut font_set = defaults
                .ok()
                .and_then(|job| job.join().ok())
                .unwrap_or_else(fonts::defaults);
            if let Some(path) = player.library.font.as_deref()
                && let Err(error) = fonts::add_custom(&mut font_set, path)
            {
                player.status = format!("Could not load saved font: {error}");
            }
            creation.egui_ctx.set_fonts(font_set);
            if let Some(t) = &mut trace {
                t.mark("fonts_ready");
            }
            player.startup_trace = trace;
            Ok(Box::new(player))
        }),
    )
}
