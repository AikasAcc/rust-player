use lofty::{file::TaggedFileExt, prelude::Accessor, tag::ItemKey};
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

/// Service IDs are case-sensitive even on Windows. The same song may have
/// different artwork or metadata when played from search and from a playlist.
pub(crate) fn song_identity(path: &Path) -> String {
    if let Some(url) = path
        .to_str()
        .filter(|s| s.starts_with("https://music-service.invalid/"))
    {
        let url = url.split('#').next().unwrap_or(url);
        return url.split("?art=").next().unwrap_or(url).into();
    }
    path_key(path)
}

/// Normalized key used by every path lookup. Components remove separator
/// differences; Windows additionally ignores letter case.
pub(crate) fn path_key(path: &Path) -> String {
    #[cfg(windows)]
    if let Some(key) = drive_path_key(path) {
        return key;
    }
    components_key(path)
}

/// `path_key` for the common `X:\...` path without walking `components()`,
/// which took most of the time of a statistics query over a large library.
/// Gives exactly what `components_key` gives, or `None` for other paths.
#[cfg(windows)]
fn drive_path_key(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    let bytes = text.as_bytes();
    if bytes.len() < 3
        || !bytes[0].is_ascii_alphabetic()
        || bytes[1] != b':'
        || !matches!(bytes[2], b'\\' | b'/')
    {
        return None;
    }
    let mut value = String::with_capacity(text.len() + 3);
    value.push_str(&text[..2]);
    value.push_str("|\\|");
    for part in text[3..].split(['\\', '/']) {
        if !part.is_empty() && part != "." {
            value.push_str(part);
            value.push('|');
        }
    }
    if value.is_ascii() {
        value.make_ascii_lowercase();
        Some(value)
    } else {
        Some(value.to_lowercase())
    }
}

fn components_key(path: &Path) -> String {
    let mut value = String::new();
    for component in path.components() {
        value.push_str(&component.as_os_str().to_string_lossy());
        value.push('|');
    }
    #[cfg(windows)]
    let value = value.to_lowercase();
    value
}

// Catalog IDs are case-sensitive. The fragment holds display metadata and
// artwork, which can differ between a search result and an album row.
fn favorite_key(path: &Path) -> String {
    if let Some(s) = path.to_str().filter(|s| {
        s.starts_with("https://music-service.invalid/catalog/video/")
            || s.starts_with("https://music-service.invalid/soundcloud/track/")
    }) {
        return s.split('#').next().unwrap_or(s).to_owned();
    }
    path_key(path)
}
/// Compare paths the way the target filesystem does. On Windows, letter case
/// and separator style do not distinguish a path; on other platforms they do.
pub fn same_path(a: &Path, b: &Path) -> bool {
    path_key(a) == path_key(b)
}

pub fn timed_lyrics(text: &str) -> Vec<(Duration, String)> {
    let mut lyrics = Vec::new();
    for line in text.lines() {
        let mut rest = line.trim_start_matches('\u{feff}').trim_start();
        let mut timestamps = Vec::new();
        while let Some((stamp, remaining)) =
            rest.strip_prefix('[').and_then(|line| line.split_once(']'))
        {
            let Some((minutes, seconds)) = stamp.split_once(':') else {
                break;
            };
            let (Ok(minutes), Ok(seconds)) = (minutes.parse::<u32>(), seconds.parse::<f64>())
            else {
                break;
            };
            if !(0.0..60.0).contains(&seconds) {
                break;
            }
            timestamps.push(Duration::from_secs_f64(f64::from(minutes) * 60.0 + seconds));
            rest = remaining;
        }
        lyrics.extend(
            timestamps
                .into_iter()
                .map(|time| (time, rest.trim().to_owned())),
        );
    }
    lyrics.sort_by_key(|(time, _)| *time);
    lyrics
}

pub const AUDIO: &[&str] = &[
    "mp3", "mp1", "mp2", "flac", "wav", "ogg", "m4a", "aac", "alac", "aiff", "aif", "aifc", "caf",
    "mka", "mkv", "opus", "webm", "ape", "dsf", "dff", "wv", "cue", "iso",
];

/// Extensions for file dialogs: the built-in formats, plus FFmpeg's and
/// archives when those are on.
pub fn dialog_extensions(archives: bool) -> Vec<&'static str> {
    let mut extensions = AUDIO.to_vec();
    if crate::audio::ffmpeg::enabled() {
        extensions.extend(crate::audio::ffmpeg::EXTENSIONS);
    }
    if archives && crate::archive::enabled() {
        extensions.extend(crate::archive::KINDS);
    }
    extensions
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TrackId(pub u64);

#[derive(Clone, Serialize, Deserialize)]
pub struct Playlist {
    pub name: String,
    pub tracks: Vec<PathBuf>,
    #[serde(default)]
    pub ids: Vec<TrackId>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub sidebar_position: Option<usize>,
    #[serde(default)]
    pub sort: Sort,
    #[serde(default)]
    pub descending: bool,
    /// Title-format expression used when `sort` is `Sort::Format`, set by
    /// clicking a custom column header.
    #[serde(default)]
    pub sort_format: String,
    /// Saved foobar-style query. When set, the playlist is recalculated from
    /// the rest of the library instead of being edited track by track.
    #[serde(default)]
    pub smart_query: Option<String>,
    /// The playlist the album list fills when you play from it.
    #[serde(default)]
    pub album_list: bool,
    /// Folder whose new audio files are added to this playlist.
    #[serde(default)]
    pub watch_folder: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<crate::services::Link>,
    #[serde(default)]
    pub cover: crate::playlist_art::Choice,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Sort {
    #[default]
    Added,
    Title,
    Artist,
    Album,
    Duration,
    /// By the playlist's `sort_format` expression (a custom column).
    Format,
}

impl Sort {
    pub fn label(self) -> &'static str {
        match self {
            Self::Added => "Date added",
            Self::Title => "Title",
            Self::Artist => "Artist",
            Self::Album => "Album",
            Self::Duration => "Duration",
            Self::Format => "Column",
        }
    }
}

#[derive(Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrackInfo {
    #[serde(skip)]
    pub search_key: String,
    #[serde(default)]
    pub missing: bool,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub genre: String,
    pub year: Option<u16>,
    pub disc: Option<u32>,
    pub number: Option<u32>,
    pub duration: Option<Duration>,
    /// Stars 1 to 5 from the file's POPM or RATING tag.
    pub rating: Option<u8>,
}

impl TrackInfo {
    /// Lowercases every searchable field once, ending with the full path, so
    /// a search does not allocate per track. Fields are separated by \0,
    /// which a query cannot contain, so a phrase never spans two fields.
    pub fn prepare_search(&mut self, path: &Path) {
        let mut key = [
            &self.title[..],
            &self.artist,
            &self.album,
            &self.album_artist,
            &self.genre,
            &self.year.map_or_else(String::new, |year| year.to_string()),
            &path.to_string_lossy(),
        ]
        .join("\0");
        if key.is_ascii() {
            key.make_ascii_lowercase();
            self.search_key = key;
        } else {
            self.search_key = key.to_lowercase();
        }
    }

    /// Reuse the first four fields written by prepare_search. Unindexed rows
    /// and tags containing a literal separator need their own keys.
    fn sort_keys(&self, sort: Sort) -> (Cow<'_, str>, Cow<'_, str>, Cow<'_, str>) {
        let mut fields = self.search_key.split('\0');
        let indexed = !self.search_key.is_empty()
            && ![&self.title, &self.artist, &self.album, &self.album_artist]
                .iter()
                .any(|value| value.contains('\0'));
        let mut key = |value: &str, skip: usize| {
            if indexed && let Some(field) = fields.nth(skip) {
                return Cow::Borrowed(field);
            }
            Cow::Owned(value.to_lowercase())
        };
        let title = key(&self.title, 0);
        match sort {
            Sort::Artist => (key(&self.artist, 0), Cow::Borrowed(""), title),
            Sort::Album => {
                let album = key(&self.album, 1);
                let album = match album {
                    Cow::Borrowed(s) => Cow::Borrowed(s.trim()),
                    Cow::Owned(s) if s.trim().len() == s.len() => Cow::Owned(s),
                    Cow::Owned(s) => Cow::Owned(s.trim().to_owned()),
                };
                let credit = if self.album_artist.trim().is_empty() {
                    Cow::Owned(self.artist.to_lowercase())
                } else {
                    key(&self.album_artist, 0)
                };
                let lead = match credit {
                    Cow::Borrowed(s) => Cow::Borrowed(crate::album_labels::lead(s)),
                    Cow::Owned(s) if crate::album_labels::lead(&s).len() == s.len() => {
                        Cow::Owned(s)
                    }
                    Cow::Owned(s) => Cow::Owned(crate::album_labels::lead(&s).to_owned()),
                };
                (album, lead, title)
            }
            _ => (title, Cow::Borrowed(""), Cow::Borrowed("")),
        }
    }

