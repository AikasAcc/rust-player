//! UPnP/DLNA devices of Rust Player itself:
//!
//! - **Media server:** offers the playlists and their local files to other
//!   devices (ContentDirectory, files with range requests).
//! - **Renderer:** lets other devices play a track here (AVTransport,
//!   RenderingControl), with the events control points expect.
//! - **OpenHome queue (optional):** the renderer also offers the OpenHome
//!   services (Product, Playlist, Time, Info, Volume). Control points such
//!   as BubbleUPnP then keep their queue here, in the "UPnP renderer"
//!   playlist, so the phone and Rust Player show and play the same list.
//!
//! Both are off by default. They share one HTTP port, announce themselves
//! over SSDP and answer addresses of the local network only. UPnP has no
//! passwords, so anyone in the local network can use what is turned on.
//!
//! Like the remote control, the server never touches the player: requests
//! that need the library or change playback are answered on the UI thread.

use crate::{
    http_server::{self, Request as HttpRequest, Response, allowed, network_ip},
    library::TrackId,
    stream::MediaTrack,
    upnp::xml,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fmt::Write as _,
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

const SERVER_TYPE: &str = "urn:schemas-upnp-org:device:MediaServer:1";
const RENDERER_TYPE: &str = "urn:schemas-upnp-org:device:MediaRenderer:1";
const CDS: &str = "urn:schemas-upnp-org:service:ContentDirectory:1";
const CMS: &str = "urn:schemas-upnp-org:service:ConnectionManager:1";
const AVT: &str = "urn:schemas-upnp-org:service:AVTransport:1";
const RCS: &str = "urn:schemas-upnp-org:service:RenderingControl:1";
const OH_PRODUCT: &str = "urn:av-openhome-org:service:Product:1";
const OH_PLAYLIST: &str = "urn:av-openhome-org:service:Playlist:1";
const OH_TIME: &str = "urn:av-openhome-org:service:Time:1";
const OH_INFO: &str = "urn:av-openhome-org:service:Info:1";
const OH_VOLUME: &str = "urn:av-openhome-org:service:Volume:1";
/// The most entries the OpenHome queue takes.
const TRACKS_MAX: usize = 1000;
const SSDP_GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 250);
const MAX_AGE: u32 = 1800;
const MAX_BODY: usize = 64 * 1024;
/// The most entries one Browse answer holds.
const MAX_BROWSE: usize = 500;
const TRANSPORT_ACTIONS: &str = "Play,Pause,Stop,Seek,Next,Previous";
/// The playlist that keeps the tracks other devices sent here.
pub const RENDERER_PLAYLIST: &str = "UPnP renderer";

/// File types the server offers and the renderer accepts.
const MIME: &[(&str, &str)] = &[
    ("mp3", "audio/mpeg"),
    ("flac", "audio/flac"),
    ("wav", "audio/wav"),
    ("m4a", "audio/mp4"),
    ("mp4", "audio/mp4"),
    ("aac", "audio/aac"),
    ("ogg", "audio/ogg"),
    ("oga", "audio/ogg"),
    ("opus", "audio/ogg"),
    ("aif", "audio/aiff"),
    ("aiff", "audio/aiff"),
    ("wv", "audio/x-wavpack"),
    ("ape", "audio/x-ape"),
    ("mka", "audio/x-matroska"),
    ("dsf", "audio/x-dsf"),
    ("dff", "audio/x-dff"),
];

pub fn mime(path: &Path) -> Option<&'static str> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    MIME.iter()
        .find(|(known, _)| *known == extension)
        .map(|(_, mime)| *mime)
}

/// Whether the server offers this playlist entry: a local file of a known
/// type, not a stream, a CUE track or a member of an archive.
pub fn servable(path: &Path) -> bool {
    !crate::stream::is_stream(path) && mime(path).is_some() && !crate::archive::is_member(path)
}

fn protocol_list() -> String {
    let mut types: Vec<&str> = MIME.iter().map(|(_, mime)| *mime).collect();
    types.dedup();
    types
        .iter()
        .map(|mime| format!("http-get:*:{mime}:*"))
        .collect::<Vec<_>>()
        .join(",")
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Offer the playlists to other devices.
    pub server: bool,
    /// Let other devices play tracks here.
    pub renderer: bool,
    /// The name other devices show.
    pub name: String,
    pub port: u16,
    /// Also offer the OpenHome services, so control points keep their
    /// queue in the renderer's playlist.
    pub openhome: bool,
    /// Made once, so other devices recognise Rust Player after a restart.
    pub server_uuid: String,
    pub renderer_uuid: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            server: false,
            renderer: false,
            name: "Rust Player".into(),
            port: 8881,
            openhome: false,
            server_uuid: String::new(),
            renderer_uuid: String::new(),
        }
    }
}

impl Settings {
    pub fn enabled(&self) -> bool {
        self.server || self.renderer
    }
}

pub fn new_uuid() -> String {
    let bytes: [u8; 16] = rand::random();
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "{}-{}-4{}-a{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[13..16],
        &hex[17..20],
        &hex[20..32]
    )
}

/// A playlist entry the server offers.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: TrackId,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub number: Option<u32>,
    pub duration: Option<Duration>,
    pub path: PathBuf,
}

/// Playback changes a control point asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Plays this address, or resumes when `None`.
    Play(Option<(String, MediaTrack)>),
    Pause,
    Stop,
    Next,
    Previous,
    Seek(Duration),
    Volume(u8),
    Mute(bool),
}

/// What a request needs from the player.
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    /// Names and the number of offered tracks of all playlists.
    Playlists,
    Items {
        list: usize,
        offset: usize,
        limit: usize,
    },
    /// One offered track and its playlist.
    Item(TrackId),
    Command(Command),
    /// A change of the OpenHome queue.
    Queue(QueueChange),
}

/// What an OpenHome control point changes in the queue.
#[derive(Clone, Debug, PartialEq)]
pub enum QueueChange {
    /// Adds a track after this entry, or at the start.
    Insert {
        after: Option<TrackId>,
        uri: String,
        track: MediaTrack,
    },
    Delete(TrackId),
    DeleteAll,
    /// Plays this entry, or resumes or starts the queue when `None`.
    Play(Option<TrackId>),
    Repeat(bool),
    Shuffle(bool),
}

/// One entry of the OpenHome queue.
#[derive(Clone, Debug, PartialEq)]
pub struct QueueEntry {
    pub id: TrackId,
    pub uri: String,
    pub track: MediaTrack,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Playlists(Vec<(String, usize)>),
    Items { total: usize, items: Vec<Item> },
    Item(Option<(usize, Item)>),
    Inserted(TrackId),
    Done,
}

pub type Reply = Result<Answer, String>;

pub struct Request {
    pub ask: Ask,
    reply: mpsc::Sender<Reply>,
}

impl Request {
    pub fn answer(self, reply: Reply) {
        let _ = self.reply.send(reply);
    }
}

/// The player's state as the renderer reports it; the UI thread keeps it
/// up to date while the devices run.
#[derive(Clone, Debug, PartialEq)]
pub struct Playback {
    /// `PLAYING`, `PAUSED_PLAYBACK`, `STOPPED` or `TRANSITIONING`.
    pub state: &'static str,
    pub position: Duration,
    pub length: Option<Duration>,
    pub volume: u8,
    pub muted: bool,
    /// Changes whenever the library does.
    pub generation: u64,
    /// The renderer's playlist while the OpenHome queue is on.
    pub queue: Vec<QueueEntry>,
    /// The queue entry that plays, or played last.
    pub current: Option<TrackId>,
    pub repeat: bool,
    pub shuffle: bool,
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            state: "STOPPED",
            position: Duration::ZERO,
            length: None,
            volume: 0,
            muted: false,
            generation: 0,
            queue: Vec::new(),
            current: None,
            repeat: false,
            shuffle: false,
        }
    }
}

/// What a control point set with SetAVTransportURI.
#[derive(Clone, Debug, Default, PartialEq)]
struct Transport {
    uri: String,
    metadata: String,
    /// Set but not started yet; Play starts it.
    pending: bool,
}

/// OpenHome numbers queue entries with small numbers; Rust Player's
/// entry IDs are larger, so the server gives each one a number.
#[derive(Default)]
struct OpenHome {
    numbers: HashMap<TrackId, u32>,
    tracks: HashMap<u32, TrackId>,
    last: u32,
    /// The details a control point sent with a track, cover art included,
    /// handed back as they came.
    metadata: HashMap<TrackId, String>,
    /// Changes whenever the list of numbers does.
    token: u32,
    array: Vec<u32>,
    /// Counts track changes, for the Info and Time services.
    track_count: u32,
    current: Option<TrackId>,
}

impl OpenHome {
    fn number(&mut self, track: TrackId) -> u32 {
        if let Some(number) = self.numbers.get(&track) {
            return *number;
        }
        self.last += 1;
        self.numbers.insert(track, self.last);
        self.tracks.insert(self.last, track);
        self.last
    }

    fn update(&mut self, playback: &Playback) {
        let array: Vec<u32> = playback
            .queue
            .iter()
            .map(|entry| self.number(entry.id))
            .collect();
        if array != self.array {
            self.array = array;
            self.token = self.token.wrapping_add(1);
            let kept: Vec<TrackId> = playback.queue.iter().map(|entry| entry.id).collect();
            self.metadata.retain(|track, _| kept.contains(track));
        }
        if playback.current != self.current {
            self.current = playback.current;
            self.track_count = self.track_count.wrapping_add(1);
        }
    }

    /// The entry with this number, if it is in the queue.
    fn entry<'a>(&self, playback: &'a Playback, number: u32) -> Option<&'a QueueEntry> {
        let track = self.tracks.get(&number)?;
        playback.queue.iter().find(|entry| entry.id == *track)
    }

    /// The details of an entry as DIDL-Lite: what the control point sent,
    /// or made from the entry's tags.
    fn metadata(&mut self, entry: &QueueEntry) -> String {
        if let Some(metadata) = self.metadata.get(&entry.id) {
            return metadata.clone();
        }
        let track = &entry.track;
        let mut extra = String::new();
        if !track.artist.is_empty() {
            let artist = escape(&track.artist);
            let _ = write!(
                extra,
                "<upnp:artist>{artist}</upnp:artist><dc:creator>{artist}</dc:creator>"
            );
        }
        if !track.album.is_empty() {
            let _ = write!(extra, "<upnp:album>{}</upnp:album>", escape(&track.album));
        }
        let duration = track
            .duration
            .map(|duration| format!(" duration=\"{}\"", upnp_time(duration)))
            .unwrap_or_default();
        didl(&format!(
            "<item id=\"{}\" parentID=\"0\" restricted=\"1\"><dc:title>{}</dc:title>\
             <upnp:class>object.item.audioItem.musicTrack</upnp:class>{extra}\
             <res protocolInfo=\"http-get:*:*:*\"{duration}>{}</res></item>",
            self.number(entry.id),
            escape(&track.title),
            escape(&entry.uri),
        ))
    }
}

struct Subscriber {
    sid: String,
    callback: String,
    service: &'static str,
    /// Whether the renderer's services were subscribed, not the server's.
    renderer: bool,
    expires: Instant,
    seq: u32,
    /// The last event body sent; a new one is sent when it changes.
    last: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Starting,
    Running {
        address: SocketAddr,
        /// Why other devices may not find Rust Player, if SSDP failed.
        discovery: Option<String>,
    },
    Failed(String),
}

struct Shared {
    settings: Settings,
    sender: mpsc::Sender<Request>,
    wake: Arc<dyn Fn() + Send + Sync>,
    playback: Mutex<(Playback, Instant)>,
    transport: Mutex<Transport>,
    openhome: Mutex<OpenHome>,
    subscribers: Mutex<Vec<Subscriber>>,
}

