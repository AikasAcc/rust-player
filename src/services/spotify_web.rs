//! Opt-in Windows experiment. Spotify owns sign-in and audio. Rust owns playlist order.
use eframe::egui;
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};
use wry::{
    WebContext, WebView, WebViewBuilder,
    dpi::{PhysicalPosition, PhysicalSize},
};

mod library;
mod preload;
mod selection;
const HOME: &str = "https://open.spotify.com";
const STATE: &str = concat!(include_str!("spotify_state.js"), "(false)");
const SKIP_STATE: &str = concat!(include_str!("spotify_state.js"), "(true)");
fn allowed(s: &str) -> bool {
    url::Url::parse(s).is_ok_and(|u| {
        u.scheme() == "https"
            && u.port().is_none()
            && u.username().is_empty()
            && u.password().is_none()
            && matches!(
                u.host_str(),
                Some(
                    "open.spotify.com" | "accounts.spotify.com" | "www.spotify.com" | "spotify.com"
                )
            )
    })
}
fn path(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let url = url::Url::parse(raw).ok()?;
    let (kind, id) = if url.scheme() == "spotify" {
        url.path().split_once(':')?
    } else {
        if !allowed(raw) || url.host_str() != Some("open.spotify.com") {
            return None;
        }
        let mut p = url.path().trim_matches('/');
        if p.starts_with("intl-") {
            p = p.split_once('/')?.1
        }
        p.split_once('/')?
    };
    (matches!(kind, "track" | "album" | "playlist")
        && id.len() == 22
        && id.bytes().all(|b| b.is_ascii_alphanumeric()))
    .then(|| format!("/{kind}/{id}"))
}
#[derive(Default, serde::Deserialize)]
pub(crate) struct Status {
    #[serde(default)]
    clock: Option<selection::Clock>,
    #[serde(default)]
    page_playing: bool,
    #[serde(default)]
    rejected: bool,
    #[serde(default)]
    pub position: u64,
    #[serde(default)]
    pub can_seek: bool,
    #[serde(default)]
    pub duration: u64,
    #[serde(default)]
    pub ad: bool,
    #[serde(default)]
    retry_ms: u64,
    #[serde(default)]
    pub current_id: String,
    #[serde(default)]
    pub image: String,
    #[serde(default)]
    pub volume: Option<f32>,
    signed: bool,
    login: bool,
    path: String,
    #[serde(rename = "canStart")]
    can_start: bool,
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub toggle: bool,
    pub prev: bool,
    pub next: bool,
    pub can_shuffle: bool,
    pub shuffle: bool,
}
#[derive(Default)]
pub(crate) struct Player {
    selection: selection::Selection,
    silent: Option<bool>,
    pub(crate) mute_ads: bool,
    pub(crate) skip_ads: bool,
    starting: Option<(String, Instant)>,
    retried: bool,
    reloaded: bool,
    replaced_device: bool,
    failed_target: Option<String>,
    first_position: Option<(u64, Instant)>,
    last_volume: Option<f32>,
    scan: Option<library::Scan>,
    resume_catalog: Option<library::Scan>,
    clear_lists: bool,
    view: Option<WebView>,
    pub active: bool,
    pub requested: bool,
    pub shown: bool,
    auto_hide: bool,
    pub status: Status,
    pub message: String,
    pub input: String,
    browse_track: Option<String>,
    pending: Option<(String, Instant)>,
    last_selection: Option<Instant>,
    break_ended: Option<Instant>,
    cooldown_until: Option<Instant>,
    cooldown_retried: bool,
    dispatch_delay: Duration,
    ahead: preload::Ahead,
    poll: Option<Instant>,
    response: Option<mpsc::Receiver<String>>,
    bounds: Option<[i32; 4]>,
}
impl Player {
    // A skip may arrive before the first frame creates the web player.
    // A login or a library refresh alone must not capture playback controls.
    pub(crate) fn owns_transport(&self) -> bool {
        self.active || (self.requested && !self.selection.id.is_empty())
    }

