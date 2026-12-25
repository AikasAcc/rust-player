//! Prepare just the next track page. The Web Player alone controls audio buffering.
//! Never issue playback commands or transfer the active device during preparation.
use super::{HOME, Player, WebView};
use crate::{TrackId, gapless_ui::Repeat, services};
use eframe::egui;
use std::time::{Duration, Instant};

const STABLE: Duration = Duration::from_millis(850);

#[derive(Default)]
pub(super) struct Ahead {
    candidate: Option<(TrackId, Instant)>,
    attempted: bool,
    route: Option<String>,
}

impl Ahead {
    pub(super) fn matches(&self, wanted: Option<&str>, actual: Option<&str>) -> bool {
        wanted.is_some() && self.route.as_deref() == wanted && actual == wanted
    }

    fn wait(&mut self, next: TrackId, now: Instant) -> Duration {
        if self.candidate.is_none_or(|(id, _)| id != next) {
            self.candidate = Some((next, now));
            self.attempted = false;
        }
        let (_, since) = self.candidate.unwrap();
        STABLE.saturating_sub(now.saturating_duration_since(since))
    }
}

pub(super) fn navigate(view: &WebView, route: &str, preview: bool) -> bool {
    let js = format!(
        "{}({},{preview})",
        include_str!("../spotify_route.js").trim(),
        serde_json::Value::String(route.to_owned())
    );
    view.evaluate_script(&js).is_ok()
}

impl Player {
    fn may_prepare(&self) -> bool {
        !self.shown
            && !self.requested
            && !self.loading_track()
            && self.failed_target.is_none()
            && !self.status.login
            && !self.status.ad
            && self.scan.is_none()
            && !self.selection.completed
            && (!self.active
                || (self.status.signed
                    && self.status.playing
                    && !self.selection.id.is_empty()
                    && self.verified(&self.status)
                    && !self.status.rejected))
    }

    fn prepare_page(&mut self, frame: &eframe::Frame, route: String) {
        if self.ahead.route.as_ref() == Some(&route) {
            return;
        }
        let dest = format!("{HOME}{route}");
        if self.active {
            let Some(view) = &self.view else {
                return;
            };
            let Some(current) = view.url().ok().and_then(|u| super::path(&u)) else {
                return;
            };
            if !current.starts_with("/track/") || current == route || !navigate(view, &route, true)
            {
                return;
            }
        } else {
            // Local -> Spotify: warm the same hidden child that will be used
            // on Next. It does not own the transport until a real request.
            if let Some(view) = &self.view {
                if view.load_url(&dest).is_err() {
                    return;
                }
            } else {
                self.view = Self::create(frame, &dest);
                self.set_silent(true);
                if self.view.is_none() || self.silent != Some(true) {
                    self.view = None;
                    return;
                }
            }
        }
        self.ahead.route = Some(route);
    }

    fn discard_preparation(&mut self) {
        if !self.active && self.ahead.route.is_some() {
            self.view = None;
            self.silent = None;
        }
        self.ahead = Default::default();
    }
}

impl crate::Player {
    fn next_for_spotify(&self) -> Option<TrackId> {
        if let Some(local) = &self.playing {
            if local.sink.is_paused() || self.sleep.at_end(local.id) {
                return None;
            }
            if let Some((_, id)) = self.play_queue.next() {
                return Some(id);
            }
            if self.library.repeat == Repeat::One {
                return None;
            }
            return self.next_cursor().and_then(|n| self.order.get(n).copied());
        }
        let host = &self.dialogs.services.embedded;
        let current = host.row?;
        if !host.playing {
            return None;
        }
        self.adjacent_embed_track(current, 1)
            .filter(|id| *id != current)
    }

