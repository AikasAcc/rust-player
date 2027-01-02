//! Internet radio and other HTTP(S) audio streams.
//!
//! A stream is kept in a playlist like a file, as its URL. A station name
//! can follow after `#` (the fragment is never sent to the server), so a
//! playlist entry stays a plain `PathBuf` and needs no extra storage.
//!
//! Opening a stream connects once on the caller's thread, so a wrong address
//! fails right away with a readable message. A background thread then reads
//! the body, strips SHOUTcast/Icecast (ICY) metadata, publishes the current
//! song title and reconnects a few times when the connection drops.

use std::{
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

const USER_AGENT: &str = concat!("RustPlayer/", env!("CARGO_PKG_VERSION"));
/// Chunks buffered ahead of the decoder (16 KiB each).
const BUFFERED_CHUNKS: usize = 256;
const CHUNK: usize = 16 * 1024;
/// Reconnect attempts after the connection dropped, before giving up.
const RECONNECTS: u32 = 4;
/// Playing this long without a drop resets the reconnect count.
const STABLE_AFTER: Duration = Duration::from_secs(30);
/// No audio for this long counts as a dropped stream.
const STALLED_AFTER: Duration = Duration::from_secs(20);
/// Bytes the format probe may read before the stream counts as unsupported.
/// Without a limit, probing an unknown format would read forever.
const PROBE_LIMIT: u64 = 1 << 20;
/// Largest playlist file read when an address points at a playlist.
const PLAYLIST_LIMIT: u64 = 64 * 1024;

/// Why a tool that reads a whole track skips a stream.
pub const NO_END: &str =
    "Internet radio streams have no end, so they cannot be converted, measured or drawn.";

/// True for `http://` and `https://` entries.
pub fn is_stream(path: &Path) -> bool {
    path.as_os_str().to_str().is_some_and(|text| {
        let bytes = text.as_bytes();
        bytes
            .get(..7)
            .is_some_and(|s| s.eq_ignore_ascii_case(b"http://"))
            || bytes
                .get(..8)
                .is_some_and(|s| s.eq_ignore_ascii_case(b"https://"))
    })
}

/// The address to request, without the station name.
pub fn url(path: &Path) -> &str {
    let text = path.as_os_str().to_str().unwrap_or_default();
    text.split_once('#').map_or(text, |(url, _)| url)
}

/// The station name stored with the entry, if any; the title for a track
/// from a media server.
pub fn name(path: &Path) -> Option<&str> {
    let text = path.as_os_str().to_str()?;
    let (_, name) = text.split_once('#')?;
    let name = match name.strip_prefix(MEDIA) {
        Some(fields) => fields.split('|').next().unwrap_or_default(),
        None => name,
    };
    Some(name.trim()).filter(|name| !name.is_empty())
}

/// Marks a track from a media server: a file with an end, not radio.
const MEDIA: &str = "upnp|";

/// What a media server says about one of its tracks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaTrack {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: Option<Duration>,
    pub number: Option<u32>,
}

/// A playlist entry for a media server track: its address, then the tags
/// after `#upnp|`, so the playlist shows them without asking the server.
pub fn media_entry(url: &str, track: &MediaTrack) -> PathBuf {
    let clean = |text: &str| text.trim().replace(['|', '\r', '\n'], " ");
    let url = url.trim();
    let url = url.split_once('#').map_or(url, |(url, _)| url);
    PathBuf::from(format!(
        "{url}#{MEDIA}{}|{}|{}|{}|{}",
        clean(&track.title),
        clean(&track.artist),
        clean(&track.album),
        track
            .duration
            .map_or_else(String::new, |duration| duration.as_millis().to_string()),
        track
            .number
            .map_or_else(String::new, |number| number.to_string()),
    ))
}

/// The tags of a media server track; `None` for radio.
pub fn media(path: &Path) -> Option<MediaTrack> {
    let text = path.as_os_str().to_str()?;
    let (_, fragment) = text.split_once('#')?;
    let mut fields = fragment.strip_prefix(MEDIA)?.split('|');
    let mut next = || fields.next().unwrap_or_default().trim().to_owned();
    Some(MediaTrack {
        title: next(),
        artist: next(),
        album: next(),
        duration: next().parse().ok().map(Duration::from_millis),
        number: next().parse().ok(),
    })
}

