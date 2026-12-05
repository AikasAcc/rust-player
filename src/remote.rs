//! Remote control over HTTP: a small web page and a JSON API to control
//! playback, look at the playlists and set the volume from a phone or
//! another computer.
//!
//! Off by default. When on, it listens on 127.0.0.1 only, or, if the user
//! allows it, on every interface but answers only addresses of the local
//! network. Every API call needs the access token, sent as
//! `Authorization: Bearer <token>` or as the cookie the login page sets. The
//! token lives in Windows Credential Manager.
//!
//! The server never touches the player itself: it forwards each request to
//! the UI thread and waits for the answer there.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::Duration,
};

/// Credential Manager target of the access token.
const TOKEN_TARGET: &str = "RustPlayer/RemoteControl";
const COOKIE: &str = "rp_token";
const MAX_HEAD: usize = 16 * 1024;
const MAX_BODY: usize = 4 * 1024;
const MAX_CONNECTIONS: usize = 16;
/// The most tracks one page of a playlist returns.
pub const MAX_PAGE: usize = 500;
const PAGE: &str = include_str!("remote/page.html");
const SCRIPT: &str = include_str!("remote/app.js");
const LOGIN: &str = include_str!("remote/login.html");

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    pub port: u16,
    /// Listen on every interface and answer other devices of the local
    /// network. Off: only this computer.
    pub local_network: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            port: 8880,
            local_network: false,
        }
    }
}

/// A change the player makes for a remote request.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Play,
    Pause,
    Toggle,
    Stop,
    Next,
    Previous,
    Volume(f32),
    Mute(bool),
    Seek(Duration),
    PlayTrack { list: usize, index: usize },
}

/// What a remote request wants from the player.
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    State,
    Playlists,
    Tracks {
        list: usize,
        offset: usize,
        limit: usize,
    },
    Command(Command),
}

/// The player's answer: JSON, or a message for a request it cannot do.
pub type Reply = Result<Value, String>;

pub struct Request {
    pub ask: Ask,
    reply: mpsc::Sender<Reply>,
}

impl Request {
    pub fn answer(self, reply: Reply) {
        let _ = self.reply.send(reply);
    }
}

/// Where the access token comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TokenSource {
    /// The saved token, or a new one that is then saved.
    Stored,
    /// A new token that replaces the saved one.
    Renew,
    #[cfg(test)]
    Fixed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Starting,
    Running {
        address: SocketAddr,
        /// The address other devices use, when the local network is allowed.
        network_address: Option<SocketAddr>,
        token: String,
        /// Why the token could not be saved; it then lasts this session only.
        unsaved: Option<String>,
    },
    Failed(String),
}

pub struct Server {
    pub settings: Settings,
    requests: mpsc::Receiver<Request>,
    status: Arc<Mutex<Status>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    /// Starts the server on a worker thread, which reads the token and opens
    /// the port. `wake` is called after each request is queued for the UI.
    pub fn start(
        settings: Settings,
        token: TokenSource,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let (sender, requests) = mpsc::channel();
        let status = Arc::new(Mutex::new(Status::Starting));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (settings, status, stop) = (settings.clone(), status.clone(), stop.clone());
            let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
            std::thread::Builder::new()
                .name("remote control".into())
                .spawn(move || {
                    let started = token_for(token).and_then(|(token, unsaved)| {
                        listen(&settings).map(|listener| (listener, token, unsaved))
                    });
                    let (listener, token, unsaved) = match started {
                        Ok(started) => started,
                        Err(error) => {
                            *status.lock().unwrap() = Status::Failed(error);
                            wake();
                            return;
                        }
                    };
                    let Ok(address) = listener.local_addr() else {
                        return;
                    };
                    *status.lock().unwrap() = Status::Running {
                        address,
                        network_address: settings
                            .local_network
                            .then(|| network_ip().map(|ip| SocketAddr::new(ip, address.port())))
                            .flatten(),
                        token: token.clone(),
                        unsaved,
                    };
                    wake();
                    serve(
                        listener,
                        Shared {
                            token,
                            local_network: settings.local_network,
                            sender,
                            wake,
                            active: Arc::new(AtomicUsize::new(0)),
                        },
                        &stop,
                    );
                })
                .ok()
        };
        Self {
            settings,
            requests,
            status,
            stop,
            thread,
        }
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    /// Requests waiting for the player, oldest first.
    pub fn requests(&self) -> impl Iterator<Item = Request> + '_ {
        self.requests.try_iter()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Status::Running { address, .. } = self.status() {
            // Wakes the blocking accept so the thread sees the stop flag.
            let local = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), address.port());
            let _ = TcpStream::connect_timeout(&local, Duration::from_millis(500));
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn token_for(source: TokenSource) -> Result<(String, Option<String>), String> {
    let stored = match &source {
        TokenSource::Stored => crate::credentials::read(TOKEN_TARGET)?,
        TokenSource::Renew => None,
        #[cfg(test)]
        TokenSource::Fixed(token) => return Ok((token.clone(), None)),
    };
    if let Some(token) = stored.filter(|token| token.len() >= 16) {
        return Ok((token, None));
    }
    let token = new_token();
    let unsaved = crate::credentials::write(TOKEN_TARGET, &token).err();
    Ok((token, unsaved))
}