    pub(crate) fn prepare_spotify_next(&mut self, frame: &eframe::Frame, ctx: &egui::Context) {
        let web = &self.dialogs.services.spotify_player;
        // A mixed queue goes through the asynchronous opener even when its
        // first candidate is a Spotify row. Keep its page until start() claims it.
        if self.opening()
            || self.dialogs.levels.retiring_spotify()
            || !web.may_prepare()
            || crate::credentials::sandboxed()
        {
            return;
        }
        let next = self.next_for_spotify().and_then(|id| {
            let p = self.video_path(id)?;
            services::web_track(p).then_some(id)
        });
        let web = &mut self.dialogs.services.spotify_player;
        let Some(next) = next else {
            web.discard_preparation();
            return;
        };
        let wait = web.ahead.wait(next, Instant::now());
        if !wait.is_zero() {
            ctx.request_repaint_after(wait);
            return;
        }
        if web.ahead.attempted {
            return;
        }
        web.ahead.attempted = true;
        let Some(route) = self
            .video_path(next)
            .and_then(services::track_link)
            .and_then(|link| super::path(&link))
        else {
            return;
        };
        let web = &mut self.dialogs.services.spotify_player;
        if route.strip_prefix("/track/") == Some(web.selection.id.as_str()) {
            return;
        }
        web.prepare_page(frame, route);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_tracks_the_edited_order_and_wraps_only_in_repeat_all() {
        let mut test = crate::ui_tests::TestPlayer::with_library(|l| {
            for n in 0..3 {
                l.playlists[0].tracks.push(crate::stream::media_entry(
                    &format!("https://music-service.invalid/spotify/web/{n:022}"),
                    &crate::stream::MediaTrack {
                        title: format!("Track {n}"),
                        ..Default::default()
                    },
                ));
            }
            l.rebuild_locations();
        });
        let p = test.player();
        let ids = p.library.playlists[0].ids.clone();
        p.order = vec![ids[0], ids[2], ids[1]];
        p.order_list = Some(0);
        p.cursor = 0;
        p.dialogs.services.embedded.row = Some(ids[0]);
        p.dialogs.services.embedded.spotify = true;
        p.dialogs.services.embedded.playing = true;
        assert_eq!(p.next_for_spotify(), Some(ids[2]));
        p.order.swap(1, 2);
        assert_eq!(p.next_for_spotify(), Some(ids[1]));
        p.cursor = 2;
        p.dialogs.services.embedded.row = Some(ids[2]);
        p.library.repeat = Repeat::Off;
        assert_eq!(p.next_for_spotify(), None);
        p.library.repeat = Repeat::All;
        assert_eq!(p.next_for_spotify(), Some(ids[0]));
    }
    #[test]
    fn only_a_stable_queue_head_can_be_prepared() {
        let mut ahead = Ahead::default();
        let now = Instant::now();
        assert_eq!(ahead.wait(TrackId(1), now), STABLE);
        let change = now + Duration::from_millis(600);
        assert_eq!(ahead.wait(TrackId(2), change), STABLE);
        assert!(!ahead.wait(TrackId(2), now + STABLE).is_zero());
        assert!(ahead.wait(TrackId(2), change + STABLE).is_zero());
    }
    #[test]
    fn never_reuse_a_different_page_or_a_redirect() {
        let a = Some("/track/AAAAAAAAAAAAAAAAAAAAAA");
        let b = Some("/track/BBBBBBBBBBBBBBBBBBBBBB");
        let ahead = Ahead {
            route: a.map(str::to_owned),
            ..Default::default()
        };
        assert!(ahead.matches(a, a));
        assert!(!ahead.matches(b, a));
        assert!(!ahead.matches(a, b));
        assert!(!ahead.matches(None, None));
        assert!(!ahead.matches(a, None));
    }
    #[test]
    fn login_ads_and_manual_selections_suspend_preparation() {
        let mut web = Player::default();
        assert!(web.may_prepare());
        web.status.login = true;
        assert!(!web.may_prepare());
        web.status.login = false;
        web.status.ad = true;
        assert!(!web.may_prepare());
        web.status.ad = false;
        web.request("spotify:track:AAAAAAAAAAAAAAAAAAAAAA");
        assert!(!web.may_prepare());
    }
}