impl Shared {
    fn ask(&self, ask: Ask) -> Reply {
        let (reply, answer) = mpsc::channel();
        self.sender
            .send(Request { ask, reply })
            .map_err(|_| "Player is closing".to_owned())?;
        (self.wake)();
        answer
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| "Player did not answer".to_owned())?
    }

    /// The playback state, with the position moved on while playing.
    fn playback(&self) -> Playback {
        let (mut playback, at) = self.playback.lock().unwrap().clone();
        if playback.state == "PLAYING" {
            playback.position += at.elapsed();
            if let Some(length) = playback.length {
                playback.position = playback.position.min(length);
            }
        }
        playback
    }
}

pub struct Server {
    pub settings: Settings,
    /// In a mutex so tests can share the server between threads.
    requests: Mutex<mpsc::Receiver<Request>>,
    shared: Arc<Shared>,
    status: Arc<Mutex<Status>>,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

impl Server {
    pub fn start(settings: Settings, wake: impl Fn() + Send + Sync + 'static) -> Self {
        let (sender, requests) = mpsc::channel();
        let shared = Arc::new(Shared {
            settings: settings.clone(),
            sender,
            wake: Arc::new(wake),
            playback: Mutex::new((Playback::default(), Instant::now())),
            transport: Mutex::new(Transport::default()),
            openhome: Mutex::new(OpenHome::default()),
            subscribers: Mutex::new(Vec::new()),
        });
        let status = Arc::new(Mutex::new(Status::Starting));
        let stop = Arc::new(AtomicBool::new(false));
        let mut threads = Vec::new();
        let (http_shared, http_status, http_stop) = (shared.clone(), status.clone(), stop.clone());
        let (port_sender, port) = mpsc::channel();
        threads.extend(
            std::thread::Builder::new()
                .name("upnp http".into())
                .spawn(move || {
                    let listener = match listen(http_shared.settings.port) {
                        Ok(listener) => listener,
                        Err(error) => {
                            *http_status.lock().unwrap() = Status::Failed(error);
                            (http_shared.wake)();
                            return;
                        }
                    };
                    let Ok(address) = listener.local_addr() else {
                        return;
                    };
                    let _ = port_sender.send(address.port());
                    *http_status.lock().unwrap() = Status::Running {
                        address,
                        discovery: None,
                    };
                    (http_shared.wake)();
                    let handler = http_shared.clone();
                    http_server::serve(
                        listener,
                        true,
                        MAX_BODY,
                        &http_stop,
                        Arc::new(move |request: &HttpRequest| route(request, &handler)),
                    );
                })
                .ok(),
        );
        let (event_shared, event_stop) = (shared.clone(), stop.clone());
        threads.extend(
            std::thread::Builder::new()
                .name("upnp events".into())
                .spawn(move || send_events(&event_shared, &event_stop))
                .ok(),
        );
        // Tests never announce themselves on the real network.
        if !cfg!(test) {
            let (ssdp_shared, ssdp_status, ssdp_stop) =
                (shared.clone(), status.clone(), stop.clone());
            threads.extend(
                std::thread::Builder::new()
                    .name("ssdp".into())
                    .spawn(move || {
                        let Ok(port) = port.recv() else {
                            return;
                        };
                        if let Err(error) = ssdp(&ssdp_shared.settings, port, &ssdp_stop)
                            && let Status::Running { discovery, .. } =
                                &mut *ssdp_status.lock().unwrap()
                        {
                            *discovery = Some(error);
                            (ssdp_shared.wake)();
                        }
                    })
                    .ok(),
            );
        }
        Self {
            settings,
            requests: Mutex::new(requests),
            shared,
            status,
            stop,
            threads,
        }
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    pub fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().try_iter().collect()
    }

    /// The UI thread reports the player's state here.
    pub fn publish(&self, playback: Playback) {
        self.shared.openhome.lock().unwrap().update(&playback);
        let mut stored = self.shared.playback.lock().unwrap();
        if stored.0 != playback || playback.state == "PLAYING" {
            *stored = (playback, Instant::now());
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Status::Running { address, .. } = self.status() {
            http_server::wake(address.port());
        }
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

fn listen(port: u16) -> Result<TcpListener, String> {
    // Tests stay on this computer, so no firewall question appears.
    let ip = if cfg!(test) {
        Ipv4Addr::LOCALHOST
    } else {
        Ipv4Addr::UNSPECIFIED
    };
    TcpListener::bind((ip, port)).map_err(|error| format!("Could not open port {port}: {error}"))
}

pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// "H:MM:SS.mmm" as UPnP writes times.
pub fn upnp_time(time: Duration) -> String {
    let millis = time.as_millis();
    format!(
        "{}:{:02}:{:02}.{:03}",
        millis / 3_600_000,
        millis / 60_000 % 60,
        millis / 1000 % 60,
        millis % 1000
    )
}

// ---------------------------------------------------------------- devices

struct Device {
    path: &'static str,
    kind: &'static str,
    uuid: String,
    services: &'static [(&'static str, &'static str, &'static str)],
}

/// (service type, short name, service id) of each device.
const SERVER_SERVICES: &[(&str, &str, &str)] = &[
    (CDS, "cds", "ContentDirectory"),
    (CMS, "cms", "ConnectionManager"),
];
const RENDERER_SERVICES: &[(&str, &str, &str)] = &[
    (AVT, "avt", "AVTransport"),
    (RCS, "rcs", "RenderingControl"),
    (CMS, "cms", "ConnectionManager"),
];
const OPENHOME_RENDERER_SERVICES: &[(&str, &str, &str)] = &[
    (AVT, "avt", "AVTransport"),
    (RCS, "rcs", "RenderingControl"),
    (CMS, "cms", "ConnectionManager"),
    (OH_PRODUCT, "product", "Product"),
    (OH_PLAYLIST, "playlist", "Playlist"),
    (OH_TIME, "time", "Time"),
    (OH_INFO, "info", "Info"),
    (OH_VOLUME, "volume", "Volume"),
];

fn devices(settings: &Settings) -> Vec<Device> {
    let mut devices = Vec::new();
    if settings.server {
        devices.push(Device {
            path: "server",
            kind: SERVER_TYPE,
            uuid: settings.server_uuid.clone(),
            services: SERVER_SERVICES,
        });
    }
    if settings.renderer {
        devices.push(Device {
            path: "renderer",
            kind: RENDERER_TYPE,
            uuid: settings.renderer_uuid.clone(),
            services: if settings.openhome {
                OPENHOME_RENDERER_SERVICES
            } else {
                RENDERER_SERVICES
            },
        });
    }
    devices
}

fn description(settings: &Settings, device: &Device) -> String {
    let mut services = String::new();
    for (kind, short, id) in device.services {
        let path = device.path;
        let space = if kind.starts_with("urn:av-openhome-org:") {
            "urn:av-openhome-org:serviceId"
        } else {
            "urn:upnp-org:serviceId"
        };
        let _ = write!(
            services,
            "<service><serviceType>{kind}</serviceType>\
             <serviceId>{space}:{id}</serviceId>\
             <SCPDURL>/{path}/{short}.xml</SCPDURL>\
             <controlURL>/{path}/{short}/control</controlURL>\
             <eventSubURL>/{path}/{short}/event</eventSubURL></service>"
        );
    }
    let dlna = if device.kind == SERVER_TYPE {
        "DMS-1.50"
    } else {
        "DMR-1.50"
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
         <root xmlns=\"urn:schemas-upnp-org:device-1-0\" \
         xmlns:dlna=\"urn:schemas-dlna-org:device-1-0\">\
         <specVersion><major>1</major><minor>0</minor></specVersion><device>\
         <deviceType>{kind}</deviceType><friendlyName>{name}</friendlyName>\
         <manufacturer>Rust Player</manufacturer>\
         <manufacturerURL>{url}</manufacturerURL>\
         <modelName>Rust Player</modelName><modelNumber>{version}</modelNumber>\
         <UDN>uuid:{uuid}</UDN><dlna:X_DLNADOC>{dlna}</dlna:X_DLNADOC>\
         <serviceList>{services}</serviceList></device></root>",
        kind = device.kind,
        name = escape(&settings.name),
        url = crate::PROJECT_URL,
        version = env!("CARGO_PKG_VERSION"),
        uuid = device.uuid,
    )
}

fn scpd(short: &str) -> Option<&'static str> {
    Some(match short {
        "cds" => include_str!("dlna/content-directory.xml"),
        "cms" => include_str!("dlna/connection-manager.xml"),
        "avt" => include_str!("dlna/av-transport.xml"),
        "rcs" => include_str!("dlna/rendering-control.xml"),
        "product" => include_str!("dlna/oh-product.xml"),
        "playlist" => include_str!("dlna/oh-playlist.xml"),
        "time" => include_str!("dlna/oh-time.xml"),
        "info" => include_str!("dlna/oh-info.xml"),
        "volume" => include_str!("dlna/oh-volume.xml"),
        _ => return None,
    })
}

fn route(request: &HttpRequest, shared: &Shared) -> Response {
    let path = request.path.as_str();
    if let Some(track) = path.strip_prefix("/track/") {
        return if shared.settings.server && matches!(request.method.as_str(), "GET" | "HEAD") {
            track_file(request, track, shared)
        } else {
            Response::new(404, "text/plain", "Not found")
        };
    }
    let mut parts = path.trim_start_matches('/').split('/');
    let (Some(device), Some(rest)) = (parts.next(), parts.next()) else {
        return Response::new(404, "text/plain", "Not found");
    };
    let devices = devices(&shared.settings);
    let Some(device) = devices.iter().find(|known| known.path == device) else {
        return Response::new(404, "text/plain", "Not found");
    };
    let action = parts.next();
    let service = rest.strip_suffix(".xml").unwrap_or(rest);
    let known = device
        .services
        .iter()
        .find(|(_, short, _)| *short == service);
    match (request.method.as_str(), rest, action, known) {
        ("GET", "description.xml", None, _) => Response::new(
            200,
            "text/xml; charset=\"utf-8\"",
            description(&shared.settings, device),
        ),
        ("GET", _, None, Some((_, short, _))) if rest.ends_with(".xml") => Response::new(
            200,
            "text/xml; charset=\"utf-8\"",
            scpd(short).unwrap_or_default(),
        ),
        ("POST", _, Some("control"), Some((kind, ..))) => {
            control(request, kind, device.kind == RENDERER_TYPE, shared)
        }
        ("SUBSCRIBE", _, Some("event"), Some((kind, ..))) => {
            subscribe(request, kind, device.kind == RENDERER_TYPE, shared)
        }
        ("UNSUBSCRIBE", _, Some("event"), Some(_)) => {
            let sid = request.header("sid").unwrap_or_default();
            let mut subscribers = shared.subscribers.lock().unwrap();
            let before = subscribers.len();
            subscribers.retain(|subscriber| subscriber.sid != sid);
            let status = if subscribers.len() < before { 200 } else { 412 };
            Response::new(status, "text/plain", "")
        }
        _ => Response::new(404, "text/plain", "Not found"),
    }
}

fn track_file(request: &HttpRequest, track: &str, shared: &Shared) -> Response {
    let not_found = || Response::new(404, "text/plain", "Not found");
    let Some(id) = track
        .split('.')
        .next()
        .and_then(|id| id.parse::<u64>().ok())
    else {
        return not_found();
    };
    let Ok(Answer::Item(Some((_, item)))) = shared.ask(Ask::Item(TrackId(id))) else {
        return not_found();
    };
    let (Some(mime), Ok(file)) = (mime(&item.path), std::fs::File::open(&item.path)) else {
        return not_found();
    };
    Response::file(file, mime, request.header("range"))
        .header("transferMode.dlna.org: Streaming")
        .header("contentFeatures.dlna.org: DLNA.ORG_OP=01;DLNA.ORG_FLAGS=01700000000000000000000000000000")
}

// ------------------------------------------------------------------- SOAP

/// The action name and its arguments from a SOAP request.
fn soap_action(body: &[u8]) -> Option<(String, Vec<(String, String)>)> {
    let envelope = xml::parse(std::str::from_utf8(body).ok()?).ok()?;
    let action = envelope.find("Body")?.elements().next()?;
    let arguments = action
        .elements()
        .map(|argument| (argument.name.clone(), argument.text()))
        .collect();
    Some((action.name.clone(), arguments))
}

fn soap_answer(service: &str, action: &str, values: &[(&str, String)]) -> Response {
    let mut arguments = String::new();
    for (name, value) in values {
        let _ = write!(arguments, "<{name}>{}</{name}>", escape(value));
    }
    Response::new(
        200,
        "text/xml; charset=\"utf-8\"",
        format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
             <s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
             s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body>\
             <u:{action}Response xmlns:u=\"{service}\">{arguments}</u:{action}Response>\
             </s:Body></s:Envelope>"
        ),
    )
    .header("EXT:")
}