    /// The lowercased path stored by `prepare_search`, if it ran.
    pub fn search_path(&self) -> Option<&str> {
        self.search_key.rsplit_once('\0').map(|(_, path)| path)
    }
    pub fn read(path: &Path) -> Self {
        if crate::stream::is_stream(path) {
            return crate::stream::info(path);
        }
        if let Ok(Some(track)) = crate::cue::resolve(path) {
            return Self {
                title: track.title,
                artist: track.artist.clone(),
                album: track.album,
                album_artist: track.artist,
                number: Some(track.number),
                duration: track
                    .end
                    .map(|end| crate::cue::duration(end - track.start))
                    .or_else(|| {
                        crate::audio::container_duration(&track.audio)
                            .and_then(|end| end.checked_sub(crate::cue::duration(track.start)))
                    })
                    .filter(|duration| !duration.is_zero()),
                ..Self::default()
            };
        }
        // A file inside an archive is read from its extracted copy.
        let local = crate::archive::local(path).unwrap_or_else(|_| path.to_path_buf());
        let path = local.as_path();
        let mut info = Self {
            title: file_title(path),
            ..Self::default()
        };
        // Lofty cannot probe DSF/DFF; dsd-reader already parses their ID3 tag
        // and the DSD header carries an exact duration.
        if path.extension().is_some_and(|extension| {
            extension.eq_ignore_ascii_case("dsf") || extension.eq_ignore_ascii_case("dff")
        }) {
            if let Some(tag) = crate::audio::dsd::metadata(path) {
                if let Some(title) = tag.title.filter(|title| !title.trim().is_empty()) {
                    info.title = title;
                }
                info.artist = tag.artist;
                info.album = tag.album;
                info.album_artist = if tag.album_artist.is_empty() {
                    info.artist.clone()
                } else {
                    tag.album_artist
                };
                info.genre = tag.genre;
                info.year = tag.year;
                info.disc = tag.disc;
                info.number = tag.number;
            }
            info.duration = crate::audio::container_duration(path);
            return info;
        }
        // libwavpack reads APEv2 tags itself; lofty does not probe `.wv`.
        if path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("wv"))
        {
            if let Some(tag) = crate::audio::wavpack::metadata(path) {
                if let Some(title) = tag.title.filter(|title| !title.trim().is_empty()) {
                    info.title = title;
                }
                info.artist = tag.artist;
                info.album = tag.album;
                info.album_artist = if tag.album_artist.is_empty() {
                    info.artist.clone()
                } else {
                    tag.album_artist
                };
                info.genre = tag.genre;
                info.year = tag.year;
                info.disc = tag.disc;
                info.number = tag.number;
            }
            info.duration = crate::audio::container_duration(path);
            return info;
        }
        let options = lofty::config::ParseOptions::new().read_cover_art(false);
        let tagged = lofty::probe::Probe::open(path)
            .and_then(|probe| Ok(probe.guess_file_type()?))
            .and_then(|probe| probe.options(options).read());
        if let Ok(file) = tagged {
            use lofty::file::AudioFile;
            let duration = file.properties().duration();
            info.duration = (!duration.is_zero()).then_some(duration);
            if let Some(tag) = file.primary_tag().or_else(|| file.first_tag()) {
                if let Some(title) = tag.title().filter(|title| !title.trim().is_empty()) {
                    info.title = title.into_owned();
                }
                info.artist = crate::tagging::joined(tag, ItemKey::TrackArtist);
                info.album = tag.album().unwrap_or_default().trim().to_owned();
                info.album_artist = crate::tagging::joined(tag, ItemKey::AlbumArtist);
                if info.album_artist.is_empty() {
                    info.album_artist = info.artist.clone();
                }
                info.genre = crate::tagging::joined(tag, ItemKey::Genre);
                info.year = tag.date().map(|date| date.year).filter(|&year| year > 0);
                info.disc = tag.disk().filter(|&disc| disc > 0);
                info.number = tag.track().filter(|&number| number > 0);
                info.rating = crate::tagging::rating(tag);
            }
        } else if crate::audio::ffmpeg::handles(path)
            && let Some(probe) = crate::audio::ffmpeg::metadata(path)
        {
            if let Some(title) = probe.tag(&["title"]) {
                info.title = title.to_owned();
            }
            info.artist = probe.tag(&["artist"]).unwrap_or_default().to_owned();
            info.album = probe.tag(&["album"]).unwrap_or_default().to_owned();
            info.album_artist = probe
                .tag(&["album_artist", "album artist", "WM/AlbumArtist"])
                .map_or_else(|| info.artist.clone(), str::to_owned);
            info.genre = probe.tag(&["genre"]).unwrap_or_default().to_owned();
            info.year = probe.year();
            info.disc = probe.number(&["disc", "discnumber"]);
            info.number = probe.number(&["track", "tracknumber", "WM/TrackNumber"]);
            info.duration = probe.duration;
        }
        if info.duration.is_none() {
            info.duration = crate::audio::container_duration(path);
        }
        info
    }

    pub fn track_number(&self) -> String {
        match (self.disc, self.number) {
            (Some(disc), Some(number)) => format!("{disc}.{number:02}"),
            (None, Some(number)) => format!("{number:02}"),
            _ => String::new(),
        }
    }
}

/// How a playlist view is ordered and grouped. Formats see the track's path,
/// listening statistics and favorite state when they are given.
#[derive(Clone, Copy, Default)]
pub struct ViewSpec<'a> {
    pub sort: Sort,
    pub descending: bool,
    pub sort_format: &'a str,
    /// Group-header expression; empty keeps the built-in album headers.
    pub group_format: &'a str,
    pub paths: &'a [PathBuf],
    pub listening: Option<&'a crate::listening::Listening>,
    pub favorite: &'a [bool],
}

/// Case-sensitive text order in which digit runs compare as numbers, so
/// "9" sorts before "10".
///
/// Works on bytes without allocating: UTF-8 keeps the order of characters,
/// and an ASCII digit never occurs inside a longer character.
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let digits_end = |text: &[u8], from: usize| {
        from + text[from..]
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count()
    };
    fn without_zeros(digits: &[u8]) -> &[u8] {
        let zeros = digits.iter().take_while(|&&byte| byte == b'0').count();
        &digits[zeros..]
    }
    let (mut i, mut j) = (0, 0);
    loop {
        match (a.get(i), b.get(j)) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let (end_a, end_b) = (digits_end(a, i), digits_end(b, j));
                let (x, y) = (without_zeros(&a[i..end_a]), without_zeros(&b[j..end_b]));
                let ordering = x.len().cmp(&y.len()).then(x.cmp(y));
                if ordering.is_ne() {
                    return ordering;
                }
                (i, j) = (end_a, end_b);
            }
            (Some(x), Some(y)) => {
                if x != y {
                    return x.cmp(y);
                }
                i += 1;
                j += 1;
            }
        }
    }
}

#[derive(Clone)]
pub enum PlaylistRow {
    Album(String),
    Track(usize),
}

/// Conservative byte filter. Collisions only cause an extra exact comparison.
/// Empty keys still need the path-based evaluator.
pub fn byte_mask(bytes: &[u8]) -> u32 {
    bytes
        .iter()
        .fold(0, |bits, &byte| bits | 1_u32.wrapping_shl(byte as u32))
}

fn row_masks(rows: &[PlaylistRow], tracks: &[TrackInfo]) -> Vec<u32> {
    if tracks.len() < 256 {
        return Vec::new();
    }
    rows.iter()
        .map(|row| match row {
            PlaylistRow::Album(_) => u32::MAX,
            PlaylistRow::Track(index) => {
                let key = &tracks[*index].search_key;
                if key.is_empty() {
                    u32::MAX
                } else {
                    byte_mask(key.as_bytes())
                }
            }
        })
        .collect()
}

pub struct PlaylistView {
    pub search_masks: Vec<u32>,
    pub art: crate::playlist_art::Summary,
    pub tracks: Vec<TrackInfo>,
    pub order: Vec<usize>,
    pub rows: Vec<PlaylistRow>,
}

/// A folder import may already be in album/disc/track order. Only skip
/// key allocation when adjacent pairs establish the order unambiguously.
/// Any tie needing title or artist sorting falls back to the full stable sort.
fn in_album_order(tracks: &[TrackInfo], descending: bool) -> bool {
    tracks.is_sorted_by(|a, b| {
        let left = a.album.trim();
        let right = b.album.trim();
        if left.is_empty() || right.is_empty() {
            return false;
        }
        if left != right {
            let comparison = left.to_lowercase().cmp(&right.to_lowercase());
            return if descending {
                comparison.is_gt()
            } else {
                comparison.is_lt()
            };
        }
        let credit_matches = if a.album_artist.trim().is_empty() {
            b.album_artist.trim().is_empty() && a.artist == b.artist
        } else {
            a.album_artist == b.album_artist
        };
        credit_matches
            && (a.disc.unwrap_or(1), a.number.unwrap_or(u32::MAX))
                < (b.disc.unwrap_or(1), b.number.unwrap_or(u32::MAX))
    })
}

#[test]
fn album_order_shortcut_defers_ties_and_mixed_credits_to_sort() {
    let make = |album: &str, number: u32| TrackInfo {
        album: album.into(),
        number: Some(number),
        artist: "A".into(),
        ..Default::default()
    };
    let mut tracks = vec![make(" First ", 1), make("First", 2), make("Second", 1)];
    assert!(in_album_order(&tracks, false));
    assert!(!in_album_order(&tracks, true));
    tracks[1].number = Some(1);
    assert!(!in_album_order(&tracks, false));
    tracks[1].number = Some(2);
    tracks[1].artist = "B".into();
    assert!(!in_album_order(&tracks, false));
    tracks.swap(0, 2);
    assert!(!in_album_order(&tracks, false));
    assert!(in_album_order(&[make("Z", 1), make("A", 1)], true));
    assert!(!in_album_order(&[make("a", 1), make("A", 1)], true));
}

impl PlaylistView {
    #[cfg(test)]
    pub fn build(tracks: Vec<TrackInfo>, sort: Sort, descending: bool) -> Self {
        Self::build_with(
            tracks,
            &ViewSpec {
                sort,
                descending,
                ..ViewSpec::default()
            },
        )
    }

    /// The view of playlist `list` with its sort and the library's grouping.
    pub fn for_list(
        tracks: Vec<TrackInfo>,
        library: &Library,
        listening: &crate::listening::Listening,
        list: usize,
    ) -> Self {
        let playlist = &library.playlists[list];
        let needs_favorites = library.group_format.contains("favorite")
            || (playlist.sort == Sort::Format && playlist.sort_format.contains("favorite"));
        let favorite: Vec<bool> = if needs_favorites {
            playlist
                .ids
                .iter()
                .map(|&id| library.is_favorite_id(id))
                .collect()
        } else {
            Vec::new()
        };
        Self::build_with(
            tracks,
            &ViewSpec {
                sort: playlist.sort,
                descending: playlist.descending,
                sort_format: &playlist.sort_format,
                group_format: &library.group_format,
                paths: &playlist.tracks,
                listening: Some(listening),
                favorite: &favorite,
            },
        )
    }

