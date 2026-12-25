//! A separate, non-focused view shares the Web Player profile. Reading a list
//! must never navigate the page currently playing music.
use super::{Duration, HOME, Instant, PhysicalPosition, PhysicalSize, Player, WebView, egui, mpsc};
use crate::services::{Account, Link, List, Service, native};
use std::collections::{BTreeMap, HashSet};

const READ: &str = include_str!("../spotify_library.js");
#[derive(serde::Deserialize)]
struct Batch {
    path: String,
    rows: Vec<Row>,
    end: bool,
    total: usize,
    #[serde(default)]
    unavailable: usize,
    #[serde(default)]
    scan_step: u16,
}
#[derive(serde::Deserialize)]
struct Row {
    id: String,
    title: String,
    cover: Option<String>,
    index: Option<usize>,
    artist: Option<String>,
    album: Option<String>,
    seconds: Option<u64>,
}
fn valid(id: &str) -> bool {
    id.len() == 22 && id.bytes().all(|c| c.is_ascii_alphanumeric())
}
#[derive(Default)]
pub(super) struct Scan {
    list: Option<List>,
    view: Option<WebView>,
    response: Option<mpsc::Receiver<String>>,
    last: Option<Instant>,
    progress: Option<Instant>,
    end_count: u8,
    scan_step: u16,
    lists: Vec<List>,
    seen: HashSet<String>,
    published: usize,
    songs: BTreeMap<usize, Row>,
}
impl Scan {
    pub(super) fn new(list: List) -> Self {
        Self {
            list: Some(list),
            ..Default::default()
        }
    }
    fn route(&self) -> String {
        self.list.as_ref().map_or_else(
            || "/collection/playlists".into(),
            |l| format!("/playlist/{}", l.id),
        )
    }
    fn accept(&mut self, b: Batch) -> Result<bool, &'static str> {
        if b.path != self.route() && !(self.list.is_none() && b.path == "/collection") {
            return Ok(false);
        }
        // A catalog can contain hundreds of album-only rows between playlists.
        // Rechecking those rows in reverse should not trigger the idle timeout.
        if self.list.is_none() && b.scan_step > self.scan_step && b.scan_step <= 4096 {
            self.scan_step = b.scan_step;
            self.progress = Some(Instant::now());
        }
        let before = self.seen.len() + self.songs.len();
        for r in b.rows {
            if !valid(&r.id) || r.title.trim().is_empty() {
                continue;
            }
            if self.list.is_some() {
                if let Some(i) = r.index {
                    self.songs.insert(i, r);
                }
            } else if self.seen.insert(r.id.clone()) {
                self.lists.push(List {
                    id: r.id,
                    name: r.title,
                    cover: r.cover,
                    ..Default::default()
                });
            }
        }
        if self.seen.len() + self.songs.len() != before {
            self.progress = Some(Instant::now());
            self.end_count = 0;
        } else if b.end {
            self.end_count += 1;
        } else {
            self.end_count = 0;
        }
        if self.end_count < 3 {
            return Ok(false);
        }
        if self.list.is_some()
            && (self.songs.is_empty() || self.songs.len() + b.unavailable + 1 < b.total)
        {
            return Err(
                "Spotify did not load every track. Your saved playlist was kept. Try again.",
            );
        }
        if self.lists.is_empty() && self.list.is_none() {
            return Err("No readable Spotify playlists.");
        }
        Ok(true)
    }
    fn poll(&mut self, frame: &eframe::Frame, ctx: &egui::Context) -> Result<bool, &'static str> {
        if self.view.is_none() {
            let url = format!("{HOME}{}", self.route());
            let v = Player::create(frame, &url).ok_or("Could not open Spotify library.")?;
            // A hidden WebView suspends virtual scrolling. Keep the viewport off the client area.
            v.set_bounds(wry::Rect {
                position: PhysicalPosition::new(-1400, 0).into(),
                // Keep more virtualized sidebar rows mounted during catalog scans.
                size: PhysicalSize::new(1200u32, 2200u32).into(),
            })
            .map_err(|_| "Spotify library unavailable.")?;
            v.set_visible(true)
                .map_err(|_| "Spotify library unavailable.")?;
            self.view = Some(v);
            self.progress = Some(Instant::now());
        }
        if self
            .progress
            .is_some_and(|t| t.elapsed() > Duration::from_secs(22))
        {
            if self.list.is_none() && !self.lists.is_empty() {
                return Err(
                    "Spotify stopped loading. Showing the playlists found so far. Refresh to retry.",
                );
            }
            return Err(
                "Spotify stopped responding. Open Spotify to check your sign-in, then refresh.",
            );
        }
        if let Some(rx) = &self.response
            && let Ok(json) = rx.try_recv()
        {
            self.response = None;
            if let Ok(batch) = serde_json::from_str::<Batch>(&json)
                && self.accept(batch)?
            {
                return Ok(true);
            }
        }
        ctx.request_repaint_after(Duration::from_millis(140));
        if self.response.is_none()
            && self
                .last
                .is_none_or(|t| t.elapsed() >= Duration::from_millis(125))
        {
            let (tx, rx) = mpsc::channel();
            let wake = ctx.clone();
            let v = self.view.as_ref().unwrap();
            if v.url()
                .is_ok_and(|s| s.starts_with("https://open.spotify.com/"))
            {
                v.evaluate_script_with_callback(READ, move |json| {
                    let _ = tx.send(json);
                    wake.request_repaint();
                })
                .map_err(|_| "Spotify library unavailable.")?;
                self.response = Some(rx);
            }
            self.last = Some(Instant::now());
        }
        Ok(false)
    }
    fn finish(self, account: &mut Account) {
        if let Some(list) = self.list {
            let tracks = self
                .songs
                .into_values()
                .map(|r| {
                    let mut url = format!("https://music-service.invalid/spotify/web/{}", r.id);
                    if let Some(key) = r
                        .cover
                        .filter(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                    {
                        url.push_str("?art=");
                        url.push_str(&key);
                    }
                    crate::stream::media_entry(
                        &url,
                        &crate::stream::MediaTrack {
                            title: r.title,
                            artist: r.artist.unwrap_or_default(),
                            album: r.album.unwrap_or_default(),
                            duration: r.seconds.map(Duration::from_secs),
                            number: None,
                        },
                    )
                })
                .collect::<Vec<_>>();
            let link = Link {
                service: Service::Spotify,
                id: list.id,
                cover: list.cover,
                hidden: false,
                fingerprint: None,
                youtube_fallbacks: Default::default(),
            };
            account.ready = Some(native::Import {
                total: tracks.len(),
                matched: 0,
                lists: vec![(format!("Spotify · {}", list.name), tracks, link)],
            });
        } else {
            account.web_lists = self.lists;
            account.reveal = true;
        }
    }
}
impl Player {
    pub(in crate::services) fn load_playlist(&mut self, list: List) {
        if !valid(&list.id) {
            return;
        }
        // Preserve the library scroll position while opening an early result.
        if self.scan.as_ref().is_some_and(|s| s.list.is_none()) {
            self.resume_catalog = self.scan.take();
        }
        self.scan = Some(Scan::new(list));
        self.message = "Loading Spotify playlist…".into();
    }
    pub(in crate::services) fn sync_library(
        &mut self,
        frame: &eframe::Frame,
        ctx: &egui::Context,
        account: &mut Account,
    ) {
        if self.clear_lists {
            account.web_lists.clear();
            self.clear_lists = false;
        }
        if account.ready.is_some() || account.pending.is_some() || account.job.is_some() {
            return;
        }
        if self.scan.is_none()
            && let Some(mut paused) = self.resume_catalog.take()
        {
            paused.progress = Some(Instant::now());
            self.scan = Some(paused);
        }
        let Some(scan) = &mut self.scan else { return };
        match scan.poll(frame, ctx) {
            Ok(false) => {
                if scan.list.is_none() && scan.lists.len() > scan.published {
                    for list in &scan.lists[scan.published..] {
                        if !account.web_lists.iter().any(|old| old.id == list.id) {
                            account.web_lists.push(list.clone());
                        }
                    }
                    if scan.published == 0 {
                        account.reveal = true;
                    }
                    scan.published = scan.lists.len();
                }
            }
            Ok(true) => {
                self.scan.take().unwrap().finish(account);
                if self.message == "Loading Spotify playlist…" {
                    self.message.clear();
                }
                account.message.clear();
                ctx.request_repaint();
            }
            Err(e) => {
                self.scan = None;
                self.message = e.into();
                account.message = e.into();
                ctx.request_repaint();
            }
        }
    }
    pub(crate) fn scan_count(&self) -> usize {
        self.scan
            .as_ref()
            .map_or(0, |s| s.lists.len() + s.songs.len())
    }
    pub(crate) fn scanning(&self) -> bool {
        self.scan.is_some()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    const ID: &str = "37i9dQZF1DXcBWIGoYBM5M";
    fn row(i: usize) -> Row {
        Row {
            id: "0VjIjW4GlUZAMYd2vXMi3b".into(),
            title: format!("Track {i}"),
            artist: Some("Artist".into()),
            index: Some(i),
            album: None,
            seconds: Some(198),
            cover: Some("ab67616d000048510893a0c33fd4b8497b0ef2f6".into()),
        }
    }
    fn batch(indices: &[usize]) -> Batch {
        Batch {
            path: format!("/playlist/{ID}"),
            rows: indices.iter().copied().map(row).collect(),
            total: 4,
            unavailable: 0,
            scan_step: 0,
            end: true,
        }
    }
    #[test]
    fn catalog_movement_counts_once_even_without_playlist_rows() {
        let mut scan = Scan::default();
        for step in [2, 2, 1, 4097] {
            let mut page = batch(&[]);
            page.path = scan.route();
            page.end = false;
            page.scan_step = step;
            let previous = scan.progress;
            assert!(!scan.accept(page).unwrap());
            assert_eq!(scan.scan_step, 2);
            assert!(scan.progress.is_some());
            if previous.is_some() {
                assert_eq!(scan.progress, previous);
            }
        }
    }
    #[test]
    fn library_reveals_once_and_deduplicates_by_id() {
        let mut scan = Scan::default();
        for _ in 0..4 {
            let mut page = batch(&[2, 3]);
            page.path = scan.route();
            scan.accept(page).unwrap();
        }
        let mut t = crate::ui_tests::TestPlayer::new();
        let account = &mut t.player().dialogs.services.accounts[0];
        scan.finish(account);
        assert!(account.reveal);
        assert_eq!(account.web_lists.len(), 1);
        t.settle();
        assert!(t.has("Track 2"));
        t.click("Track 2");
        assert!(t.player().dialogs.services.spotify_player.scanning());
    }
    #[test]
    fn overlapping_batches_keep_repeated_songs_and_start_without_link_entry() {
        let mut scan = Scan::new(List {
            id: ID.into(),
            name: "Public list".into(),
            ..Default::default()
        });
        assert!(!scan.accept(batch(&[2, 3])).unwrap());
        for _ in 0..3 {
            assert!(!scan.accept(batch(&[3, 4])).unwrap());
        }
        assert!(scan.accept(batch(&[3, 4])).unwrap());
        let mut t = crate::ui_tests::TestPlayer::new();
        let ctx = t.harness.ctx.clone();
        let p = t.player();
        scan.finish(&mut p.dialogs.services.accounts[0]);
        p.poll_music_services(&ctx);
        let list = p.library.selected;
        let tracks = &p.library.playlists[list].tracks;
        assert_eq!(tracks.len(), 3);
        assert_eq!(crate::stream::media(&tracks[0]).unwrap().title, "Track 2");
        assert!(crate::services::web_track(&tracks[2]));
        assert!(!crate::services::eligible(&tracks[2]));
        p.start_playlist(list, &ctx);
        assert!(p.dialogs.services.spotify_player.requested);
        assert_eq!(
            p.dialogs
                .services
                .spotify_player
                .pending
                .as_ref()
                .unwrap()
                .0,
            "/track/0VjIjW4GlUZAMYd2vXMi3b"
        );
    }
    #[test]
    fn opening_an_early_result_keeps_the_library_scan() {
        let mut p = Player::default();
        p.refresh_library();
        p.load_playlist(List {
            id: ID.into(),
            ..Default::default()
        });
        assert!(p.resume_catalog.as_ref().unwrap().list.is_none());
        assert_eq!(p.scan.unwrap().list.unwrap().id, ID);
    }
    #[test]
    fn unplayable_rows_do_not_block_a_complete_playlist() {
        let mut scan = Scan::new(List {
            id: ID.into(),
            ..Default::default()
        });
        for n in 0..4 {
            let mut page = batch(&[2, 4]);
            page.unavailable = 1;
            assert_eq!(scan.accept(page).unwrap(), n == 3);
        }
        assert_eq!(scan.songs.len(), 2);
    }
    #[test]
    fn truncated_load_cannot_replace_saved_playlist() {
        let mut scan = Scan::new(List {
            id: ID.into(),
            ..Default::default()
        });
        for _ in 0..3 {
            assert!(!scan.accept(batch(&[2, 4])).unwrap());
        }
        assert!(scan.accept(batch(&[2, 4])).is_err());
    }
}