/// 20 random characters from a set without look-alikes, easy to type on a
/// phone: about 100 bits.
fn new_token() -> String {
    use rand::Rng;
    const ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut random = rand::rng();
    (0..20)
        .map(|_| ALPHABET[random.random_range(0..ALPHABET.len())] as char)
        .collect()
}

fn listen(settings: &Settings) -> Result<TcpListener, String> {
    let ip = if settings.local_network {
        Ipv4Addr::UNSPECIFIED
    } else {
        Ipv4Addr::LOCALHOST
    };
    TcpListener::bind((ip, settings.port))
        .map_err(|error| format!("Could not open port {}: {error}", settings.port))
}

/// This computer's address in the local network. Connecting a UDP socket
/// sends nothing; it only picks the interface a packet would leave from.
fn network_ip() -> Option<IpAddr> {
    let socket = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    let ip = socket.local_addr().ok()?.ip();
    (!ip.is_unspecified() && !ip.is_loopback()).then_some(ip)
}

/// Whether a request from `ip` is answered.
pub fn allowed(ip: IpAddr, local_network: bool) -> bool {
    let ip = match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
        ip => ip,
    };
    if ip.is_loopback() {
        return true;
    }
    if !local_network {
        return false;
    }
    match ip {
        IpAddr::V4(v4) => v4.is_private() || v4.is_link_local(),
        // Unique local (fc00::/7) and link-local (fe80::/10) addresses.
        IpAddr::V6(v6) => {
            let first = v6.segments()[0];
            first & 0xfe00 == 0xfc00 || first & 0xffc0 == 0xfe80
        }
    }
}

struct Shared {
    token: String,
    local_network: bool,
    sender: mpsc::Sender<Request>,
    wake: Arc<dyn Fn() + Send + Sync>,
    active: Arc<AtomicUsize>,
}

/// Counts an open connection until it is dropped.
struct Active(Arc<AtomicUsize>);

impl Drop for Active {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn serve(listener: TcpListener, shared: Shared, stop: &AtomicBool) {
    let shared = Arc::new(shared);
    for stream in listener.incoming() {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        let Ok(stream) = stream else {
            continue;
        };
        let allowed = stream
            .peer_addr()
            .is_ok_and(|peer| allowed(peer.ip(), shared.local_network));
        if !allowed || shared.active.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
            if allowed {
                shared.active.fetch_sub(1, Ordering::SeqCst);
            }
            let _ = stream.shutdown(Shutdown::Both);
            continue;
        }
        let active = Active(shared.active.clone());
        let shared = shared.clone();
        let _ = std::thread::Builder::new()
            .name("remote request".into())
            .spawn(move || {
                let _active = active;
                connection(stream, &shared);
            });
    }
}

