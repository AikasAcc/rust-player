//! Native playlist imports and optional account editing.
mod embedded;
pub(crate) mod levels;
mod youtube;
pub(crate) use youtube::{eligible, music_lyrics};

mod native;
#[cfg(windows)]
mod soundcloud;
pub(crate) use native::widget_track;
mod sidebar;
pub(crate) use sidebar::grouped;
mod spotify;
pub(crate) use spotify::track_link;
pub(crate) fn web_track(p: &std::path::Path) -> bool {
    crate::stream::url(p).starts_with("https://music-service.invalid/spotify/web/")
}
// media_entry has five tag fields after #upnp|. The optional artwork follows the track number.
fn saved_art(path: &std::path::Path) -> Option<&str> {
    path.to_str()?
        .split_once("#upnp|")?
        .1
        .split('|')
        .nth(5)
        .filter(|s| !s.is_empty())
}
pub(crate) fn art_bytes(path: &std::path::Path) -> Option<Vec<u8>> {
    if let Some(source) =
        crate::stream::url(path).strip_prefix("https://music-service.invalid/catalog/")
    {
        return youtube::catalog_cover(source);
    }
    if widget_track(path).is_some() {
        let url = saved_art(path)?;
        return youtube::catalog_cover(&format!("image/{url}"));
    }
    spotify::art_bytes(path)
}
#[cfg(windows)]
mod spotify_web;
#[cfg(windows)]
mod web;
pub(crate) use native::unavailable;
mod api;
mod auth;
use api::{Client, Edit, List, Page};
use eframe::egui;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
type Result<T> = std::result::Result<T, String>;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct Link {
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub(crate) youtube_fallbacks:
        std::collections::BTreeMap<std::path::PathBuf, std::path::PathBuf>,
    service: Service,

    id: String,
    #[serde(default)]
    hidden: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fingerprint: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cover: Option<String>,
}
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug, serde::Serialize, serde::Deserialize)]
enum Service {
    #[default]
    Spotify,
    SoundCloud,
    YouTube,
}
impl Service {
    fn details(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Spotify => (
                "Spotify",
                "https://developer.spotify.com/dashboard",
                "https://open.spotify.com/",
            ),
            Self::SoundCloud => (
                "SoundCloud",
                "https://developers.soundcloud.com/docs/api/guide",
                "https://soundcloud.com/you/likes",
            ),
            Self::YouTube => (
                "YouTube Music",
                "https://console.cloud.google.com/apis/credentials",
                "https://music.youtube.com/",
            ),
        }
    }
    fn key(self, raw: &str) -> Option<String> {
        let raw = raw.trim();
        let value = if let Ok(u) = url::Url::parse(raw)
            && u.scheme() == "https"
        {
            match (self, u.host_str()?) {
                (Self::Spotify, "open.spotify.com") => u.path().strip_prefix("/track/")?.to_owned(),
                (Self::YouTube, "music.youtube.com" | "www.youtube.com" | "youtube.com") => {
                    u.query_pairs().find(|(k, _)| k == "v")?.1.into_owned()
                }
                (Self::YouTube, "youtu.be") => u.path().strip_prefix('/')?.to_owned(),
                _ => return None,
            }
        } else {
            raw.strip_prefix("spotify:track:").unwrap_or(raw).to_owned()
        };
        let valid = !value.is_empty()
            && value.len() <= 128
            && value.bytes().all(|b| match self {
                Self::Spotify => b.is_ascii_alphanumeric(),
                Self::SoundCloud => b.is_ascii_digit(),
                Self::YouTube => b.is_ascii_alphanumeric() || b"_-".contains(&b),
            });
        valid.then_some(value)
    }
}
impl Link {
    pub(crate) fn is_spotify(&self) -> bool {
        self.service == Service::Spotify
    }
}
fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .https_only(true)
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_global(Some(std::time::Duration::from_secs(20)))
        .tls_config(crate::artwork::https_agent().config().tls_config().clone())
        .build()
        .new_agent()
}
/// Only display known diagnoses. A provider response can contain account data.
fn check_response(
    service: Service,
    operation: &str,
    response: &mut ureq::http::Response<ureq::Body>,
) -> Result<()> {
    let code = response.status().as_u16();
    if response.status().is_success() {
        return Ok(());
    }
    if service != Service::Spotify {
        return Err(error(ureq::Error::StatusCode(code)));
    }
    let body = response
        .body_mut()
        .with_config()
        .limit(16384)
        .read_to_string()
        .unwrap_or_default();
    Err(spotify_error(operation, code, &body))
}
fn spotify_error(operation: &str, code: u16, body: &str) -> String {
    let msg = body.to_ascii_lowercase();
    let advice = match code {
        429 => "Rate limit reached. Wait before retrying.",
        403 if msg.contains("may not be registered")
            || msg.contains("allowlist")
            || msg.contains("not whitelisted") =>
        {
            "Check the signed-in Spotify email in Dashboard → User Management. Use the app owner account or add this user, then refresh."
        }
        403 if msg.contains("premium") => {
            "Spotify requires Premium. For Personal apps, check the app owner's subscription."
        }
        403 if msg.contains("scope") => {
            "Permission missing. Disconnect and sign in again to grant the requested permissions."
        }
        400 | 401 if operation == "sign-in" => {
            if msg.contains("invalid_grant") {
                "Code expired or invalid. Start a fresh sign-in in Rust Player. Do not reopen the callback link."
            } else {
                "Check the Spotify client ID and exact redirect URI, then sign in again."
            }
        }
        401 => "Session expired. Disconnect and sign in again.",
        403 if operation == "playlist items" || operation == "playlist edit" => {
            "Check playlist ownership or collaboration rights, permissions and app access."
        }
        403 => {
            "For Personal apps, check app owner Premium and the signed-in email under Dashboard → User Management."
        }
        _ => "Check your Spotify app settings and try again.",
    };
    format!("Spotify · {operation} (HTTP {code}). {advice}")
}
fn error(e: ureq::Error) -> String {
    match e {
        ureq::Error::StatusCode(401) => "Session expired. Disconnect and sign in again.".into(),
        ureq::Error::StatusCode(403) => {
            "Access denied. Check app permissions, quota and playlist ownership.".into()
        }
        ureq::Error::StatusCode(429) => "Rate limit reached. Try later.".into(),
        ureq::Error::StatusCode(status) => {
            format!("Service returned HTTP {status}. Check the app settings or track ID.")
        }
        _ => "Service unavailable. Check your connection and refresh before retrying.".into(),
    }
}