    pub fn build_with(tracks: Vec<TrackInfo>, spec: &ViewSpec) -> Self {
        let ViewSpec {
            sort, descending, ..
        } = *spec;
        let empty = PathBuf::new();
        let fields = |index: usize| {
            let path = spec.paths.get(index).unwrap_or(&empty);
            let track = crate::title_format::Track::new(tracks.get(index), path);
            match spec.listening {
                Some(listening) => track.with_context(
                    listening,
                    spec.favorite.get(index).copied().unwrap_or(false),
                ),
                None => track,
            }
        };
        let art = crate::playlist_art::Summary::build(&tracks, spec.paths);
        let mut order: Vec<_> = (0..tracks.len()).collect();
        if sort == Sort::Format && !spec.sort_format.trim().is_empty() {
            let script = crate::title_format::Script::parse(spec.sort_format).ok();
            // Formatting a key per track is most of this sort's time, and
            // the keys do not depend on each other.
            let keys: Vec<String> = parallel_map(tracks.len(), |index| {
                script
                    .as_ref()
                    .map(|script| script.format(&fields(index)).to_lowercase())
                    .unwrap_or_default()
            });
            order.sort_by(|&left, &right| {
                let (a, b) = (&keys[left], &keys[right]);
                let blank = |key: &str| key.is_empty() || key == "?";
                let ordering = natural_cmp(a, b);
                blank(a).cmp(&blank(b)).then(if descending {
                    ordering.reverse()
                } else {
                    ordering
                })
            });
        } else if sort == Sort::Duration {
            // Keep the comparison data contiguous instead of jumping between
            // full metadata records on each comparison.
            let durations: Vec<_> = tracks.iter().map(|track| track.duration).collect();
            order.sort_by(|&left, &right| match (durations[left], durations[right]) {
                (Some(a), Some(b)) if descending => b.cmp(&a),
                (Some(a), Some(b)) => a.cmp(&b),
                (a, b) => a.is_none().cmp(&b.is_none()),
            });
        } else if sort != Sort::Added
            && !(sort == Sort::Album && in_album_order(&tracks, descending))
        {
            let keys: Vec<_> = tracks.iter().map(|track| track.sort_keys(sort)).collect();
            order.sort_by(|&left, &right| {
                let (a, artist_a, title_a) = &keys[left];
                let (b, artist_b, title_b) = &keys[right];
                let directed = |o: std::cmp::Ordering| if descending { o.reverse() } else { o };
                let primary = a
                    .is_empty()
                    .cmp(&b.is_empty())
                    .then_with(|| directed(a.cmp(b)));
                if !primary.is_eq() || sort == Sort::Title {
                    return primary;
                }
                if sort == Sort::Album && !a.is_empty() {
                    let l = &tracks[left];
                    let r = &tracks[right];
                    artist_a
                        .cmp(artist_b)
                        .then_with(|| l.disc.unwrap_or(1).cmp(&r.disc.unwrap_or(1)))
                        .then_with(|| {
                            l.number
                                .unwrap_or(u32::MAX)
                                .cmp(&r.number.unwrap_or(u32::MAX))
                        })
                        .then_with(|| title_a.cmp(title_b))
                } else {
                    directed(title_a.cmp(title_b))
                }
            });
        }
        let mut rows = Vec::with_capacity(order.len());
        let group = (!spec.group_format.trim().is_empty())
            .then(|| crate::title_format::Script::parse(spec.group_format).ok())
            .flatten();
        let labels = crate::album_labels::Labels::new(tracks.iter(), false);
        if let Some(group) = group {
            let mut previous = String::new();
            for &index in &order {
                let label = group.format(&labels.fields(&tracks[index], &fields(index), false));
                if !label.trim().is_empty() && previous.trim() != label.trim() {
                    rows.push(PlaylistRow::Album(label.trim().to_owned()));
                }
                previous = label;
                rows.push(PlaylistRow::Track(index));
            }
            return Self {
                search_masks: row_masks(&rows, &tracks),
                tracks,
                order,
                rows,
                art,
            };
        }
        let mut previous: Option<(&str, &str)> = None;
        for &index in &order {
            let track = &tracks[index];
            let album = (track.album.trim(), labels.artist(track));
            let same = previous.is_some_and(|(name, artist)| {
                name.eq_ignore_ascii_case(album.0) && artist.eq_ignore_ascii_case(album.1)
            });
            if !album.0.is_empty() && !same {
                let label = if album.1.is_empty() {
                    album.0.to_owned()
                } else {
                    format!("{} · {}", album.1, album.0)
                };
                rows.push(PlaylistRow::Album(label));
            }
            previous = Some(album);
            rows.push(PlaylistRow::Track(index));
        }
        Self {
            search_masks: row_masks(&rows, &tracks),
            tracks,
            order,
            rows,
            art,
        }
    }

    pub fn row_count(&self, total_tracks: usize) -> usize {
        self.rows.len() + total_tracks.saturating_sub(self.tracks.len())
    }
}
#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Library {
    #[serde(skip)]
    pub locations: HashMap<TrackId, crate::Track>,
    /// First source entry per normalized path, excluding Favorites. Derived
    /// from `playlists` by `rebuild_locations()`, never serialized.
    #[serde(skip)]
    path_sources: HashMap<Box<str>, TrackId>,
    /// Favorites rows per normalized path. Derived the same way.
    #[serde(skip)]
    favorite_paths: HashMap<String, Vec<usize>>,
    /// Source IDs for the hearts on visible rows. Favorites copies are
    /// already indexed by playlist in locations.
    #[serde(skip)]
    favorite_sources: HashSet<TrackId>,
    pub media_keys: bool,
    pub audio_setup_done: bool,
    pub restore_last_track: bool,
    pub restart_track_on_previous: bool,
    pub gapless: bool,
    pub repeat: crate::gapless_ui::Repeat,
    pub audio_device: Option<String>,
    pub audio_output: crate::audio::OutputOptions,
    #[serde(default)]
    pub asio: crate::audio::AsioSettings,
    pub audio_dsp: crate::audio::dsp::Settings,
    #[serde(default)]
    pub dsp_presets: Vec<crate::audio::dsp::Preset>,
    pub theme: crate::theme::Theme,
    #[serde(default)]
    library_desk_theme_seen: bool,
    pub font: Option<PathBuf>,
    pub background: crate::background::Settings,
    pub named_themes: Vec<crate::theme::NamedTheme>,
    #[serde(default)]
    pub selected_theme: Option<String>,
    pub plugins: Vec<crate::plugins::PluginConfig>,
    /// HTTP remote control. Off by default.
    pub remote: crate::remote::Settings,
    /// UPnP media server and renderer. Both off by default.
    pub dlna: crate::dlna::Settings,
    pub favorites: Option<usize>,
    /// Read-only, cached server library. Separate from ordinary playlists.
    pub jellyfin: Option<usize>,
    #[serde(default)]
    pub jellyfin_hidden: bool,
    #[serde(default)]
    pub service_collapsed: [bool; 3],
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spotify_shortcuts: Vec<(String, String)>,

    #[serde(default, skip_serializing_if = "std::collections::HashMap::is_empty")]
    pub youtube_links: std::collections::HashMap<String, String>,
    #[serde(default)]
    pub prefer_music_videos: bool,
    #[serde(default)]
    pub youtube_audio_only: bool,
    #[serde(default)]
    pub default_soundcloud_search: bool,
    #[serde(default)]
    pub default_spotify_search: bool,
    #[serde(default)]
    pub hidden_service_lists: [std::collections::BTreeSet<String>; 3],
    #[serde(default)]
    pub jellyfin_quality: crate::quality::Quality,
    /// Source TrackId for each entry of the Favorites playlist.
    /// `None` marks a legacy entry that is still matched by path.
    #[serde(default)]
    pub favorite_ids: Vec<Option<TrackId>>,
    pub volume: f32,
    pub muted: bool,
    pub volume_before_mute: f32,
    pub check_for_updates: bool,
    pub automatic_updates: bool,
    pub show_update_button: bool,
    pub dismissed_update: Option<String>,
    pub track_artwork: bool,
    #[serde(default)]
    pub queue_artwork: bool,
    /// Title-format expression for the title column; empty keeps the
    /// built-in title with its artist link.
    pub title_format: String,
    /// Extra playlist columns between title and time.
    pub columns: Vec<crate::title_format::Column>,
    /// Group-header expression for all playlists; empty keeps the built-in
    /// album headers.
    pub group_format: String,
    /// Window title while a track is loaded; empty shows the song and artist.
    pub window_title_format: String,
    /// System-wide hotkeys; empty by default.
    pub global_hotkeys: Vec<crate::hotkeys::Binding>,
    /// Keys inside the window; `None` keeps the built-in keys.
    #[serde(default)]
    pub window_shortcuts: Option<Vec<crate::shortcuts::Binding>>,
    /// Measured dynamic range by `path_key`, for `%dynamic range%`.
    #[serde(default)]
    pub dynamic_range: HashMap<String, crate::analysis::Stored>,
    /// Album list levels separated by `|`; empty uses the default view.
    pub album_list_format: String,
    /// Converter presets and encoder paths.
    pub converter: crate::convert::Settings,
    /// Decode formats the player lacks, such as Musepack, with the FFmpeg
    /// set for the converter. Off by default.
    #[serde(default)]
    pub ffmpeg_decoding: bool,
    /// Open ZIP and 7z archives and play the music inside. Off by default.
    #[serde(default)]
    pub archives: bool,
    /// Also write ratings into the files' tags (POPM or RATING). Off by
    /// default: ratings then stay in Rust Player's listening statistics.
    #[serde(default)]
    pub rating_tags: bool,
    /// Chromaprint's `fpcalc.exe` for AcoustID; found automatically when unset.
    #[serde(default)]
    pub fpcalc_path: Option<PathBuf>,
    /// The CD drive's read offset in samples, for AccurateRip.
    #[serde(default)]
    pub rip_offset: i32,
    /// Spectrum bars beside the volume control. Off by default.
    pub spectrum: bool,
    #[serde(default)]
    pub mini_always_show: bool,
    pub satin_only: bool,
    #[serde(default)]
    pub artwork_accent: bool,
    pub playlist_art: crate::playlist_art::Settings,
    pub spectrum_width: u16,
    pub spectrum_color: Option<[u8; 3]>,
    #[serde(default)]
    pub spectrum_mode: crate::visualize::Mode,
    #[serde(default)]
    pub spectrum_limit_30: bool,
    #[serde(default)]
    pub spectrum_smooth: bool,
    #[serde(default)]
    pub reduce_motion: bool,
    #[serde(default)]
    pub allow_reduced_cover_fades: bool,
    #[serde(default)]
    pub accent_fade_ms: crate::theme::FadeDuration,
    #[serde(default)]
    pub background_fade_ms: crate::theme::FadeDuration,
    #[serde(default)]
    pub window_corners: crate::window_chrome::Corners,
    /// Draw the track's waveform in the seekbar. Off by default.
    pub waveform_seekbar: bool,
    /// Seconds two tracks overlap on an automatic change; 0 is off. Tracks
    /// of the same album always follow each other gaplessly.
    pub crossfade_seconds: u8,
    #[serde(default)]
    pub match_levels: bool,
    #[serde(default = "spotify_trim_default")]
    pub spotify_trim_db: i8,
    pub spotify_mute_ads: bool,
    pub spotify_block_ads: bool,
    #[serde(default)]
    pub header_name: String,
    #[serde(default)]
    pub app_icon: String,
    // Preserve additional settings when a newer profile is opened.
    #[serde(flatten)]
    extra_settings: std::collections::BTreeMap<String, serde_json::Value>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub song_levels: std::collections::BTreeMap<String, f32>,
    /// Where the sidebar, the queue panel and the controls sit.
    pub layout: crate::layout::Layout,
    #[serde(default)]
    pub compact_panels: u8,
    #[serde(default)]
    pub flat_surfaces: bool,
    /// Free layout of dockable panels; `None` keeps the fixed areas above.
    #[serde(with = "crate::dock::saved")]
    pub dock: Option<egui_dock::DockState<crate::dock::Tab>>,
    pub playlists: Vec<Playlist>,
    pub selected: usize,
    pub shuffle: bool,
    pub discord_enabled: bool,
    #[serde(default)]
    pub discord_local_upload: bool,
    pub lastfm_enabled: bool,
    pub lastfm_now_playing: bool,
    pub discord_id: String,
    pub online_artwork: bool,
    #[serde(default)]
    pub deezer_artwork: bool,
    pub online_lyrics: bool,
    /// Write lyrics found online next to the track without asking. Off by
    /// default; an existing sidecar is never replaced.
    pub auto_save_lyrics: bool,
    pub fallback_asset: String,
    pub artwork_urls: HashMap<PathBuf, String>,
}