struct HttpRequest {
    method: String,
    path: String,
    query: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl HttpRequest {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    fn cookie(&self, name: &str) -> Option<&str> {
        self.header("cookie")?.split(';').find_map(|pair| {
            let (key, value) = pair.trim().split_once('=')?;
            (key == name).then_some(value)
        })
    }

    fn query(&self, name: &str) -> Option<String> {
        url::form_urlencoded::parse(self.query.as_bytes())
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    }
}

fn read_request(stream: &mut TcpStream) -> Option<HttpRequest> {
    let mut data = Vec::new();
    let mut buffer = [0; 2048];
    let head_end = loop {
        if let Some(end) = data.windows(4).position(|window| window == b"\r\n\r\n") {
            break end;
        }
        if data.len() > MAX_HEAD {
            return None;
        }
        let read = stream.read(&mut buffer).ok()?;
        if read == 0 {
            return None;
        }
        data.extend_from_slice(&buffer[..read]);
    };
    let head = std::str::from_utf8(&data[..head_end]).ok()?;
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, target) = (first.next()?.to_owned(), first.next()?);
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| {
            let (key, value) = line.split_once(':')?;
            Some((key.trim().to_owned(), value.trim().to_owned()))
        })
        .collect();
    let length: usize = headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
        .map_or(Some(0), |(_, value)| value.parse().ok())?;
    if length > MAX_BODY {
        return None;
    }
    let mut body = data[head_end + 4..].to_vec();
    while body.len() < length {
        let read = stream.read(&mut buffer).ok()?;
        if read == 0 {
            return None;
        }
        body.extend_from_slice(&buffer[..read]);
    }
    body.truncate(length);
    Some(HttpRequest {
        method,
        path: path.to_owned(),
        query: query.to_owned(),
        headers,
        body,
    })
}

struct Response {
    status: u16,
    content_type: &'static str,
    headers: Vec<String>,
    body: Vec<u8>,
}

impl Response {
    fn new(status: u16, content_type: &'static str, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            content_type,
            headers: Vec::new(),
            body: body.into(),
        }
    }

    fn json(status: u16, value: &Value) -> Self {
        Self::new(status, "application/json", value.to_string())
    }

    fn error(status: u16, message: &str) -> Self {
        Self::json(status, &json!({ "error": message }))
    }

    fn redirect(cookie: String) -> Self {
        let mut response = Self::new(303, "text/plain", "");
        response.headers.push("Location: /".into());
        response.headers.push(format!("Set-Cookie: {cookie}"));
        response
    }
}

fn write_response(stream: &mut TcpStream, response: &Response) {
    let reason = match response.status {
        200 => "OK",
        303 => "See Other",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "Service Unavailable",
    };
    let mut head = format!(
        "HTTP/1.1 {} {reason}\r\nContent-Type: {}\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n\
         X-Frame-Options: DENY\r\nReferrer-Policy: no-referrer\r\n\
         Content-Security-Policy: default-src 'self'; style-src 'self' 'unsafe-inline'; \
         frame-ancestors 'none'\r\nConnection: close\r\n",
        response.status,
        response.content_type,
        response.body.len()
    );
    for header in &response.headers {
        head.push_str(header);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(&response.body);
    let _ = stream.flush();
}

fn connection(mut stream: TcpStream, shared: &Shared) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let response = match read_request(&mut stream) {
        Some(request) => route(&request, shared),
        None => Response::error(400, "Bad request"),
    };
    write_response(&mut stream, &response);
    let _ = stream.shutdown(Shutdown::Both);
}

/// Compares in time that does not depend on where the texts differ.
fn same_token(given: &str, token: &str) -> bool {
    given.len() == token.len()
        && given
            .bytes()
            .zip(token.bytes())
            .fold(0, |difference, (a, b)| difference | (a ^ b))
            == 0
}

fn authorized(request: &HttpRequest, token: &str) -> bool {
    let bearer = request
        .header("authorization")
        .and_then(|value| value.strip_prefix("Bearer "));
    bearer
        .or_else(|| request.cookie(COOKIE))
        .is_some_and(|given| same_token(given.trim(), token))
}

/// A browser page of another site must not post to the player: when the
/// browser names the origin, it has to be the player's own.
fn same_origin(request: &HttpRequest) -> bool {
    let Some(origin) = request.header("origin") else {
        return true;
    };
    let host = request.header("host").unwrap_or_default();
    origin
        .strip_prefix("http://")
        .is_some_and(|origin_host| origin_host.eq_ignore_ascii_case(host))
}

