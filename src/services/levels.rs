//! Shared-mode transitions retain the outgoing player until its volume reaches zero.
use crate::{Player, TrackId};
use eframe::egui;
use std::time::{Duration, Instant};
enum Source {
    Local(Box<crate::Playing>),
    Widget(Box<super::embedded::Embedded>),
    #[cfg(windows)]
    Spotify(Box<super::spotify_web::Player>),
}
struct Tail {
    source: Source,
    gain: f32,
}

// Both sources use one monotonic clock. Widget positions can arrive in
// half-second steps or jump after seeking and must never drive the envelope.
struct Fade {
    target: TrackId,
    requested: Instant,
    started: Option<Instant>,
    duration: f32,
    available: f32,
}
impl Fade {
    fn progress(&mut self, now: Instant, ready: bool) -> f32 {
        let wait = now.duration_since(self.requested).as_secs_f32();
        if self.started.is_none() {
            if !ready && wait < 3. && self.available - wait > 0.35 {
                return 0.;
            }
            self.duration = self.duration.min((self.available - wait).max(0.1));
            self.started = Some(now);
        }
        let x =
            (now.duration_since(self.started.unwrap()).as_secs_f32() / self.duration).clamp(0., 1.);
        smooth(x)
    }
}
fn smooth(x: f32) -> f32 {
    x * x * (3. - 2. * x)
}
impl Tail {
    fn update(&mut self, volume: f32, weight: f32) {
        let v = (volume * self.gain).min(1.) * weight;
        match &mut self.source {
            Source::Local(p) => p.sink.set_volume(v),
            Source::Widget(h) => h.fade_out(v),
            #[cfg(windows)]
            Source::Spotify(s) => s.apply_volume(v),
        }
    }
}
#[derive(Default)]
pub(crate) struct Levels {
    tail: Option<Tail>,
    incoming: Option<Fade>,
    meter: Meter,
    tick: Option<Instant>,
    gain: Option<f32>,
}
impl Levels {
    pub(crate) fn gain(&self) -> f32 {
        self.gain.unwrap_or(1.)
    }
}
#[derive(Default)]
struct Meter {
    id: Option<TrackId>,
    power: f32,
    count: u32,
    db: f32,
}
impl Meter {
    fn update(&mut self, samples: &[f32], scale: f32) -> f32 {
        if scale >= 0.02 && !samples.is_empty() {
            let energy =
                samples.iter().map(|x| x * x).sum::<f32>() / (samples.len() as f32 * scale * scale);
            // Ignore pauses, silence and quiet intros. Limit both gain and rate of change.
            if energy.is_finite() && energy > 0.0001 {
                self.count = (self.count + 1).min(120);
                self.power += (energy - self.power) / self.count as f32;
                if self.count >= 8 {
                    let target = (-18. - 10. * self.power.log10()).clamp(-10., 10.);
                    self.db += (target - self.db).clamp(-0.25, 0.18);
                }
            }
        }
        10f32.powf(self.db / 20.)
    }
}
impl Player {
    pub(crate) fn shared_fades(&self) -> bool {
        self.library.crossfade_seconds > 0
            && self.output_mode() == crate::audio::OutputMode::Shared
            && self.software_volume_available()
    }

    fn fade_next(&self, id: TrackId) -> Option<TrackId> {
        if self.playing.is_some() {
            return self
                .play_queue
                .next()
                .map(|(_, id)| id)
                .or_else(|| self.next_cursor().and_then(|i| self.order.get(i).copied()));
        }
        self.adjacent_embed_track(id, 1)
    }

    pub(crate) fn can_overlap(&self, next: TrackId) -> bool {
        if self.library.crossfade_seconds == 0 || self.transport_id() == Some(next) {
            return false;
        }
        let h = &self.dialogs.services.embedded;
        if h.row.is_some() {
            #[cfg(windows)]
            if h.spotify && self.dialogs.services.spotify_player.status.ad {
                return false;
            }
            return h.playing;
        }
        self.shared_fades()
            && self
                .playing
                .as_ref()
                .is_some_and(|p| !p.sink.is_paused() && !p.sink.empty() && !self.sleep.at_end(p.id))
    }

