//! Identify tracks by their sound: Chromaprint's `fpcalc` (an external
//! program, like the encoders) computes a fingerprint, and AcoustID, with
//! the user's own API key, says which MusicBrainz recordings it belongs to.
//! Only the fingerprint, the duration and the key are sent.

use crate::musicbrainz::{Credit, Heard, MediumSummary, ReleaseHit};
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    process::Command,
    sync::Mutex,
    time::{Duration, Instant},
};

const API: &str = "https://api.acoustid.org/v2/lookup";
/// Matches below this score are too unsure to use.
const MIN_SCORE: f64 = 0.5;

/// `fpcalc.exe`: the path set in Settings, else next to Rust Player, else on PATH.
pub fn locate(configured: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = configured {
        return path.is_file().then(|| path.to_path_buf());
    }
    let beside = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|folder| folder.join("fpcalc.exe")));
    let search = std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).collect::<Vec<_>>())
        .unwrap_or_default();
    beside
        .into_iter()
        .chain(search.into_iter().map(|folder| folder.join("fpcalc.exe")))
        .find(|path| path.is_file())
}

#[derive(Debug, Deserialize)]
pub struct Print {
    pub duration: f64,
    pub fingerprint: String,
}

/// Fingerprints the first two minutes of `file`, as AcoustID expects.
pub fn fingerprint(fpcalc: &Path, file: &Path) -> Result<Print, String> {
    let mut command = Command::new(fpcalc);
    command.args(["-json", "-length", "120"]).arg(file);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let output = command
        .output()
        .map_err(|error| format!("Cannot start fpcalc: {error}"))?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);
        let message = message.lines().last().unwrap_or("").trim();
        return Err(if message.is_empty() {
            "fpcalc could not read the file".to_owned()
        } else {
            format!("fpcalc: {message}")
        });
    }
    serde_json::from_slice(&output.stdout).map_err(|_| "fpcalc gave no fingerprint".to_owned())
}

#[derive(Clone, Debug, Default, Deserialize)]
struct Date {
    #[serde(default)]
    year: u32,
    #[serde(default)]
    month: u32,
    #[serde(default)]
    day: u32,
}

