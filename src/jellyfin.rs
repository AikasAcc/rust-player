//! Jellyfin direct play. Keep account credentials out of stream URLs and playlist exports.
use crate::{credentials, stream};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    sync::{Mutex, mpsc},
    time::Duration,
};
use url::Url;

const KEY: &str = "RustPlayer/Jellyfin/v1";
const PREFIX: &str = "https://jellyfin.invalid/";
const PAGE: usize = 80;
static ACTIVE: Mutex<Option<Session>> = Mutex::new(None);

#[derive(Clone, Serialize, Deserialize)]
struct Session {
    base: String,
    user: String,
    server: String,
    token: String,
    device: String,
    name: String,
}

fn session() -> Option<Session> {
    let mut guard = ACTIVE.lock().ok()?;
    if guard.is_none() {
        let data = credentials::read(KEY).ok()??;
        *guard = serde_json::from_str(&data).ok();
    }
    guard.clone()
}

fn base_url(input: &str) -> Result<String, String> {
    let fail =
        "Enter the server root, e.g. http://100.64.0.10:8096 or https://music.example.ts.net";
    let url = Url::parse(input.trim()).map_err(|_| fail)?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(fail.into());
    }
    Ok(url
        .as_str()
        .trim_end_matches('/')
        .trim_end_matches("/web/index.html")
        .trim_end_matches("/web")
        .to_string())
}

