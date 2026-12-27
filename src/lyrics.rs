//! Online lyrics search.
//!
//! Several services are asked in a fixed order. The first one with
//! time-synced lyrics wins; plain text is only used when no service has
//! synced lyrics. Each service receives only the title and artist; album and
//! duration are used locally to rank the results.

use serde::Deserialize;
use std::{
    io::{self, Write},
    path::Path,
    time::Duration,
};

const USER_AGENT: &str = concat!("RustPlayer/", env!("CARGO_PKG_VERSION"));

/// Names of the services, in the order they are asked.
pub const SERVICES: &str = "LRCLIB, NetEase, KuGou, YouTube Music and lyrics.ovh";

/// Lyrics found online and the service that supplied them.
pub struct Found {
    pub text: String,
    pub source: &'static str,
}

struct Query<'a> {
    title: &'a str,
    artist: &'a str,
    album: &'a str,
    duration: Option<Duration>,
}

#[derive(Debug, PartialEq, Eq)]
struct Hit {
    text: String,
    synced: bool,
}

impl Hit {
    fn new(text: String) -> Option<Self> {
        if text.trim().is_empty() {
            return None;
        }
        let synced = !crate::library::timed_lyrics(&text).is_empty();
        Some(Self { text, synced })
    }
}

type Attempt = Result<Option<Hit>, String>;
type Service = fn(&ureq::Agent, &Query) -> Attempt;

pub fn lookup(
    title: &str,
    artist: &str,
    album: &str,
    duration: Option<Duration>,
) -> Result<Option<Found>, String> {
    let (title, artist) = track_tags(title, artist);
    if title.trim().is_empty() || artist.trim().is_empty() {
        return Err("Online search needs a title and artist tag.".into());
    }
    let query = Query {
        title,
        artist,
        album,
        duration,
    };
    let agent = crate::artwork::https_agent();
    let (short, lead) = primary_tags(title, artist);
    let simplified = Query {
        title: short,
        artist: lead,
        ..query
    };
    let retry = (title, artist) != (short, lead);
    let synced = [
        Some(("LRCLIB", lrclib as Service, &query)),
        retry.then_some(("LRCLIB", lrclib as Service, &simplified)),
        Some(("NetEase", netease as Service, &query)),
        Some(("KuGou", kugou as Service, &simplified)),
    ];
    let found = choose(
        synced
            .into_iter()
            .flatten()
            .map(|(name, fetch, q)| (name, fetch(&agent, q))),
    );
    if matches!(found, Ok(Some(_))) {
        return found;
    }
    let plain: &[(&str, Service)] = &[("YouTube Music", youtube_music), ("lyrics.ovh", lyrics_ovh)];
    let mut answered = found.is_ok();
    for &(name, fetch) in plain {
        match fetch(&agent, &simplified) {
            Ok(Some(hit)) => {
                return Ok(Some(Found {
                    text: hit.text,
                    source: name,
                }));
            }
            Ok(None) => answered = true,
            Err(_) => {}
        }
    }
    if answered { Ok(None) } else { found }
}