fn route(request: &HttpRequest, shared: &Shared) -> Response {
    let (method, path) = (request.method.as_str(), request.path.as_str());
    if method == "POST" && !same_origin(request) {
        return Response::error(403, "Request from another site");
    }
    match (method, path) {
        ("GET", "/app.js") => return Response::new(200, "text/javascript", SCRIPT),
        ("GET", "/") => {
            return if authorized(request, &shared.token) {
                Response::new(200, "text/html; charset=utf-8", PAGE)
            } else {
                login_page(401, "")
            };
        }
        ("POST", "/login") => {
            let given = url::form_urlencoded::parse(&request.body)
                .find(|(key, _)| key == "token")
                .map(|(_, value)| value.into_owned())
                .unwrap_or_default();
            if same_token(given.trim(), &shared.token) {
                return Response::redirect(format!(
                    "{COOKIE}={}; Path=/; HttpOnly; SameSite=Strict; Max-Age=31536000",
                    shared.token
                ));
            }
            // Slows down guessing; the connection limit caps how many wait.
            std::thread::sleep(Duration::from_millis(500));
            return login_page(401, "Wrong token.");
        }
        ("POST", "/logout") => {
            return Response::redirect(format!("{COOKIE}=; Path=/; Max-Age=0"));
        }
        _ => {}
    }
    let Some(api) = path.strip_prefix("/api/") else {
        return Response::error(404, "Not found");
    };
    if !authorized(request, &shared.token) {
        std::thread::sleep(Duration::from_millis(500));
        return Response::error(401, "Access token missing or wrong");
    }
    let ask = match api_ask(method, api, request) {
        Ok(ask) => ask,
        Err(response) => return response,
    };
    let (reply, answer) = mpsc::channel();
    if shared.sender.send(Request { ask, reply }).is_err() {
        return Response::error(503, "Player is closing");
    }
    (shared.wake)();
    match answer.recv_timeout(Duration::from_secs(5)) {
        Ok(Ok(value)) => Response::json(200, &value),
        Ok(Err(message)) => Response::error(400, &message),
        Err(_) => Response::error(503, "Player did not answer"),
    }
}

fn login_page(status: u16, message: &str) -> Response {
    let message = message.replace('&', "&amp;").replace('<', "&lt;");
    Response::new(
        status,
        "text/html; charset=utf-8",
        LOGIN.replace("{{message}}", &message),
    )
}

fn api_ask(method: &str, api: &str, request: &HttpRequest) -> Result<Ask, Response> {
    let body: Value = if request.body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&request.body)
            .map_err(|_| Response::error(400, "Body is not JSON"))?
    };
    let parts: Vec<&str> = api.split('/').collect();
    let number = |text: &str| -> Result<usize, Response> {
        text.parse().map_err(|_| Response::error(404, "Not found"))
    };
    let ask = match (method, parts.as_slice()) {
        ("GET", ["state"]) => Ask::State,
        ("GET", ["playlists"]) => Ask::Playlists,
        ("GET", ["playlists", list, "tracks"]) => Ask::Tracks {
            list: number(list)?,
            offset: request
                .query("offset")
                .and_then(|offset| offset.parse().ok())
                .unwrap_or(0),
            limit: request
                .query("limit")
                .and_then(|limit| limit.parse().ok())
                .unwrap_or(100)
                .min(MAX_PAGE),
        },
        ("POST", ["playlists", list, "tracks", index, "play"]) => {
            Ask::Command(Command::PlayTrack {
                list: number(list)?,
                index: number(index)?,
            })
        }
        ("POST", ["play"]) => Ask::Command(Command::Play),
        ("POST", ["pause"]) => Ask::Command(Command::Pause),
        ("POST", ["toggle"]) => Ask::Command(Command::Toggle),
        ("POST", ["stop"]) => Ask::Command(Command::Stop),
        ("POST", ["next"]) => Ask::Command(Command::Next),
        ("POST", ["previous"]) => Ask::Command(Command::Previous),
        ("POST", ["volume"]) => {
            if let Some(muted) = body["muted"].as_bool() {
                Ask::Command(Command::Mute(muted))
            } else {
                let volume = body["volume"]
                    .as_f64()
                    .filter(|volume| volume.is_finite())
                    .ok_or_else(|| Response::error(400, "Expected {\"volume\": 0.0-1.0}"))?;
                Ask::Command(Command::Volume(volume.clamp(0.0, 1.0) as f32))
            }
        }
        ("POST", ["seek"]) => {
            let seconds = body["position"]
                .as_f64()
                .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
                .ok_or_else(|| Response::error(400, "Expected {\"position\": seconds}"))?;
            Ask::Command(Command::Seek(Duration::from_secs_f64(seconds.min(1e9))))
        }
        (
            _,
            [
                "state" | "playlists" | "play" | "pause" | "toggle" | "stop" | "next" | "previous"
                | "volume" | "seek",
            ],
        ) => {
            return Err(Response::error(405, "Method not allowed"));
        }
        _ => return Err(Response::error(404, "Not found")),
    };
    Ok(ask)
}

