use serde_json::{Value, json};
#[cfg(windows)]
use std::{
    fs::{File, OpenOptions},
    os::windows::io::AsRawHandle,
};
use std::{
    io::{Read, Write},
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
#[cfg(windows)]
use windows::Win32::{Foundation::HANDLE, System::Pipes::PeekNamedPipe};

/// Discord's local IPC: a named pipe on Windows, a Unix socket elsewhere.
#[cfg(windows)]
type Pipe = File;
#[cfg(not(windows))]
type Pipe = std::os::unix::net::UnixStream;

const PROJECT_URL: &str = "https://github.com/AikasAcc/rust-player";

const PLAYER_ART: &str =
    "https://raw.githubusercontent.com/AikasAcc/rust-player/main/assets/icon.png";

fn artist_name(name: &str) -> Option<&str> {
    let name = name.trim();
    (!name.is_empty()
        && ![
            "unknown artist",
            "unknown",
            "<unknown>",
            "various artists",
            "n/a",
        ]
        .iter()
        .any(|placeholder| name.eq_ignore_ascii_case(placeholder)))
    .then_some(name)
}

/// Keep fallback credits local to presence and public cover matching.
/// Never replace the original tags used for playback or scrobbling.
pub fn credits<'a>(
    media: &'a crate::library::Media,
    indexed: Option<&'a crate::library::TrackInfo>,
) -> (&'a str, &'a str, &'a str) {
    let album = if media.album.trim().is_empty() {
        indexed.map_or("", |t| t.album.trim())
    } else {
        media.album.trim()
    };
    let raw = media.title.trim();
    let mut title = raw;
    let mut artist =
        artist_name(&media.artist).or_else(|| indexed.and_then(|t| artist_name(&t.artist)));
    if !media.tagged_title
        && let Some((prefix, song)) = raw.split_once(" - ")
        && let Some(prefix) = artist_name(prefix)
        && !song.trim().is_empty()
        && prefix.chars().any(char::is_alphabetic)
        && artist.is_none_or(|a| a.eq_ignore_ascii_case(prefix))
    {
        title = song.trim();
        artist = Some(prefix);
    }
    let artist = artist
        .or_else(|| artist_name(&media.album_artist))
        .or_else(|| indexed.and_then(|t| artist_name(&t.album_artist)))
        .unwrap_or_default();
    (title, artist, album)
}

pub fn fallback(asset: &str) -> &str {
    let asset = asset.trim();
    if asset.is_empty() { PLAYER_ART } else { asset }
}

pub struct Activity {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub artwork: String,
    pub fallback_artwork: String,
    pub elapsed: Duration,
    pub duration: Option<Duration>,
}

struct Update {
    id: Option<String>,
    activity: Option<Activity>,
    sent_at: SystemTime,
}

pub struct Presence {
    tx: mpsc::Sender<Update>,
    status: Arc<Mutex<String>>,
}

impl Presence {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        let status = Arc::new(Mutex::new("Sharing is off".to_owned()));
        let worker_status = Arc::clone(&status);
        std::thread::spawn(move || run(rx, worker_status));
        Self { tx, status }
    }

    pub fn status(&self) -> String {
        self.status.lock().expect("status lock").clone()
    }

    pub fn update(&self, id: Option<String>, activity: Option<Activity>) {
        if self
            .tx
            .send(Update {
                id,
                activity,
                sent_at: SystemTime::now(),
            })
            .is_err()
        {
            worker_stopped(&self.status);
        }
    }
}

/// Without this the UI would keep showing the last successful Discord status
/// forever if the worker thread panicked.
fn worker_stopped(status: &Arc<Mutex<String>>) {
    if let Ok(mut status) = status.lock() {
        *status = "Discord status worker stopped unexpectedly.".into();
    }
}