fn valid(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

fn agent() -> ureq::Agent {
    media_server_agent(false)
}

pub(crate) fn stream_agent() -> ureq::Agent {
    media_server_agent(true)
}

fn media_server_agent(streaming: bool) -> ureq::Agent {
    // A decoder reads at playback speed. Only metadata has a total body
    // budget; an audio connection may stay open for the entire track.
    let timeout = Duration::from_secs(30);
    ureq::Agent::config_builder()
        .max_redirects(0)
        .proxy(None)
        .timeout_connect(Some(Duration::from_secs(8)))
        .timeout_recv_response(Some(Duration::from_secs(20)))
        .timeout_recv_body((!streaming).then_some(timeout))
        .timeout_per_read(Some(timeout))
        .tls_config(crate::artwork::https_agent().config().tls_config().clone())
        .build()
        .new_agent()
}
fn problem(e: ureq::Error) -> String {
    match e {
        ureq::Error::StatusCode(401 | 403) => {
            "Jellyfin denied access. Check your login and playback permissions.".into()
        }
        ureq::Error::StatusCode(code) => {
            format!("Jellyfin returned HTTP {code}. Check the server address and base path.")
        }
        _ => {
            "Cannot reach Jellyfin. Check Tailscale, the server address, port and TLS certificate."
                .into()
        }
    }
}
fn parse<T: serde::de::DeserializeOwned>(
    mut response: ureq::http::Response<ureq::Body>,
) -> Result<T, String> {
    if !response.status().is_success() {
        return Err("Use the final Jellyfin address without redirects.".into());
    }
    response
        .body_mut()
        .with_config()
        .limit(8 * 1024 * 1024)
        .read_json()
        .map_err(|_| {
            "Unexpected response. Enter the Jellyfin server root, not its web interface.".into()
        })
}
fn auth(device: &str, token: &str) -> String {
    let mut value = format!(
        r#"MediaBrowser Client="Rust Player", Device="Desktop", DeviceId="{device}", Version="{}""#,
        env!("CARGO_PKG_VERSION")
    );
    if !token.is_empty() {
        value.push_str(&format!(r#", Token="{token}""#));
    }
    value
}
fn login(base: String, name: String, password: String) -> Result<Session, String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Reply {
        access_token: String,
        server_id: String,
        user: User,
    }
    #[derive(Deserialize)]
    struct User {
        #[serde(rename = "Id")]
        id: String,
    }
    let device = format!("rustplayer-{:032x}", rand::random::<u128>());
    let reply: Reply = parse(
        agent()
            .post(format!("{base}/Users/AuthenticateByName"))
            .header("Authorization", auth(&device, ""))
            .send_json(serde_json::json!({"Username":name,"Pw":password}))
            .map_err(problem)?,
    )?;
    if ![&reply.access_token, &reply.server_id, &reply.user.id]
        .into_iter()
        .all(|x| valid(x))
    {
        return Err("Invalid Jellyfin login response.".into());
    }
    Ok(Session {
        base,
        name,
        token: reply.access_token,
        server: reply.server_id,
        user: reply.user.id,
        device,
    })
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct Item {
    id: String,
    name: String,
    artists: Option<Vec<String>>,
    album_artist: Option<String>,
    album_id: Option<String>,
    album: Option<String>,
    container: Option<String>,
    run_time_ticks: Option<u64>,
    index_number: Option<u32>,
    #[serde(rename = "Type")]
    kind: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Page {
    items: Vec<Item>,
    total_record_count: usize,
}

#[derive(Clone, Default)]
struct Query {
    kind: Kind,
    search: String,
    offset: usize,
    parent: Option<(String, String)>,
}
#[derive(Clone, Copy, PartialEq, Default)]
enum Kind {
    #[default]
    Songs,
    Albums,
    Playlists,
}

impl Session {
    fn prefix(&self) -> String {
        format!("{PREFIX}{}/{}/", self.server, self.user)
    }
    fn item_id<'a>(&self, path: &'a str) -> Option<&'a str> {
        path.strip_prefix(&self.prefix())
            .and_then(|v| v.split_once('.'))
            .map(|(id, _)| id)
            .filter(|id| valid(id))
    }
    fn audio(&self, path: &str) -> Result<(String, String), String> {
        let id = self
            .item_id(path)
            .ok_or("Connect the matching Jellyfin account under Add → Media servers → Jellyfin.")?;
        Ok((
            format!("{}/Audio/{id}/stream?Static=true", self.base),
            auth(&self.device, &self.token),
        ))
    }
    fn list(&self, q: &Query) -> Result<Page, String> {
        self.fetch_page(q, PAGE)
    }
    fn fetch_page(&self, q: &Query, limit: usize) -> Result<Page, String> {
        let playlist = q.kind == Kind::Playlists && q.parent.is_some();
        let endpoint = match &q.parent {
            Some((id, _)) if !valid(id) => return Err("Invalid Jellyfin item ID.".into()),
            Some((id, _)) if playlist => format!("Playlists/{id}/Items"),
            _ => "Items".into(),
        };
        let mut url =
            Url::parse(&format!("{}/{endpoint}", self.base)).map_err(|_| "Invalid server URL")?;
        {
            let mut params = url.query_pairs_mut();
            params
                .append_pair("UserId", &self.user)
                .append_pair("StartIndex", &q.offset.to_string())
                .append_pair("Limit", &limit.to_string())
                .append_pair("EnableImages", "false");
            if !playlist {
                let kind = match q.kind {
                    Kind::Albums if q.parent.is_none() => "MusicAlbum",
                    Kind::Playlists => "Playlist",
                    _ => "Audio",
                };
                params
                    .append_pair("Recursive", "true")
                    .append_pair("IncludeItemTypes", kind);
                if let Some((id, _)) = &q.parent {
                    params
                        .append_pair("ParentId", id)
                        .append_pair("SortBy", "ParentIndexNumber,IndexNumber,SortName");
                } else {
                    params.append_pair("SortBy", "SortName");
                    if !q.search.trim().is_empty() {
                        params.append_pair("SearchTerm", q.search.trim());
                    }
                }
            }
        }
        parse(
            agent()
                .get(url.as_str())
                .header("Authorization", auth(&self.device, &self.token))
                .call()
                .map_err(problem)?,
        )
    }
    fn entry(&self, item: &Item) -> Option<PathBuf> {
        if item.kind != "Audio" || !valid(&item.id) {
            return None;
        }
        let ext = item
            .container
            .as_deref()
            .and_then(|v| v.split(',').next())
            .filter(|v| valid(v))
            .unwrap_or("audio");
        let path = format!("{}{}.{ext}", self.prefix(), item.id);
        let mut entry = stream::media_entry(
            &path,
            &stream::MediaTrack {
                title: item.name.clone(),
                artist: item.artist(),
                album: item.album.clone().unwrap_or_default(),
                duration: item.run_time_ticks.map(|t| Duration::from_micros(t / 10)),
                number: item.index_number,
            },
        );
        if let Some(id) = item.album_id.as_deref().filter(|v| valid(v)) {
            entry.as_mut_os_string().push(format!("|{id}"));
        }
        Some(entry)
    }
}

#[derive(Deserialize)]
struct Lines {
    #[serde(rename = "Lyrics")]
    lines: Vec<Line>,
}
#[derive(Deserialize)]
struct Line {
    #[serde(rename = "Start")]
    start: Option<i64>,
    #[serde(rename = "Text", default)]
    text: String,
}

impl Lines {
    fn into_text(self) -> Option<String> {
        use std::fmt::Write;
        if self.lines.iter().all(|l| l.text.trim().is_empty()) {
            return None;
        }
        // Mixed timestamps would hide the untimed lines in the synchronized view.
        let timed = self
            .lines
            .iter()
            .filter(|l| !l.text.trim().is_empty())
            .all(|l| l.start.is_some());
        let mut text = String::new();
        for line in self.lines {
            if timed && let Some(ticks) = line.start {
                let ms = ticks.max(0) / 10_000;
                let _ = write!(
                    text,
                    "[{:02}:{:02}.{:03}]",
                    ms / 60000,
                    ms / 1000 % 60,
                    ms % 1000
                );
            }
            text.push_str(&line.text);
            text.push('\n');
        }
        Some(text)
    }
}

pub(crate) fn transcode(
    path: &std::path::Path,
    rate: u32,
    position: Duration,
) -> Result<impl std::io::Read + Send + Sync + use<>, String> {
    let account = session().ok_or("Sign in to Jellyfin.")?;
    let song = account
        .item_id(stream::url(path))
        .ok_or("Connect the matching Jellyfin account.")?;
    let ticks = position.as_nanos() / 100;
    let response=stream_agent().get(format!("{}/Audio/{song}/stream.mp3?Static=false&AudioCodec=mp3&AudioBitRate={rate}&EnableAutoStreamCopy=false&AllowAudioStreamCopy=false&EnableAudioVbrEncoding=false&MaxAudioChannels=2&StartTimeTicks={ticks}",account.base))
.header("Authorization",auth(&account.device,&account.token)).call().map_err(problem)?;
    if !response.status().is_success() {
        return Err("Jellyfin could not transcode this track.".into());
    }
    Ok(response.into_body().into_reader())
}

pub(crate) fn lyrics(path: &std::path::Path) -> Result<Option<crate::lyrics::Found>, String> {
    let account = session().ok_or("Sign in to Jellyfin for lyrics.")?;
    let id = account
        .item_id(stream::url(path))
        .ok_or("Connect the matching Jellyfin account.")?;
    let response = agent()
        .get(format!("{}/Audio/{id}/Lyrics", account.base))
        .config()
        .timeout_global(Some(Duration::from_secs(8)))
        .build()
        .header("Authorization", auth(&account.device, &account.token))
        .call();
    let response = match response {
        Ok(r) if r.status().as_u16() == 204 => return Ok(None),
        Err(ureq::Error::StatusCode(404)) => return Ok(None),
        other => other.map_err(problem)?,
    };
    let lines: Lines = parse(response)?;
    Ok(lines.into_text().map(|text| crate::lyrics::Found {
        text,
        source: "Jellyfin",
    }))
}

// Album images don't carry a track's codec. For singles without album art,
// inspect a bounded prefix of the original media before trying the track image.
fn embedded_cover(account: &Session, song: &str, client: &ureq::Agent) -> Option<Vec<u8>> {
    use std::io::Read;
    const LIMIT: u64 = 2 * 1024 * 1024;
    let response = client
        .get(format!("{}/Audio/{song}/stream?Static=true", account.base))
        .config()
        .timeout_global(Some(Duration::from_secs(6)))
        .build()
        .header("Authorization", auth(&account.device, &account.token))
        .header("Range", format!("bytes=0-{}", LIMIT - 1))
        .call()
        .ok()?;
    if response.status().as_u16() != 206 {
        return None;
    }
    let mut input = response.into_body().into_reader().take(LIMIT);
    let mut prefix = [0; 10];
    input.read_exact(&mut prefix).ok()?;
    let mut bytes = prefix.to_vec();
    if prefix.starts_with(b"ID3") {
        let size = prefix[6..10]
            .iter()
            .fold(0_u64, |size, b| size * 128 + u64::from(*b & 127));
        if size + 10 > LIMIT {
            return None;
        }
        input.take(size + 4096).read_to_end(&mut bytes).ok()?;
    } else if prefix.starts_with(b"fLaC") {
        // Read only FLAC metadata blocks, stopping before audio frames.
        let mut offset = 4;
        loop {
            let header = bytes.get(offset..offset + 4)?;
            let last = header[0] & 128 != 0;
            let block = u32::from_be_bytes([0, header[1], header[2], header[3]]) as usize;
            offset += 4 + block;
            let end = offset + if last { 0 } else { 4 };
            if end > LIMIT as usize {
                return None;
            }
            let start = bytes.len();
            if end > start {
                bytes.resize(end, 0);
                input.read_exact(&mut bytes[start..]).ok()?;
            }
            if last {
                break;
            }
        }
    } else {
        return None;
    }
    picture(bytes)
}
fn picture(bytes: Vec<u8>) -> Option<Vec<u8>> {
    use lofty::file::TaggedFileExt;
    let tags = lofty::probe::Probe::new(std::io::Cursor::new(bytes))
        .guess_file_type()
        .ok()?
        .options(lofty::config::ParseOptions::new().read_properties(false))
        .read()
        .ok()?;
    let mut pictures = tags.tags().iter().flat_map(|tag| tag.pictures());
    let pic = pictures
        .clone()
        .find(|p| p.pic_type() == lofty::picture::PictureType::CoverFront)
        .or_else(|| pictures.next())?;
    Some(pic.data().to_vec())
}

/// Called by the media and thumbnail workers only. A server may store art
/// on the audio item or on the containing album.
pub(crate) fn cover(path: &std::path::Path, edge: u32) -> Option<Vec<u8>> {
    let url = stream::url(path);
    if !url.starts_with(PREFIX) {
        return None;
    }
    let account = session()?;
    let song = account.item_id(url)?;
    let album = path
        .to_str()?
        .split_once("#upnp|")?
        .1
        .split('|')
        .nth(5)
        .filter(|v| valid(v) && *v != song);
    let client = agent();
    for id in album.into_iter().chain(std::iter::once(song)) {
        if id == song
            && let Some(bytes) = embedded_cover(&account, song, &client)
        {
            return Some(bytes);
        }
        let mut response = match client
            .get(format!(
                "{}/Items/{id}/Images/Primary?maxWidth={edge}&maxHeight={edge}&format=Jpg",
                account.base
            ))
            .config()
            .timeout_global(Some(Duration::from_secs(5)))
            .build()
            .header("Authorization", auth(&account.device, &account.token))
            .call()
        {
            Ok(r) if r.status().is_success() => r,
            Err(ureq::Error::StatusCode(404)) => continue,
            _ => return None,
        };
        return response
            .body_mut()
            .with_config()
            .limit(6 * 1024 * 1024)
            .read_to_vec()
            .ok();
    }
    None
}
impl Item {
    fn artist(&self) -> String {
        self.artists
            .as_ref()
            .filter(|a| !a.is_empty())
            .map(|a| a.join(", "))
            .or_else(|| self.album_artist.clone())
            .unwrap_or_default()
    }
}

pub(crate) fn resolve(url: &str) -> Result<Option<(String, String)>, String> {
    if !url.starts_with(PREFIX) {
        return Ok(None);
    }
    let account =
        session().ok_or("Sign in under Add → Media servers → Jellyfin to play this track.")?;
    account.audio(url).map(Some)
}

enum Reply {
    SignedIn(Session),
    Page(Page),
    SignedOut,
}
#[derive(Default)]
pub(crate) struct Browser {
    sync: Option<mpsc::Receiver<LibraryResult>>,
    refresh: bool,
    select_after_sync: bool,
    remove_library: bool,
    pick_playlist: bool,
    base: String,
    name: String,
    password: String,
    remember: bool,
    account: Option<Session>,
    query: Query,
    previous: Option<Query>,
    page: Option<Page>,
    message: String,
    task: Option<mpsc::Receiver<Result<Reply, String>>>,
}
impl Browser {
    pub(crate) fn show(&mut self) {
        if self.account.is_none() && self.task.is_none() {
            self.account = session();
            self.remember = self.account.is_some();
        }
    }
    fn start(
        &mut self,
        ctx: &egui::Context,
        work: impl FnOnce() -> Result<Reply, String> + Send + 'static,
    ) {
        let (tx, rx) = mpsc::channel();
        self.task = Some(rx);
        self.message.clear();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(work());
            ctx.request_repaint();
        });
    }
    fn load(&mut self, ctx: &egui::Context) {
        let Some(account) = self.account.clone() else {
            return;
        };
        self.page = None;
        let q = self.query.clone();
        self.start(ctx, move || account.list(&q).map(Reply::Page));
    }
    fn poll(&mut self) {
        let Some(rx) = &self.task else { return };
        let result = match rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => Err("Jellyfin request stopped.".into()),
            Ok(v) => v,
        };
        self.task = None;
        match result {
            Err(e) => self.message = e,
            Ok(Reply::Page(page)) => self.page = Some(page),
            Ok(Reply::SignedIn(account)) => {
                if let Ok(mut active) = ACTIVE.lock() {
                    *active = Some(account.clone())
                }
                let saved = if self.remember {
                    serde_json::to_string(&account)
                        .map_err(|_| "Could not encode session.".to_string())
                        .and_then(|value| credentials::write(KEY, &value))
                } else {
                    Ok(())
                };
                self.account = Some(account);
                self.refresh = true;
                self.select_after_sync = true;
                if saved.is_err() {
                    self.message =
                        "Connected for this run only. Could not remember session.".into();
                }
            }
            Ok(Reply::SignedOut) => self.message = "Signed out.".into(),
        }
    }
    fn form(&mut self, ui: &mut egui::Ui) {
        ui.label("Server address");
        ui.add(
            egui::TextEdit::singleline(&mut self.base)
                .hint_text("http://100.64.0.10:8096")
                .desired_width(f32::INFINITY),
        );
        ui.weak("For Tailscale, use the server’s MagicDNS name or Tailscale IP. Include the port and any base path.");
        if self.base.trim().starts_with("http://") {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "HTTP has no TLS. Only use it inside your trusted tunnel.",
            );
        }
        ui.label("Username");
        ui.text_edit_singleline(&mut self.name);
        ui.label("Password");
        let enter = ui
            .add(egui::TextEdit::singleline(&mut self.password).password(true))
            .lost_focus()
            && ui.input(|i| i.key_pressed(egui::Key::Enter));
        ui.checkbox(&mut self.remember, "Remember this session on this computer");
        #[cfg(not(windows))]
        if self.remember {
            ui.weak("The session token is stored in your local credentials file.");
        }
        if (ui.button("Sign in").clicked() || enter) && self.task.is_none() {
            let base = match base_url(&self.base) {
                Ok(v) => v,
                Err(e) => {
                    self.message = e;
                    return;
                }
            };
            let name = self.name.trim().to_owned();
            if name.is_empty() {
                self.message = "Enter your Jellyfin username.".into();
                return;
            }
            let password = std::mem::take(&mut self.password);
            self.start(ui.ctx(), move || {
                login(base, name, password).map(Reply::SignedIn)
            });
        }
    }
    fn content(&mut self, ui: &mut egui::Ui, account: &Session) -> Option<(Vec<PathBuf>, bool)> {
        let mut add = None;
        let mut reload = false;
        let mut logout = false;
        ui.horizontal(|ui| {
            logout = ui.button("Sign out").clicked();
            if self.syncing() {
                ui.spinner();
                ui.weak("Syncing library…");
            } else if ui.button("Refresh library").clicked() {
                self.refresh = true;
                self.select_after_sync = true;
            }

            ui.add(egui::Label::new(format!("{}  ·  {}", account.name, account.base)).truncate());
        });
        if logout {
            if self.remember
                && let Err(e) = credentials::delete(KEY)
            {
                self.message = e;
                return None;
            }
            if let Ok(mut active) = ACTIVE.lock() {
                *active = None
            }
            self.account = None;
            self.sync = None;
            self.remove_library = true;
            self.pick_playlist = false;
            self.select_after_sync = false;
            self.page = None;
            self.query = Query::default();
            self.previous = None;
            let old = account.clone();
            self.start(ui.ctx(), move || {
                match agent()
                    .post(format!("{}/Sessions/Logout", old.base))
                    .header("Authorization", auth(&old.device, &old.token))
                    .send_empty()
                {
                    Ok(r) if r.status().is_success() => Ok(Reply::SignedOut),
                    _ => Err("Signed out locally. The server could not confirm sign-out.".into()),
                }
            });
            return None;
        }
        self.copy_button(ui);
        ui.separator();
        if self.page.is_none() && self.task.is_none() {
            if ui.button("Browse server items…").clicked() {
                self.load(ui.ctx());
            }
            return None;
        }
        if let Some((_, name)) = &self.query.parent {
            let mut back = false;
            ui.horizontal(|ui| {
                back = ui.button("← Back").clicked();
                ui.strong(name);
            });
            if back {
                self.query = self.previous.take().unwrap_or_default();
                reload = true;
            }
        } else {
            ui.horizontal(|ui| {
                for (kind, label) in [
                    (Kind::Songs, "Songs"),
                    (Kind::Albums, "Music albums"),
                    (Kind::Playlists, "Playlists"),
                ] {
                    if ui
                        .selectable_value(&mut self.query.kind, kind, label)
                        .changed()
                    {
                        self.query.offset = 0;
                        reload = true;
                    }
                }
            });
            ui.horizontal(|ui| {
                let input = ui.add(
                    egui::TextEdit::singleline(&mut self.query.search)
                        .hint_text("Search Jellyfin")
                        .desired_width((ui.available_width() - 90.).max(60.)),
                );
                if ui.button("Search").clicked()
                    || input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
                {
                    self.query.offset = 0;
                    reload = true
                }
            });
        }
        if reload {
            self.load(ui.ctx());
            return None;
        }
        let Some(page) = &self.page else {
            if self.task.is_none() && ui.button("Refresh").clicked() {
                self.load(ui.ctx())
            }
            return None;
        };
        let songs = self.query.parent.is_some() || self.query.kind == Kind::Songs;
        let end = self.query.offset + page.items.len();
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(self.query.offset > 0, egui::Button::new("Previous"))
                .clicked()
            {
                self.query.offset = self.query.offset.saturating_sub(PAGE);
                reload = true
            }
            if ui
                .add_enabled(
                    end < page.total_record_count && !page.items.is_empty(),
                    egui::Button::new("Next"),
                )
                .clicked()
            {
                self.query.offset = end;
                reload = true
            }
            ui.weak(format!("{end} / {}", page.total_record_count));
            if songs && !page.items.is_empty() && ui.button("Add page").clicked() {
                let paths: Vec<_> = page
                    .items
                    .iter()
                    .filter_map(|item| account.entry(item))
                    .collect();
                if !paths.is_empty() {
                    add = Some((paths, false))
                }
            }
        });
        ui.separator();
        if page.items.is_empty() {
            ui.weak("No results.");
        }
        let mut parent = None;
        egui::ScrollArea::vertical()
            .id_salt(("jellyfin", self.query.offset, &self.query.parent))
            .max_height(380.)
            .show_rows(ui, 40., page.items.len(), |ui, range| {
                for idx in range {
                    let item = &page.items[idx];
                    ui.horizontal(|ui| {
                        if songs {
                            if let Some(path) = account.entry(item) {
                                if ui.button("Play").clicked() {
                                    add = Some((vec![path.clone()], true))
                                }
                                if ui
                                    .button("+")
                                    .on_hover_text("Add to current playlist")
                                    .clicked()
                                {
                                    add = Some((vec![path], false))
                                }
                            } else {
                                ui.weak("Not audio");
                            }
                        } else if ui.button("Browse").clicked() {
                            parent = Some((item.id.clone(), item.name.clone()));
                        }
                        ui.vertical(|ui| {
                            ui.add(egui::Label::new(&item.name).truncate());
                            let mut detail = item.artist();
                            if let Some(album) = &item.album {
                                detail.push_str("  ·  ");
                                detail.push_str(album);
                            }
                            ui.add(
                                egui::Label::new(egui::RichText::new(detail).weak().small())
                                    .truncate(),
                            );
                        });
                    });
                }
            });
        if let Some(parent) = parent {
            self.previous = Some(self.query.clone());
            self.query.parent = Some(parent);
            self.query.offset = 0;
            reload = true;
        }
        if reload {
            self.load(ui.ctx());
        }
        add
    }
}