pub fn is_media(path: &Path) -> bool {
    media(path).is_some()
}

/// A playlist entry for `url`, with `name` as its station name.
pub fn entry(url: &str, name: &str) -> PathBuf {
    let url = url.trim();
    let url = url.split_once('#').map_or(url, |(url, _)| url);
    let name = name.trim().replace(['\r', '\n'], " ");
    if name.is_empty() {
        PathBuf::from(url)
    } else {
        PathBuf::from(format!("{url}#{name}"))
    }
}

/// Checks a typed address. Returns the entry or why it cannot be used.
pub fn parse(address: &str, name: &str) -> Result<PathBuf, &'static str> {
    let address = address.trim();
    let parsed = url::Url::parse(address)
        .map_err(|_| "Enter a full address such as https://example.com/stream.")?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err("Only http:// and https:// addresses can be played.");
    }
    Ok(entry(address, name))
}

/// What to show for a stream: its name, else the server's host name.
pub fn label(path: &Path) -> String {
    if let Some(name) = name(path) {
        return name.to_owned();
    }
    let url = url(path);
    url::Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .unwrap_or_else(|| url.to_owned())
}

/// Track metadata for a stream entry. No disk or network access.
pub fn info(path: &Path) -> crate::library::TrackInfo {
    if let Some(track) = media(path) {
        return crate::library::TrackInfo {
            title: track.title,
            artist: track.artist,
            album: track.album,
            number: track.number,
            duration: track.duration,
            ..Default::default()
        };
    }
    crate::library::TrackInfo {
        title: label(path),
        album: "Internet radio".into(),
        ..Default::default()
    }
}

static NOW_PLAYING: Mutex<Option<(String, String)>> = Mutex::new(None);

/// The song title the station sent last for `path`, if any.
pub fn now_playing(path: &Path) -> Option<String> {
    let url = url(path);
    let guard = NOW_PLAYING.lock().ok()?;
    guard
        .as_ref()
        .filter(|(playing, _)| playing == url)
        .map(|(_, title)| title.clone())
}

fn set_now_playing(url: &str, title: Option<String>) {
    if let Ok(mut guard) = NOW_PLAYING.lock() {
        *guard = title.map(|title| (url.to_owned(), title));
    }
}

/// Splits an ICY title such as `Artist - Title` into artist and title.
pub fn split_title(text: &str) -> (String, String) {
    match text.split_once(" - ") {
        Some((artist, title)) if !artist.trim().is_empty() && !title.trim().is_empty() => {
            (artist.trim().to_owned(), title.trim().to_owned())
        }
        _ => (String::new(), text.trim().to_owned()),
    }
}

/// `StreamTitle` from an ICY metadata block. Stations send UTF-8 or
/// Windows-1252; an empty title means "no song information".
pub(crate) fn stream_title(block: &[u8]) -> Option<String> {
    let end = block
        .iter()
        .rposition(|&byte| byte != 0)
        .map_or(0, |last| last + 1);
    let block = &block[..end];
    let text = match std::str::from_utf8(block) {
        Ok(text) => text.to_owned(),
        Err(_) => encoding_rs::WINDOWS_1252.decode(block).0.into_owned(),
    };
    let start = text.find("StreamTitle='")? + "StreamTitle='".len();
    let rest = &text[start..];
    let title = rest
        .find("';")
        .map_or(rest.trim_end_matches('\''), |end| &rest[..end]);
    Some(title.trim().to_owned()).filter(|title| !title.is_empty())
}

struct Connection {
    body: Box<dyn Read + Send>,
    metaint: Option<usize>,
    hint: Option<&'static str>,
}

fn agent() -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig};
    ureq::Agent::config_builder()
        .https_only(false)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(15)))
        .timeout_per_read(Some(STALLED_AFTER))
        .tls_config(
            TlsConfig::builder()
                .provider(crate::artwork::TLS_PROVIDER)
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .new_agent()
}

fn describe(error: ureq::Error) -> String {
    match error {
        ureq::Error::StatusCode(404) => "The station address was not found (HTTP 404).".into(),
        ureq::Error::StatusCode(code) => format!("The station answered with HTTP {code}."),
        other => format!("Could not reach the station: {other}"),
    }
}