fn soap_fault(code: u16, description: &str) -> Response {
    Response::new(
        500,
        "text/xml; charset=\"utf-8\"",
        format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
             <s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
             s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body>\
             <s:Fault><faultcode>s:Client</faultcode><faultstring>UPnPError</faultstring>\
             <detail><UPnPError xmlns=\"urn:schemas-upnp-org:control-1-0\">\
             <errorCode>{code}</errorCode><errorDescription>{}</errorDescription>\
             </UPnPError></detail></s:Fault></s:Body></s:Envelope>",
            escape(description)
        ),
    )
}

fn control(
    request: &HttpRequest,
    service: &'static str,
    renderer: bool,
    shared: &Shared,
) -> Response {
    let Some((action, arguments)) = soap_action(&request.body) else {
        return soap_fault(401, "Invalid Action");
    };
    let arguments = Arguments(arguments);
    let result = match service {
        CDS => content_directory(&action, &arguments, request, shared),
        AVT => av_transport(&action, &arguments, shared),
        RCS => rendering_control(&action, &arguments, shared),
        OH_PRODUCT => oh_product(&action, shared),
        OH_PLAYLIST => oh_playlist(&action, &arguments, shared),
        OH_TIME => oh_time(&action, shared),
        OH_INFO => oh_info(&action, shared),
        OH_VOLUME => oh_volume(&action, &arguments, shared),
        _ => connection_manager(&action, renderer),
    };
    match result {
        Ok(values) => soap_answer(service, &action, &values),
        Err((code, description)) => soap_fault(code, &description),
    }
}

/// The arguments of a SOAP action by name; missing ones are empty.
struct Arguments(Vec<(String, String)>);

impl Arguments {
    fn get(&self, name: &str) -> &str {
        self.0
            .iter()
            .find(|(key, _)| key == name)
            .map_or("", |(_, value)| value.as_str())
    }
}

type Values = Vec<(&'static str, String)>;
type ActionResult = Result<Values, (u16, String)>;

fn player(reply: Reply) -> Result<Answer, (u16, String)> {
    reply.map_err(|error| (501, error))
}

/// The formats a device sends (server) or accepts (renderer).
fn protocols(renderer: bool) -> (String, String) {
    if renderer {
        (String::new(), protocol_list())
    } else {
        (protocol_list(), String::new())
    }
}

/// Both devices have a connection manager; they differ in the direction.
/// Control points only send tracks to a renderer whose list of accepted
/// formats fits, so the renderer must not answer like the server.
fn connection_manager(action: &str, renderer: bool) -> ActionResult {
    Ok(match action {
        "GetProtocolInfo" => {
            let (source, sink) = protocols(renderer);
            vec![("Source", source), ("Sink", sink)]
        }
        "GetCurrentConnectionIDs" => vec![("ConnectionIDs", "0".into())],
        "GetCurrentConnectionInfo" => vec![
            ("RcsID", if renderer { "0" } else { "-1" }.into()),
            ("AVTransportID", if renderer { "0" } else { "-1" }.into()),
            ("ProtocolInfo", String::new()),
            ("PeerConnectionManager", String::new()),
            ("PeerConnectionID", "-1".into()),
            (
                "Direction",
                if renderer { "Input" } else { "Output" }.into(),
            ),
            ("Status", "OK".into()),
        ],
        _ => return Err((401, "Invalid Action".into())),
    })
}

// ------------------------------------------------------ ContentDirectory

fn didl(body: &str) -> String {
    format!(
        "<DIDL-Lite xmlns=\"urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/\" \
         xmlns:dc=\"http://purl.org/dc/elements/1.1/\" \
         xmlns:upnp=\"urn:schemas-upnp-org:metadata-1-0/upnp/\">{body}</DIDL-Lite>"
    )
}

fn container(id: &str, parent: &str, title: &str, children: usize) -> String {
    format!(
        "<container id=\"{id}\" parentID=\"{parent}\" childCount=\"{children}\" \
         restricted=\"1\" searchable=\"0\"><dc:title>{}</dc:title>\
         <upnp:class>object.container.playlistContainer</upnp:class></container>",
        escape(title)
    )
}

fn item_didl(item: &Item, parent: &str, base: &str) -> String {
    let mut extra = String::new();
    if !item.artist.is_empty() {
        let artist = escape(&item.artist);
        let _ = write!(
            extra,
            "<upnp:artist>{artist}</upnp:artist><dc:creator>{artist}</dc:creator>"
        );
    }
    if !item.album.is_empty() {
        let _ = write!(extra, "<upnp:album>{}</upnp:album>", escape(&item.album));
    }
    if let Some(number) = item.number {
        let _ = write!(
            extra,
            "<upnp:originalTrackNumber>{number}</upnp:originalTrackNumber>"
        );
    }
    let duration = item
        .duration
        .map(|duration| format!(" duration=\"{}\"", upnp_time(duration)))
        .unwrap_or_default();
    let extension = item
        .path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    format!(
        "<item id=\"t-{id}\" parentID=\"{parent}\" restricted=\"1\">\
         <dc:title>{title}</dc:title><upnp:class>object.item.audioItem.musicTrack</upnp:class>\
         {extra}<res protocolInfo=\"http-get:*:{mime}:*\"{duration}>\
         {base}/track/{id}.{extension}</res></item>",
        id = item.id.0,
        title = escape(&item.title),
        mime = mime(&item.path).unwrap_or("application/octet-stream"),
    )
}

fn content_directory(
    action: &str,
    arguments: &Arguments,
    request: &HttpRequest,
    shared: &Shared,
) -> ActionResult {
    let update = || shared.playback().generation.to_string();
    match action {
        "GetSearchCapabilities" => Ok(vec![("SearchCaps", String::new())]),
        "GetSortCapabilities" => Ok(vec![("SortCaps", String::new())]),
        "GetSystemUpdateID" => Ok(vec![("Id", update())]),
        "Browse" => {
            let base = format!("http://{}", request.local);
            let start: usize = arguments.get("StartingIndex").parse().unwrap_or(0);
            let count = match arguments.get("RequestedCount").parse().unwrap_or(0) {
                0 => MAX_BROWSE,
                count => count.min(MAX_BROWSE),
            };
            let (body, returned, total) = browse(
                arguments.get("ObjectID"),
                arguments.get("BrowseFlag"),
                start,
                count,
                &base,
                shared,
            )?;
            Ok(vec![
                ("Result", didl(&body)),
                ("NumberReturned", returned.to_string()),
                ("TotalMatches", total.to_string()),
                ("UpdateID", update()),
            ])
        }
        _ => Err((401, "Invalid Action".into())),
    }
}

/// The DIDL-Lite entries of one Browse answer, how many and how many in all.
fn browse(
    object: &str,
    flag: &str,
    start: usize,
    count: usize,
    base: &str,
    shared: &Shared,
) -> Result<(String, usize, usize), (u16, String)> {
    let no_object = || (701, "No such object".to_owned());
    let children = match flag {
        "BrowseDirectChildren" => true,
        "BrowseMetadata" => false,
        _ => return Err((402, "Invalid Args".into())),
    };
    if object == "0" {
        let Answer::Playlists(lists) = player(shared.ask(Ask::Playlists))? else {
            return Err(no_object());
        };
        if !children {
            let root = format!(
                "<container id=\"0\" parentID=\"-1\" childCount=\"{}\" restricted=\"1\">\
                 <dc:title>{}</dc:title><upnp:class>object.container</upnp:class></container>",
                lists.len(),
                escape(&shared.settings.name)
            );
            return Ok((root, 1, 1));
        }
        let body: String = lists
            .iter()
            .enumerate()
            .skip(start)
            .take(count)
            .map(|(index, (name, tracks))| container(&format!("pl-{index}"), "0", name, *tracks))
            .collect();
        let returned = lists.len().saturating_sub(start).min(count);
        return Ok((body, returned, lists.len()));
    }
    if let Some(list) = object.strip_prefix("pl-") {
        let list: usize = list.parse().map_err(|_| no_object())?;
        if !children {
            let Answer::Playlists(lists) = player(shared.ask(Ask::Playlists))? else {
                return Err(no_object());
            };
            let (name, tracks) = lists.get(list).ok_or_else(no_object)?;
            return Ok((container(object, "0", name, *tracks), 1, 1));
        }
        let Answer::Items { total, items } = player(shared.ask(Ask::Items {
            list,
            offset: start,
            limit: count,
        }))?
        else {
            return Err(no_object());
        };
        let body = items
            .iter()
            .map(|item| item_didl(item, object, base))
            .collect();
        return Ok((body, items.len(), total));
    }
    if let Some(id) = object.strip_prefix("t-")
        && !children
    {
        let id = id.parse().map_err(|_| no_object())?;
        let Answer::Item(Some((list, item))) = player(shared.ask(Ask::Item(TrackId(id))))? else {
            return Err(no_object());
        };
        return Ok((item_didl(&item, &format!("pl-{list}"), base), 1, 1));
    }
    Err(no_object())
}

// ----------------------------------------------------------------- renderer

fn transport_state(shared: &Shared) -> &'static str {
    let playback = shared.playback();
    if playback.state == "STOPPED" && shared.transport.lock().unwrap().uri.is_empty() {
        "NO_MEDIA_PRESENT"
    } else {
        playback.state
    }
}