impl crate::Player {
    /// Starts, restarts or stops the server to match Settings, then answers
    /// the requests that came in since the last frame.
    pub(crate) fn sync_remote(&mut self, ctx: &eframe::egui::Context) {
        let wanted = self
            .library
            .remote
            .enabled
            .then(|| self.library.remote.clone());
        let running = self.remote.as_ref().map(|server| &server.settings);
        // While the port field is dragged, wait for the final number.
        if wanted.as_ref() != running && ctx.dragged_id().is_none() {
            // The old server goes first so its port is free again.
            self.remote = None;
            if let Some(settings) = wanted {
                let source = if std::mem::take(&mut self.remote_renew_token) {
                    TokenSource::Renew
                } else {
                    TokenSource::Stored
                };
                let wake = ctx.clone();
                self.remote = Some(Server::start(settings, source, move || {
                    wake.request_repaint()
                }));
            }
        }
        let Some(server) = &self.remote else {
            return;
        };
        let requests: Vec<Request> = server.requests().collect();
        for request in requests {
            let reply = self.remote_reply(&request.ask, ctx);
            request.answer(reply);
        }
    }

    fn remote_reply(&mut self, ask: &Ask, ctx: &eframe::egui::Context) -> Reply {
        match ask {
            Ask::State => Ok(self.remote_state()),
            Ask::Playlists => Ok(Value::Array(
                self.library
                    .playlists
                    .iter()
                    .enumerate()
                    .map(|(index, list)| {
                        json!({ "index": index, "name": list.name, "tracks": list.tracks.len() })
                    })
                    .collect(),
            )),
            Ask::Tracks {
                list,
                offset,
                limit,
            } => {
                let playlist = self
                    .library
                    .playlists
                    .get(*list)
                    .ok_or("No such playlist")?;
                let view = self.views.get(list);
                let tracks: Vec<Value> = playlist
                    .tracks
                    .iter()
                    .enumerate()
                    .skip(*offset)
                    .take(*limit)
                    .map(|(index, path)| {
                        let info = view.and_then(|view| view.tracks.get(index));
                        let title = info
                            .map(|info| info.title.as_str())
                            .filter(|title| !title.trim().is_empty())
                            .map_or_else(|| crate::library::file_title(path), str::to_owned);
                        json!({
                            "index": index,
                            "title": title,
                            "artist": info.map_or("", |info| info.artist.as_str()),
                            "album": info.map_or("", |info| info.album.as_str()),
                            "length": info.and_then(|info| info.duration).map(|length| length.as_secs_f64()),
                        })
                    })
                    .collect();
                Ok(json!({ "total": playlist.tracks.len(), "tracks": tracks }))
            }
            Ask::Command(command) => {
                self.remote_command(command.clone(), ctx)?;
                ctx.request_repaint();
                Ok(json!({ "ok": true }))
            }
        }
    }