fn spotify_trim_default() -> i8 {
    4
}
impl Default for Library {
    fn default() -> Self {
        Self {
            locations: Default::default(),
            path_sources: HashMap::new(),
            favorite_paths: HashMap::new(),
            favorite_sources: HashSet::new(),
            media_keys: true,
            audio_setup_done: false,
            restore_last_track: true,
            restart_track_on_previous: false,
            gapless: true,
            repeat: crate::gapless_ui::Repeat::Off,
            audio_device: None,
            audio_output: crate::audio::OutputOptions::default(),
            asio: Default::default(),
            audio_dsp: crate::audio::dsp::Settings::default(),
            dsp_presets: Vec::new(),
            background: Default::default(),
            named_themes: Vec::new(),
            selected_theme: None,
            theme: crate::theme::Theme::default(),
            library_desk_theme_seen: true,
            font: None,
            plugins: Vec::new(),
            remote: Default::default(),
            dlna: Default::default(),
            favorites: None,
            jellyfin: None,
            jellyfin_hidden: false,
            service_collapsed: [false; 3],
            spotify_shortcuts: Vec::new(),
            youtube_links: Default::default(),
            prefer_music_videos: false,
            youtube_audio_only: false,
            default_soundcloud_search: false,
            default_spotify_search: false,
            hidden_service_lists: Default::default(),
            jellyfin_quality: Default::default(),
            favorite_ids: Vec::new(),
            volume: 0.7,
            muted: false,
            volume_before_mute: 0.7,
            check_for_updates: true,
            automatic_updates: true,
            show_update_button: true,
            dismissed_update: None,
            track_artwork: false,
            queue_artwork: false,
            title_format: String::new(),
            columns: Vec::new(),
            group_format: String::new(),
            window_title_format: String::new(),
            global_hotkeys: Vec::new(),
            window_shortcuts: None,
            dynamic_range: HashMap::new(),
            album_list_format: String::new(),
            converter: Default::default(),
            ffmpeg_decoding: false,
            archives: false,
            rating_tags: false,
            fpcalc_path: None,
            rip_offset: 0,
            spectrum: false,
            mini_always_show: false,
            satin_only: false,
            artwork_accent: false,
            playlist_art: Default::default(),
            spectrum_width: 150,
            spectrum_color: None,
            spectrum_mode: Default::default(),
            spectrum_limit_30: false,
            spectrum_smooth: false,
            reduce_motion: false,
            allow_reduced_cover_fades: false,
            accent_fade_ms: Default::default(),
            background_fade_ms: Default::default(),
            window_corners: Default::default(),
            waveform_seekbar: false,
            crossfade_seconds: 0,
            match_levels: false,
            spotify_trim_db: spotify_trim_default(),
            spotify_mute_ads: true,
            spotify_block_ads: true,
            header_name: String::new(),
            app_icon: String::new(),
            extra_settings: Default::default(),
            song_levels: Default::default(),
            layout: Default::default(),
            compact_panels: 0,
            flat_surfaces: false,
            dock: None,
            playlists: vec![Playlist {
                ids: Vec::new(),
                name: "Default".into(),
                tracks: Vec::new(),
                pinned: false,
                sidebar_position: None,
                sort: Sort::Album,
                descending: false,
                sort_format: String::new(),
                smart_query: None,
                album_list: false,
                watch_folder: None,
                service: None,
                cover: Default::default(),
            }],
            selected: 0,
            shuffle: false,
            discord_enabled: false,
            discord_local_upload: false,
            lastfm_enabled: false,
            lastfm_now_playing: false,
            discord_id: String::new(),
            online_artwork: false,
            deezer_artwork: false,
            online_lyrics: false,
            auto_save_lyrics: false,
            fallback_asset: String::new(),
            artwork_urls: HashMap::new(),
        }
    }
}

impl Library {
    pub(crate) fn cover_fades_enabled(&self) -> bool {
        !self.reduce_motion || self.allow_reduced_cover_fades
    }

    /// Saved theme to preselect in the editor. Older libraries have no stored
    /// selection yet; in that case show the most recently saved theme.
    pub fn saved_theme_index(&self) -> Option<usize> {
        match &self.selected_theme {
            Some(name) => self
                .named_themes
                .iter()
                .position(|theme| &theme.name == name),
            None => self.named_themes.len().checked_sub(1),
        }
    }

    pub fn rebuild_locations(&mut self) {
        let count = self.playlists.iter().map(|list| list.tracks.len()).sum();
        let mut locations = HashMap::with_capacity(count);
        // Repeated paths in multiple playlists share one source entry.
        let largest = self
            .playlists
            .iter()
            .enumerate()
            .filter(|(list, _)| Some(*list) != self.favorites)
            .map(|(_, playlist)| playlist.tracks.len())
            .max()
            .unwrap_or(0);
        let mut path_sources = HashMap::with_capacity(largest);
        let mut favorite_paths = HashMap::new();
        if let Some(fav) = self.favorites.and_then(|i| self.playlists.get(i)) {
            for (i, path) in fav.tracks.iter().enumerate() {
                favorite_paths
                    .entry(favorite_key(path))
                    .or_insert_with(Vec::new)
                    .push(i);
            }
        }
        let mut sources = HashSet::new();
        // Only old or damaged playlists need the set of IDs reserved for later rows.
        for (list, playlist) in self.playlists.iter_mut().enumerate() {
            let mut reserved = None;
            playlist.ids.truncate(playlist.tracks.len());
            for (index, path) in playlist.tracks.iter().enumerate() {
                let position = (list, index);
                let id = if let Some(&id) = playlist.ids.get(index)
                    && let std::collections::hash_map::Entry::Vacant(slot) = locations.entry(id)
                {
                    slot.insert(position);
                    id
                } else {
                    let existing = reserved.get_or_insert_with(|| {
                        playlist
                            .ids
                            .iter()
                            .copied()
                            .collect::<std::collections::HashSet<_>>()
                    });
                    let id = loop {
                        let candidate = TrackId(rand::random());
                        if !locations.contains_key(&candidate) && !existing.contains(&candidate) {
                            break candidate;
                        }
                    };
                    if let Some(slot) = playlist.ids.get_mut(index) {
                        *slot = id;
                    } else {
                        playlist.ids.push(id);
                    }
                    locations.insert(id, position);
                    id
                };
                if Some(list) != self.favorites {
                    let key = favorite_key(path);
                    if !favorite_paths.is_empty() && favorite_paths.contains_key(&key) {
                        sources.insert(id);
                    }
                    path_sources.entry(key.into_boxed_str()).or_insert(id);
                }
            }
        }
        self.locations = locations;
        self.path_sources = path_sources;
        self.favorite_paths = favorite_paths;
        sources.extend(self.favorite_ids.iter().flatten().copied());
        self.favorite_sources = sources;
    }

    /// Stable identity of a playlist entry. Never derived from the path.
    pub fn track_id(&self, track: crate::Track) -> Option<TrackId> {
        self.playlists.get(track.0)?.ids.get(track.1).copied()
    }

