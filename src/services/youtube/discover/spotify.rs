use super::*;
use std::time::Instant;
use wry::{
    WebView,
    dpi::{PhysicalPosition, PhysicalSize},
};

const READ: &str = include_str!("../../spotify_search.js");
#[derive(serde::Deserialize)]
struct Batch {
    path: String,
    rows: Vec<Row>,
    end: bool,
}
#[derive(serde::Deserialize)]
struct Row {
    id: String,
    title: String,
    artist: String,
    primary: Option<String>,
    album: Option<String>,
    cover: Option<String>,
    seconds: Option<u64>,
}
fn valid_id(id: &str) -> bool {
    id.len() == 22 && id.bytes().all(|c| c.is_ascii_alphanumeric())
}
fn route(q: &str, section: &Section, artists: bool) -> String {
    match section {
        Section::Record { key, .. } => format!("/album/{key}"),
        Section::Artist { name, .. } => route(name, &Section::Songs, false),
        _ => {
            let mut u = url::Url::parse("https://open.spotify.com/").unwrap();
            u.path_segments_mut()
                .unwrap()
                .push("search")
                .push(q)
                .push(if artists {
                    "artists"
                } else if matches!(section, Section::Albums) {
                    "albums"
                } else {
                    "tracks"
                });
            u.path().into()
        }
    }
}
fn hit(r: Row, section: &Section, artists: bool) -> Option<Hit> {
    if !valid_id(&r.id) || r.title.trim().is_empty() {
        return None;
    }
    let card = matches!(section, Section::Albums);
    let mut art = r
        .cover
        .filter(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()));
    let mut album = r.album.unwrap_or_default();
    if let Section::Record { title, cover, .. } = section {
        album = title.clone();
        if art.is_none() {
            art = cover
                .as_deref()
                .and_then(|p| stream::url(p).split_once("?art="))
                .map(|(_, a)| a.into());
        }
    }
    let song = stream::MediaTrack {
        title: r.title,
        artist: if artists && card {
            "Artist".into()
        } else {
            r.artist
        },
        album,
        number: None,
        duration: r.seconds.map(Duration::from_secs),
    };
    let cover = art.as_ref().map(|a| {
        PathBuf::from(format!(
            "https://music-service.invalid/spotify/cover?art={a}"
        ))
    });
    let path = if card {
        PathBuf::from(format!("{PREFIX}album/{}", r.id))
    } else {
        let mut url = format!("https://music-service.invalid/spotify/web/{}", r.id);
        if let Some(a) = art {
            url.push_str("?art=");
            url.push_str(&a);
        }
        stream::media_entry(&url, &song)
    };
    Some(Hit {
        artist_key: r.primary.filter(|p| valid_id(p)),
        id: TrackId(rand::random()),
        path,
        cover,
        song,
    })
}
pub(super) struct Job {
    route: String,
    view: Option<WebView>,
    response: Option<mpsc::Receiver<String>>,
    last: Option<Instant>,
    progress: Instant,
    idle: u8,
}
impl Job {
    pub(super) fn new(q: &str, section: &Section, artists: bool, artist_albums: bool) -> Self {
        let target = match section {
            Section::Artist { name, .. } if artist_albums => route(name, &Section::Albums, false),
            _ => route(q, section, artists),
        };
        Self {
            route: target,
            view: None,
            response: None,
            last: None,
            progress: Instant::now(),
            idle: 0,
        }
    }
    fn tick(&mut self, frame: &eframe::Frame, ctx: &egui::Context) -> Result<Option<Batch>> {
        if self.progress.elapsed() > Duration::from_secs(14) {
            return Err("Spotify did not return more matches.".into());
        }
        if self.view.is_none() {
            let url = format!("https://open.spotify.com{}", self.route);
            let v = crate::services::spotify_web::Player::create(frame, &url)
                .ok_or("Spotify WebView2 unavailable.")?;
            v.set_bounds(wry::Rect {
                position: PhysicalPosition::new(-1400, 0).into(),
                size: PhysicalSize::new(1200u32, 780u32).into(),
            })
            .map_err(|_| "Spotify search unavailable.")?;
            v.set_visible(true)
                .map_err(|_| "Spotify search unavailable.")?;
            self.view = Some(v);
        }
        ctx.request_repaint_after(Duration::from_millis(330));
        if let Some(rx) = &self.response
            && let Ok(json) = rx.try_recv()
        {
            self.response = None;
            if let Ok(b) = serde_json::from_str::<Batch>(&json)
                && b.path == self.route
            {
                return Ok(Some(b));
            }
        }
        if self.response.is_none()
            && self
                .last
                .is_none_or(|t| t.elapsed() > Duration::from_millis(300))
        {
            let (tx, rx) = mpsc::channel();
            let wake = ctx.clone();
            self.view
                .as_ref()
                .unwrap()
                .evaluate_script_with_callback(READ, move |json| {
                    let _ = tx.send(json);
                    wake.request_repaint();
                })
                .map_err(|_| "Spotify search unavailable.")?;
            self.response = Some(rx);
            self.last = Some(Instant::now());
        }
        Ok(None)
    }
}
fn scoped_hit(row: Row, section: &Section, artists: bool, artist_albums: bool) -> Option<Hit> {
    if let Section::Artist { key, .. } = section {
        if row.primary.as_ref() != Some(key) {
            return None;
        }
        if artist_albums {
            return hit(row, &Section::Albums, false);
        }
    }
    hit(row, section, artists)
}
impl Discovery {
    pub(in crate::services) fn sync_spotify(&mut self, frame: &eframe::Frame, ctx: &egui::Context) {
        let Some(mut job) = self.sp_job.take() else {
            return;
        };
        if !self.open || !self.spotify || crate::credentials::sandboxed() {
            return;
        }
        match job.tick(frame, ctx) {
            Err(e) => {
                self.message = e;
                self.sp_play = false;
                return;
            }
            Ok(Some(b)) => {
                let before = self.rows.len();
                let hits = b
                    .rows
                    .into_iter()
                    .filter_map(|r| scoped_hit(r, &self.section, self.sp_artists, self.sp_albums))
                    .collect::<Vec<_>>();
                if self.rows.is_empty() && matches!(self.section, Section::Songs) {
                    self.artist_id = hits
                        .iter()
                        .find(|r| {
                            r.song.artist.split(';').next().is_some_and(|a| {
                                a.trim().eq_ignore_ascii_case(self.submitted.trim())
                            })
                        })
                        .and_then(|r| r.artist_key.clone());
                }
                self.append_page(Page {
                    hits,
                    next: None,
                    sc_profile: None,
                    external: vec![],
                    artist_id: None,
                });
                if self.rows.len() > before {
                    job.progress = Instant::now();
                    job.idle = 0;
                    self.message.clear();
                    if self.sp_play {
                        self.sp_play = false;
                        let (tx, rx) = mpsc::channel();
                        let _ = tx.send(Ok(self.rows.as_ref().clone()));
                        self.play_request = Some((Arc::new(()), rx));
                    }
                } else if b.end {
                    job.idle += 1;
                }
                if job.idle >= 5
                    || (!matches!(self.section, Section::Artist { .. }) && self.rows.len() >= 500)
                {
                    if self.rows.is_empty() {
                        self.message = "No matching releases for this artist.".into();
                    }
                    self.sp_play = false;
                    return;
                }
            }
            Ok(None) => {}
        }
        self.sp_job = Some(job);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn query_is_a_single_path_segment() {
        assert_eq!(
            route("a/b #c", &Section::Songs, false),
            "/search/a%2Fb%20%23c/tracks"
        );
        assert_eq!(
            route("Test", &Section::Albums, true),
            "/search/Test/artists"
        );
    }
    #[test]
    fn spotify_selection_keeps_queue_transport_and_playlist() {
        let mut t = crate::ui_tests::TestPlayer::with_library(|l| {
            l.playlists[0].name = "Local mix".into();
        });
        let ctx = t.harness.ctx.clone();
        let d = &mut t.player().dialogs.services.youtube.discover;
        d.open = true;
        d.spotify = true;
        d.song_grid = true;
        d.submitted = "suicideboys".into();
        let rows: Vec<_> = ["South Side Suicide", "Avalon"]
            .into_iter()
            .enumerate()
            .map(|(i, title)| {
                hit(
                    Row {
                        id: format!("{i:022}"),
                        title: title.into(),
                        artist: "Test artist".into(),
                        album: None,
                        seconds: Some(200),
                        primary: None,
                        cover: Some("ab67616d000048518863bc11d2aa12b54f5aeb36".into()),
                    },
                    &Section::Songs,
                    false,
                )
                .unwrap()
            })
            .collect();
        let first = rows[0].id;
        let next = rows[1].id;
        d.rows = Arc::new(rows);
        t.settle();
        t.click("South Side Suicide");
        t.settle();
        let p = t.player();
        assert_eq!(p.dialogs.services.embedded.row, Some(first));
        assert!(p.dialogs.services.embedded.spotify);
        assert_eq!(p.discovery_neighbor(first, 1), Some(next));
        let art = p.video_art(first).unwrap();
        assert_eq!(
            super::super::sized_url(&art, 384),
            "https://i.scdn.co/image/ab67616d0000b2738863bc11d2aa12b54f5aeb36"
        );
        assert!(
            crate::services::track_link(p.video_path(first).unwrap())
                .unwrap()
                .ends_with("0000000000000000000000")
        );
        assert!(t.has("Lyrics"));
        t.click("Queue");
        assert!(t.has_text("Up next"));
        let d = &mut t.player().dialogs.services.youtube.discover;
        d.rows = Arc::new(vec![d.rows[0].clone()]);
        d.song_grid = false;
        t.settle();
        t.click("+ Add");
        t.click("Add to Local mix");
        let p = t.player();
        assert!(crate::services::web_track(
            &p.library.playlists[0].tracks[0]
        ));
        assert_eq!(p.dialogs.services.embedded.row, Some(first));
        let saved = p.library.track_id((0, 0)).unwrap();
        p.start(saved, &ctx);
        t.settle();
        assert_eq!(t.player().dialogs.services.embedded.row, Some(saved));
    }
    #[test]
    fn artist_pages_use_search_and_check_artist_ids() {
        let section = Section::Artist {
            key: "A".repeat(22),
            name: "Lil Peep".into(),
        };
        assert_eq!(
            Job::new("other", &section, true, false).route,
            "/search/Lil%20Peep/tracks"
        );
        assert_eq!(
            Job::new("other", &section, true, true).route,
            "/search/Lil%20Peep/albums"
        );
        let row = |key: &str| Row {
            id: "X".repeat(22),
            primary: Some(key.repeat(22)),
            title: "Song".into(),
            artist: "Lil Peep".into(),
            album: None,
            seconds: None,
            cover: None,
        };
        assert!(scoped_hit(row("B"), &section, false, false).is_none());
        assert!(scoped_hit(row("B"), &section, false, true).is_none());
        let release = scoped_hit(row("A"), &section, true, true).unwrap();
        assert_eq!(release.song.artist, "Lil Peep");
        assert!(stream::url(&release.path).contains("/album/"));
    }
    #[test]
    fn spotify_tracks_keep_source_on_save() {
        let row:Row=serde_json::from_str(r#"{"id":"0VjIjW4GlUZAMYd2vXMi3b","title":"Blinding Lights","artist":"The Weeknd","seconds":200,"cover":"ab67616d000048518863bc11d2aa12b54f5aeb36"}"#).unwrap();
        let saved = hit(row, &Section::Songs, false).unwrap().playlist_path();
        assert!(crate::services::web_track(&saved));
        assert_eq!(
            crate::services::track_link(&saved).unwrap(),
            "https://open.spotify.com/track/0VjIjW4GlUZAMYd2vXMi3b"
        );
        assert_eq!(
            stream::media(&saved).unwrap().duration,
            Some(Duration::from_secs(200))
        );
    }
}