/// First synced result wins, otherwise the first plain one. An error is only
/// reported when no service answered at all.
fn choose(
    attempts: impl Iterator<Item = (&'static str, Attempt)>,
) -> Result<Option<Found>, String> {
    let mut plain = None;
    let mut answered = false;
    let mut first_error = None;
    for (source, attempt) in attempts {
        match attempt {
            Ok(Some(hit)) if hit.synced => {
                return Ok(Some(Found {
                    text: hit.text,
                    source,
                }));
            }
            Ok(Some(hit)) => {
                answered = true;
                plain.get_or_insert(Found {
                    text: hit.text,
                    source,
                });
            }
            Ok(None) => answered = true,
            Err(error) => {
                first_error.get_or_insert(error);
            }
        }
    }
    match (plain, first_error) {
        (Some(found), _) => Ok(Some(found)),
        (None, Some(error)) if !answered => Err(error),
        _ => Ok(None),
    }
}

// Some libraries append an explicit-content badge to the actual title tag.
// Keep the original display tag and version qualifiers such as "(Live)".
fn lookup_title(value: &str) -> &str {
    let title = value.trim();
    for badge in ["\u{1f174}\u{fe0f}", "\u{1f174}\u{fe0e}", "\u{1f174}"] {
        if let Some(clean) = title
            .strip_suffix(badge)
            .or_else(|| title.strip_prefix(badge))
        {
            return clean.trim();
        }
    }
    title
}

fn track_tags<'a>(title: &'a str, artist: &'a str) -> (&'a str, &'a str) {
    let title = lookup_title(title);
    let artist = artist.trim();
    if artist.is_empty() || artist.eq_ignore_ascii_case("unknown artist") {
        if let Some((a, t)) = title.split_once(" - ")
            && !a.trim().is_empty()
            && !t.trim().is_empty()
            && !title.contains(['/', '\\'])
            && a.parse::<u32>().is_err()
        {
            return (lookup_title(t), a.trim());
        }
        return (title, "");
    }
    (title, artist)
}
fn primary_tags<'a>(title: &'a str, artist: &'a str) -> (&'a str, &'a str) {
    let cut = |s: &str| {
        let lower = s.to_ascii_lowercase();
        [
            " (feat.",
            " [feat.",
            " (ft.",
            " [ft.",
            " feat. ",
            " ft. ",
            " (official video)",
            " (official audio)",
        ]
        .iter()
        .filter_map(|m| lower.find(m))
        .filter(|&i| i > 0)
        .min()
        .unwrap_or(s.len())
    };
    let lead = artist
        .split(';')
        .next()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or(artist);
    (title[..cut(title)].trim(), lead[..cut(lead)].trim())
}

fn youtube_music(_: &ureq::Agent, q: &Query) -> Attempt {
    Ok(crate::services::music_lyrics(q.title, q.artist, q.duration)?.and_then(Hit::new))
}
fn kugou(agent: &ureq::Agent, q: &Query) -> Attempt {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let read = |mut res: ureq::http::Response<ureq::Body>| {
        res.body_mut()
            .with_config()
            .limit(1024 * 1024)
            .read_json::<serde_json::Value>()
            .map_err(|_| "Invalid KuGou response.".to_owned())
    };
    let error = |e| search_error("KuGou", "lyrics.kugou.com", &e);
    let data = read(
        agent
            .get("https://lyrics.kugou.com/search")
            .query("ver", "1")
            .query("man", "yes")
            .query("client", "pc")
            .query("keyword", format!("{} - {}", q.artist, q.title))
            .call()
            .map_err(error)?,
    )?;
    let Some(rows) = data["candidates"].as_array() else {
        return Ok(None);
    };
    let candidate = rows
        .iter()
        .filter_map(|row| {
            if !row["song"].as_str()?.trim().eq_ignore_ascii_case(q.title)
                || !row["singer"]
                    .as_str()?
                    .trim()
                    .eq_ignore_ascii_case(q.artist)
            {
                return None;
            }
            let delta = q.duration.map_or(0, |t| {
                t.as_millis()
                    .abs_diff(row["duration"].as_u64().unwrap_or_default() as u128)
            });
            (delta <= 4000).then_some((delta, row["id"].as_str()?, row["accesskey"].as_str()?))
        })
        .min_by_key(|r| r.0);
    let Some((_, id, key)) = candidate else {
        return Ok(None);
    };
    let body = read(
        agent
            .get("https://lyrics.kugou.com/download")
            .query("ver", "1")
            .query("client", "pc")
            .query("id", id)
            .query("accesskey", key)
            .query("fmt", "lrc")
            .query("charset", "utf8")
            .call()
            .map_err(error)?,
    )?;
    Ok(body["content"]
        .as_str()
        .and_then(|s| STANDARD.decode(s).ok())
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .and_then(Hit::new)
        .filter(|h| h.synced))
}
// ---------------------------------------------------------------- LRCLIB

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    track_name: String,
    artist_name: String,
    album_name: Option<String>,
    duration: Option<f64>,
    instrumental: bool,
    synced_lyrics: Option<String>,
    plain_lyrics: Option<String>,
}

