//! Public playlist import through the official SoundCloud Widget API.
use super::{Account, Result, native::Snapshot};
use eframe::egui;
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};
use wry::{WebView, WebViewBuilder, WebViewBuilderExtWindows};

pub(super) const HTML: &str = include_str!("soundcloud.html");
fn playlist(raw: &str) -> Option<String> {
    let u = url::Url::parse(raw.trim()).ok()?;
    if u.scheme() != "https"
        || !matches!(
            u.host_str(),
            Some("soundcloud.com" | "www.soundcloud.com" | "m.soundcloud.com")
        )
        || !u.username().is_empty()
        || u.password().is_some()
        || u.port().is_some()
    {
        return None;
    }
    let path = u.path().trim_matches('/');
    let parts: Vec<_> = path.split('/').collect();
    (parts.len() == 3
        && parts[1] == "sets"
        && parts.iter().all(|s| {
            !s.is_empty()
                && s.len() <= 256
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        }))
    .then(|| path.to_owned())
}
#[derive(serde::Deserialize)]
struct Song {
    id: String,
    title: String,
    artist: String,
    duration: u64,
}
fn snapshot(path: String, body: &str) -> Result<Snapshot> {
    let rows: Vec<Song> = serde_json::from_str(body).map_err(|_| "Invalid SoundCloud response.")?;
    if rows.is_empty() || rows.len() > 5000 {
        return Err("Playlist is empty or too large.".into());
    }
    let mut songs = Vec::new();
    let mut source_ids = Vec::new();
    for row in rows {
        if row.id.parse::<u64>().unwrap_or_default() == 0
            || row.title.trim().is_empty()
            || row.title.len() > 2048
            || row.artist.len() > 1024
        {
            return Err("Incomplete SoundCloud track.".into());
        }
        source_ids.push(Some(row.id));
        songs.push(crate::stream::MediaTrack {
            title: row.title,
            artist: row.artist,
            duration: (row.duration > 0).then(|| Duration::from_millis(row.duration)),
            ..Default::default()
        });
    }
    Ok(Snapshot {
        name: path
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .replace('-', " "),
        source_id: path,
        source_ids,
        songs,
    })
}
#[derive(Default)]
pub(super) struct Importer {
    url: String,
    requested: Option<String>,
    job: Option<Job>,
}
struct Job {
    _view: WebView,
    rx: mpsc::Receiver<String>,
    deadline: Instant,
    path: String,
}
impl Importer {
    pub(super) fn show(&mut self, ui: &mut egui::Ui, a: &mut Account) {
        ui.heading("Add a SoundCloud playlist");
        ui.label("Paste a public playlist link. No account needed.");
        ui.add(
            egui::TextEdit::singleline(&mut self.url)
                .desired_width(410.)
                .hint_text("https://soundcloud.com/artist/sets/playlist"),
        );
        if self.job.is_some() {
            ui.spinner();
            if ui.button("Cancel import").clicked() {
                self.job = None;
            }
        } else if ui
            .add_enabled(
                !self.url.trim().is_empty() && a.job.is_none(),
                egui::Button::new("Add to sidebar"),
            )
            .clicked()
        {
            if let Some(path) = playlist(&self.url) {
                self.requested = Some(path);
                a.message.clear();
            } else {
                a.message = "Use the full public soundcloud.com/artist/sets/playlist link.".into();
            }
        }
        ui.separator();
    }
    fn start(frame: &eframe::Frame, ctx: &egui::Context, path: String) -> Result<Job> {
        let url = format!("https://rpset.localhost/{path}");
        let allowed = url.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        let wake = ctx.clone();
        let err = tx.clone();
        let repaint = ctx.clone();
        let view = WebViewBuilder::new()
            .with_visible(false)
            .with_focused(false)
            .with_devtools(false)
            .with_https_scheme(true)
            .with_custom_protocol("rpset".into(), |_, _| {
                wry::http::Response::builder()
                    .header("Content-Type", "text/html; charset=utf-8")
                    .body(std::borrow::Cow::Borrowed(HTML.as_bytes()))
                    .unwrap()
            })
            .with_navigation_handler(move |s| s == "about:blank" || s == allowed)
            .with_download_started_handler(|_, _| false)
            .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
            .with_document_title_changed_handler(move |s| {
                if s == "rp-error" {
                    let _ = err.try_send(String::new());
                    repaint.request_repaint();
                }
            })
            .with_ipc_handler(move |req| {
                if req.uri().host() == Some("rpset.localhost") && req.body().len() <= 4_000_000 {
                    let _ = tx.try_send(req.into_body());
                    wake.request_repaint();
                }
            })
            .with_url(url)
            .build_as_child(frame)
            .map_err(|_| "Could not start SoundCloud. Check WebView2.")?;
        Ok(Job {
            _view: view,
            rx,
            deadline: Instant::now() + Duration::from_secs(20),
            path,
        })
    }
    pub(super) fn sync(&mut self, frame: &eframe::Frame, ctx: &egui::Context, a: &mut Account) {
        if let Some(path) = self.requested.take()
            && !crate::credentials::sandboxed()
        {
            match Self::start(frame, ctx, path) {
                Ok(job) => self.job = Some(job),
                Err(e) => a.message = e,
            }
            ctx.request_repaint();
        }
        let Some(job) = &self.job else { return };
        if a.job.is_some() || a.pending.is_some() || a.ready.is_some() {
            return;
        }
        match job.rx.try_recv() {
            Ok(s) if !s.is_empty() => match snapshot(job.path.clone(), &s) {
                Ok(list) => {
                    a.pending = Some(vec![list]);
                    self.url.clear();
                }
                Err(e) => a.message = e,
            },
            Err(mpsc::TryRecvError::Empty) if Instant::now() < job.deadline => {
                ctx.request_repaint_after(Duration::from_millis(250));
                return;
            }
            _ => a.message =
                "SoundCloud could not load this playlist. Check that it is public and embeddable."
                    .into(),
        }
        self.job = None;
        ctx.request_repaint();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn set_links_only() {
        assert_eq!(
            playlist("https://soundcloud.com/user/sets/test-list?si=test").as_deref(),
            Some("user/sets/test-list")
        );
        for s in [
            "https://soundcloud.com.evil.test/u/sets/p",
            "https://soundcloud.com/u/sets/p/s-token",
            "https://soundcloud.com/u/t",
        ] {
            assert!(playlist(s).is_none());
        }
    }
    #[test]
    fn widget_snapshot_preserves_rows() {
        let body = r#"[{"id":"123","title":"A","artist":"B","duration":4567}]"#;
        let list = snapshot("user/sets/test-list".into(), body).unwrap();
        assert_eq!(list.source_ids[0].as_deref(), Some("123"));
        assert_eq!(list.songs[0].title, "A");
        assert!(snapshot(String::new(), "[]").is_err());
    }
}
