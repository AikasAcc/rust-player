//! Account authorization and restart handling. The public client ID belongs
//! to the application. No Spotify client secret is needed for PKCE.
use super::{Account, Reply, Service, auth, spotify_id_path, valid_id};
use eframe::egui;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Session {
    initialized: bool,
    pub(super) fetched: std::collections::HashSet<String>,
    pub(super) silent: bool,
    pub(super) refresh: Option<String>,
    pub(super) due: Option<Instant>,
    pub(super) warning: Option<String>,
}
fn configured_id() -> String {
    option_env!("RUST_PLAYER_SPOTIFY_CLIENT_ID")
        .map(str::to_owned)
        .or_else(|| std::env::var("RUST_PLAYER_SPOTIFY_CLIENT_ID").ok())
        .or_else(|| serde_json::from_slice::<String>(&std::fs::read(spotify_id_path()).ok()?).ok())
        .filter(|s| valid_id(s))
        .unwrap_or_default()
}
fn target(id: &str) -> String {
    format!("Rust Player/Spotify/{id}")
}
fn lifetime(seconds: Option<u64>) -> Duration {
    Duration::from_secs(seconds.unwrap_or(3600).clamp(10, 86400) * 9 / 10)
}
impl Session {
    pub(super) fn has_key(&self) -> bool {
        self.refresh.is_some()
    }
}
impl Account {
    pub(super) fn spotify_tick(&mut self, ctx: &egui::Context) {
        if !self.spotify.initialized {
            self.spotify.initialized = true;
            if crate::credentials::sandboxed() {
                return;
            }
            self.run(ctx, || {
                let id = configured_id();
                let saved = if cfg!(windows) && !id.is_empty() {
                    crate::credentials::read(&target(&id)).unwrap_or_default()
                } else {
                    None
                };
                Ok(Reply::Configured(id, saved))
            });
            return;
        }
        if let Some(due) = self.spotify.due {
            if Instant::now() < due {
                ctx.request_repaint_after(due.saturating_duration_since(Instant::now()));
                return;
            }
            if self.job.is_some() || self.ready.is_some() || self.pending.is_some() {
                return;
            }
            self.spotify.due = None;
            let Some(refresh) = self.spotify.refresh.clone() else {
                self.token.clear();
                self.message = "Spotify session expired. Sign in again.".into();
                return;
            };
            self.spotify.silent = true;
            let id = self.client.clone();
            self.run(ctx, move || {
                auth::refresh(&id, &refresh).map(Reply::Refreshed)
            });
        }
    }
    pub(super) fn accept_token(&mut self, t: auth::Token, renewal: bool, ctx: &egui::Context) {
        let initial = self.token.is_empty() || !renewal;
        self.spotify.due = Some(Instant::now() + lifetime(t.expires_in));
        self.token = t.access_token;
        if !renewal {
            self.spotify.refresh = None;
        }
        if let Some(refresh) = t.refresh_token.filter(|s| !s.is_empty()) {
            if cfg!(windows) && crate::credentials::write(&target(&self.client), &refresh).is_err()
            {
                self.spotify.warning = Some(
                    "Windows could not save this session. Sign in again after restart.".into(),
                );
            }
            self.spotify.refresh = Some(refresh);
        } else if !renewal && cfg!(windows) {
            let _ = crate::credentials::delete(&target(&self.client));
        }
        if initial {
            self.selected = None;
            self.signing_in = true;
            self.spotify.silent = renewal;
            self.load(Service::Spotify, ctx, false);
        } else {
            self.spotify.silent = false;
        }
    }
    pub(super) fn clear_spotify(&mut self) {
        let id = std::mem::take(&mut self.client);
        let failed =
            cfg!(windows) && !id.is_empty() && crate::credentials::delete(&target(&id)).is_err();
        *self = Self {
            client: id,
            ..Default::default()
        };
        self.spotify.initialized = true;
        if failed {
            self.spotify.warning = Some("Could not clear the Windows credential.".into());
        }
    }
    pub(super) fn sign_in(&mut self, ui: &mut egui::Ui) {
        if ui
            .add_enabled(
                valid_id(&self.client),
                egui::Button::new("Sign in with Spotify"),
            )
            .clicked()
        {
            self.begin_login(Service::Spotify, ui);
        }
        ui.collapsing("Playlist editing setup", |ui| {
            ui.label("Optional Spotify API access for direct saves. Web Player sign-in works separately.");
            ui.hyperlink_to("Spotify Dashboard", "https://developer.spotify.com/dashboard");
            ui.label("Redirect URI");
            ui.code(auth::REDIRECT);
            ui.add(egui::TextEdit::singleline(&mut self.client).hint_text("Client ID").char_limit(32));
            if ui.add_enabled(valid_id(&self.client), egui::Button::new("Remember client ID")).clicked() && let Err(e)=crate::library::save_json(&self.client,&spotify_id_path()) {
                self.message=format!("Could not save client ID: {e}");
            }
            ui.weak("Personal apps require a Premium app owner. Never enter a client secret.");
        });
    }
}
fn image_key(key: &str) -> bool {
    key.len() == 40 && key.bytes().all(|b| b.is_ascii_hexdigit())
}
pub(super) fn image(images: &serde_json::Value) -> Option<String> {
    images
        .as_array()?
        .iter()
        .rev()
        .filter_map(|v| v["url"].as_str()?.strip_prefix("https://i.scdn.co/image/"))
        .find(|k| image_key(k))
        .map(str::to_owned)
}
impl super::Link {
    pub(crate) fn spotify_url(&self) -> Option<String> {
        if self.service != Service::Spotify {
            return None;
        }
        if self.id == "spotify:liked" {
            return Some("https://open.spotify.com/collection/tracks".into());
        }
        (self.id.len() == 22 && self.id.bytes().all(|c| c.is_ascii_alphanumeric()))
            .then(|| format!("https://open.spotify.com/playlist/{}", self.id))
    }
    pub(crate) fn spotify_cover(&self) -> Option<std::path::PathBuf> {
        self.spotify_url()?;
        Some(
            format!(
                "https://music-service.invalid/spotify/cover?art={}",
                self.cover.as_ref()?
            )
            .into(),
        )
    }
}
pub(crate) fn track_link(path: &std::path::Path) -> Option<String> {
    super::native::spotify_track(path).map(|id| format!("https://open.spotify.com/track/{id}"))
}
// Spotify renders 64px thumbnails in its track table. Prefer the corresponding
// 640px album image, retaining the supplied key when no larger image exists.
pub(crate) fn large_image(key: &str) -> Option<String> {
    if !image_key(key) {
        return None;
    }
    // Covers can also arrive from the now-playing widget at intermediate sizes.
    if !key.starts_with("ab67616d") || key.starts_with("ab67616d0000b273") {
        return None;
    }
    let tail = &key[16..];
    Some(format!("ab67616d0000b273{tail}"))
}
pub(crate) fn art_bytes(path: &std::path::Path) -> Option<Vec<u8>> {
    let (_, key) = crate::stream::url(path)
        .strip_prefix("https://music-service.invalid/spotify/")?
        .split_once("?art=")?;
    if crate::credentials::sandboxed() || !image_key(key) {
        return None;
    }
    large_image(key)
        .as_deref()
        .and_then(fetch_image)
        .or_else(|| fetch_image(key))
}
fn fetch_image(key: &str) -> Option<Vec<u8>> {
    let mut response = super::agent()
        .get(format!("https://i.scdn.co/image/{key}"))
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
    fn renewal_is_bounded_and_early() {
        assert_eq!(lifetime(Some(3600)).as_secs(), 3240);
        assert!(lifetime(Some(0)).as_secs() > 0);
        assert!(lifetime(Some(u64::MAX)).as_secs() < 86400);
        assert_ne!(target("a"), target("b"));
    }
    #[test]
    fn refresh_without_rotation_keeps_old_key() {
        let mut a = Account {
            token: "old".into(),
            ..Default::default()
        };
        a.spotify.refresh = Some("saved".into());
        let t = serde_json::from_str(r#"{"access_token":"new","expires_in":3600}"#).unwrap();
        a.accept_token(t, true, &egui::Context::default());
        assert_eq!(a.token, "new");
        assert_eq!(a.spotify.refresh.as_deref(), Some("saved"));
        assert!(a.job.is_none());
    }

    #[test]
    #[ignore = "Uses public Spotify artwork over HTTPS"]
    fn spotify_live_cover_resolution() {
        let key = "ab67616d0000485119488f7fd8a0539538846f2c";
        for url in [
            format!("https://music-service.invalid/spotify/cover?art={key}"),
            format!("https://music-service.invalid/catalog/image/https://i.scdn.co/image/{key}"),
        ] {
            let bytes = crate::services::art_bytes(std::path::Path::new(&url)).unwrap();
            let image = image::load_from_memory(&bytes).unwrap();
            println!("{url} -> {}", image.width());
            assert!(image.width() >= 640);
        }
    }
    #[test]
    fn thumbnails_accept_only_spotify_cdn_keys() {
        let good = "1".repeat(40);
        assert_eq!(
            image(&serde_json::json!([{"url":format!("https://i.scdn.co/image/{good}")}])),
            Some(good)
        );
        assert_eq!(
            image(&serde_json::json!([{"url":"https://example.com/image/key"}])),
            None
        );
    }

    #[test]
    fn startup_reply_restores_refresh_without_persisting_access() {
        let mut a = Account::default();
        let ctx = egui::Context::default();
        let (tx, rx) = std::sync::mpsc::channel();
        a.job = Some(rx);
        tx.send(Ok(Reply::Configured("test".into(), Some("stored".into()))))
            .unwrap();
        a.poll(Service::Spotify, &ctx);
        assert!(a.spotify.due.is_some());
        assert!(a.token.is_empty());
        assert!(a.spotify.has_key());
        assert!(!a.reveal);
    }
    #[test]
    fn offline_renewal_retains_credential_and_backs_off() {
        let mut a = Account::default();
        a.spotify.refresh = Some("test".into());
        a.spotify.silent = true;
        let (tx, rx) = std::sync::mpsc::channel();
        a.job = Some(rx);
        tx.send(Err("offline".into())).unwrap();
        a.poll(Service::Spotify, &egui::Context::default());
        assert!(a.spotify.has_key());
        assert!(a.spotify.due.unwrap() > Instant::now());
        assert_eq!(a.message, "offline");
    }
}
