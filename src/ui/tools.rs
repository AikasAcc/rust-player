//! The dynamic range meter and the file check: a window listing the chosen
//! files with each result, filled by `analysis` worker threads.

use std::{
    collections::{BTreeMap, HashSet},
    path::PathBuf,
    sync::mpsc,
    time::Instant,
};

use eframe::egui;

use crate::{
    Player,
    analysis::{self, Checked, Dr, Event},
    library,
    title_format::duration_text,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    DynamicRange,
    Check,
}

impl Kind {
    fn title(self) -> &'static str {
        match self {
            Kind::DynamicRange => "Dynamic range",
            Kind::Check => "Check files",
        }
    }
}

pub(crate) enum Outcome {
    Dr(Dr),
    Checked(Checked),
}

fn measure_job(
    path: &std::path::Path,
    cancel: &std::sync::atomic::AtomicBool,
    progress: &mut dyn FnMut(f32),
) -> Result<Outcome, String> {
    analysis::measure(path, cancel, progress).map(Outcome::Dr)
}

fn check_job(
    path: &std::path::Path,
    cancel: &std::sync::atomic::AtomicBool,
    progress: &mut dyn FnMut(f32),
) -> Result<Outcome, String> {
    analysis::check(path, cancel, progress).map(Outcome::Checked)
}

enum State {
    Waiting,
    Running(f32),
    Done(Outcome),
    Failed(String),
}

struct Row {
    path: PathBuf,
    name: String,
    /// Album artist and album; tracks sharing it form an album.
    album: Option<String>,
    state: State,
}

pub(crate) struct ToolDialog {
    kind: Kind,
    rows: Vec<Row>,
    run: analysis::Run<Outcome>,
    started: Instant,
    took: Option<std::time::Duration>,
    only_problems: bool,
    /// Tag writing in the background: (written, errors).
    writing: Option<mpsc::Receiver<(usize, Vec<String>)>>,
    message: Option<String>,
}

impl ToolDialog {
    fn done(&self) -> bool {
        self.took.is_some()
    }

    pub(crate) fn running(&self) -> bool {
        !self.done() || self.writing.is_some()
    }

    /// Album values, keyed by album, for albums with two or more measured
    /// tracks.
    fn albums(&self) -> BTreeMap<String, u8> {
        let mut values: BTreeMap<String, Vec<f32>> = BTreeMap::new();
        for row in &self.rows {
            if let (Some(album), State::Done(Outcome::Dr(dr))) = (&row.album, &row.state) {
                values.entry(album.clone()).or_default().push(dr.value);
            }
        }
        values
            .into_iter()
            .filter(|(_, tracks)| tracks.len() > 1)
            .filter_map(|(album, tracks)| Some((album, analysis::album_value(&tracks)?)))
            .collect()
    }

    fn report(&self) -> String {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        let rule = "-".repeat(72);
        let mut text = format!(
            "Rust Player · {} · {}\n{rule}\n",
            self.kind.title(),
            crate::title_format::date_text(now)
        );
        match self.kind {
            Kind::DynamicRange => {
                text.push_str("DR      Peak        RMS         Duration  Track\n");
                for row in &self.rows {
                    match &row.state {
                        State::Done(Outcome::Dr(dr)) => text.push_str(&format!(
                            "DR{:<4}  {:>7.2} dB  {:>7.2} dB  {:>8}  {}\n",
                            dr.rounded(),
                            dr.peak_db,
                            dr.rms_db,
                            duration_text(dr.duration.as_secs()),
                            row.name
                        )),
                        State::Failed(error) => {
                            text.push_str(&format!(
                                "—                                         {}: {error}\n",
                                row.name
                            ));
                        }
                        _ => {}
                    }
                }
                text.push_str(&rule);
                text.push('\n');
                for (album, value) in self.albums() {
                    text.push_str(&format!("Album DR{value}: {album}\n"));
                }
            }
            Kind::Check => {
                for row in &self.rows {
                    let result = match &row.state {
                        State::Done(Outcome::Checked(checked)) => {
                            checked.warning.clone().map_or_else(
                                || "OK".to_owned(),
                                |warning| format!("Warning: {warning}"),
                            )
                        }
                        State::Failed(error) => format!("Error: {error}"),
                        _ => "Not checked".to_owned(),
                    };
                    text.push_str(&format!("{result} · {}\n", row.path.display()));
                }
            }
        }
        text
    }
}

fn is_problem(state: &State) -> bool {
    match state {
        State::Failed(error) => error != analysis::CANCELLED,
        State::Done(Outcome::Checked(checked)) => checked.warning.is_some(),
        _ => false,
    }
}