fn av_transport(action: &str, arguments: &Arguments, shared: &Shared) -> ActionResult {
    let command = |command| player(shared.ask(Ask::Command(command))).map(|_| Vec::new());
    match action {
        "SetAVTransportURI" => {
            let uri = arguments.get("CurrentURI").trim().to_owned();
            if !(uri.starts_with("http://") || uri.starts_with("https://")) {
                return Err((716, "Only http addresses can be played".into()));
            }
            let metadata = arguments.get("CurrentURIMetaData").to_owned();
            let playing = shared.playback().state == "PLAYING";
            *shared.transport.lock().unwrap() = Transport {
                uri: uri.clone(),
                metadata: metadata.clone(),
                pending: !playing,
            };
            // A new address while playing starts at once, like other renderers.
            if playing {
                command(Command::Play(Some((
                    uri,
                    crate::upnp::didl_track(&metadata),
                ))))?;
            }
            Ok(Vec::new())
        }
        "Play" => {
            // After the track ended, Play starts it again.
            let stopped = shared.playback().state == "STOPPED";
            let start = {
                let mut transport = shared.transport.lock().unwrap();
                let start =
                    std::mem::take(&mut transport.pending) || stopped && !transport.uri.is_empty();
                start.then(|| (transport.uri.clone(), transport.metadata.clone()))
            };
            command(Command::Play(start.map(|(uri, metadata)| {
                let track = crate::upnp::didl_track(&metadata);
                (uri, track)
            })))
        }
        "Pause" => command(Command::Pause),
        "Stop" => {
            command(Command::Stop)?;
            // Play after Stop starts the address from the beginning again.
            let mut transport = shared.transport.lock().unwrap();
            transport.pending = !transport.uri.is_empty();
            Ok(Vec::new())
        }
        "Next" => command(Command::Next),
        "Previous" => command(Command::Previous),
        "Seek" => {
            if !matches!(arguments.get("Unit"), "REL_TIME" | "ABS_TIME") {
                return Err((710, "Seek mode not supported".into()));
            }
            let target = crate::upnp::duration(arguments.get("Target"))
                .ok_or((711, "Illegal seek target".to_owned()))?;
            command(Command::Seek(target))
        }
        "GetTransportInfo" => Ok(vec![
            ("CurrentTransportState", transport_state(shared).into()),
            ("CurrentTransportStatus", "OK".into()),
            ("CurrentSpeed", "1".into()),
        ]),
        "GetPositionInfo" => {
            let playback = shared.playback();
            let transport = shared.transport.lock().unwrap().clone();
            let time = upnp_time(playback.position);
            Ok(vec![
                (
                    "Track",
                    if transport.uri.is_empty() { "0" } else { "1" }.into(),
                ),
                (
                    "TrackDuration",
                    upnp_time(playback.length.unwrap_or_default()),
                ),
                ("TrackMetaData", transport.metadata),
                ("TrackURI", transport.uri),
                ("RelTime", time.clone()),
                ("AbsTime", time),
                ("RelCount", "2147483647".into()),
                ("AbsCount", "2147483647".into()),
            ])
        }
        "GetMediaInfo" => {
            let playback = shared.playback();
            let transport = shared.transport.lock().unwrap().clone();
            Ok(vec![
                (
                    "NrTracks",
                    if transport.uri.is_empty() { "0" } else { "1" }.into(),
                ),
                (
                    "MediaDuration",
                    upnp_time(playback.length.unwrap_or_default()),
                ),
                ("CurrentURI", transport.uri),
                ("CurrentURIMetaData", transport.metadata),
                ("NextURI", String::new()),
                ("NextURIMetaData", String::new()),
                ("PlayMedium", "NETWORK".into()),
                ("RecordMedium", "NOT_IMPLEMENTED".into()),
                ("WriteStatus", "NOT_IMPLEMENTED".into()),
            ])
        }
        "GetDeviceCapabilities" => Ok(vec![
            ("PlayMedia", "NETWORK".into()),
            ("RecMedia", "NOT_IMPLEMENTED".into()),
            ("RecQualityModes", "NOT_IMPLEMENTED".into()),
        ]),
        "GetTransportSettings" => Ok(vec![
            ("PlayMode", "NORMAL".into()),
            ("RecQualityMode", "NOT_IMPLEMENTED".into()),
        ]),
        "GetCurrentTransportActions" => Ok(vec![("Actions", TRANSPORT_ACTIONS.into())]),
        _ => Err((401, "Invalid Action".into())),
    }
}

fn rendering_control(action: &str, arguments: &Arguments, shared: &Shared) -> ActionResult {
    let command = |command| player(shared.ask(Ask::Command(command))).map(|_| Vec::new());
    match action {
        "GetVolume" => Ok(vec![(
            "CurrentVolume",
            shared.playback().volume.to_string(),
        )]),
        "SetVolume" => {
            let volume: u8 = arguments
                .get("DesiredVolume")
                .trim()
                .parse()
                .ok()
                .filter(|volume| *volume <= 100)
                .ok_or((402, "Invalid Args".to_owned()))?;
            command(Command::Volume(volume))
        }
        "GetMute" => Ok(vec![(
            "CurrentMute",
            if shared.playback().muted { "1" } else { "0" }.into(),
        )]),
        "SetMute" => {
            let muted = match arguments.get("DesiredMute").trim() {
                "1" | "true" | "True" => true,
                "0" | "false" | "False" => false,
                _ => return Err((402, "Invalid Args".into())),
            };
            command(Command::Mute(muted))
        }
        "ListPresets" => Ok(vec![("CurrentPresetNameList", "FactoryDefaults".into())]),
        "SelectPreset" => Ok(Vec::new()),
        _ => Err((401, "Invalid Action".into())),
    }
}

// ---------------------------------------------------------------- OpenHome

fn truth(value: bool) -> String {
    if value { "true" } else { "false" }.into()
}

fn flag(text: &str) -> Result<bool, (u16, String)> {
    match text.trim() {
        "1" | "true" | "True" | "yes" => Ok(true),
        "0" | "false" | "False" | "no" => Ok(false),
        _ => Err((402, "Invalid Args".into())),
    }
}

fn number(text: &str) -> Result<u32, (u16, String)> {
    text.trim()
        .parse()
        .map_err(|_| (402, "Invalid Args".to_owned()))
}

fn seconds(time: Duration) -> String {
    time.as_secs().to_string()
}

fn oh_state(playback: &Playback) -> &'static str {
    match playback.state {
        "PLAYING" => "Playing",
        "PAUSED_PLAYBACK" => "Paused",
        "TRANSITIONING" => "Buffering",
        _ => "Stopped",
    }
}

const SOURCE_XML: &str = "<SourceList><Source><Name>Playlist</Name><Type>Playlist</Type>\
                          <Visible>true</Visible></Source></SourceList>";

fn oh_product(action: &str, shared: &Shared) -> ActionResult {
    let name = || shared.settings.name.clone();
    let url = || crate::PROJECT_URL.to_owned();
    Ok(match action {
        "Manufacturer" => vec![
            ("Name", "Rust Player".into()),
            ("Info", String::new()),
            ("Url", url()),
            ("ImageUri", String::new()),
        ],
        "Model" => vec![
            ("Name", "Rust Player".into()),
            ("Info", env!("CARGO_PKG_VERSION").into()),
            ("Url", url()),
            ("ImageUri", String::new()),
        ],
        "Product" => vec![
            ("Room", name()),
            ("Name", name()),
            ("Info", String::new()),
            ("Url", String::new()),
            ("ImageUri", String::new()),
        ],
        "Standby" => vec![("Value", truth(false))],
        "SetStandby" | "SetSourceIndexByName" => Vec::new(),
        "SourceCount" => vec![("Value", "1".into())],
        "SourceXml" => vec![("Value", SOURCE_XML.into())],
        "SourceIndex" | "SourceXmlChangeCount" => vec![("Value", "0".into())],
        "SetSourceIndex" => Vec::new(),
        "Source" => vec![
            ("SystemName", "Playlist".into()),
            ("Type", "Playlist".into()),
            ("Name", "Playlist".into()),
            ("Visible", truth(true)),
        ],
        "Attributes" => vec![("Value", "Info Time Volume".into())],
        _ => return Err((401, "Invalid Action".into())),
    })
}

fn oh_playlist(action: &str, arguments: &Arguments, shared: &Shared) -> ActionResult {
    let command = |command| player(shared.ask(Ask::Command(command))).map(|_| Vec::new());
    let change = |change| player(shared.ask(Ask::Queue(change)));
    let missing = || (800, "Id not found".to_owned());
    let playback = shared.playback();
    match action {
        "Play" => change(QueueChange::Play(None)).map(|_| Vec::new()),
        "Pause" => command(Command::Pause),
        "Stop" => command(Command::Stop),
        "Next" => command(Command::Next),
        "Previous" => command(Command::Previous),
        "SetRepeat" => {
            change(QueueChange::Repeat(flag(arguments.get("Value"))?)).map(|_| Vec::new())
        }
        "SetShuffle" => {
            change(QueueChange::Shuffle(flag(arguments.get("Value"))?)).map(|_| Vec::new())
        }
        "Repeat" => Ok(vec![("Value", truth(playback.repeat))]),
        "Shuffle" => Ok(vec![("Value", truth(playback.shuffle))]),
        "SeekSecondAbsolute" => command(Command::Seek(Duration::from_secs(
            number(arguments.get("Value"))?.into(),
        ))),
        "SeekSecondRelative" => {
            let by: i64 = arguments
                .get("Value")
                .trim()
                .parse()
                .map_err(|_| (402, "Invalid Args".to_owned()))?;
            let target = (playback.position.as_secs() as i64 + by).max(0) as u64;
            command(Command::Seek(Duration::from_secs(target)))
        }
        "SeekId" => {
            let wanted = number(arguments.get("Value"))?;
            let track = {
                let openhome = shared.openhome.lock().unwrap();
                openhome.entry(&playback, wanted).ok_or_else(missing)?.id
            };
            change(QueueChange::Play(Some(track))).map(|_| Vec::new())
        }
        "SeekIndex" => {
            let index = number(arguments.get("Value"))? as usize;
            let track = playback.queue.get(index).ok_or_else(missing)?.id;
            change(QueueChange::Play(Some(track))).map(|_| Vec::new())
        }
        "TransportState" => Ok(vec![("Value", oh_state(&playback).into())]),
        "Id" => {
            let mut openhome = shared.openhome.lock().unwrap();
            let id = playback.current.map_or(0, |track| openhome.number(track));
            Ok(vec![("Value", id.to_string())])
        }
        "Read" => {
            let wanted = number(arguments.get("Id"))?;
            let mut openhome = shared.openhome.lock().unwrap();
            let entry = openhome
                .entry(&playback, wanted)
                .ok_or_else(missing)?
                .clone();
            Ok(vec![
                ("Uri", entry.uri.clone()),
                ("Metadata", openhome.metadata(&entry)),
            ])
        }
        "ReadList" => {
            let mut openhome = shared.openhome.lock().unwrap();
            let mut list = String::from("<TrackList>");
            for wanted in arguments
                .get("IdList")
                .split(|c: char| c.is_whitespace() || c == ',')
                .filter_map(|id| id.parse().ok())
            {
                let Some(entry) = openhome.entry(&playback, wanted).cloned() else {
                    continue;
                };
                let metadata = openhome.metadata(&entry);
                let _ = write!(
                    list,
                    "<Entry><Id>{wanted}</Id><Uri>{}</Uri><Metadata>{}</Metadata></Entry>",
                    escape(&entry.uri),
                    escape(&metadata)
                );
            }
            list.push_str("</TrackList>");
            Ok(vec![("TrackList", list)])
        }
        "Insert" => {
            let after = number(arguments.get("AfterId"))?;
            let after = if after == 0 {
                None
            } else {
                let openhome = shared.openhome.lock().unwrap();
                Some(openhome.entry(&playback, after).ok_or_else(missing)?.id)
            };
            if playback.queue.len() >= TRACKS_MAX {
                return Err((801, "Playlist full".into()));
            }
            let uri = arguments.get("Uri").trim().to_owned();
            if !(uri.starts_with("http://") || uri.starts_with("https://")) {
                return Err((716, "Only http addresses can be played".into()));
            }
            let metadata = arguments.get("Metadata").to_owned();
            let track = crate::upnp::didl_track(&metadata);
            let Answer::Inserted(new) = change(QueueChange::Insert { after, uri, track })? else {
                return Err((501, "The track was not added".into()));
            };
            let mut openhome = shared.openhome.lock().unwrap();
            if !metadata.trim().is_empty() {
                openhome.metadata.insert(new, metadata);
            }
            Ok(vec![("NewId", openhome.number(new).to_string())])
        }
        "DeleteId" => {
            let wanted = number(arguments.get("Value"))?;
            let track = {
                let openhome = shared.openhome.lock().unwrap();
                openhome.entry(&playback, wanted).ok_or_else(missing)?.id
            };
            change(QueueChange::Delete(track)).map(|_| Vec::new())
        }
        "DeleteAll" => change(QueueChange::DeleteAll).map(|_| Vec::new()),
        "TracksMax" => Ok(vec![("Value", TRACKS_MAX.to_string())]),
        "IdArray" => {
            let openhome = shared.openhome.lock().unwrap();
            Ok(vec![
                ("Token", openhome.token.to_string()),
                ("Array", id_array(&openhome.array)),
            ])
        }
        "IdArrayChanged" => {
            let token = number(arguments.get("Token"))?;
            let changed = shared.openhome.lock().unwrap().token != token;
            Ok(vec![("Value", truth(changed))])
        }
        "ProtocolInfo" => Ok(vec![("Value", protocol_list())]),
        _ => Err((401, "Invalid Action".into())),
    }
}

/// The queue's numbers as OpenHome sends them: big-endian, in Base64.
fn id_array(numbers: &[u32]) -> String {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let bytes: Vec<u8> = numbers.iter().flat_map(|id| id.to_be_bytes()).collect();
    STANDARD.encode(bytes)
}