#[derive(Default)]
pub(crate) struct Services {
    pub web_open: bool,
    #[cfg(windows)]
    web_service: Service,
    #[cfg(windows)]
    pub web: web::Web,
    #[cfg(windows)]
    pub(crate) spotify_player: spotify_web::Player,
    pub embedded: embedded::Embedded,
    youtube: youtube::Search,

    #[cfg(windows)]
    importer: soundcloud::Importer,
    pub open: bool,
    tab: Service,
    accounts: [Account; 3],
}
#[derive(Default)]
struct Account {
    notice: Option<String>,
    confirmed_video: Option<(String, std::path::PathBuf)>,
    pending: Option<Vec<native::Snapshot>>,
    signing_in: bool,
    reveal: bool,
    ready: Option<native::Import>,
    spotify: spotify::Session,
    client: String,
    secret: String,
    token: String,
    job: Option<mpsc::Receiver<Result<Reply>>>,
    cancel: Option<Arc<AtomicBool>>,
    lists: Page,
    web_lists: Vec<List>,
    selected: Option<List>,
    tracks: Page,
    input: String,
    filter: String,
    message: String,
    confirm: Option<(String, Edit)>,
}
enum Reply {
    Snapshots(Vec<native::Snapshot>),
    Imported(native::Import),
    SignedIn(auth::Token),
    Configured(String, Option<String>),
    Refreshed(Option<auth::Token>),
    Loaded(Page, bool),
    Edited,
    VideoAdded(Result<(List, std::path::PathBuf)>),
}
impl Services {
    pub(crate) fn browser_panel(&mut self, root: &mut egui::Ui) {
        #[cfg(windows)]
        {
            if self.web.open_requested {
                self.open = false;
                self.web.open_requested = false;
            }
            egui::CentralPanel::default().show_inside(root, |ui| {
                if self.web.panel(ui, self.web_service) {
                    self.tab = self.web_service;
                    self.open = true;
                }
            });
        }
        #[cfg(not(windows))]
        let _ = root;
    }
    pub(crate) fn sync_widgets(&mut self, frame: &eframe::Frame, ctx: &egui::Context, volume: f32) {
        self.embedded.sync(frame, ctx, volume);
        #[cfg(windows)]
        {
            self.youtube.discover.sync_spotify(frame, ctx);
            self.youtube.discover.sync_uploads(frame, ctx);
        }
        #[cfg(windows)]
        {
            self.spotify_player
                .sync(frame, ctx, volume, &mut self.embedded);
            self.spotify_player.sync_library(
                frame,
                ctx,
                &mut self.accounts[Service::Spotify as usize],
            );
        }
        #[cfg(windows)]
        self.importer
            .sync(frame, ctx, &mut self.accounts[Service::SoundCloud as usize]);
    }
    pub fn show(&mut self, ctx: &egui::Context) {
        self.accounts[Service::Spotify as usize].spotify_tick(ctx);
        for (i, s) in [Service::Spotify, Service::SoundCloud, Service::YouTube]
            .into_iter()
            .enumerate()
        {
            self.accounts[i].poll(s, ctx);
            if self.accounts[i].reveal && self.tab == s {
                self.open = false;
                self.web_open = false;
            }
        }
        #[cfg(windows)]
        {
            self.web.poll();
            if self.web.save_recent && self.accounts[self.web_service as usize].job.is_none() {
                self.web.save_recent = false;
                self.accounts[self.web_service as usize].pending = Some(vec![self.web.recent()]);
            }
        }
        if !self.open {
            return;
        }
        egui::Window::new("Music services")
            .vscroll(true)
            .default_size([695., 455.])
            .min_width(410.)
            .open(&mut self.open)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    for service in [Service::Spotify, Service::SoundCloud, Service::YouTube] {
                        ui.selectable_value(&mut self.tab, service, service.details().0);
                    }
                });
                ui.separator();
                ui.push_id(self.tab as usize, |ui| {
                    #[cfg(windows)]
                    {
                        if self.tab == Service::Spotify {
                            self.spotify_player.setup(ui);
                        } else if self.tab == Service::SoundCloud {
                            self.importer
                                .show(ui, &mut self.accounts[self.tab as usize]);
                        } else if self.tab == Service::YouTube
                            && ui.button("Browser playback").clicked()
                        {
                            if self.web_service != self.tab {
                                self.web = Default::default();
                            }
                            self.web_service = self.tab;
                            self.web_open = true;
                            self.web.open_requested = true;
                        }
                    }
                    self.accounts[self.tab as usize].show(self.tab, ui)
                });
            });
    }
}
fn spotify_id_path() -> std::path::PathBuf {
    crate::paths::data_dir()
        .folder
        .join("spotify-client-id.json")
}
fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|c| c.is_ascii_hexdigit())
}
impl Account {
    fn pick_playlists(&mut self, s: Service, ctx: &egui::Context) {
        if self.job.is_some() {
            return;
        }
        let filters = if s == Service::Spotify {
            &["csv", "json", "tsv", "zip"][..]
        } else {
            &["csv", "json", "tsv"][..]
        };
        if let Some(files) = rfd::FileDialog::new()
            .add_filter("Playlists", filters)
            .pick_files()
        {
            self.run(ctx, move || {
                let mut lists = vec![];
                for file in files {
                    lists.extend(native::exported(&file)?);
                }
                Ok(Reply::Snapshots(lists))
            });
        }
    }