impl Player {
    pub(crate) fn open_tool(
        &mut self,
        kind: Kind,
        list: usize,
        indices: &[usize],
        ctx: &egui::Context,
    ) {
        if self
            .tool_dialog
            .as_ref()
            .is_some_and(|dialog| !dialog.done())
        {
            return;
        }
        let playlist = &self.library.playlists[list];
        let view = self.views.get(&list);
        let mut seen = HashSet::new();
        let rows: Vec<Row> = indices
            .iter()
            .filter_map(|&index| {
                let path = playlist.tracks.get(index)?;
                if crate::stream::is_stream(path) || !seen.insert(library::path_key(path)) {
                    return None;
                }
                let info = view.and_then(|view| view.tracks.get(index));
                let file = || {
                    path.file_name()
                        .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
                };
                let name = info
                    .filter(|info| !info.title.is_empty())
                    .map_or_else(file, |info| {
                        if info.artist.is_empty() {
                            info.title.clone()
                        } else {
                            format!("{} - {}", info.artist, info.title)
                        }
                    });
                let album = info.filter(|info| !info.album.is_empty()).map(|info| {
                    if info.album_artist.is_empty() {
                        info.album.clone()
                    } else {
                        format!("{} - {}", info.album_artist, info.album)
                    }
                });
                Some(Row {
                    path: path.clone(),
                    name,
                    album,
                    state: State::Waiting,
                })
            })
            .collect();
        if rows.is_empty() {
            return;
        }
        let paths = rows.iter().map(|row| row.path.clone()).collect();
        let job: analysis::Job<Outcome> = match kind {
            Kind::DynamicRange => measure_job,
            Kind::Check => check_job,
        };
        let repaint = ctx.clone();
        let run = analysis::start(paths, job, move || repaint.request_repaint());
        self.tool_dialog = Some(ToolDialog {
            kind,
            rows,
            run,
            started: Instant::now(),
            took: None,
            only_problems: false,
            writing: None,
            message: None,
        });
    }

    pub(crate) fn tool_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.tool_dialog else {
            return;
        };
        let mut finished = false;
        for event in dialog.run.events.try_iter() {
            match event {
                Event::Started(index) => dialog.rows[index].state = State::Running(0.0),
                Event::Progress(index, fraction) => {
                    dialog.rows[index].state = State::Running(fraction);
                }
                Event::Finished(index, result) => {
                    dialog.rows[index].state = match result {
                        Ok(outcome) => State::Done(outcome),
                        Err(error) => State::Failed(error),
                    };
                }
                Event::Done => {
                    dialog.took = Some(dialog.started.elapsed());
                    finished = true;
                }
            }
        }
        if let Some(writing) = &dialog.writing
            && let Ok((written, errors)) = writing.try_recv()
        {
            dialog.writing = None;
            dialog.message = Some(if errors.is_empty() {
                format!("Tags written to {written} files.")
            } else {
                format!(
                    "Tags written to {written} files; {} failed: {}",
                    errors.len(),
                    errors.join("; ")
                )
            });
        }
        let mut stored = None;
        if finished && dialog.kind == Kind::DynamicRange {
            let albums = dialog.albums();
            let values: Vec<_> = dialog
                .rows
                .iter()
                .filter_map(|row| match &row.state {
                    State::Done(Outcome::Dr(dr)) => Some((
                        library::path_key(&row.path),
                        analysis::Stored {
                            track: dr.rounded(),
                            album: row
                                .album
                                .as_ref()
                                .and_then(|album| albums.get(album).copied()),
                        },
                    )),
                    _ => None,
                })
                .collect();
            stored = Some(values);
        }

