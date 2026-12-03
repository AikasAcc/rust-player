use crate::convert::{self, Encoder, Event, Job, PRESETS, ReplayGain, Tool, Tools};
use crate::*;
use std::path::Path;
use std::time::Instant;

/// Finds encoders off the UI thread and again whenever a path changes.
#[derive(Default)]
pub(crate) struct EncoderScan {
    tools: Option<Tools>,
    scanned_for: Option<ToolPaths>,
    rx: Option<mpsc::Receiver<(ToolPaths, Tools)>>,
}

type ToolPaths = [Option<PathBuf>; 4];

impl EncoderScan {
    fn poll(&mut self, settings: &convert::Settings, ctx: &egui::Context) -> Option<&Tools> {
        let key: ToolPaths = Tool::ALL.map(|tool| settings.path(tool).map(Path::to_path_buf));
        if let Some(rx) = &self.rx
            && let Ok((scanned, tools)) = rx.try_recv()
        {
            self.rx = None;
            if scanned == key {
                self.tools = Some(tools);
            }
        }
        if self.scanned_for.as_ref() != Some(&key) && self.rx.is_none() {
            let (tx, rx) = mpsc::channel();
            let settings = settings.clone();
            let repaint = ctx.clone();
            let scanned = key.clone();
            std::thread::spawn(move || {
                let tools = Tools::locate(&settings);
                let _ = tx.send((scanned, tools));
                repaint.request_repaint();
            });
            self.scanned_for = Some(key);
            self.rx = Some(rx);
        }
        self.tools.as_ref()
    }

    fn rescan(&mut self) {
        self.scanned_for = None;
    }
}

type PlanKey = (String, String, Option<PathBuf>);
type Plan = Result<Vec<Job>, String>;

pub(crate) struct ConvertDialog {
    tracks: Vec<(PathBuf, Option<library::TrackInfo>)>,
    preset: String,
    pattern: String,
    destination: Option<PathBuf>,
    replay_gain: ReplayGain,
    plan: Option<Plan>,
    plan_for: Option<PlanKey>,
    plan_rx: Option<mpsc::Receiver<(PlanKey, Plan)>>,
    progress: Option<Progress>,
}

struct Progress {
    run: convert::Run,
    rows: Vec<Row>,
    format: &'static str,
    destination: Option<PathBuf>,
    started: Instant,
    done: bool,
    /// Time the whole run took, fixed when it ends.
    took: Option<std::time::Duration>,
}

struct Row {
    source: PathBuf,
    target: PathBuf,
    state: RowState,
}

enum RowState {
    Waiting,
    Running(f32),
    Done,
    Failed(String),
}