fn oh_time(action: &str, shared: &Shared) -> ActionResult {
    if action != "Time" {
        return Err((401, "Invalid Action".into()));
    }
    let playback = shared.playback();
    let count = shared.openhome.lock().unwrap().track_count;
    Ok(vec![
        ("TrackCount", count.to_string()),
        ("Duration", seconds(playback.length.unwrap_or_default())),
        ("Seconds", seconds(playback.position)),
    ])
}

/// The playing queue entry and its details, if any.
fn current_entry(shared: &Shared, playback: &Playback) -> (String, String) {
    let Some(entry) = playback
        .current
        .and_then(|track| playback.queue.iter().find(|entry| entry.id == track))
    else {
        return (String::new(), String::new());
    };
    let metadata = shared.openhome.lock().unwrap().metadata(entry);
    (entry.uri.clone(), metadata)
}

fn oh_info(action: &str, shared: &Shared) -> ActionResult {
    let playback = shared.playback();
    let count = shared.openhome.lock().unwrap().track_count.to_string();
    Ok(match action {
        "Counters" => vec![
            ("TrackCount", count.clone()),
            ("DetailsCount", count),
            ("MetatextCount", "0".into()),
        ],
        "Track" => {
            let (uri, metadata) = current_entry(shared, &playback);
            vec![("Uri", uri), ("Metadata", metadata)]
        }
        "Details" => vec![
            ("Duration", seconds(playback.length.unwrap_or_default())),
            ("BitRate", "0".into()),
            ("BitDepth", "0".into()),
            ("SampleRate", "0".into()),
            ("Lossless", truth(false)),
            ("CodecName", String::new()),
        ],
        "Metatext" => vec![("Value", String::new())],
        _ => return Err((401, "Invalid Action".into())),
    })
}

fn oh_volume(action: &str, arguments: &Arguments, shared: &Shared) -> ActionResult {
    let command = |command| player(shared.ask(Ask::Command(command))).map(|_| Vec::new());
    let playback = shared.playback();
    match action {
        "Characteristics" => Ok(vec![
            ("VolumeMax", "100".into()),
            ("VolumeUnity", "100".into()),
            ("VolumeSteps", "100".into()),
            ("VolumeMilliDbPerStep", "500".into()),
            ("BalanceMax", "0".into()),
            ("FadeMax", "0".into()),
        ]),
        "SetVolume" => {
            let volume = number(arguments.get("Value"))?.min(100) as u8;
            command(Command::Volume(volume))
        }
        "VolumeInc" => command(Command::Volume(playback.volume.saturating_add(1).min(100))),
        "VolumeDec" => command(Command::Volume(playback.volume.saturating_sub(1))),
        "Volume" => Ok(vec![("Value", playback.volume.to_string())]),
        "SetMute" => command(Command::Mute(flag(arguments.get("Value"))?)),
        "Mute" => Ok(vec![("Value", truth(playback.muted))]),
        "VolumeLimit" => Ok(vec![("Value", "100".into())]),
        _ => Err((401, "Invalid Action".into())),
    }
}

// ------------------------------------------------------------------ events

fn subscribe(
    request: &HttpRequest,
    service: &'static str,
    renderer: bool,
    shared: &Shared,
) -> Response {
    let timeout = request
        .header("timeout")
        .and_then(|timeout| timeout.trim().strip_prefix("Second-"))
        .and_then(|seconds| seconds.parse::<u64>().ok())
        .unwrap_or(u64::from(MAX_AGE))
        .clamp(60, 3600);
    let expires = Instant::now() + Duration::from_secs(timeout);
    let mut subscribers = shared.subscribers.lock().unwrap();
    let sid = if let Some(sid) = request.header("sid") {
        let Some(subscriber) = subscribers.iter_mut().find(|known| known.sid == sid) else {
            return Response::new(412, "text/plain", "");
        };
        subscriber.expires = expires;
        subscriber.sid.clone()
    } else {
        // Events go back only to the device that subscribed, so nobody can
        // make Rust Player send them elsewhere.
        let callback = request
            .header("callback")
            .and_then(|callback| callback.split('>').next())
            .map(|callback| callback.trim().trim_start_matches('<').to_owned())
            .filter(|callback| {
                url::Url::parse(callback).is_ok_and(|url| {
                    url.scheme() == "http"
                        && url
                            .host_str()
                            .and_then(|host| host.trim_matches(['[', ']']).parse::<IpAddr>().ok())
                            .is_some_and(|ip| ip == request.peer.ip())
                })
            });
        let Some(callback) = callback else {
            return Response::new(412, "text/plain", "");
        };
        if subscribers.len() >= 64 {
            return Response::new(503, "text/plain", "");
        }
        let sid = format!("uuid:{}", new_uuid());
        subscribers.push(Subscriber {
            sid: sid.clone(),
            callback,
            service,
            renderer,
            expires,
            seq: 0,
            last: String::new(),
        });
        sid
    };
    Response::new(200, "text/plain", "")
        .header(format!("SID: {sid}"))
        .header(format!("TIMEOUT: Second-{timeout}"))
        .header("SERVER: Windows UPnP/1.0 RustPlayer")
}

/// The event body for a service's subscribers: the values that change,
/// without the position, so a playing track sends nothing every second.
fn event_body(service: &str, renderer: bool, shared: &Shared) -> String {
    let playback = shared.playback();
    let properties = |values: &[(&str, &str)]| {
        let mut body = String::from(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
             <e:propertyset xmlns:e=\"urn:schemas-upnp-org:event-1-0\">",
        );
        for (name, value) in values {
            let _ = write!(
                body,
                "<e:property><{name}>{}</{name}></e:property>",
                escape(value)
            );
        }
        body + "</e:propertyset>"
    };
    let property = |name: &str, value: &str| properties(&[(name, value)]);
    match service {
        AVT => {
            let transport = shared.transport.lock().unwrap().clone();
            let length = upnp_time(playback.length.unwrap_or_default());
            let tracks = if transport.uri.is_empty() { "0" } else { "1" };
            let last_change = format!(
                "<Event xmlns=\"urn:schemas-upnp-org:metadata-1-0/AVT/\"><InstanceID val=\"0\">\
                 <TransportState val=\"{state}\"/><TransportStatus val=\"OK\"/>\
                 <CurrentPlayMode val=\"NORMAL\"/><TransportPlaySpeed val=\"1\"/>\
                 <NumberOfTracks val=\"{tracks}\"/><CurrentTrack val=\"{tracks}\"/>\
                 <CurrentTrackDuration val=\"{length}\"/><CurrentMediaDuration val=\"{length}\"/>\
                 <CurrentTrackURI val=\"{uri}\"/><AVTransportURI val=\"{uri}\"/>\
                 <CurrentTrackMetaData val=\"{metadata}\"/>\
                 <AVTransportURIMetaData val=\"{metadata}\"/>\
                 <CurrentTransportActions val=\"{TRANSPORT_ACTIONS}\"/></InstanceID></Event>",
                state = transport_state(shared),
                uri = escape(&transport.uri),
                metadata = escape(&transport.metadata),
            );
            property("LastChange", &last_change)
        }
        RCS => property(
            "LastChange",
            &format!(
                "<Event xmlns=\"urn:schemas-upnp-org:metadata-1-0/RCS/\"><InstanceID val=\"0\">\
                 <Volume channel=\"Master\" val=\"{}\"/><Mute channel=\"Master\" val=\"{}\"/>\
                 </InstanceID></Event>",
                playback.volume,
                u8::from(playback.muted)
            ),
        ),
        CDS => property("SystemUpdateID", &playback.generation.to_string()),
        OH_PRODUCT => {
            let name = &shared.settings.name;
            properties(&[
                ("ManufacturerName", "Rust Player"),
                ("ManufacturerInfo", ""),
                ("ManufacturerUrl", crate::PROJECT_URL),
                ("ManufacturerImageUri", ""),
                ("ModelName", "Rust Player"),
                ("ModelInfo", env!("CARGO_PKG_VERSION")),
                ("ModelUrl", crate::PROJECT_URL),
                ("ModelImageUri", ""),
                ("ProductRoom", name),
                ("ProductName", name),
                ("ProductInfo", ""),
                ("ProductUrl", ""),
                ("ProductImageUri", ""),
                ("Standby", "false"),
                ("SourceIndex", "0"),
                ("SourceCount", "1"),
                ("SourceXml", SOURCE_XML),
                ("Attributes", "Info Time Volume"),
            ])
        }
        OH_PLAYLIST => {
            let (id, token_array) = {
                let mut openhome = shared.openhome.lock().unwrap();
                let id = playback.current.map_or(0, |track| openhome.number(track));
                (id, id_array(&openhome.array))
            };
            properties(&[
                ("TransportState", oh_state(&playback)),
                ("Repeat", &truth(playback.repeat)),
                ("Shuffle", &truth(playback.shuffle)),
                ("Id", &id.to_string()),
                ("IdArray", &token_array),
                ("TracksMax", &TRACKS_MAX.to_string()),
                ("ProtocolInfo", &protocol_list()),
            ])
        }
        OH_TIME => {
            let count = shared.openhome.lock().unwrap().track_count;
            properties(&[
                ("TrackCount", &count.to_string()),
                ("Duration", &seconds(playback.length.unwrap_or_default())),
                ("Seconds", &seconds(playback.position)),
            ])
        }
        OH_INFO => {
            let count = shared.openhome.lock().unwrap().track_count.to_string();
            let (uri, metadata) = current_entry(shared, &playback);
            properties(&[
                ("TrackCount", &count),
                ("DetailsCount", &count),
                ("MetatextCount", "0"),
                ("Uri", &uri),
                ("Metadata", &metadata),
                ("Duration", &seconds(playback.length.unwrap_or_default())),
                ("BitRate", "0"),
                ("BitDepth", "0"),
                ("SampleRate", "0"),
                ("Lossless", "false"),
                ("CodecName", ""),
                ("Metatext", ""),
            ])
        }
        OH_VOLUME => properties(&[
            ("Volume", &playback.volume.to_string()),
            ("Mute", &truth(playback.muted)),
            ("Balance", "0"),
            ("Fade", "0"),
            ("VolumeLimit", "100"),
            ("VolumeMax", "100"),
            ("VolumeUnity", "100"),
            ("VolumeSteps", "100"),
            ("VolumeMilliDbPerStep", "500"),
            ("BalanceMax", "0"),
            ("FadeMax", "0"),
        ]),
        _ => {
            let (source, sink) = protocols(renderer);
            properties(&[
                ("SourceProtocolInfo", &source),
                ("SinkProtocolInfo", &sink),
                ("CurrentConnectionIDs", "0"),
            ])
        }
    }
}