/// Container hint from the Content-Type header.
fn hint(content_type: &str) -> Option<&'static str> {
    let content_type = content_type.to_ascii_lowercase();
    if content_type.contains("mpeg") && !content_type.contains("mpegurl") {
        Some("mp3")
    } else if content_type.contains("aac") {
        Some("aac")
    } else if content_type.contains("ogg") || content_type.contains("opus") {
        Some("ogg")
    } else if content_type.contains("flac") {
        Some("flac")
    } else if content_type.contains("wav") {
        Some("wav")
    } else {
        None
    }
}

fn is_playlist(content_type: &str, url: &str) -> bool {
    let content_type = content_type.to_ascii_lowercase();
    let path = url
        .split(['?', '#'])
        .next()
        .unwrap_or(url)
        .to_ascii_lowercase();
    content_type.contains("mpegurl")
        || content_type.contains("scpls")
        || path.ends_with(".m3u")
        || path.ends_with(".m3u8")
        || path.ends_with(".pls")
}

/// First stream address in an M3U or PLS playlist.
pub(crate) fn first_entry(playlist: &str) -> Result<String, &'static str> {
    if playlist.contains("#EXT-X-") {
        return Err("HLS streams (.m3u8 with segments) are not supported yet.");
    }
    playlist
        .lines()
        .map(str::trim)
        .map(|line| {
            line.split_once('=')
                .filter(|(key, _)| key.to_ascii_lowercase().starts_with("file"))
                .map_or(line, |(_, value)| value.trim())
        })
        .find(|line| is_stream(Path::new(line)))
        .map(str::to_owned)
        .ok_or("The playlist at this address contains no stream.")
}

fn connect(url: &str) -> Result<Connection, String> {
    connect_following(url, true)
}

fn connect_following(url: &str, follow_playlist: bool) -> Result<Connection, String> {
    let response = agent()
        .get(url)
        .header("User-Agent", USER_AGENT)
        .header("Icy-MetaData", "1")
        .call()
        .map_err(describe)?;
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    };
    let content_type = header("content-type").unwrap_or_default();
    if is_playlist(&content_type, url) {
        if !follow_playlist {
            return Err("The playlist at this address points to another playlist.".into());
        }
        let text = response
            .into_body()
            .with_config()
            .limit(PLAYLIST_LIMIT)
            .read_to_string()
            .map_err(|error| format!("Could not read the station playlist: {error}"))?;
        let next = first_entry(&text)?;
        return connect_following(&next, false);
    }
    if content_type.to_ascii_lowercase().starts_with("text/") {
        return Err("This address is a web page, not an audio stream.".into());
    }
    let metaint = header("icy-metaint")
        .and_then(|value| value.trim().parse::<usize>().ok())
        .filter(|&interval| (1..=1 << 20).contains(&interval));
    Ok(Connection {
        hint: hint(&content_type),
        metaint,
        body: Box::new(response.into_body().into_reader()),
    })
}

enum Stop {
    /// The player no longer wants the stream.
    Closed,
    /// The connection failed; try to reconnect.
    Dropped(String),
}

/// Rewrites MPEG-2 ADTS headers (sync `FFF9`) as MPEG-4 ADTS (`FFF1`).
/// Many AAC stations send MPEG-2 ADTS, which Symphonia does not recognise;
/// for AAC-LC the two differ only in that one ID bit.
#[derive(Default)]
struct AdtsFix {
    pending: Vec<u8>,
    /// Bytes of the current frame still to come in later chunks.
    skip: usize,
}

impl AdtsFix {
    fn push(&mut self, data: &[u8]) -> Vec<u8> {
        self.pending.extend_from_slice(data);
        let mut cursor = self.skip.min(self.pending.len());
        self.skip -= cursor;
        while self.skip == 0 && cursor + 7 <= self.pending.len() {
            let header = &mut self.pending[cursor..];
            if header[0] == 0xFF && header[1] & 0xF6 == 0xF0 {
                let length = (usize::from(header[3] & 3) << 11)
                    | (usize::from(header[4]) << 3)
                    | usize::from(header[5] >> 5);
                if length >= 7 {
                    header[1] &= !0x08;
                    let end = cursor + length;
                    if end > self.pending.len() {
                        self.skip = end - self.pending.len();
                        cursor = self.pending.len();
                    } else {
                        cursor = end;
                    }
                    continue;
                }
            }
            cursor += 1;
        }
        self.pending.drain(..cursor).collect()
    }
}

