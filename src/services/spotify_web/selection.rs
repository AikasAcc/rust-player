use super::{Player, Status};
use crate::services::embedded::Embedded;
use std::time::{Duration, Instant};

#[derive(serde::Deserialize)]
pub(super) struct Clock {
    position: u64,
    pub(super) duration: u64,
    pub(super) running: bool,
    ends: u64,
}

#[derive(Default)]
pub(super) struct Selection {
    pub id: String,
    pub near_end: Option<Instant>,
    pub completed: bool,
    end_delivered: bool,
    ends: Option<u64>,
    lost: Option<Instant>,
    corrected: bool,
    break_retry: bool,
    pub(super) page_retry: bool,
    stalled_since: Option<Instant>,
    rejected_at: Option<Instant>,
    resume_after_ad: Option<Instant>,
    pub(super) resumed: bool,
    seeking: Option<Instant>,
}
impl Selection {
    pub fn new(id: &str) -> Self {
        Self {
            id: id.to_owned(),
            ..Default::default()
        }
    }
    // A selection stays terminal until a new request replaces it. Consuming
    // the event must not re-arm end detection on a late web player poll.
    pub(super) fn take_end(&mut self) -> bool {
        self.completed && !std::mem::replace(&mut self.end_delivered, true)
    }
    pub(super) fn settling(&self) -> bool {
        self.rejected_at
            .is_some_and(|at| at.elapsed() < Duration::from_secs(22))
    }
    pub fn seek(&mut self) {
        self.near_end = None;
        self.seeking = Some(Instant::now());
    }

    fn observe(&mut self, s: &mut Status, host: &Embedded, confirmed: bool) {
        if self.id.is_empty() || self.completed || s.login {
            return;
        }
        let mut ended = false;
        if let Some(clock) = &s.clock {
            ended = self
                .ends
                .replace(clock.ends)
                .is_some_and(|last| last < clock.ends);
        }
        let expected = host.duration.as_millis() as u64;
        if s.current_id.is_empty()
            && s.playing
            && !s.ad
            && !s.rejected
            && s.page_playing
            && s.path.ends_with(&format!("/track/{}", self.id))
            && host.tags.as_ref().is_some_and(|m| {
                !m.title.trim().is_empty()
                    && m.title.trim().to_lowercase() == s.title.trim().to_lowercase()
                    && !m.artist.trim().is_empty()
                    && lead(&m.artist) == lead(&s.artist)
            })
        {
            s.current_id.clone_from(&self.id);
        }
        if s.current_id == self.id
            && !s.ad
            && !s.rejected
            && let Some(clock) = &s.clock
            && clock.running
            && clock
                .duration
                .abs_diff(if expected > 0 { expected } else { s.duration })
                <= 1800
        {
            s.position = clock.position;
            s.duration = clock.duration;
        }
        if !confirmed
            || host.spotify_seek.get().is_some()
            || self
                .seeking
                .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
        {
            self.near_end = None;
            return;
        }
        let remaining = host.duration.saturating_sub(host.display_position());
        if host.playing
            && expected > 0
            && !host.elapsed.is_zero()
            && (remaining <= Duration::from_millis(1700)
                || (ended && remaining <= Duration::from_secs(5)))
        {
            self.near_end = Some(Instant::now());
        }
        if self
            .near_end
            .is_some_and(|at| at.elapsed() < Duration::from_secs(4))
            && (ended
                || s.ad
                || (!s.current_id.is_empty() && self.id != s.current_id)
                || (s.position < 5000
                    && host.elapsed.as_millis() > s.position as u128 + 2000
                    && s.playing)
                || (!s.playing && s.duration > 0 && s.position >= s.duration))
        {
            self.completed = true;
        }
    }
}
fn lead(s: &str) -> String {
    s.split([',', ';'])
        .next()
        .unwrap_or("")
        .trim()
        .to_lowercase()
}