fn lrclib(agent: &ureq::Agent, query: &Query) -> Attempt {
    let entries: Vec<Entry> = agent
        .get("https://lrclib.net/api/search")
        .header("User-Agent", USER_AGENT)
        .query("track_name", query.title)
        .query("artist_name", query.artist)
        .call()
        .map_err(|error| search_error("LRCLIB", "lrclib.net", &error))?
        .body_mut()
        .with_config()
        .limit(2 * 1024 * 1024)
        .read_json()
        .map_err(|error| format!("Could not read LRCLIB results: {error}"))?;
    Ok(best_match(
        entries,
        query.title,
        query.artist,
        query.album,
        query.duration,
    )
    .and_then(Hit::new))
}

fn best_match(
    entries: Vec<Entry>,
    title: &str,
    artist: &str,
    album: &str,
    duration: Option<Duration>,
) -> Option<String> {
    let normalize = |value: &str| value.trim().to_lowercase();
    let (title, artist, album) = (
        normalize(lookup_title(title)),
        normalize(artist),
        normalize(album),
    );
    entries
        .into_iter()
        .filter_map(|entry| {
            if entry.instrumental
                || normalize(lookup_title(&entry.track_name)) != title
                || normalize(&entry.artist_name) != artist
            {
                return None;
            }
            let same_album = !album.is_empty()
                && entry
                    .album_name
                    .as_deref()
                    .is_some_and(|name| normalize(name) == album);
            let difference = duration
                .zip(entry.duration)
                .map(|(known, found)| (known.as_secs_f64() - found).abs());
            let same_duration = difference.is_some_and(|delta| delta <= 3.0);
            let different_duration = difference.is_some_and(|delta| delta > 3.0);
            let timed = entry.synced_lyrics.filter(|text| !text.trim().is_empty());
            let synced = timed.is_some() && !different_duration && (same_album || same_duration);
            let text = if synced { timed } else { entry.plain_lyrics }
                .filter(|text| !text.trim().is_empty())?;
            Some(((synced, same_duration, same_album), text))
        })
        .max_by_key(|(rank, _)| *rank)
        .map(|(_, text)| text)
}

// --------------------------------------------------------------- NetEase

#[derive(Deserialize)]
struct NeteaseSearch {
    result: Option<NeteaseResult>,
}

#[derive(Deserialize)]
struct NeteaseResult {
    #[serde(default)]
    songs: Vec<NeteaseSong>,
}

#[derive(Deserialize)]
struct NeteaseSong {
    id: u64,
    name: String,
    #[serde(default)]
    artists: Vec<NeteaseArtist>,
    /// Milliseconds.
    duration: Option<u64>,
}

#[derive(Deserialize)]
struct NeteaseArtist {
    name: String,
}

#[derive(Deserialize)]
struct NeteaseLyrics {
    lrc: Option<NeteaseText>,
}

#[derive(Deserialize)]
struct NeteaseText {
    #[serde(default)]
    lyric: String,
}

/// NetEase Cloud Music has a large catalog of synced lyrics, including many
/// tracks LRCLIB lacks. Its web API is public but unofficial.
fn netease(agent: &ureq::Agent, query: &Query) -> Attempt {
    let search: NeteaseSearch = agent
        .get("https://music.163.com/api/search/get")
        .header("User-Agent", USER_AGENT)
        .query("s", format!("{} {}", query.title, query.artist))
        .query("type", "1")
        .query("limit", "10")
        .call()
        .map_err(|error| search_error("NetEase", "music.163.com", &error))?
        .body_mut()
        .with_config()
        .limit(1024 * 1024)
        .read_json()
        .map_err(|error| format!("Could not read NetEase results: {error}"))?;
    let songs = search.result.map(|result| result.songs).unwrap_or_default();
    // Only the two best matches are fetched; a third rarely helps.
    for id in netease_matches(&songs, query).into_iter().take(2) {
        let lyrics: NeteaseLyrics = agent
            .get("https://music.163.com/api/song/lyric")
            .header("User-Agent", USER_AGENT)
            .query("id", id.to_string())
            .query("lv", "1")
            .call()
            .map_err(|error| search_error("NetEase", "music.163.com", &error))?
            .body_mut()
            .with_config()
            .limit(1024 * 1024)
            .read_json()
            .map_err(|error| format!("Could not read NetEase lyrics: {error}"))?;
        if let Some(hit) = lyrics
            .lrc
            .and_then(|lrc| clean_netease(&lrc.lyric))
            .and_then(Hit::new)
        {
            return Ok(Some(hit));
        }
    }
    Ok(None)
}

