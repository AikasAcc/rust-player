//! Tags from MusicBrainz: search releases, look one up, and match its
//! tracks to local files. Requests are limited to one per second, as the
//! MusicBrainz API asks, and carry only a generic user agent with the
//! project's public address; nothing about the user is sent.

use crate::library::TrackInfo;
use lofty::tag::ItemKey;
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

pub(crate) const USER_AGENT: &str = concat!(
    "RustPlayer/",
    env!("CARGO_PKG_VERSION"),
    " ( https://github.com/AikasAcc/rust-player )"
);
const API: &str = "https://musicbrainz.org/ws/2";

static LAST_REQUEST: Mutex<Option<Instant>> = Mutex::new(None);

/// Waits until a second has passed since the previous request.
fn throttle() {
    let mut last = LAST_REQUEST
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    if let Some(at) = *last {
        let wait = Duration::from_millis(1_100).saturating_sub(at.elapsed());
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
    }
    *last = Some(Instant::now());
}

fn get_json<T: serde::de::DeserializeOwned>(
    url: &str,
    query: &[(&str, &str)],
) -> Result<T, String> {
    #[cfg(test)]
    if !crate::test_servers::live() {
        return crate::test_servers::web(url).and_then(|bytes| {
            serde_json::from_slice(&bytes).map_err(|error| format!("MusicBrainz: {error}"))
        });
    }
    get_json_online(url, query)
}

fn get_json_online<T: serde::de::DeserializeOwned>(
    url: &str,
    query: &[(&str, &str)],
) -> Result<T, String> {
    let agent = crate::artwork::https_agent_with_timeout(Duration::from_secs(15));
    let mut attempt = 0;
    loop {
        throttle();
        let mut request = agent
            .get(url)
            .header("User-Agent", USER_AGENT)
            .header("Accept", "application/json");
        for (name, value) in query {
            request = request.query(name, value);
        }
        match request.call() {
            // MusicBrainz answers 503 when it is busy or rate limits; its docs
            // ask clients to back off and retry.
            Err(ureq::Error::StatusCode(503)) if attempt < RETRIES => {
                attempt += 1;
                std::thread::sleep(Duration::from_secs(2 * attempt));
            }
            Err(ureq::Error::StatusCode(503)) => {
                return Err("MusicBrainz is busy right now. Try again in a minute.".into());
            }
            Err(error) => return Err(format!("MusicBrainz did not answer: {error}")),
            Ok(mut response) => {
                return response
                    .body_mut()
                    .with_config()
                    .limit(8 * 1024 * 1024)
                    .read_json()
                    .map_err(|error| format!("Could not read the MusicBrainz answer: {error}"));
            }
        }
    }
}

/// Extra attempts after a 503 before giving up.
const RETRIES: u64 = 2;

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Credit {
    pub name: String,
    #[serde(default)]
    pub joinphrase: String,
}