    // Only retire a source once its successor has resolved. A failed open
    // must not silence the track that is still playing.
    pub(crate) fn take_transition(&mut self, next: TrackId, spotify: bool) -> Levels {
        if !self.can_overlap(next) {
            return Levels::default();
        }
        self.account_audio(true);
        self.observe_lastfm();
        let host = &self.dialogs.services.embedded;
        let remaining = if let Some(p) = &self.playing {
            p.duration.map(|d| d.saturating_sub(p.sink.get_pos()))
        } else if host.duration.is_zero() {
            None
        } else {
            Some(host.duration.saturating_sub(host.elapsed))
        };
        let length = (self.library.crossfade_seconds as f32)
            .min(remaining.map_or(f32::INFINITY, |d| d.as_secs_f32()))
            .max(0.1);
        let sequential = host.spotify && spotify;
        let tail = if sequential {
            None
        } else {
            let source = if let Some(p) = self.playing.take() {
                p.sink.queue_next(None);
                Source::Local(Box::new(p))
            } else {
                let h = std::mem::take(&mut self.dialogs.services.embedded);
                h.retire();
                #[cfg(windows)]
                if h.spotify {
                    Source::Spotify(Box::new(std::mem::take(
                        &mut self.dialogs.services.spotify_player,
                    )))
                } else {
                    Source::Widget(Box::new(h))
                }
                #[cfg(not(windows))]
                Source::Widget(Box::new(h))
            };
            Some(Tail {
                source,
                gain: self.dialogs.levels.gain(),
            })
        };
        Levels {
            tail,
            incoming: Some(Fade {
                target: next,
                requested: Instant::now(),
                started: None,
                duration: if sequential {
                    (self.library.crossfade_seconds as f32).min(1.5)
                } else {
                    length
                },
                available: if sequential {
                    f32::INFINITY
                } else {
                    remaining.map_or(f32::INFINITY, |d| d.as_secs_f32())
                },
            }),
            gain: Some(0.),
            ..Default::default()
        }
    }