fn send_events(shared: &Shared, stop: &AtomicBool) {
    while !stop.load(Ordering::SeqCst) {
        let due: Vec<(String, String, u32, String)> = {
            let mut subscribers = shared.subscribers.lock().unwrap();
            let now = Instant::now();
            subscribers.retain(|subscriber| subscriber.expires > now);
            subscribers
                .iter_mut()
                .filter_map(|subscriber| {
                    let body = event_body(subscriber.service, subscriber.renderer, shared);
                    if body == subscriber.last {
                        return None;
                    }
                    subscriber.last = body.clone();
                    let seq = subscriber.seq;
                    subscriber.seq = subscriber.seq.wrapping_add(1).max(1);
                    Some((
                        subscriber.callback.clone(),
                        subscriber.sid.clone(),
                        seq,
                        body,
                    ))
                })
                .collect()
        };
        for (callback, sid, seq, body) in due {
            notify(&callback, &sid, seq, &body);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn notify(callback: &str, sid: &str, seq: u32, body: &str) {
    let Ok(url) = url::Url::parse(callback) else {
        return;
    };
    let Some(Ok(address)) = url
        .socket_addrs(|| Some(80))
        .ok()
        .and_then(|addresses| addresses.into_iter().next())
        .map(Ok::<_, ()>)
    else {
        return;
    };
    let Ok(mut stream) = TcpStream::connect_timeout(&address, Duration::from_secs(1)) else {
        return;
    };
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let path = match url.query() {
        Some(query) => format!("{}?{query}", url.path()),
        None => url.path().to_owned(),
    };
    let request = format!(
        "NOTIFY {path} HTTP/1.1\r\nHOST: {address}\r\nCONTENT-TYPE: text/xml; charset=\"utf-8\"\r\n\
         NT: upnp:event\r\nNTS: upnp:propchange\r\nSID: {sid}\r\nSEQ: {seq}\r\n\
         CONTENT-LENGTH: {}\r\nCONNECTION: close\r\n\r\n{body}",
        body.len()
    );
    if stream.write_all(request.as_bytes()).is_ok() {
        let mut answer = [0; 64];
        let _ = stream.read(&mut answer);
    }
}

// -------------------------------------------------------------------- SSDP

/// (notification type, unique service name) pairs a device announces.
fn announcements(device: &Device) -> Vec<(String, String)> {
    let uuid = format!("uuid:{}", device.uuid);
    let mut list = vec![
        (
            "upnp:rootdevice".to_owned(),
            format!("{uuid}::upnp:rootdevice"),
        ),
        (uuid.clone(), uuid.clone()),
        (device.kind.to_owned(), format!("{uuid}::{}", device.kind)),
    ];
    for (kind, ..) in device.services {
        if !list.iter().any(|(known, _)| known == kind) {
            list.push(((*kind).to_owned(), format!("{uuid}::{kind}")));
        }
    }
    list
}

/// The search target of an M-SEARCH request, if it is one.
fn search_target(message: &str) -> Option<&str> {
    let mut lines = message.split("\r\n");
    if !lines.next()?.starts_with("M-SEARCH * HTTP/1.1") {
        return None;
    }
    let header = |name: &str| {
        message.split("\r\n").skip(1).find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.trim()
                .eq_ignore_ascii_case(name)
                .then_some(value.trim())
        })
    };
    if header("man")? != "\"ssdp:discover\"" {
        return None;
    }
    header("st")
}

/// The answers to a search for `target`.
fn search_answers(settings: &Settings, target: &str, base: &str) -> Vec<String> {
    let mut answers = Vec::new();
    for device in devices(settings) {
        for (kind, usn) in announcements(&device) {
            if target == "ssdp:all" || target == kind {
                answers.push(format!(
                    "HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age={MAX_AGE}\r\nEXT:\r\n\
                     LOCATION: {base}/{}/description.xml\r\n\
                     SERVER: Windows UPnP/1.0 RustPlayer/{}\r\nST: {kind}\r\nUSN: {usn}\r\n\r\n",
                    device.path,
                    env!("CARGO_PKG_VERSION")
                ));
            }
        }
    }
    answers
}

fn ssdp_notify(settings: &Settings, socket: &UdpSocket, base: &str, alive: bool) {
    for device in devices(settings) {
        for (kind, usn) in announcements(&device) {
            let message = if alive {
                format!(
                    "NOTIFY * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\n\
                     CACHE-CONTROL: max-age={MAX_AGE}\r\n\
                     LOCATION: {base}/{}/description.xml\r\nNT: {kind}\r\nNTS: ssdp:alive\r\n\
                     SERVER: Windows UPnP/1.0 RustPlayer/{}\r\nUSN: {usn}\r\n\r\n",
                    device.path,
                    env!("CARGO_PKG_VERSION")
                )
            } else {
                format!(
                    "NOTIFY * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nNT: {kind}\r\n\
                     NTS: ssdp:byebye\r\nUSN: {usn}\r\n\r\n"
                )
            };
            let _ = socket.send_to(message.as_bytes(), (SSDP_GROUP, 1900));
        }
    }
}

/// Announces the devices and answers searches until `stop` is set.
fn ssdp(settings: &Settings, port: u16, stop: &AtomicBool) -> Result<(), String> {
    use socket2::{Domain, Protocol, Socket, Type};
    let Some(IpAddr::V4(ip)) = network_ip() else {
        return Err("No local network found.".into());
    };
    let failed = |error: std::io::Error| format!("Could not listen for searches: {error}");
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP)).map_err(failed)?;
    // Windows' own SSDP service uses the same port.
    socket.set_reuse_address(true).map_err(failed)?;
    socket
        .bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, 1900)).into())
        .map_err(failed)?;
    socket.join_multicast_v4(&SSDP_GROUP, &ip).map_err(failed)?;
    socket.set_multicast_if_v4(&ip).map_err(failed)?;
    socket.set_multicast_ttl_v4(2).map_err(failed)?;
    socket
        .set_read_timeout(Some(Duration::from_millis(250)))
        .map_err(failed)?;
    let socket: UdpSocket = socket.into();
    let base = format!("http://{ip}:{port}");
    ssdp_notify(settings, &socket, &base, true);
    let mut announced = Instant::now();
    let mut repeated = false;
    let mut buffer = [0; 2048];
    while !stop.load(Ordering::SeqCst) {
        // UDP may lose packets: say it twice at the start, then regularly.
        if !repeated && announced.elapsed() > Duration::from_secs(1)
            || announced.elapsed() > Duration::from_secs(u64::from(MAX_AGE) / 3)
        {
            ssdp_notify(settings, &socket, &base, true);
            announced = Instant::now();
            repeated = true;
        }
        let Ok((read, from)) = socket.recv_from(&mut buffer) else {
            continue;
        };
        if !allowed(from.ip(), true) {
            continue;
        }
        let Ok(message) = std::str::from_utf8(&buffer[..read]) else {
            continue;
        };
        if let Some(target) = search_target(message) {
            for answer in search_answers(settings, target, &base) {
                let _ = socket.send_to(answer.as_bytes(), from);
            }
        }
    }
    ssdp_notify(settings, &socket, &base, false);
    Ok(())
}

// ------------------------------------------------------------------ player

impl crate::Player {
    /// Starts, restarts or stops the devices to match Settings, reports the
    /// playback state to them and answers their requests.
    pub(crate) fn sync_dlna(&mut self, ctx: &eframe::egui::Context) {
        let settings = &mut self.library.dlna;
        if settings.enabled()
            && (settings.server_uuid.is_empty() || settings.renderer_uuid.is_empty())
        {
            for uuid in [&mut settings.server_uuid, &mut settings.renderer_uuid] {
                if uuid.is_empty() {
                    *uuid = new_uuid();
                }
            }
            self.save();
        }
        let wanted = self
            .library
            .dlna
            .enabled()
            .then(|| self.library.dlna.clone());
        let running = self.dlna.as_ref().map(|server| &server.settings);
        if wanted.as_ref() != running && ctx.dragged_id().is_none() {
            // The old devices say goodbye first and free the port.
            self.dlna = None;
            if let Some(settings) = wanted {
                let wake = ctx.clone();
                self.dlna = Some(Server::start(settings, move || wake.request_repaint()));
            }
        }
        if self.dlna.is_none() {
            return;
        }
        if let Some(playing) = &self.playing
            && self.renderer_list() == self.library.locate(playing.id).map(|(list, _)| list)
        {
            self.dlna_last = Some(playing.id);
        }
        self.publish_dlna();
        let requests = self.dlna.as_ref().map(Server::requests).unwrap_or_default();
        for request in requests {
            let reply = self.dlna_reply(&request.ask, ctx);
            // The answer reflects the change, so the control point that
            // asks again right away sees the new queue.
            self.publish_dlna();
            request.answer(reply);
        }
    }

    fn publish_dlna(&self) {
        let Some(server) = &self.dlna else {
            return;
        };
        let now = self.script_now();
        let queue = self.dlna_queue_entries();
        let current = self
            .dlna_last
            .filter(|id| queue.iter().any(|entry| entry.id == *id));
        server.publish(Playback {
            state: if self.opening() {
                "TRANSITIONING"
            } else {
                match now.state {
                    "playing" => "PLAYING",
                    "paused" => "PAUSED_PLAYBACK",
                    _ => "STOPPED",
                }
            },
            position: now.position,
            length: now.length,
            volume: (self.library.volume * 100.0).round().clamp(0.0, 100.0) as u8,
            muted: self.library.muted,
            generation: self.library_generation,
            queue,
            current,
            repeat: self.library.repeat != crate::gapless_ui::Repeat::Off,
            shuffle: self.library.shuffle,
        });
    }

    /// The renderer's playlist, if there is one.
    fn renderer_list(&self) -> Option<usize> {
        self.library.playlists.iter().position(|playlist| {
            playlist.name == RENDERER_PLAYLIST
                && playlist.smart_query.is_none()
                && !playlist.album_list
                && playlist.watch_folder.is_none()
        })
    }

    /// The renderer's playlist, made when it is missing.
    fn make_renderer_list(&mut self) -> usize {
        if let Some(list) = self.renderer_list() {
            return list;
        }
        self.library.playlists.push(crate::library::Playlist {
            ids: Vec::new(),
            name: RENDERER_PLAYLIST.into(),
            tracks: Vec::new(),
            pinned: false,
            sidebar_position: None,
            // In the order the tracks came, like the sender's queue.
            sort: crate::library::Sort::Added,
            descending: false,
            sort_format: String::new(),
            smart_query: None,
            album_list: false,
            watch_folder: None,
            service: None,
            cover: Default::default(),
        });
        self.library.rebuild_locations();
        self.library.playlists.len() - 1
    }

    /// The OpenHome queue: the renderer's playlist, while the queue is on.
    fn dlna_queue_entries(&self) -> Vec<QueueEntry> {
        let settings = &self.library.dlna;
        let Some(list) = self
            .renderer_list()
            .filter(|_| settings.renderer && settings.openhome)
        else {
            return Vec::new();
        };
        let playlist = &self.library.playlists[list];
        playlist
            .tracks
            .iter()
            .zip(&playlist.ids)
            .map(|(path, id)| QueueEntry {
                id: *id,
                uri: crate::stream::url(path).to_owned(),
                track: crate::stream::media(path).unwrap_or_else(|| MediaTrack {
                    title: crate::library::file_title(path),
                    ..MediaTrack::default()
                }),
            })
            .collect()
    }

    /// Carries out a change of the OpenHome queue.
    fn dlna_queue(&mut self, change: &QueueChange, ctx: &eframe::egui::Context) -> Reply {
        let list = self.make_renderer_list();
        let in_queue = |player: &Self, id: TrackId| {
            player
                .library
                .locate(id)
                .filter(|(found, _)| *found == list)
                .map(|(_, index)| index)
                .ok_or_else(|| "The track is not in the queue".to_owned())
        };
        let playing_here = |player: &Self| {
            player
                .playing
                .as_ref()
                .is_some_and(|playing| in_queue(player, playing.id).is_ok())
        };
        match change {
            QueueChange::Insert { after, uri, track } => {
                let index = match after {
                    Some(after) => in_queue(self, *after)? + 1,
                    None => 0,
                };
                // Rust Player plays the queue in the sender's order.
                let playlist = &mut self.library.playlists[list];
                playlist.sort = crate::library::Sort::Added;
                playlist.descending = false;
                let entry = crate::stream::media_entry(uri, track);
                return Ok(Answer::Inserted(self.insert_entry(list, index, entry)));
            }
            QueueChange::Delete(id) => {
                let index = in_queue(self, *id)?;
                if self
                    .playing
                    .as_ref()
                    .is_some_and(|playing| playing.id == *id)
                {
                    self.stop();
                }
                self.remove_tracks(list, &[index]);
            }
            QueueChange::DeleteAll => {
                if playing_here(self) {
                    self.stop();
                }
                let all: Vec<usize> = (0..self.library.playlists[list].tracks.len()).collect();
                self.remove_tracks(list, &all);
                self.dlna_last = None;
            }
            QueueChange::Play(Some(id)) => {
                in_queue(self, *id)?;
                self.dlna_sent = None;
                self.start(*id, ctx);
            }
            QueueChange::Play(None) => {
                if playing_here(self) {
                    self.dlna_command(Command::Play(None), ctx)?;
                } else {
                    let first = self.library.playlists[list].ids.first().copied();
                    let start = self
                        .dlna_last
                        .filter(|id| in_queue(self, *id).is_ok())
                        .or(first);
                    if let Some(id) = start {
                        self.dlna_sent = None;
                        self.start(id, ctx);
                    }
                }
            }
            QueueChange::Repeat(on) => {
                self.library.repeat = if *on {
                    crate::gapless_ui::Repeat::All
                } else {
                    crate::gapless_ui::Repeat::Off
                };
                self.save();
            }
            QueueChange::Shuffle(on) => {
                if self.library.shuffle != *on {
                    self.toggle_shuffle();
                }
            }
        }
        Ok(Answer::Done)
    }