impl Date {
    fn text(&self) -> Option<String> {
        match (self.year, self.month, self.day) {
            (0, _, _) => None,
            (year, 0, _) => Some(format!("{year}")),
            (year, month, 0) => Some(format!("{year}-{month:02}")),
            (year, month, day) => Some(format!("{year}-{month:02}-{day:02}")),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
struct Artist {
    #[serde(default)]
    name: String,
    #[serde(default)]
    joinphrase: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct Release {
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    country: Option<String>,
    #[serde(default)]
    date: Option<Date>,
    #[serde(default)]
    track_count: u32,
    #[serde(default)]
    medium_count: u32,
    #[serde(default)]
    artists: Vec<Artist>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct Recording {
    id: String,
    #[serde(default)]
    artists: Vec<Artist>,
    #[serde(default)]
    releases: Vec<Release>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct Hit {
    #[serde(default)]
    score: f64,
    #[serde(default)]
    recordings: Vec<Recording>,
}

#[derive(Debug, Default, Deserialize)]
struct ErrorText {
    #[serde(default)]
    message: String,
}

#[derive(Debug, Default, Deserialize)]
struct Answer {
    #[serde(default)]
    status: String,
    #[serde(default)]
    results: Vec<Hit>,
    #[serde(default)]
    error: Option<ErrorText>,
}

/// What AcoustID heard in one file.
#[derive(Clone, Debug, Default)]
pub struct Found {
    recordings: Vec<Recording>,
}

static LAST_REQUEST: Mutex<Option<Instant>> = Mutex::new(None);

/// AcoustID allows three requests a second.
fn throttle() {
    let mut last = LAST_REQUEST
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    if let Some(at) = *last {
        let wait = Duration::from_millis(350).saturating_sub(at.elapsed());
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
    }
    *last = Some(Instant::now());
}

pub fn lookup(key: &str, print: &Print) -> Result<Found, String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("AcoustID needs your API key. Add it under Settings → Integrations.".into());
    }
    #[cfg(test)]
    {
        let _ = print;
        crate::test_servers::web(API).and_then(|bytes| {
            read(serde_json::from_slice(&bytes).map_err(|error| format!("AcoustID: {error}"))?)
        })
    }
    #[cfg(not(test))]
    lookup_online(key, print)
}

#[cfg_attr(test, allow(dead_code))]
fn lookup_online(key: &str, print: &Print) -> Result<Found, String> {
    throttle();
    let agent = crate::artwork::https_agent_with_timeout(Duration::from_secs(20));
    let duration = (print.duration.round() as u64).to_string();
    let response = agent
        .post(API)
        .header("User-Agent", crate::musicbrainz::USER_AGENT)
        .send_form([
            ("client", key),
            ("format", "json"),
            ("meta", "recordings releases"),
            ("duration", duration.as_str()),
            ("fingerprint", print.fingerprint.as_str()),
        ]);
    let answer: Answer = match response {
        Err(ureq::Error::StatusCode(400 | 401 | 403)) => {
            return Err("AcoustID did not accept the request. Check the API key.".into());
        }
        Err(ureq::Error::StatusCode(503 | 429)) => {
            return Err("AcoustID is busy right now. Try again in a minute.".into());
        }
        Err(error) => return Err(format!("AcoustID did not answer: {error}")),
        Ok(mut response) => response
            .body_mut()
            .with_config()
            .limit(8 * 1024 * 1024)
            .read_json()
            .map_err(|error| format!("Could not read the AcoustID answer: {error}"))?,
    };
    read(answer)
}

fn read(answer: Answer) -> Result<Found, String> {
    if answer.status != "ok" {
        let message = answer.error.map(|error| error.message).unwrap_or_default();
        return Err(format!("AcoustID: {message}"));
    }
    Ok(Found {
        recordings: answer
            .results
            .into_iter()
            .filter(|hit| hit.score >= MIN_SCORE)
            .flat_map(|hit| hit.recordings)
            .collect(),
    })
}

fn credits(artists: &[Artist]) -> Vec<Credit> {
    artists
        .iter()
        .map(|artist| Credit {
            name: artist.name.clone(),
            joinphrase: artist.joinphrase.clone(),
        })
        .collect()
}

/// The recordings heard in each file, and the releases holding them, the
/// release that holds most of the files first.
pub fn rank(files: &[(PathBuf, Found)]) -> (Heard, Vec<ReleaseHit>) {
    let mut heard = Heard::new();
    // Release id → files on it, and the release itself.
    let mut releases: HashMap<String, (HashSet<&Path>, ReleaseHit)> = HashMap::new();
    for (path, found) in files {
        let ids = heard.entry(path.clone()).or_default();
        for recording in &found.recordings {
            ids.insert(recording.id.clone());
            for release in &recording.releases {
                let entry = releases.entry(release.id.clone()).or_insert_with(|| {
                    let artists = if release.artists.is_empty() {
                        &recording.artists
                    } else {
                        &release.artists
                    };
                    let hit = ReleaseHit {
                        id: release.id.clone(),
                        title: release.title.clone(),
                        artist_credit: credits(artists),
                        date: release.date.as_ref().and_then(Date::text),
                        country: release.country.clone(),
                        track_count: release.track_count,
                        media: Vec::new(),
                        disambiguation: None,
                    };
                    (HashSet::new(), hit)
                });
                entry.0.insert(path.as_path());
                if release.medium_count > 1 && entry.1.media.is_empty() {
                    entry.1.media = vec![MediumSummary {
                        format: Some(format!("{} discs", release.medium_count)),
                    }];
                }
            }
        }
    }
    heard.retain(|_, ids| !ids.is_empty());
    let wanted = files.len() as i64;
    let mut ranked: Vec<(usize, ReleaseHit)> = releases
        .into_values()
        .map(|(files, hit)| (files.len(), hit))
        .collect();
    ranked.sort_by(|(a_files, a), (b_files, b)| {
        b_files
            .cmp(a_files)
            .then_with(|| {
                let distance = |hit: &ReleaseHit| (i64::from(hit.track_count) - wanted).abs();
                distance(a).cmp(&distance(b))
            })
            .then_with(|| a.date.is_none().cmp(&b.date.is_none()))
            .then_with(|| a.date.cmp(&b.date))
            .then_with(|| a.id.cmp(&b.id))
    });
    ranked.truncate(25);
    (heard, ranked.into_iter().map(|(_, hit)| hit).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(json: &str) -> Found {
        read(serde_json::from_str(json).unwrap()).unwrap()
    }

    #[test]
    fn ranks_the_release_most_files_share() {
        let one = answer(
            r#"{"status": "ok", "results": [
                {"score": 0.95, "recordings": [{"id": "r1", "releases": [
                    {"id": "single", "title": "Single", "track_count": 1},
                    {"id": "album", "title": "Album", "track_count": 2,
                     "date": {"year": 2001, "month": 5},
                     "artists": [{"name": "Band"}]}]}]},
                {"score": 0.2, "recordings": [{"id": "wrong"}]}]}"#,
        );
        let two = answer(
            r#"{"status": "ok", "results": [{"score": 0.9, "recordings": [{"id": "r2",
                "releases": [{"id": "album", "title": "Album", "track_count": 2}]}]}]}"#,
        );
        let (heard, hits) = rank(&[("a.flac".into(), one), ("b.flac".into(), two)]);
        assert_eq!(hits[0].id, "album");
        assert_eq!(hits[0].label(), "Album — Band · 2001-05 · 2 tracks");
        assert_eq!(hits[1].id, "single");
        assert!(heard[Path::new("a.flac")].contains("r1"));
        assert!(!heard[Path::new("a.flac")].contains("wrong"));
    }

    #[test]
    fn reports_errors_and_missing_keys() {
        let error = read(
            serde_json::from_str(
                r#"{"status": "error", "error": {"code": 4, "message": "invalid API key"}}"#,
            )
            .unwrap(),
        )
        .unwrap_err();
        assert_eq!(error, "AcoustID: invalid API key");
        let print = Print {
            duration: 1.0,
            fingerprint: "x".into(),
        };
        assert!(lookup("", &print).unwrap_err().contains("API key"));
    }
}
