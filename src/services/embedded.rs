//! The native transport controls provider widgets via their public APIs.
use eframe::egui;
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};
#[cfg(not(windows))]
#[path = "video_linux.rs"]
mod linux;
#[cfg(not(windows))]
use linux::WebView;
#[cfg(windows)]
use wry::{
    WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows,
    dpi::{PhysicalPosition, PhysicalSize},
};
// Hint only. Never suspend the WebView: it may be the active audio source.
#[cfg(windows)]
pub(super) fn memory_hint(view: &WebView, background: bool) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
        ICoreWebView2_19,
    };
    use windows_core::Interface;
    use wry::WebViewExtWindows;
    if let Ok(core) = view.webview().cast::<ICoreWebView2_19>() {
        let level = if background {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
        } else {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
        };
        // SAFETY: the live child view and this COM call share the UI thread.
        unsafe {
            let _ = core.SetMemoryUsageTargetLevel(level);
        }
    }
}
const SHELL: &str = "https://rust-player.localhost/";

// WebView2 is a native child HWND. egui cannot paint or receive clicks over it.
// Cut out floating UI in child-local physical pixels without resizing the iframe.
#[cfg(windows)]
pub(super) fn video_cutouts(ctx: &egui::Context, [x, y, w, h]: [i32; 4]) -> Vec<[i32; 4]> {
    let scale = ctx.pixels_per_point();
    ctx.memory(|memory| {
        memory
            .layer_ids()
            .filter(|layer| {
                matches!(
                    layer.order,
                    egui::Order::Middle | egui::Order::Foreground | egui::Order::Tooltip
                ) && memory.areas().is_visible(layer)
            })
            .filter_map(|layer| {
                let rect = memory.area_rect(layer.id)?;
                let left = ((rect.left() * scale).floor() as i32 - x).max(0);
                let top = ((rect.top() * scale).floor() as i32 - y).max(0);
                let right = ((rect.right() * scale).ceil() as i32 - x).min(w);
                let bottom = ((rect.bottom() * scale).ceil() as i32 - y).min(h);
                (left < right && top < bottom).then_some([left, top, right, bottom])
            })
            .collect()
    })
}

#[cfg(windows)]
fn clip_video(view: &WebView, [_, _, w, h]: [i32; 4], cuts: &[[i32; 4]]) -> bool {
    use windows::Win32::{Foundation::HWND, Graphics::Gdi::*};
    use wry::WebViewExtWindows;
    let hwnd = HWND(view.hwnd().0 as isize);
    // SetWindowRgn takes ownership only on success. Temporary regions are ours.
    unsafe {
        if cuts.is_empty() {
            return SetWindowRgn(hwnd, HRGN::default(), true) != 0;
        }
        let region = CreateRectRgn(0, 0, w, h);
        if region.0 == 0 {
            return false;
        }
        for &[l, t, r, b] in cuts {
            let hole = CreateRectRgn(l, t, r, b);
            if hole.0 == 0 {
                let _ = DeleteObject(region);
                return false;
            }
            let ok = CombineRgn(region, region, hole, RGN_DIFF).0 != 0;
            let _ = DeleteObject(hole);
            if !ok {
                let _ = DeleteObject(region);
                return false;
            }
        }
        if SetWindowRgn(hwnd, region, true) == 0 {
            let _ = DeleteObject(region);
            return false;
        }
        true
    }
}

fn soundcloud(key: &str) -> bool {
    key.strip_prefix("sc").is_some_and(|s| {
        s.len() <= 20
            && s.bytes().all(|c| c.is_ascii_digit())
            && s.parse::<u64>().is_ok_and(|n| n > 0)
    })
}
#[cfg(windows)]
fn cursor_in_video(frame: &eframe::Frame, [x, y, w, h]: [i32; 4]) -> bool {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::{
        Foundation::{HWND, POINT},
        Graphics::Gdi::ScreenToClient,
        UI::WindowsAndMessaging::GetCursorPos,
    };
    let Ok(handle) = frame.window_handle() else {
        return false;
    };
    let RawWindowHandle::Win32(win) = handle.as_raw() else {
        return false;
    };
    let mut point = POINT::default();
    // SAFETY: The frame owns the live HWND and point is writable for both calls.
    unsafe {
        if GetCursorPos(&mut point).is_err()
            || !ScreenToClient(HWND(win.hwnd.get()), &mut point).as_bool()
        {
            return false;
        }
    }
    (x..x + w).contains(&point.x) && (y..y + h).contains(&point.y)
}