// Allow for codec padding and small differences between server and decoder durations.
pub(crate) fn ended_early(duration: Option<Duration>, position: Duration) -> bool {
    duration.is_some_and(|d| d.saturating_sub(position) > Duration::from_millis(900).min(d / 4))
}
pub(crate) fn is_entry(path: &std::path::Path) -> bool {
    stream::url(path).starts_with(PREFIX) && stream::is_media(path)
}

type LibraryResult = Result<Vec<PathBuf>, String>;

impl Session {
    fn all_songs(&self) -> LibraryResult {
        let mut tracks = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut query = Query::default();
        let mut expected = None;
        loop {
            let page = self.fetch_page(&query, 500)?;
            if *expected.get_or_insert(page.total_record_count) != page.total_record_count {
                return Err(
                    "The Jellyfin library changed while loading. Refresh to try again.".into(),
                );
            }
            let count = page.items.len();
            for item in page.items {
                let path = self
                    .entry(&item)
                    .ok_or("Unexpected Jellyfin music entry.")?;
                if !seen.insert(item.id) {
                    return Err("Jellyfin returned overlapping pages. Refresh to try again.".into());
                }
                tracks.push(path);
            }
            query.offset += count;
            if query.offset >= page.total_record_count {
                return Ok(tracks);
            }
            if count == 0 {
                return Err(
                    "Jellyfin returned an incomplete library. Refresh to try again.".into(),
                );
            }
        }
    }
}