/// "Artist A feat. Artist B", as MusicBrainz credits it.
pub fn credit_text(credits: &[Credit]) -> String {
    credits
        .iter()
        .map(|credit| format!("{}{}", credit.name, credit.joinphrase))
        .collect::<String>()
        .trim()
        .to_owned()
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct MediumSummary {
    #[serde(default)]
    pub format: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct ReleaseHit {
    pub id: String,
    pub title: String,
    #[serde(rename = "artist-credit", default)]
    pub artist_credit: Vec<Credit>,
    #[serde(default)]
    pub date: Option<String>,
    #[serde(default)]
    pub country: Option<String>,
    #[serde(rename = "track-count", default)]
    pub track_count: u32,
    #[serde(default)]
    pub media: Vec<MediumSummary>,
    #[serde(default)]
    pub disambiguation: Option<String>,
}

impl ReleaseHit {
    pub fn label(&self) -> String {
        let mut parts = vec![format!(
            "{} — {}",
            self.title,
            credit_text(&self.artist_credit)
        )];
        if let Some(note) = self
            .disambiguation
            .as_deref()
            .filter(|note| !note.is_empty())
        {
            parts[0].push_str(&format!(" ({note})"));
        }
        if let Some(date) = self.date.as_deref().filter(|date| !date.is_empty()) {
            parts.push(date.to_owned());
        }
        if let Some(country) = self
            .country
            .as_deref()
            .filter(|country| !country.is_empty())
        {
            parts.push(country.to_owned());
        }
        let formats: Vec<&str> = self
            .media
            .iter()
            .filter_map(|medium| medium.format.as_deref())
            .collect();
        if !formats.is_empty() {
            parts.push(formats.join(" + "));
        }
        if self.track_count > 0 {
            parts.push(format!("{} tracks", self.track_count));
        }
        parts.join(" · ")
    }
}

#[derive(Deserialize)]
struct SearchAnswer {
    #[serde(default)]
    releases: Vec<ReleaseHit>,
}

/// Lucene phrase with quotes and backslashes escaped.
fn phrase(text: &str) -> String {
    let escaped = text.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

pub fn search(artist: &str, album: &str) -> Result<Vec<ReleaseHit>, String> {
    let mut terms = Vec::new();
    if !album.trim().is_empty() {
        terms.push(format!("release:{}", phrase(album.trim())));
    }
    if !artist.trim().is_empty() {
        terms.push(format!("artist:{}", phrase(artist.trim())));
    }
    if terms.is_empty() {
        return Err("Enter an artist or an album to search for".into());
    }
    let query = terms.join(" AND ");
    let answer: SearchAnswer = get_json(
        &format!("{API}/release/"),
        &[("query", &query), ("fmt", "json"), ("limit", "15")],
    )?;
    Ok(answer.releases)
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Recording {
    pub id: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Track {
    #[serde(default)]
    pub id: String,
    pub position: u32,
    pub title: String,
    #[serde(rename = "artist-credit", default)]
    pub artist_credit: Vec<Credit>,
    #[serde(default)]
    pub recording: Recording,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Disc {
    pub id: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Medium {
    pub position: u32,
    #[serde(default)]
    pub tracks: Vec<Track>,
    /// Disc IDs of CDs with this medium; filled by [`by_disc`].
    #[serde(default)]
    pub discs: Vec<Disc>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct ReleaseGroup {
    pub id: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Genre {
    pub name: String,
    #[serde(default)]
    pub count: u32,
}

/// Where a release came from. Only MusicBrainz releases carry MusicBrainz IDs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Source {
    #[default]
    MusicBrainz,
    Discogs,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::MusicBrainz => "MusicBrainz",
            Source::Discogs => "Discogs",
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Release {
    pub id: String,
    pub title: String,
    #[serde(rename = "artist-credit", default)]
    pub artist_credit: Vec<Credit>,
    #[serde(default)]
    pub date: Option<String>,
    #[serde(default)]
    pub media: Vec<Medium>,
    #[serde(rename = "release-group", default)]
    pub release_group: Option<ReleaseGroup>,
    #[serde(default)]
    pub genres: Vec<Genre>,
    #[serde(skip)]
    pub source: Source,
    /// Further fields every matched file gets, such as label and catalog number.
    #[serde(skip)]
    pub extra: Vec<(ItemKey, String)>,
    /// The front cover, when the source names one directly.
    #[serde(skip)]
    pub cover_url: Option<String>,
}

impl Release {
    /// Where the front cover can be downloaded, if anywhere.
    pub fn cover(&self) -> Option<String> {
        match self.source {
            Source::MusicBrainz => Some(format!(
                "https://coverartarchive.org/release/{}/front-500",
                self.id
            )),
            Source::Discogs => self.cover_url.clone(),
        }
    }
}

pub fn release(id: &str) -> Result<Release, String> {
    if !id.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        return Err("Invalid release id".into());
    }
    get_json(
        &format!("{API}/release/{id}"),
        &[
            ("inc", "recordings+artist-credits+release-groups+genres"),
            ("fmt", "json"),
        ],
    )
}

#[derive(Deserialize)]
struct DiscAnswer {
    #[serde(default)]
    releases: Vec<Release>,
}

/// Releases with this CD: by its disc ID, or by a similar table of
/// contents when the ID is not in MusicBrainz yet.
pub fn by_disc(id: &str, toc: &str) -> Result<Vec<Release>, String> {
    if !id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
    {
        return Err("Invalid disc id".into());
    }
    match get_json::<DiscAnswer>(
        &format!("{API}/discid/{id}"),
        &[
            ("toc", toc),
            ("inc", "recordings+artist-credits+release-groups+genres"),
            ("fmt", "json"),
        ],
    ) {
        Ok(answer) => Ok(answer.releases),
        Err(error) if error.contains("404") => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

/// Downloads a front cover found by [`Release::cover`].
pub fn download_cover(url: &str) -> Result<Vec<u8>, String> {
    let agent = crate::artwork::https_agent_with_timeout(Duration::from_secs(20));
    agent
        .get(url)
        .header("User-Agent", USER_AGENT)
        .call()
        .map_err(|error| format!("No front cover found: {error}"))?
        .body_mut()
        .with_config()
        .limit(16 * 1024 * 1024)
        .read_to_vec()
        .map_err(|error| format!("Could not download the cover: {error}"))
}

/// What one local file gets from the release.
#[derive(Clone, Debug)]
pub struct Match {
    pub path: PathBuf,
    pub disc: u32,
    pub number: u32,
    pub title: String,
    pub artist: String,
    pub fields: Vec<(ItemKey, String)>,
}

fn normalized(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Recordings AcoustID heard in each file.
pub type Heard = HashMap<PathBuf, HashSet<String>>;

/// Matches local tracks to the release: by the recording AcoustID heard
/// first, then by disc and track number, then by title, and by order when
/// the counts agree and nothing else matched. Unmatched files are returned
/// separately.
pub fn match_tracks(
    release: &Release,
    tracks: &[(PathBuf, Option<TrackInfo>)],
    with_genre: bool,
    heard: &Heard,
) -> (Vec<Match>, Vec<PathBuf>) {
    let flat: Vec<(&Medium, &Track)> = release
        .media
        .iter()
        .flat_map(|medium| medium.tracks.iter().map(move |track| (medium, track)))
        .collect();
    let single_disc = release.media.len() <= 1;
    let mut used = vec![false; flat.len()];
    let mut chosen: Vec<Option<usize>> = vec![None; tracks.len()];
    let find = |used: &[bool], wanted: &dyn Fn(&Medium, &Track) -> bool| {
        flat.iter()
            .enumerate()
            .find(|(index, (medium, track))| !used[*index] && wanted(medium, track))
            .map(|(index, _)| index)
    };
    for (slot, (path, _)) in tracks.iter().enumerate() {
        let Some(recordings) = heard.get(path) else {
            continue;
        };
        if let Some(index) = find(&used, &|_, track| {
            !track.recording.id.is_empty() && recordings.contains(&track.recording.id)
        }) {
            used[index] = true;
            chosen[slot] = Some(index);
        }
    }
    for (slot, (_, info)) in tracks.iter().enumerate() {
        if chosen[slot].is_some() {
            continue;
        }
        let Some(info) = info else { continue };
        let Some(number) = info.number else { continue };
        let disc = info.disc.unwrap_or(1);
        if let Some(index) = find(&used, &|medium, track| {
            track.position == number && (single_disc || medium.position == disc)
        }) {
            used[index] = true;
            chosen[slot] = Some(index);
        }
    }
    for (slot, (_, info)) in tracks.iter().enumerate() {
        if chosen[slot].is_some() {
            continue;
        }
        let Some(info) = info else { continue };
        let title = normalized(&info.title);
        if title.is_empty() {
            continue;
        }
        if let Some(index) = find(&used, &|_, track| normalized(&track.title) == title) {
            used[index] = true;
            chosen[slot] = Some(index);
        }
    }
    if chosen.iter().all(Option::is_none) && tracks.len() == flat.len() {
        for (slot, entry) in chosen.iter_mut().enumerate() {
            *entry = Some(slot);
        }
    }
    let album_artist = credit_text(&release.artist_credit);
    let mut genres: Vec<&Genre> = release.genres.iter().collect();
    genres.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
    let genre = genres
        .iter()
        .take(3)
        .map(|genre| capitalize(&genre.name))
        .collect::<Vec<_>>()
        .join(crate::tagging::SEPARATOR);
    let mut matches = Vec::new();
    let mut unmatched = Vec::new();
    for (slot, (path, _)) in tracks.iter().enumerate() {
        let Some(index) = chosen[slot] else {
            unmatched.push(path.clone());
            continue;
        };
        let (medium, track) = flat[index];
        let artist = if track.artist_credit.is_empty() {
            album_artist.clone()
        } else {
            credit_text(&track.artist_credit)
        };
        let mut fields = vec![
            (ItemKey::TrackTitle, track.title.clone()),
            (ItemKey::TrackArtist, artist.clone()),
            (ItemKey::AlbumTitle, release.title.clone()),
            (ItemKey::AlbumArtist, album_artist.clone()),
            (ItemKey::TrackNumber, track.position.to_string()),
            (ItemKey::TrackTotal, medium.tracks.len().to_string()),
            (ItemKey::DiscNumber, medium.position.to_string()),
            (ItemKey::DiscTotal, release.media.len().max(1).to_string()),
        ];
        if release.source == Source::MusicBrainz {
            fields.extend([
                (ItemKey::MusicBrainzReleaseId, release.id.clone()),
                (ItemKey::MusicBrainzRecordingId, track.recording.id.clone()),
                (ItemKey::MusicBrainzTrackId, track.id.clone()),
            ]);
            if let Some(group) = &release.release_group {
                fields.push((ItemKey::MusicBrainzReleaseGroupId, group.id.clone()));
            }
        }
        if let Some(date) = release.date.as_deref().filter(|date| !date.is_empty()) {
            fields.push((ItemKey::RecordingDate, date.to_owned()));
        }
        fields.extend(release.extra.iter().cloned());
        if with_genre && !genre.is_empty() {
            fields.push((ItemKey::Genre, genre.clone()));
        }
        fields.retain(|(_, value)| !value.is_empty());
        matches.push(Match {
            path: path.clone(),
            disc: medium.position,
            number: track.position,
            title: track.title.clone(),
            artist,
            fields,
        });
    }
    (matches, unmatched)
}

fn capitalize(text: &str) -> String {
    text.split(' ')
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect::<String>()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Search terms guessed from the selected tracks.
pub fn guess_terms(tracks: &[(PathBuf, Option<TrackInfo>)]) -> (String, String) {
    let first = tracks.iter().find_map(|(_, info)| info.as_ref());
    let artist = first
        .map(|info| {
            if info.album_artist.is_empty() {
                info.artist.clone()
            } else {
                info.album_artist.clone()
            }
        })
        .unwrap_or_default();
    let album = first.map(|info| info.album.clone()).unwrap_or_default();
    let album = if album.is_empty() {
        tracks
            .first()
            .and_then(|(path, _)| path.parent())
            .and_then(Path::file_name)
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    } else {
        album
    };
    (artist, album)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RELEASE: &str = r#"{
        "id": "rel-1", "title": "Album", "date": "1999-04-01",
        "artist-credit": [{"name": "Band", "joinphrase": ""}],
        "release-group": {"id": "group-1"},
        "genres": [{"name": "rock", "count": 3}, {"name": "art pop", "count": 5}],
        "media": [
            {"position": 1, "tracks": [
                {"id": "t1", "position": 1, "title": "Opening", "recording": {"id": "r1"}},
                {"id": "t2", "position": 2, "title": "Duet",
                 "artist-credit": [{"name": "Band", "joinphrase": " feat. "}, {"name": "Guest", "joinphrase": ""}],
                 "recording": {"id": "r2"}}
            ]},
            {"position": 2, "tracks": [
                {"id": "t3", "position": 1, "title": "Encore!", "recording": {"id": "r3"}}
            ]}
        ]
    }"#;

    fn local(title: &str, disc: Option<u32>, number: Option<u32>) -> TrackInfo {
        TrackInfo {
            title: title.into(),
            disc,
            number,
            ..Default::default()
        }
    }

    #[test]
    fn parses_a_release_and_matches_by_number_then_title() {
        let release: Release = serde_json::from_str(RELEASE).unwrap();
        let tracks = vec![
            (
                PathBuf::from("b.flac"),
                Some(local("whatever", Some(1), Some(2))),
            ),
            (PathBuf::from("c.flac"), Some(local("encore", None, None))),
            (PathBuf::from("x.flac"), Some(local("Bonus", None, Some(9)))),
        ];
        let (matches, unmatched) = match_tracks(&release, &tracks, true, &Heard::new());
        assert_eq!(unmatched, [PathBuf::from("x.flac")]);
        assert_eq!(matches[0].title, "Duet");
        assert_eq!(matches[0].artist, "Band feat. Guest");
        assert_eq!((matches[1].disc, matches[1].number), (2, 1));
        let get = |m: &Match, key: ItemKey| {
            m.fields
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v.clone())
        };
        assert_eq!(
            get(&matches[0], ItemKey::AlbumArtist).as_deref(),
            Some("Band")
        );
        assert_eq!(
            get(&matches[0], ItemKey::Genre).as_deref(),
            Some("Art Pop; Rock")
        );
        assert_eq!(get(&matches[0], ItemKey::DiscTotal).as_deref(), Some("2"));
        assert_eq!(
            get(&matches[1], ItemKey::MusicBrainzRecordingId).as_deref(),
            Some("r3")
        );
        let (matches, _) = match_tracks(&release, &tracks, false, &Heard::new());
        assert!(get(&matches[0], ItemKey::Genre).is_none());
    }

    #[test]
    fn falls_back_to_order_when_counts_agree() {
        let release: Release = serde_json::from_str(RELEASE).unwrap();
        let tracks: Vec<_> = ["one", "two", "three"]
            .iter()
            .map(|name| (PathBuf::from(name), Some(local("?", None, None))))
            .collect();
        let (matches, unmatched) = match_tracks(&release, &tracks, false, &Heard::new());
        assert!(unmatched.is_empty());
        assert_eq!(matches[2].title, "Encore!");
    }

    #[test]
    fn heard_recordings_win_over_numbers() {
        let release: Release = serde_json::from_str(RELEASE).unwrap();
        let tracks = vec![(PathBuf::from("a.flac"), Some(local("?", Some(1), Some(1))))];
        let heard = Heard::from([(PathBuf::from("a.flac"), HashSet::from(["r3".to_owned()]))]);
        let (matches, _) = match_tracks(&release, &tracks, false, &heard);
        assert_eq!(matches[0].title, "Encore!");
    }

    #[test]
    fn other_sources_get_no_musicbrainz_ids() {
        let mut release: Release = serde_json::from_str(RELEASE).unwrap();
        release.source = Source::Discogs;
        release.extra = vec![(ItemKey::Label, "Label".into())];
        let tracks = vec![(PathBuf::from("a.flac"), Some(local("?", Some(1), Some(1))))];
        let (matches, _) = match_tracks(&release, &tracks, false, &Heard::new());
        let keys: Vec<&ItemKey> = matches[0].fields.iter().map(|(key, _)| key).collect();
        assert!(keys.contains(&&ItemKey::Label));
        assert!(!keys.contains(&&ItemKey::MusicBrainzReleaseId));
        assert!(!keys.contains(&&ItemKey::MusicBrainzReleaseGroupId));
        assert_eq!(release.cover(), None);
    }

    #[test]
    fn escapes_search_phrases_and_labels_hits() {
        assert_eq!(phrase(r#"Say "Hi" \o/"#), r#""Say \"Hi\" \\o/""#);
        let hit: ReleaseHit = serde_json::from_str(
            r#"{"id":"x","title":"Album","date":"2001","country":"DE","track-count":12,
                "artist-credit":[{"name":"Band"}],"media":[{"format":"CD"}]}"#,
        )
        .unwrap();
        assert_eq!(hit.label(), "Album — Band · 2001 · DE · CD · 12 tracks");
    }

    /// Talks to musicbrainz.org: `cargo test -- --ignored musicbrainz`.
    #[test]
    #[ignore]
    fn musicbrainz_finds_a_known_release() {
        crate::test_servers::go_live();
        let hits = search("Radiohead", "OK Computer").unwrap();
        assert!(!hits.is_empty());
        let release = release(&hits[0].id).unwrap();
        assert!(release.media.iter().map(|m| m.tracks.len()).sum::<usize>() >= 10);
    }

    /// Talks to musicbrainz.org: `cargo test -- --ignored musicbrainz`.
    #[test]
    #[ignore]
    fn musicbrainz_finds_a_cd_by_disc_id() {
        crate::test_servers::go_live();
        let id = "1zOfzhFgYPD05pEMZa8j5o.dR.g-";
        let releases = by_disc(id, "").unwrap();
        assert!(!releases.is_empty());
        let medium = releases[0]
            .media
            .iter()
            .find(|medium| medium.discs.iter().any(|disc| disc.id == id))
            .expect("the medium lists the disc");
        assert_eq!(medium.tracks.len(), 12);
        assert!(!medium.tracks[0].recording.id.is_empty());
    }
}