/// Song IDs whose title and artist match, best first.
fn netease_matches(songs: &[NeteaseSong], query: &Query) -> Vec<u64> {
    let title = simplify(query.title);
    let artists = artist_names(query.artist);
    let mut ranked: Vec<_> = songs
        .iter()
        .filter(|song| simplify(&song.name) == title)
        .filter(|song| {
            song.artists
                .iter()
                .any(|artist| artists.contains(&simplify(&artist.name)))
        })
        .map(|song| {
            let same_duration = query
                .duration
                .zip(song.duration)
                .is_some_and(|(known, found)| {
                    (known.as_secs_f64() - found as f64 / 1000.0).abs() <= 3.0
                });
            let exact_title = song.name.trim().eq_ignore_ascii_case(query.title.trim());
            ((same_duration, exact_title), song.id)
        })
        .collect();
    // Stable sort keeps NetEase's own relevance order among equals.
    ranked.sort_by_key(|(rank, _)| std::cmp::Reverse(*rank));
    ranked.into_iter().map(|(_, id)| id).collect()
}

/// Drops the credit lines NetEase puts before the lyrics ("[00:00.000] 作词 : …")
/// and its "pure music" note for instrumentals.
fn clean_netease(text: &str) -> Option<String> {
    let mut lines = Vec::new();
    for line in text.lines() {
        let mut content = line.trim();
        while let Some(rest) = content
            .strip_prefix('[')
            .and_then(|rest| rest.split_once(']'))
            .map(|(_, rest)| rest)
        {
            content = rest.trim_start();
        }
        if content.contains("纯音乐") {
            return None;
        }
        // Credits, and the empty lines that separate them from the lyrics.
        if is_credit(content) || (lines.is_empty() && content.is_empty()) {
            continue;
        }
        lines.push(line);
    }
    let text = lines.join("\n");
    crate::library::timed_lyrics(&text)
        .iter()
        .any(|(_, line)| !line.trim().is_empty())
        .then_some(text)
}

/// "作词 : Name", "编曲：Name" — a short label without Latin letters, then a colon.
fn is_credit(content: &str) -> bool {
    let Some((label, _)) = content.split_once([':', '：']) else {
        return false;
    };
    let label = label.trim();
    !label.is_empty()
        && label.chars().count() <= 8
        && !label.is_ascii()
        && !label
            .chars()
            .any(|character| character.is_ascii_alphabetic())
}

// ------------------------------------------------------------ lyrics.ovh

#[derive(Deserialize)]
struct Ovh {
    #[serde(default)]
    lyrics: String,
}

/// lyrics.ovh only has plain text, so it is the last fallback.
fn lyrics_ovh(agent: &ureq::Agent, query: &Query) -> Attempt {
    let mut url =
        url::Url::parse("https://api.lyrics.ovh/v1/").map_err(|error| error.to_string())?;
    url.path_segments_mut()
        .map_err(|()| "Invalid lyrics.ovh address".to_string())?
        .pop_if_empty()
        .push(query.artist.trim())
        .push(query.title.trim());
    let response = agent
        .get(url.as_str())
        .header("User-Agent", USER_AGENT)
        .call();
    let found: Ovh = match response {
        Ok(mut response) => response
            .body_mut()
            .with_config()
            .limit(512 * 1024)
            .read_json()
            .map_err(|error| format!("Could not read lyrics.ovh results: {error}"))?,
        // lyrics.ovh answers a miss with 404.
        Err(ureq::Error::StatusCode(404)) => return Ok(None),
        Err(error) => return Err(search_error("lyrics.ovh", "api.lyrics.ovh", &error)),
    };
    Ok(Hit::new(clean_ovh(&found.lyrics)))
}

/// Normalizes line ends and drops the French heading lyrics.ovh sometimes adds.
fn clean_ovh(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let body = match text.split_once('\n') {
        Some((first, rest)) if first.starts_with("Paroles de la chanson") => rest,
        _ => text.as_str(),
    };
    body.trim().to_string()
}

// ---------------------------------------------------------------- shared