#[derive(Default)]
pub(crate) struct Embedded {
    pub(crate) spotify: bool,
    #[cfg(windows)]
    pub(crate) spotify_anchor: Option<crate::TrackId>,
    #[cfg(windows)]
    pub(crate) spotify_seek: std::cell::Cell<Option<Duration>>,
    view: Option<WebView>,
    pub(crate) video_rect: Option<egui::Rect>,
    pub(super) fullscreen: Rc<std::cell::Cell<bool>>,
    #[cfg(windows)]
    bounds: Option<[i32; 4]>,
    #[cfg(windows)]
    cutouts: Vec<[i32; 4]>,
    #[cfg(windows)]
    video_hovered: bool,
    target: String,
    event: Rc<RefCell<String>>,

    volume: u8,
    #[cfg(windows)]
    check: Option<Instant>,
    pub(crate) ended: bool,
    pending: bool,
    pub(crate) row: Option<crate::TrackId>,
    pub(crate) detached_path: Option<std::path::PathBuf>,
    pub(crate) playing: bool,
    pub(crate) elapsed: Duration,
    #[cfg(windows)]
    position_anchor: Option<(crate::TrackId, Instant)>,
    pub(crate) lastfm: crate::lastfm::Listen,
    pub(crate) tags: Option<crate::library::Media>,
    pub(crate) listened: Duration,
    pub(crate) activity_counted: bool,
    pub(crate) activity_pos: Duration,
    seek_pending: std::cell::Cell<bool>,
    pub(crate) duration: Duration,
    deadline: Option<Instant>,
}
impl Embedded {
    #[cfg(windows)]
    pub(super) fn take_soundcloud_view(&mut self) -> (Option<WebView>, Rc<RefCell<String>>) {
        (self.view.take(), self.event.clone())
    }
    #[cfg(windows)]
    pub(super) fn restore_soundcloud_view(
        &mut self,
        (view, event): (Option<WebView>, Rc<RefCell<String>>),
    ) {
        self.view = view;
        self.event = event;
    }
    pub(super) fn fade_out(&mut self, volume: f32) {
        if let Some(view) = &self.view {
            let level = (volume.clamp(0., 1.) * 100.).round() as u8;
            if self.volume != level {
                let _ = view.evaluate_script(&format!("window.requestVolume?.({level})"));
                self.volume = level;
            }
        }
    }
    pub(super) fn retire(&self) {
        #[cfg(windows)]
        if let Some(v) = &self.view {
            memory_hint(v, true);
            let _ = v.set_visible(false);
        }
    }
    pub(crate) fn close(&mut self) {
        *self = Self::default();
    }
    pub(crate) fn play(&mut self, id: String, row: crate::TrackId) {
        if !soundcloud(&id) && !super::youtube::video(&id) {
            return;
        }
        if self.video() != super::youtube::video(&id)
            || (self.video() && self.video_id() != id.strip_prefix("yt"))
        {
            self.view = None;
            #[cfg(windows)]
            {
                self.bounds = None;
                self.cutouts.clear();
                self.video_hovered = false;
            }
            self.video_rect = None;
            self.fullscreen = Default::default();
        }
        if self.fullscreen.get() {
            self.exit_fullscreen();
        }
        self.target = format!("{SHELL}{id}");
        self.ended = false;
        #[cfg(windows)]
        {
            self.check = None;
        }
        self.detached_path = None;
        self.row = Some(row);
        self.event.borrow_mut().clear();
        self.pending = true;
        self.playing = false;
        self.duration = Duration::ZERO;
        self.elapsed = Duration::ZERO;
        #[cfg(windows)]
        {
            self.position_anchor = None;
        }
        self.listened = Duration::ZERO;
        self.activity_counted = false;
        self.activity_pos = Duration::ZERO;
        self.tags = None;
        self.lastfm = Default::default();
        self.seek_pending.set(false);
        self.deadline = Some(Instant::now() + Duration::from_secs(10));
    }
    #[cfg(windows)]
    pub(crate) fn browser_pid(&self) -> Option<u32> {
        use wry::WebViewExtWindows;
        let mut pid = 0;
        // SAFETY: The view lives on this UI thread and the output points to a u32.
        unsafe {
            self.view
                .as_ref()?
                .webview()
                .BrowserProcessId(&mut pid)
                .ok()?;
        }
        (pid != 0).then_some(pid)
    }
    pub(super) fn widget_id(&self) -> Option<&str> {
        self.target
            .strip_prefix(SHELL)
            .filter(|s| soundcloud(s) || super::youtube::video(s))
    }
    pub(crate) fn video_id(&self) -> Option<&str> {
        self.target.strip_prefix(SHELL)?.strip_prefix("yt")
    }
    #[cfg(windows)]
    pub(super) fn spotify_progress(
        &mut self,
        elapsed: Duration,
        duration: Duration,
        playing: bool,
    ) {
        let delta = elapsed.saturating_sub(self.elapsed);
        let seeking = self.seek_pending.replace(false);
        if !playing {
            self.position_anchor = None;
        } else if !self.playing
            || elapsed != self.elapsed
            || seeking
            || self.position_anchor.map(|(id, _)| id) != self.row
        {
            self.position_anchor = self.row.map(|id| (id, Instant::now()));
        }
        if !seeking && self.playing && playing && delta <= Duration::from_secs(2) {
            self.listened += delta;
        }
        self.elapsed = elapsed;
        self.duration = duration;
        self.playing = playing;
    }
    // Interpolate for display only. Never count predicted time as listening.
    pub(crate) fn display_position(&self) -> Duration {
        #[cfg(windows)]
        if self.spotify
            && self.playing
            && !self.duration.is_zero()
            && let Some((id, at)) = self.position_anchor
            && self.row == Some(id)
        {
            return (self.elapsed + at.elapsed().min(Duration::from_secs(6))).min(self.duration);
        }
        self.elapsed
    }
    pub(crate) fn seek(&self, pos: Duration) {
        #[cfg(windows)]
        if self.spotify {
            self.seek_pending.set(true);
            self.spotify_seek.set(Some(pos.min(self.duration)));
            return;
        }
        self.seek_pending.set(true);
        if let Some(view) = &self.view {
            let _ = view.evaluate_script(&format!(
                "window.requestSeek?.({})",
                pos.min(self.duration).as_secs_f64()
            ));
        }
    }
    pub(crate) fn toggle(&mut self) {
        if let Some(view) = &self.view
            && view
                .url()
                .is_ok_and(|u| u.split('?').next() == Some(self.target.as_str()))
        {
            let _ = view.evaluate_script(if self.playing {
                "window.requestPause?.()"
            } else {
                "window.requestPlay?.()"
            });
            if !self.playing {
                self.deadline = Some(Instant::now() + Duration::from_secs(3));
            }
        }
    }