impl Browser {
    pub(crate) fn connected(&self) -> bool {
        self.account.is_some()
    }
    pub(crate) fn cancel_library_refresh(&mut self) {
        self.sync = None;
        self.refresh = false;
        self.select_after_sync = false;
        self.pick_playlist = false;
    }
    pub(crate) fn syncing(&self) -> bool {
        self.sync.is_some()
    }
    pub(crate) fn close(&mut self) {
        self.password.clear();
        self.page = None;
    }
    pub(crate) fn panel(&mut self, ui: &mut egui::Ui) -> Option<(Vec<PathBuf>, bool)> {
        let mut add = None;
        if self.task.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Connecting to Jellyfin…");
            });
        } else if let Some(account) = self.account.clone() {
            // Browsing individual server playlists is optional. The complete songs
            // view belongs to the sidebar and uses the ordinary player controls.
            add = self.content(ui, &account);
        } else {
            self.form(ui);
        }
        if !self.message.is_empty() {
            ui.label(&self.message);
        }
        add
    }
}

impl crate::Player {
    pub(crate) fn hide_jellyfin(&mut self) {
        let Some(list) = self.library.jellyfin else {
            return;
        };
        self.dialogs.jellyfin.select_after_sync = false;
        self.library.jellyfin_hidden = true;
        if self.library.selected == list {
            let next = self
                .library
                .sidebar_playlists()
                .into_iter()
                .next()
                .or(self.library.favorites)
                .unwrap_or_else(|| self.library.favorites_index_or_create());
            self.library.selected = next;
            self.track_search.clear();
            self.clear_track_selection();
            self.album_list.open = false;
            self.album_grid.enabled = false;
        }
        self.navigation = Default::default();
        self.save_view();
        self.show_notice("Jellyfin hidden. Restore it in Add → Media servers → Jellyfin.");
    }
    fn ensure_jellyfin_list(&mut self) -> usize {
        if let Some(index) = self.library.jellyfin {
            return index;
        }
        let mut list = crate::library::Library::default().playlists.remove(0);
        list.name = "Jellyfin".into();
        list.sort = crate::library::Sort::Title;
        let index = self.library.playlists.len();
        self.library.playlists.push(list);
        self.library.jellyfin = Some(index);
        self.library.jellyfin_hidden = false;
        index
    }
    pub(crate) fn restore_jellyfin(&mut self, ctx: &egui::Context) {
        // Older versions deleted the list. Recreate it before attempting any network I/O.
        let index = self.ensure_jellyfin_list();
        self.library.jellyfin_hidden = false;
        self.dialogs.jellyfin.select_after_sync = false;
        self.select_jellyfin(index);
        if self.dialogs.jellyfin.connected() {
            self.sync_jellyfin(ctx);
        }
    }
    pub(crate) fn select_jellyfin(&mut self, index: usize) {
        if self.library.selected != index {
            self.track_search.clear();
            self.clear_track_selection();
        }
        self.album_list.open = false;
        self.album_grid.enabled = false;
        self.library.selected = index;
        self.save_view();
    }
    pub(crate) fn sync_jellyfin(&mut self, ctx: &egui::Context) {
        let browser = &mut self.dialogs.jellyfin;
        if browser.syncing() {
            return;
        }
        browser.show();
        let Some(account) = browser.account.clone() else {
            self.open_media_servers(ctx);
            return;
        };
        let (tx, rx) = mpsc::channel();
        browser.sync = Some(rx);
        browser.message.clear();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(account.all_songs());
            ctx.request_repaint();
        });
    }
    fn publish_jellyfin(&mut self, tracks: Vec<PathBuf>, ctx: &egui::Context) {
        let index = self.ensure_jellyfin_list();
        if self.library.playlists[index].tracks != tracks {
            let saved = self.previously_saved();
            let list = &mut self.library.playlists[index];
            // A title or cover edit must not detach a playing or queued track.
            let old: std::collections::HashMap<_, _> = list
                .tracks
                .iter()
                .zip(&list.ids)
                .map(|(p, id)| (stream::url(p), *id))
                .collect();
            list.ids = tracks
                .iter()
                .map(|p| {
                    old.get(stream::url(p))
                        .copied()
                        .unwrap_or_else(|| crate::library::TrackId(rand::random()))
                })
                .collect();
            list.tracks = tracks;
            self.library.rebuild_locations();
            self.indexing.remove(&index);
            self.views.remove(&index);
            if index == self.library.selected {
                self.clear_track_selection();
            }
            self.refresh_playback_ids(saved);
            self.request_index(index, ctx);
            self.save();
        }
        if std::mem::take(&mut self.dialogs.jellyfin.select_after_sync)
            && !self.library.jellyfin_hidden
        {
            self.select_jellyfin(index);
        }
        self.status = format!(
            "Jellyfin · {} tracks",
            self.library.playlists[index].tracks.len()
        );
    }
    pub(crate) fn poll_jellyfin(&mut self, ctx: &egui::Context) {
        let browser = &mut self.dialogs.jellyfin;
        browser.poll();
        if std::mem::take(&mut browser.remove_library) {
            if let Some(i) = self.library.jellyfin {
                self.delete_playlist(i);
            }
            return;
        }
        if std::mem::take(&mut browser.refresh) {
            self.sync_jellyfin(ctx);
            return;
        }
        let Some(rx) = &browser.sync else { return };
        let result = match rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => Err("Jellyfin synchronization stopped.".into()),
            Ok(v) => v,
        };
        browser.sync = None;
        match result {
            Ok(tracks) => self.publish_jellyfin(tracks, ctx),
            Err(error) => {
                browser.message = error.clone();
                self.status = error;
                browser.select_after_sync = false;
            }
        }
    }
}