/// Lowercase, without bracketed parts like "(Remastered 2011)" or "[Live]".
fn simplify(value: &str) -> String {
    let mut result = String::new();
    let mut depth = 0usize;
    for character in value.chars() {
        match character {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            _ if depth == 0 => result.extend(character.to_lowercase()),
            _ => {}
        }
    }
    result.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The tag's artist and each artist in a "A / B", "A, B", "A & B" or
/// "A feat. B" credit.
fn artist_names(tag: &str) -> Vec<String> {
    let lower = tag.to_lowercase();
    let mut names = vec![simplify(&lower)];
    let mut parts = vec![lower.clone()];
    for separator in [" feat. ", " feat ", " ft. ", " & ", "/", ",", ";", " x "] {
        parts = parts
            .iter()
            .flat_map(|part| {
                part.split(separator)
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .collect();
    }
    names.extend(parts.iter().map(|part| simplify(part)));
    names.retain(|name| !name.is_empty());
    names.dedup();
    names
}

/// Turns network failures into a line a listener can act on. The raw
/// resolver text ("os error 11001") does not say what is wrong.
fn search_error(service: &str, host: &str, error: &ureq::Error) -> String {
    // Windows Sockets: host not found, no data record, try again.
    const DNS_ERRORS: [i32; 3] = [11001, 11002, 11004];
    let not_found = format!(
        "{service} could not be found ({host} did not resolve). Check the internet \
         connection; local lyrics still work."
    );
    let unreachable = format!("{service} is not reachable right now. Local lyrics still work.");
    match error {
        ureq::Error::HostNotFound => not_found,
        ureq::Error::Io(io)
            if io
                .raw_os_error()
                .is_some_and(|code| DNS_ERRORS.contains(&code)) =>
        {
            not_found
        }
        ureq::Error::ConnectionFailed | ureq::Error::Timeout(_) => unreachable,
        ureq::Error::Io(io)
            if matches!(
                io.kind(),
                std::io::ErrorKind::ConnectionRefused
                    | std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::TimedOut
                    | std::io::ErrorKind::NetworkUnreachable
                    | std::io::ErrorKind::HostUnreachable
            ) =>
        {
            unreachable
        }
        ureq::Error::StatusCode(code) => {
            format!("{service} answered with HTTP {code}. Try again later.")
        }
        other => format!("{service} search failed: {other}"),
    }
}

/// Explicit overwrite for the "Save lyrics" action. A second save with edited
/// text must replace the sidecar instead of reporting "already exists".
pub fn overwrite(path: &Path, text: &str) -> io::Result<()> {
    write(path, text, true)
}

/// Automatic save: never replaces a lyrics file that is already there.
pub fn save_new(path: &Path, text: &str) -> io::Result<()> {
    write(path, text, false)
}

/// `.lrc` beside the track for synced lyrics, `.txt` for plain text.
pub fn sidecar(track: &Path, synced: bool) -> std::path::PathBuf {
    track.with_extension(if synced { "lrc" } else { "txt" })
}

fn write(path: &Path, text: &str, replace: bool) -> io::Result<()> {
    let dir = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(text.as_bytes())?;
    file.flush()?;
    if replace {
        file.persist(path)?;
    } else {
        file.persist_noclobber(path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn error(error: &ureq::Error) -> String {
        search_error("LRCLIB", "lrclib.net", error)
    }

    #[test]
    fn explicit_badges_do_not_block_lyrics_or_override_timing_checks() {
        let title = "pray i die \u{1f174}\u{fe0f}";
        assert_eq!(track_tags(title, "Lil Peep"), ("pray i die", "Lil Peep"));
        assert_eq!(
            track_tags("Lil Peep - \u{1f174} pray i die", ""),
            ("pray i die", "Lil Peep")
        );
        assert_eq!(lookup_title("Song (Live) \u{1f174}"), "Song (Live)");
        assert_eq!(lookup_title("Song E"), "Song E");
        let entry = |seconds| Entry {
            track_name: "pray i die".into(),
            artist_name: "Lil Peep".into(),
            album_name: Some("Lil Peep".into()),
            duration: Some(seconds),
            instrumental: false,
            synced_lyrics: Some("[00:01.00]Test".into()),
            plain_lyrics: Some("Test".into()),
        };
        let find = |entries| {
            best_match(
                entries,
                title,
                "Lil Peep",
                "CALIFORNIA GIRLS",
                Some(Duration::from_secs(182)),
            )
        };
        assert_eq!(find(vec![entry(214.)]).as_deref(), Some("Test"));
        assert_eq!(
            find(vec![entry(214.), entry(182.)]).as_deref(),
            Some("[00:01.00]Test")
        );
    }

    #[test]
    fn fallback_tags_preserve_versions() {
        assert_eq!(track_tags("Artist - Song", ""), ("Song", "Artist"));
        assert_eq!(track_tags("01 - Intro", ""), ("01 - Intro", ""));
        assert_eq!(
            primary_tags("Song (Live) [feat. Guest]", "Artist; Guest"),
            ("Song (Live)", "Artist")
        );
    }
    #[test]
    #[ignore = "Live lyrics providers"]
    fn live_extra_lyrics() {
        let agent = crate::artwork::https_agent();
        let q = Query {
            title: "Yellow",
            artist: "Coldplay",
            album: "",
            duration: Some(Duration::from_secs(267)),
        };
        let check = |name: &str, fetch: Service| {
            let hit = fetch(&agent, &q)
                .unwrap()
                .unwrap_or_else(|| panic!("{name} no match"));
            assert!(hit.text.to_lowercase().contains("yellow"), "{name}");
            println!("{name} synced={}", hit.synced);
        };
        check("KuGou", kugou);
        check("YouTube Music", youtube_music);
    }
    fn hit(text: &str) -> Attempt {
        Ok(Hit::new(text.to_string()))
    }

    #[test]
    fn an_unknown_host_reads_as_unreachable_not_as_an_os_error() {
        let dns = ureq::Error::Io(io::Error::from_raw_os_error(11001));
        let message = error(&dns);
        assert!(message.contains("lrclib.net did not resolve"), "{message}");
        assert!(!message.contains("11001"), "{message}");
        assert!(error(&ureq::Error::HostNotFound).contains("did not resolve"));
    }

    #[test]
    fn connection_and_http_failures_get_their_own_messages() {
        let refused = ureq::Error::Io(io::Error::from(io::ErrorKind::ConnectionRefused));
        assert!(error(&refused).contains("not reachable"));
        assert!(error(&ureq::Error::ConnectionFailed).contains("not reachable"));
        assert_eq!(
            search_error("NetEase", "music.163.com", &ureq::Error::StatusCode(503)),
            "NetEase answered with HTTP 503. Try again later."
        );
    }

    #[test]
    fn synced_lyrics_win_and_later_services_are_not_asked() {
        let asked = std::cell::Cell::new(0);
        let attempts = [
            (
                "LRCLIB",
                Box::new(|| hit("plain words")) as Box<dyn Fn() -> Attempt>,
            ),
            ("NetEase", Box::new(|| hit("[00:01.00]synced words"))),
            ("lyrics.ovh", Box::new(|| panic!("must not be asked"))),
        ];
        let found = choose(attempts.iter().map(|(name, fetch)| {
            asked.set(asked.get() + 1);
            (*name, fetch())
        }))
        .unwrap()
        .unwrap();
        assert_eq!(found.source, "NetEase");
        assert_eq!(found.text, "[00:01.00]synced words");
        assert_eq!(asked.get(), 2);
    }

    #[test]
    fn plain_text_is_used_only_when_nothing_is_synced() {
        let found = choose(
            [
                (
                    "LRCLIB",
                    Err("LRCLIB is not reachable right now.".to_string()),
                ),
                ("NetEase", Ok(None)),
                ("lyrics.ovh", hit("plain words")),
            ]
            .into_iter(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(found.source, "lyrics.ovh");
    }

    #[test]
    fn an_error_is_reported_only_when_no_service_answered() {
        let none = choose([("LRCLIB", Err("down".to_string())), ("NetEase", Ok(None))].into_iter());
        assert!(matches!(none, Ok(None)));
        let failed = choose(
            [
                ("LRCLIB", Err("first".to_string())),
                ("NetEase", Err("second".to_string())),
            ]
            .into_iter(),
        );
        assert_eq!(failed.err().as_deref(), Some("first"));
    }

    #[test]
    fn netease_credits_and_instrumental_notes_are_removed() {
        let raw = "[00:00.000] 作词 : Freddie Mercury\n[00:00.050] 编曲：Queen\n[00:00.100]\n\
                   [00:00.136]Is this the real life\n[00:03.872]Note: still a lyric";
        assert_eq!(
            clean_netease(raw).as_deref(),
            Some("[00:00.136]Is this the real life\n[00:03.872]Note: still a lyric")
        );
        assert_eq!(clean_netease("[00:00.00]纯音乐，请欣赏"), None);
        assert_eq!(clean_netease("[00:00.000] 作词 : Someone"), None);
    }

    #[test]
    fn netease_matches_ignore_suffixes_and_prefer_the_right_length() {
        let song = |id, name: &str, artist: &str, ms| NeteaseSong {
            id,
            name: name.into(),
            artists: vec![NeteaseArtist {
                name: artist.into(),
            }],
            duration: Some(ms),
        };
        let songs = [
            song(1, "Bohemian Rhapsody (Live)", "Queen", 328_933),
            song(2, "Bohemian Rhapsody", "Queen", 355_195),
            song(3, "Bohemian Rhapsody", "Someone Else", 355_000),
            song(4, "Another One Bites the Dust", "Queen", 215_000),
        ];
        let query = Query {
            title: "Bohemian Rhapsody",
            artist: "Queen & David Bowie",
            album: "",
            duration: Some(Duration::from_secs(355)),
        };
        assert_eq!(netease_matches(&songs, &query), vec![2, 1]);
    }

    /// Asks the real services. Run with
    /// `cargo test --release --locked live_services -- --ignored --nocapture`.
    #[test]
    #[ignore = "Needs network access to the lyrics services"]
    fn live_services_find_a_well_known_song() {
        let agent = crate::artwork::https_agent();
        let query = Query {
            title: "Bohemian Rhapsody",
            artist: "Queen",
            album: "A Night at the Opera",
            duration: Some(Duration::from_secs(355)),
        };
        for (name, fetch) in [
            ("LRCLIB", lrclib as Service),
            ("NetEase", netease),
            ("lyrics.ovh", lyrics_ovh),
        ] {
            let hit = fetch(&agent, &query)
                .unwrap_or_else(|error| panic!("{name}: {error}"))
                .unwrap_or_else(|| panic!("{name}: no lyrics"));
            println!(
                "{name}: synced={} first line={:?}",
                hit.synced,
                hit.text.lines().next()
            );
            assert!(hit.text.to_lowercase().contains("real life"), "{name}");
        }
    }

    #[test]
    fn lyrics_ovh_text_loses_its_french_heading() {
        assert_eq!(
            clean_ovh("Paroles de la chanson X par Y\r\nLine one\r\nLine two\r\n"),
            "Line one\nLine two"
        );
        assert_eq!(clean_ovh("Line one\nLine two"), "Line one\nLine two");
    }

    #[test]
    fn automatic_save_keeps_an_existing_file_and_picks_the_extension() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let track = dir.path().join("song.flac");
        assert_eq!(sidecar(&track, true), dir.path().join("song.lrc"));
        assert_eq!(sidecar(&track, false), dir.path().join("song.txt"));
        let lrc = sidecar(&track, true);
        save_new(&lrc, "[00:01.00]found online")?;
        assert_eq!(std::fs::read_to_string(&lrc)?, "[00:01.00]found online");
        let second = save_new(&lrc, "[00:01.00]another result");
        assert_eq!(
            second.err().map(|error| error.kind()),
            Some(io::ErrorKind::AlreadyExists)
        );
        assert_eq!(std::fs::read_to_string(&lrc)?, "[00:01.00]found online");
        Ok(())
    }

    #[test]
    fn automatic_saving_is_off_by_default_and_for_old_settings() {
        assert!(!crate::library::Library::default().auto_save_lyrics);
        let old: crate::library::Library = serde_json::from_str("{}").unwrap();
        assert!(!old.auto_save_lyrics);
    }

    #[test]
    fn save_does_not_clobber_and_overwrite_replaces() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("song.lrc");
        write(&path, "first", false)?;
        assert!(write(&path, "second", false).is_err());
        assert_eq!(std::fs::read_to_string(&path)?, "first");
        overwrite(&path, "second")?;
        assert_eq!(std::fs::read_to_string(&path)?, "second");
        Ok(())
    }
}
