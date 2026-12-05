//! Tags from Discogs: search releases with the user's personal token and
//! turn a release into the same shape the MusicBrainz lookup uses, so both
//! share one preview. Requests carry the generic user agent and the token,
//! nothing else about the user, and stay under Discogs' 60 per minute.

use crate::musicbrainz::{
    Credit, Genre, Medium, MediumSummary, Release, ReleaseHit, Source, Track,
};
use lofty::tag::ItemKey;
use serde::Deserialize;
use serde_json::Value;
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

const API: &str = "https://api.discogs.com";

static LAST_REQUEST: Mutex<Option<Instant>> = Mutex::new(None);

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
    token: &str,
) -> Result<T, String> {
    let token = token.trim();
    if token.is_empty() {
        return Err(
            "Discogs needs your personal token. Add it under Settings → Integrations.".into(),
        );
    }
    #[cfg(test)]
    {
        let _ = query;
        crate::test_servers::web(url).and_then(|bytes| {
            serde_json::from_slice(&bytes).map_err(|error| format!("Discogs: {error}"))
        })
    }
    #[cfg(not(test))]
    get_json_online(url, query, token)
}

#[cfg_attr(test, allow(dead_code))]
fn get_json_online<T: serde::de::DeserializeOwned>(
    url: &str,
    query: &[(&str, &str)],
    token: &str,
) -> Result<T, String> {
    let agent = crate::artwork::https_agent_with_timeout(Duration::from_secs(15));
    let mut attempt = 0;
    loop {
        throttle();
        let mut request = agent
            .get(url)
            .header("User-Agent", crate::musicbrainz::USER_AGENT)
            .header("Accept", "application/json")
            .header("Authorization", &format!("Discogs token={token}"));
        for (name, value) in query {
            request = request.query(name, value);
        }
        match request.call() {
            Err(ureq::Error::StatusCode(429)) if attempt < 2 => {
                attempt += 1;
                std::thread::sleep(Duration::from_secs(5 * attempt));
            }
            Err(ureq::Error::StatusCode(429)) => {
                return Err("Discogs is limiting requests. Try again in a minute.".into());
            }
            Err(ureq::Error::StatusCode(401)) => {
                return Err(
                    "Discogs did not accept the token. Check it under Settings → Integrations."
                        .into(),
                );
            }
            Err(ureq::Error::StatusCode(404)) => {
                return Err("Discogs does not know this release.".into());
            }
            Err(error) => return Err(format!("Discogs did not answer: {error}")),
            Ok(mut response) => {
                return response
                    .body_mut()
                    .with_config()
                    .limit(8 * 1024 * 1024)
                    .read_json()
                    .map_err(|error| format!("Could not read the Discogs answer: {error}"));
            }
        }
    }
}

#[derive(Deserialize)]
struct SearchHit {
    id: u64,
    #[serde(default)]
    title: String,
    #[serde(default)]
    year: Option<Value>,
    #[serde(default)]
    country: Option<String>,
    #[serde(default)]
    format: Vec<String>,
    #[serde(default)]
    label: Vec<String>,
    #[serde(default)]
    catno: Option<String>,
}

#[derive(Deserialize)]
struct SearchAnswer {
    #[serde(default)]
    results: Vec<SearchHit>,
}

fn text(value: &Option<Value>) -> Option<String> {
    match value.as_ref()? {
        Value::String(text) if !text.is_empty() && text != "0" => Some(text.clone()),
        Value::Number(number) if number.as_u64() != Some(0) => Some(number.to_string()),
        _ => None,
    }
}

fn hit(found: SearchHit) -> ReleaseHit {
    // Discogs titles read "Artist - Album".
    let (artist, title) = found
        .title
        .split_once(" - ")
        .map_or((String::new(), found.title.clone()), |(artist, title)| {
            (artist.to_owned(), title.to_owned())
        });
    let mut note: Vec<String> = found.label.first().cloned().into_iter().collect();
    if let Some(catno) = found
        .catno
        .filter(|catno| !catno.is_empty() && catno != "none")
    {
        note.push(catno);
    }
    let mut formats = found.format;
    formats.dedup();
    ReleaseHit {
        id: found.id.to_string(),
        title,
        artist_credit: vec![Credit {
            name: artist,
            joinphrase: String::new(),
        }],
        date: text(&found.year),
        country: found.country,
        track_count: 0,
        media: formats
            .into_iter()
            .take(3)
            .map(|format| MediumSummary {
                format: Some(format),
            })
            .collect(),
        disambiguation: (!note.is_empty()).then(|| note.join(" ")),
    }
}

pub fn search(artist: &str, album: &str, token: &str) -> Result<Vec<ReleaseHit>, String> {
    let (artist, album) = (artist.trim(), album.trim());
    if artist.is_empty() && album.is_empty() {
        return Err("Enter an artist or an album to search for".into());
    }
    let mut query = vec![("type", "release"), ("per_page", "15")];
    if !artist.is_empty() {
        query.push(("artist", artist));
    }
    if !album.is_empty() {
        query.push(("release_title", album));
    }
    let answer: SearchAnswer = get_json(&format!("{API}/database/search"), &query, token)?;
    Ok(answer.results.into_iter().map(hit).collect())
}

