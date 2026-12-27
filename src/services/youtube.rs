//! On-demand matching for imported Spotify rows. Only the YouTube iframe plays videos.
use super::{Result, Service};
mod catalog;
mod discover;
#[cfg(windows)]
mod loopback;
#[cfg(windows)]
mod waveform;
use crate::{Player, TrackId, stream};
pub(crate) use discover::music_lyrics;
pub(super) use discover::music_playlist;
use eframe::egui;
use std::{collections::HashMap, path::Path, sync::mpsc};

pub(crate) fn eligible(path: &Path) -> bool {
    let url = stream::url(path);
    url.starts_with(discover::PREFIX)
        || url.starts_with("https://music-service.invalid/spotify/track/")
        || url.starts_with("https://music-service.invalid/0/")
        || url.starts_with("https://music-service.invalid/2/")
}
fn valid(id: &str) -> bool {
    id.len() == 11
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}
pub(super) fn video(value: &str) -> bool {
    value.strip_prefix("yt").is_some_and(valid)
}
pub(super) fn key() -> Option<String> {
    option_env!("RUST_PLAYER_YOUTUBE_API_KEY")
        .map(str::to_owned)
        .or_else(|| std::env::var("RUST_PLAYER_YOUTUBE_API_KEY").ok())
        .filter(|s| !s.trim().is_empty())
}
fn link(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if valid(raw) {
        return Some(raw.into());
    }
    let u = url::Url::parse(raw).ok()?;
    if u.scheme() != "https" {
        return None;
    }
    let path = u.path().trim_matches('/');
    let id = match u.host_str()? {
        "youtu.be" => path.into(),
        "www.youtube.com" | "youtube.com" | "music.youtube.com" | "m.youtube.com" => {
            if path == "watch" {
                u.query_pairs().find(|(k, _)| k == "v")?.1.into_owned()
            } else {
                path.strip_prefix("shorts/")
                    .or_else(|| path.strip_prefix("embed/"))?
                    .into()
            }
        }
        _ => return None,
    };
    valid(&id).then_some(id)
}
fn words(v: &str) -> String {
    v.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}
fn contains(hay: &str, needle: &str) -> bool {
    !needle.is_empty() && format!(" {hay} ").contains(&format!(" {needle} "))
}
fn choose(items: &[serde_json::Value], title: &str, artist: &str) -> Option<String> {
    let title = words(title);
    let artist = words(artist.split(';').next()?);
    let mut best = None;
    let mut high = 0;
    for item in items {
        let Some(id) = item["id"]["videoId"].as_str().filter(|v| valid(v)) else {
            continue;
        };
        let snippet = &item["snippet"];
        let name = words(snippet["title"].as_str().unwrap_or_default());
        let channel = words(snippet["channelTitle"].as_str().unwrap_or_default());
        if !contains(&name, &title) || (!contains(&channel, &artist) && !contains(&name, &artist)) {
            continue;
        }
        if [
            "cover",
            "karaoke",
            "instrumental",
            "slowed",
            "reverb",
            "sped up",
            "live",
            "remix",
            "nightcore",
            "reaction",
            "8d",
        ]
        .iter()
        .any(|w| contains(&name, w) && !contains(&title, w))
        {
            continue;
        }
        let score = 1
            + 4 * u8::from(channel == format!("{artist} topic"))
            + 2 * u8::from(name == title)
            + u8::from(contains(&name, "official audio"));
        if score > high {
            best = Some(id.to_owned());
            high = score;
        }
    }
    best
}
fn search(title: &str, artist: &str, bearer: &str, api_key: Option<&str>) -> Result<String> {
    let query = format!("{artist} {title} audio");
    let mut request = super::agent()
        .get("https://www.googleapis.com/youtube/v3/search")
        .query("part", "snippet")
        .query("type", "video")
        .query("videoEmbeddable", "true")
        .query("videoSyndicated", "true")
        .query("maxResults", "8")
        .query("q", query.as_str());
    if let Some(key) = api_key {
        request = request.header("X-Goog-Api-Key", key)
    } else {
        request = request.header("Authorization", format!("Bearer {bearer}"))
    }
    let mut response = request
        .call()
        .map_err(|_| "YouTube search failed. Check your connection.")?;
    match response.status().as_u16() {
        200 => {}
        401 => return Err("Google session expired. Reconnect YouTube.".into()),
        403 | 429 => {
            return Err(
                "YouTube search denied. Check the app’s quota and YouTube Data API access.".into(),
            );
        }
        _ => return Err("YouTube search is unavailable.".into()),
    }
    let data: serde_json::Value = response
        .body_mut()
        .with_config()
        .limit(512 * 1024)
        .read_json()
        .map_err(|_| "Invalid YouTube results.")?;
    choose(
        data["items"].as_array().ok_or("Missing YouTube results.")?,
        title,
        artist,
    )
    .ok_or_else(|| "No confident match. Paste a YouTube link for this song.".into())
}
#[derive(Default)]
pub(super) struct Search {
    last: Option<(TrackId, u64, std::time::Instant)>,
    #[cfg(windows)]
    tap: Option<loopback::Tap>,
    #[cfg(windows)]
    wave: Option<waveform::Live>,
    fullscreen_active: bool,
    show_queue: bool,
    lyrics: VideoLyrics,

    pub(super) discover: discover::Discovery,

    current: Option<std::sync::Arc<()>>,