    pub(crate) fn video(&self) -> bool {
        self.target
            .strip_prefix(SHELL)
            .is_some_and(super::youtube::video)
    }
    pub(crate) fn is_sc(&self) -> bool {
        self.target.strip_prefix(SHELL).is_some_and(soundcloud)
    }
    pub(crate) fn poll(&mut self, ctx: &egui::Context) -> Option<&'static str> {
        self.row?;
        // Spotify is polled through spotify_web. It has no widget event channel.
        if self.spotify {
            return None;
        }
        #[cfg(not(windows))]
        if let Some(view) = &mut self.view {
            match view.poll() {
                Ok(Some(message)) => {
                    self.event.replace(message);
                }
                Ok(None) => {}
                Err(problem) => {
                    self.close();
                    return Some(problem);
                }
            }
        }
        let event = self.event.take();
        let mut parts = event.split(':');
        if self.video()
            && let Some(suffix) = event.strip_prefix(self.target.strip_prefix(SHELL)?)
        {
            if suffix == ":blocked" {
                self.deadline = None;
                return Some("Press Play in the YouTube video to start.");
            }
            if suffix.starts_with(":error:") {
                self.close();
                return Some(match suffix {
                    ":error:153" => "YouTube rejected the player identity (153).",
                    ":error:101" | ":error:150" => {
                        "This video cannot be embedded. Link another YouTube video."
                    }
                    _ => "YouTube video unavailable. Link another video.",
                });
            }
        }
        if let Some(source) = self.target.strip_prefix(SHELL)
            && !source.is_empty()
            && event.strip_suffix(":end") == Some(source)
        {
            self.ended = true;
            self.deadline = None;
            self.playing = false;
            return None;
        }
        if event == "rp-error" {
            self.close();
            return Some("Playback unavailable from this provider.");
        }
        if parts.next() == self.target.strip_prefix(SHELL)
            && let (Some(Ok(ticks)), Some(Ok(ms)), Some(state)) = (
                parts.next().map(str::parse::<u64>),
                parts.next().map(str::parse::<u64>),
                parts.next(),
            )
            && ms > 0
            // YouTube reports milliseconds, SoundCloud reports half-second ticks.
            && let Some(position_ms)=ticks.checked_mul(if self.video(){1}else{500})
            && position_ms<=ms
        {
            let position = Duration::from_millis(position_ms);
            let delta = position.saturating_sub(self.elapsed);
            if !self.seek_pending.replace(false)
                && self.playing
                && state == "0"
                && delta <= Duration::from_secs(1)
            {
                self.listened += delta;
            }
            self.elapsed = position;
            self.duration = Duration::from_millis(ms);
            self.playing = state == "0";
            if (self.playing && ticks > 0) || (self.video() && !self.playing) {
                self.deadline = None;
            }
        }
        if let Some(end) = self.deadline {
            if Instant::now() >= end {
                self.close();
                return Some("Playback could not start. Try a local or Jellyfin copy.");
            }
            ctx.request_repaint_after(end.saturating_duration_since(Instant::now()));
        }
        None
    }
    #[cfg(not(windows))]
    pub(crate) fn sync(&mut self, _frame: &eframe::Frame, ctx: &egui::Context, volume: f32) {
        if self.row.is_none() || crate::credentials::sandboxed() {
            return;
        }
        let level = (volume.clamp(0., 1.) * 100.).round() as u8;
        if self.pending {
            self.pending = false;
            self.view = WebView::new(&self.target, level, ctx, self.is_sc()).ok();
            if self.view.is_none() {
                self.event.replace("rp-error".into());
                ctx.request_repaint();
            }
        } else if self.volume != level
            && let Some(view) = &self.view
        {
            let _ = view.evaluate_script(&format!("window.requestVolume?.({level})"));
        }
        self.volume = level;
    }
    #[cfg(windows)]
    pub(crate) fn sync(&mut self, frame: &eframe::Frame, ctx: &egui::Context, volume: f32) {
        if self.spotify {
            return;
        }
        let hidden = ctx.input(|i| i.viewport().visible() == Some(false));
        if self.video() && self.video_rect.is_none() && !hidden {
            ctx.request_repaint_after(Duration::from_millis(150));
            return;
        }
        if self.is_sc() || self.video() {
            let level = (volume.clamp(0., 1.) * 100.).round() as u8;
            if let Some(view) = &self.view
                && !self.pending
            {
                if self.volume != level {
                    let _ = view.evaluate_script(&format!("window.requestVolume?.({level})"));
                }
                if self.playing || self.deadline.is_some() {
                    let period =
                        Duration::from_millis(if self.video() && ctx.input(|i| i.focused) {
                            125
                        } else {
                            500
                        });
                    if self.check.is_none_or(|t| Instant::now() >= t) {
                        let _ = view.evaluate_script("window.checkPosition?.()");
                        self.check = Some(Instant::now() + period);
                    }
                    ctx.request_repaint_after(
                        self.check
                            .map_or(period, |t| t.saturating_duration_since(Instant::now())),
                    );
                }
            }
            self.volume = level;
        }

        let bounds = if self.video() {
            // A new track can start before layout runs again. Use a valid
            // child size until video_ui supplies the actual panel rectangle.
            let r = self.video_rect.unwrap_or_else(|| {
                egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(352., 198.))
            });
            let k = ctx.pixels_per_point();
            [r.left(), r.top(), r.width(), r.height()].map(|v| (v * k).round() as i32)
        } else {
            [-64, 0, 32, 32]
        };
        // A child WebView can retain :hover after the cursor moves back to egui.
        // Check physical client coordinates only while a video is present.
        if self.video()
            && !hidden
            && let Some(view) = &self.view
        {
            let hovered = cursor_in_video(frame, bounds);
            if hovered {
                ctx.request_repaint_after(Duration::from_millis(16));
            } else if self.video_hovered {
                let _ = view.evaluate_script("window.leaveVideo?.()");
            }
            self.video_hovered = hovered;
        }
        let moved = self.bounds != Some(bounds);
        if self.row.is_some()
            && (self.pending || self.bounds != Some(bounds))
            && !crate::credentials::sandboxed()
            && self.sync_inner(frame, ctx, bounds).is_err()
        {
            self.pending = false;
            self.event.replace("rp-error".into());
            ctx.request_repaint();
        }
        if self.video()
            && !hidden
            && let Some(view) = &self.view
        {
            let cuts = video_cutouts(ctx, bounds);
            if (cuts != self.cutouts || (moved && !cuts.is_empty()))
                && clip_video(view, bounds, &cuts)
            {
                self.cutouts = cuts;
            }
        }
    }
    #[cfg(windows)]
    fn sync_inner(
        &mut self,
        frame: &eframe::Frame,
        ctx: &egui::Context,
        bounds: [i32; 4],
    ) -> Result<(), ()> {
        let target = if self.is_sc() || self.video() {
            format!("{}?volume={}", self.target, self.volume)
        } else {
            self.target.clone()
        };

        let [x, y, w, h] = bounds;
        let area = wry::Rect {
            position: PhysicalPosition::new(x, y).into(),
            size: PhysicalSize::new(w as u32, h as u32).into(),
        };
        if let Some(view) = &self.view {
            if self.pending {
                view.load_url(&target).map_err(|_| ())?;
            }
            view.set_bounds(area).map_err(|_| ())?;
        } else {
            let profile = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or(())?)
                .join("Rust Player/MediaWidgets");
            std::fs::create_dir_all(&profile).map_err(|_| ())?;
            let mut context = WebContext::new(Some(profile));

            let evt = self.event.clone();
            let active = self.fullscreen.clone();
            let expected = self
                .target
                .strip_prefix(SHELL)
                .unwrap_or_default()
                .to_owned();
            let wake = ctx.clone();
            let builder = WebViewBuilder::new_with_web_context(&mut context);
            let builder = if self.video() {
                builder.with_initialization_script_for_main_only(
                    include_str!("youtube-hover.js"),
                    false,
                )
            } else {
                builder
            };
            let view = builder
                .with_bounds(area)
                .with_visible(true)
                .with_focused(false)
                .with_devtools(false)
                .with_https_scheme(true)
                .with_custom_protocol("rust-player".into(), |_, req| {
                    let html = if super::youtube::video(req.uri().path().trim_start_matches('/')) {
                        include_str!("youtube.html")
                    } else {
                        super::soundcloud::HTML
                    };
                    wry::http::Response::builder()
                        .header("Content-Type", "text/html; charset=utf-8")
                        .body(std::borrow::Cow::Borrowed(html.as_bytes()))
                        .unwrap()
                })
                .with_navigation_handler(|s| {
                    s == "about:blank"
                        || s.strip_prefix(SHELL).is_some_and(|key| {
                            let id = key.split('?').next().unwrap_or_default();
                            soundcloud(id) || super::youtube::video(id)
                        })
                })
                .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
                .with_download_started_handler(|_, _| false)
                .with_document_title_changed_handler(move |title| {
                    if title.strip_suffix(":fullscreen") == Some(expected.as_str()) {
                        active.set(true);
                        wake.request_repaint();
                    } else if title == "rp-error" || title.contains(':') {
                        evt.replace(title);
                        wake.request_repaint();
                    }
                })
                .with_url(&target)
                .build_as_child(frame)
                .map_err(|_| ())?;
            if self.video() {
                self.watch_fullscreen(&view, ctx)?;
            }
            if self.is_sc() {
                memory_hint(&view, true);
            }
            self.view = Some(view);
        }
        self.bounds = Some(bounds);
        self.pending = false;
        Ok(())
    }

    // WebView2 owns keyboard focus after clicks inside the iframe. Keep callbacks
    // local to this view and resize only on the next egui frame.
    #[cfg(windows)]
    fn watch_fullscreen(&self, view: &WebView, ctx: &egui::Context) -> Result<(), ()> {
        use webview2_com::{
            AcceleratorKeyPressedEventHandler, ContainsFullScreenElementChangedEventHandler,
            Microsoft::Web::WebView2::Win32::COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN,
        };
        use wry::WebViewExtWindows;
        let active = self.fullscreen.clone();
        let wake = ctx.clone();
        let mut token = 0;
        // SAFETY: Both handlers belong to this UI-thread WebView. They capture no
        // controller references. All COM out-pointers refer to live local values.
        unsafe {
            view.webview()
                .add_ContainsFullScreenElementChanged(
                    &ContainsFullScreenElementChangedEventHandler::create(Box::new(
                        move |source, _| {
                            if let Some(source) = source {
                                let mut full = Default::default();
                                source.ContainsFullScreenElement(&mut full)?;
                                // Enter only after the current document confirms user activation.
                                if !full.as_bool() {
                                    active.set(false);
                                }
                                wake.request_repaint();
                            }
                            Ok(())
                        },
                    )),
                    &mut token,
                )
                .map_err(|_| ())?;
            let active = self.fullscreen.clone();
            let wake = ctx.clone();
            view.controller()
                .add_AcceleratorKeyPressed(
                    &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                        if active.get()
                            && let Some(args) = args
                        {
                            let mut key = 0;
                            let mut kind = Default::default();
                            args.VirtualKey(&mut key)?;
                            args.KeyEventKind(&mut kind)?;
                            if key == 27 && kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN {
                                active.set(false);
                                wake.request_repaint();
                            }
                        }
                        Ok(())
                    })),
                    &mut token,
                )
                .map_err(|_| ())?;
        }
        Ok(())
    }
    pub(super) fn exit_fullscreen(&self) {
        self.fullscreen.set(false);
        if let Some(view) = &self.view {
            let _ = view.evaluate_script(
                "if(document.fullscreenElement) document.exitFullscreen().catch(()=>{});",
            );
        }
    }
}
#[cfg(test)]
mod tests {
    #[test]
    #[cfg(windows)]
    fn spotify_clock_interpolates_repeated_reports_without_counting_them() {
        use super::*;
        let id = crate::TrackId(8);
        let mut host = Embedded {
            spotify: true,
            row: Some(id),
            ..Default::default()
        };
        let t = Duration::from_secs;
        host.spotify_progress(t(10), t(90), true);
        host.position_anchor = Some((id, Instant::now() - t(4)));
        host.spotify_progress(t(10), t(90), true);
        assert_eq!(host.display_position().as_secs(), 14);
        assert_eq!(host.listened, Duration::ZERO);
        host.spotify_progress(t(2), t(90), true);
        assert_eq!(host.display_position().as_secs(), 2);
        host.spotify_progress(t(3), t(90), false);
        assert_eq!(host.display_position(), t(3));
    }
    #[test]
    fn hidden_player_consumes_progress_and_advances_once_without_drawing() {
        for (minimized, occluded) in [(true, false), (false, true)] {
            let mut t = crate::ui_tests::TestPlayer::with_library(|l| {
                l.shuffle = false;
                l.playlists[0].sort = crate::library::Sort::Added;
                for id in ["abcdefghijk", "12345678901"] {
                    l.playlists[0].tracks.push(crate::stream::media_entry(
                        &format!("https://music-service.invalid/catalog/video/{id}"),
                        &crate::stream::MediaTrack {
                            title: id.into(),
                            artist: "Test".into(),
                            ..Default::default()
                        },
                    ));
                }
                l.rebuild_locations();
            });
            let ctx = t.harness.ctx.clone();
            let p = t.player();
            let first = p.library.track_id((0, 0)).unwrap();
            let second = p.library.track_id((0, 1)).unwrap();
            p.start(first, &ctx);
            assert_eq!(p.adjacent_embed_track(first, 1), Some(second));
            p.dialogs
                .services
                .embedded
                .event
                .replace("ytabcdefghijk:30000:60000:0".into());
            t.logic_only(minimized, occluded);
            let host = &t.player().dialogs.services.embedded;
            assert_eq!(host.elapsed.as_secs(), 30);
            assert!(host.playing);
            host.event.replace("ytabcdefghijk:30000:60000:1".into());
            t.logic_only(minimized, occluded);
            let host = &t.player().dialogs.services.embedded;
            assert!(!host.playing);
            assert_eq!(host.row, Some(first));
            host.event.replace("ytabcdefghijk:end".into());
            t.logic_only(false, false);
            assert_eq!(t.player().transport_id(), Some(first));
            t.logic_only(minimized, occluded);
            t.logic_only(minimized, occluded);
            assert_eq!(t.player().transport_id(), Some(second));
        }
    }