    pub(crate) fn loading_track(&self) -> bool {
        self.pending.is_some() || self.starting.is_some()
    }
    pub(crate) fn transport_playing(&self) -> bool {
        self.status.playing
            && (self.status.ad
                || self.shown
                || (self.failed_target.is_none()
                    && !self.loading_track()
                    && self.verified(&self.status)))
    }
    pub(crate) fn can_toggle(&self) -> bool {
        self.failed_target.is_some()
            || (self.status.toggle && (self.status.ad || self.shown || !self.loading_track()))
    }
    pub(crate) fn now(&self) -> Option<&Status> {
        let s = &self.status;
        (self.active
            && !self.requested
            && self.pending.is_none()
            && self.starting.is_none()
            && !s.ad
            && self.failed_target.is_none()
            && self.verified(s)
            && !s.title.is_empty()
            && (s.playing || s.toggle))
            .then_some(s)
    }
    pub fn close(&mut self) {
        *self = Self::default()
    }
    fn schedule_selection(&mut self, now: Instant) {
        // A single skip should not pay the delay needed to absorb key repeats.
        // A burst only replaces the pending target. No extra player is opened.
        let burst = self
            .last_selection
            .replace(now)
            .is_some_and(|last| now.saturating_duration_since(last) < Duration::from_millis(650));
        self.dispatch_delay = Duration::from_millis(if burst { 330 } else { 250 });
    }
    pub fn request(&mut self, link: &str) {
        let target = if link.trim().is_empty() {
            None
        } else if let Some(p) = path(link) {
            Some(p)
        } else {
            self.message = "Paste a Spotify track, album or playlist link.".into();
            return;
        };
        let natural_end = self.selection.completed && !self.shown && !self.status.ad;
        self.cooldown_retried = false;
        self.selection = target
            .as_deref()
            .and_then(|route| route.strip_prefix("/track/"))
            .map(selection::Selection::new)
            .unwrap_or_default();
        if !self.selection.id.is_empty() {
            self.schedule_selection(Instant::now());
            if natural_end {
                self.dispatch_delay = Duration::ZERO;
            }
            self.set_silent(true);
            if !natural_end
                && self.cooldown_until.is_none()
                && !self.requested
                && !self.status.ad
                && self.status.playing
                && !self.verified(&self.status)
            {
                self.pause_previous();
            }
        }
        self.last_volume = None;
        self.starting = None;
        self.retried = false;
        self.reloaded = false;
        self.replaced_device = false;
        self.failed_target = None;
        self.first_position = None;
        self.response = None;
        self.requested = true;
        self.message.clear();
        self.shown = target.is_none();
        self.auto_hide = !self.active || !self.status.signed;
        self.browse_track = None;
        self.pending = target.map(|p| (p, Instant::now()));
    }
    // Open the track for a manual save without sending a play command.
    pub(crate) fn browse_for_save(&mut self, id: &str) {
        if let Some(route) = path(&format!("spotify:track:{id}")) {
            self.request("");
            self.browse_track = Some(route);
        }
    }
    pub fn request_input(&mut self) {
        if !self.input.trim().is_empty() {
            self.request(&self.input.clone());
        }
    }
    pub(crate) fn connect_library(&mut self) {
        if self.active && self.status.signed {
            self.refresh_library();
        } else {
            self.request("");
        }
    }
    pub(crate) fn refresh_library(&mut self) {
        if self.scan.is_none() {
            self.scan = Some(library::Scan::default());
        }
    }
    pub(crate) fn refresh_button(&mut self, ui: &mut egui::Ui) {
        if self.status.signed
            && ui
                .add_enabled(self.scan.is_none(), egui::Button::new("Refresh playlists"))
                .clicked()
        {
            self.refresh_library();
        }
    }
    pub fn setup(&mut self, ui: &mut egui::Ui) {
        ui.heading("Spotify Web Player · Experimental");
        ui.weak("No API key. Sign in on Spotify. Spotify controls audio, ads and skip limits. This device remembers your login until you sign out in Spotify.");
        ui.horizontal_wrapped(|ui| {
            if ui
                .button(if self.active {
                    "Show Spotify"
                } else {
                    "Sign in to Web Player"
                })
                .clicked()
            {
                self.request("");
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.input)
                    .hint_text("Spotify track, album or playlist link")
                    .desired_width(270.),
            );
            if ui
                .add_enabled(!self.input.trim().is_empty(), egui::Button::new("Play"))
                .clicked()
            {
                self.request_input();
            }
        });
        self.refresh_button(ui);
        ui.weak("Your Spotify playlist names appear in the sidebar. Opening a playlist saves its track list on this PC.");
        if !self.message.is_empty() {
            ui.label(&self.message);
        }
        ui.separator();
    }
    pub fn command(&mut self, dir: i8) {
        if self.cooldown_until.is_some() {
            if dir == 0 {
                self.pending = None;
                self.requested = false;
                self.cooldown_retried = true;
            }
            return;
        }
        if dir == 0 {
            if self.status.ad {
                self.press("control-button-playpause", "");
                return;
            }
            if let Some(target) = self.failed_target.take() {
                self.request(&format!("{HOME}{target}"));
                return;
            }
            // An explicit pause takes precedence over any automatic retry.
            if self.requested
                || (self.loading_track() && (!self.status.playing || !self.verified(&self.status)))
            {
                return;
            }
            self.starting = None;
            self.pending = None;
            self.message.clear();
        }
        let name = match dir {
            -1 => "control-button-skip-back",
            1 => "control-button-skip-forward",
            2 => "control-button-shuffle",
            _ => "control-button-playpause",
        };
        self.press(name, "");
    }
    // Execute before the debounce interval. Recheck the live label instead of
    // toggling blindly when two skips arrive between status polls.
    fn pause_previous(&self) {
        if let Some(view) = &self.view {
            let _=view.evaluate_script(r#"
                (() => {
                  if (location.origin !== "https://open.spotify.com" ||
                      document.querySelector('[data-testid="ad-controls"],[data-testid="ad-countdown-timer"]')) return;
                  const b=document.querySelector('[data-testid="control-button-playpause"]');
                  if (b && !b.disabled && /^(pause|pausieren)\b/i.test(b.getAttribute("aria-label")||"")) b.click();
                })()
            "#);
        }
    }
    fn press(&mut self, name: &str, expected: &str) {
        // Only fixed button names and validated alphanumeric Spotify IDs enter this script.
        let script = format!(
            r#"if(location.origin==='https://open.spotify.com' && ('{expected}'==='' || (!(window.__rpRetryUntil>Date.now()) && location.pathname==='{expected}'))){{
 const root='{expected}' ? document.querySelector('[data-testid="action-bar-row"]') : document;
 const b=root?.querySelector('[data-testid="{name}"]');
 const pause=/^(pause|pausieren)\b/i.test(b?.getAttribute("aria-label")||"");
 if(b && !b.disabled && b.getAttribute('aria-disabled')!=='true' && (!'{expected}' || (!pause && b.getClientRects().length>0))) b.click();
 }}"#
        );
        if let Some(view) = &self.view {
            let _ = view.evaluate_script(&script);
        }
        self.poll = None;
    }
    pub(super) fn create(frame: &eframe::Frame, url: &str) -> Option<WebView> {
        let dir = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("Rust Player/SpotifyWeb");
        std::fs::create_dir_all(&dir).ok()?;
        let mut context = WebContext::new(Some(dir));
        let view = WebViewBuilder::new_with_web_context(&mut context)
            .with_focused(false)
            .with_initialization_script(include_str!("spotify_clock.js"))
            .with_visible(false)
            .with_devtools(false)
            .with_navigation_handler(|s| allowed(&s))
            .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
            .with_download_started_handler(|_, _| false)
            .build_as_child(frame)
            .ok()?;
        view.load_url(url).ok()?;
        Some(view)
    }
    fn update(&mut self, s: Status) {
        if s.login && !self.status.login {
            self.scan = None;
            self.resume_catalog = None;
            self.clear_lists = true;
            self.shown = true;
            self.auto_hide = true;
            self.message = "Sign in to Spotify to continue.".into();
        }
        if s.signed && self.auto_hide {
            // Login and explicit Connect refresh the catalog. A cold track
            // start must not open another Web Player using the same profile.
            if self.shown && self.browse_track.is_none() {
                self.refresh_library();
            }
            self.shown = self.browse_track.is_some();
            self.auto_hide = false;
            self.message.clear();
            if let Some((p, t)) = &mut self.pending {
                *t = Instant::now();
                if !s.path.ends_with(p.as_str())
                    && let Some(view) = &self.view
                {
                    let _ = view.load_url(&format!("{HOME}{p}"));
                }
            }
        }
        if let Some((p, _)) = &self.pending
            && s.signed
            && !self.requested
            && !self.status.ad
            && !self.waiting_for_music()
            && !self.selection.settling()
            && !s.rejected
            && !s.ad
            && s.can_start
            && (!self.selection.resumed || !s.page_playing || self.verified(&s))
            && (s.path == *p || (s.path.starts_with("/intl-") && s.path.ends_with(p.as_str())))
            && path(&format!("{HOME}{}", s.path)).as_ref() == Some(p)
        {
            let safe = if s
                .path
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/-".contains(&b))
            {
                Some(s.path.as_str())
            } else {
                None
            };
            if let Some(expected) = safe {
                let already_playing = s.playing
                    && !s.current_id.is_empty()
                    && p.strip_prefix("/track/") == Some(s.current_id.as_str());
                if !already_playing {
                    self.press("play-button", expected);
                }
                self.starting = expected
                    .rsplit_once("/track/")
                    .map(|(_, id)| (id.into(), Instant::now()));
                self.pending = None;
                self.message = "Starting Spotify…".into();
            }
        }
        if s.playing
            && !s.ad
            && !s.rejected
            && self.status.current_id == s.current_id
            && s.position > self.status.position
            && self
                .failed_target
                .as_deref()
                .and_then(|p| p.strip_prefix("/track/"))
                == Some(&s.current_id)
            && s.position > 0
        {
            self.failed_target = None;
            self.message.clear();
        }
        if s.playing && self.starting.is_none() && self.message == "Starting Spotify…" {
            self.message.clear();
        }
        self.status = s;
    }
    pub(super) fn browser_pid(&self) -> Option<u32> {
        use wry::WebViewExtWindows;
        let mut pid = 0;
        // The WebView is alive on its owning UI thread during this call.
        unsafe {
            self.view
                .as_ref()?
                .webview()
                .BrowserProcessId(&mut pid)
                .ok()?
        };
        (pid != 0).then_some(pid)
    }
    pub(super) fn apply_volume(&mut self, level: f32) {
        let level = level.clamp(0., 1.);
        if self.last_volume == Some(level) {
            return;
        }
        if let Some(v) = &self.view {
            let _ = v.evaluate_script(&format!(
                "{}({level})",
                include_str!("spotify_volume.js").trim()
            ));
            self.last_volume = Some(level);
        }
    }
    fn sync_start(&mut self, s: &Status, host: &super::embedded::Embedded) {
        if s.ad || s.login || self.waiting_for_music() {
            if let Some((_, t)) = self.starting.as_mut() {
                *t = Instant::now();
            }
            if let Some((_, t)) = self.pending.as_mut() {
                *t = Instant::now();
            }
            self.first_position = None;
            return;
        }
        let Some((id, t)) = &self.starting else {
            return;
        };
        let matches = s.current_id == *id;
        if matches && s.playing && !s.rejected {
            let (first, since) = *self
                .first_position
                .get_or_insert_with(|| (s.position, Instant::now()));
            let expected = host.duration.as_millis() as u64;
            let reliable = s.clock.as_ref().is_none_or(|c| {
                c.running && (expected == 0 || c.duration.abs_diff(expected) <= 1800)
            });
            // The UI can briefly carry over the preceding track's last tick.
            // A jump to a cached value must not release the mute gate.
            let delta = s.position.saturating_sub(first);
            let elapsed = since.elapsed().as_millis() as u64;
            if s.position < first || delta > elapsed + 1200 {
                self.first_position = Some((s.position, Instant::now()));
            } else if reliable && delta >= 400 && elapsed >= 350 {
                self.starting = None;
                self.first_position = None;
                self.message.clear();
            }
            return;
        }
        self.first_position = None;
        // A previous song can still report playing while the target page loads.
        if !self.retried
            && !self.selection.settling()
            && !s.rejected
            && !s.page_playing
            && !self.status.ad
            && s.signed
            && s.can_start
            && t.elapsed() >= Duration::from_millis(1200)
            && path(&format!("{HOME}{}", s.path)).as_deref() == Some(&format!("/track/{id}"))
            && s.path
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/-".contains(&b))
        {
            self.retried = true;
            self.press("play-button", &s.path);
        }
    }

    fn check_start_timeout(&mut self) {
        if self.status.ad
            || self.waiting_for_music()
            || self.status.login
            || self.requested
            || self.selection.settling()
        {
            return;
        }
        let target = if let Some((id, t)) = &self.starting {
            // The Web Player can publish a frozen 0:05 while transferring
            // playback. Give a fresh device time to produce a real tick.
            let grace = if self.replaced_device && self.status.current_id == *id {
                13
            } else {
                6
            };
            if t.elapsed() < Duration::from_secs(grace) {
                return;
            }
            format!("/track/{id}")
        } else if let Some((target, t)) = &self.pending {
            if t.elapsed() < Duration::from_secs(9) {
                return;
            }
            target.clone()
        } else {
            return;
        };
        self.starting = None;
        self.pending = None;
        self.first_position = None;
        self.response = None;
        self.poll = None;
        // A document reload after an ad can re-enter the break. Give the
        // current track page one pause/play cycle, then leave control to Retry.
        if !self.shown
            && self
                .break_ended
                .is_some_and(|at| at.elapsed() < Duration::from_secs(30))
            && target.strip_prefix("/track/") == Some(self.selection.id.as_str())
            && path(&format!("{HOME}{}", self.status.path)).as_ref() == Some(&target)
        {
            self.pause_previous();
            if self.selection.page_retry {
                self.failed_target = Some(target);
                self.message =
                    "Spotify did not resume after the ad. Retry the selected song.".into();
            } else {
                self.selection.page_retry = true;
                self.selection.resumed = true;
                self.retried = false;
                self.pending = Some((target, Instant::now()));
                self.message = "Resuming Spotify…".into();
            }
            return;
        }
        if !self.shown && !self.reloaded && target.starts_with("/track/") {
            self.reloaded = true;
            self.retried = false;
            self.last_volume = None;
            self.message = "Retrying Spotify…".into();
            self.pending = Some((target.clone(), Instant::now()));
            if let Some(view) = &self.view {
                self.pause_previous();
                let _ = view.load_url(&format!("{HOME}{target}"));
            }
        } else if !self.shown
            && !self.replaced_device
            && self.view.is_some()
            && target.starts_with("/track/")
        {
            self.reconnect(target);
        } else {
            self.pause_previous();
            self.failed_target = Some(target);
            self.message =
                "Spotify did not start. Retry or open Show Spotify to check playback.".into();
        }
    }
    fn reconnect(&mut self, target: String) {
        self.ahead = Default::default();
        self.starting = None;
        self.first_position = None;
        self.response = None;
        self.poll = None;
        self.reloaded = true;
        // A disabled or stale device may still report the right URI with
        // a frozen position. Drop just the child WebView once per command.
        self.replaced_device = true;
        self.pending = Some((target, Instant::now()));
        self.view = None;
        self.bounds = None;
        self.silent = None;
        self.status = Status::default();
        self.last_volume = None;
        self.retried = false;
        self.requested = true;
        self.message = "Reconnecting Spotify…".into();
    }
    pub(super) fn retry_button(&mut self, ui: &mut egui::Ui) {
        if self.failed_target.is_some() && ui.small_button("Retry").clicked() {
            self.command(0);
        }
    }
    // Keep only the latest queue selection. Never catch up on missed skips.
    fn wait_for_cooldown(&mut self, now: Instant) -> bool {
        let Some(until) = self.cooldown_until else {
            return false;
        };
        let left = until.saturating_duration_since(now);
        if !left.is_zero() {
            self.message = format!("Spotify rate limit · {}s", left.as_millis().div_ceil(1000));
            return true;
        }
        self.cooldown_until = None;
        self.message.clear();
        self.poll = None;
        if self.selection.id.is_empty() || self.selection.completed {
            return false;
        }
        let target = format!("/track/{}", self.selection.id);
        if self.cooldown_retried {
            self.failed_target = Some(target);
            self.pending = None;
            self.requested = false;
            self.message = "Spotify paused. Retry the selected song.".into();
            return false;
        }
        self.cooldown_retried = true;
        self.selection = selection::Selection::new(&self.selection.id);
        self.selection.page_retry = true;
        self.retried = true;
        self.reloaded = true;
        self.replaced_device = true;
        self.break_ended = None;
        self.failed_target = None;
        self.requested = path(&format!("{HOME}{}", self.status.path)).as_ref() != Some(&target);
        self.pending = Some((target, now));
        false
    }

    pub(super) fn sync(
        &mut self,
        frame: &eframe::Frame,
        ctx: &egui::Context,
        volume: f32,
        host: &mut super::embedded::Embedded,
    ) {
        if self.wait_for_cooldown(Instant::now()) {
            ctx.request_repaint_after(Duration::from_secs(1));
            return;
        }
        // Coalesce rapid skips. During a break the latest selection waits
        // for the original web player to finish before navigating.
        if self.requested
            && self.active
            && !self.selection.id.is_empty()
            && let Some((_, at)) = &self.pending
            && at.elapsed() < self.dispatch_delay
            && !self.status.ad
        {
            ctx.request_repaint_after(self.dispatch_delay.saturating_sub(at.elapsed()));
            return;
        }
        if self.requested
            && !(self.active
                && (self.status.ad || self.waiting_for_music())
                && self.pending.is_some())
        {
            self.requested = false;
            if let Some((_, at)) = &mut self.pending {
                *at = Instant::now();
            }
            let route = self
                .browse_track
                .as_ref()
                .or_else(|| self.pending.as_ref().map(|(p, _)| p));
            let dest = route.map_or_else(|| HOME.to_owned(), |p| format!("{HOME}{p}"));
            self.response = None;
            self.poll = None;
            let reuse = self.status.signed && !self.status.login && !self.selection.id.is_empty();
            let ahead = std::mem::take(&mut self.ahead);
            self.status = Status::default();
            if let Some(v) = &self.view {
                let current = v.url().ok().and_then(|url| path(&url));
                let prepared = ahead.matches(route.map(String::as_str), current.as_deref());
                let routed = if prepared {
                    // Still require a fresh signed-in status and the matching
                    // visible play button before dispatching the play command.
                    true
                } else if reuse
                    && current.as_deref().is_some_and(|p| p.starts_with("/track/"))
                    && current.as_ref() != route
                    && let Some(route) = route
                {
                    // Same document keeps the device, volume and media session.
                    preload::navigate(v, route, false)
                } else {
                    false
                };
                if !routed
                    && route.is_some()
                    && (current.as_ref() != route || self.pending.is_some())
                    && v.load_url(&dest).is_err()
                {
                    self.message = "Could not load Spotify.".into();
                }
            } else if !crate::credentials::sandboxed() {
                self.view = Self::create(frame, &dest);
            }
            self.active = self.view.is_some();
            self.set_silent(!self.selection.id.is_empty() || volume == 0.);
            if !self.active {
                self.message = "Spotify Web Player could not start. Check WebView2.".into();
                self.shown = false;
                if host.spotify {
                    host.close();
                }
            }
        }
        if !self.active {
            return;
        }
        if let Some(rx) = &self.response
            && let Ok(json) = rx.try_recv()
        {
            self.response = None;
            if let Ok(mut s) = serde_json::from_str::<Status>(&json) {
                if s.retry_ms > 0
                    && host.spotify
                    && !self.selection.id.is_empty()
                    && !self.selection.completed
                    && !s.login
                    && !(s.playing && self.verified(&s) && !s.rejected && !s.ad)
                {
                    let now = Instant::now();
                    self.cooldown_until =
                        Some(now + Duration::from_millis(s.retry_ms.min(86_400_000)));
                    self.starting = None;
                    self.first_position = None;
                    self.set_silent(true);
                    host.playing = false;
                    self.status = s;
                    self.wait_for_cooldown(now);
                    ctx.request_repaint_after(Duration::from_secs(1));
                    return;
                }
                let was_requested = self.requested;
                self.gate(&mut s, host);
                // Recovery may have replaced the selection or even its WebView.
                // Never feed an old page snapshot into the new request.
                if self.requested && !was_requested {
                    ctx.request_repaint();
                    return;
                }
                if self.selection.completed {
                    self.set_silent(true);
                    self.status = s;
                    return;
                }
                if s.volume.is_some_and(|v| (v - volume).abs() > 0.001) {
                    self.last_volume = None;
                }
                self.apply_volume(volume);
                self.sync_start(&s, host);
                if host.spotify
                    && (self.loading_track()
                        || self.failed_target.is_some()
                        || !self.verified(&s)
                        || s.ad)
                {
                    host.playing = false;
                } else if host.spotify {
                    let playing = s.playing && !s.ad;
                    host.spotify_progress(
                        Duration::from_millis(s.position),
                        if s.duration > 0 {
                            Duration::from_millis(s.duration)
                        } else {
                            host.duration
                        },
                        playing,
                    );
                }
                self.update(s)
            }
        }
        self.check_start_timeout();
        let near_end = self.near_track_end(host);
        if !self.selection.completed
            && self.failed_target.is_none()
            && !self.requested
            && near_end.is_some_and(|left| left <= Duration::from_millis(80))
        {
            self.selection.completed = true;
            self.pause_previous();
            ctx.request_repaint();
        }
        let silent = self.selection.completed
            || volume == 0.
            || if self.status.ad {
                self.mute_ads
            } else {
                !self.shown
                    && (self.loading_track()
                        || self.failed_target.is_some()
                        || self.waiting_for_music()
                        || near_end.is_some_and(|left| left <= Duration::from_millis(80))
                        || !self.verified(&self.status))
            };
        self.set_silent(silent);
        self.apply_volume(volume);
        let Some(v) = &self.view else { return };
        if !self.status.ad
            && self.verified(&self.status)
            && self.status.can_seek
            && self.pending.is_none()
            && self.starting.is_none()
            && self.status.duration > 0
            && let Some(position) = host.spotify_seek.take()
        {
            self.selection.seek();
            let ratio =
                (position.as_secs_f64() * 1000. / self.status.duration as f64).clamp(0., 1.);
            let _ = v.evaluate_script(&format!(
                "{}({ratio})",
                include_str!("spotify_seek.js").trim()
            ));
        }
        let interval = Duration::from_millis(if near_end.is_some() {
            35
        } else if self.pending.is_some() || self.starting.is_some() {
            90
        } else if host.spotify && self.status.ad {
            150
        } else if host.spotify {
            300
        } else {
            650
        });
        if self.poll.is_none_or(|t| {
            t.elapsed() >= interval
                && (self.response.is_none() || t.elapsed() > Duration::from_secs(2))
        }) {
            let (tx, rx) = mpsc::channel();
            let wake = ctx.clone();
            let script = if self.skip_ads { SKIP_STATE } else { STATE };
            if v.url()
                .is_ok_and(|url| url.starts_with("https://open.spotify.com/"))
                && v.evaluate_script_with_callback(script, move |json| {
                    let _ = tx.send(json);
                    wake.request_repaint();
                })
                .is_ok()
            {
                self.response = Some(rx);
            }
            self.poll = Some(Instant::now());
        }
        if let Some(left) = near_end {
            ctx.request_repaint_after(
                left.saturating_sub(Duration::from_millis(80))
                    .clamp(Duration::from_millis(12), interval),
            );
        } else if host.spotify && host.playing && ctx.input(|i| i.focused) {
            ctx.request_repaint_after(Duration::from_millis(50));
        } else {
            ctx.request_repaint_after(interval);
        }
        let mut area = None;
        if self.shown && ctx.input(|i| i.viewport().visible() != Some(false)) {
            let mut open = true;
            egui::Window::new("Spotify · Web Player")
                .open(&mut open)
                .collapsible(false)
                .default_size([900., 540.])
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        if ui.button("Hide Spotify").clicked() {
                            self.shown = false;
                        }
                        if self.browse_track.is_some() {
                            ui.label("Use Spotify’s ••• menu → Add to playlist.");
                        }
                        ui.weak(
                            v.url()
                                .ok()
                                .and_then(|u| {
                                    url::Url::parse(&u).ok()?.host_str().map(str::to_owned)
                                })
                                .unwrap_or_default(),
                        );
                    });
                    let r = ui
                        .allocate_space(ui.available_size())
                        .1
                        .intersect(ui.clip_rect());
                    if r.is_positive() {
                        area = Some(
                            [r.left(), r.top(), r.width(), r.height()]
                                .map(|n| (n * ctx.pixels_per_point()).round() as i32),
                        );
                    }
                });
            self.shown &= open;
            if !self.shown
                && self.browse_track.take().is_some()
                && self.status.signed
                && self.scan.is_none()
            {
                self.scan = Some(library::Scan::default());
            }
        }
        // Keep a desktop viewport so the responsive player retains its volume slider.
        // The WebView is a child, clipped by the Rust Player window.
        // This off-screen WebView remains the active audio device. Keep
        // its normal memory budget during track changes.
        let area = area.or(Some([-1400, 0, 1200, 780]));
        if area != self.bounds {
            if let Some([x, y, w, h]) = area {
                let _ = v.set_bounds(wry::Rect {
                    position: PhysicalPosition::new(x, y).into(),
                    size: PhysicalSize::new(w as u32, h as u32).into(),
                });
            }
            let _ = v.set_visible(true);
            self.bounds = area;
        }
    }
}
impl crate::Player {
    pub(crate) fn follow_spotify(&mut self, ctx: &egui::Context) {
        if self.dialogs.services.spotify_player.selection.completed {
            if self.dialogs.services.spotify_player.selection.take_end()
                && self.dialogs.services.embedded.spotify
            {
                self.dialogs.services.embedded.ended = true;
            }
            return;
        }
        let web = &self.dialogs.services.spotify_player;
        let s = &web.status;
        if !web.active
            || web.requested
            || web.pending.is_some()
            || web.starting.is_some()
            || !s.signed
            || !s.playing
            || s.ad
            || s.title.is_empty()
            || s.current_id.len() != 22
            || !s.current_id.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            return;
        }
        let current = self.dialogs.services.embedded.row;
        let matches = |id| {
            self.video_path(id)
                .and_then(super::native::spotify_track)
                .as_ref()
                == Some(&s.current_id)
        };
        if current.is_some_and(matches) {
            return;
        }
        let anchor = self.spotify_queue_row();
        if anchor.is_some() && !self.dialogs.services.spotify_player.shown {
            return;
        }
        let found = anchor.or(current).and_then(|id| {
            [1, -1]
                .into_iter()
                .filter_map(|step| self.adjacent_embed_track(id, step))
                .find(|&next| matches(next))
        });
        let id = found.unwrap_or_else(|| crate::TrackId(rand::random()));
        let detached = found.is_none().then(|| {
            let mut url = format!("https://music-service.invalid/spotify/web/{}", s.current_id);
            if let Some(hash) = s
                .image
                .strip_prefix("https://i.scdn.co/image/")
                .filter(|h| h.len() == 40 && h.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                url.push_str("?art=");
                url.push_str(hash);
            }
            crate::stream::media_entry(
                &url,
                &crate::stream::MediaTrack {
                    title: s.title.clone(),
                    artist: s.artist.clone(),
                    duration: (s.duration > 0).then(|| Duration::from_millis(s.duration)),
                    ..Default::default()
                },
            )
        });
        let position = Duration::from_millis(s.position);
        let duration = Duration::from_millis(s.duration);
        self.account_audio(true);
        let host = &mut self.dialogs.services.embedded;
        host.close();
        host.spotify = true;
        host.row = Some(id);
        host.detached_path = detached;
        host.spotify_anchor = found.or(anchor);
        host.spotify_progress(position, duration, true);
        if let Some(cursor) = self.order.iter().position(|item| *item == id) {
            self.cursor = cursor;
        }
        self.update_embedded_metadata(id, ctx);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn links() {
        let id = "0VjIjW4GlUZAMYd2vXMi3b";
        assert_eq!(
            path(&format!("{HOME}/intl-de/track/{id}?si=xyz")),
            Some(format!("/track/{id}"))
        );
        assert_eq!(
            path(&format!("spotify:playlist:{id}")),
            Some(format!("/playlist/{id}"))
        );
        for bad in [
            "https://open.spotify.com.evil.test",
            "http://accounts.spotify.com",
            "https://open.spotify.com@evil.test",
            "file:///tmp/test",
        ] {
            assert!(!allowed(bad))
        }
        assert!(path(&format!("{HOME}/track/{id}'")).is_none());
    }
    #[test]
    fn saving_does_not_request_playback() {
        let mut p = Player::default();
        p.browse_for_save("bad");
        assert!(!p.requested);
        p.browse_for_save("0VjIjW4GlUZAMYd2vXMi3b");
        p.update(Status {
            signed: true,
            ..Default::default()
        });
        assert!(p.shown && p.browse_track.is_some() && p.pending.is_none());
    }
    #[test]
    fn direct_start_does_not_open_a_second_web_player() {
        let mut p = Player::default();
        p.request(&format!("spotify:track:{}", "A".repeat(22)));
        p.update(Status {
            signed: true,
            ..Default::default()
        });
        assert!(p.scan.is_none() && !p.shown);
        assert!(p.pending.is_some());
    }
    #[test]
    fn play_retries_the_selected_track_instead_of_toggling_radio() {
        let target = format!("/track/{}", "A".repeat(22));
        let mut p = Player {
            failed_target: Some(target.clone()),
            status: Status {
                playing: true,
                current_id: "B".repeat(22),
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(!p.transport_playing() && p.can_toggle());
        p.command(0);
        assert_eq!(p.pending.unwrap().0, target);
    }
    #[test]
    fn hide_only_after_login() {
        let mut p = Player::default();
        p.request("");
        p.update(Status {
            login: true,
            ..Default::default()
        });
        assert!(p.shown);
        p.update(Status {
            signed: true,
            ..Default::default()
        });
        assert!(!p.shown);
        assert!(p.scan.is_some());
        p.shown = true;
        p.update(Status {
            signed: true,
            ..Default::default()
        });
        assert!(p.shown);
    }

    #[test]
    fn spotify_progress_excludes_skipped_time_and_pauses() {
        let mut host = crate::services::embedded::Embedded::default();
        host.spotify = true;
        let duration = Duration::from_secs(300);
        let sec = Duration::from_secs;
        host.spotify_progress(sec(1), duration, true);
        host.spotify_progress(sec(2), duration, true);
        host.seek(sec(3));
        assert_eq!(host.spotify_seek.get(), Some(sec(3)));
        host.spotify_progress(sec(3), duration, true);
        host.spotify_progress(sec(180), duration, true);
        host.spotify_progress(sec(181), duration, false);
        host.spotify_progress(sec(182), duration, true);
        assert_eq!(host.listened, sec(1));
    }

    #[test]
    fn spotify_follows_actual_song_and_ignores_ads() {
        let mut test = crate::ui_tests::TestPlayer::with_library(|_| {});
        let ctx = test.harness.ctx.clone();
        let p = test.player();
        let web = &mut p.dialogs.services.spotify_player;
        web.active = true;
        web.status = Status {
            signed: true,
            playing: true,
            title: "Actual".into(),
            artist: "Test artist".into(),
            current_id: "0VjIjW4GlUZAMYd2vXMi3b".into(),
            duration: 200000,
            ..Default::default()
        };
        p.follow_spotify(&ctx);
        let id = p.dialogs.services.embedded.row.unwrap();
        assert_eq!(
            crate::stream::media(p.video_path(id).unwrap())
                .unwrap()
                .title,
            "Actual"
        );
        p.follow_spotify(&ctx);
        assert_eq!(p.dialogs.services.embedded.row, Some(id));
        let status = &mut p.dialogs.services.spotify_player.status;
        status.current_id = "A".repeat(22);
        status.ad = true;
        p.follow_spotify(&ctx);
        assert_eq!(p.dialogs.services.embedded.row, Some(id));
        p.dialogs.services.spotify_player.status.ad = false;
        p.follow_spotify(&ctx);
        assert_ne!(p.dialogs.services.embedded.row, Some(id));
    }
    #[test]
    fn spotify_delayed_metadata_does_not_replace_the_requested_song() {
        let mut web = Player {
            active: true,
            starting: Some(("A".repeat(22), Instant::now())),
            ..Default::default()
        };
        let mut host = super::super::embedded::Embedded::default();
        host.tags = Some(crate::library::Media {
            title: "Mount Sinai".into(),
            ..Default::default()
        });
        let mut s = Status {
            playing: true,
            signed: true,
            title: "Old".into(),
            current_id: "B".repeat(22),
            ..Default::default()
        };
        web.sync_start(&s, &host);
        assert!(web.loading_track());
        s.current_id.clear();
        s.title = "Mount Sinai".into();
        web.sync_start(&s, &host);
        assert!(web.loading_track());
        s.position = 500;
        web.sync_start(&s, &host);
        assert!(
            web.loading_track(),
            "title alone must not confirm a recording"
        );
        s.current_id = "A".repeat(22);
        web.sync_start(&s, &host);
        s.position = 4999;
        web.sync_start(&s, &host);
        assert!(web.loading_track(), "cached timestamps are not playback");
        web.first_position = Some((500, Instant::now() - Duration::from_millis(500)));
        s.position = 1000;
        web.sync_start(&s, &host);
        web.update(s);
        assert!(!web.loading_track());
        assert_eq!(web.now().unwrap().title, "Mount Sinai");
    }
    #[test]
    fn stalled_start_retries_once_and_never_resumes_an_abandoned_request() {
        let mut web = Player::default();
        let host = super::super::embedded::Embedded::default();
        let id = "A".repeat(22);
        let target = format!("/track/{id}");
        let mut s = Status {
            signed: true,
            can_start: true,
            path: target.clone(),
            playing: true,
            current_id: "B".repeat(22),
            ..Default::default()
        };
        web.starting = Some((id.clone(), Instant::now() - Duration::from_secs(2)));
        web.sync_start(&s, &host);
        assert!(web.retried);
        s.current_id = id.clone();
        web.sync_start(&s, &host);
        web.starting = Some((id.clone(), Instant::now() - Duration::from_secs(7)));
        web.sync_start(&s, &host);
        web.check_start_timeout();
        assert_eq!(web.pending.as_ref().unwrap().0, target);
        assert!(web.reloaded);
        web.pending.as_mut().unwrap().1 = Instant::now() - Duration::from_secs(10);
        web.check_start_timeout();
        assert_eq!(web.failed_target.as_deref(), Some(target.as_str()));
        web.request(&format!("{HOME}/track/{}", "C".repeat(22)));
        assert!(web.failed_target.is_none());
        assert!(!web.reloaded);
        web.update(s);
        assert!(web.pending.as_ref().unwrap().0.ends_with("CCC"));
    }
    #[test]
    fn reconnect_with_frozen_progress_waits_but_never_confirms_or_loops() {
        let id = "A".repeat(22);
        let mut web = Player {
            starting: Some((id.clone(), Instant::now() - Duration::from_secs(7))),
            status: Status {
                current_id: id.clone(),
                playing: true,
                position: 4999,
                ..Default::default()
            },
            reloaded: true,
            replaced_device: true,
            ..Default::default()
        };
        web.check_start_timeout();
        assert!(web.loading_track() && web.now().is_none());
        web.starting = Some((id, Instant::now() - Duration::from_secs(14)));
        web.check_start_timeout();
        assert!(!web.loading_track() && web.failed_target.is_some());
    }
    #[test]
    fn spotify_explicit_pause_and_ads_cancel_or_defer_retries() {
        let mut web = Player::default();
        let host = super::super::embedded::Embedded::default();
        web.starting = Some(("A".repeat(22), Instant::now() - Duration::from_secs(10)));
        web.sync_start(
            &Status {
                ad: true,
                ..Default::default()
            },
            &host,
        );
        web.check_start_timeout();
        assert!(!web.reloaded);
        web.status.playing = true;
        web.command(0);
        assert!(!web.loading_track());
    }
    #[test]
    fn single_skip_is_fast_and_a_burst_keeps_only_the_last_request() {
        let mut p = Player::default();
        let now = Instant::now();
        p.schedule_selection(now);
        assert_eq!(p.dispatch_delay, Duration::from_millis(250));
        p.schedule_selection(now + Duration::from_millis(80));
        assert_eq!(p.dispatch_delay, Duration::from_millis(330));
        p.schedule_selection(now + Duration::from_secs(2));
        assert_eq!(p.dispatch_delay, Duration::from_millis(250));
        for n in 0..20 {
            p.request(&format!("spotify:track:{n:022}"));
        }
        assert_eq!(p.pending.unwrap().0, format!("/track/{:022}", 19));
    }
    #[test]
    fn spotify_skip_and_shuffle_follow_the_native_order() {
        use crate::taskbar::Command;
        let mut t = crate::ui_tests::TestPlayer::with_library(|l| {
            l.shuffle = false;
            for n in 0..4 {
                l.playlists[0].tracks.push(crate::stream::media_entry(
                    &format!("https://music-service.invalid/spotify/web/{n:022}"),
                    &crate::stream::MediaTrack {
                        title: format!("Track {n}"),
                        duration: Some(Duration::from_secs(175)),
                        ..Default::default()
                    },
                ));
            }
            l.rebuild_locations();
        });
        let ctx = t.harness.ctx.clone();
        let p = t.player();
        p.dialogs.services.spotify_player.active = true;
        let first = p.library.track_id((0, 0)).unwrap();
        p.start(first, &ctx);
        assert_eq!(
            p.dialogs.services.embedded.duration,
            Duration::from_secs(175)
        );
        let next = p.adjacent_embed_track(first, 1).unwrap();
        p.run_transport_command(Command::Next, &ctx);
        assert_eq!(p.dialogs.services.embedded.row, Some(next));
        p.run_transport_command(Command::Previous, &ctx);
        assert_eq!(p.dialogs.services.embedded.row, Some(first));
        p.run_transport_command(Command::Shuffle, &ctx);
        assert!(p.taskbar_buttons().shuffle);
        let order = p.order.clone();
        for &id in order.iter().skip(1) {
            p.run_transport_command(Command::Next, &ctx);
            assert_eq!(p.dialogs.services.embedded.row, Some(id));
            assert_eq!(p.order, order);
        }
        assert!(!p.taskbar_buttons().next);
        p.run_transport_command(Command::Next, &ctx);
        assert_eq!(p.dialogs.services.embedded.row, order.last().copied());
        let web = &mut p.dialogs.services.spotify_player;
        web.requested = false;
        web.pending = None;
        web.status = Status {
            playing: true,
            signed: true,
            current_id: "Z".repeat(22),
            title: "Another song".into(),
            ..Default::default()
        };
        p.follow_spotify(&ctx);
        assert_eq!(p.dialogs.services.embedded.row, order.last().copied());
        assert_eq!(p.spotify_queue_row(), order.last().copied());
        p.run_transport_command(Command::Previous, &ctx);
        assert_eq!(p.dialogs.services.embedded.row, Some(order[2]));
    }
    #[test]
    fn edited_order_and_cold_skips_stay_in_rust() {
        use crate::taskbar::Command;
        let mut test = crate::ui_tests::TestPlayer::with_library(|l| {
            l.shuffle = false;
            for n in 0..4 {
                l.playlists[0].tracks.push(crate::stream::media_entry(
                    &format!("https://music-service.invalid/spotify/web/{n:022}"),
                    &crate::stream::MediaTrack {
                        title: format!("Track {n}"),
                        ..Default::default()
                    },
                ));
            }
            l.playlists[0].tracks.push("local.mp3".into());
            l.rebuild_locations();
        });
        let ctx = test.harness.ctx.clone();
        let p = test.player();
        let ids = p.library.playlists[0].ids.clone();
        p.start(ids[0], &ctx);
        p.order = vec![ids[0], ids[3], ids[1]];
        p.cursor = 0;
        p.queue_order_edited = true;
        for i in [3, 1] {
            p.run_transport_command(Command::Next, &ctx);
            assert_eq!(p.spotify_queue_row(), Some(ids[i]));
        }
        assert!(!p.taskbar_buttons().next);
        p.library.repeat = crate::gapless_ui::Repeat::All;
        assert!(p.taskbar_buttons().next);
        p.run_transport_command(Command::Next, &ctx);
        assert_eq!(p.spotify_queue_row(), Some(ids[0]));
        p.run_transport_command(Command::Previous, &ctx);
        assert_eq!(p.spotify_queue_row(), Some(ids[0]));
        assert!(p.dialogs.services.spotify_player.requested);
        p.start(ids[4], &ctx);
        assert!(!p.dialogs.services.spotify_player.requested);
    }
    #[test]
    fn spotify_transport_yields_to_local_tracks() {
        let mut test = crate::ui_tests::TestPlayer::with_library(|l| {
            let list = &mut l.playlists[0];
            list.tracks.push(crate::stream::media_entry(
                "https://music-service.invalid/spotify/track/0VjIjW4GlUZAMYd2vXMi3b",
                &crate::stream::MediaTrack {
                    title: "Test".into(),
                    ..Default::default()
                },
            ));
            list.tracks.push("local.mp3".into());
            l.rebuild_locations();
        });
        let ctx = test.harness.ctx.clone();
        let p = test.player();
        let remote = p.library.track_id((0, 0)).unwrap();
        let local = p.library.track_id((0, 1)).unwrap();
        let web = &mut p.dialogs.services.spotify_player;
        web.active = true;
        web.status = Status {
            signed: true,
            playing: true,
            toggle: true,
            next: true,
            ..Default::default()
        };
        let buttons = p.taskbar_buttons();
        assert!(buttons.can_play && buttons.playing && buttons.next && !buttons.previous);
        p.start(remote, &ctx);
        assert!(p.dialogs.services.spotify_player.requested);
        assert!(!p.dialogs.services.spotify_player.shown);
        p.start(local, &ctx);
        assert!(!p.dialogs.services.spotify_player.active);
        assert!(!p.dialogs.services.spotify_player.requested);
    }
}