    fn remote_state(&self) -> Value {
        let now = self.script_now();
        let location = self
            .playing
            .as_ref()
            .and_then(|playing| self.library.locate(playing.id));
        let [title, artist, album] = &now.media;
        json!({
            "state": now.state,
            "position": now.position.as_secs_f64(),
            "length": now.length.map(|length| length.as_secs_f64()),
            "title": title,
            "artist": artist,
            "album": album,
            "volume": self.library.volume,
            "muted": self.library.muted,
            "shuffle": self.library.shuffle,
            "playlist": location.map(|(list, _)| list),
            "index": location.map(|(_, index)| index),
        })
    }

    fn remote_command(
        &mut self,
        command: Command,
        ctx: &eframe::egui::Context,
    ) -> Result<(), String> {
        use crate::taskbar::Command as Transport;
        match command {
            Command::Play => self.run_transport_command(Transport::Play, ctx),
            Command::Pause => self.run_transport_command(Transport::Pause, ctx),
            Command::Toggle => self.run_transport_command(Transport::PlayPause, ctx),
            Command::Next => self.run_transport_command(Transport::Next, ctx),
            Command::Previous => self.run_transport_command(Transport::Previous, ctx),
            Command::Stop => self.stop(),
            Command::Volume(volume) => {
                self.library.volume = volume;
                if volume > 0.0 {
                    self.library.muted = false;
                }
                self.volume_adjusted();
            }
            Command::Mute(muted) => {
                if self.library.muted != muted {
                    self.toggle_mute();
                }
            }
            Command::Seek(position) => {
                if !self.seek(position, ctx) {
                    return Err("Nothing is playing, or the track cannot seek".into());
                }
            }
            Command::PlayTrack { list, index } => {
                let id = self
                    .library
                    .track_id((list, index))
                    .ok_or("No such track")?;
                self.start(id, ctx);
            }
        }
        Ok(())
    }