    /// Puts an entry into a playlist at `index` and returns its ID.
    fn insert_entry(&mut self, list: usize, index: usize, entry: PathBuf) -> TrackId {
        self.record_edit(list);
        let id = loop {
            let candidate = TrackId(rand::random());
            if self.library.locate(candidate).is_none() {
                break candidate;
            }
        };
        let playlist = &mut self.library.playlists[list];
        let index = index.min(playlist.tracks.len());
        playlist.tracks.insert(index, entry);
        playlist.ids.insert(index, id);
        // The view is read again with the new row.
        self.indexing.remove(&list);
        self.views.remove(&list);
        self.library.rebuild_locations();
        if self.order_list == Some(list)
            && let Some(playing) = self.playing.as_ref().map(|playing| playing.id)
        {
            self.plan(playing);
        }
        self.library_generation += 1;
        self.save();
        id
    }

    fn dlna_item(&self, list: usize, index: usize, path: &Path) -> Option<Item> {
        let info = self
            .views
            .get(&list)
            .and_then(|view| view.tracks.get(index));
        Some(Item {
            id: self.library.track_id((list, index))?,
            title: info
                .map(|info| info.title.trim())
                .filter(|title| !title.is_empty())
                .map_or_else(|| crate::library::file_title(path), str::to_owned),
            artist: info.map(|info| info.artist.clone()).unwrap_or_default(),
            album: info.map(|info| info.album.clone()).unwrap_or_default(),
            number: info.and_then(|info| info.number),
            duration: info.and_then(|info| info.duration),
            path: path.to_owned(),
        })
    }

    fn dlna_reply(&mut self, ask: &Ask, ctx: &eframe::egui::Context) -> Reply {
        match ask {
            Ask::Playlists => Ok(Answer::Playlists(
                self.library
                    .playlists
                    .iter()
                    .map(|list| {
                        let count = list.tracks.iter().filter(|path| servable(path)).count();
                        (list.name.clone(), count)
                    })
                    .collect(),
            )),
            Ask::Items {
                list,
                offset,
                limit,
            } => {
                let playlist = self
                    .library
                    .playlists
                    .get(*list)
                    .ok_or("No such playlist")?;
                let offered = playlist
                    .tracks
                    .iter()
                    .enumerate()
                    .filter(|(_, path)| servable(path));
                let total = offered.clone().count();
                let items = offered
                    .skip(*offset)
                    .take(*limit)
                    .filter_map(|(index, path)| self.dlna_item(*list, index, path))
                    .collect();
                Ok(Answer::Items { total, items })
            }
            Ask::Item(id) => Ok(Answer::Item(self.library.locate(*id).and_then(
                |(list, index)| {
                    let path = self.library.playlists[list].tracks.get(index)?;
                    servable(path)
                        .then(|| self.dlna_item(list, index, path))
                        .flatten()
                        .map(|item| (list, item))
                },
            ))),
            Ask::Command(command) => {
                if !self.library.dlna.renderer {
                    return Err("The renderer is off".into());
                }
                self.dlna_command(command.clone(), ctx)?;
                ctx.request_repaint();
                Ok(Answer::Done)
            }
            Ask::Queue(change) => {
                if !(self.library.dlna.renderer && self.library.dlna.openhome) {
                    return Err("The OpenHome queue is off".into());
                }
                let answer = self.dlna_queue(change, ctx)?;
                ctx.request_repaint();
                Ok(answer)
            }
        }
    }

    fn dlna_command(
        &mut self,
        command: Command,
        ctx: &eframe::egui::Context,
    ) -> Result<(), String> {
        use crate::taskbar::Command as Transport;
        match command {
            Command::Play(Some((uri, track))) => self.play_sent_track(&uri, &track, ctx),
            Command::Play(None) => self.run_transport_command(Transport::Play, ctx),
            Command::Pause => self.run_transport_command(Transport::Pause, ctx),
            Command::Stop => self.stop(),
            Command::Next => self.run_transport_command(Transport::Next, ctx),
            Command::Previous => self.run_transport_command(Transport::Previous, ctx),
            Command::Seek(position) => {
                if !self.seek(position, ctx) {
                    return Err("Nothing is playing, or the track cannot seek".into());
                }
            }
            Command::Volume(volume) => {
                self.library.volume = f32::from(volume) / 100.0;
                if volume > 0 {
                    self.library.muted = false;
                }
                self.volume_adjusted();
            }
            Command::Mute(muted) => {
                if self.library.muted != muted {
                    self.toggle_mute();
                }
            }
        }
        Ok(())
    }

    /// Whether the playing track was sent by another device while the
    /// renderer is on. Such a track stops at its end instead of moving on
    /// in the renderer's playlist: the sender plays its next track itself.
    pub(crate) fn playing_sent_track(&self) -> bool {
        self.dlna.is_some()
            && self.library.dlna.renderer
            && self
                .playing
                .as_ref()
                .is_some_and(|playing| Some(playing.id) == self.dlna_sent)
    }

    /// Plays a track another device sent, from the renderer's playlist.
    fn play_sent_track(&mut self, uri: &str, track: &MediaTrack, ctx: &eframe::egui::Context) {
        let entry = crate::stream::media_entry(uri, track);
        let list = self.make_renderer_list();
        let index = match self.library.playlists[list]
            .tracks
            .iter()
            .position(|known| *known == entry)
        {
            Some(index) => index,
            None => {
                self.append_to_playlist(list, vec![entry], ctx);
                self.library.playlists[list].tracks.len() - 1
            }
        };
        if let Some(id) = self.library.track_id((list, index)) {
            self.dlna_sent = Some(id);
            self.start(id, ctx);
        }
    }