fn run(rx: mpsc::Receiver<Update>, status: Arc<Mutex<String>>) {
    let mut connection: Option<(String, Rpc)> = None;
    let mut current = None;
    loop {
        // An inactive session needs no heartbeat. A new play or shutdown
        // wakes the worker immediately.
        let received = if current.is_some() {
            rx.recv_timeout(Duration::from_secs(15))
        } else {
            rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected)
        };
        let mut update = match received {
            Ok(update) => update,
            Err(mpsc::RecvTimeoutError::Timeout) => match current.take() {
                Some(update) => update,
                None => continue,
            },
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        while let Ok(next) = rx.try_recv() {
            update = next;
        }
        current = None;
        if connection
            .as_ref()
            .is_some_and(|(id, _)| update.id.as_ref() != Some(id) || update.activity.is_none())
            && let Some((_, mut rpc)) = connection.take()
        {
            let _ = rpc.set_activity(Value::Null);
        }
        let message = match (&update.id, &update.activity) {
            (None, _) => "Sharing is off".into(),
            (Some(_), None) => "Waiting for playback".into(),
            (Some(id), Some(track)) => {
                let result = (|| {
                    if connection.is_none() {
                        connection = Some((id.clone(), Rpc::connect(id)?));
                    }
                    let (_, rpc) = connection.as_mut().expect("connection established");
                    for (image, source) in artwork_attempts(track) {
                        match rpc.set_activity(payload(track, update.sent_at, image)) {
                            Ok(reply) => return Ok(accepted(&reply, source)),
                            Err(RpcError::Rejected(_)) => continue,
                            Err(error) => return Err(error),
                        }
                    }
                    let reply = rpc.set_activity(payload(track, update.sent_at, ""))?;
                    Ok(accepted(&reply, "no artwork"))
                })();
                current = Some(update);
                match result {
                    Ok(message) => message,
                    Err(error) => {
                        connection = None;
                        error.message()
                    }
                }
            }
        };
        *status.lock().expect("status lock") = message;
    }
    if let Some((_, mut rpc)) = connection {
        let _ = rpc.set_activity(Value::Null);
    }
}

enum RpcError {
    Transport(String),
    Rejected(String),
}

impl RpcError {
    fn message(self) -> String {
        match self {
            Self::Transport(error) => format!("Discord connection: {error}"),
            Self::Rejected(error) => format!("Discord rejected activity: {error}"),
        }
    }
}

impl From<std::io::Error> for RpcError {
    fn from(error: std::io::Error) -> Self {
        Self::Transport(error.to_string())
    }
}

struct Rpc {
    pipe: Pipe,
    nonce: u64,
}

impl Rpc {
    fn connect(id: &str) -> Result<Self, RpcError> {
        let pipe = Self::open_pipe()
            .ok_or_else(|| RpcError::Transport("Open the Discord desktop app.".into()))?;
        Self::handshake(pipe, id)
    }

    #[cfg(windows)]
    fn open_pipe() -> Option<Pipe> {
        (0..10).find_map(|index| {
            OpenOptions::new()
                .read(true)
                .write(true)
                .open(format!(r"\\.\pipe\discord-ipc-{index}"))
                .ok()
        })
    }

    /// Discord listens in the runtime folder; Flatpak and Snap builds use a
    /// subfolder of it.
    #[cfg(not(windows))]
    fn open_pipe() -> Option<Pipe> {
        let bases: Vec<std::path::PathBuf> = ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"]
            .iter()
            .filter_map(std::env::var_os)
            .map(Into::into)
            .chain([std::path::PathBuf::from("/tmp")])
            .collect();
        bases
            .iter()
            .flat_map(|base| {
                ["", "app/com.discordapp.Discord", "snap.discord"].map(|sub| base.join(sub))
            })
            .flat_map(|dir| (0..10).map(move |index| dir.join(format!("discord-ipc-{index}"))))
            .find_map(|path| Pipe::connect(path).ok())
    }

    fn handshake(pipe: Pipe, id: &str) -> Result<Self, RpcError> {
        let mut rpc = Self { pipe, nonce: 0 };
        rpc.send(
            0,
            &serde_json::to_vec(&json!({ "v": 1, "client_id": id })).expect("handshake JSON"),
        )?;
        rpc.wait_for(|value| value["evt"] == "READY")?;
        Ok(rpc)
    }

    fn set_activity(&mut self, activity: Value) -> Result<Value, RpcError> {
        self.nonce += 1;
        let nonce = self.nonce.to_string();
        let request = json!({
            "cmd": "SET_ACTIVITY",
            "args": {"pid": std::process::id(), "activity": activity},
            "nonce": nonce,
        });
        self.send(1, &serde_json::to_vec(&request).expect("activity JSON"))?;
        self.wait_for(|value| value["cmd"] == "SET_ACTIVITY" && value["nonce"] == nonce)
    }

