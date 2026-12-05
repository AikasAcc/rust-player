//! ABX comparison of two files. It plays through its own output stream, so
//! nothing counts as listened and the playlist position stays untouched.

use std::{
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool, mpsc},
    time::Duration,
};

use eframe::egui;
use rand::Rng;

use crate::{
    Player,
    audio::{AudioTrack, OutputMode, PreparedSource},
    title_format::duration_text,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Side {
    A,
    B,
    X,
}

pub(crate) struct Abx {
    files: [PathBuf; 2],
    names: [String; 2],
    x_is_a: bool,
    /// Whether each answer was right.
    trials: Vec<bool>,
    playing: Option<(Side, AudioTrack)>,
    opening: Option<(Side, mpsc::Receiver<Result<PreparedSource, String>>)>,
    /// Where playback starts or continues, shared by all three sides.
    position: Duration,
    duration: Option<Duration>,
    /// The released-gate of the last stream, so the next waits for the device.
    released: Option<Arc<AtomicBool>>,
    error: Option<String>,
}

/// One-sided binomial probability of `correct` or more right answers out of
/// `trials` by guessing.
pub(crate) fn p_value(correct: usize, trials: usize) -> f64 {
    let mut probability = 0.0;
    let mut combinations = 1.0_f64;
    for k in 0..=trials {
        if k > 0 {
            combinations = combinations * (trials + 1 - k) as f64 / k as f64;
        }
        if k >= correct {
            probability += combinations;
        }
    }
    probability / 2_f64.powi(trials as i32)
}

impl Abx {
    fn path(&self, side: Side) -> &PathBuf {
        match side {
            Side::A => &self.files[0],
            Side::B => &self.files[1],
            Side::X if self.x_is_a => &self.files[0],
            Side::X => &self.files[1],
        }
    }

    fn stop(&mut self) {
        if let Some((_, track)) = self.playing.take() {
            self.position = track.get_pos();
            self.released = Some(track.release_gate());
        }
        self.opening = None;
    }

    fn answer(&mut self, said_a: bool) {
        self.stop();
        self.trials.push(said_a == self.x_is_a);
        self.x_is_a = rand::rng().random_bool(0.5);
    }

    fn report(&self) -> String {
        let correct = self.trials.iter().filter(|right| **right).count();
        format!(
            "ABX: A = {}, B = {}\n{correct} of {} correct, p = {:.4}\n",
            self.files[0].display(),
            self.files[1].display(),
            self.trials.len(),
            p_value(correct, self.trials.len())
        )
    }
}

impl Player {
    pub(crate) fn open_abx(&mut self, list: usize, indices: &[usize]) {
        let playlist = &self.library.playlists[list];
        let view = self.views.get(&list);
        let files: Vec<(PathBuf, String)> = indices
            .iter()
            .filter_map(|&index| {
                let path = playlist.tracks.get(index)?;
                let info = view.and_then(|view| view.tracks.get(index));
                let name = info
                    .filter(|info| !info.title.is_empty())
                    .map(|info| info.title.clone())
                    .unwrap_or_else(|| {
                        path.file_name()
                            .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
                    });
                Some((path.clone(), name))
            })
            .collect();
        let durations = indices.iter().filter_map(|&index| {
            view.and_then(|view| view.tracks.get(index))
                .and_then(|info| info.duration)
        });
        let duration = durations.min();
        let mut files = files.into_iter();
        let Some((a, a_name)) = files.next() else {
            return;
        };
        // One file: the other comes from disk, such as a converted copy.
        let Some((b, b_name)) = files.next().or_else(|| {
            let path = rfd::FileDialog::new()
                .set_title("Choose the file to compare with")
                .add_filter("Audio", &crate::library::dialog_extensions(false))
                .pick_file()?;
            let name = path.file_name()?.to_string_lossy().into_owned();
            Some((path, name))
        }) else {
            return;
        };
        self.abx = Some(Abx {
            files: [a, b],
            names: [a_name, b_name],
            x_is_a: rand::rng().random_bool(0.5),
            trials: Vec::new(),
            playing: None,
            opening: None,
            position: Duration::ZERO,
            duration,
            released: None,
            error: None,
        });
    }

    fn abx_play(&mut self, side: Side, ctx: &egui::Context) {
        // The player and the comparison cannot share an exclusive device.
        if self.playing.is_some() {
            if self.library.audio_output.mode == OutputMode::Shared {
                self.pause();
            } else {
                self.stop();
            }
        }
        let options = self.output_request().options;
        let Some(abx) = &mut self.abx else {
            return;
        };
        abx.stop();
        abx.error = None;
        let path = abx.path(side).clone();
        let (tx, rx) = mpsc::channel();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(PreparedSource::open(&path, options));
            repaint.request_repaint();
        });
        abx.opening = Some((side, rx));
    }

    pub(crate) fn abx_dialog(&mut self, ctx: &egui::Context) {
        if self.abx.is_none() {
            return;
        }
        let mut request = self.output_request();
        let volume = if self.library.muted {
            0.0
        } else {
            self.library.volume
        };
        let Some(abx) = &mut self.abx else {
            return;
        };
        if let Some((side, rx)) = &abx.opening
            && let Ok(result) = rx.try_recv()
        {
            let side = *side;
            abx.opening = None;
            request.after = abx.released.take();
            match result.and_then(|source| {
                AudioTrack::start(source, request, abx.position, volume, false, ctx)
            }) {
                Ok(track) => abx.playing = Some((side, track)),
                Err(error) => abx.error = Some(error),
            }
        }
        if let Some((_, track)) = &mut abx.playing {
            if let Some(message) = track.poll()
                && track.failed
            {
                abx.error = Some(message);
            }
            if track.failed || track.empty() {
                abx.stop();
                if abx
                    .duration
                    .is_some_and(|duration| abx.position >= duration)
                {
                    abx.position = Duration::ZERO;
                }
            } else {
                abx.position = track.get_pos();
                ctx.request_repaint_after(Duration::from_millis(200));
            }
        }

        let mut open = true;
        let mut play = None;
        let mut stop = false;
        let mut answer = None;
        let mut reset = false;
        let mut seek = None;
        let mut copy = false;
        egui::Window::new("ABX comparison")
            .open(&mut open)
            .collapsible(false)
            .default_width(460.0)
            .show(ctx, |ui| {
                ui.weak("Listen to A, B and X, then say which one X is. Loudness differences make the test easy: match the levels first, for example with ReplayGain.");
                ui.add_space(4.0);
                egui::Grid::new("abx files").num_columns(2).show(ui, |ui| {
                    for (label, (name, path)) in ["A", "B"]
                        .iter()
                        .zip(abx.names.iter().zip(abx.files.iter()))
                    {
                        ui.strong(*label);
                        ui.label(name).on_hover_text(path.display().to_string());
                        ui.end_row();
                    }
                });
                ui.add_space(6.0);
                let now = abx.playing.as_ref().map(|(side, _)| *side);
                let loading = abx.opening.as_ref().map(|(side, _)| *side);
                ui.horizontal(|ui| {
                    for (side, label) in [(Side::A, "Play A"), (Side::B, "Play B"), (Side::X, "Play X")] {
                        let active = now == Some(side) || loading == Some(side);
                        if ui.selectable_label(active, label).clicked() {
                            play = Some(side);
                        }
                    }
                    if ui
                        .add_enabled(now.is_some(), egui::Button::new("Stop"))
                        .clicked()
                    {
                        stop = true;
                    }
                    if loading.is_some() {
                        ui.spinner();
                    }
                });
                if let Some(duration) = abx.duration.filter(|duration| !duration.is_zero()) {
                    let mut seconds = abx.position.as_secs_f32();
                    ui.horizontal(|ui| {
                        ui.spacing_mut().slider_width = 300.0;
                        let slider =
                            egui::Slider::new(&mut seconds, 0.0..=duration.as_secs_f32())
                                .show_value(false);
                        if ui.add(slider).changed() {
                            seek = Some(Duration::from_secs_f32(seconds));
                        }
                        ui.weak(format!(
                            "{} / {}",
                            duration_text(abx.position.as_secs()),
                            duration_text(duration.as_secs())
                        ));
                    });
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button("X is A").clicked() {
                        answer = Some(true);
                    }
                    if ui.button("X is B").clicked() {
                        answer = Some(false);
                    }
                });
                let correct = abx.trials.iter().filter(|right| **right).count();
                let trials = abx.trials.len();
                ui.add_space(4.0);
                if trials == 0 {
                    ui.weak("No answers yet. About 10 to 16 trials give a meaningful result.");
                } else {
                    let p = p_value(correct, trials);
                    ui.label(format!("{correct} of {trials} correct · p = {p:.4}"));
                    let verdict = if p < 0.05 {
                        "Very unlikely to be guessing: you probably hear a difference."
                    } else {
                        "Could still be guessing."
                    };
                    ui.weak(verdict);
                }
                if let Some(error) = &abx.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                ui.separator();
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(trials > 0, egui::Button::new("Start over"))
                        .clicked()
                    {
                        reset = true;
                    }
                    if ui
                        .add_enabled(trials > 0, egui::Button::new("Copy result"))
                        .clicked()
                    {
                        copy = true;
                    }
                });
            });
        if copy {
            ctx.copy_text(abx.report());
        }
        if stop {
            abx.stop();
        }
        if let Some(position) = seek {
            abx.position = position;
            if let Some((_, track)) = &abx.playing {
                let _ = track.try_seek(position);
            }
        }
        if let Some(said_a) = answer {
            abx.answer(said_a);
        }
        if reset {
            abx.stop();
            abx.trials.clear();
            abx.position = Duration::ZERO;
        }
        if !open {
            self.abx = None;
        } else if let Some(side) = play {
            self.abx_play(side, ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::p_value;

    #[test]
    fn guessing_probabilities() {
        assert!((p_value(0, 10) - 1.0).abs() < 1e-12);
        assert!((p_value(10, 10) - 1.0 / 1024.0).abs() < 1e-12);
        // 9 or more of 10: (10 + 1) / 1024.
        assert!((p_value(9, 10) - 11.0 / 1024.0).abs() < 1e-12);
        assert!(p_value(12, 16) < 0.05);
        assert!(p_value(11, 16) > 0.05);
    }
}