    /// The UPnP part of Settings → Integrations. Returns whether a saved
    /// setting changed.
    pub(crate) fn dlna_settings(&mut self, ui: &mut eframe::egui::Ui) -> bool {
        let mut changed = false;
        ui.heading("UPnP / DLNA");
        let settings = &mut self.library.dlna;
        changed |= ui
            .checkbox(
                &mut settings.server,
                "Share playlists with other devices (media server)",
            )
            .on_hover_text(
                "TVs, phones and other players in the local network can browse your \
                 playlists and play their files.",
            )
            .changed();
        changed |= ui
            .checkbox(
                &mut settings.renderer,
                "Let other devices play music here (renderer)",
            )
            .on_hover_text(
                "Apps such as BubbleUPnP or foobar2000 can send a track to Rust Player \
                 and control playback and volume. Tracks sent here are kept in the \
                 \"UPnP renderer\" playlist.",
            )
            .changed();
        if settings.renderer {
            ui.indent("openhome", |ui| {
                changed |= ui
                    .checkbox(
                        &mut settings.openhome,
                        "Keep the queue here (OpenHome)",
                    )
                    .on_hover_text(
                        "Apps such as BubbleUPnP then keep their queue in the \"UPnP                          renderer\" playlist: the phone and Rust Player show the same list,                          and Rust Player plays it on by itself, also when the phone is off.",
                    )
                    .changed();
            });
        }
        if !settings.enabled() {
            return changed;
        }
        ui.horizontal(|ui| {
            ui.label("Name");
            let draft = self
                .dlna_name_draft
                .get_or_insert_with(|| self.library.dlna.name.clone());
            let response = ui.text_edit_singleline(draft);
            if response.lost_focus() {
                let name = draft.trim().to_owned();
                self.dlna_name_draft = None;
                if !name.is_empty() && name != self.library.dlna.name {
                    self.library.dlna.name = name;
                    changed = true;
                }
            }
            ui.label("Port");
            changed |= ui
                .add(eframe::egui::DragValue::new(&mut self.library.dlna.port).range(1024..=65535))
                .changed();
        });
        ui.weak(
            "UPnP has no passwords: every device in the local network can use what is \
             turned on here. Windows may ask whether Rust Player may pass the firewall.",
        );
        match self.dlna.as_ref().map(Server::status) {
            None | Some(Status::Starting) => {
                ui.weak("Starting…");
            }
            Some(Status::Failed(error)) => {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            Some(Status::Running { address, discovery }) => {
                let shown = network_ip().unwrap_or(address.ip());
                ui.weak(format!(
                    "Visible as \"{}\" at {shown}:{}.",
                    self.library.dlna.name,
                    address.port()
                ));
                if let Some(error) = discovery {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        format!("Other devices may not find it: {error}"),
                    );
                }
            }
        }
        changed
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn settings(server: bool, renderer: bool) -> Settings {
        Settings {
            server,
            renderer,
            name: "Test & Player".into(),
            port: 0,
            openhome: false,
            server_uuid: new_uuid(),
            renderer_uuid: new_uuid(),
        }
    }

    pub fn running(server: &Server) -> SocketAddr {
        for _ in 0..500 {
            match server.status() {
                Status::Running { address, .. } => return address,
                Status::Failed(error) => panic!("{error}"),
                Status::Starting => std::thread::sleep(Duration::from_millis(10)),
            }
        }
        panic!("UPnP devices did not start");
    }

    /// A SOAP request as control points send it.
    pub fn soap(base: &str, path: &str, service: &str, action: &str, arguments: &str) -> String {
        let body = format!(
            "<?xml version=\"1.0\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
             s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body>\
             <u:{action} xmlns:u=\"{service}\">{arguments}</u:{action}></s:Body></s:Envelope>"
        );
        let mut response = ureq::Agent::new_with_defaults()
            .post(&format!("{base}{path}"))
            .header("Content-Type", "text/xml; charset=\"utf-8\"")
            .header("SOAPACTION", &format!("\"{service}#{action}\""))
            .config()
            .http_status_as_error(false)
            .build()
            .send(body.as_str())
            .unwrap();
        response.body_mut().read_to_string().unwrap()
    }

    /// Answers the devices' questions like a player with one playlist of
    /// `files`, until `done` is set; records the commands.
    fn fake_player(
        server: &Server,
        files: &[PathBuf],
        commands: &Mutex<Vec<Command>>,
        done: &AtomicBool,
    ) {
        let item = |index: usize| Item {
            id: TrackId(1000 + index as u64),
            title: format!("Song {index}"),
            artist: "Band".into(),
            album: "Album".into(),
            number: Some(index as u32 + 1),
            duration: Some(Duration::from_secs(3)),
            path: files[index].clone(),
        };
        while !done.load(Ordering::SeqCst) {
            for request in server.requests() {
                let reply = match &request.ask {
                    Ask::Playlists => Ok(Answer::Playlists(vec![("Mine".into(), files.len())])),
                    Ask::Items {
                        list: 0,
                        offset,
                        limit,
                    } => Ok(Answer::Items {
                        total: files.len(),
                        items: (0..files.len())
                            .skip(*offset)
                            .take(*limit)
                            .map(item)
                            .collect(),
                    }),
                    Ask::Items { .. } => Err("No such playlist".into()),
                    Ask::Item(TrackId(id)) => Ok(Answer::Item(
                        id.checked_sub(1000)
                            .map(|index| index as usize)
                            .filter(|index| *index < files.len())
                            .map(|index| (0, item(index))),
                    )),
                    Ask::Command(command) => {
                        commands.lock().unwrap().push(command.clone());
                        Ok(Answer::Done)
                    }
                    Ask::Queue(_) => Err("No queue here".into()),
                };
                request.answer(reply);
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn the_media_server_lists_playlists_and_serves_files_with_ranges() {
        let folder = tempfile::tempdir().unwrap();
        let files: Vec<PathBuf> = (0..3)
            .map(|index| {
                let path = folder.path().join(format!("{index}.wav"));
                std::fs::write(&path, crate::test_servers::wav(0.5)).unwrap();
                path
            })
            .collect();
        let server = Server::start(settings(true, false), || {});
        let address = running(&server);
        let (commands, done) = (Mutex::new(Vec::new()), AtomicBool::new(false));
        std::thread::scope(|scope| {
            scope.spawn(|| fake_player(&server, &files, &commands, &done));
            let location = format!("http://{address}/server/description.xml");
            let found = crate::upnp::servers_at(&[location]);
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].name, "Test & Player");
            let top = crate::upnp::browse(&found[0], "0").unwrap();
            assert!(
                matches!(&top[..], [crate::upnp::Entry::Folder { id, title, children: Some(3) }]
                    if id == "pl-0" && title == "Mine"),
                "{top:?}"
            );
            let tracks = crate::upnp::browse(&found[0], "pl-0").unwrap();
            assert_eq!(tracks.len(), 3);
            let crate::upnp::Entry::Track { url, track, .. } = &tracks[1] else {
                panic!("{tracks:?}");
            };
            assert_eq!(track.title, "Song 1");
            assert_eq!(track.artist, "Band");
            assert_eq!(track.number, Some(2));
            assert_eq!(track.duration, Some(Duration::from_secs(3)));
            assert_eq!(*url, format!("http://{address}/track/1001.wav"));

            let expected = std::fs::read(&files[1]).unwrap();
            let mut whole = Vec::new();
            ureq::get(url)
                .call()
                .unwrap()
                .body_mut()
                .as_reader()
                .read_to_end(&mut whole)
                .unwrap();
            assert_eq!(whole, expected);
            let mut part = ureq::get(url)
                .header("Range", "bytes=10-19")
                .call()
                .unwrap();
            assert_eq!(part.status(), 206);
            assert_eq!(part.body_mut().read_to_vec().unwrap(), &expected[10..20]);
            let missing = ureq::get(&format!("http://{address}/track/42.wav"))
                .config()
                .http_status_as_error(false)
                .build()
                .call()
                .unwrap();
            assert_eq!(missing.status(), 404);
            // The renderer is off, so its description is not there.
            let renderer = ureq::get(&format!("http://{address}/renderer/description.xml"))
                .config()
                .http_status_as_error(false)
                .build()
                .call()
                .unwrap();
            assert_eq!(renderer.status(), 404);
            done.store(true, Ordering::SeqCst);
        });
        assert!(commands.lock().unwrap().is_empty());
    }

    #[test]
    fn the_renderer_takes_an_address_and_reports_its_state() {
        // Both devices on, as most people use them.
        let server = Server::start(settings(true, true), || {});
        let address = running(&server);
        let base = format!("http://{address}");
        let (commands, done) = (Mutex::new(Vec::new()), AtomicBool::new(false));
        std::thread::scope(|scope| {
            scope.spawn(|| fake_player(&server, &[], &commands, &done));
            let avt = "/renderer/avt/control";
            let answer = soap(
                &base,
                avt,
                AVT,
                "GetTransportInfo",
                "<InstanceID>0</InstanceID>",
            );
            assert!(
                answer.contains("<CurrentTransportState>NO_MEDIA_PRESENT<"),
                "{answer}"
            );
            let metadata = escape(&didl(
                "<item id=\"1\"><dc:title>Sent Song</dc:title><upnp:artist>Sender</upnp:artist>\
                 <res duration=\"0:01:02.500\">http://x</res></item>",
            ));
            soap(
                &base,
                avt,
                AVT,
                "SetAVTransportURI",
                &format!(
                    "<InstanceID>0</InstanceID><CurrentURI>http://192.168.1.9/a.flac?x=1&amp;y=2</CurrentURI>\
                     <CurrentURIMetaData>{metadata}</CurrentURIMetaData>"
                ),
            );
            let answer = soap(
                &base,
                avt,
                AVT,
                "GetTransportInfo",
                "<InstanceID>0</InstanceID>",
            );
            assert!(
                answer.contains("<CurrentTransportState>STOPPED<"),
                "{answer}"
            );
            soap(
                &base,
                avt,
                AVT,
                "Play",
                "<InstanceID>0</InstanceID><Speed>1</Speed>",
            );
            server.publish(Playback {
                state: "PLAYING",
                ..Playback::default()
            });
            soap(
                &base,
                avt,
                AVT,
                "Play",
                "<InstanceID>0</InstanceID><Speed>1</Speed>",
            );
            soap(
                &base,
                avt,
                AVT,
                "Seek",
                "<InstanceID>0</InstanceID><Unit>REL_TIME</Unit><Target>0:01:05</Target>",
            );
            let refused = soap(
                &base,
                avt,
                AVT,
                "SetAVTransportURI",
                "<InstanceID>0</InstanceID><CurrentURI>file:///C:/secret.txt</CurrentURI>",
            );
            assert!(refused.contains("<errorCode>716</errorCode>"), "{refused}");
            let rcs = "/renderer/rcs/control";
            soap(
                &base,
                rcs,
                RCS,
                "SetVolume",
                "<InstanceID>0</InstanceID><Channel>Master</Channel><DesiredVolume>30</DesiredVolume>",
            );
            let refused = soap(
                &base,
                rcs,
                RCS,
                "SetVolume",
                "<InstanceID>0</InstanceID><Channel>Master</Channel><DesiredVolume>300</DesiredVolume>",
            );
            assert!(refused.contains("<errorCode>402</errorCode>"), "{refused}");
            soap(
                &base,
                rcs,
                RCS,
                "SetMute",
                "<InstanceID>0</InstanceID><Channel>Master</Channel><DesiredMute>1</DesiredMute>",
            );
            server.publish(Playback {
                state: "PLAYING",
                volume: 30,
                ..Playback::default()
            });
            let answer = soap(&base, rcs, RCS, "GetVolume", "<InstanceID>0</InstanceID>");
            assert!(answer.contains("<CurrentVolume>30<"), "{answer}");
            let answer = soap(
                &base,
                avt,
                AVT,
                "GetPositionInfo",
                "<InstanceID>0</InstanceID>",
            );
            assert!(answer.contains("a.flac?x=1&amp;y=2</TrackURI>"), "{answer}");
            // Control points send nothing to a renderer that accepts no format.
            let cms = soap(&base, "/renderer/cms/control", CMS, "GetProtocolInfo", "");
            assert!(cms.contains("<Sink>http-get:*:audio/mpeg:*,"), "{cms}");
            assert!(cms.contains("<Source></Source>"), "{cms}");
            let cms = soap(&base, "/server/cms/control", CMS, "GetProtocolInfo", "");
            assert!(cms.contains("<Source>http-get:*:audio/mpeg:*,"), "{cms}");
            assert!(cms.contains("<Sink></Sink>"), "{cms}");
            // Play after Stop starts the sent address again.
            soap(&base, avt, AVT, "Stop", "<InstanceID>0</InstanceID>");
            soap(
                &base,
                avt,
                AVT,
                "Play",
                "<InstanceID>0</InstanceID><Speed>1</Speed>",
            );
            done.store(true, Ordering::SeqCst);
        });
        assert_eq!(
            *commands.lock().unwrap(),
            [
                Command::Play(Some((
                    "http://192.168.1.9/a.flac?x=1&y=2".into(),
                    MediaTrack {
                        title: "Sent Song".into(),
                        artist: "Sender".into(),
                        album: String::new(),
                        duration: Some(Duration::from_millis(62_500)),
                        number: None,
                    }
                ))),
                Command::Play(None),
                Command::Seek(Duration::from_secs(65)),
                Command::Volume(30),
                Command::Mute(true),
                Command::Stop,
                Command::Play(Some((
                    "http://192.168.1.9/a.flac?x=1&y=2".into(),
                    MediaTrack {
                        title: "Sent Song".into(),
                        artist: "Sender".into(),
                        album: String::new(),
                        duration: Some(Duration::from_millis(62_500)),
                        number: None,
                    }
                ))),
            ]
        );
    }

    #[test]
    fn events_go_to_subscribers_when_the_state_changes() {
        let server = Server::start(settings(false, true), || {});
        let address = running(&server);
        let (sender, received) = mpsc::channel();
        let callback = crate::test_servers::serve(move |request, _| {
            let _ = sender.send(request.body.clone());
            crate::test_servers::Answer::Xml(String::new())
        });
        let subscribe = |extra: &str| {
            let mut stream = TcpStream::connect(address).unwrap();
            write!(
                stream,
                "SUBSCRIBE /renderer/rcs/event HTTP/1.1\r\nHOST: {address}\r\n{extra}\r\n"
            )
            .unwrap();
            let mut answer = String::new();
            stream.read_to_string(&mut answer).unwrap();
            answer
        };
        let refused = subscribe("CALLBACK: <http://192.168.1.50:9/events>\r\nNT: upnp:event\r\n");
        assert!(refused.starts_with("HTTP/1.1 412"), "{refused}");
        let answer = subscribe(&format!(
            "CALLBACK: <{callback}/events>\r\nNT: upnp:event\r\nTIMEOUT: Second-300\r\n"
        ));
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        assert!(answer.contains("TIMEOUT: Second-300"), "{answer}");
        let first = received.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(
            first.contains("Volume channel=&quot;Master&quot; val=&quot;0&quot;"),
            "{first}"
        );
        server.publish(Playback {
            volume: 42,
            ..Playback::default()
        });
        let second = received.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(second.contains("val=&quot;42&quot;"), "{second}");
        assert!(
            received.recv_timeout(Duration::from_millis(600)).is_err(),
            "nothing changed"
        );
    }

    #[test]
    fn searches_are_answered_for_the_devices_that_are_on() {
        let settings = settings(true, false);
        let search = |target: &str| {
            format!(
                "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\n\
                 MX: 2\r\nST: {target}\r\n\r\n"
            )
        };
        let message = search(SERVER_TYPE);
        let target = search_target(&message).unwrap();
        let answers = search_answers(&settings, target, "http://192.168.1.2:8881");
        assert_eq!(answers.len(), 1);
        assert!(answers[0].contains("LOCATION: http://192.168.1.2:8881/server/description.xml"));
        assert!(answers[0].contains(&format!(
            "USN: uuid:{}::{SERVER_TYPE}",
            settings.server_uuid
        )));
        assert_eq!(
            search_answers(&settings, RENDERER_TYPE, "http://x").len(),
            0
        );
        // Root device, UUID, device type and two services.
        assert_eq!(search_answers(&settings, "ssdp:all", "http://x").len(), 5);
        assert_eq!(search_target("NOTIFY * HTTP/1.1\r\nNT: x\r\n\r\n"), None);
        assert_eq!(
            search_target("M-SEARCH * HTTP/1.1\r\nST: ssdp:all\r\n\r\n"),
            None,
            "MAN is required"
        );
    }

    #[test]
    fn helpers() {
        assert_eq!(upnp_time(Duration::from_millis(3_723_045)), "1:02:03.045");
        assert_eq!(mime(Path::new(r"C:\a\b.FLAC")), Some("audio/flac"));
        assert!(servable(Path::new(r"C:\a\b.mp3")));
        assert!(!servable(Path::new("http://host/b.mp3")));
        assert!(!servable(Path::new(r"C:\a\album.cue\3")));
        assert!(!servable(Path::new(r"C:\a\b.txt")));
        let uuid = new_uuid();
        assert_eq!(uuid.len(), 36);
        assert_ne!(uuid, new_uuid());
        let (action, arguments) = soap_action(
            b"<?xml version=\"1.0\"?><s:Envelope xmlns:s=\"x\"><s:Body><u:Browse xmlns:u=\"y\">\
              <ObjectID>pl-2</ObjectID><Filter>*</Filter></u:Browse></s:Body></s:Envelope>",
        )
        .unwrap();
        assert_eq!(action, "Browse");
        assert_eq!(
            arguments,
            [
                ("ObjectID".to_owned(), "pl-2".to_owned()),
                ("Filter".to_owned(), "*".to_owned())
            ]
        );
    }
}
