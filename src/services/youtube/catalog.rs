//! Public music-video references, never audio streams. Only artist and title
//! leave the player. Keep one request schedule per provider across all rows.
use super::{Result, link, words};
use serde_json::Value;
use std::{
    sync::{Mutex, Weak},
    time::{Duration, Instant},
};

static AUDIO_DB: Mutex<Option<Instant>> = Mutex::new(None);
static MUSIC_BRAINZ: Mutex<Option<Instant>> = Mutex::new(None);
const NO_MATCH: &str =
    "No verified YouTube link in the music catalogs. Paste a video link to save it.";

fn wait(clock: &Mutex<Option<Instant>>, ms: u64, current: &Weak<()>) -> Result<()> {
    loop {
        if current.upgrade().is_none() {
            return Err("Search cancelled.".into());
        }
        let delay = {
            let mut next = clock.lock().unwrap_or_else(|e| e.into_inner());
            let now = Instant::now();
            if let Some(at) = *next
                && at > now
            {
                at - now
            } else {
                *next = Some(now + Duration::from_millis(ms));
                return Ok(());
            }
        };
        std::thread::sleep(delay.min(Duration::from_millis(100)));
    }
}
pub(super) fn request(
    endpoint: &str,
    params: &[(&str, &str)],
    current: &Weak<()>,
) -> Result<Value> {
    let (clock, interval) = if endpoint.starts_with("https://musicbrainz.org/") {
        (&MUSIC_BRAINZ, 1100)
    } else {
        (&AUDIO_DB, 2100)
    };
    wait(clock, interval, current)?;
    let mut req = super::super::agent()
        .get(endpoint)
        .header(
            "User-Agent",
            concat!(
                "RustPlayer/",
                env!("CARGO_PKG_VERSION"),
                " ( https://github.com/AikasAcc/rust-player )"
            ),
        )
        .header("Accept", "application/json");
    for &(k, v) in params {
        req = req.query(k, v);
    }
    let mut response = req
        .call()
        .map_err(|_| "Music catalog offline. Check your connection or paste a video link.")?;
    if !response.status().is_success() {
        return Err("Music catalog unavailable. Try later or paste a video link.".into());
    }
    response
        .body_mut()
        .with_config()
        .limit(2 * 1024 * 1024)
        .read_json()
        .map_err(|_| "Unreadable music catalog response.".into())
}
fn same(v: &Value, text: &str) -> bool {
    let wanted = words(text);
    !wanted.is_empty() && v.as_str().is_some_and(|s| words(s) == wanted)
}
fn audio_db(data: &Value, title: &str, artist: &str) -> Option<String> {
    data["track"].as_array()?.iter().find_map(|row| {
        if !same(&row["strTrack"], title) || !same(&row["strArtist"], artist) {
            return None;
        }
        link(row["strMusicVid"].as_str()?)
    })
}
fn recording_ids(data: &Value, title: &str, artist: &str) -> Vec<String> {
    let mut ids = Vec::new();
    for row in data["recordings"].as_array().into_iter().flatten() {
        if !same(&row["title"], title)
            || !row["artist-credit"].as_array().is_some_and(|credits| {
                credits
                    .iter()
                    .any(|c| same(&c["name"], artist) || same(&c["artist"]["name"], artist))
            })
        {
            continue;
        }
        let Some(id) = row["id"].as_str() else {
            continue;
        };
        if id.len() != 36 || !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
            continue;
        }
        if row["video"] == true {
            ids.insert(0, id.to_string())
        } else {
            ids.push(id.to_string())
        }
    }
    ids
}
fn video_relation(data: &Value) -> Option<String> {
    data["relations"].as_array()?.iter().find_map(|r| {
        if r["ended"] == true {
            return None;
        }
        link(r["url"]["resource"].as_str()?)
    })
}
pub(super) fn lookup(title: &str, artist: &str, current: &Weak<()>) -> Result<String> {
    let artist = artist.split(';').next().unwrap_or("").trim();
    if words(artist).is_empty()
        || words(title).is_empty()
        || title.len() > 512
        || artist.len() > 512
    {
        return Err(NO_MATCH.into());
    }
    // 123 is TheAudioDB's published free access code, shared by all clients.
    let first = request(
        "https://www.theaudiodb.com/api/v1/json/123/searchtrack.php",
        &[("s", artist), ("t", title)],
        current,
    );
    if let Ok(ref data) = first
        && let Some(id) = audio_db(data, title, artist)
    {
        return Ok(id);
    }
    let query = format!(
        r#"recording:"{}" AND artist:"{}""#,
        words(title),
        words(artist)
    );
    let data = request(
        "https://musicbrainz.org/ws/2/recording/",
        &[("query", &query), ("fmt", "json"), ("limit", "12")],
        current,
    )?;
    for id in recording_ids(&data, title, artist).into_iter().take(2) {
        let detail = request(
            &format!("https://musicbrainz.org/ws/2/recording/{id}"),
            &[("fmt", "json"), ("inc", "url-rels")],
            current,
        )?;
        if let Some(video) = video_relation(&detail) {
            return Ok(video);
        }
    }
    Err(NO_MATCH.into())
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn validates_title_artist_and_provider() {
        let data = json!({"track":[{"strTrack":"Yellow","strArtist":"Coldplay","strMusicVid":"https://www.youtube.com/watch?v=yKNxeF4KMsY"}]});
        assert_eq!(
            audio_db(&data, "YELLOW", "coldplay").as_deref(),
            Some("yKNxeF4KMsY")
        );
        assert!(audio_db(&data, "Yellow (Live)", "Coldplay").is_none());
        assert!(audio_db(&data, "Yellow", "Other").is_none());
        assert!(video_relation(&json!({"relations":[{"url":{"resource":"https://bad.example/watch?v=yKNxeF4KMsY"}}]})).is_none());
    }
    #[test]
    fn prefer_video_recording() {
        let row = |id: &str, video: bool| json!({"title":"Track","id":id,"video":video,"artist-credit":[{"name":"Band"}]});
        let data = json!({"recordings":[row(&"a".repeat(36),false),row(&"b".repeat(36),true)]});
        assert_eq!(recording_ids(&data, "Track", "Band")[0], "b".repeat(36));
        assert!(recording_ids(&data, "Track", "Different").is_empty());
    }
    #[test]
    fn abandoned_lookups_never_start() {
        assert!(wait(&Mutex::new(None), 100, &Weak::new()).is_err());
    }
    #[test]
    #[ignore = "live public catalog request"]
    fn public_video_lookup() {
        let owner = std::sync::Arc::new(());
        let found = lookup("Yellow", "Coldplay", &std::sync::Arc::downgrade(&owner)).unwrap();
        assert_eq!(found, "yKNxeF4KMsY");
    }
}