    pub(crate) fn tick_levels(&mut self, ctx: &egui::Context) {
        let seconds = self.library.crossfade_seconds as f32;
        let match_levels = self.library.match_levels;
        let lv = &mut self.dialogs.levels;
        if seconds == 0. && !match_levels && lv.gain.is_none() && lv.tail.is_none() {
            return;
        }
        if lv.tick.is_some_and(|t| {
            t.elapsed() < Duration::from_millis(if lv.incoming.is_some() { 12 } else { 50 })
        }) {
            return;
        }
        lv.tick = Some(Instant::now());
        let host = &self.dialogs.services.embedded;
        let web = host.row.is_some();
        let (id, pos, duration, playing) = if let Some(id) = host.row {
            (id, host.elapsed, host.duration, host.playing)
        } else if let Some(p) = &self.playing {
            (
                p.id,
                p.sink.get_pos(),
                p.duration.unwrap_or_default(),
                !p.sink.is_paused(),
            )
        } else {
            *lv = Levels::default();
            return;
        };
        let enabled = web || self.software_volume_available();
        let left = duration.saturating_sub(pos).as_secs_f32();
        let mut fade = 1.;
        #[cfg(windows)]
        let ad = host.spotify && self.dialogs.services.spotify_player.status.ad;
        #[cfg(not(windows))]
        let ad = false;
        let window = seconds.min(duration.as_secs_f32() * 0.45);
        let outgoing = enabled && !ad && window > 0. && left <= window && playing;
        if outgoing
            && !self.opening()
            && !self.video_pending()
            && self.library.repeat != crate::gapless_ui::Repeat::One
            && (web || !self.sleep.at_end(id))
            && let Some(next) = self.fade_next(id)
            && next != id
            && let Some(path) = self.video_path(next)
        {
            let sequential = host.spotify && super::web_track(path);
            if sequential {
                fade = smooth((left / window).clamp(0., 1.));
            }
            if (!sequential || left <= 0.55) && (web || self.shared_fades()) {
                if web {
                    self.start(next, ctx);
                } else {
                    // Keep the normal candidate order, including manually queued songs.
                    self.step(1, ctx);
                }
                ctx.request_repaint();
                return;
            }
        }
        let volume = if self.library.muted {
            0.
        } else {
            self.library.volume
        };
        let lv = &mut self.dialogs.levels;
        if let Some(clock) = &mut lv.incoming {
            if clock.target != id
                || seconds == 0.
                || ad
                || (!playing && clock.started.is_some() && pos > Duration::ZERO)
            {
                lv.tail = None;
                lv.incoming = None;
            } else {
                fade = clock.progress(Instant::now(), playing && (web || !pos.is_zero()));
                if let Some(t) = &mut lv.tail {
                    t.update(volume, 1. - fade);
                }
                if fade >= 1. {
                    lv.tail = None;
                    lv.incoming = None;
                }
            }
        }
        let mut gain = 1.;
        if match_levels && playing && enabled && !ad && lv.tail.is_none() && fade == 1. {
            let mut window = [0.; crate::visualize::FFT_SIZE];
            let scale = if web {
                (volume * lv.gain()).min(1.)
            } else {
                1.
            };
            let rate = if let Some(p) = &self.playing {
                p.sink.audible_window(&mut window)
            } else {
                #[cfg(windows)]
                {
                    self.web_window(&mut window)
                }
                #[cfg(not(windows))]
                {
                    None
                }
            };
            let meter = &mut self.dialogs.levels.meter;
            if meter.id != Some(id) {
                *meter = Meter {
                    id: Some(id),
                    ..Default::default()
                };
            }
            gain = meter.update(if rate.is_some() { &window } else { &[] }, scale);
        } else if match_levels && enabled && !ad && self.dialogs.levels.meter.id == Some(id) {
            gain = 10f32.powf(self.dialogs.levels.meter.db / 20.);
        } else {
            self.dialogs.levels.meter = Meter::default();
        }
        let lv = &mut self.dialogs.levels;
        let before = lv.gain();
        lv.gain = (enabled && (match_levels || fade != 1.)).then_some(gain * fade);
        if lv.tail.is_some() || playing && (outgoing || lv.incoming.is_some() || match_levels) {
            ctx.request_repaint_after(Duration::from_millis(
                if lv.incoming.is_some() || outgoing {
                    16
                } else {
                    100
                },
            ));
        }
        if let Some(p) = &self.playing
            && before != lv.gain()
        {
            p.sink.set_volume(self.effective_volume());
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    fn playlist_crosses_providers_and_fades_with_one_spotify_session() {
        let mut t = crate::ui_tests::TestPlayer::with_library(|l| {
            l.shuffle = false;
            l.playlists[0].sort = crate::library::Sort::Added;
            l.crossfade_seconds = 5;
            for source in [
                "soundcloud/track/123",
                "spotify/web/0000000000000000000000",
                "spotify/web/1111111111111111111111",
            ] {
                l.playlists[0].tracks.push(crate::stream::media_entry(
                    &format!("https://music-service.invalid/{source}"),
                    &crate::stream::MediaTrack {
                        title: source.into(),
                        duration: Some(Duration::from_secs(180)),
                        ..Default::default()
                    },
                ));
            }
            l.rebuild_locations();
        });
        let ctx = t.harness.ctx.clone();
        let p = t.player();
        p.start_playlist(0, &ctx);
        for (index, left) in [(0, 4900), (1, 400)] {
            let host = &mut p.dialogs.services.embedded;
            host.playing = true;
            host.duration = Duration::from_secs(180);
            host.elapsed = host.duration - Duration::from_millis(left);
            p.dialogs.levels.tick = None;
            p.tick_levels(&ctx);
            assert_eq!(
                p.dialogs.services.embedded.row,
                p.library.track_id((0, index + 1))
            );
            assert_eq!(p.dialogs.levels.tail.is_some(), index == 0);
            assert!(p.dialogs.levels.gain() < 0.1);
        }
        p.stop();
        assert_eq!(p.dialogs.levels.gain(), 1.);
    }
    #[test]
    fn manual_next_keeps_the_outgoing_widget_and_ramps_the_new_one() {
        let mut t = crate::ui_tests::TestPlayer::with_library(|l| {
            l.crossfade_seconds = 10;
            l.playlists[0].sort = crate::library::Sort::Added;
            for n in 1..=2 {
                l.playlists[0].tracks.push(crate::stream::media_entry(
                    &format!("https://music-service.invalid/soundcloud/track/{n}"),
                    &crate::stream::MediaTrack {
                        title: n.to_string(),
                        ..Default::default()
                    },
                ));
            }
            l.rebuild_locations();
        });
        let ctx = t.harness.ctx.clone();
        let p = t.player();
        p.start_playlist(0, &ctx);
        p.dialogs.services.embedded.playing = true;
        p.run_transport_command(crate::taskbar::Command::Next, &ctx);
        assert!(p.dialogs.levels.tail.is_some());
        assert_eq!(p.transport_id(), p.library.track_id((0, 1)));
        for (elapsed, expected) in [(0, 0.), (2500, 0.15625), (10000, 1.)] {
            p.dialogs.levels.incoming.as_mut().unwrap().started =
                Some(Instant::now() - Duration::from_millis(elapsed));
            let h = &mut p.dialogs.services.embedded;
            h.playing = true;
            h.elapsed = Duration::from_millis(elapsed);
            p.dialogs.levels.tick = None;
            p.tick_levels(&ctx);
            assert!((p.dialogs.levels.gain() - expected).abs() < 0.001);
        }
        p.stop();
        assert!(p.dialogs.levels.tail.is_none());
    }
    #[test]
    fn shared_skip_and_automatic_advance_run_two_decoders() {
        let _audio = crate::ui_tests::audio_lock();
        let dir = tempfile::tempdir().unwrap();
        let paths = ["a.wav", "b.wav", "c.wav"].map(|name| {
            let path = dir.path().join(name);
            std::fs::write(&path, crate::test_servers::wav(12.)).unwrap();
            path
        });
        let mut t = crate::ui_tests::TestPlayer::with_library(|l| {
            l.crossfade_seconds = 4;
            l.playlists[0].sort = crate::library::Sort::Added;
        });
        t.play(paths.to_vec());
        let ctx = t.harness.ctx.clone();
        let first = t.player().transport_id().unwrap();
        t.player()
            .run_transport_command(crate::taskbar::Command::Next, &ctx);
        for index in [1, 2] {
            let target = t.player().library.track_id((0, index)).unwrap();
            t.wait_for("both decoders advancing", |p| {
                p.transport_id() == Some(target)
                    && p.playing
                        .as_ref()
                        .is_some_and(|s| s.sink.get_pos() > Duration::from_millis(100))
            });
            let p = t.player();
            let lv = &p.dialogs.levels;
            let Some(Tail {
                source: Source::Local(previous),
                ..
            }) = &lv.tail
            else {
                panic!("missing local tail at {index}")
            };
            if index == 1 {
                assert_eq!(previous.id, first);
            }
            assert!(!previous.sink.is_paused() && !previous.sink.empty());
            assert!(lv.gain() < 1.);
        }
        t.player().stop();
    }
    #[test]
    fn delayed_start_keeps_levels_complementary() {
        let now = Instant::now();
        let mut f = Fade {
            target: TrackId(1),
            requested: now,
            started: None,
            duration: 10.,
            available: 10.,
        };
        assert_eq!(f.progress(now + Duration::from_secs(1), false), 0.);
        let start = now + Duration::from_secs(2);
        let mut previous = 0.;
        for ms in (0..=8000).step_by(10) {
            let gain = f.progress(start + Duration::from_millis(ms), true);
            assert!(gain >= previous && gain - previous < 0.002);
            assert!((gain + (1. - gain) - 1.).abs() < 1e-6);
            if ms == 4000 {
                assert_eq!(gain, 0.5);
            }
            previous = gain;
        }
        assert_eq!(previous, 1.);
    }
    #[test]
    fn matching_is_bounded_and_compensates_after_volume() {
        let mut low = Meter::default();
        let mut high = Meter::default();
        for _ in 0..100 {
            low.update(&[0.01; 20], 0.25);
            high.update(&[0.4; 20], 1.);
        }
        assert!(low.db > 8. && low.db <= 10.);
        assert!(high.db < -8. && high.db >= -10.);
        let old = low.db;
        low.update(&[0.; 20], 1.);
        assert_eq!(low.db, old);
    }
}
