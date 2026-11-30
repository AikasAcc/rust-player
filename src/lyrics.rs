use serde::Deserialize;
use std::{
    io::{self, Write},
    path::Path,
    time::Duration,
};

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

pub fn lookup(
    title: &str,
    artist: &str,
    album: &str,
    duration: Option<Duration>,
) -> Result<Option<String>, String> {
    if title.trim().is_empty() || artist.trim().is_empty() {
        return Err("Online search needs a title and artist tag.".into());
    }
    let entries: Vec<Entry> = crate::artwork::https_agent()
        .get("https://lrclib.net/api/search")
        .header(
            "User-Agent",
            concat!("RustPlayer/", env!("CARGO_PKG_VERSION")),
        )
        .query("track_name", title)
        .query("artist_name", artist)
        .call()
        .map_err(|error| search_error(&error))?
        .body_mut()
        .with_config()
        .limit(2 * 1024 * 1024)
        .read_json()
        .map_err(|error| format!("Could not read LRCLIB results: {error}"))?;

    Ok(best_match(entries, title, artist, album, duration))
}

/// Turns network failures into a line a listener can act on. The raw
/// resolver text ("os error 11001") does not say what is wrong.
fn search_error(error: &ureq::Error) -> String {
    // Windows Sockets: host not found, no data record, try again.
    const DNS_ERRORS: [i32; 3] = [11001, 11002, 11004];
    let unreachable = "LRCLIB is not reachable right now. Local lyrics still work.";
    match error {
        ureq::Error::HostNotFound => {
            "LRCLIB could not be found (lrclib.net did not resolve). Check the internet \
             connection; local lyrics still work."
                .into()
        }
        ureq::Error::Io(io)
            if io
                .raw_os_error()
                .is_some_and(|code| DNS_ERRORS.contains(&code)) =>
        {
            "LRCLIB could not be found (lrclib.net did not resolve). Check the internet \
             connection; local lyrics still work."
                .into()
        }
        ureq::Error::ConnectionFailed | ureq::Error::Timeout(_) => unreachable.into(),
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
            unreachable.into()
        }
        ureq::Error::StatusCode(code) => {
            format!("LRCLIB answered with HTTP {code}. Try again later.")
        }
        other => format!("LRCLIB search failed: {other}"),
    }
}

fn best_match(
    entries: Vec<Entry>,
    title: &str,
    artist: &str,
    album: &str,
    duration: Option<Duration>,
) -> Option<String> {
    let normalize = |value: &str| value.trim().to_lowercase();
    let (title, artist, album) = (normalize(title), normalize(artist), normalize(album));
    entries
        .into_iter()
        .filter_map(|entry| {
            if entry.instrumental
                || normalize(&entry.track_name) != title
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

/// Explicit overwrite for the "Save lyrics" action. A second save with edited
/// text must replace the sidecar instead of reporting "already exists".
pub fn overwrite(path: &Path, text: &str) -> io::Result<()> {
    write(path, text, true)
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

    #[test]
    fn an_unknown_host_reads_as_unreachable_not_as_an_os_error() {
        let dns = ureq::Error::Io(io::Error::from_raw_os_error(11001));
        let message = search_error(&dns);
        assert!(message.contains("did not resolve"), "{message}");
        assert!(!message.contains("11001"), "{message}");
        assert!(search_error(&ureq::Error::HostNotFound).contains("did not resolve"));
    }

    #[test]
    fn connection_and_http_failures_get_their_own_messages() {
        let refused = ureq::Error::Io(io::Error::from(io::ErrorKind::ConnectionRefused));
        assert!(search_error(&refused).contains("not reachable"));
        assert!(search_error(&ureq::Error::ConnectionFailed).contains("not reachable"));
        assert_eq!(
            search_error(&ureq::Error::StatusCode(503)),
            "LRCLIB answered with HTTP 503. Try again later."
        );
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