    fn send(&mut self, opcode: u32, body: &[u8]) -> Result<(), RpcError> {
        let mut frame = Vec::with_capacity(8 + body.len());
        frame.extend(opcode.to_le_bytes());
        frame.extend((body.len() as u32).to_le_bytes());
        frame.extend(body);
        if self.pipe.write(&frame)? != frame.len() {
            return Err(RpcError::Transport("Incomplete IPC write.".into()));
        }
        Ok(())
    }

    fn wait_for(&mut self, matches: impl Fn(&Value) -> bool) -> Result<Value, RpcError> {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let mut header = [0; 8];
            self.read_until(&mut header, deadline)?;
            let opcode = u32::from_le_bytes(header[..4].try_into().expect("opcode bytes"));
            let size = u32::from_le_bytes(header[4..].try_into().expect("length bytes")) as usize;
            if size > 64 * 1024 {
                return Err(RpcError::Transport("Oversized IPC reply.".into()));
            }
            let mut body = vec![0; size];
            self.read_until(&mut body, deadline)?;
            if opcode == 3 {
                self.send(4, &body)?;
                continue;
            }
            let reply: Value = serde_json::from_slice(&body)
                .map_err(|error| RpcError::Transport(format!("Invalid IPC reply: {error}")))?;
            if opcode == 2 || reply["evt"] == "ERROR" {
                let text = reply["data"]["message"]
                    .as_str()
                    .or_else(|| reply["message"].as_str())
                    .unwrap_or("The desktop client refused the request.");
                return Err(RpcError::Rejected(text.chars().take(200).collect()));
            }
            if opcode == 1 && matches(&reply) {
                return Ok(reply);
            }
        }
    }

    #[cfg(not(windows))]
    fn read_until(&mut self, bytes: &mut [u8], deadline: Instant) -> Result<(), RpcError> {
        if bytes.is_empty() {
            return Ok(());
        }
        let late = || RpcError::Transport("Discord did not reply in time.".into());
        let left = deadline
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero())
            .ok_or_else(late)?;
        self.pipe.set_read_timeout(Some(left))?;
        self.pipe.read_exact(bytes).map_err(|error| {
            if matches!(
                error.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ) {
                late()
            } else {
                error.into()
            }
        })
    }

    #[cfg(windows)]
    fn read_until(&mut self, bytes: &mut [u8], deadline: Instant) -> Result<(), RpcError> {
        if bytes.is_empty() {
            return Ok(());
        }
        let handle = HANDLE(self.pipe.as_raw_handle() as isize);
        while Instant::now() < deadline {
            let mut available = 0;
            // The file owns this handle, and this worker is the only pipe reader.
            unsafe { PeekNamedPipe(handle, None, 0, None, Some(&mut available), None) }
                .map_err(|error| RpcError::Transport(error.to_string()))?;
            if available as usize >= bytes.len() {
                self.pipe.read_exact(bytes)?;
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Err(RpcError::Transport("Discord did not reply in time.".into()))
    }
}

pub fn public_artwork_url(input: &str) -> bool {
    input.len() <= 300
        && !input.chars().any(char::is_whitespace)
        && url::Url::parse(input).is_ok_and(|url| {
            url.scheme() == "https"
                && url.host_str().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && url.fragment().is_none()
        })
}

fn payload(track: &Activity, sent_at: SystemTime, artwork: &str) -> Value {
    let now = sent_at.duration_since(UNIX_EPOCH).unwrap_or_default();
    let start = now.saturating_sub(track.elapsed).as_secs();
    let mut timestamps = json!({ "start": start });
    if let Some(duration) = track.duration.filter(|d| *d > track.elapsed) {
        timestamps["end"] = json!(start.saturating_add(duration.as_secs()));
    }
    let mut activity = json!({
        "type": 2,
        "details": text(&track.title),

        "timestamps": timestamps,
        "buttons": [{"label": "Rust Player on GitHub", "url": PROJECT_URL}],
    });
    if !track.artist.trim().is_empty() {
        activity["state"] = json!(text(&track.artist));
    }
    if !artwork.is_empty() {
        let hover = if track.album.is_empty() {
            &track.title
        } else {
            &track.album
        };
        activity["assets"] = json!({"large_image": artwork, "large_text": text(hover)});
    }
    activity
}

/// Artwork sources in priority order. The label follows the URL actually sent,
/// so an accepted fallback is never reported as primary artwork. An identical
/// fallback is skipped: retrying the same URL cannot help.
fn artwork_attempts(activity: &Activity) -> Vec<(&str, &'static str)> {
    let mut attempts = Vec::new();
    if !activity.artwork.is_empty() {
        attempts.push((activity.artwork.as_str(), "artwork"));
    }
    if !activity.fallback_artwork.is_empty() && activity.fallback_artwork != activity.artwork {
        attempts.push((activity.fallback_artwork.as_str(), "fallback artwork"));
    }
    attempts
}

fn accepted(reply: &Value, source: &str) -> String {
    let buttons: Vec<&str> = reply["data"]["buttons"]
        .as_array()
        .map(|buttons| buttons.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if buttons.is_empty() {
        format!("Discord accepted the activity with {source}.")
    } else {
        format!(
            "Discord accepted the activity with {source}; button: {}.",
            buttons.join(", ")
        )
    }
}

fn text(value: &str) -> String {
    let mut output = String::new();
    for character in value.trim().chars().filter(|ch| !ch.is_control()) {
        if output.len() + character.len_utf8() > 128 {
            break;
        }
        output.push(character);
    }
    if output.is_empty() {
        return "Unknown".into();
    }
    if output.len() == 1 {
        output.push(' ');
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(windows)]
    #[ignore = "requires an isolated local test pipe and a tagged music fixture"]
    fn local_cover_ipc_fixture() {
        let path = std::env::var_os("RP_TEST_SONG").unwrap();
        let media = crate::library::Media::read(std::path::Path::new(&path));
        let pixels = crate::cover_image(media.cover.as_deref().unwrap()).unwrap();
        let jpeg = crate::local_art::jpeg(&pixels).unwrap();
        assert!(image::load_from_memory(&jpeg).is_ok());
        let (title, artist, album) = credits(&media, None);
        assert!(!artist.is_empty() && !title.is_empty());
        let track = Activity {
            title: title.into(),
            artist: artist.into(),
            album: album.into(),
            artwork: "https://example.invalid/fixture.jpg".into(),
            fallback_artwork: PLAYER_ART.into(),
            elapsed: Duration::ZERO,
            duration: None,
        };
        let name = std::env::var("RP_TEST_PIPE").unwrap();
        assert!(name.len() == 32 && name.bytes().all(|b| b.is_ascii_hexdigit()));
        let pipe = OpenOptions::new()
            .read(true)
            .write(true)
            .open(format!(r"\\.\pipe\rust-player-test-{name}"))
            .unwrap();
        let mut rpc = Rpc::handshake(pipe, "123456789")
            .map_err(|e| e.message())
            .unwrap();
        let (art, source) = artwork_attempts(&track)[0];
        assert_eq!(source, "artwork");
        rpc.set_activity(payload(&track, SystemTime::now(), art))
            .map_err(|e| e.message())
            .unwrap();
        rpc.set_activity(Value::Null)
            .map_err(|e| e.message())
            .unwrap();
    }

    #[test]
    fn a_dead_presence_worker_is_visible_in_the_status() {
        let status = Arc::new(Mutex::new("Sharing is off".to_owned()));
        worker_stopped(&status);
        assert!(status.lock().unwrap().contains("stopped unexpectedly"));
    }

    #[test]
    fn artwork_source_labels_match_the_url_actually_sent() {
        let mut track = Activity {
            title: "Song".into(),
            artist: "Artist".into(),
            album: "Album".into(),
            artwork: String::new(),
            fallback_artwork: "cover".into(),
            elapsed: Duration::ZERO,
            duration: None,
        };
        assert_eq!(
            artwork_attempts(&track),
            vec![("cover", "fallback artwork")]
        );

        track.artwork.push_str("cover");
        assert_eq!(artwork_attempts(&track), vec![("cover", "artwork")]);

        track.fallback_artwork.push_str("-small");
        assert_eq!(
            artwork_attempts(&track),
            vec![("cover", "artwork"), ("cover-small", "fallback artwork")]
        );
    }

    #[test]
    fn activity_exposes_the_github_project_button() {
        let track = Activity {
            title: "Song".into(),
            artist: "Artist".into(),
            album: "Album".into(),
            artwork: "cover".into(),
            fallback_artwork: String::new(),
            elapsed: Duration::from_secs(5),
            duration: Some(Duration::from_secs(200)),
        };
        let value = payload(&track, SystemTime::now(), "cover");
        assert_eq!(value["buttons"][0]["label"], "Rust Player on GitHub");
        assert_eq!(value["buttons"][0]["url"], PROJECT_URL);
    }

    fn sample(artist: &str, album: &str, duration: Option<Duration>) -> Activity {
        Activity {
            title: "Song".into(),
            artist: artist.into(),
            album: album.into(),
            artwork: String::new(),
            fallback_artwork: String::new(),
            elapsed: Duration::from_secs(30),
            duration,
        }
    }

    #[test]
    fn timestamps_use_elapsed_time_and_omit_end_when_duration_is_unknown() {
        let sent = UNIX_EPOCH + Duration::from_secs(1_000);
        let value = payload(
            &sample("Artist", "Album", Some(Duration::from_secs(200))),
            sent,
            "",
        );
        assert_eq!(value["timestamps"]["start"], 970);
        assert_eq!(value["timestamps"]["end"], 1_170);
        assert!(value["assets"].is_null());

        let value = payload(&sample("Artist", "Album", None), sent, "");
        assert_eq!(value["timestamps"]["start"], 970);
        assert!(value["timestamps"].get("end").is_none());
    }

    #[test]
    fn text_strips_controls_truncates_bytes_and_fills_empty_fields() {
        assert_eq!(text("  So\u{1b}ng  "), "Song");
        assert_eq!(text("   "), "Unknown");
        assert_eq!(text("x"), "x ");
        assert_eq!(text(&"é".repeat(100)).len(), 128);
    }

    #[test]
    fn missing_tags_still_produce_a_valid_activity() {
        let value = payload(&sample("", "", None), UNIX_EPOCH, "cover");
        assert!(value.get("state").is_none());
        assert_eq!(value["assets"]["large_image"], "cover");
        assert_eq!(value["assets"]["large_text"], "Song");
    }

    #[test]
    fn resolves_credits_without_guessing_from_tagged_titles() {
        use crate::library::{Media, TrackInfo};
        let mut media = Media {
            title: "Xavier Wulf - Winter".into(),
            artist: " Unknown Artist ".into(),
            ..Default::default()
        };
        assert_eq!(credits(&media, None), ("Winter", "Xavier Wulf", ""));
        media.tagged_title = true;
        media.album_artist = "Album artist".into();
        assert_eq!(credits(&media, None).1, "Album artist");
        let indexed = TrackInfo {
            artist: "Track artist".into(),
            album: "Winter EP".into(),
            ..Default::default()
        };
        assert_eq!(
            credits(&media, Some(&indexed)),
            ("Xavier Wulf - Winter", "Track artist", "Winter EP")
        );
        media.title = "01 - Winter".into();
        media.tagged_title = false;
        assert_eq!(credits(&media, None).1, "Album artist");
        media.artist = "Original".into();
        assert_eq!(credits(&media, Some(&indexed)).1, "Original");
        assert!(public_artwork_url(fallback(" ")));
        assert_eq!(fallback(" custom "), "custom");
    }

    #[test]
    fn artwork_urls_must_be_public_https_links() {
        assert!(public_artwork_url("https://example.com/cover.jpg?size=600"));
        assert!(!public_artwork_url("http://example.com/cover.jpg"));
        assert!(!public_artwork_url(
            "https://user:pass@example.com/cover.jpg"
        ));
        assert!(!public_artwork_url("https://example.com/my cover.jpg"));
        assert!(!public_artwork_url("https://example.com/cover.jpg#part"));
        assert!(!public_artwork_url(&format!(
            "https://example.com/{}",
            "a".repeat(300)
        )));
    }

    #[test]
    fn accepted_reply_reports_the_button_discord_stored() {
        let reply = json!({"data": {"buttons": ["Rust Player on GitHub"]}});
        assert_eq!(
            accepted(&reply, "artwork"),
            "Discord accepted the activity with artwork; button: Rust Player on GitHub."
        );
        assert_eq!(
            accepted(&json!({"data": {}}), "no artwork"),
            "Discord accepted the activity with no artwork."
        );
    }
}