    /// Current location of a stable ID. Locations are derived and may change.
    pub fn locate(&self, id: TrackId) -> Option<crate::Track> {
        self.locations.get(&id).copied()
    }

    pub fn track_path(&self, id: TrackId) -> Option<&Path> {
        let (list, index) = self.locate(id)?;
        self.playlists
            .get(list)?
            .tracks
            .get(index)
            .map(PathBuf::as_path)
    }
    pub fn toggle_mute(&mut self) {
        if self.muted {
            self.volume = self.volume_before_mute;
        } else {
            self.volume_before_mute = self.volume;
        }
        self.muted = !self.muted;
    }
    pub fn sidebar_order(&self) -> Vec<usize> {
        let mut order: Vec<_> = (0..self.playlists.len()).collect();
        order.sort_by_key(|&index| {
            let playlist = &self.playlists[index];
            (
                Some(index) != self.favorites,
                !playlist.pinned,
                playlist.sidebar_position.unwrap_or(usize::MAX),
            )
        });
        order
    }

    /// Playlists for the sidebar's PLAYLISTS section. Favorites has its own
    /// LIBRARY entry and must not appear a second time here.
    pub fn sidebar_playlists(&self) -> Vec<usize> {
        self.sidebar_order()
            .into_iter()
            .filter(|&index| Some(index) != self.favorites && Some(index) != self.jellyfin)
            .collect()
    }

    pub fn can_move_playlist(&self, from: usize, to: usize) -> bool {
        from != to
            && Some(from) != self.favorites
            && Some(to) != self.favorites
            && self
                .playlists
                .get(from)
                .zip(self.playlists.get(to))
                .is_some_and(|(source, target)| source.pinned == target.pinned)
    }

    pub fn move_playlist(&mut self, from: usize, to: usize, after: bool) -> bool {
        if !self.can_move_playlist(from, to) {
            return false;
        }
        let mut order = self.sidebar_order();
        let source = order
            .iter()
            .position(|&index| index == from)
            .expect("source in sidebar");
        let target = order
            .iter()
            .position(|&index| index == to)
            .expect("target in sidebar");
        let destination = target + usize::from(after) - usize::from(source < target);
        if source == destination {
            return false;
        }
        order.remove(source);
        order.insert(destination, from);
        for (position, index) in order.into_iter().enumerate() {
            self.playlists[index].sidebar_position = Some(position);
        }
        true
    }

    pub fn load(path: &Path) -> std::io::Result<Self> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => return Err(error),
        };
        let mut data: Self = serde_json::from_slice(&bytes)?;
        data.theme.upgrade_xp();
        for saved in &mut data.named_themes {
            saved.theme.upgrade_xp();
        }
        if !data.library_desk_theme_seen {
            if data.theme == crate::theme::Theme::STUDIO {
                data.theme = crate::theme::Theme::LIBRARY_DESK;
            }
            data.library_desk_theme_seen = true;
        }
        data.volume = data.volume.clamp(0.0, 1.0);
        data.volume_before_mute = data.volume_before_mute.clamp(0.0, 1.0);
        if data.playlists.is_empty() {
            data.playlists = Self::default().playlists;
        }
        data.selected = data.selected.min(data.playlists.len() - 1);
        data.favorites = data.favorites.filter(|&index| index < data.playlists.len());
        data.jellyfin = data.jellyfin.filter(|&i| {
            Some(i) != data.favorites
                && data
                    .playlists
                    .get(i)
                    .is_some_and(|p| p.tracks.iter().all(|path| crate::jellyfin::is_entry(path)))
        });
        data.favorite_ids.clear();
        data.rebuild_locations();
        data.migrate_favorite_ids();
        Ok(data)
    }

    /// Kept for persistence tests; production writes go through `save_worker`.
    #[cfg(test)]
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        save_json(self, path)
    }

    pub fn unique_playlist_name(&self, name: &str) -> String {
        let exists = |candidate: &str| {
            self.playlists
                .iter()
                .any(|list| list.name.eq_ignore_ascii_case(candidate))
        };
        if !exists(name) {
            return name.to_owned();
        }
        (2..)
            .map(|number| format!("{name} ({number})"))
            .find(|candidate| !exists(candidate))
            .unwrap_or_else(|| format!("{name} ({})", self.playlists.len() + 1))
    }

    pub fn favorites_index_or_create(&mut self) -> usize {
        if let Some(index) = self.favorites {
            return index;
        }
        let index = self.playlists.len();
        self.playlists.push(Playlist {
            name: self.unique_playlist_name("Favorites"),
            tracks: Vec::new(),
            ids: Vec::new(),
            pinned: false,
            sidebar_position: None,
            sort: Sort::Album,
            descending: false,
            sort_format: String::new(),
            smart_query: None,
            album_list: false,
            watch_folder: None,
            service: None,
            cover: Default::default(),
        });
        self.favorites = Some(index);
        index
    }

    pub(crate) fn source_id(&self, path: &Path) -> Option<TrackId> {
        self.path_sources.get(favorite_key(path).as_str()).copied()
    }

    pub fn migrate_favorite_ids(&mut self) {
        let Some(index) = self.favorites else {
            return;
        };
        // Rebuild unconditionally: a saved file can have the right length but
        // stale IDs, which would mark tracks as favorites without a Favorites row.
        self.favorite_ids = self.playlists[index]
            .tracks
            .iter()
            .map(|path| self.source_id(path))
            .collect();
    }

    pub fn favorite_id_entries(&self, id: TrackId) -> Vec<usize> {
        self.favorite_ids
            .iter()
            .enumerate()
            .filter_map(|(entry, favorite)| (*favorite == Some(id)).then_some(entry))
            .collect()
    }

    pub fn is_favorite_id(&self, id: TrackId) -> bool {
        self.favorites.is_some_and(|list| {
            self.favorite_sources.contains(&id)
                || self.locate(id).is_some_and(|(owner, _)| owner == list)
        })
    }

    /// A row is active when it is the playing entry itself or the Favorites
    /// copy of the playing source entry.
    pub fn row_is_playing(&self, list: usize, index: usize, playing: TrackId) -> bool {
        if self.track_id((list, index)) == Some(playing) {
            return true;
        }
        Some(list) == self.favorites
            && self
                .favorite_ids
                .get(index)
                .is_some_and(|id| *id == Some(playing))
    }

    pub fn favorite_entries(&self, path: &Path) -> Vec<usize> {
        let mut entries = self
            .source_id(path)
            .map(|id| self.favorite_id_entries(id))
            .unwrap_or_default();
        if let Some(indexed) = self.favorite_paths.get(&favorite_key(path)) {
            for &entry in indexed {
                if !entries.contains(&entry) {
                    entries.push(entry);
                }
            }
        }
        entries.sort_unstable();
        entries
    }

    pub fn is_favorite(&self, path: &Path) -> bool {
        self.favorite_paths.contains_key(&favorite_key(path))
            || self
                .source_id(path)
                .is_some_and(|id| self.favorite_sources.contains(&id))
    }

    pub fn add_favorite(&mut self, path: &Path) {
        let id = self.source_id(path);
        let index = self.favorites_index_or_create();
        self.playlists[index].tracks.push(path.to_path_buf());
        self.favorite_ids.push(id);
        self.rebuild_locations();
    }

    pub fn remove_favorite_entries(&mut self, entries: &[usize]) {
        let Some(index) = self.favorites else {
            return;
        };
        for &entry in entries.iter().rev() {
            if entry < self.playlists[index].tracks.len() {
                self.playlists[index].tracks.remove(entry);
            }
            if entry < self.playlists[index].ids.len() {
                self.playlists[index].ids.remove(entry);
            }
            if entry < self.favorite_ids.len() {
                self.favorite_ids.remove(entry);
            }
        }
        self.rebuild_locations();
    }

    #[cfg(test)]
    pub fn toggle_favorite_path(&mut self, path: &Path) -> bool {
        let entries = self.favorite_entries(path);
        if entries.is_empty() {
            self.add_favorite(path);
            return true;
        }
        self.remove_favorite_entries(&entries);
        false
    }

    #[cfg(test)]
    pub fn toggle_favorite_id(&mut self, id: TrackId) -> bool {
        let entries = self.favorite_id_entries(id);
        if !entries.is_empty() {
            self.remove_favorite_entries(&entries);
            return false;
        }
        if let Some(entry) = self
            .favorites
            .and_then(|index| self.playlists.get(index))
            .and_then(|playlist| playlist.ids.iter().position(|&entry| entry == id))
        {
            self.remove_favorite_entries(&[entry]);
            return false;
        }
        if let Some(path) = self.track_path(id).map(PathBuf::from) {
            let legacy = self.favorite_entries(&path);
            if !legacy.is_empty() {
                self.remove_favorite_entries(&legacy);
                return false;
            }
            self.add_favorite(&path);
            return true;
        }
        false
    }

    /// Drop favorites whose source no longer exists and refresh changed paths.
    /// Returns whether the Favorites playlist was actually rewritten, so the
    /// caller can invalidate cached rows and index jobs for that view.
    pub fn prune_favorites(&mut self) -> bool {
        let Some(index) = self.favorites else {
            return false;
        };
        let mut kept = Vec::new();
        for (entry, favorite) in self.favorite_ids.iter().enumerate() {
            let Some(id) = *favorite else {
                if let Some(path) = self.playlists[index].tracks.get(entry).cloned() {
                    kept.push((path, None));
                }
                continue;
            };
            if let Some(path) = self.track_path(id).map(PathBuf::from) {
                kept.push((path, Some(id)));
            }
        }
        let unchanged = kept.len() == self.playlists[index].tracks.len()
            && kept
                .iter()
                .zip(&self.playlists[index].tracks)
                .all(|((path, _), old)| same_path(path, old));
        if unchanged {
            return false;
        }
        self.playlists[index].tracks = kept.iter().map(|(path, _)| path.clone()).collect();
        self.playlists[index].ids.clear();
        self.favorite_ids = kept.into_iter().map(|(_, id)| id).collect();
        self.rebuild_locations();
        true
    }

    pub fn back_up_invalid_json(path: &Path, prefix: &str) -> std::io::Result<PathBuf> {
        let mut original = fs::File::open(path)?;
        let directory = path.parent().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "Missing settings folder")
        })?;
        let mut backup = tempfile::Builder::new()
            .prefix(prefix)
            .suffix(".json")
            .tempfile_in(directory)?;
        std::io::copy(&mut original, &mut backup)?;
        backup.as_file().sync_all()?;
        let (_, backup_path) = backup.keep()?;
        sync_directory(directory)?;
        Ok(backup_path)
    }
}