fn forward(
    url: &str,
    connection: &mut Connection,
    tx: &SyncSender<Result<Vec<u8>, String>>,
) -> Stop {
    let mut buffer = vec![0; CHUNK];
    let mut until_metadata = connection.metaint;
    let mut adts = (connection.hint == Some("aac")).then(AdtsFix::default);
    loop {
        let want = until_metadata.map_or(CHUNK, |left| left.min(CHUNK));
        let read = match connection.body.read(&mut buffer[..want]) {
            Ok(0) => return Stop::Dropped("The station closed the connection.".into()),
            Ok(read) => read,
            Err(error) => return Stop::Dropped(format!("The stream was interrupted: {error}")),
        };
        let audio = match &mut adts {
            Some(fix) => fix.push(&buffer[..read]),
            None => buffer[..read].to_vec(),
        };
        if !audio.is_empty() && tx.send(Ok(audio)).is_err() {
            return Stop::Closed;
        }
        if let (Some(left), Some(interval)) = (until_metadata.as_mut(), connection.metaint) {
            *left -= read;
            if *left == 0 {
                *left = interval;
                let mut length = [0];
                if let Err(error) = connection.body.read_exact(&mut length) {
                    return Stop::Dropped(format!("The stream was interrupted: {error}"));
                }
                let mut block = vec![0; usize::from(length[0]) * 16];
                if let Err(error) = connection.body.read_exact(&mut block) {
                    return Stop::Dropped(format!("The stream was interrupted: {error}"));
                }
                if !block.is_empty() {
                    set_now_playing(url, stream_title(&block));
                }
            }
        }
    }
}

fn pump(url: String, mut connection: Connection, tx: SyncSender<Result<Vec<u8>, String>>) {
    let mut failures = 0;
    loop {
        let started = Instant::now();
        let error = match forward(&url, &mut connection, &tx) {
            Stop::Closed => return,
            Stop::Dropped(error) => error,
        };
        if started.elapsed() >= STABLE_AFTER {
            failures = 0;
        }
        let mut last = error;
        loop {
            failures += 1;
            if failures > RECONNECTS {
                let _ = tx.send(Err(last));
                return;
            }
            thread::sleep(Duration::from_secs(1 << (failures - 1).min(3)));
            match connect(&url) {
                Ok(next) => {
                    connection = next;
                    break;
                }
                Err(error) => last = error,
            }
        }
    }
}

/// The audio bytes of a stream, as a non-seekable media source.
pub struct StreamReader {
    // Symphonia needs a `Sync` source; the lock is only taken through `&mut self`.
    chunks: Mutex<Receiver<Result<Vec<u8>, String>>>,
    current: Vec<u8>,
    position: usize,
    consumed: u64,
    /// Set while the format is probed; reading past `PROBE_LIMIT` then fails.
    probing: Arc<AtomicBool>,
}

/// A connected stream, ready for the format probe.
pub struct Opened {
    pub reader: StreamReader,
    /// Container hint from the server's Content-Type.
    pub hint: Option<&'static str>,
    /// Clear once the format is known, so reading is no longer limited.
    pub probing: Arc<AtomicBool>,
}

impl StreamReader {
    /// Connects to `path`'s address. Blocks for the first response only.
    pub fn open(path: &Path) -> Result<Opened, String> {
        let url = url(path).to_owned();
        set_now_playing(&url, None);
        let connection = connect(&url)?;
        let hint = connection.hint;
        let (tx, chunks) = mpsc::sync_channel(BUFFERED_CHUNKS);
        thread::Builder::new()
            .name("radio-stream".into())
            .spawn(move || pump(url, connection, tx))
            .map_err(|error| error.to_string())?;
        let probing = Arc::new(AtomicBool::new(true));
        Ok(Opened {
            reader: Self {
                chunks: Mutex::new(chunks),
                current: Vec::new(),
                position: 0,
                consumed: 0,
                probing: Arc::clone(&probing),
            },
            hint,
            probing,
        })
    }
}