        let done = dialog.done();
        let mut open = true;
        let mut close = false;
        let mut write_tags = false;
        let mut copy = false;
        let mut window = egui::Window::new(dialog.kind.title())
            .collapsible(false)
            .default_width(640.0)
            .default_height(420.0);
        if done {
            window = window.open(&mut open);
        }
        window.show(ctx, |ui| {
            let total = dialog.rows.len();
            let finished_rows = dialog
                .rows
                .iter()
                .filter(|row| matches!(row.state, State::Done(_) | State::Failed(_)))
                .count();
            let running: f32 = dialog
                .rows
                .iter()
                .map(|row| match row.state {
                    State::Running(fraction) => fraction,
                    _ => 0.0,
                })
                .sum();
            if done {
                let problems = dialog.rows.iter().filter(|row| is_problem(&row.state)).count();
                let took = dialog.took.map_or(0, |took| took.as_secs());
                let mut summary = match dialog.kind {
                    Kind::DynamicRange => format!("Measured {finished_rows} of {total} files"),
                    Kind::Check => format!(
                        "Checked {finished_rows} files: {} OK, {problems} with problems",
                        finished_rows - problems
                    ),
                };
                summary.push_str(&format!(" in {}.", duration_text(took)));
                if dialog.run.cancelled() {
                    summary.push_str(" Cancelled.");
                }
                ui.label(summary);
            } else {
                ui.add(
                    egui::ProgressBar::new((finished_rows as f32 + running) / total.max(1) as f32)
                        .text(format!("{finished_rows} of {total}")),
                );
            }
            if dialog.kind == Kind::Check {
                ui.checkbox(&mut dialog.only_problems, "Show only files with problems");
            }
            ui.separator();
            let albums = if dialog.kind == Kind::DynamicRange && done {
                dialog.albums()
            } else {
                BTreeMap::new()
            };
            let height = (ui.available_height() - 40.0).max(120.0);
            egui::ScrollArea::vertical()
                .max_height(height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    egui::Grid::new("tool rows")
                        .num_columns(3)
                        .striped(true)
                        .spacing([16.0, 4.0])
                        .show(ui, |ui| {
                            for row in &dialog.rows {
                                if dialog.only_problems && !is_problem(&row.state) {
                                    continue;
                                }
                                result_cell(ui, &row.state);
                                ui.label(&row.name).on_hover_text(row.path.display().to_string());
                                match &row.state {
                                    State::Failed(error) if error != analysis::CANCELLED => {
                                        ui.weak(error);
                                    }
                                    State::Done(Outcome::Checked(Checked {
                                        warning: Some(warning),
                                        ..
                                    })) => {
                                        ui.weak(warning);
                                    }
                                    _ => {
                                        ui.label("");
                                    }
                                }
                                ui.end_row();
                            }
                        });
                    for (album, value) in &albums {
                        ui.horizontal(|ui| {
                            ui.strong(format!("DR{value}"));
                            ui.label(format!("Album · {album}"));
                        });
                    }
                });
            if let Some(message) = &dialog.message {
                ui.label(message);
            }
            ui.separator();
            ui.horizontal(|ui| {
                if !done {
                    if ui.button("Cancel").clicked() {
                        dialog.run.cancel();
                    }
                    return;
                }
                if dialog.kind == Kind::DynamicRange {
                    let any = dialog
                        .rows
                        .iter()
                        .any(|row| matches!(row.state, State::Done(Outcome::Dr(_))));
                    if ui
                        .add_enabled(
                            any && dialog.writing.is_none(),
                            egui::Button::new("Write tags"),
                        )
                        .on_hover_text(
                            "Writes DYNAMIC RANGE and, for albums, ALBUM DYNAMIC RANGE into the files",
                        )
                        .clicked()
                    {
                        write_tags = true;
                    }
                    if dialog.writing.is_some() {
                        ui.spinner();
                    }
                }
                if ui.button("Copy report").clicked() {
                    copy = true;
                }
                if ui.button("Close").clicked() {
                    close = true;
                }
            });
        });
        if copy {
            ctx.copy_text(dialog.report());
        }
        if write_tags {
            let albums = dialog.albums();
            let jobs: Vec<_> = dialog
                .rows
                .iter()
                .filter_map(|row| match &row.state {
                    State::Done(Outcome::Dr(dr)) => Some((
                        row.path.clone(),
                        dr.rounded(),
                        row.album
                            .as_ref()
                            .and_then(|album| albums.get(album).copied()),
                    )),
                    _ => None,
                })
                .collect();
            let (tx, rx) = mpsc::channel();
            let repaint = ctx.clone();
            std::thread::spawn(move || {
                let mut written = 0;
                let mut errors = Vec::new();
                for (path, track, album) in jobs {
                    match analysis::write_tags(&path, track, album) {
                        Ok(()) => written += 1,
                        Err(error) => errors.push(format!(
                            "{}: {error}",
                            path.file_name().map_or_else(
                                || path.display().to_string(),
                                |name| name.to_string_lossy().into_owned()
                            )
                        )),
                    }
                }
                let _ = tx.send((written, errors));
                repaint.request_repaint();
            });
            dialog.writing = Some(rx);
            dialog.message = None;
        }
        if (!open || close) && dialog.writing.is_none() {
            self.tool_dialog = None;
        }
        if let Some(values) = stored
            && !values.is_empty()
        {
            self.library.dynamic_range.extend(values);
            analysis::share(&self.library.dynamic_range);
            self.save();
        }
    }
}

fn result_cell(ui: &mut egui::Ui, state: &State) {
    match state {
        State::Waiting => {
            ui.weak("Waiting");
        }
        State::Running(fraction) => {
            ui.add(
                egui::ProgressBar::new(*fraction)
                    .desired_width(90.0)
                    .show_percentage(),
            );
        }
        State::Done(Outcome::Dr(dr)) => {
            ui.strong(format!("DR{}", dr.rounded()))
                .on_hover_text(format!(
                    "{:.2}\nPeak {:.2} dB · RMS {:.2} dB · {}",
                    dr.value,
                    dr.peak_db,
                    dr.rms_db,
                    duration_text(dr.duration.as_secs())
                ));
        }
        State::Done(Outcome::Checked(checked)) => match &checked.warning {
            None => {
                ui.label("OK");
            }
            Some(warning) => {
                ui.colored_label(ui.visuals().warn_fg_color, "Warning")
                    .on_hover_text(warning);
            }
        },
        State::Failed(error) if error == analysis::CANCELLED => {
            ui.weak("Cancelled");
        }
        State::Failed(error) => {
            ui.colored_label(ui.visuals().error_fg_color, "Error")
                .on_hover_text(error);
        }
    }
}