    fn run(&mut self, ctx: &egui::Context, work: impl FnOnce() -> Result<Reply> + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        self.job = Some(rx);
        self.message.clear();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(work());
            ctx.request_repaint();
        });
    }
    fn api(&self, s: Service) -> Client {
        Client {
            service: s,
            token: self.token.clone(),
        }
    }
    fn load(&mut self, s: Service, ctx: &egui::Context, more: bool) {
        let api = self.api(s);
        let list = self.selected.clone();
        let cursor = if more {
            if list.is_some() {
                self.tracks.more.clone()
            } else {
                self.lists.more.clone()
            }
        } else {
            None
        };
        self.run(ctx, move || {
            if list.is_none() && cursor.is_none() {
                return api.catalog().map(|page| Reply::Loaded(page, false));
            }
            api.load(list.as_ref(), cursor)
                .map(|p| Reply::Loaded(p, more))
        });
    }
    fn poll(&mut self, s: Service, ctx: &egui::Context) {
        let Some(rx) = &self.job else { return };
        let reply = match rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => Err("Connection closed.".into()),
            Ok(v) => v,
        };
        self.job = None;
        self.cancel = None;
        match reply {
            Err(e) => {
                if s == Service::Spotify && self.spotify.silent && !self.signing_in {
                    self.spotify.silent = false;
                    self.token.clear();
                    self.spotify.due =
                        Some(std::time::Instant::now() + std::time::Duration::from_secs(300));
                    self.message = e;
                    return;
                }
                if self.signing_in {
                    self.signing_in = false;
                    self.token.clear();
                    if s == Service::Spotify {
                        self.spotify.silent = false;
                        self.spotify.due = None;
                        self.message =
                            format!("{e} You can import the Spotify Account Data ZIP below.");
                        return;
                    }
                }
                self.message = e;
            }
            Ok(Reply::Snapshots(lists)) => self.pending = Some(lists),
            Ok(Reply::Imported(import)) => self.ready = Some(import),

            Ok(Reply::Configured(id, saved)) => {
                self.client = id;
                if let Some(key) = saved {
                    self.spotify.refresh = Some(key);
                    self.spotify.due = Some(std::time::Instant::now());
                    ctx.request_repaint();
                }
            }
            Ok(Reply::Refreshed(None)) => {
                self.clear_spotify();
                self.message = "Spotify session expired. Sign in again.".into();
            }
            Ok(Reply::Refreshed(Some(t))) => self.accept_token(t, true, ctx),
            Ok(Reply::SignedIn(t)) => {
                if s == Service::Spotify {
                    self.accept_token(t, false, ctx);
                } else {
                    self.signing_in = true;

                    self.selected = None;
                    self.lists = Page::default();
                    self.tracks = Page::default();
                    self.token = t.access_token;
                    self.load(s, ctx, false);
                }
            }
            Ok(Reply::Loaded(page, more)) => {
                if self.signing_in && self.selected.is_none() {
                    self.signing_in = false;
                    self.reveal = !self.spotify.silent;
                    self.spotify.silent = false;
                }
                let dest = if self.selected.is_some() {
                    &mut self.tracks
                } else {
                    &mut self.lists
                };
                if more {
                    dest.songs.extend(page.songs);
                    dest.lists.extend(page.lists);
                    dest.more = page.more;
                } else {
                    *dest = page;
                }
            }
            Ok(Reply::VideoAdded(result)) => {
                self.message = match result {
                    Ok((list, path)) => {
                        if let Some(ids) = self
                            .lists
                            .lists
                            .iter_mut()
                            .find(|l| l.id == list.id)
                            .and_then(|l| l.music_ids.as_mut())
                            && let Some(id) = crate::stream::url(&path)
                                .strip_prefix("https://music-service.invalid/catalog/video/")
                        {
                            std::sync::Arc::make_mut(ids).insert(id.to_owned());
                        }
                        self.confirmed_video = Some((list.id, path));
                        format!("Added to {} · {}", s.details().0, list.name)
                    }
                    Err(error) => format!("{} could not save the song. {error}", s.details().0),
                };
                self.notice = Some(self.message.clone());
            }
            Ok(Reply::Edited) => {
                self.input.clear();
                self.tracks = Page::default();
                self.load(s, ctx, false);
                self.message = "Account updated.".into();
            }
        }
    }
    fn connect(&mut self, s: Service, ui: &mut egui::Ui) {
        let (name, setup, _) = s.details();
        ui.heading(format!("Connect {name}"));
        let managed = if s == Service::SoundCloud {
            std::env::var("RUST_PLAYER_SOUNDCLOUD_CLIENT_ID")
                .ok()
                .zip(std::env::var("RUST_PLAYER_SOUNDCLOUD_CLIENT_SECRET").ok())
                .filter(|(id, secret)| !id.trim().is_empty() && !secret.trim().is_empty())
        } else {
            None
        };
        if managed.is_none() {
            if s == Service::SoundCloud {
                ui.weak("Account sync requires a configured SoundCloud app. Public playlist links work without sign-in.");
            }
            if s == Service::YouTube {
                ui.label(
                    "Sign in to list your playlists and save songs. Search works without sign-in.",
                );
                if ui.button("Sign in with Google OAuth JSON…").clicked()
                    && let Some(file) = rfd::FileDialog::new()
                        .add_filter("Google Desktop client", &["json"])
                        .pick_file()
                {
                    use std::io::Read;
                    let mut data = Vec::new();
                    match std::fs::File::open(file)
                        .and_then(|f| f.take(65537).read_to_end(&mut data))
                        .map_err(|_| "Cannot read the selected JSON file.".to_owned())
                        .and_then(|_| auth::desktop_client(&data))
                    {
                        Ok((id, secret)) => self.login_with(s, ui, id, secret),
                        Err(error) => self.message = error,
                    }
                    return;
                }
                ui.weak("Use the downloaded Desktop client JSON or enter the fields below.");
            }
            ui.label("Use your own OAuth app. Credentials stay in memory for this session.");
            ui.hyperlink_to("App setup ↗", setup);
            ui.horizontal(|ui| {
                ui.label("Redirect URI");
                ui.monospace(auth::REDIRECT);
                if ui.button("Copy").clicked() {
                    ui.ctx().copy_text(auth::REDIRECT.into());
                }
            });
            if s == Service::YouTube {
                ui.weak("Enable YouTube Data API v3 and use a Desktop client. Only YouTube playlists and liked videos are available.");
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.client)
                    .hint_text("Client ID")
                    .desired_width(350.),
            );
            if s != Service::Spotify {
                ui.add(
                    egui::TextEdit::singleline(&mut self.secret)
                        .hint_text("Client secret")
                        .password(true)
                        .desired_width(350.),
                );
            }
        }
        if ui
            .add_enabled(
                managed.is_some()
                    || (!self.client.trim().is_empty()
                        && (s == Service::Spotify || !self.secret.trim().is_empty())),
                egui::Button::new(if s == Service::SoundCloud {
                    "Sign in with SoundCloud"
                } else {
                    "Sign in with browser"
                }),
            )
            .clicked()
        {
            let (client, secret) = managed
                .unwrap_or_else(|| (self.client.trim().to_owned(), self.secret.trim().to_owned()));
            self.login_with(s, ui, client, secret);
        }
    }
    fn begin_login(&mut self, s: Service, ui: &mut egui::Ui) {
        self.login_with(s, ui, self.client.clone(), String::new());
    }
    fn login_with(&mut self, s: Service, ui: &mut egui::Ui, client: String, secret: String) {
        match auth::Login::begin(s, client, secret) {
            Err(e) => self.message = e,
            Ok((login, url)) => {
                self.secret.clear();
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                let flag = Arc::new(AtomicBool::new(false));
                self.cancel = Some(flag.clone());
                self.run(ui.ctx(), move || login.finish(&flag).map(Reply::SignedIn));
            }
        }
    }
    fn show(&mut self, s: Service, ui: &mut egui::Ui) {
        let name = s.details().0;
        ui.horizontal(|ui| {
            if (!self.token.is_empty() || self.spotify.has_key())
                && self.job.is_none()
                && ui.button("Disconnect").clicked()
            {
                if s == Service::Spotify {
                    self.clear_spotify()
                } else {
                    *self = Self::default();
                }
            }
        });
        if let Some(msg) = &self.spotify.warning {
            ui.label(msg);
        }
        if !self.message.is_empty() {
            ui.label(&self.message);
        }
        if self.job.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                if let Some(flag) = &self.cancel {
                    ui.label("Finish sign-in in your browser.");
                    if ui.button("Cancel").clicked() {
                        flag.store(true, Ordering::Relaxed);
                        self.job = None;
                        self.cancel = None;
                    }
                } else {
                    ui.label("Updating library…");
                }
            });
            return;
        }
        if self.token.is_empty() {
            ui.add_space(8.);
            ui.heading(format!("{name} playlists"));
            if s == Service::Spotify {
                self.sign_in(ui);
                ui.weak("When you play an unmatched song, its title and artist are sent to public music catalogs to find a YouTube video. No personal key needed.");
                ui.separator();
                ui.label("Import your Spotify Account Data ZIP, Playlist JSON or CSV. No API keys needed.");

                ui.hyperlink_to(
                    "Request Spotify account data",
                    "https://www.spotify.com/account/privacy/",
                );
            } else {
                ui.label("Import a CSV or JSON export into the sidebar. No API keys needed.");
            }
            ui.weak(
if s==Service::Spotify{"Playback uses matching local or Jellyfin audio. Right-click unmatched tracks to link a file."}else{"Tracks play from matching local or Jellyfin copies. Unmatched songs stay visible."},
            );
            ui.add_space(8.);
            if ui.button("Import playlists…").clicked() {
                self.pick_playlists(s, ui.ctx());
                return;
            }
            ui.small("Include title and artist. Spotify playlist JSON and CSV with album and duration are supported.");
            if s == Service::Spotify {
                return;
            }
            ui.add_space(12.);

            ui.separator();
            egui::CollapsingHeader::new("Connect account · show playlists in sidebar")
                .default_open(
                    s == Service::YouTube
                        || (s == Service::SoundCloud
                            && std::env::var_os("RUST_PLAYER_SOUNDCLOUD_CLIENT_ID").is_some()),
                )
                .show(ui, |ui| {
                    self.connect(s, ui);
                });
            return;
        }
        if let Some((prompt, edit)) = self.confirm.take() {
            ui.heading("Confirm account change");
            ui.label(&prompt);
            ui.label(format!("This updates your {name} account."));
            if matches!(edit, Edit::Remove(_)) && s != Service::YouTube {
                ui.weak("All occurrences of this track will be removed.");
            }
            let apply = ui.button("Apply change").clicked();
            if apply {
                let api = self.api(s);
                let list = self.selected.clone().unwrap_or_default();
                let ids = self
                    .tracks
                    .songs
                    .iter()
                    .map(|t| t.id.clone())
                    .collect::<Vec<_>>();
                self.run(ui.ctx(), move || {
                    api.edit(&list, edit, &ids).map(|_| Reply::Edited)
                });
            } else if !ui.button("Cancel").clicked() {
                self.confirm = Some((prompt, edit));
            }
            return;
        }
        ui.horizontal(|ui| {
            if self.selected.is_some() && ui.button("‹ Playlists").clicked() {
                self.selected = None;
                self.filter.clear();
                self.tracks = Page::default();
                self.input.clear();
            }
            if ui.button("Refresh").clicked() {
                self.load(s, ui.ctx(), false);
            }
            ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text("Filter loaded items"));
        });
        if self.job.is_some() {
            return;
        }
        let filter = self.filter.to_lowercase();
        let Some(list) = &self.selected else {
            ui.weak("Select a playlist to import all tracks into the sidebar. Edit changes your online account.");
            let mut chosen = None;
            egui::ScrollArea::vertical()
                .max_height(340.)
                .show(ui, |ui| {
                    let liked = List {
                        name: if s == Service::YouTube {
                            "Liked music"
                        } else if s == Service::Spotify {
                            "Liked Songs"
                        } else {
                            "Liked tracks"
                        }
                        .into(),
                        ..Default::default()
                    };
                    let mut snapshot = None;
                    for (idx, l) in std::iter::once(&liked).chain(&self.lists.lists).enumerate() {
                        if !l.name.to_lowercase().contains(&filter) {
                            continue;
                        }
                        ui.push_id(idx, |ui| {
                            ui.horizontal(|ui| {
                                if ui
                                    .button("Edit")
                                    .on_hover_text("Edit this playlist on your account")
                                    .clicked()
                                {
                                    chosen = Some(l.clone());
                                }
                                if ui
                                    .add(egui::Button::new(&l.name).truncate().frame(false))
                                    .on_hover_text("Add a local copy to the sidebar")
                                    .clicked()
                                {
                                    snapshot = Some(l.clone());
                                }
                            });
                        });
                    }
                    if let Some(l) = snapshot {
                        let client = self.api(s);
                        self.run(ui.ctx(), move || {
                            client.snapshot(l).map(|p| Reply::Snapshots(vec![p]))
                        });
                    }
                });
            if chosen.is_some() {
                self.selected = chosen;
                self.filter.clear();
                self.load(s, ui.ctx(), false);
            } else if self.lists.more.is_some() && ui.button("More playlists").clicked() {
                self.load(s, ui.ctx(), true);
            }
            return;
        };
        ui.heading(&list.name);
        if ui.button("Add to sidebar").clicked() {
            let list = list.clone();
            let client = self.api(s);
            self.run(ui.ctx(), move || {
                client.snapshot(list).map(|p| Reply::Snapshots(vec![p]))
            });
            return;
        }
        let likes = list.id.is_empty();
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.input)
                    .hint_text(if s == Service::SoundCloud {
                        "Numeric SoundCloud track ID"
                    } else {
                        "Track link or ID"
                    })
                    .desired_width(260.),
            );
            let key = s.key(&self.input);
            if ui
                .add_enabled(
                    key.is_some(),
                    egui::Button::new(if likes { "Like" } else { "Add track" }),
                )
                .clicked()
                && let Some(k) = key
            {
                self.confirm = Some((
                    format!("Add {k} to {}?", list.name),
                    if likes {
                        Edit::Like(k, true)
                    } else {
                        Edit::Add(k)
                    },
                ));
            }
        });
        let songs = &self.tracks.songs;
        let visible = songs
            .iter()
            .filter(|t| {
                filter.is_empty()
                    || t.title.to_lowercase().contains(&filter)
                    || t.artist.to_lowercase().contains(&filter)
            })
            .collect::<Vec<_>>();
        ui.weak(format!("{} tracks · Account editor", visible.len()));
        egui::ScrollArea::vertical().max_height(330.).show_rows(
            ui,
            30.,
            visible.len(),
            |ui, range| {
                for i in range {
                    let t = visible[i];
                    ui.push_id(i, |ui| {
                        ui.horizontal(|ui| {
                            ui.add_enabled_ui(!t.id.is_empty(), |ui| {
                                if ui
                                    .small_button(if likes { "Unlike" } else { "Remove" })
                                    .clicked()
                                {
                                    self.confirm = Some((
                                        format!("Remove {} from {}?", t.title, list.name),
                                        if likes {
                                            Edit::Like(t.id.clone(), false)
                                        } else {
                                            Edit::Remove((*t).clone())
                                        },
                                    ));
                                }
                                if !likes && ui.small_button("Like").clicked() {
                                    self.confirm = Some((
                                        format!("Like {}?", t.title),
                                        Edit::Like(t.id.clone(), true),
                                    ));
                                }
                                if ui.small_button("Copy ID").clicked() {
                                    ui.ctx().copy_text(t.id.clone());
                                }
                            });
                            let label = if t.title.is_empty() {
                                format!("Track {}", t.id)
                            } else {
                                format!("{}  ·  {}", t.title, t.artist)
                            };
                            ui.add(egui::Label::new(&label).truncate())
                                .on_hover_text(label);
                        })
                    });
                }
            },
        );
        if self.tracks.more.is_some() && ui.button("More tracks").clicked() {
            self.load(s, ui.ctx(), true);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn spotify_diagnostics_are_specific_and_do_not_echo_responses() {
        let msg = spotify_error(
            "playlists",
            403,
            "Check settings, the user may not be registered. private@example.org",
        );
        assert!(
            msg.contains("User Management")
                && !msg.contains("private@")
                && !msg.contains("ownership")
        );
        assert!(
            spotify_error(
                "playlists",
                403,
                r#"{"error":{"message":"Insufficient client scope"}}"#
            )
            .contains("Permission missing")
        );
        assert!(spotify_error("sign-in", 400, "invalid_grant").contains("fresh sign-in"));
        assert!(spotify_error("playlists", 403, "").contains("Premium"));
        assert!(spotify_error("playlist items", 403, "").contains("collaboration"));
        assert!(spotify_error("playlists", 429, "").contains("Rate limit"));
    }
    #[test]
    fn validate_links() {
        assert_eq!(
            Service::Spotify
                .key("https://open.spotify.com/track/abc?si=xyz")
                .as_deref(),
            Some("abc")
        );
        assert_eq!(
            Service::YouTube
                .key("https://music.youtube.com/watch?v=abc_1&list=test")
                .as_deref(),
            Some("abc_1")
        );
        assert!(Service::SoundCloud.key("1/2").is_none());
        assert!(
            Service::Spotify
                .key("https://fake.invalid/track/abc")
                .is_none()
        );
    }
}