// Item IDs are scoped to one server and user. File type and display tags can
// change between syncs and must not turn a saved song into a second copy.
fn song_key(path: &std::path::Path) -> Option<&str> {
    let key = stream::url(path).strip_prefix(PREFIX)?;
    Some(key.rsplit_once('.').map_or(key, |(id, _)| id))
}

fn missing_songs(source: &[PathBuf], target: &[PathBuf]) -> Vec<PathBuf> {
    let mut seen: std::collections::HashSet<_> =
        target.iter().filter_map(|path| song_key(path)).collect();
    source
        .iter()
        .filter(|path| song_key(path).is_some_and(|key| seen.insert(key)))
        .cloned()
        .collect()
}

impl Browser {
    pub(crate) fn copy_button(&mut self, ui: &mut egui::Ui) -> bool {
        if ui
            .add_enabled(
                !self.syncing() && !self.refresh,
                egui::Button::new("Add entire library to playlist…"),
            )
            .clicked()
        {
            self.pick_playlist = true;
            return true;
        }
        false
    }
}
impl crate::Player {
    pub(crate) fn jellyfin_copy_window(&mut self, ctx: &egui::Context) {
        if !self.dialogs.jellyfin.pick_playlist {
            return;
        }
        let Some(source) = self.library.jellyfin else {
            self.dialogs.jellyfin.pick_playlist = false;
            return;
        };
        let count = self.library.playlists[source].tracks.len();
        let mut open = true;
        let mut choice = None;
        egui::Window::new("Add Jellyfin library")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(345.)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_width(345.);
                if self.dialogs.jellyfin.syncing() {
                    ui.spinner();
                    ui.label("Waiting for the library to finish syncing…");
                    return;
                }
                if count == 0 {
                    ui.label("No songs available. Refresh your Jellyfin library first.");
                    return;
                }
                ui.strong(format!("All {count} tracks"));
                ui.weak(
                    "Adds streaming links from the last successful sync. Songs already in the playlist are skipped.",
                );
                ui.separator();
                if ui.button("+ New playlist").clicked() {
                    choice = Some(None);
                }
                egui::ScrollArea::vertical().max_height(280.).show(ui, |ui| {
                    for list in self.library.sidebar_playlists() {
                        let target = &self.library.playlists[list];
                        if target.smart_query.is_some() || target.album_list {
                            continue;
                        }
                        ui.push_id(list, |ui| {
                            if ui
                                .add_sized(
                                    [ui.available_width(), 28.],
                                    egui::Button::new(&target.name).truncate(),
                                )
                                .on_hover_text(format!("{} tracks", target.tracks.len()))
                                .clicked()
                            {
                                choice = Some(Some(list));
                            }
                        });
                    }
                });
            });
        self.dialogs.jellyfin.pick_playlist = open && choice.is_none();
        if let Some(target) = choice {
            self.copy_jellyfin_library(source, target, ctx);
        }
    }

    fn copy_jellyfin_library(&mut self, source: usize, target: Option<usize>, ctx: &egui::Context) {
        let list = target.unwrap_or_else(|| {
            let mut playlist = crate::library::Library::default().playlists.remove(0);
            playlist.name = self.library.unique_playlist_name("Jellyfin Music");
            let index = self.library.playlists.len();
            self.library.playlists.push(playlist);
            index
        });
        let songs = &self.library.playlists[source].tracks;
        let extra = missing_songs(songs, &self.library.playlists[list].tracks);
        let added = extra.len();
        let skipped = songs.len() - added;
        let name = self.library.playlists[list].name.clone();
        if added > 0 {
            self.record_edit(list);
            self.append_import(list, extra, 0, false, ctx);
            self.request_index(list, ctx);
        }
        self.status = format!("{name} · {added} added · {skipped} skipped");
        if target.is_none() {
            self.library.selected = list;
            self.track_search.clear();
            self.album_list.open = false;
            self.album_grid.enabled = false;
            self.save_view();
            self.media_servers = None;
            self.dialogs.jellyfin.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_servers::{self, Answer};
    use std::io::{Read, Seek, SeekFrom};

    #[test]
    fn untimed_or_mixed_lyrics_keep_every_line() {
        for times in ["null", "1250000"] {
            let json =
                format!(r#"{{"Lyrics":[{{"Text":"One","Start":{times}}},{{"Text":"Two"}}]}}"#);
            let result = serde_json::from_str::<Lines>(&json)
                .unwrap()
                .into_text()
                .unwrap();
            assert_eq!(result, "One\nTwo\n");
        }
    }

    #[test]
    fn complete_library_uses_server_page_size_and_rejects_repeated_pages() {
        for repeat in [false, true] {
            let base = test_servers::serve(move |req, _| {
                let second = req.path.contains("StartIndex=1");
                let id = if second && !repeat { "b" } else { "a" };
                Answer::Xml(serde_json::json!({"Items":[{"Id":id,"Type":"Audio","Name":"Title"}],"TotalRecordCount":2}).to_string())
            });
            let session = Session {
                base,
                server: "server".into(),
                user: "user".into(),
                name: "A".into(),
                device: "d".into(),
                token: "t".into(),
            };
            let result = session.all_songs();
            if repeat {
                assert!(result.is_err())
            } else {
                assert_eq!(result.unwrap().len(), 2)
            }
        }
    }
    #[test]
    fn tailscale_address_and_base_path() {
        assert_eq!(
            base_url(" http://100.64.10.8:8096/ ").unwrap(),
            "http://100.64.10.8:8096"
        );
        assert_eq!(
            base_url("https://nas.example.ts.net/music/web/").unwrap(),
            "https://nas.example.ts.net/music"
        );
        assert!(base_url("http://user:pw@nas").is_err());
        assert!(base_url("https://nas?api_key=no").is_err());
        assert!(base_url("file:///C:/test").is_err());
    }

    #[test]
    fn streaming_limits_stalled_reads_instead_of_track_length() {
        let media = stream_agent();
        let config = media.config();
        assert_eq!(config.timeouts().recv_body, None);
        assert_eq!(config.timeout_per_read(), Some(Duration::from_secs(30)));
        assert_eq!(
            agent().config().timeouts().recv_body,
            Some(Duration::from_secs(30))
        );
    }

    #[test]
    fn distinguishes_interrupted_streams_from_track_end() {
        let d = Some(Duration::from_secs(120));
        assert!(ended_early(d, Duration::from_secs(75)));
        assert!(!ended_early(d, Duration::from_millis(119950)));
        assert!(!ended_early(None, Duration::from_secs(5)));
    }
    #[test]
    fn jellyfin_sign_in_browse_play_seek_and_sign_out() {
        let _guard = crate::ui_tests::audio_lock();
        let base = test_servers::serve(|req, _| {
            assert!(!req.path.contains("testtoken"));
            assert!(
                req.authorization
                    .starts_with("MediaBrowser Client=\"Rust Player\"")
            );
            if req.path == "/music/Users/AuthenticateByName" {
                assert_eq!(req.method, "POST");
                assert_eq!(
                    serde_json::from_str::<serde_json::Value>(&req.body).unwrap(),
                    serde_json::json!({"Username":"sample","Pw":"pass"})
                );
                return Answer::Xml(
                    r#"{"AccessToken":"testtoken","ServerId":"nas1","User":{"Id":"user1"}}"#.into(),
                );
            }
            assert!(req.authorization.contains("Token=\"testtoken\""));
            if req.path.starts_with("/music/Items?")
                || req.path.starts_with("/music/Playlists/p1/Items?")
            {
                assert!(req.path.contains("UserId=user1"));
                if req.path.contains("IncludeItemTypes=MusicAlbum") {
                    return Answer::Xml(r#"{"TotalRecordCount":1,"Items":[{"Name":"My Album","Id":"al1","Type":"MusicAlbum"}]}"#.into());
                }
                return Answer::Xml(r#"{"TotalRecordCount":1,"Items":[{"Name":"Sample song","Id":"song1","Type":"Audio","Artists":["Artist A","Artist B"],"Album":"My Album","AlbumId":"al1","RunTimeTicks":50000000,"Container":"wav","IndexNumber":3}]}"#.into());
            }
            if req.path == "/music/Audio/song1/Lyrics" {
                return Answer::Xml(r#"{"Lyrics":[{"Start":12500000,"Text":"First"},{"Start":30200000,"Text":"Second"}]}"#.into());
            }
            if req.path.starts_with("/music/Items/song1/Images/Primary?") {
                return Answer::File(b"FLAC 2.0".to_vec(), "image/jpeg");
            }
            if req.path.starts_with("/music/Items/al1/Images/Primary?") {
                return Answer::File(b"image".to_vec(), "image/jpeg");
            }
            if req.path.starts_with("/music/Audio/song1/stream.mp3?") {
                if !req.path.contains("AudioBitRate=128000") {
                    return Answer::Missing;
                }
                assert!(req.path.contains("StartTimeTicks="));
                return Answer::File(
                    include_bytes!("../assets/test-jellyfin.mp3").repeat(6),
                    "audio/mpeg",
                );
            }
            if req.path == "/music/Audio/song1/stream?Static=true" && req.range.is_some() {
                return Answer::File(test_servers::wav(5.), "audio/wav");
            }
            if req.path == "/music/Sessions/Logout" {
                return Answer::Xml("{}".into());
            }
            Answer::Missing
        });
        // Each click spans three frames. Use a realistic interval for double clicks.
        let mut test = crate::ui_tests::TestPlayer::with_timing(1., |_| {}, 1. / 60.);
        test.click("Add…");
        test.click("Media servers…");
        let browser = &mut test.player().dialogs.jellyfin;
        browser.base = format!("{base}/music");
        browser.name = "sample".into();
        browser.password = "pass".into();
        test.settle();
        test.click("Sign in");
        test.wait_for("Jellyfin library", |p| {
            let w = &p.dialogs.jellyfin;
            assert!(w.message.is_empty(), "{}", w.message);
            assert!(w.password.is_empty(), "Login button missed");
            w.account.is_some()
        });
        test.wait_for("sidebar sync", |p| p.library.jellyfin.is_some());
        let list = test.player().library.jellyfin.unwrap();
        let restored: crate::library::Library =
            serde_json::from_slice(&serde_json::to_vec(&test.player().library).unwrap()).unwrap();
        assert_eq!(restored.jellyfin, Some(list));
        assert_eq!(test.player().library.selected, list);
        assert_eq!(test.player().library.playlists[list].tracks.len(), 1);
        assert!(!test.player().library.sidebar_playlists().contains(&list));
        test.click("Browse server items…");
        test.wait_for("songs", |p| p.dialogs.jellyfin.page.is_some());
        let browser = &test.player().dialogs.jellyfin;
        assert!(browser.password.is_empty());
        let account = browser.account.as_ref().unwrap();
        let item = &browser.page.as_ref().unwrap().items[0];
        let path = account.entry(item).unwrap();
        assert!(!path.to_string_lossy().contains("testtoken"));
        assert!(!path.to_string_lossy().contains(&base));
        assert_eq!(cover(&path, 128).unwrap(), b"image");
        let meta = stream::media(&path).unwrap();
        assert_eq!(meta.artist, "Artist A, Artist B");
        assert_eq!(meta.duration, Some(Duration::from_secs(5)));
        assert!(
            account
                .audio("https://jellyfin.invalid/other/user1/song.wav")
                .is_err()
        );
        assert!(
            account
                .audio("https://jellyfin.invalid/nas1/user1/../song.wav")
                .is_err()
        );
        let mut file = crate::http_file::HttpFile::open(stream::url(&path)).unwrap();
        let mut buf = [0; 4];
        file.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"RIFF");
        file.seek(SeekFrom::Start(1234)).unwrap();
        file.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, &test_servers::wav(5.)[1234..1238]);
        let q = Query {
            kind: Kind::Playlists,
            parent: Some(("p1".into(), "Playlist".into())),
            ..Default::default()
        };
        assert_eq!(account.list(&q).unwrap().items.len(), 1);
        test.click("Music albums");
        test.wait_for("album", |p| p.dialogs.jellyfin.page.is_some());
        test.settle();
        test.click("Browse");
        test.wait_for("album tracks", |p| p.dialogs.jellyfin.page.is_some());
        test.settle();
        let id = test.player().library.playlists[list].ids[0];
        let ctx = test.harness.ctx.clone();
        test.player().sync_jellyfin(&ctx);
        test.wait_for("sidebar refresh", |p| !p.dialogs.jellyfin.syncing());
        assert_eq!(test.player().library.playlists[list].ids[0], id);
        test.click("Play");
        test.wait_for("Jellyfin playback", |p| p.playing.is_some());
        assert_eq!(test.player().library.playlists[list].tracks.len(), 1);
        test.wait_for("synchronized server lyrics", |p| {
            p.playing
                .as_ref()
                .is_some_and(|t| t.timed_lyrics.len() == 2)
        });
        let track = test.player().playing.as_ref().unwrap();
        assert_eq!(
            track.timed_lyrics[0],
            (Duration::from_millis(1250), "First".to_owned())
        );
        assert_eq!(track.lyrics_status, "Source: Jellyfin");
        assert_eq!(track.original_info.as_deref(), Some("WAV · ≈1411 kbps"));
        use crate::quality::Quality;
        test.player().pause();
        let pos = test.player().playing.as_ref().unwrap().sink.get_pos();
        for (requested, expected) in [
            (Quality::K128, Quality::K128),
            (Quality::K320, Quality::K128),
            (Quality::Original, Quality::Original),
        ] {
            test.player().switch_quality(requested, &ctx);
            test.wait_for("quality change", |p| !p.opening());
            let player = test.player();
            let current = player.playing.as_ref().unwrap();
            assert_eq!(current.original_info.as_deref(), Some("WAV · ≈1411 kbps"));
            assert_eq!(current.quality, expected, "{}", player.status);
            assert_eq!(player.library.jellyfin_quality, expected);
            assert!(current.sink.is_paused());
            assert!(current.sink.get_pos().abs_diff(pos) < Duration::from_millis(100));
            assert_eq!(current.timed_lyrics.len(), 2);
        }
        let before = test.player().playing.as_ref().unwrap().id;
        test.player().playing.as_mut().unwrap().sink.failed = true;
        test.player().resume(&ctx);
        assert!(test.player().opening());
        test.wait_for("reconnect same song", |p| !p.opening());
        let same = test.player().playing.as_ref().unwrap();
        assert_eq!(same.id, before);
        assert!(!same.sink.failed && !same.sink.is_paused());
        assert_eq!(same.timed_lyrics.len(), 2);
        use egui_kittest::kittest::Queryable;
        assert_ne!(
            test.player().status,
            "Choose a local playlist before adding tracks."
        );
        test.player().media_servers = None;
        test.player().stop();
        test.harness.run_steps(28);
        for _ in 0..2 {
            test.harness
                .query_all_by_label("Jellyfin")
                .find(|n| n.rect().center().x < 190.)
                .unwrap()
                .click();
            test.settle();
        }
        test.wait_for("playback via sidebar double click", |p| p.playing.is_some());
        test.harness.run_steps(28);
        test.harness
            .query_all_by_label("Jellyfin")
            .find(|n| n.rect().center().x < 190.)
            .unwrap()
            .click_secondary();
        test.settle();
        test.click("Hide from sidebar");
        assert!(test.player().library.jellyfin_hidden);
        assert_eq!(test.player().library.jellyfin, Some(list));
        assert_eq!(test.player().playing.as_ref().unwrap().id, id);
        assert!(session().is_some());
        test.click("Add…");
        test.click("Media servers…");
        test.click("Show in sidebar");
        test.wait_for("restore Jellyfin", |p| !p.dialogs.jellyfin.syncing());
        assert_eq!(test.player().library.selected, list);
        assert!(!test.player().library.jellyfin_hidden);
        assert_eq!(test.player().library.playlists[list].ids[0], id);
        test.player().delete_playlist(list);
        test.settle();
        test.click("Add…");
        test.click("Media servers…");
        test.click("Show in sidebar");
        test.wait_for("restore deleted library", |p| {
            !p.dialogs.jellyfin.syncing() && p.library.jellyfin.is_some()
        });
        let index = test.player().library.jellyfin.unwrap();
        assert_eq!(test.player().library.playlists[index].tracks.len(), 1);
        test.click("Add…");
        test.click("Media servers…");
        test.click("Sign out");
        test.wait_for("sign out", |p| p.dialogs.jellyfin.task.is_none());
        assert!(test.player().library.jellyfin.is_none());
        assert!(session().is_none());
        assert!(resolve(stream::url(&path)).is_err());
    }

    #[test]
    fn hidden_library_survives_restart_and_can_be_shown_offline() {
        let mut test = crate::ui_tests::TestPlayer::new();
        let ctx = test.harness.ctx.clone();
        let player = test.player();
        let path = PathBuf::from(format!(
            "{PREFIX}server/user/1.flac#upnp|Title|Artist|Album|5000|1"
        ));
        player.publish_jellyfin(vec![path.clone()], &ctx);
        let index = player.library.jellyfin.unwrap();
        player.select_jellyfin(index);
        player.hide_jellyfin();
        assert_ne!(player.library.selected, index);
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("library.json");
        player.library.save(&file).unwrap();
        player.library = crate::library::Library::load(&file).unwrap();
        assert!(player.library.jellyfin_hidden);
        player.restore_jellyfin(&ctx);
        assert_eq!(player.library.selected, index);
        assert!(!player.library.jellyfin_hidden);
        assert!(!player.dialogs.jellyfin.syncing());
        assert_eq!(player.library.playlists[index].tracks, [path]);
    }
    #[test]
    fn entire_library_copy_ignores_search_and_preserves_existing_entries() {
        let mut test = crate::ui_tests::TestPlayer::new();
        let ctx = test.harness.ctx.clone();
        let player = test.player();
        let song = |i| {
            PathBuf::from(format!(
                "{PREFIX}server/user/{i}.flac#upnp|Title {i}|Artist|Album|5000|1"
            ))
        };
        let original = vec![
            PathBuf::from("local.wav"),
            PathBuf::from(format!("{PREFIX}server/user/1.mp3#upnp|Old title||||")),
            PathBuf::from(format!("{PREFIX}other/user/1.flac#upnp|Title 1||||")),
        ];
        player.library.playlists[0].tracks = original.clone();
        player.library.rebuild_locations();
        let old_ids = player.library.playlists[0].ids.clone();
        player.publish_jellyfin((0..1100).map(song).collect(), &ctx);
        let source = player.library.jellyfin.unwrap();
        player.track_search = "no results".into();
        player.copy_jellyfin_library(source, Some(0), &ctx);
        let local = &player.library.playlists[0];
        assert_eq!(local.tracks.len(), 1102);
        assert_eq!(&local.tracks[..3], &original);
        assert_eq!(&local.ids[..3], &old_ids);
        player.copy_jellyfin_library(source, Some(0), &ctx);
        assert_eq!(player.library.playlists[0].tracks.len(), 1102);
        player.undo_edit();
        assert_eq!(player.library.playlists[0].tracks, original);
        player.dialogs.jellyfin.pick_playlist = true;
        test.settle();
        test.click("+ New playlist");
        let p = test.player();
        let new = p.library.selected;
        assert_ne!(source, new);
        assert_eq!(
            p.library.playlists[new].tracks,
            p.library.playlists[source].tracks
        );
        assert_ne!(
            p.library.playlists[new].ids,
            p.library.playlists[source].ids
        );
    }
}