    cache: HashMap<String, String>,
    pending_omv: bool,
    pending: Option<(TrackId, String, mpsc::Receiver<Result<String>>)>,
    audio_match: Option<mpsc::Receiver<Option<std::path::PathBuf>>>,
    edit: Option<(TrackId, String, String)>,
}
impl Search {
    pub(crate) fn cancel(&mut self) {
        self.current = None;
        self.pending = None;
        self.audio_match = None;
        self.edit = None;
    }
}
impl Player {
    pub(crate) fn video_pending(&self) -> bool {
        self.dialogs.services.youtube.pending.is_some()
            || self.dialogs.services.youtube.audio_match.is_some()
            || self.dialogs.services.youtube.discover.play_pending()
    }
    pub(crate) fn cancel_video_request(&mut self) {
        self.dialogs.services.youtube.discover.cancel_play();
        self.dialogs.services.youtube.cancel();
    }
    pub(crate) fn edit_video(&mut self, id: TrackId) {
        let Some(path) = self.library.track_path(id) else {
            return;
        };
        let key = stream::url(path);
        let state = &mut self.dialogs.services.youtube;
        let url = self
            .library
            .youtube_links
            .get(key)
            .or_else(|| state.cache.get(key))
            .map(|v| format!("https://youtu.be/{v}"))
            .unwrap_or_default();
        state.pending = None;
        state.edit = Some((id, url, String::new()));
    }
    // A video switch releases the old decoder/view, but must not discard the
    // playlist permutation (also while resolving an official video asynchronously).
    fn stop_for_video(&mut self, id: TrackId) {
        let keep = (self.library.shuffle || self.queue_order_edited)
            && self.order_list.is_some()
            && self.order.contains(&id);
        self.stop_playback(keep || self.play_queue.search_path(id).is_some());
    }
    fn play_video(&mut self, id: TrackId, video: String, ctx: &egui::Context) {
        if self.library.youtube_audio_only {
            self.request_video(id, ctx);
            return;
        }
        if !valid(&video) {
            return;
        }
        self.play_embedded(id, format!("yt{video}"), ctx);
    }
    pub(crate) fn play_embedded(&mut self, id: TrackId, key: String, ctx: &egui::Context) {
        let transition = self.take_transition(id, key == "spotify");
        // The next player can belong to a different WebView process tree.
        #[cfg(windows)]
        {
            self.dialogs.services.youtube.tap = None;
        }
        // Preserve the WebView2 host across consecutive SoundCloud tracks.
        // stop_for_video still accounts for the previous song and resets the queue as usual.
        #[cfg(windows)]
        let reuse = key.starts_with("sc") && self.dialogs.services.embedded.is_sc();
        #[cfg(windows)]
        let warm = reuse.then(|| self.dialogs.services.embedded.take_soundcloud_view());
        #[cfg(windows)]
        let session =
            (key == "spotify").then(|| std::mem::take(&mut self.dialogs.services.spotify_player));
        self.stop_for_video(id);
        self.dialogs.levels = transition;
        #[cfg(windows)]
        if let Some(web) = session {
            self.dialogs.services.spotify_player = web;
        }
        #[cfg(windows)]
        if let Some(view) = warm {
            self.dialogs.services.embedded.restore_soundcloud_view(view);
        }
        if self.library.locate(id).is_some() {
            if let Some(cursor) = self.order.iter().position(|&item| item == id) {
                self.cursor = cursor;
            } else {
                self.plan(id);
            }
        } else if self.library.shuffle
            && self
                .dialogs
                .services
                .youtube
                .discover
                .shuffle_order
                .is_empty()
        {
            self.plan_discovery(id);
        }
        self.dialogs.services.web_open = false;
        if key == "spotify" {
            let host = &mut self.dialogs.services.embedded;
            host.row = Some(id);
            host.spotify = true;
            // Keep the timeline visible while the site initializes its controls.
            let duration = self
                .video_path(id)
                .and_then(stream::media)
                .and_then(|song| song.duration);
            self.dialogs.services.embedded.duration = duration.unwrap_or_default();
        } else {
            self.dialogs.services.embedded.play(key, id);
        }
        if let Some(path) = self.play_queue.take_search(id) {
            self.play_queue.current_search = Some(id);
            self.dialogs.services.embedded.detached_path = Some(path);
            self.save_queue();
        } else {
            self.play_queue.current_search = None;
            self.play_queue.resume_search = self.discovery_neighbor(id, 0);
        }
        self.update_embedded_metadata(id, ctx);
        if self.library.match_levels {
            self.tick_levels(ctx);
        }
    }
    pub(crate) fn update_embedded_metadata(&mut self, id: TrackId, ctx: &egui::Context) {
        self.dialogs.services.embedded.tags =
            self.video_path(id)
                .and_then(stream::media)
                .map(|track| crate::library::Media {
                    tagged_title: !track.title.trim().is_empty()
                        && !track.artist.eq_ignore_ascii_case("Unknown artist"),
                    title: track.title,
                    artist: track.artist,
                    album: track.album,
                    ..Default::default()
                });
        self.dialogs.services.youtube.lyrics = VideoLyrics::default();
        if self.library.online_lyrics && !crate::credentials::sandboxed() {
            self.request_video_lyrics(ctx);
        }
        ctx.request_repaint();
    }
    pub(crate) fn request_video(&mut self, id: TrackId, ctx: &egui::Context) {
        let Some(path) = self.youtube_fallback(id).or_else(|| self.video_path(id)) else {
            return;
        };
        let Some(song) = stream::media(path) else {
            return;
        };
        if self.library.youtube_audio_only {
            // Local matching never reaches play_embedded.
            if self.play_queue.take_search(id).is_some() {
                self.save_queue();
            }
            self.stop();
            let paths = super::native::audio_paths(&self.library);
            let indexed = self.indexer.request(paths.clone(), ctx);
            let (tx, rx) = mpsc::channel();
            self.dialogs.services.youtube.audio_match = Some(rx);
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let found = indexed
                    .recv()
                    .ok()
                    .and_then(|v| super::native::audio_match(paths, v, &song));
                let _ = tx.send(found);
                ctx.request_repaint();
            });
            return;
        }
        let source = stream::url(path).to_owned();
        let direct = discover::direct(&source);
        let prefer = self.library.prefer_music_videos
            && !crate::credentials::sandboxed()
            && !song.artist.trim().is_empty()
            && !song.title.trim().is_empty();
        let cache_key = if prefer {
            format!("omv:{source}")
        } else {
            source.clone()
        };
        let services = &mut self.dialogs.services;

        if let Some(video) = self
            .library
            .youtube_links
            .get(&source)
            .or_else(|| services.youtube.cache.get(&cache_key))
            .filter(|v| valid(v))
            .cloned()
            .or_else(|| if prefer { None } else { direct.clone() })
        {
            self.play_video(id, video, ctx);
            return;
        }
        let bearer = services.accounts[Service::YouTube as usize].token.clone();
        let api_key = key();
        if crate::credentials::sandboxed()
            || song.artist.trim().is_empty()
            || song.title.trim().is_empty()
        {
            services.youtube.edit = Some((
                id,
                String::new(),
                "Paste a YouTube video link for this song.".into(),
            ));
            return;
        }
        if (self.playing.is_some()
            || self.opening()
            || self.dialogs.services.embedded.row.is_some())
            && !self.can_overlap(id)
        {
            self.stop_for_video(id);
        }
        let services = &mut self.dialogs.services;
        let (tx, rx) = mpsc::channel();
        let owner = std::sync::Arc::new(());
        let current = std::sync::Arc::downgrade(&owner);
        services.youtube.current = Some(owner);
        services.youtube.pending = Some((id, source, rx));
        services.youtube.pending_omv = prefer;
        let wake = ctx.clone();
        std::thread::spawn(move || {
            let official = if prefer {
                discover::official_video(&song.title, &song.artist, &current)
                    .ok()
                    .flatten()
            } else {
                None
            };
            let result = official.or(direct).map(Ok).unwrap_or_else(|| {
                discover::match_song(&song.title, &song.artist, &current).or_else(|music_error| {
                    if current.upgrade().is_none() {
                        return Err(music_error);
                    }
                    if !bearer.is_empty() || api_key.is_some() {
                        search(&song.title, &song.artist, &bearer, api_key.as_deref())
                    } else {
                        catalog::lookup(&song.title, &song.artist, &current)
                            .map_err(|_| music_error)
                    }
                })
            });
            let _ = tx.send(result);
            wake.request_repaint();
        });
    }
    #[cfg(windows)]
    pub(crate) fn video_is_fullscreen(&self) -> bool {
        self.dialogs.services.youtube.fullscreen_active
    }
    pub(crate) fn fullscreen_video(&mut self, ctx: &egui::Context) -> bool {
        let services = &mut self.dialogs.services;
        let host = &mut services.embedded;
        let applied = &mut services.youtube.fullscreen_active;
        if (*applied || host.fullscreen.get())
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            host.fullscreen.set(false);
        }
        let show = host.video()
            && host.fullscreen.get()
            && !ctx.input(|i| i.viewport().minimized == Some(true));
        if *applied != show {
            #[cfg(windows)]
            if show && let Some(chrome) = &self.window_chrome {
                chrome.save_placement(&crate::paths::data_dir().folder);
            }
            if !show && host.video() {
                host.exit_fullscreen();
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(show));
            *applied = show;
            ctx.request_repaint();
        }
        if show {
            let rect = ctx.viewport_rect();
            host.video_rect = Some(rect);
            ctx.layer_painter(egui::LayerId::background()).rect_filled(
                rect,
                0,
                egui::Color32::BLACK,
            );
        }
        show
    }
    pub(crate) fn poll_video_requests(&mut self, ctx: &egui::Context) {
        if let Some(rx) = self.dialogs.services.youtube.audio_match.take() {
            match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => {
                    self.dialogs.services.youtube.audio_match = Some(rx)
                }
                result => {
                    let matched =
                        result.ok().flatten().and_then(|path| {
                            self.library.playlists.iter().enumerate().find_map(
                                |(list, playlist)| {
                                    let index = playlist.tracks.iter().position(|p| *p == path)?;
                                    self.library.track_id((list, index))
                                },
                            )
                        });
                    if let Some(id) = matched {
                        self.start(id, ctx);
                    } else {
                        self.show_notice(
                            "Audio only: no unique local or Jellyfin match. Video is off.",
                        );
                    }
                }
            }
        }
        if let Some(result) = self.dialogs.services.youtube.discover.take_play() {
            match result {
                Ok(id) => {
                    let id = if self.library.shuffle {
                        let d = &self.dialogs.services.youtube.discover;
                        d.random_track().unwrap_or(id)
                    } else {
                        id
                    };
                    self.start(id, ctx);
                }
                Err(message) => self.show_notice(message),
            }
        }
        if let Some((id, source, rx)) = self.dialogs.services.youtube.pending.take() {
            match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => {
                    self.dialogs.services.youtube.pending = Some((id, source, rx))
                }
                Ok(result)
                    if self
                        .youtube_fallback(id)
                        .or_else(|| self.video_path(id))
                        .is_some_and(|p| stream::url(p) == source) =>
                {
                    match result {
                        Ok(video) => {
                            let youtube = &mut self.dialogs.services.youtube;
                            let key = if youtube.pending_omv {
                                format!("omv:{source}")
                            } else {
                                source
                            };
                            youtube.cache.insert(key, video.clone());
                            self.play_video(id, video, ctx);
                        }
                        Err(message) => {
                            self.dialogs.services.youtube.edit = Some((id, String::new(), message))
                        }
                    }
                }
                _ => {}
            }
        }
    }

    pub(crate) fn video_ui(&mut self, root: &mut egui::Ui, ctx: &egui::Context) {
        self.poll_video_requests(ctx);
        if let Some((id, mut input, message)) = self.dialogs.services.youtube.edit.take()
            && let Some(path) = self.video_path(id)
        {
            let source = stream::url(path).to_owned();
            let mut open = true;
            let mut selected = None;
            let mut forget = false;
            egui::Window::new("YouTube video")
                .open(&mut open)
                .collapsible(false)
                .default_width(390.)
                .show(ctx, |ui| {
                    if let Some(song) = stream::media(path) {
                        ui.strong(format!("{} · {}", song.artist, song.title));
                    }
                    if !message.is_empty() {
                        ui.label(&message);
                    }
                    ui.add(
                        egui::TextEdit::singleline(&mut input)
                            .hint_text("Paste a YouTube URL")
                            .desired_width(370.),
                    );
                    let parsed = link(&input);
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(parsed.is_some(), egui::Button::new("Save and play"))
                            .clicked()
                        {
                            selected = parsed;
                        }
                        if ui.button("Forget match").clicked() {
                            forget = true;
                        }
                    });
                });
            if let Some(v) = selected {
                self.library.youtube_links.insert(source, v.clone());
                self.save();
                self.play_video(id, v, ctx);
            } else if forget {
                self.library.youtube_links.remove(&source);
                self.dialogs.services.youtube.cache.remove(&source);
                self.dialogs
                    .services
                    .youtube
                    .cache
                    .remove(&format!("omv:{source}"));
                self.save();
            } else if open {
                self.dialogs.services.youtube.edit = Some((id, input, message));
            }
        }
        let mut search_lyrics = false;
        let mut chosen = None;
        let host = &mut self.dialogs.services.embedded;

        if host.video() && ctx.input(|i| i.viewport().minimized == Some(true)) {
            return;
        }
        host.video_rect = None;
        if host.row.is_some() {
            let available = root.available_rect_before_wrap().width();
            let reserve = if self.dialogs.settings_page.is_some() {
                480.
            } else {
                300.
            };
            let max_width = (available * 0.58).min(available - reserve).max(224.);
            let expanded = self.lyrics_expanded;
            egui::Panel::right("youtube-video")
                .default_size(364.)
                .size_range(224.0..=max_width)
                .show_inside(root, |ui| {
                    let host = &mut self.dialogs.services.embedded;
                    let youtube = &mut self.dialogs.services.youtube;
                    let lyrics = &mut youtube.lyrics;
                    #[cfg(windows)]
                    if host.spotify {
                        let web = &mut self.dialogs.services.spotify_player;
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .small_button(if web.shown {
                                    "Hide Spotify"
                                } else {
                                    "Show Spotify"
                                })
                                .clicked()
                            {
                                web.shown = !web.shown;
                            }
                            web.retry_button(ui);
                            web.refresh_button(ui);
                        });
                        if !web.message.is_empty() {
                            ui.weak(&web.message);
                        }
                    }
                    let size = if host.spotify {
                        egui::Vec2::ZERO
                    } else if host.is_sc() {
                        ui.weak("SoundCloud");
                        egui::Vec2::ZERO
                    } else if cfg!(windows) || cfg!(test) {
                        video_size(ui.available_size())
                    } else {
                        ui.weak("YouTube · separate video window");
                        egui::Vec2::ZERO
                    };
                    let (slot, _) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), size.y),
                        egui::Sense::hover(),
                    );
                    if host.video() {
                        host.video_rect = Some(egui::Rect::from_center_size(slot.center(), size));
                    }
                    if expanded {
                        ui.strong("Queue");
                    } else {
                        ui.horizontal_wrapped(|ui| {
                            ui.selectable_value(&mut youtube.show_queue, true, "Queue");
                            ui.selectable_value(&mut youtube.show_queue, false, "Lyrics");
                            if !youtube.show_queue {
                                search_lyrics = ui
                                    .add_enabled(
                                        lyrics.pending.is_none(),
                                        egui::Button::new("Search lyrics"),
                                    )
                                    .clicked();
                            }
                        });
                    }
                    if youtube.show_queue || expanded {
                        if let Some(id) = host.row {
                            chosen = self.youtube_queue(ui, id);
                        }
                    } else if let Some(pos) = lyrics.draw(ui, host.elapsed, false) {
                        host.seek(pos);
                    }
                });
            if let Some(id) = chosen {
                self.start(id, ctx);
            }
        }
        if search_lyrics {
            self.request_video_lyrics(ctx);
        }
    }
    pub(crate) fn expanded_video_lyrics(&mut self, ui: &mut egui::Ui) {
        let host = &self.dialogs.services.embedded;
        let lyrics = &mut self.dialogs.services.youtube.lyrics;
        ui.add_space(12.);
        let gutter = (ui.available_width() * 0.10).max(8.);
        ui.horizontal_top(|ui| {
            ui.add_space(gutter);
            ui.vertical(|ui| {
                ui.set_width((ui.available_width() - gutter).max(1.));
                if let Some(pos) = lyrics.draw(ui, host.elapsed, true) {
                    host.seek(pos);
                }
            });
        });
    }
    pub(crate) fn request_video_lyrics(&mut self, ctx: &egui::Context) {
        let Some(song) = self
            .dialogs
            .services
            .embedded
            .row
            .and_then(|id| self.video_path(id))
            .and_then(stream::media)
        else {
            return;
        };
        let video = self.dialogs.services.embedded.video_id().map(str::to_owned);
        let (tx, rx) = mpsc::channel();
        self.dialogs.services.youtube.lyrics = VideoLyrics {
            pending: Some(rx),
            ..Default::default()
        };
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let artist = song.artist.split(';').next().unwrap_or_default();
            let exact = video
                .and_then(|id| discover::video_lyrics(&id).ok().flatten())
                .map(|text| crate::lyrics::Found {
                    text,
                    source: "YouTube Music",
                });
            let synced =
                |f: &crate::lyrics::Found| !crate::library::timed_lyrics(&f.text).is_empty();
            let result = if exact.as_ref().is_some_and(synced) {
                Ok(exact)
            } else {
                let fallback =
                    crate::lyrics::lookup(&song.title, artist, &song.album, song.duration);
                match (fallback, exact) {
                    (Ok(Some(hit)), _) if synced(&hit) => Ok(Some(hit)),
                    (_, Some(text)) => Ok(Some(text)),
                    (other, None) => other,
                }
            };
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }
    pub(crate) fn video_activity(&self) -> Option<crate::presence::Activity> {
        let host = &self.dialogs.services.embedded;
        if !host.playing {
            return None;
        }
        let id = host.row?;
        let song = stream::media(self.video_path(id)?)?;
        Some(crate::presence::Activity {
            title: song.title,
            artist: song.artist,
            album: song.album,
            artwork: self
                .video_art(id)
                .filter(|s| crate::presence::public_artwork_url(s))
                .unwrap_or_default(),
            fallback_artwork: crate::presence::fallback(&self.library.fallback_asset).into(),
            elapsed: host.elapsed,
            duration: Some(host.duration),
        })
    }
    #[cfg(windows)]
    pub(crate) fn web_window(&self, out: &mut [f32]) -> Option<u32> {
        self.dialogs.services.youtube.tap.as_ref()?.read(out)
    }
    #[cfg(windows)]
    pub(crate) fn video_samples(&mut self) -> Option<u32> {
        let rate = self
            .dialogs
            .services
            .youtube
            .tap
            .as_ref()?
            .read(&mut self.spectrum.window)?;
        // WebView samples already include the player volume. Compensate only in the display.
        let gain = 1.0 / self.library.volume.clamp(0.08, 1.0);
        for sample in &mut self.spectrum.window {
            *sample = (*sample * gain).clamp(-1., 1.);
        }
        Some(rate)
    }
    #[cfg(windows)]
    pub(crate) fn video_waveform(&self) -> Option<std::sync::Arc<[u8]>> {
        self.dialogs.services.youtube.wave.as_ref()?.peaks()
    }
    pub(crate) fn sync_video_state(&mut self) {
        let host = &self.dialogs.services.embedded;

        #[cfg(windows)]
        {
            let tap = &mut self.dialogs.services.youtube.tap;
            if (self.library.spectrum
                || self.library.waveform_seekbar
                || (self.library.match_levels
                    && host
                        .row
                        .is_some_and(|id| self.dialogs.levels.needs_samples(id))))
                && host.row.is_some()
                && host.playing
                && !crate::credentials::sandboxed()
            {
                let pid = if host.spotify {
                    self.dialogs.services.spotify_player.browser_pid()
                } else {
                    host.browser_pid()
                };
                if tap.as_ref().map(|t| t.1) != pid {
                    *tap = pid.map(loopback::Tap::new);
                }
            } else {
                *tap = None;
            }
            if let Some(active) = tap.as_ref() {
                active.enable_peaks(self.library.waveform_seekbar && host.video());
            }
            let wave = &mut self.dialogs.services.youtube.wave;
            if self.library.waveform_seekbar
                && !host.duration.is_zero()
                && let Some(id) = host.video_id()
            {
                if wave.as_ref().is_none_or(|w| !w.matches(id, host.duration)) {
                    *wave = Some(waveform::Live::new(
                        id,
                        host.duration,
                        self.library_path.with_file_name("waveforms"),
                    ));
                }
                if let Some(w) = wave {
                    w.update(host.elapsed, tap.as_ref(), self.library.volume);
                }
            } else {
                *wave = None;
            }
        }
        let last = &mut self.dialogs.services.youtube.last;
        if let Some(id) = host.row.filter(|_| host.playing) {
            let pos = host.elapsed.as_secs();
            if last.is_none_or(|(prev, start, at)| {
                prev != id || pos.abs_diff(start + at.elapsed().as_secs()) > 2
            }) {
                *last = Some((id, pos, std::time::Instant::now()));
                self.sync_presence();
            }
        } else if last.take().is_some() {
            self.sync_presence();
        }
    }
}
fn video_size(available: egui::Vec2) -> egui::Vec2 {
    let h = (available.y - 44.).max(200.);
    let w = available.x.min(h * 16. / 9.).max(200.);
    egui::vec2(w, (w * 9. / 16.).max(200.))
}
#[derive(Default)]
struct VideoLyrics {
    pending: Option<mpsc::Receiver<Result<Option<crate::lyrics::Found>>>>,
    text: String,
    lines: Vec<(std::time::Duration, String)>,
    active: Option<usize>,
    large: bool,
    source: &'static str,
    offset_ms: i64,
    anchor_ms: i64,
}
impl VideoLyrics {
    fn active_at(&self, pos: std::time::Duration) -> Option<usize> {
        let now = pos.as_millis() as i64 - self.offset_ms;
        self.lines
            .partition_point(|(at, _)| at.as_millis() as i64 <= now)
            .checked_sub(1)
    }
    fn seek_time(&self, stamp: std::time::Duration) -> std::time::Duration {
        std::time::Duration::from_millis((stamp.as_millis() as i64 + self.offset_ms).max(0) as u64)
    }
    fn draw(
        &mut self,
        ui: &mut egui::Ui,
        pos: std::time::Duration,
        large: bool,
    ) -> Option<std::time::Duration> {
        let size = (ui.available_width() * 0.052).clamp(22., 44.);
        if large {
            ui.style_mut().override_font_id = Some(egui::FontId::proportional(size));
            ui.spacing_mut().item_spacing.y = size * 0.55;
        }
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => {
                    ui.spinner();
                    return None;
                }
                Ok(Ok(Some(found))) => {
                    self.lines = crate::library::timed_lyrics(&found.text);
                    self.source = found.source;
                    self.text = found.text;
                }
                _ => self.text = "No lyrics found. Try again later.".into(),
            }
            self.pending = None;
        }
        if !self.source.is_empty() {
            ui.scope(|ui| {
                ui.style_mut().override_font_id = None;
                ui.horizontal_wrapped(|ui| {
                    ui.weak(self.source);
                    if !self.lines.is_empty() {
                        ui.weak("· Synced").on_hover_text(
                            "Right-click a line to align it with the current video position.",
                        );
                        if self.offset_ms != 0
                            && ui
                                .small_button(format!("{:+.2} s ×", self.offset_ms as f64 / 1000.))
                                .on_hover_text("Reset timing")
                                .clicked()
                        {
                            self.offset_ms = 0;
                        }
                    }
                });
            });
        }
        let active = self.active_at(pos);
        let mut seek = None;
        egui::ScrollArea::vertical()
            .id_salt(("video-lyrics", large))
            .show(ui, |ui| {
                if large {
                    ui.add_space(28.);
                }
                if self.lines.is_empty() {
                    ui.label(&self.text);
                }
                for (index, (stamp, line)) in self.lines.iter().enumerate() {
                    if line.is_empty() {
                        continue;
                    }
                    let current = Some(index) == active;
                    let text = egui::RichText::new(line);
                    let row = ui
                        .add(
                            egui::Label::new(if current { text.strong() } else { text.weak() })
                                .wrap()
                                .sense(egui::Sense::click()),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    if row.secondary_clicked() {
                        self.anchor_ms = pos.as_millis() as i64;
                    }
                    row.context_menu(|ui| {
                        ui.style_mut().override_font_id = None;
                        if ui.button("Sync this line to video position").clicked() {
                            self.offset_ms = self.anchor_ms - stamp.as_millis() as i64;
                            ui.close();
                        }
                        if self.offset_ms != 0 && ui.button("Reset timing").clicked() {
                            self.offset_ms = 0;
                            ui.close();
                        }
                    });
                    if current && (self.active != active || self.large != large) {
                        row.scroll_to_me(Some(egui::Align::Center));
                    }
                    if row.clicked() {
                        seek = Some(self.seek_time(*stamp));
                    }
                }
            });
        self.large = large;
        self.active = active;
        seek
    }
}
pub(super) fn catalog_cover(source: &str) -> Option<Vec<u8>> {
    if crate::credentials::sandboxed() {
        return None;
    }
    let url = if let Some(url) = source
        .strip_prefix("image/")
        .filter(|s| discover::artwork_url(s))
    {
        url.to_owned()
    } else {
        let id = source.strip_prefix("video/").filter(|s| valid(s))?;
        format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg")
    };
    let sharper = discover::sized_url(&url, 384);
    if sharper != url
        && let Some(data) = fetch_art(&sharper)
    {
        return Some(data);
    }
    fetch_art(&url)
}
fn fetch_art(url: &str) -> Option<Vec<u8>> {
    static HTTP: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    let mut response = HTTP
        .get_or_init(|| crate::artwork::https_agent_with_timeout(std::time::Duration::from_secs(4)))
        .get(url)
        .call()
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    response
        .body_mut()
        .with_config()
        .limit(2 * 1024 * 1024)
        .read_to_vec()
        .ok()
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_reject_untrusted_sites() {
        assert_eq!(
            link("https://youtu.be/abcdefghijk?t=42").as_deref(),
            Some("abcdefghijk")
        );
        assert_eq!(
            link("https://music.youtube.com/watch?v=abcdefghijk").as_deref(),
            Some("abcdefghijk")
        );
        assert!(link("https://youtube.com.invalid/watch?v=abcdefghijk").is_none());
        assert!(!video("yt../invalid"));
    }
    #[test]
    fn match_prefers_original_and_rejects_unrelated_versions() {
        let row = |id: &str, title: &str, channel: &str| serde_json::json!({"id":{"videoId":id},"snippet":{"title":title,"channelTitle":channel}});
        let rows = [
            row("aaaaaaaaaaa", "Band - Song (cover)", "Artist"),
            row("bbbbbbbbbbb", "Song", "Another"),
            row("ccccccccccc", "Song", "Band - Topic"),
        ];
        assert_eq!(
            choose(&rows, "Song", "Band").as_deref(),
            Some("ccccccccccc")
        );
        assert!(choose(&rows[..2], "Song", "Band").is_none());
    }

    fn fixture() -> crate::ui_tests::TestPlayer {
        crate::ui_tests::TestPlayer::with_library(|l| {
            l.playlists[0].sort = crate::library::Sort::Added;
            for (n, title) in ["First", "Second"].iter().enumerate() {
                let path = format!("https://music-service.invalid/spotify/track/{n:022}");
                l.youtube_links.insert(
                    path.clone(),
                    if n == 0 {
                        "abcdefghijk".into()
                    } else {
                        "12345678901".into()
                    },
                );
                l.playlists[0].tracks.push(stream::media_entry(
                    &path,
                    &stream::MediaTrack {
                        title: title.to_string(),
                        artist: "Test artist".into(),
                        ..Default::default()
                    },
                ));
            }
            l.rebuild_locations();
        })
    }
    #[test]
    fn lyric_offset_keeps_highlight_and_seek_in_sync() {
        use std::time::Duration;
        let mut lyrics = VideoLyrics {
            lines: vec![(Duration::from_secs(3), "First".into())],
            offset_ms: 1525,
            ..Default::default()
        };
        assert_eq!(lyrics.active_at(Duration::from_millis(4524)), None);
        let target = lyrics.seek_time(lyrics.lines[0].0);
        assert_eq!(target, Duration::from_millis(4525));
        assert_eq!(lyrics.active_at(target), Some(0));
        lyrics.offset_ms = -4000;
        assert_eq!(lyrics.seek_time(lyrics.lines[0].0), Duration::ZERO);
    }
    #[test]
    fn video_fits_short_and_wide_panels() {
        for (w, h) in [(500., 275.), (1000., 380.), (220., 500.)] {
            let video = video_size(egui::vec2(w, h));
            assert!(video.x <= w + 0.01 && video.y <= h - 43.9 && video.y >= 200.);
        }
    }

    #[test]
    fn audio_only_never_opens_video_without_a_match() {
        let mut t = fixture();
        let ctx = t.harness.ctx.clone();
        let p = t.player();
        p.library.youtube_audio_only = true;
        let id = p.library.track_id((0, 0)).unwrap();
        p.start(id, &ctx);
        assert!(!p.dialogs.services.embedded.video());
        t.wait_for("audio search", |p| !p.video_pending());
        assert!(!t.player().dialogs.services.embedded.video());
        assert!(t.player().transport_id().is_none());
    }
    #[test]
    fn expanded_video_uses_current_lyrics_and_tags() {
        let mut t = fixture();
        let ctx = t.harness.ctx.clone();
        let p = t.player();
        let id = p.library.track_id((0, 0)).unwrap();
        p.start(id, &ctx);
        let services = &mut p.dialogs.services;
        assert!(services.embedded.tags.as_ref().unwrap().tagged_title);
        services.youtube.lyrics.text = "Test lyrics for the big view".into();
        p.lyrics_expanded = true;
        t.settle();
        assert!(t.has_text("Test lyrics for the big view"));
        assert!(!t.has_text("Play a track to see its lyrics"));
    }

    #[test]
    fn saved_video_shuffle_survives_skip_and_auto_advance() {
        let mut t = fixture();
        let ctx = t.harness.ctx.clone();
        let p = t.player();
        let first = p.library.track_id((0, 0)).unwrap();
        let last = p.library.track_id((0, 1)).unwrap();
        p.start(last, &ctx);
        assert_eq!(p.adjacent_embed_track(last, 1), None);
        p.toggle_shuffle();
        assert_eq!(p.adjacent_embed_track(last, 1), Some(first));
        t.settle();
        t.click("Queue");
        assert!(t.has_text("Up next"));
        t.player().dialogs.services.embedded.ended = true;
        t.settle();
        let p = t.player();
        assert_eq!(p.transport_id(), Some(first));
        assert_eq!(p.adjacent_embed_track(first, 1), None);
        p.run_transport_command(crate::taskbar::Command::Previous, &ctx);
        assert_eq!(p.transport_id(), Some(last));
        p.toggle_shuffle();
        assert_eq!(p.adjacent_embed_track(last, 1), None);
    }
    #[test]
    fn youtube_queue_and_mini_follow_active_track() {
        let mut t = fixture();
        let ctx = t.harness.ctx.clone();
        let p = t.player();
        let first = p.library.track_id((0, 0)).unwrap();
        let second = p.library.track_id((0, 1)).unwrap();
        p.start(first, &ctx);
        t.settle();
        t.click("Queue");
        assert!(t.has_text("Up next"));
        t.click("Second");
        assert_eq!(t.player().transport_id(), Some(second));
        assert!(t.has("End of queue"));
        t.player().mini_player_open = true;
        t.settle();
        assert!(t.has("Mini player"));
        assert!(!t.has("Nothing playing"));
        t.player().mini_player_open = false;
        t.settle();
        t.click("Lyrics");
        assert!(t.has("Search lyrics"));
    }
    #[cfg(windows)]
    #[test]
    fn tools_menu_cuts_out_video_until_closed() {
        let mut t = fixture();
        let ctx = t.harness.ctx.clone();
        let p = t.player();
        let id = p.library.track_id((0, 0)).unwrap();
        p.start(id, &ctx);
        t.settle();
        let rect = t.player().dialogs.services.embedded.video_rect.unwrap();
        let bounds = [rect.left(), rect.top(), rect.width(), rect.height()]
            .map(|v| (v * ctx.pixels_per_point()).round() as i32);
        let cuts = || crate::services::embedded::video_cutouts(&ctx, bounds);
        assert!(cuts().is_empty());
        t.click("Tools");
        assert!(t.has("Rip audio CD…"));
        assert!(!cuts().is_empty());
        t.click("Tools");
        t.settle();
        assert!(cuts().is_empty());
        assert_eq!(t.player().dialogs.services.embedded.row, Some(id));
    }
    #[test]
    fn minimizing_keeps_the_video_session_and_restores_its_panel() {
        let mut t = fixture();
        let ctx = t.harness.ctx.clone();
        let p = t.player();
        let id = p.library.track_id((0, 0)).unwrap();
        p.start(id, &ctx);
        t.settle();
        let host = &mut t.player().dialogs.services.embedded;
        host.playing = true;
        host.elapsed = std::time::Duration::from_secs(17);
        let rect = host.video_rect.unwrap();
        for minimized in [true, false] {
            t.harness
                .input_mut()
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .minimized = Some(minimized);
            t.settle();
            let host = &t.player().dialogs.services.embedded;
            assert_eq!(host.row, Some(id));
            assert!(host.playing);
            assert_eq!(host.elapsed.as_secs(), 17);
            assert_eq!(host.video_rect, Some(rect));
        }
    }

    #[test]
    fn switching_video_clears_stale_fullscreen() {
        let mut t = fixture();
        let ctx = t.harness.ctx.clone();
        let p = t.player();
        let id = p.library.track_id((0, 0)).unwrap();
        p.start(id, &ctx);
        let host = &mut p.dialogs.services.embedded;
        let old = host.fullscreen.clone();
        old.set(true);
        host.play("ytZYXWVUTSRQP".into(), id);
        old.set(true);
        assert!(!host.fullscreen.get());
    }
    #[test]
    fn fullscreen_keeps_video_and_exits_on_escape_or_stop() {
        let mut t = fixture();
        let ctx = t.harness.ctx.clone();
        let p = t.player();
        let id = p.library.track_id((0, 1)).unwrap();
        p.start(id, &ctx);
        t.settle();
        assert!(!t.has("Full screen"));
        // Simulate the WebView2 fullscreen-element event from YouTube.
        t.player().dialogs.services.embedded.fullscreen.set(true);
        t.settle();
        assert!(t.player().dialogs.services.youtube.fullscreen_active);
        assert_eq!(
            t.player().dialogs.services.embedded.video_rect,
            Some(ctx.viewport_rect())
        );
        assert!(!t.has("Search lyrics"));
        t.harness.key_press(egui::Key::Escape);
        t.settle();
        assert!(!t.player().dialogs.services.youtube.fullscreen_active);
        assert_eq!(t.player().dialogs.services.embedded.row, Some(id));
        assert!(t.has("Search lyrics"));
        t.player().dialogs.services.embedded.fullscreen.set(true);
        t.settle();
        t.player().stop();
        t.settle();
        assert!(!t.player().dialogs.services.youtube.fullscreen_active);
    }
    #[test]

    fn linked_rows_use_transport_and_discard_late_results() {
        let mut t = fixture();
        let ctx = t.harness.ctx.clone();
        let p = t.player();
        let first = p.library.track_id((0, 0)).unwrap();
        let second = p.library.track_id((0, 1)).unwrap();
        let (tx, rx) = mpsc::channel();
        p.dialogs.services.youtube.pending = Some((first, String::new(), rx));
        p.start(second, &ctx);
        assert!(tx.send(Ok("abcdefghijk".into())).is_err());
        assert_eq!(p.transport_id(), Some(second));
        assert!(p.dialogs.services.embedded.video());
        t.settle();
        assert!(t.has("Search lyrics"));
        assert!(!t.has("Stop video"));
        let p = t.player();
        assert!(p.video_activity().is_none());
        p.dialogs.services.embedded.playing = true;
        p.dialogs.services.embedded.duration = std::time::Duration::from_secs(60);
        let a = p.video_activity().unwrap();
        assert_eq!(a.title, "Second");
        assert_eq!(a.artist, "Test artist");
        assert!(a.artwork.contains("12345678901"));
        p.dialogs.services.embedded.playing = false;
        let p = t.player();
        p.run_transport_command(crate::taskbar::Command::Previous, &ctx);
        assert_eq!(p.transport_id(), Some(first));
        p.run_transport_command(crate::taskbar::Command::Next, &ctx);
        assert_eq!(p.transport_id(), Some(second));
        p.stop();
        assert!(p.transport_id().is_none());
    }
    #[test]
    fn manual_links_survive_library_reload() {
        let mut t = fixture();
        let data = serde_json::to_vec(&t.player().library).unwrap();
        let restored: crate::library::Library = serde_json::from_slice(&data).unwrap();
        assert_eq!(restored.youtube_links.len(), 2);
    }
}