impl ConvertDialog {
    pub(crate) fn running(&self) -> bool {
        self.progress
            .as_ref()
            .is_some_and(|progress| !progress.done)
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn shown_target(job_source: &Path, target: &Path, destination: Option<&Path>) -> String {
    let base = destination.or_else(|| job_source.parent());
    base.and_then(|base| target.strip_prefix(base).ok())
        .unwrap_or(target)
        .display()
        .to_string()
}

fn files(count: usize) -> String {
    if count == 1 {
        "1 file".to_owned()
    } else {
        format!("{count} files")
    }
}

const SAME_NAME: (&str, &str) = ("Same name as the source", "%filename%");

impl Player {
    pub(crate) fn open_convert_dialog(
        &mut self,
        list: usize,
        indices: &[usize],
        ctx: &egui::Context,
    ) {
        if self
            .convert_dialog
            .as_ref()
            .is_some_and(ConvertDialog::running)
        {
            return;
        }
        let playlist = &self.library.playlists[list];
        let view = self.views.get(&list);
        let mut seen = HashSet::new();
        let tracks: Vec<_> = indices
            .iter()
            .filter_map(|&index| {
                let path = playlist.tracks.get(index)?;
                seen.insert(library::path_key(path)).then(|| {
                    let info = view.and_then(|view| view.tracks.get(index)).cloned();
                    (path.clone(), info)
                })
            })
            .collect();
        if tracks.is_empty() {
            return;
        }
        let settings = &self.library.converter;
        self.convert_dialog = Some(ConvertDialog {
            tracks,
            preset: convert::preset(&settings.preset).id.to_owned(),
            pattern: settings.pattern.clone(),
            destination: settings.destination.clone(),
            replay_gain: settings.replay_gain,
            plan: None,
            plan_for: None,
            plan_rx: None,
            progress: None,
        });
        // Pick up encoders installed since the last look.
        self.encoders.rescan();
        ctx.request_repaint();
    }

    pub(crate) fn convert_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.convert_dialog else {
            return;
        };
        let tools = self.encoders.poll(&self.library.converter, ctx).cloned();
        let mut notice = None;
        if let Some(progress) = &mut dialog.progress {
            for event in progress.run.events.try_iter() {
                match event {
                    Event::Started(index) => progress.rows[index].state = RowState::Running(0.0),
                    Event::Progress(index, fraction) => {
                        progress.rows[index].state = RowState::Running(fraction);
                    }
                    Event::Finished(index, result) => {
                        progress.rows[index].state = match result {
                            Ok(()) => RowState::Done,
                            Err(error) => RowState::Failed(error),
                        };
                    }
                    Event::Done => {
                        progress.done = true;
                        progress.took = Some(progress.started.elapsed());
                        let converted = progress
                            .rows
                            .iter()
                            .filter(|row| matches!(row.state, RowState::Done))
                            .count();
                        let failed = progress
                            .rows
                            .iter()
                            .filter(|row| {
                                matches!(&row.state, RowState::Failed(error) if error != convert::CANCELLED)
                            })
                            .count();
                        let mut message =
                            format!("Converted {} to {}.", files(converted), progress.format);
                        if failed > 0 {
                            message.push_str(&format!(" {} failed.", files(failed)));
                        }
                        if progress.run.cancelled() {
                            message.push_str(" Cancelled.");
                        }
                        notice = Some(message);
                    }
                }
            }
        } else {
            let inputs = (
                dialog.preset.clone(),
                dialog.pattern.clone(),
                dialog.destination.clone(),
            );
            if let Some(rx) = &dialog.plan_rx
                && let Ok((computed_for, result)) = rx.try_recv()
            {
                dialog.plan_rx = None;
                if Some(&computed_for) == dialog.plan_for.as_ref() {
                    dialog.plan = Some(result);
                }
            }
            if dialog.plan_for.as_ref() != Some(&inputs) && dialog.plan_rx.is_none() {
                let (tx, rx) = mpsc::channel();
                let tracks = dialog.tracks.clone();
                let key = inputs.clone();
                let repaint = ctx.clone();
                std::thread::spawn(move || {
                    let preset = convert::preset(&key.0);
                    let result =
                        convert::plan(&key.1, key.2.as_deref(), preset, &tracks, &|path| {
                            path.exists()
                        });
                    let _ = tx.send((key, result));
                    repaint.request_repaint();
                });
                dialog.plan_for = Some(inputs);
                dialog.plan_rx = Some(rx);
            }
        }

        let running = dialog.running();
        let mut open = true;
        let mut close = false;
        let mut start = None;
        let mut open_settings = false;
        let mut reveal = None;
        let mut window = egui::Window::new("Convert")
            .collapsible(false)
            .default_width(720.0)
            .default_height(480.0);
        if !running {
            window = window.open(&mut open);
        }
        window.show(ctx, |ui| {
            if let Some(progress) = &mut dialog.progress {
                progress_view(ui, progress, &mut close, &mut reveal);
                return;
            }
            let preset = convert::preset(&dialog.preset);
            ui.horizontal(|ui| {
                ui.label("Format");
                egui::ComboBox::from_id_salt("convert preset")
                    .selected_text(preset.label)
                    .width(260.0)
                    .show_ui(ui, |ui| {
                        for option in PRESETS {
                            ui.selectable_value(
                                &mut dialog.preset,
                                option.id.to_owned(),
                                option.label,
                            );
                        }
                    });
            });
            let encoder = tools.as_ref().map(|tools| convert::encoder(preset, tools));
            ui.horizontal_wrapped(|ui| {
                ui.label("Encoder");
                match &encoder {
                    None => {
                        ui.spinner();
                    }
                    Some(Ok(encoder)) => {
                        ui.weak(encoder.label());
                    }
                    Some(Err(error)) => {
                        ui.colored_label(ui.visuals().warn_fg_color, error);
                        if ui.button("Converter settings").clicked() {
                            open_settings = true;
                        }
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label("Destination");
                if ui
                    .radio(dialog.destination.is_none(), "Next to the source files")
                    .clicked()
                {
                    dialog.destination = None;
                }
                let label = dialog.destination.as_ref().map_or_else(
                    || "Choose folder…".to_owned(),
                    |folder| folder.display().to_string(),
                );
                if ui.radio(dialog.destination.is_some(), label).clicked()
                    && let Some(folder) = rfd::FileDialog::new()
                        .set_title("Folder for converted files")
                        .pick_folder()
                {
                    dialog.destination = Some(folder);
                }
            });
            ui.horizontal(|ui| {
                ui.label("File names");
                let mut pattern = if dialog.pattern.is_empty() {
                    rename::DEFAULT_PATTERN.to_owned()
                } else {
                    dialog.pattern.clone()
                };
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut pattern)
                            .desired_width(ui.available_width() - 90.0)
                            .font(egui::TextStyle::Monospace),
                    )
                    .on_hover_text(
                        "Title-format fields like %album artist%, %album%, %tracknumber% \
                         and %title%; %filename% keeps the source name. A backslash \
                         starts a new folder. The extension is added for you.",
                    )
                    .changed()
                {
                    dialog.pattern = pattern;
                }
                ui.menu_button("Presets", |ui| {
                    for (name, pattern) in std::iter::once(&SAME_NAME).chain(rename::PRESETS) {
                        if ui.button(*name).clicked() {
                            dialog.pattern = (*pattern).to_owned();
                            ui.close();
                        }
                    }
                });
            });
            ui.horizontal(|ui| {
                ui.label("ReplayGain");
                ui.radio_value(
                    &mut dialog.replay_gain,
                    ReplayGain::Keep,
                    "Copy from source",
                );
                ui.radio_value(&mut dialog.replay_gain, ReplayGain::Remove, "Leave out");
                ui.radio_value(
                    &mut dialog.replay_gain,
                    ReplayGain::Scan,
                    "Measure converted files",
                );
            });
            ui.separator();
            let Some(plan) = &dialog.plan else {
                ui.spinner();
                return;
            };
            let jobs = match plan {
                Ok(jobs) => jobs,
                Err(error) => {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                    return;
                }
            };
            let converting = jobs.iter().filter(|job| job.skip.is_none()).count();
            let skipped = jobs.len() - converting;
            ui.horizontal_wrapped(|ui| {
                ui.strong(format!("{converting} to convert"));
                if skipped > 0 {
                    ui.colored_label(ui.visuals().warn_fg_color, format!("· {skipped} left out"));
                }
            });
            let destination = dialog.destination.as_deref();
            let row_height = ui.spacing().interact_size.y;
            let height = (ui.available_height() - 40.0).max(120.0);
            egui::ScrollArea::both()
                .max_height(height)
                .auto_shrink([false, true])
                .show_rows(ui, row_height, jobs.len(), |ui, range| {
                    egui::Grid::new("convert preview")
                        .num_columns(3)
                        .striped(true)
                        .show(ui, |ui| {
                            for job in &jobs[range] {
                                ui.label(file_name(&job.source))
                                    .on_hover_text(job.source.display().to_string());
                                ui.label("→");
                                let shown = shown_target(&job.source, &job.target, destination);
                                match &job.skip {
                                    None => {
                                        ui.label(shown)
                                            .on_hover_text(job.target.display().to_string());
                                    }
                                    Some(reason) => {
                                        ui.colored_label(ui.visuals().warn_fg_color, shown)
                                            .on_hover_text(reason);
                                    }
                                }
                                ui.end_row();
                            }
                        });
                });
            ui.separator();
            ui.horizontal(|ui| {
                let ready = matches!(encoder, Some(Ok(_)));
                if ui
                    .add_enabled(
                        converting > 0 && ready,
                        egui::Button::new(format!("Convert {}", files(converting))),
                    )
                    .on_hover_text("Existing files are never replaced.")
                    .clicked()
                    && let Some(Ok(encoder)) = encoder
                {
                    start = Some((
                        encoder,
                        jobs.iter()
                            .filter(|job| job.skip.is_none())
                            .cloned()
                            .collect::<Vec<_>>(),
                    ));
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
        });
        if let Some((encoder, jobs)) = start {
            self.start_conversion(encoder, jobs, ctx);
        }
        if let Some(folder) = reveal {
            let _ = std::process::Command::new("explorer.exe")
                .arg(folder)
                .spawn();
        }
        if open_settings {
            self.dialogs.settings_page = Some(crate::settings::Page::Converter);
        }
        if let Some(message) = notice {
            self.show_notice(message);
        }
        if (!open || close)
            && !self
                .convert_dialog
                .as_ref()
                .is_some_and(ConvertDialog::running)
        {
            self.convert_dialog = None;
        }
    }

    fn start_conversion(&mut self, encoder: Encoder, jobs: Vec<Job>, ctx: &egui::Context) {
        let Some(dialog) = &mut self.convert_dialog else {
            return;
        };
        let settings = &mut self.library.converter;
        settings.preset = dialog.preset.clone();
        settings.pattern = dialog.pattern.clone();
        settings.destination = dialog.destination.clone();
        settings.replay_gain = dialog.replay_gain;
        let preset = convert::preset(&dialog.preset);
        let batch = convert::Batch {
            jobs: jobs
                .iter()
                .enumerate()
                .map(|(index, job)| {
                    (
                        index,
                        job.source.clone(),
                        job.info.clone(),
                        job.target.clone(),
                    )
                })
                .collect(),
            encoder,
            preset,
            replay_gain: dialog.replay_gain,
            workers: settings.workers(),
        };
        let repaint = ctx.clone();
        let run = convert::start(batch, move || repaint.request_repaint());
        dialog.progress = Some(Progress {
            run,
            rows: jobs
                .into_iter()
                .map(|job| Row {
                    source: job.source,
                    target: job.target,
                    state: RowState::Waiting,
                })
                .collect(),
            format: preset.label,
            destination: dialog.destination.clone(),
            started: Instant::now(),
            done: false,
            took: None,
        });
        self.save();
    }

    /// Settings → Converter: encoder paths and parallel jobs.
    pub(crate) fn converter_settings(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        ui.weak(
            "Converting uses encoders you already have; Rust Player does not download any. \
             Programs on PATH are found automatically. FFmpeg alone covers every format.",
        );
        let tools = self
            .encoders
            .poll(&self.library.converter, ui.ctx())
            .cloned();
        egui::Grid::new("encoder paths")
            .num_columns(3)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                for tool in Tool::ALL {
                    ui.label(tool.label());
                    let configured = self.library.converter.path(tool).map(Path::to_path_buf);
                    let found = tools.as_ref().and_then(|tools| tools.get(tool));
                    match (&configured, found) {
                        (Some(path), Some(_)) => {
                            ui.label(path.display().to_string());
                        }
                        (Some(path), None) => {
                            ui.colored_label(
                                ui.visuals().warn_fg_color,
                                format!("{} (not found)", path.display()),
                            );
                        }
                        (None, Some(path)) => {
                            ui.weak(format!("On PATH: {}", path.display()));
                        }
                        (None, None) if tools.is_none() => {
                            ui.spinner();
                        }
                        (None, None) => {
                            ui.weak(format!("{} not found", tool.exe()));
                        }
                    }
                    ui.horizontal(|ui| {
                        if ui.button("Browse…").clicked()
                            && let Some(path) = rfd::FileDialog::new()
                                .set_title(format!("Find {}", tool.exe()))
                                .add_filter("Program", &["exe"])
                                .pick_file()
                        {
                            *self.library.converter.path_mut(tool) = Some(path);
                            changed = true;
                        }
                        if configured.is_some() && ui.button("Use PATH").clicked() {
                            *self.library.converter.path_mut(tool) = None;
                            changed = true;
                        }
                    });
                    ui.end_row();
                }
            });
        ui.horizontal(|ui| {
            ui.label("Files at once");
            changed |= ui
                .add(egui::DragValue::new(&mut self.library.converter.threads).range(0..=32))
                .changed();
            let automatic = convert::Settings::default().workers();
            ui.weak(format!("0 = automatic ({automatic})"));
        });
        if ui.button("Look again").clicked() {
            self.encoders.rescan();
        }
        changed
    }
}

fn progress_view(
    ui: &mut egui::Ui,
    progress: &mut Progress,
    close: &mut bool,
    reveal: &mut Option<PathBuf>,
) {
    let total = progress.rows.len().max(1);
    let finished = progress
        .rows
        .iter()
        .filter(|row| matches!(row.state, RowState::Done | RowState::Failed(_)))
        .count();
    let partial: f32 = progress
        .rows
        .iter()
        .map(|row| match row.state {
            RowState::Running(fraction) => fraction,
            RowState::Done | RowState::Failed(_) => 1.0,
            RowState::Waiting => 0.0,
        })
        .sum();
    let fraction = partial / total as f32;
    let seconds = progress
        .took
        .unwrap_or_else(|| progress.started.elapsed())
        .as_secs();
    let text = if progress.done {
        let count = |wanted: fn(&RowState) -> bool| {
            progress
                .rows
                .iter()
                .filter(|row| wanted(&row.state))
                .count()
        };
        let converted = count(|state| matches!(state, RowState::Done));
        let cancelled = count(|state| {
            matches!(state, RowState::Waiting)
                || matches!(state, RowState::Failed(error) if error == convert::CANCELLED)
        });
        let failed = progress.rows.len() - converted - cancelled;
        let mut text = format!("{converted} of {} converted", progress.rows.len());
        if failed > 0 {
            text.push_str(&format!(" · {failed} failed"));
        }
        if cancelled > 0 {
            text.push_str(&format!(" · {cancelled} cancelled"));
        }
        format!("{text} · {}:{:02}", seconds / 60, seconds % 60)
    } else {
        format!(
            "{finished} of {} · {} · {}:{:02}",
            progress.rows.len(),
            progress.format,
            seconds / 60,
            seconds % 60
        )
    };
    ui.add(egui::ProgressBar::new(fraction).text(text));
    if !progress.done {
        // Keep the clock moving between worker events.
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(500));
    }
    let destination = progress.destination.clone();
    let row_height = ui.spacing().interact_size.y;
    let height = (ui.available_height() - 40.0).max(120.0);
    egui::ScrollArea::both()
        .max_height(height)
        .auto_shrink([false, true])
        .show_rows(ui, row_height, progress.rows.len(), |ui, range| {
            egui::Grid::new("convert progress")
                .num_columns(2)
                .striped(true)
                .show(ui, |ui| {
                    for row in &progress.rows[range] {
                        ui.label(shown_target(
                            &row.source,
                            &row.target,
                            destination.as_deref(),
                        ))
                        .on_hover_text(row.source.display().to_string());
                        match &row.state {
                            RowState::Waiting => {
                                ui.weak(if progress.done {
                                    "not started"
                                } else {
                                    "waiting"
                                });
                            }
                            RowState::Running(fraction) => {
                                ui.add(
                                    egui::ProgressBar::new(*fraction)
                                        .desired_width(160.0)
                                        .show_percentage(),
                                );
                            }
                            RowState::Done => {
                                ui.label("✓ done");
                            }
                            RowState::Failed(error) if error == convert::CANCELLED => {
                                ui.weak("cancelled");
                            }
                            RowState::Failed(error) => {
                                ui.colored_label(ui.visuals().error_fg_color, error);
                            }
                        }
                        ui.end_row();
                    }
                });
        });
    ui.separator();
    ui.horizontal(|ui| {
        if progress.done {
            if ui.button("Close").clicked() {
                *close = true;
            }
            let folder = destination.clone().or_else(|| {
                progress
                    .rows
                    .iter()
                    .find(|row| matches!(row.state, RowState::Done))
                    .and_then(|row| row.target.parent().map(Path::to_path_buf))
            });
            if let Some(folder) = folder
                && ui.button("Open folder").clicked()
            {
                *reveal = Some(folder);
            }
        } else if progress.run.cancelled() {
            ui.add_enabled(false, egui::Button::new("Cancelling…"));
        } else if ui.button("Cancel").clicked() {
            progress.run.cancel();
        }
    });
}