impl Read for StreamReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.consumed >= PROBE_LIMIT && self.probing.load(Relaxed) {
            return Err(io::Error::other(
                "The station does not send audio in a supported format.",
            ));
        }
        while self.position == self.current.len() {
            let chunks = self
                .chunks
                .get_mut()
                .map_err(|_| io::Error::other("stream reader poisoned"))?;
            match chunks.recv_timeout(STALLED_AFTER * 2) {
                Ok(Ok(chunk)) => {
                    self.current = chunk;
                    self.position = 0;
                }
                Ok(Err(error)) => return Err(io::Error::other(error)),
                Err(RecvTimeoutError::Timeout) => {
                    return Err(io::Error::other("The station stopped sending audio."));
                }
                Err(RecvTimeoutError::Disconnected) => return Ok(0),
            }
        }
        let count = out.len().min(self.current.len() - self.position);
        out[..count].copy_from_slice(&self.current[self.position..self.position + count]);
        self.position += count;
        self.consumed += count as u64;
        Ok(count)
    }
}

impl Seek for StreamReader {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        match position {
            SeekFrom::Current(0) => Ok(self.consumed),
            _ => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "A live stream cannot seek.",
            )),
        }
    }
}

impl symphonia::core::io::MediaSource for StreamReader {
    fn is_seekable(&self) -> bool {
        false
    }

