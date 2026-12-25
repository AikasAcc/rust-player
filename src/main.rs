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
mod player;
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
