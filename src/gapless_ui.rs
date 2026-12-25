use crate::{
    Player, SavedTrack, TrackId,
    audio::{Next, NextTarget},
    track_open,
};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub enum Repeat {
    #[default]
    Off,
    One,
    All,
}

/// `Repeat::All` wraps to the first entry; the other modes stop at the end.
fn wrap_cursor(repeat: Repeat, adjacent: Option<usize>, len: usize) -> Option<usize> {
    match repeat {
        Repeat::All => adjacent.or((len > 0).then_some(0)),
        Repeat::Off | Repeat::One => adjacent,
    }
}

/// Only forward navigation wraps. "Previous" must keep stopping at the first
/// entry so the play queue and automatic transitions stay predictable.
pub(super) fn step_cursor(
    repeat: Repeat,
    adjacent: Option<usize>,
    len: usize,
    offset: isize,
) -> Option<usize> {
    if offset > 0 {
        wrap_cursor(repeat, adjacent, len)
    } else {
        adjacent
    }
}

impl Player {
    pub(super) fn next_cursor(&self) -> Option<usize> {
        wrap_cursor(
            self.library.repeat,
            self.adjacent_cursor(1),
            self.order.len(),
        )
    }

    pub(super) fn refresh_gapless(&self) {
        let Some(playing) = &self.playing else {
            return;
        };
        let next = (|| {
            if self.sleep.at_end(playing.id) {
                return None;
            }
            // The shared mixer opens two independent sources. Do not also
            // queue the second file in the gapless decoder.
            if self.shared_fades() && self.library.repeat != Repeat::One {
                return None;
            }
            let crossfade = self.library.crossfade_seconds;
            if !self.library.gapless && crossfade == 0 {
                return None;
            }
            let (target, id) = if let Some((entry, queued)) = self.play_queue.next() {
                let track = self.library.locate(queued)?;
                (NextTarget::Queue(entry, track), queued)
            } else if self.library.repeat == Repeat::One {
                // The handoff target still carries coordinates, but the source
                // of truth is the ID. Derive the coordinate only when queueing.
                (
                    NextTarget::Repeat(self.library.locate(playing.id)?),
                    playing.id,
                )
            } else {
                let cursor = self.next_cursor()?;
                (NextTarget::Playlist(cursor), *self.order.get(cursor)?)
            };
            let path = self.library.track_path(id)?.to_path_buf();
            // A live stream never ends on its own, and opening one is network
            // I/O that must not run on the audio thread.
            let current = self.library.track_path(playing.id)?;
            if crate::stream::is_stream(current) || crate::stream::is_stream(&path) {
                return None;
            }
            let same_album = self.continues_album(playing.id, id);
            let crossfade =
                (crossfade > 0 && !same_album).then(|| Duration::from_secs(u64::from(crossfade)));
            if !self.library.gapless && crossfade.is_none() {
                // Without gapless playback the next track starts on its own.
                return None;
            }
            Some(Next {
                path,
                target,
                generation: self.gapless_generation,
                crossfade,
            })
        })();
        playing.sink.queue_next(next);
    }

    /// True when `next` is from the same album as `current`, or when either
    /// is not indexed yet. Such changes are never crossfaded, so live albums
    /// and DJ mixes keep playing without a gap or overlap.
    fn continues_album(&self, current: TrackId, next: TrackId) -> bool {
        let info = |id| {
            let (list, index) = self.library.locate(id)?;
            self.views.get(&list)?.tracks.get(index)
        };
        let (Some(current), Some(next)) = (info(current), info(next)) else {
            return true;
        };
        let same = |a: &str, b: &str| a.trim().eq_ignore_ascii_case(b.trim());
        !current.album.trim().is_empty()
            && same(&current.album, &next.album)
            && same(&current.album_artist, &next.album_artist)
    }

    pub(super) fn apply_gapless_transition(&mut self, ctx: &egui::Context) {
        let Some(playing) = &mut self.playing else {
            return;
        };
        let Some(event) = playing.sink.take_transition() else {
            return;
        };
        self.lastfm.observe(
            &mut playing.lastfm,
            &playing.media,
            playing.duration,
            event.listened_at_boundary,
            false,
        );
        let resolve = |library: &crate::Library, track: crate::Track| {
            SavedTrack {
                id: None,
                track,
                path: event.next.path.clone(),
                position: Duration::ZERO,
            }
            .resolve(library)
        };
        let consumed_queue = matches!(&event.next.target, NextTarget::Queue(..));
        let id = match event.next.target {
            NextTarget::Playlist(planned) => self.order_list.and_then(|list| {
                let tracks = &self.library.playlists[list].tracks;
                let matches = |cursor| {
                    self.order
                        .get(cursor)
                        .and_then(|id| self.library.locate(*id))
                        .and_then(|(_, i)| tracks.get(i))
                        == Some(&event.next.path)
                };
                let cursor = if matches(planned) {
                    planned
                } else {
                    (0..self.order.len()).find(|&cursor| matches(cursor))?
                };
                self.cursor = cursor;
                self.order.get(cursor).copied()
            }),
            NextTarget::Queue(entry, planned) => {
                let taken = self.play_queue.take(entry);
                let library = &self.library;
                taken
                    .filter(|id| library.locate(*id).is_some())
                    .or_else(|| resolve(library, planned))
            }
            NextTarget::Repeat(track) => resolve(&self.library, track),
        };
        if consumed_queue {
            self.save_queue();
        }
        let Some(id) = id else {
            self.advance_automatic(ctx);
            return;
        };
        self.record_play();
        if let Some(playing) = self.playing.take() {
            let position = playing.sink.get_pos();
            self.show_track(id, playing.sink, ctx);
            if let Some(playing) = &mut self.playing {
                playing.stats_pos = playing.sink.listened();
                playing.lastfm.rebase(event.listened_at_boundary);
            }
            self.save_playback(position);
            self.sync_presence();
            self.refresh_gapless();
        }
    }