/// Flush the directory entry after a rename. Syncing the temporary file only
/// makes its contents durable; without a directory flush the rename itself can
/// be lost after a power failure. Windows needs a directory handle opened with
/// `FILE_FLAG_BACKUP_SEMANTICS`, while Unix can simply sync an open directory.
fn sync_directory(path: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::{
            Foundation::{CloseHandle, GENERIC_WRITE, HANDLE},
            Storage::FileSystem::{
                CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE, FILE_SHARE_READ,
                FILE_SHARE_WRITE, FlushFileBuffers, OPEN_EXISTING,
            },
        };
        // `encode_wide` keeps unpaired surrogates intact, unlike a lossy
        // conversion through `str`. `FlushFileBuffers` requires GENERIC_WRITE;
        // a read-only directory handle opens but cannot be flushed.
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let handle = unsafe {
            CreateFileW(
                windows::core::PCWSTR(wide.as_ptr()),
                GENERIC_WRITE.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS,
                HANDLE::default(),
            )
        }?;
        let result = unsafe { FlushFileBuffers(handle) }.map_err(std::io::Error::from);
        unsafe {
            let _ = CloseHandle(handle);
        }
        result
    }
    #[cfg(not(windows))]
    {
        fs::File::open(path)?.sync_all()
    }
}

/// Atomically write already serialized bytes. Kept separate from
/// [`save_json`] so a background writer can do the slow fsync while the UI
/// thread only prepares the snapshot.
pub fn save_bytes(bytes: &[u8], path: &Path) -> std::io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| std::io::Error::other("Settings path has no parent"))?;
    fs::create_dir_all(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    sync_directory(dir)?;
    Ok(())
}

pub fn save_json(value: &impl Serialize, path: &Path) -> std::io::Result<()> {
    save_bytes(&serde_json::to_vec(value)?, path)
}

pub fn collect(paths: Vec<PathBuf>) -> (Vec<PathBuf>, usize) {
    let mut tracks = Vec::new();
    let mut skipped = 0;
    for path in paths {
        if path.is_dir() {
            for entry in walkdir::WalkDir::new(path).sort_by_file_name() {
                match entry {
                    Ok(entry) if entry.file_type().is_file() && supported(entry.path()) => {
                        add_path(entry.into_path(), &mut tracks, &mut skipped);
                    }
                    Err(_) => skipped += 1,
                    _ => {}
                }
            }
        } else if crate::stream::is_stream(&path) {
            tracks.push(path);
        } else if path.is_file() && supported(&path) {
            add_path(path, &mut tracks, &mut skipped);
        } else {
            skipped += 1;
        }
    }
    (tracks, skipped)
}

fn add_path(path: PathBuf, tracks: &mut Vec<PathBuf>, skipped: &mut usize) {
    if crate::archive::is_archive(&path) {
        match crate::archive::entries(&path) {
            Ok(entries) => tracks.extend(entries),
            Err(_) => *skipped += 1,
        }
        return;
    }
    match crate::cue::entries_from_source(&path) {
        Ok(Some(entries)) => tracks.extend(entries),
        Ok(None) => tracks.push(path),
        Err(_) => *skipped += 1,
    }
}

pub fn supported(path: &Path) -> bool {
    crate::cue::reference(path).is_some()
        || crate::audio::ffmpeg::handles(path)
        || crate::archive::is_archive(path)
        || path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| AUDIO.iter().any(|kind| ext.eq_ignore_ascii_case(kind)))
}

#[derive(Default)]
pub struct Media {
    pub title: String,
    pub tagged_title: bool,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub recording_id: String,
    pub track_number: Option<u32>,
    pub cover: Option<Vec<u8>>,
    pub lyrics: String,
}

