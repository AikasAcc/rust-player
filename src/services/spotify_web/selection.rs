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
    ends: Option<u64>,
    lost: Option<Instant>,
    corrected: bool,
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
    pub(super) fn settling(&self) -> bool {
        self.rejected_at
            .is_some_and(|at| at.elapsed() < Duration::from_secs(10))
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
    pub(super) fn verified(&self, s: &Status) -> bool {
        self.selection.id.is_empty() || (!s.rejected && self.selection.id == s.current_id)
    }
    pub(super) fn gate(&mut self, s: &mut Status, host: &Embedded) {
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
        if s.rejected {
            self.selection.rejected_at.get_or_insert_with(Instant::now);
        } else if self.verified(s) {
            self.selection.rejected_at = None;
        }
        if self.selection.settling() {
            return;
        }
        if let Some(at) = self.selection.resume_after_ad {
            if self.verified(s) && s.playing {
                self.selection.resume_after_ad = None;
            } else if at.elapsed() > Duration::from_millis(1500) {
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
                    self.retried = false;
                    self.reloaded = false;
                    self.replaced_device = false;
                    self.pending = Some((target, Instant::now()));
                    self.message = "Resuming Spotify…".into();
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