    /// The Remote control part of Settings → Integrations. Returns whether
    /// a saved setting changed.
    pub(crate) fn remote_settings(&mut self, ui: &mut eframe::egui::Ui) -> bool {
        let mut changed = false;
        ui.heading("Remote control");
        ui.weak(
            "Control playback from a web browser on this computer or, if allowed, \
             from a phone in the same network.",
        );
        let settings = &mut self.library.remote;
        changed |= ui
            .checkbox(&mut settings.enabled, "Allow remote control over HTTP")
            .changed();
        ui.add_enabled_ui(settings.enabled, |ui| {
            ui.horizontal(|ui| {
                ui.label("Port");
                changed |= ui
                    .add(eframe::egui::DragValue::new(&mut settings.port).range(1024..=65535))
                    .changed();
            });
            changed |= ui
                .checkbox(
                    &mut settings.local_network,
                    "Allow other devices in the local network",
                )
                .on_hover_text(
                    "Listens on all network adapters but answers only private \
                     (home network) addresses. Windows may ask whether Rust Player \
                     may pass the firewall.",
                )
                .changed();
        });
        if !self.library.remote.enabled {
            return changed;
        }
        match self.remote.as_ref().map(Server::status) {
            None | Some(Status::Starting) => {
                ui.weak("Starting…");
            }
            Some(Status::Failed(error)) => {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            Some(Status::Running {
                address,
                network_address,
                token,
                unsaved,
            }) => {
                let shown = network_address.unwrap_or(SocketAddr::new(
                    IpAddr::V4(Ipv4Addr::LOCALHOST),
                    address.port(),
                ));
                let url = format!("http://{shown}/");
                ui.horizontal_wrapped(|ui| {
                    ui.label("Address:");
                    ui.hyperlink(url);
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label("Access token:");
                    ui.monospace(&token);
                    if ui.button("Copy").clicked() {
                        ui.ctx().copy_text(token.clone());
                    }
                    if ui
                        .button("New token")
                        .on_hover_text("Browsers that used the old token must log in again.")
                        .clicked()
                    {
                        self.remote_renew_token = true;
                        self.remote = None;
                    }
                });
                if let Some(why) = unsaved {
                    ui.weak(format!("{why} This token lasts until Rust Player closes."));
                }
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn http(address: SocketAddr, request: &str) -> (u16, String, String) {
        let local = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), address.port());
        let mut stream = TcpStream::connect(local).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut text = String::new();
        stream.read_to_string(&mut text).unwrap();
        let (head, body) = text.split_once("\r\n\r\n").unwrap();
        let status = head[9..12].parse().unwrap();
        (status, head.to_owned(), body.to_owned())
    }

    fn running(server: &Server) -> (SocketAddr, String) {
        for _ in 0..200 {
            match server.status() {
                Status::Running { address, token, .. } => return (address, token),
                Status::Failed(error) => panic!("{error}"),
                Status::Starting => std::thread::sleep(Duration::from_millis(10)),
            }
        }
        panic!("server did not start");
    }

    /// A server whose requests a helper thread answers like the player.
    fn test_server() -> (Server, SocketAddr, String, Arc<Mutex<Vec<Ask>>>) {
        let server = Server::start(
            Settings {
                enabled: true,
                port: 0,
                local_network: false,
            },
            TokenSource::Fixed("abcdefghjkmnpqrstuvw".into()),
            || {},
        );
        let (address, token) = running(&server);
        let seen = Arc::new(Mutex::new(Vec::new()));
        (server, address, token, seen)
    }

    fn answer_requests(server: &Server, seen: &Mutex<Vec<Ask>>) {
        for request in server.requests() {
            seen.lock().unwrap().push(request.ask.clone());
            let reply = match &request.ask {
                Ask::State => Ok(json!({ "state": "playing" })),
                Ask::Tracks { list: 9, .. } => Err("No such playlist".into()),
                _ => Ok(json!({ "ok": true })),
            };
            request.answer(reply);
        }
    }

    fn call(
        server: &Server,
        seen: &Mutex<Vec<Ask>>,
        address: SocketAddr,
        request: String,
    ) -> (u16, String, String) {
        std::thread::scope(|scope| {
            let client = scope.spawn(move || http(address, &request));
            while !client.is_finished() {
                answer_requests(server, seen);
                std::thread::sleep(Duration::from_millis(2));
            }
            client.join().unwrap()
        })
    }

    #[test]
    fn answers_only_with_the_token() {
        let (server, address, token, seen) = test_server();
        let (status, _, _) = call(
            &server,
            &seen,
            address,
            "GET /api/state HTTP/1.1\r\nHost: x\r\n\r\n".into(),
        );
        assert_eq!(status, 401);
        let (status, _, _) = call(
            &server,
            &seen,
            address,
            "GET /api/state HTTP/1.1\r\nAuthorization: Bearer wrongwrongwrongwrong1\r\n\r\n".into(),
        );
        assert_eq!(status, 401);
        assert!(seen.lock().unwrap().is_empty());
        let (status, _, body) = call(
            &server,
            &seen,
            address,
            format!("GET /api/state HTTP/1.1\r\nAuthorization: Bearer {token}\r\n\r\n"),
        );
        assert_eq!(status, 200);
        assert_eq!(body, r#"{"state":"playing"}"#);
        assert_eq!(*seen.lock().unwrap(), [Ask::State]);
    }

    #[test]
    fn login_sets_a_cookie_that_opens_the_page() {
        let (server, address, token, seen) = test_server();
        let (status, _, body) = call(&server, &seen, address, "GET / HTTP/1.1\r\n\r\n".into());
        assert_eq!(status, 401);
        assert!(body.contains("name=\"token\""), "{body}");
        let form = format!("token={token}");
        let (status, head, _) = call(
            &server,
            &seen,
            address,
            format!(
                "POST /login HTTP/1.1\r\nContent-Length: {}\r\n\r\n{form}",
                form.len()
            ),
        );
        assert_eq!(status, 303);
        assert!(head.contains("HttpOnly; SameSite=Strict"), "{head}");
        let (status, _, body) = call(
            &server,
            &seen,
            address,
            format!("GET / HTTP/1.1\r\nCookie: a=b; {COOKIE}={token}\r\n\r\n"),
        );
        assert_eq!(status, 200);
        assert!(body.contains("app.js"));
    }

    #[test]
    fn commands_reach_the_player() {
        let (server, address, token, seen) = test_server();
        let post = |path: &str, body: &str| {
            format!(
                "POST {path} HTTP/1.1\r\nAuthorization: Bearer {token}\r\n\
                 Content-Length: {}\r\n\r\n{body}",
                body.len()
            )
        };
        for (path, body) in [
            ("/api/toggle", ""),
            ("/api/volume", r#"{"volume": 1.5}"#),
            ("/api/volume", r#"{"muted": true}"#),
            ("/api/seek", r#"{"position": 61.5}"#),
            ("/api/playlists/2/tracks/7/play", ""),
        ] {
            let (status, _, _) = call(&server, &seen, address, post(path, body));
            assert_eq!(status, 200, "{path}");
        }
        let (status, _, _) = call(&server, &seen, address, post("/api/seek", "{}"));
        assert_eq!(status, 400);
        let (status, _, body) = call(
            &server,
            &seen,
            address,
            format!(
                "GET /api/playlists/9/tracks?offset=5&limit=9999 HTTP/1.1\r\n\
                 Authorization: Bearer {token}\r\n\r\n"
            ),
        );
        assert_eq!(status, 400);
        assert!(body.contains("No such playlist"));
        assert_eq!(
            *seen.lock().unwrap(),
            [
                Ask::Command(Command::Toggle),
                Ask::Command(Command::Volume(1.0)),
                Ask::Command(Command::Mute(true)),
                Ask::Command(Command::Seek(Duration::from_millis(61_500))),
                Ask::Command(Command::PlayTrack { list: 2, index: 7 }),
                Ask::Tracks {
                    list: 9,
                    offset: 5,
                    limit: MAX_PAGE
                },
            ]
        );
    }

    #[test]
    fn refuses_posts_from_other_sites_and_wrong_methods() {
        let (server, address, token, seen) = test_server();
        let (status, _, _) = call(
            &server,
            &seen,
            address,
            format!(
                "POST /api/next HTTP/1.1\r\nHost: 127.0.0.1:1\r\nOrigin: http://evil.example\r\n\
                 Authorization: Bearer {token}\r\n\r\n"
            ),
        );
        assert_eq!(status, 403);
        let (status, _, _) = call(
            &server,
            &seen,
            address,
            format!(
                "POST /api/next HTTP/1.1\r\nHost: 127.0.0.1:1\r\nOrigin: http://127.0.0.1:1\r\n\
                 Authorization: Bearer {token}\r\n\r\n"
            ),
        );
        assert_eq!(status, 200);
        let (status, _, _) = call(
            &server,
            &seen,
            address,
            format!("GET /api/next HTTP/1.1\r\nAuthorization: Bearer {token}\r\n\r\n"),
        );
        assert_eq!(status, 405);
        let (status, _, _) = call(
            &server,
            &seen,
            address,
            "POST /login HTTP/1.1\r\nContent-Length: 99999\r\n\r\n".into(),
        );
        assert_eq!(status, 400);
        assert_eq!(*seen.lock().unwrap(), [Ask::Command(Command::Next)]);
    }

    #[test]
    fn stopping_frees_the_port() {
        let (server, address, ..) = test_server();
        drop(server);
        TcpListener::bind((Ipv4Addr::LOCALHOST, address.port())).unwrap();
    }

    #[test]
    fn only_local_addresses_are_answered() {
        let ip = |text: &str| text.parse::<IpAddr>().unwrap();
        assert!(allowed(ip("127.0.0.1"), false));
        assert!(allowed(ip("::1"), false));
        assert!(!allowed(ip("192.168.1.20"), false));
        for local in [
            "192.168.1.20",
            "10.0.0.5",
            "172.16.3.4",
            "169.254.1.1",
            "fd12::1",
            "fe80::1",
            "::ffff:192.168.0.2",
        ] {
            assert!(allowed(ip(local), true), "{local}");
        }
        for public in ["8.8.8.8", "172.32.0.1", "2001:db8::1", "::ffff:8.8.8.8"] {
            assert!(!allowed(ip(public), true), "{public}");
        }
    }

    #[test]
    fn tokens_are_long_and_random() {
        let (a, b) = (new_token(), new_token());
        assert_eq!(a.len(), 20);
        assert_ne!(a, b);
        assert!(same_token(&a, &a.clone()));
        assert!(!same_token(&a, &b));
        assert!(!same_token(&a, &a[..19]));
    }
}