    #[test]
    fn video_scrobble_time_excludes_pauses_and_seeks() {
        let mut t = crate::ui_tests::TestPlayer::new();
        let ctx = t.harness.ctx.clone();
        let p = t.player();
        p.library.playlists[0].tracks.push("test.mp3".into());
        p.library.rebuild_locations();
        let id = p.library.track_id((0, 0)).unwrap();
        let host = &mut p.dialogs.services.embedded;
        host.play("ytabcdefghijk".into(), id);
        for (ticks, state) in [
            (0, 0),
            (1, 0),
            (2, 0),
            (180, 0),
            (181, 1),
            (181, 0),
            (182, 0),
            (12, 0),
        ] {
            host.event
                .replace(format!("ytabcdefghijk:{}:180000:{state}", ticks * 500));
            host.poll(&ctx);
        }
        assert_eq!(host.listened, std::time::Duration::from_millis(1500));
    }
    #[cfg(windows)]
    #[test]
    fn playlist_start_and_skip_use_embedded_tracks() {
        let mut test = crate::ui_tests::TestPlayer::with_library(|l| {
            let list = &mut l.playlists[0];
            list.sort = crate::library::Sort::Added;
            for (id, title) in [("123", "First"), ("456", "Next")] {
                list.tracks.push(crate::stream::media_entry(
                    &format!("https://music-service.invalid/soundcloud/track/{id}"),
                    &crate::stream::MediaTrack {
                        title: title.into(),
                        ..Default::default()
                    },
                ));
            }
            l.rebuild_locations();
        });
        let ctx = test.harness.ctx.clone();
        let p = test.player();
        p.start_playlist(0, &ctx);
        let id = p.dialogs.services.embedded.row.unwrap();
        assert_eq!(p.library.locate(id), Some((0, 0)));
        assert!(p.adjacent_embed_track(id, -1).is_none());
        let next = p.adjacent_embed_track(id, 1).unwrap();
        p.start(next, &ctx);
        assert_eq!(p.dialogs.services.embedded.row, Some(next));
        assert_eq!(p.adjacent_embed_track(next, -1), Some(id));

        let host = &mut p.dialogs.services.embedded;
        host.event.replace("sc123:6:180000:0".into());
        host.poll(&ctx);
        assert!(!host.playing);
        host.event.replace("sc456:6:180000:0".into());
        host.poll(&ctx);
        assert_eq!(host.elapsed, std::time::Duration::from_secs(3));
        assert!(p.taskbar_buttons().playing);
        test.settle();
        assert!(!test.has("Show Spotify"));
        assert!(!test.has("Play / pause in browser"));
        let p = test.player();
        p.run_transport_command(crate::taskbar::Command::Previous, &ctx);
        assert_eq!(p.dialogs.services.embedded.row, Some(id));
        p.stop();
        assert!(p.dialogs.services.embedded.row.is_none());
        p.start(next, &ctx);
        let host = &mut p.dialogs.services.embedded;
        host.deadline = Some(std::time::Instant::now());
        assert!(host.poll(&ctx).is_some());
        assert!(host.row.is_none());
    }
}