pub fn file_title(path: &Path) -> String {
    path.file_stem()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

impl Media {
    /// Cheap title-only snapshot for the UI thread. The full tag and cover
    /// read runs on a worker and replaces this once it finishes. CUE entries
    /// resolve to their audio file, matching [`Media::read`].
    pub fn placeholder(path: &Path) -> Self {
        if crate::stream::is_stream(path) {
            return Self::stream(path);
        }
        let cue = crate::cue::resolve(path).ok().flatten();
        let audio = cue.as_ref().map_or(path, |track| track.audio.as_path());
        Self {
            title: file_title(audio),
            ..Self::default()
        }
    }

    /// A radio station: its name, and the current song once the station sends one.
    pub fn stream(path: &Path) -> Self {
        if let Some(track) = crate::stream::media(path) {
            return Self {
                title: track.title,
                artist: track.artist,
                album: track.album,
                ..Self::default()
            };
        }
        let station = crate::stream::label(path);
        let (artist, title) = crate::stream::now_playing(path)
            .map(|text| crate::stream::split_title(&text))
            .unwrap_or_else(|| (String::new(), station.clone()));
        // Not a tagged title: Last.fm does not scrobble radio.
        Self {
            artist,
            title,
            album: station,
            ..Self::default()
        }
    }

    pub fn read(path: &Path) -> Self {
        if crate::stream::is_stream(path) {
            return Self::stream(path);
        }
        let cue = crate::cue::resolve(path).ok().flatten();
        if let Some(track) = cue
            .as_ref()
            .filter(|track| crate::sacd::is_iso(&track.audio))
        {
            // An SACD image has no tags beyond its own text.
            return Self {
                title: track.title.clone(),
                tagged_title: true,
                artist: track.artist.clone(),
                album: track.album.clone(),
                track_number: Some(track.number),
                ..Self::default()
            };
        }
        let path = cue.as_ref().map_or(path, |track| track.audio.as_path());
        let local = crate::archive::local(path).unwrap_or_else(|_| path.to_path_buf());
        let path = local.as_path();
        let mut media = Self {
            title: file_title(path),
            ..Self::default()
        };
        if let Ok(file) = lofty::read_from_path(path) {
            for tag in file.primary_tag().into_iter().chain(file.tags()) {
                if let Some(title) = tag.title().filter(|text| !text.trim().is_empty()) {
                    media.title = title.into_owned();
                    media.tagged_title = true;
                    break;
                }
            }
            for tag in file.primary_tag().into_iter().chain(file.tags()) {
                if media.artist.is_empty() {
                    media.artist = tag
                        .artist()
                        .map(|text| text.into_owned())
                        .unwrap_or_default();
                }
                if media.album.is_empty() {
                    media.album = tag
                        .album()
                        .map(|text| text.into_owned())
                        .unwrap_or_default();
                }
                if media.album_artist.is_empty() {
                    media.album_artist = tag
                        .get_string(ItemKey::AlbumArtist)
                        .unwrap_or_default()
                        .to_owned();
                }
                if media.recording_id.is_empty() {
                    media.recording_id = tag
                        .get_string(ItemKey::MusicBrainzRecordingId)
                        .unwrap_or_default()
                        .to_owned();
                }
                media.track_number = media.track_number.or_else(|| tag.track());
                if media.lyrics.is_empty() {
                    media.lyrics = tag
                        .get_string(ItemKey::Lyrics)
                        .or_else(|| tag.get_string(ItemKey::UnsyncLyrics))
                        .unwrap_or_default()
                        .to_owned();
                }
                if media.cover.is_none() {
                    media.cover = tag
                        .pictures()
                        .iter()
                        .find(|picture| {
                            picture.pic_type() == lofty::picture::PictureType::CoverFront
                        })
                        .or_else(|| tag.pictures().first())
                        .map(|picture| picture.data().to_vec());
                }
            }
        } else if crate::audio::ffmpeg::handles(path)
            && let Some(probe) = crate::audio::ffmpeg::metadata(path)
        {
            if let Some(title) = probe.tag(&["title"]) {
                media.title = title.to_owned();
                media.tagged_title = true;
            }
            media.artist = probe.tag(&["artist"]).unwrap_or_default().to_owned();
            media.album = probe.tag(&["album"]).unwrap_or_default().to_owned();
            media.album_artist = probe
                .tag(&["album_artist", "album artist", "WM/AlbumArtist"])
                .unwrap_or_default()
                .to_owned();
            media.track_number = probe.number(&["track", "tracknumber", "WM/TrackNumber"]);
        }
        if media.cover.is_none()
            && let Some(dir) = path.parent()
        {
            media.cover = [
                "cover.jpg",
                "folder.jpg",
                "cover.png",
                "folder.png",
                "front.jpg",
                "front.png",
                "cover.jpeg",
                "folder.jpeg",
                "front.jpeg",
                "cover.webp",
                "folder.webp",
                "front.webp",
                "album.jpg",
                "album.png",
            ]
            .iter()
            .find_map(|name| fs::read(dir.join(name)).ok());
        }
        if media.lyrics.trim().is_empty() {
            media.lyrics = ["lrc", "txt"]
                .iter()
                .find_map(|ext| fs::read_to_string(path.with_extension(ext)).ok())
                .unwrap_or_default();
        }
        if let Some(track) = cue {
            media.title = track.title;
            media.tagged_title = track.tagged_title;
            media.artist = track.artist;
            media.album = track.album;
            media.album_artist.clear();
            media.recording_id.clear();
            media.track_number = Some(track.number);
            // Embedded and sidecar lyrics belong to the whole disc image.
            media.lyrics.clear();
        }
        media
    }
}

#[cfg(test)]
mod view_format_tests {
    use super::*;

    fn track(title: &str, album: &str, artist: &str) -> TrackInfo {
        TrackInfo {
            title: title.into(),
            album: album.into(),
            album_artist: artist.into(),
            ..TrackInfo::default()
        }
    }

    #[test]
    fn album_sort_keeps_guest_tracks_in_disc_order_and_tags_intact() {
        let mut tracks = vec![
            track("B", "Eternal Grey", "Band; Chris"),
            track("C", "Eternal Grey", "Band"),
            track("A", "Eternal Grey", "Band; Zed"),
            track("D", "Eternal Grey", "Other"),
        ];
        tracks[0].number = Some(2);
        tracks[1].disc = Some(2);
        tracks[2].number = Some(1);
        for t in &mut tracks {
            t.prepare_search(Path::new("x.flac"));
        }
        for group_format in ["", "%album artist% - %album%"] {
            for descending in [false, true] {
                let view = PlaylistView::build_with(
                    tracks.clone(),
                    &ViewSpec {
                        sort: Sort::Album,
                        descending,
                        group_format,
                        ..Default::default()
                    },
                );
                assert_eq!(view.order, [2, 0, 1, 3]);
                assert_eq!(view.rows.len(), 6);
                assert!(
                    matches!(&view.rows[0],PlaylistRow::Album(s) if s.starts_with("Band ") && !s.contains(';'))
                );
                assert_eq!(view.tracks[0].album_artist, "Band; Chris");
            }
        }
    }

    #[test]
    fn indexed_and_unindexed_sorting_agree() {
        let mut tracks = vec![
            track("Öl", "Second", "Åsa"),
            track("öl", "second", "Åsa"),
            track("Alpha", "", "Zoë"),
            track("", "First", "A"),
            track("Z\0a", "First", "A"),
            track("Blue", "First", "A"),
        ];
        for item in &mut tracks {
            item.artist.clone_from(&item.album_artist);
        }
        let mut indexed = tracks.clone();
        for row in &mut indexed {
            row.prepare_search(std::path::Path::new("x.flac"));
        }
        for sort in [Sort::Title, Sort::Artist, Sort::Album] {
            for descending in [false, true] {
                let sorted = PlaylistView::build(indexed.clone(), sort, descending);
                assert_eq!(
                    sorted.order,
                    PlaylistView::build(tracks.clone(), sort, descending).order
                );
                let position = |id| sorted.order.iter().position(|&i| i == id).unwrap();
                assert!(position(0) < position(1));
            }
        }
    }

    #[test]
    fn natural_order_compares_digit_runs_as_numbers() {
        use std::cmp::Ordering::*;
        assert_eq!(natural_cmp("track 9", "track 10"), Less);
        assert_eq!(natural_cmp("10", "9"), Greater);
        assert_eq!(natural_cmp("007", "7"), Equal);
        assert_eq!(natural_cmp("a", "ab"), Less);
        // Characters past ASCII keep their order, digits next to them too.
        assert_eq!(natural_cmp("é2", "é10"), Less);
        assert_eq!(natural_cmp("zz", "é"), Less);
        assert_eq!(natural_cmp("Ω", "é"), Greater);
        assert_eq!(natural_cmp("disc 2 track 03", "disc 2 track 3a"), Less);
        assert_eq!(natural_cmp("9x", "9"), Greater);
    }

    #[test]
    fn format_sort_orders_by_expression_and_keeps_blanks_last() {
        let tracks = vec![
            track("Ten", "", ""),
            track("Nine", "", ""),
            track("", "", ""),
        ];
        let paths: Vec<PathBuf> = ["10.flac", "9.flac", "x.flac"].map(PathBuf::from).into();
        let spec = |descending| ViewSpec {
            sort: Sort::Format,
            descending,
            sort_format: "$if($strcmp(%filename%,x),,%filename%)",
            paths: &paths,
            ..ViewSpec::default()
        };
        assert_eq!(
            PlaylistView::build_with(tracks.clone(), &spec(false)).order,
            [1, 0, 2]
        );
        assert_eq!(
            PlaylistView::build_with(tracks, &spec(true)).order,
            [0, 1, 2]
        );
    }

    #[test]
    fn favorite_grouping_matches_source_and_favorites_rows() {
        let mut library = Library::default();
        library.playlists[0].tracks = vec!["a.flac".into(), "b.flac".into()];
        library.rebuild_locations();
        library.add_favorite(Path::new("b.flac"));
        library.group_format = "$if(%favorite%,Liked,Other)".into();
        let listening = crate::listening::Listening::default();
        for (index, expected) in [
            (0, vec!["Other", "Liked"]),
            (library.favorites.unwrap(), vec!["Liked"]),
        ] {
            let tracks = vec![TrackInfo::default(); library.playlists[index].tracks.len()];
            let view = PlaylistView::for_list(tracks, &library, &listening, index);
            let labels: Vec<_> = view
                .rows
                .iter()
                .filter_map(|row| match row {
                    PlaylistRow::Album(label) => Some(label.as_str()),
                    PlaylistRow::Track(_) => None,
                })
                .collect();
            assert_eq!(labels, expected);
        }
    }

    #[test]
    fn group_format_replaces_album_headers() {
        let tracks = vec![
            track("1", "Moon", "Air"),
            track("2", "Moon", "Air"),
            track("3", "Talkie", "Air"),
        ];
        let headers = |view: &PlaylistView| {
            view.rows
                .iter()
                .filter_map(|row| match row {
                    PlaylistRow::Album(label) => Some(label.clone()),
                    PlaylistRow::Track(_) => None,
                })
                .collect::<Vec<_>>()
        };
        let by_artist = PlaylistView::build_with(
            tracks.clone(),
            &ViewSpec {
                group_format: "%album artist%",
                ..ViewSpec::default()
            },
        );
        assert_eq!(headers(&by_artist), ["Air"]);
        let built_in = PlaylistView::build(tracks, Sort::Added, false);
        assert_eq!(headers(&built_in), ["Air · Moon", "Air · Talkie"]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spotify_settings_keep_newer_profile_values() {
        let saved = serde_json::json!({"header_name":"example","youtube_quality":1080,"spotify_mute_ads":false});
        let library: Library = serde_json::from_value(saved.clone()).unwrap();
        let exported = serde_json::to_value(&library).unwrap();
        assert!(library.spotify_block_ads);
        for field in ["header_name", "youtube_quality", "spotify_mute_ads"] {
            assert_eq!(exported[field], saved[field]);
        }
    }

    #[cfg(windows)]
    #[test]
    fn the_quick_path_key_matches_the_component_walk() {
        for path in [
            r"C:\Music\Artist\01 Song.flac",
            r"c:/Music//Artist/./01 Song.FLAC",
            r"D:\Músik\ΣΑΣ\Björk – Jóga.flac",
            r"E:\a\..\b\",
            r"Z:\",
            r"C:\x\.\.\y.",
            r"C:\Mixed/Separators\\here/",
        ] {
            let path = Path::new(path);
            assert_eq!(
                drive_path_key(path).as_deref(),
                Some(&*components_key(path)),
                "{path:?}"
            );
        }
        for path in [
            r"C:relative\x",
            r"\\server\share\x",
            r"\\?\C:\x",
            "Music/a.flac",
            r".\a",
            "/root",
        ] {
            let path = Path::new(path);
            assert_eq!(drive_path_key(path), None, "{path:?}");
            assert_eq!(path_key(path), components_key(path));
        }
    }

    #[test]
    fn duration_sort_keeps_unknown_tracks_last_and_ties_stable() {
        let tracks = || {
            [Some(241), None, Some(999), Some(241), Some(150), None]
                .into_iter()
                .map(|duration| TrackInfo {
                    duration: duration.map(Duration::from_millis),
                    ..TrackInfo::default()
                })
                .collect()
        };
        assert_eq!(
            PlaylistView::build(tracks(), Sort::Duration, false).order,
            [4, 0, 3, 2, 1, 5]
        );
        assert_eq!(
            PlaylistView::build(tracks(), Sort::Duration, true).order,
            [2, 0, 3, 4, 1, 5]
        );
    }

    #[test]
    fn mute_restores_saved_level_after_restart() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let file = temp.path().join("library.json");
        let mut library = Library {
            volume: 0.12345,
            ..Default::default()
        };
        library.toggle_mute();
        library.save(&file)?;
        let mut restored = Library::load(&file)?;
        assert!(restored.muted);
        restored.toggle_mute();
        assert!(!restored.muted);
        assert_eq!(restored.volume, 0.12345);
        Ok(())
    }

    #[test]
    fn playback_settings_load_old_libraries_and_persist() -> std::io::Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("library.json");
        fs::write(
            &path,
            br#"{"volume":0.25,"playlists":[{"name":"Old","tracks":[]}]}"#,
        )?;

        let mut library = Library::load(&path)?;
        assert_eq!(library.playlists[0].name, "Old");
        assert_eq!(library.volume, 0.25);
        assert!(library.media_keys);
        assert!(library.restore_last_track);
        assert!(!library.restart_track_on_previous);
        assert!(!library.background.enabled);
        assert!(library.named_themes.is_empty());

        library.media_keys = false;
        library.restore_last_track = false;
        library.restart_track_on_previous = true;
        library.playlists[0].sort = Sort::Duration;
        library.playlists[0].descending = true;
        library.background.enabled = true;
        library.named_themes.push(crate::theme::NamedTheme {
            name: "Night show".into(),
            font: Some(PathBuf::from("example.ttf")),
            theme: library.theme,
            background: library.background.clone(),
        });
        library.selected_theme = Some("Night show".into());
        library.save(&path)?;

        let library = Library::load(&path)?;
        assert_eq!(library.playlists[0].name, "Old");
        assert_eq!(library.volume, 0.25);
        assert!(!library.media_keys);
        assert!(!library.restore_last_track);
        assert!(library.restart_track_on_previous);
        assert!(library.playlists[0].sort == Sort::Duration);
        assert!(library.playlists[0].descending);
        assert!(library.background.enabled);
        assert_eq!(library.named_themes[0].name, "Night show");
        assert_eq!(library.selected_theme.as_deref(), Some("Night show"));
        assert_eq!(library.saved_theme_index(), Some(0));
        assert_eq!(
            library.named_themes[0].font.as_deref(),
            Some(Path::new("example.ttf"))
        );
        assert!(library.named_themes[0].background.enabled);
        Ok(())
    }

    #[test]
    fn saved_theme_index_falls_back_to_the_latest_saved_theme() {
        let mut library = Library::default();
        assert_eq!(library.saved_theme_index(), None);

        let theme = library.theme;
        let background = library.background.clone();
        for name in ["First", "Second"] {
            library.named_themes.push(crate::theme::NamedTheme {
                name: name.into(),
                theme,
                font: None,
                background: background.clone(),
            });
        }
        assert_eq!(library.saved_theme_index(), Some(1));

        library.selected_theme = Some("Missing".into());
        assert_eq!(library.saved_theme_index(), None);
    }

    #[test]
    fn serialization_failure_preserves_previous_file() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("library.json");
        Library::default().save(&path)?;
        let before = fs::read(&path)?;
        let invalid = HashMap::from([((1, 2), true)]);
        assert!(save_json(&invalid, &path).is_err());
        assert_eq!(fs::read(&path)?, before);
        Ok(())
    }

    #[test]
    fn backup_retains_original_bytes_and_keeps_prior_backups() -> std::io::Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("library.json");
        let broken_json = b"{\xFF";
        fs::write(&path, broken_json)?;
        assert!(Library::load(&path).is_err());

        let first = Library::back_up_invalid_json(&path, "library.invalid-")?;
        let second = Library::back_up_invalid_json(&path, "library.invalid-")?;
        assert_ne!(first, second);
        assert_eq!(fs::read(&path)?, broken_json);

        Library::default().save(&path)?;
        assert_eq!(fs::read(first)?, broken_json);
        assert_eq!(fs::read(second)?, broken_json);
        assert!(Library::load(&path).is_ok());
        Ok(())
    }

    #[test]
    fn invalid_json_backup_uses_given_prefix() -> std::io::Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("playback.json");
        let broken_json = b"not-json";
        fs::write(&path, broken_json)?;

        let backup = Library::back_up_invalid_json(&path, "playback.invalid-")?;
        let name = backup
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        assert!(name.starts_with("playback.invalid-"));
        assert!(name.ends_with(".json"));
        assert_eq!(fs::read(&backup)?, broken_json);
        assert_eq!(fs::read(&path)?, broken_json);
        Ok(())
    }

    #[test]
    fn save_json_creates_missing_parent_directories() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp
            .path()
            .join("nested")
            .join("settings")
            .join("library.json");
        assert!(!path.parent().unwrap().exists());

        Library::default().save(&path)?;

        assert!(path.is_file());
        assert_eq!(Library::load(&path)?.playlists.len(), 1);
        Ok(())
    }

    #[test]
    fn save_json_reports_error_when_parent_is_a_file() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let parent = temp.path().join("not-a-directory");
        fs::write(&parent, b"occupied")?;
        let path = parent.join("library.json");

        assert!(Library::default().save(&path).is_err());
        assert!(!path.exists());
        assert_eq!(fs::read(&parent)?, b"occupied");
        Ok(())
    }

    #[test]
    fn save_json_failure_leaves_no_temporary_file() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("library.json");
        fs::create_dir(&path)?;

        assert!(Library::default().save(&path).is_err());
        assert!(path.is_dir());
        assert_eq!(fs::read_dir(temp.path())?.count(), 1);
        Ok(())
    }

    #[test]
    fn save_bytes_persists_exact_payload_without_leaving_temporaries() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("nested").join("state.json");
        let payload = br#"{"value":42}"#;

        super::save_bytes(payload, &path)?;

        assert_eq!(fs::read(&path)?, payload);
        assert_eq!(fs::read_dir(path.parent().unwrap())?.count(), 1);
        Ok(())
    }

    #[test]
    fn favorites_create_playlist_without_physical_folder() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("library.json");
        let mut library = Library::default();
        assert_eq!(library.favorites, None);
        assert!(!library.is_favorite(Path::new("song.flac")));

        let index = library.favorites_index_or_create();
        assert_eq!(library.favorites, Some(index));
        assert_eq!(library.playlists[index].name, "Favorites");
        assert_eq!(library.playlists[index].sort, Sort::Album);
        assert!(!library.playlists[index].pinned);
        assert!(library.playlists[index].sidebar_position.is_none());

        library.save(&path)?;
        let entries: Vec<String> = fs::read_dir(temp.path())?
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, ["library.json"]);
        Ok(())
    }

    #[test]
    fn favorites_toggle_adds_and_removes_all_duplicates() {
        let mut library = Library::default();
        library.playlists[0].tracks = vec![PathBuf::from("keep.flac"), PathBuf::from("song.flac")];
        library.rebuild_locations();
        let path = Path::new("song.flac");

        assert!(library.toggle_favorite_path(path));
        assert!(library.is_favorite(path));
        assert_eq!(library.favorite_entries(path), [0]);
        let index = library.favorites.unwrap();
        assert_eq!(library.playlists[index].ids.len(), 1);
        let favorite_id = library.playlists[index].ids[0];
        assert_eq!(*library.locations.get(&favorite_id).unwrap(), (index, 0));

        library.playlists[index].tracks.push(path.to_path_buf());
        library.rebuild_locations();
        assert_eq!(library.favorite_entries(path), [0, 1]);

        assert!(!library.toggle_favorite_path(path));
        assert!(!library.is_favorite(path));
        assert!(library.playlists[index].tracks.is_empty());
        assert!(library.playlists[index].ids.is_empty());
        assert_eq!(library.playlists[0].tracks.len(), 2);
        assert_eq!(library.playlists[0].ids.len(), 2);
        assert!(!library.locations.contains_key(&favorite_id));
    }

    #[test]
    fn favorite_path_lookup_follows_reordered_sources() {
        let mut library = Library::default();
        library.playlists[0].tracks = vec![PathBuf::from("a.flac"), PathBuf::from("song.flac")];
        library.rebuild_locations();
        library.toggle_favorite_path(Path::new("song.flac"));
        assert_eq!(library.favorite_entries(Path::new("song.flac")), [0]);
        #[cfg(windows)]
        assert_eq!(library.favorite_entries(Path::new("SONG.FLAC")), [0]);

        library.playlists[0].tracks.swap(0, 1);
        library.playlists[0].ids.swap(0, 1);
        library.rebuild_locations();
        assert_eq!(library.favorite_entries(Path::new("song.flac")), [0]);
        assert_eq!(library.path_sources.len(), 2);
        assert_eq!(library.favorite_paths.len(), 1);
    }

    #[test]
    fn favorites_persist_selection_sort_and_playable_ids() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("library.json");
        let mut library = Library::default();
        library.playlists[0].tracks = vec![PathBuf::from("song.flac")];
        library.rebuild_locations();
        library.toggle_favorite_path(Path::new("song.flac"));
        let index = library.favorites.unwrap();
        library.playlists[index].sort = Sort::Title;
        library.playlists[index].descending = true;
        library.selected = index;
        library.save(&path)?;

        let loaded = Library::load(&path)?;
        assert_eq!(loaded.favorites, Some(index));
        assert_eq!(loaded.selected, index);
        assert_eq!(loaded.playlists[index].name, "Favorites");
        assert_eq!(loaded.playlists[index].tracks, [PathBuf::from("song.flac")]);
        assert_eq!(loaded.playlists[index].sort, Sort::Title);
        assert!(loaded.playlists[index].descending);
        assert!(loaded.is_favorite(Path::new("song.flac")));

        let id = loaded.playlists[index].ids[0];
        assert_eq!(*loaded.locations.get(&id).unwrap(), (index, 0));

        let infos = vec![
            TrackInfo {
                title: "A".into(),
                ..TrackInfo::default()
            },
            TrackInfo {
                title: "B".into(),
                ..TrackInfo::default()
            },
        ];
        let view = PlaylistView::build(
            infos,
            loaded.playlists[index].sort,
            loaded.playlists[index].descending,
        );
        assert_eq!(view.order, [1, 0]);
        Ok(())
    }

    #[test]
    fn favorites_name_does_not_clobber_existing_playlist() {
        let mut library = Library::default();
        library.playlists.push(Playlist {
            name: "Favorites".into(),
            tracks: Vec::new(),
            ids: Vec::new(),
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
        });

        assert_eq!(library.unique_playlist_name("Favorites"), "Favorites (2)");
        let index = library.favorites_index_or_create();
        assert_eq!(library.playlists[index].name, "Favorites (2)");
        assert_eq!(library.favorites, Some(index));
    }
}

/// `(0..len).map(f)` split over a few threads for long lists.
fn parallel_map<T: Send>(len: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let workers = std::thread::available_parallelism()
        .map_or(1, std::num::NonZero::get)
        .min(8);
    if workers < 2 || len < 4096 {
        return (0..len).map(f).collect();
    }
    let chunk = len.div_ceil(workers);
    let f = &f;
    std::thread::scope(|scope| {
        let parts: Vec<_> = (0..len)
            .step_by(chunk)
            .map(|start| {
                scope.spawn(move || (start..(start + chunk).min(len)).map(f).collect::<Vec<T>>())
            })
            .collect();
        parts
            .into_iter()
            .flat_map(|part| {
                part.join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    })
}

#[cfg(test)]
#[test]
fn parallel_map_keeps_the_order() {
    for len in [0, 5, 4096, 10_001] {
        assert_eq!(
            parallel_map(len, |index| index * 2),
            (0..len).map(|index| index * 2).collect::<Vec<_>>()
        );
    }
}