#[derive(Clone, Debug, Default, Deserialize)]
struct Artist {
    name: String,
    #[serde(default)]
    anv: String,
    #[serde(default)]
    join: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct Entry {
    #[serde(default)]
    position: String,
    #[serde(default, rename = "type_")]
    kind: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    artists: Vec<Artist>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct Label {
    #[serde(default)]
    name: String,
    #[serde(default)]
    catno: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct Image {
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    uri: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct DiscogsRelease {
    id: u64,
    title: String,
    #[serde(default)]
    artists: Vec<Artist>,
    #[serde(default)]
    year: Option<Value>,
    #[serde(default)]
    released: Option<String>,
    #[serde(default)]
    genres: Vec<String>,
    #[serde(default)]
    styles: Vec<String>,
    #[serde(default)]
    labels: Vec<Label>,
    #[serde(default)]
    tracklist: Vec<Entry>,
    #[serde(default)]
    images: Vec<Image>,
}

/// "Artist (2)" is how Discogs tells artists of the same name apart.
fn plain_name(name: &str) -> String {
    let name = name.trim();
    if let Some(open) = name.rfind(" (")
        && name.ends_with(')')
        && name[open + 2..name.len() - 1]
            .chars()
            .all(|c| c.is_ascii_digit())
        && open + 3 < name.len()
    {
        return name[..open].to_owned();
    }
    if name == "Various" {
        return "Various Artists".to_owned();
    }
    name.to_owned()
}

fn credits(artists: &[Artist]) -> Vec<Credit> {
    let count = artists.len();
    artists
        .iter()
        .enumerate()
        .map(|(index, artist)| {
            let name = if artist.anv.is_empty() {
                plain_name(&artist.name)
            } else {
                artist.anv.clone()
            };
            let join = artist.join.trim();
            let joinphrase = if index + 1 == count {
                String::new()
            } else if join.is_empty() || join == "," {
                ", ".to_owned()
            } else {
                format!(" {join} ")
            };
            Credit { name, joinphrase }
        })
        .collect()
}

/// The disc a position such as "2-05", "CD2.5" or "Disc 2-1" names; `None`
/// for positions like "7" or "A1" that do not say.
fn disc_of(position: &str) -> Option<u32> {
    let mut rest = position.trim();
    let lower = rest.to_ascii_lowercase();
    for prefix in ["disc", "disk", "dvd", "cd"] {
        if lower.starts_with(prefix) {
            rest = rest[prefix.len()..].trim_start();
            break;
        }
    }
    let (disc, track) = rest.split_once(['-', '.'])?;
    let numeric = |text: &str| !text.is_empty() && text.chars().all(|c| c.is_ascii_digit());
    (numeric(disc) && numeric(track.trim_end_matches(char::is_alphabetic)))
        .then(|| disc.parse().ok())
        .flatten()
}

fn convert(found: DiscogsRelease) -> Release {
    let mut media: Vec<Medium> = Vec::new();
    let mut disc = 1;
    for entry in &found.tracklist {
        // Headings only group tracks; an index track with sub-tracks is one
        // file in nearly every rip, so it counts as one track.
        if entry.kind == "heading" || entry.title.trim().is_empty() {
            continue;
        }
        if let Some(named) = disc_of(&entry.position) {
            disc = named;
        }
        let medium = match media.iter().position(|medium| medium.position == disc) {
            Some(index) => &mut media[index],
            None => {
                media.push(Medium {
                    position: disc,
                    tracks: Vec::new(),
                    discs: Vec::new(),
                });
                media.last_mut().expect("just pushed")
            }
        };
        let position = medium.tracks.len() as u32 + 1;
        medium.tracks.push(Track {
            id: String::new(),
            position,
            title: entry.title.trim().to_owned(),
            artist_credit: credits(&entry.artists),
            recording: Default::default(),
        });
    }
    media.sort_by_key(|medium| medium.position);
    let date = found
        .released
        .as_deref()
        .map(|date| date.trim_end_matches("-00").trim_end_matches("-00"))
        .filter(|date| !date.is_empty() && *date != "0")
        .map(str::to_owned)
        .or_else(|| text(&found.year));
    let genres = found
        .genres
        .iter()
        .chain(&found.styles)
        .enumerate()
        .map(|(index, name)| Genre {
            name: name.clone(),
            count: 1_000 - index as u32,
        })
        .collect();
    let mut extra = Vec::new();
    if let Some(label) = found.labels.first() {
        let name = plain_name(&label.name);
        if !name.is_empty() {
            extra.push((ItemKey::Label, name));
        }
        if !label.catno.is_empty() && !label.catno.eq_ignore_ascii_case("none") {
            extra.push((ItemKey::CatalogNumber, label.catno.clone()));
        }
    }
    let cover_url = found
        .images
        .iter()
        .find(|image| image.kind == "primary")
        .or_else(|| found.images.first())
        .map(|image| image.uri.clone())
        .filter(|uri| uri.starts_with("https://"));
    Release {
        id: found.id.to_string(),
        title: found.title,
        artist_credit: credits(&found.artists),
        date,
        media,
        release_group: None,
        genres,
        source: Source::Discogs,
        extra,
        cover_url,
    }
}

pub fn release(id: &str, token: &str) -> Result<Release, String> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_digit()) {
        return Err("Invalid release id".into());
    }
    let found: DiscogsRelease = get_json(&format!("{API}/releases/{id}"), &[], token)?;
    Ok(convert(found))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RELEASE: &str = r#"{
        "id": 42, "title": "Double", "year": 1999, "released": "1999-04-00",
        "artists": [{"name": "Band (2)", "anv": "", "join": "&"}, {"name": "Guest", "anv": "", "join": ""}],
        "genres": ["Electronic"], "styles": ["Synth-pop", "House"],
        "labels": [{"name": "Label (3)", "catno": "LAB 001"}],
        "images": [{"type": "secondary", "uri": "https://i.example/b.jpg"},
                   {"type": "primary", "uri": "https://i.example/a.jpg"}],
        "tracklist": [
            {"position": "", "type_": "heading", "title": "CD 1"},
            {"position": "1-1", "type_": "track", "title": "One"},
            {"position": "1-2", "type_": "track", "title": "Two",
             "artists": [{"name": "Other", "anv": "Otto", "join": ""}]},
            {"position": "2-1", "type_": "track", "title": "Three"},
            {"position": "", "type_": "index", "title": "Medley"}
        ]
    }"#;

    #[test]
    fn converts_a_release_with_discs_labels_and_covers() {
        let found: DiscogsRelease = serde_json::from_str(RELEASE).unwrap();
        let release = convert(found);
        assert_eq!(release.source, Source::Discogs);
        assert_eq!(release.date.as_deref(), Some("1999-04"));
        assert_eq!(
            crate::musicbrainz::credit_text(&release.artist_credit),
            "Band & Guest"
        );
        assert_eq!(release.media.len(), 2);
        assert_eq!(release.media[0].tracks.len(), 2);
        assert_eq!(release.media[1].tracks[1].title, "Medley");
        assert_eq!(release.media[1].tracks[1].position, 2);
        assert_eq!(
            crate::musicbrainz::credit_text(&release.media[0].tracks[1].artist_credit),
            "Otto"
        );
        assert_eq!(
            release.extra,
            vec![
                (ItemKey::Label, "Label".to_owned()),
                (ItemKey::CatalogNumber, "LAB 001".to_owned())
            ]
        );
        assert_eq!(release.cover().as_deref(), Some("https://i.example/a.jpg"));
        let (matches, _) = crate::musicbrainz::match_tracks(
            &release,
            &[(
                std::path::PathBuf::from("a.flac"),
                Some(crate::library::TrackInfo {
                    disc: Some(2),
                    number: Some(1),
                    ..Default::default()
                }),
            )],
            true,
            &Default::default(),
        );
        assert_eq!(matches[0].title, "Three");
        let genre = matches[0]
            .fields
            .iter()
            .find(|(key, _)| *key == ItemKey::Genre)
            .map(|(_, value)| value.as_str());
        assert_eq!(genre, Some("Electronic; Synth-pop; House"));
    }

    #[test]
    fn reads_positions_and_names() {
        assert_eq!(disc_of("2-05"), Some(2));
        assert_eq!(disc_of("CD3.1"), Some(3));
        assert_eq!(disc_of("Disc 2-1"), Some(2));
        assert_eq!(disc_of("1-2a"), Some(1));
        assert_eq!(disc_of("A1"), None);
        assert_eq!(disc_of("7"), None);
        assert_eq!(plain_name("Nirvana (2)"), "Nirvana");
        assert_eq!(plain_name("Live (Band)"), "Live (Band)");
        assert_eq!(plain_name("Various"), "Various Artists");
    }

    #[test]
    fn turns_search_hits_into_labels() {
        let answer: SearchAnswer = serde_json::from_str(
            r#"{"results": [{"id": 7, "title": "Band - Album", "year": "2001", "country": "UK",
                "format": ["Vinyl", "LP", "Album"], "label": ["Label"], "catno": "LP 1"}]}"#,
        )
        .unwrap();
        let hits: Vec<ReleaseHit> = answer.results.into_iter().map(hit).collect();
        assert_eq!(
            hits[0].label(),
            "Album — Band (Label LP 1) · 2001 · UK · Vinyl + LP + Album"
        );
    }

    #[test]
    fn asks_for_a_token_first() {
        let error = search("Band", "Album", " ").unwrap_err();
        assert!(error.contains("token"));
    }
}