    fn byte_len(&self) -> Option<u64> {
        None
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn media_entries_carry_their_tags() {
        let track = MediaTrack {
            title: "A|B".into(),
            artist: "Band".into(),
            album: "Album".into(),
            duration: Some(Duration::from_millis(61_500)),
            number: Some(3),
        };
        let entry = media_entry("http://192.168.1.5:8200/MediaItems/7.flac", &track);
        assert!(is_stream(&entry));
        assert_eq!(url(&entry), "http://192.168.1.5:8200/MediaItems/7.flac");
        assert_eq!(name(&entry), Some("A B"));
        let back = media(&entry).unwrap();
        assert_eq!(back.artist, "Band");
        assert_eq!(back.duration, Some(Duration::from_millis(61_500)));
        assert_eq!(back.number, Some(3));
        assert_eq!(info(&entry).album, "Album");
        assert!(!is_media(Path::new(
            "https://radio.example/live#Example FM"
        )));
    }

    #[test]
    fn entries_keep_the_station_name_out_of_the_address() {
        let entry = entry(" https://radio.example/live.mp3 ", "Example FM");
        assert!(is_stream(&entry));
        assert_eq!(url(&entry), "https://radio.example/live.mp3");
        assert_eq!(name(&entry), Some("Example FM"));
        assert_eq!(label(&entry), "Example FM");
        let bare = Path::new("HTTP://radio.example:8000/live");
        assert!(is_stream(bare));
        assert_eq!(name(bare), None);
        assert_eq!(label(bare), "radio.example");
        assert!(!is_stream(Path::new("C:/Music/http.mp3")));
        assert!(!is_stream(Path::new("ftp://radio.example/live")));
        assert!(parse("radio.example/live", "").is_err());
        assert!(parse("ftp://radio.example/live", "").is_err());
        assert_eq!(
            parse("http://radio.example/a#old", "New").unwrap(),
            PathBuf::from("http://radio.example/a#New")
        );
    }

    #[test]
    fn icy_titles_are_read_in_utf8_and_windows_1252() {
        assert_eq!(
            stream_title(b"StreamTitle='Artist - Song';StreamUrl='';\0\0"),
            Some("Artist - Song".into())
        );
        assert_eq!(
            stream_title(b"StreamTitle='Caf\xe9';\0"),
            Some("Café".into())
        );
        assert_eq!(
            stream_title("StreamTitle='Café – Ünïcode';".as_bytes()),
            Some("Café – Ünïcode".into())
        );
        assert_eq!(stream_title(b"StreamTitle='';\0\0\0"), None);
        assert_eq!(stream_title(b"\0\0\0\0"), None);
        assert_eq!(
            split_title("Artist - Song - Live"),
            ("Artist".into(), "Song - Live".into())
        );
        assert_eq!(
            split_title("Station jingle"),
            (String::new(), "Station jingle".into())
        );
    }

    #[test]
    fn station_playlists_resolve_to_their_first_stream() {
        let pls = "[playlist]\nNumberOfEntries=2\nFile1=http://a.example/live\nTitle1=A\nFile2=http://b.example/live\n";
        assert_eq!(first_entry(pls).unwrap(), "http://a.example/live");
        let m3u = "#EXTM3U\n#EXTINF:-1,Station\nhttps://c.example/stream\n";
        assert_eq!(first_entry(m3u).unwrap(), "https://c.example/stream");
        assert!(first_entry("#EXTM3U\n#EXT-X-TARGETDURATION:6\nseg1.ts\n").is_err());
        assert!(first_entry("nothing here").is_err());
        assert!(is_playlist("audio/x-scpls", "http://x/listen"));
        assert!(is_playlist("", "http://x/listen.pls?sid=1"));
        assert!(!is_playlist("audio/mpeg", "http://x/live"));
        assert_eq!(hint("audio/mpeg"), Some("mp3"));
        assert_eq!(hint("audio/aacp"), Some("aac"));
        assert_eq!(hint("application/ogg"), Some("ogg"));
    }

    /// A one-connection ICY server sending a 16-bit stereo WAV stream with
    /// a song title in its metadata.
    pub(crate) fn icy_server(interval: usize) -> String {
        use std::{io::Write, net::TcpListener};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/live#Test FM", listener.local_addr().unwrap());
        thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = [0; 1024];
            let _ = socket.read(&mut request);
            let mut audio = Vec::new();
            audio.extend_from_slice(b"RIFF\xff\xff\xff\xffWAVEfmt ");
            audio.extend_from_slice(&16u32.to_le_bytes());
            audio.extend_from_slice(&1u16.to_le_bytes());
            audio.extend_from_slice(&2u16.to_le_bytes());
            audio.extend_from_slice(&44_100u32.to_le_bytes());
            audio.extend_from_slice(&(44_100u32 * 4).to_le_bytes());
            audio.extend_from_slice(&4u16.to_le_bytes());
            audio.extend_from_slice(&16u16.to_le_bytes());
            audio.extend_from_slice(b"data\xff\xff\xff\xff");
            for frame in 0..44_100i32 {
                let sample = ((frame % 100) * 300 - 15_000) as i16;
                audio.extend_from_slice(&sample.to_le_bytes());
                audio.extend_from_slice(&sample.to_le_bytes());
            }
            let header = format!(
                "HTTP/1.0 200 OK
Content-Type: audio/wav
icy-metaint: {interval}

"
            );
            let _ = socket.write_all(header.as_bytes());
            let title = b"StreamTitle='Some Artist - Some Song';";
            let mut block = vec![0u8; title.len().div_ceil(16) * 16];
            block[..title.len()].copy_from_slice(title);
            for piece in audio.chunks(interval) {
                if socket.write_all(piece).is_err() {
                    return;
                }
                if piece.len() == interval {
                    let _ = socket.write_all(&[(block.len() / 16) as u8]);
                    let _ = socket.write_all(&block);
                }
            }
        });
        address
    }

    #[test]
    fn a_local_icy_stream_plays_and_reports_its_song() {
        let address = icy_server(4096);
        let path = Path::new(&address);
        let mut source = crate::audio::decoder::Source::open_with_options(
            path,
            crate::audio::OutputOptions::default(),
        )
        .unwrap();
        assert!(source.live && source.duration.is_none());
        assert_eq!((source.info.rate, source.info.channels), (44_100, 2));
        let mut scratch = None::<symphonia::core::audio::SampleBuffer<f32>>;
        let mut samples = Vec::new();
        while samples.len() < 40_000 {
            samples.extend_from_slice(&source.next(&mut scratch).unwrap().unwrap());
        }
        // Metadata blocks are cut out exactly: every sample is the one sent.
        for (index, sample) in samples.iter().enumerate() {
            let frame = (index / 2) as i32;
            let sent = f32::from(((frame % 100) * 300 - 15_000) as i16) / 32_768.0;
            assert!(
                (sample - sent).abs() < 1e-6,
                "sample {index}: {sample} != {sent}"
            );
        }
        assert!(source.seek(Duration::ZERO).is_ok());
        assert!(source.seek(Duration::from_secs(5)).is_err());
        assert_eq!(
            now_playing(path).as_deref(),
            Some("Some Artist - Some Song")
        );
        let media = crate::library::Media::stream(path);
        assert_eq!(
            (
                media.artist.as_str(),
                media.title.as_str(),
                media.album.as_str()
            ),
            ("Some Artist", "Some Song", "Test FM")
        );
    }

    /// Plays a real station for a few seconds. Needs the network:
    /// `RP_STREAM_TEST=<address> cargo test real_station -- --ignored --nocapture`
    #[test]
    #[ignore = "needs the network and a station address in RP_STREAM_TEST"]
    fn real_station_plays_and_names_its_song() {
        let address = std::env::var("RP_STREAM_TEST").unwrap();
        let path = Path::new(&address);
        let started = Instant::now();
        let mut source = crate::audio::decoder::Source::open_with_options(
            path,
            crate::audio::OutputOptions::default(),
        )
        .unwrap();
        println!(
            "opened in {:?}: {} {} Hz, {} channels",
            started.elapsed(),
            source.info.codec,
            source.info.rate,
            source.info.channels
        );
        let mut scratch = None::<symphonia::core::audio::SampleBuffer<f32>>;
        let wanted = source.info.rate as usize * usize::from(source.info.channels) * 8;
        let mut samples = 0;
        let mut peak = 0f32;
        while samples < wanted {
            let chunk = source.next(&mut scratch).unwrap().unwrap();
            samples += chunk.len();
            peak = chunk
                .iter()
                .fold(peak, |peak, sample| peak.max(sample.abs()));
        }
        println!("decoded 8 s in {:?}, peak {peak:.3}", started.elapsed());
        println!("song: {:?}", now_playing(path));
        assert!(peak > 0.0);
    }

    #[test]
    fn mpeg2_adts_headers_become_mpeg4_across_chunk_borders() {
        // Two 10-byte frames (7-byte header + 3 payload bytes); the payload
        // of the first contains an FFF9 look-alike that must stay untouched.
        let frame = |payload: [u8; 3]| {
            let mut frame = vec![0xFF, 0xF9, 0x50, 0x80, 0x01, 0x40, 0xFC];
            frame.extend_from_slice(&payload);
            frame
        };
        let mut stream = vec![0x12, 0x34];
        stream.extend(frame([0xFF, 0xF9, 0x00]));
        stream.extend(frame([1, 2, 3]));
        let mut fix = AdtsFix::default();
        let mut out = Vec::new();
        for piece in stream.chunks(4) {
            out.extend(fix.push(piece));
        }
        out.extend(fix.push(&[]));
        assert_eq!(out.len(), stream.len());
        assert_eq!(&out[..2], &[0x12, 0x34]);
        assert_eq!(&out[2..4], &[0xFF, 0xF1]);
        assert_eq!(&out[9..12], &[0xFF, 0xF9, 0x00], "payload must not change");
        assert_eq!(&out[12..14], &[0xFF, 0xF1]);
    }

    #[test]
    fn probing_an_unknown_format_stops_after_the_limit() {
        let (tx, chunks) = mpsc::sync_channel(1);
        let mut reader = StreamReader {
            chunks: Mutex::new(chunks),
            current: Vec::new(),
            position: 0,
            consumed: PROBE_LIMIT,
            probing: Arc::new(AtomicBool::new(true)),
        };
        tx.send(Ok(vec![0; 8])).unwrap();
        assert!(reader.read(&mut [0; 8]).is_err());
        reader.probing.store(false, Relaxed);
        assert_eq!(reader.read(&mut [0; 8]).unwrap(), 8);
    }

    #[test]
    fn the_reader_streams_chunks_and_reports_a_lost_station() {
        let (tx, chunks) = mpsc::sync_channel(4);
        let mut reader = StreamReader {
            chunks: Mutex::new(chunks),
            current: Vec::new(),
            position: 0,
            consumed: 0,
            probing: Arc::new(AtomicBool::new(false)),
        };
        tx.send(Ok(b"abc".to_vec())).unwrap();
        tx.send(Ok(b"de".to_vec())).unwrap();
        tx.send(Err("gone".into())).unwrap();
        let mut out = [0; 4];
        assert_eq!(reader.read(&mut out).unwrap(), 3);
        assert_eq!(reader.read(&mut out).unwrap(), 2);
        assert_eq!(reader.stream_position().unwrap(), 5);
        assert_eq!(reader.read(&mut out).unwrap_err().to_string(), "gone");
        drop(tx);
        assert_eq!(reader.read(&mut out).unwrap(), 0);
        assert!(reader.seek(SeekFrom::Start(0)).is_err());
    }
}