    pub(super) fn advance_automatic(&mut self, ctx: &egui::Context) {
        // The ended track stays current until the worker has opened the next
        // one; without this guard every frame would start another open.
        if self.opening() {
            return;
        }
        let Some(current) = self.playing.as_ref().map(|playing| playing.id) else {
            return;
        };
        let mut request = track_open::Request::new(track_open::Exhausted::StopIfEnded).stepping(1);
        self.queue_candidates(&mut request);
        if self.library.repeat == Repeat::One {
            self.add_candidate(
                &mut request,
                current,
                track_open::Then::Repeat,
                "Could not repeat track",
            );
        }
        if self.order_list.is_some()
            && self.library.repeat == Repeat::All
            && self.adjacent_cursor(1).is_none()
        {
            for cursor in 0..self.order.len() {
                if let Some(id) = self.order.get(cursor).copied() {
                    self.add_candidate(
                        &mut request,
                        id,
                        track_open::Then::Cursor(cursor),
                        "Skipped unreadable track",
                    );
                }
            }
        }
        self.playlist_candidates(&mut request, 1);
        self.request_open(request, ctx);
    }

    pub(super) fn gapless_settings(&mut self, ui: &mut egui::Ui) -> bool {
        let changed = ui
            .checkbox(&mut self.library.gapless, "Gapless playback")
            .changed();
        let old_repeat = self.library.repeat;
        egui::ComboBox::from_label("Repeat")
            .selected_text(match old_repeat {
                Repeat::Off => "Off",
                Repeat::One => "One track",
                Repeat::All => "Playlist",
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.library.repeat, Repeat::Off, "Off");
                ui.selectable_value(&mut self.library.repeat, Repeat::One, "One track");
                ui.selectable_value(&mut self.library.repeat, Repeat::All, "Playlist");
            });
        let fade = ui
            .add(
                egui::Slider::new(&mut self.library.crossfade_seconds, 0..=10)
                    .text("Crossfade")
                    .custom_formatter(|seconds, _| {
                        if seconds == 0.0 {
                            "Off".into()
                        } else {
                            format!("{seconds} s")
                        }
                    }),
            )
            .on_hover_text(
                "Overlap tracks on automatic changes and skips. Use Shared output for mixed playlists.",
            )
            .changed();
        let levels=ui.checkbox(&mut self.library.match_levels,"Match loudness automatically").on_hover_text("Learns a fixed correction from 5 seconds of audible music and remembers it for future plays. Web players need Windows process audio capture. Maximum volume and bit-perfect output are respected.").changed();
        #[cfg(windows)]
        {
            let block = ui
                .checkbox(
                    &mut self.library.spotify_block_ads,
                    "Skip eligible Spotify ads",
                )
                .on_hover_text(
                    "Use Spotify’s Skip button when available. Other ads run to completion.",
                )
                .changed();
            let mute=ui.checkbox(&mut self.library.spotify_mute_ads, "Mute Spotify ads")
                .on_hover_text("Keep the Spotify session running silently through ads, then resume the selected song.").changed();
            if block || mute {
                self.save_view();
            }
        }
        let spotify_changed = cfg!(windows) && self.library.match_levels && ui.add(egui::Slider::new(&mut self.library.spotify_trim_db, -6..=12).text("Spotify level").suffix(" dB")).on_hover_text("Adjust Spotify relative to other sources. 0 dB uses automatic matching alone. Volume is capped at 100%.").changed();
        if self.library.crossfade_seconds > 0 {
            ui.weak("Web transitions depend on buffering. Spotify to Spotify fades out and back in without overlap.");
        }
        let cleared = self.library.match_levels
            && !self.library.song_levels.is_empty()
            && ui
                .button(format!(
                    "Clear learned levels ({})",
                    self.library.song_levels.len()
                ))
                .clicked();
        if cleared {
            self.clear_song_levels();
        }
        changed || fade || levels || cleared || spotify_changed || old_repeat != self.library.repeat
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forward_step_wraps_only_for_repeat_all() {
        assert_eq!(step_cursor(Repeat::All, None, 3, 1), Some(0));
        // The adjacent entry always wins; wrapping is the fallback at the end.
        assert_eq!(step_cursor(Repeat::All, Some(2), 3, 1), Some(2));
        assert_eq!(step_cursor(Repeat::Off, None, 3, 1), None);
        assert_eq!(step_cursor(Repeat::One, None, 3, 1), None);
    }

    #[test]
    fn backward_step_never_wraps() {
        for repeat in [Repeat::Off, Repeat::One, Repeat::All] {
            assert_eq!(step_cursor(repeat, None, 3, -1), None);
        }
        assert_eq!(step_cursor(Repeat::All, Some(0), 3, -1), Some(0));
    }

    #[test]
    fn an_empty_order_has_no_wrap_target() {
        assert_eq!(step_cursor(Repeat::All, None, 0, 1), None);
    }
}