impl Player {
    pub(super) fn set_silent(&mut self, silent: bool) {
        use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_8;
        use windows_core::Interface;
        use wry::WebViewExtWindows;
        if self.silent == Some(silent) {
            return;
        }
        if let Some(view) = &self.view {
            // SAFETY: this is the owning UI thread. Mute just this WebView.
            unsafe {
                if let Ok(core) = view.webview().cast::<ICoreWebView2_8>()
                    && core.SetIsMuted(silent).is_ok()
                {
                    self.silent = Some(silent);
                }
            }
        }
    }
    // Web Player autoplay can start before the next status callback. Use
    // the interpolated position only when backed by the matching media clock.
    pub(super) fn near_track_end(&self, host: &Embedded) -> Option<Duration> {
        let clock = self.status.clock.as_ref()?;
        if !host.spotify
            || !host.playing
            || self.shown
            || self.status.ad
            || self.selection.id.is_empty()
            || self.loading_track()
            || !clock.running
            || !self.verified(&self.status)
            || host.spotify_seek.get().is_some()
            || host.duration.is_zero()
            || clock.duration.abs_diff(host.duration.as_millis() as u64) > 1800
        {
            return None;
        }
        let left = host.duration.saturating_sub(host.display_position());
        (left <= Duration::from_millis(1200)).then_some(left)
    }
    pub(super) fn waiting_for_music(&self) -> bool {
        self.break_ended
            .is_some_and(|t| t.elapsed() < Duration::from_millis(450))
    }
    pub(super) fn verified(&self, s: &Status) -> bool {
        self.selection.id.is_empty() || (!s.rejected && self.selection.id == s.current_id)
    }
    pub(super) fn gate(&mut self, s: &mut Status, host: &Embedded) {
        // Countdown widgets briefly disappear between consecutive ads.
        // Wait for a stable return to music before dispatching a queued skip.
        if s.ad {
            self.break_ended = None;
        } else if self.status.ad && host.spotify && !self.shown {
            self.break_ended = Some(Instant::now());
        }
        if !host.spotify || self.shown || self.requested {
            return;
        }
        let confirmed = !self.loading_track() && self.failed_target.is_none();
        self.selection.observe(s, host, confirmed);
        if self.selection.completed || self.selection.id.is_empty() || s.login {
            return;
        }
        // Spotify may report a string of playback errors before an ad break.
        // Leave the device alone for one bounded window per attempt.
        if s.ad {
            self.selection.rejected_at = None;
            self.selection.lost = None;
            if !self.selection.resumed && self.pending.is_none() && self.failed_target.is_none() {
                self.selection.resume_after_ad = Some(Instant::now());
            }
            return;
        }
        if self.waiting_for_music() {
            return;
        }
        // A post-break rejection can outlive the spot. When the transport
        // has returned to music, retry the selected page once in-place.
        let post_break = self
            .break_ended
            .is_some_and(|at| at.elapsed() < Duration::from_secs(30));
        // A brief successful start can be followed by a rejected track
        // and a paused radio item. Neither advances the selected queue.
        // Never restart a user-paused matching song or an active request.
        let stalled = post_break
            && confirmed
            && self.selection.resumed
            && !self.selection.break_retry
            && !s.playing
            && !s.page_playing
            && !s.rejected
            && s.signed
            && s.can_start
            && !self.verified(s)
            && s.path.ends_with(&format!("/track/{}", self.selection.id))
            && s.duration.abs_diff(host.duration.as_millis() as u64) > 1800
            && !host.duration.is_zero()
            && s.duration > 0;
        if stalled {
            if self
                .selection
                .stalled_since
                .get_or_insert_with(Instant::now)
                .elapsed()
                >= Duration::from_millis(1500)
            {
                self.selection.break_retry = true;
                self.selection.rejected_at = None;
                self.selection.lost = None;
                self.pending = Some((format!("/track/{}", self.selection.id), Instant::now()));
                self.message = "Resuming Spotify…".into();
                return;
            }
        } else {
            self.selection.stalled_since = None;
        }
        let wrong_music = !s.rejected
            && s.signed
            && s.can_start
            && s.playing
            && !self.verified(s)
            && s.clock
                .as_ref()
                .is_some_and(|c| c.running && c.duration > 0 && c.position >= 450)
            && s.path.ends_with(&format!("/track/{}", self.selection.id));
        // A skip requested during a break can already be pending when
        // Spotify returns to radio. The page button still says Pause, so
        // dispatching Play here would consume the request without a click.
        if post_break
            && wrong_music
            && s.page_playing
            && !self.selection.resumed
            && let Some((target, since)) = &mut self.pending
            && target.strip_prefix("/track/") == Some(self.selection.id.as_str())
        {
            *since = Instant::now();
            self.selection.resumed = true;
            self.selection.rejected_at = None;
            self.pause_previous();
            return;
        }
        let recover = wrong_music && (post_break || self.selection.rejected_at.is_some());
        // A second interruption can occur after a brief successful start.
        // Retry on the existing device, once, only for confirmed moving radio
        // on the selected page. Never give this retry another reload budget.
        let retry_radio = post_break
            && self.selection.resumed
            && !self.selection.break_retry
            && self.selection.rejected_at.is_some();
        if recover
            && (!self.selection.resumed || retry_radio)
            && self.selection.resume_after_ad.is_none()
            && self.pending.is_none()
            && self.failed_target.is_none()
            && self
                .starting
                .as_ref()
                .is_none_or(|(_, at)| at.elapsed() >= Duration::from_millis(1400))
        {
            self.selection.break_retry |= retry_radio;
            self.selection.resume_after_ad = Some(Instant::now());
        }
        if s.rejected {
            self.selection.rejected_at.get_or_insert_with(Instant::now);
        } else if self.verified(s) || recover || (post_break && s.can_start && s.signed) {
            self.selection.rejected_at = None;
        }
        if self.selection.settling() {
            // A rejected track can briefly alternate with a recommendation
            // before the break. Do not retain a stale mismatch deadline.
            self.selection.lost = None;
            if !s.playing && !s.rejected && s.signed && s.can_start {
                self.selection.rejected_at = None;
            }
            return;
        }
        if let Some(at) = self.selection.resume_after_ad {
            if self.verified(s) && s.playing {
                self.selection.resume_after_ad = None;
            } else if recover || at.elapsed() > Duration::from_millis(500) {
                let target = format!("/track/{}", self.selection.id);
                // After a break Spotify often resumes its own radio in the
                // original context. Pause it and re-arm only the selected
                // page. Reopening the entire player can restart the break.
                if s.signed
                    && s.can_start
                    && !s.rejected
                    && super::path(&format!("{}{}", super::HOME, s.path)).as_deref()
                        == Some(&target)
                {
                    if s.playing || s.page_playing {
                        self.pause_previous();
                    }
                    self.selection.resume_after_ad = None;
                    self.starting = None;
                    self.first_position = None;
                    // The initial start may have already spent its recovery
                    // budget before the ad. Renew it only once per selection.
                    if !self.selection.break_retry {
                        self.retried = false;
                        self.reloaded = false;
                        self.replaced_device = false;
                    }
                    self.pending = Some((target, Instant::now()));
                    self.message = "Resuming Spotify…".into();
                } else if post_break && at.elapsed() < Duration::from_secs(3) {
                    // The action bar can still be mounting after the ad.
                    // Reloading during this gap can restart the interruption.
                    return;
                } else {
                    self.request(&format!("{}{target}", super::HOME));
                }
                self.selection.resumed = true;
                self.selection.corrected = true;
                return;
            } else {
                return;
            }
        }
        if !confirmed || self.verified(s) || !s.playing {
            self.selection.lost = None;
            return;
        }
        // Never import a recommendation into a Rust playlist. Require stable
        // disagreement so a temporary blank artist does not retrigger Play.
        if self
            .selection
            .lost
            .get_or_insert_with(Instant::now)
            .elapsed()
            < Duration::from_millis(1400)
        {
            return;
        }
        let target = format!("/track/{}", self.selection.id);
        if self.selection.corrected && !self.replaced_device {
            // A page retry can leave the old Spotify radio session active.
            // Replace the device once, preserving only the user's target.
            self.selection.lost = None;
            self.reconnect(target);
        } else if self.selection.corrected {
            self.pause_previous();
            self.failed_target = Some(target);
            self.message = "Spotify changed tracks. Retry the selected song.".into();
        } else {
            self.request(&format!("https://open.spotify.com{target}"));
            self.selection.corrected = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn active() -> (Player, Embedded, Status) {
        let selection = Selection::new(&"A".repeat(22));
        let s = Status {
            playing: true,
            signed: true,
            current_id: selection.id.clone(),
            duration: 120000,
            ..Default::default()
        };
        let mut host = Embedded::default();
        host.spotify = true;
        host.spotify_progress(Duration::from_secs(31), Duration::from_secs(120), true);
        (
            Player {
                selection,
                ..Default::default()
            },
            host,
            s,
        )
    }
    #[test]
    fn only_latest_selection_can_confirm() {
        let (mut player, host, mut old) = active();
        for c in ["B", "C", "D"] {
            player.request(&format!("spotify:track:{}", c.repeat(22)));
        }
        player.update(Status {
            signed: true,
            can_start: true,
            path: format!("/track/{}", "C".repeat(22)),
            ..Default::default()
        });
        assert!(player.pending.as_ref().unwrap().0.ends_with("DDD"));
        player.gate(&mut old, &host);
        assert!(!player.verified(&old));
        assert!(player.requested);
    }
    #[test]
    fn short_end_guard_uses_the_track_clock_and_yields_to_seeking() {
        let (mut player, mut host, mut status) = active();
        let duration = Duration::from_secs(120);
        host.spotify_progress(Duration::from_millis(119950), duration, true);
        status.clock = Some(Clock {
            position: 119950,
            duration: 120000,
            running: true,
            ends: 0,
        });
        player.status = status;
        assert!(
            player
                .near_track_end(&host)
                .is_some_and(|left| left <= Duration::from_millis(80))
        );
        host.spotify_seek.set(Some(Duration::from_secs(10)));
        assert!(player.near_track_end(&host).is_none());
        host.spotify_seek.set(None);
        player.status.clock.as_mut().unwrap().duration = 7299;
        assert!(player.near_track_end(&host).is_none());
        player.status.clock.as_mut().unwrap().duration = 120000;
        host.spotify_progress(Duration::from_secs(10), duration, true);
        assert!(player.near_track_end(&host).is_none());
    }
    #[test]
    fn repeat_at_the_end_finishes_once_but_manual_seek_does_not() {
        let (mut player, mut host, mut s) = active();
        host.spotify_progress(
            Duration::from_millis(119500),
            Duration::from_secs(120),
            true,
        );
        player.selection.seek();
        player.gate(&mut s, &host);
        assert!(!player.selection.completed);
        player.selection.seeking = None;
        player.gate(&mut s, &host);
        assert!(player.selection.completed);
    }
    #[test]
    fn ad_after_last_note_advances_once_and_never_resumes_the_finished_track() {
        let (mut player, mut host, mut s) = active();
        host.spotify_progress(
            Duration::from_millis(119800),
            Duration::from_secs(120),
            true,
        );
        s.ad = true;
        player.gate(&mut s, &host);
        assert!(player.selection.take_end());
        for ad in [true, true, false, false] {
            s.ad = ad;
            player.gate(&mut s, &host);
            assert!(!player.selection.take_end());
            assert!(player.selection.resume_after_ad.is_none());
        }
        player.request(&format!("spotify:track:{}", "B".repeat(22)));
        assert!(!player.selection.completed);
        assert!(!player.selection.take_end());
    }
    #[test]
    fn reject_radio_and_do_not_retry_an_obsolete_selection() {
        let (mut player, host, mut s) = active();
        s.current_id = "X".repeat(22);
        player.gate(&mut s, &host);
        assert!(!player.verified(&s));
        assert!(!player.requested);
        player.selection.lost = Some(Instant::now() - Duration::from_secs(2));
        player.gate(&mut s, &host);
        assert!(player.pending.as_ref().unwrap().0.ends_with("AAA"));
        player.request(&format!("spotify:track:{}", "B".repeat(22)));
        player.gate(&mut s, &host);
        assert!(player.pending.as_ref().unwrap().0.ends_with("BBB"));
    }
    #[test]
    fn repeated_radio_mismatch_reconnects_once_and_never_adopts_radio() {
        let (mut player, host, mut s) = active();
        let wanted = player.selection.id.clone();
        s.current_id = "R".repeat(22);
        player.selection.corrected = true;
        player.selection.lost = Some(Instant::now() - Duration::from_secs(2));
        player.gate(&mut s, &host);
        assert!(player.replaced_device && player.requested);
        assert!(player.pending.take().unwrap().0.ends_with(&wanted));
        player.requested = false;
        player.selection.lost = Some(Instant::now() - Duration::from_secs(2));
        player.gate(&mut s, &host);
        assert!(!player.requested);
        assert!(player.failed_target.unwrap().ends_with(&wanted));
    }
    #[test]
    fn rejection_does_not_restart_the_device_in_a_delayed_break() {
        let (mut player, host, mut s) = active();
        let wanted = player.selection.id.clone();
        let old = Instant::now() - Duration::from_secs(15);
        player.selection.rejected_at = Some(old);
        player.selection.lost = Some(old);
        s.current_id = "R".repeat(22);
        s.rejected = true;
        player.gate(&mut s, &host);
        assert!(player.selection.lost.is_none());
        assert!(!player.requested);
        player.pending = Some((format!("/track/{wanted}"), old));
        s.rejected = false;
        s.can_start = true;
        s.path = format!("/track/{wanted}");
        player.update(s);
        player.check_start_timeout();
        assert!(player.pending.is_some() && !player.reloaded);
        player.selection.rejected_at = Some(Instant::now() - Duration::from_secs(24));
        assert!(!player.selection.settling());
    }
    #[test]
    fn advancing_wrong_music_after_rejection_retries_only_the_selected_page() {
        let (mut player, host, mut s) = active();
        let wanted = player.selection.id.clone();
        player.selection.rejected_at = Some(Instant::now());
        s.current_id = "B".repeat(22);
        s.clock = Some(Clock {
            position: 1200,
            duration: 141000,
            running: true,
            ends: 0,
        });
        s.can_start = true;
        s.path = format!("/track/{}", s.current_id);
        player.gate(&mut s, &host);
        assert!(player.selection.settling() && player.pending.is_none());
        s.path = format!("/track/{wanted}");
        player.gate(&mut s, &host);
        assert!(!player.selection.settling());
        assert_eq!(player.pending.as_ref().unwrap().0, s.path);
        assert!(player.selection.resumed);
    }
    #[test]
    fn paused_radio_after_break_retries_once_but_respects_a_paused_song() {
        let (mut player, host, mut s) = active();
        let old = Instant::now() - Duration::from_secs(3);
        player.break_ended = Some(old);
        player.selection.resumed = true;
        s.playing = false;
        s.can_start = true;
        s.path = format!("/track/{}", player.selection.id);
        player.selection.stalled_since = Some(old);
        player.gate(&mut s, &host);
        assert!(player.pending.is_none());
        s.current_id.clear();
        s.duration = 142000;
        player.gate(&mut s, &host);
        assert!(player.pending.is_none());
        player.selection.stalled_since = Some(old);
        player.gate(&mut s, &host);
        assert_eq!(player.pending.take().unwrap().0, s.path);
        player.gate(&mut s, &host);
        assert!(player.pending.is_none());
    }
    #[test]
    fn rejected_radio_after_resumption_keeps_device_and_retry_budget() {
        let (mut player, host, mut s) = active();
        let wanted = player.selection.id.clone();
        player.break_ended = Some(Instant::now() - Duration::from_secs(2));
        player.selection.resumed = true;
        player.selection.rejected_at = Some(Instant::now());
        player.replaced_device = true;
        player.reloaded = true;
        s.current_id = "B".repeat(22);
        s.path = format!("/track/{wanted}");
        s.can_start = true;
        s.clock = Some(Clock {
            position: 800,
            duration: 142000,
            running: true,
            ends: 0,
        });
        player.gate(&mut s, &host);
        assert!(player.selection.break_retry && player.reloaded && player.replaced_device);
        assert_eq!(player.pending.take().unwrap().0, s.path);
        player.selection.rejected_at = Some(Instant::now());
        player.gate(&mut s, &host);
        assert!(player.pending.is_none());
    }
    #[test]
    fn post_break_mismatch_rearms_the_queue_without_reloading() {
        let (mut player, host, mut s) = active();
        let wanted = player.selection.id.clone();
        let before = Instant::now() - Duration::from_secs(2);
        player.break_ended = Some(before);
        player.starting = Some((wanted.clone(), before));
        player.selection.rejected_at = Some(before);
        s.current_id = "B".repeat(22);
        s.path = format!("/track/{wanted}");
        s.clock = Some(Clock {
            position: 800,
            duration: 142000,
            running: true,
            ends: 0,
        });
        s.can_start = true;
        player.gate(&mut s, &host);
        assert!(player.selection.resumed && !player.reloaded && !player.requested);
        assert!(!player.selection.settling());
        assert_eq!(player.pending.as_ref().unwrap().0, s.path);
        assert!(!player.verified(&s));
    }
    #[test]
    fn errors_before_ad_do_not_reset_the_device_or_follow_radio() {
        let (mut player, host, mut s) = active();
        let id = player.selection.id.clone();
        player.starting = Some((id.clone(), Instant::now() - Duration::from_secs(8)));
        s.rejected = true;
        s.current_id = "B".repeat(22);
        player.gate(&mut s, &host);
        player.check_start_timeout();
        assert!(!player.reloaded);
        s.rejected = false;
        s.ad = true;
        player.gate(&mut s, &host);
        player.sync_start(&s, &host);
        s.ad = false;
        s.playing = false;
        player.gate(&mut s, &host);
        assert!(!player.requested);
        player.selection.resume_after_ad = Some(Instant::now() - Duration::from_secs(2));
        player.gate(&mut s, &host);
        assert!(player.requested && player.pending.as_ref().unwrap().0.ends_with(&id));
        assert!(player.selection.resumed);
    }
    #[test]
    fn pending_skip_after_break_waits_for_radio_to_pause_before_consuming_request() {
        let (mut player, host, mut s) = active();
        let wanted = player.selection.id.clone();
        let old = Instant::now() - Duration::from_secs(10);
        player.break_ended = Some(old);
        s.path = format!("/track/{wanted}");
        player.pending = Some((s.path.clone(), old));
        s.current_id = "R".repeat(22);
        s.can_start = true;
        s.page_playing = true;
        s.clock = Some(Clock {
            position: 1200,
            duration: 141000,
            running: true,
            ends: 0,
        });
        player.gate(&mut s, &host);
        player.update(s);
        player.check_start_timeout();
        assert!(player.pending.is_some() && player.starting.is_none() && !player.reloaded);
        player.update(Status {
            path: format!("/track/{wanted}"),
            signed: true,
            can_start: true,
            ..Default::default()
        });
        assert_eq!(player.starting.unwrap().0, wanted);
    }
    #[test]
    fn post_ad_radio_waits_for_pause_on_the_selected_page_without_a_reload() {
        let (mut player, host, mut s) = active();
        let wanted = player.selection.id.clone();
        s.path = format!("/track/{wanted}");
        s.can_start = true;
        s.page_playing = true;
        player.replaced_device = true;
        player.reloaded = true;
        s.current_id = "R".repeat(22);
        player.selection.resume_after_ad = Some(Instant::now() - Duration::from_secs(2));
        player.gate(&mut s, &host);
        assert!(player.pending.is_some() && !player.requested && !player.reloaded);
        assert!(!player.replaced_device && player.selection.resumed);
        let path = s.path.clone();
        player.update(s);
        assert!(player.pending.is_some() && player.starting.is_none());
        player.update(Status {
            path,
            signed: true,
            can_start: true,
            ..Default::default()
        });
        assert_eq!(player.starting.as_ref().unwrap().0, wanted);
        player.reloaded = true;
        let mut ad = Status {
            ad: true,
            ..Default::default()
        };
        player.gate(&mut ad, &host);
        assert!(player.selection.resume_after_ad.is_none() && player.reloaded);
    }
    #[test]
    fn frozen_post_ad_start_retries_in_place_without_a_new_device() {
        let (mut player, _, mut s) = active();
        let wanted = player.selection.id.clone();
        let target = format!("/track/{wanted}");
        s.path = target.clone();
        player.status = s;
        let old = Instant::now() - Duration::from_secs(10);
        player.break_ended = Some(old);
        player.starting = Some((wanted, old));
        player.check_start_timeout();
        assert_eq!(player.pending.as_ref().unwrap().0, target);
        assert!(player.selection.page_retry && !player.reloaded && !player.requested);
        player.pending.as_mut().unwrap().1 = old;
        player.check_start_timeout();
        assert_eq!(player.failed_target.as_deref(), Some(target.as_str()));
        assert!(!player.reloaded && !player.replaced_device && player.pending.is_none());
    }
    #[test]
    fn short_gaps_between_ads_do_not_dispatch_or_expire_a_skip() {
        let (mut player, host, mut s) = active();
        let wanted = "B".repeat(22);
        player.request(&format!("spotify:track:{wanted}"));
        player.status.ad = true;
        s.path = format!("/track/{wanted}");
        s.can_start = true;
        s.playing = false;
        player.gate(&mut s, &host);
        assert!(player.waiting_for_music());
        player.requested = false;
        player.status.ad = false;
        player.pending.as_mut().unwrap().1 = Instant::now() - Duration::from_secs(12);
        player.check_start_timeout();
        assert!(!player.reloaded);
        player.update(s);
        assert!(player.pending.is_some());
        player.break_ended = Some(Instant::now() - Duration::from_secs(3));
        player.update(Status {
            signed: true,
            can_start: true,
            path: format!("/track/{wanted}"),
            ..Default::default()
        });
        assert_eq!(player.starting.unwrap().0, wanted);
    }
    #[test]
    fn skip_while_ad_is_playing_cannot_start_a_stale_page() {
        let (mut player, host, mut s) = active();
        player.status.ad = true;
        player.request(&format!("spotify:track:{}", "B".repeat(22)));
        s.ad = true;
        player.gate(&mut s, &host);
        player.sync_start(&s, &host);
        assert!(player.requested && player.pending.as_ref().unwrap().0.ends_with("BBB"));
        assert!(!player.selection.completed);
    }
}
