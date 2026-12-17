use crate::rename::{self, Item, Journal, Options, PRESETS, Report, Status};
use crate::*;
use std::path::Path;

/// Rename/move dialog: pattern, destination, live preview, then the run.
pub(crate) struct RenameDialog {
    tracks: Vec<(PathBuf, Option<library::TrackInfo>)>,
    pattern: String,
    destination: Option<PathBuf>,
    sidecars: bool,
    remove_empty: bool,
    preview: Option<Result<Vec<Item>, String>>,
    /// Inputs of the preview on screen or being computed.
    preview_for: Option<Inputs>,
    preview_rx: Option<mpsc::Receiver<(Inputs, Preview)>>,
}

/// Pattern and destination a preview was computed for.
type Inputs = (String, Option<PathBuf>);
type Preview = Result<Vec<Item>, String>;

pub(crate) enum RenameJob {
    Run(mpsc::Receiver<Report>),
    Undo(mpsc::Receiver<Report>),
}

fn files(count: usize) -> String {
    if count == 1 {
        "1 file".to_owned()
    } else {
        format!("{count} files")
    }
}

/// The new path as the preview shows it: relative to the destination, or to
/// the file's current folder, so the part that changes stays visible.
fn shown_target(item: &Item, destination: Option<&Path>) -> String {
    let base = destination.or_else(|| item.old.parent());
    base.and_then(|base| item.new.strip_prefix(base).ok())
        .unwrap_or(&item.new)
        .display()
        .to_string()
}

fn journal_path(library_path: &Path) -> PathBuf {
    library_path.with_file_name("last-rename.json")
}

/// The last rename, kept on disk so it can be undone after a restart.
pub(crate) fn load_journal(library_path: &Path) -> Option<Journal> {
    let bytes = std::fs::read(journal_path(library_path)).ok()?;
    serde_json::from_slice::<Journal>(&bytes)
        .ok()
        .filter(|journal| !journal.moved.is_empty())
}

impl Player {
    pub(crate) fn open_rename_dialog(&mut self, list: usize, indices: &[usize]) {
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
        self.rename_dialog = Some(RenameDialog {
            tracks,
            pattern: rename::DEFAULT_PATTERN.to_owned(),
            destination: None,
            sidecars: true,
            remove_empty: false,
            preview: None,
            preview_for: None,
            preview_rx: None,
        });
    }

    pub(crate) fn rename_dialog(&mut self, ctx: &egui::Context) {
        let running = self.rename_job.is_some();
        let Some(dialog) = &mut self.rename_dialog else {
            return;
        };
        // Recompute the preview off the UI thread: it checks the disk.
        let inputs = (dialog.pattern.clone(), dialog.destination.clone());
        if let Some(rx) = &dialog.preview_rx
            && let Ok((computed_for, result)) = rx.try_recv()
        {
            dialog.preview_rx = None;
            if Some(&computed_for) == dialog.preview_for.as_ref() {
                dialog.preview = Some(result);
            }
        }
        if dialog.preview_for.as_ref() != Some(&inputs) && dialog.preview_rx.is_none() {
            let (tx, rx) = mpsc::channel();
            let tracks = dialog.tracks.clone();
            let options = Options {
                pattern: inputs.0.clone(),
                destination: inputs.1.clone(),
            };
            let key = inputs.clone();
            let repaint = ctx.clone();
            std::thread::spawn(move || {
                let result = rename::plan(&options, &tracks, &|path| path.exists());
                let _ = tx.send((key, result));
                repaint.request_repaint();
            });
            dialog.preview_for = Some(inputs);
            dialog.preview_rx = Some(rx);
        }
        let mut open = true;
        let mut start = None;
        let mut close = false;
        egui::Window::new("Rename and move files")
            .open(&mut open)
            .collapsible(false)
            .default_width(720.0)
            .default_height(480.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Pattern");
                    ui.add(
                        egui::TextEdit::singleline(&mut dialog.pattern)
                            .desired_width(ui.available_width() - 90.0)
                            .font(egui::TextStyle::Monospace),
                    )
                    .on_hover_text(
                        "Title-format fields like %album artist%, %album%, %date%, \
                         %tracknumber% and %title%. A backslash starts a new folder; \
                         [ ] leaves out a part when its field is empty.",
                    );
                    ui.menu_button("Presets", |ui| {
                        for (name, pattern) in PRESETS {
                            if ui.button(*name).clicked() {
                                dialog.pattern = (*pattern).to_owned();
                                ui.close();
                            }
                        }
                    });
                });
                ui.horizontal(|ui| {
                    ui.label("Destination");
                    if ui
                        .radio(dialog.destination.is_none(), "Each file's current folder")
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
                            .set_title("Destination folder")
                            .pick_folder()
                    {
                        dialog.destination = Some(folder);
                    }
                });
                ui.horizontal(|ui| {
                    ui.checkbox(&mut dialog.sidecars, "Move .lrc and .txt lyrics along");
                    ui.checkbox(&mut dialog.remove_empty, "Remove folders left empty");
                });
                ui.separator();
                let Some(preview) = &dialog.preview else {
                    ui.spinner();
                    return;
                };
                let items = match preview {
                    Ok(items) => items,
                    Err(error) => {
                        ui.colored_label(ui.visuals().error_fg_color, error);
                        return;
                    }
                };
                let count = |wanted: fn(&Status) -> bool| {
                    items.iter().filter(|item| wanted(&item.status)).count()
                };
                let moving = count(|status| *status == Status::Move);
                let conflicts = count(|status| matches!(status, Status::Conflict(_)));
                let unchanged = count(|status| *status == Status::Unchanged);
                let skipped = count(|status| matches!(status, Status::Skipped(_)));
                ui.horizontal_wrapped(|ui| {
                    ui.strong(format!("{moving} to rename"));
                    if unchanged > 0 {
                        ui.weak(format!("· {unchanged} already named so"));
                    }
                    if conflicts > 0 {
                        ui.colored_label(
                            ui.visuals().warn_fg_color,
                            format!("· {conflicts} left alone because of a name conflict"),
                        );
                    }
                    if skipped > 0 {
                        ui.weak(format!("· {skipped} skipped"));
                    }
                });
                let destination = dialog.destination.as_deref();
                let row_height = ui.spacing().interact_size.y;
                let height = (ui.available_height() - 40.0).max(120.0);
                egui::ScrollArea::both()
                    .max_height(height)
                    .auto_shrink([false, true])
                    .show_rows(ui, row_height, items.len(), |ui, range| {
                        egui::Grid::new("rename preview")
                            .num_columns(3)
                            .striped(true)
                            .show(ui, |ui| {
                                for item in &items[range] {
                                    let name = item
                                        .old
                                        .file_name()
                                        .map(|name| name.to_string_lossy().into_owned())
                                        .unwrap_or_default();
                                    ui.label(name).on_hover_text(item.old.display().to_string());
                                    ui.label("→");
                                    match &item.status {
                                        Status::Move => {
                                            ui.label(shown_target(item, destination))
                                                .on_hover_text(item.new.display().to_string());
                                        }
                                        Status::Unchanged => {
                                            ui.weak("unchanged");
                                        }
                                        Status::Conflict(reason) => {
                                            ui.colored_label(
                                                ui.visuals().warn_fg_color,
                                                shown_target(item, destination),
                                            )
                                            .on_hover_text(format!(
                                                "{reason}
{}",
                                                item.new.display()
                                            ));
                                        }
                                        Status::Skipped(reason) => {
                                            ui.weak(reason);
                                        }
                                    }
                                    ui.end_row();
                                }
                            });
                    });
                ui.separator();
                ui.horizontal(|ui| {
                    let label = if running {
                        "Renaming…".to_owned()
                    } else {
                        format!("Rename {}", files(moving))
                    };
                    if ui
                        .add_enabled(moving > 0 && !running, egui::Button::new(label))
                        .on_hover_text("You can undo this under Tools → Undo last rename.")
                        .clicked()
                    {
                        start = Some(
                            items
                                .iter()
                                .filter(|item| item.status == Status::Move)
                                .map(|item| (item.old.clone(), item.new.clone()))
                                .collect::<Vec<_>>(),
                        );
                    }
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                });
            });
        if let Some(moves) = start {
            let (sidecars, remove_empty) = (dialog.sidecars, dialog.remove_empty);
            self.start_rename(moves, sidecars, remove_empty, ctx);
            close = true;
        }
        if !open || close {
            self.rename_dialog = None;
        }
    }

    fn start_rename(
        &mut self,
        moves: Vec<(PathBuf, PathBuf)>,
        sidecars: bool,
        remove_empty: bool,
        ctx: &egui::Context,
    ) {
        let (tx, rx) = mpsc::channel();
        let repaint = ctx.clone();
        let journal = journal_path(&self.library_path);
        std::thread::spawn(move || {
            let report = rename::execute(&moves, sidecars, remove_empty);
            if !report.journal.moved.is_empty()
                && let Ok(bytes) = serde_json::to_vec(&report.journal)
            {
                let _ = std::fs::write(&journal, bytes);
            }
            let _ = tx.send(report);
            repaint.request_repaint();
        });
        self.rename_job = Some(RenameJob::Run(rx));
        self.status = "Renaming files…".into();
    }

    pub(crate) fn undo_last_rename(&mut self, ctx: &egui::Context) {
        if self.rename_job.is_some() {
            return;
        }
        let Some(journal) = self.last_rename.take() else {
            self.show_notice("There is no rename to undo.");
            return;
        };
        let (tx, rx) = mpsc::channel();
        let repaint = ctx.clone();
        let path = journal_path(&self.library_path);
        std::thread::spawn(move || {
            let report = rename::undo(&journal);
            if report.failed.is_empty() {
                let _ = std::fs::remove_file(&path);
            }
            let _ = tx.send(report);
            repaint.request_repaint();
        });
        self.rename_job = Some(RenameJob::Undo(rx));
        self.status = "Moving files back…".into();
    }

    pub(crate) fn finish_rename_job(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.rename_job else {
            return;
        };
        let (rx, undo) = match job {
            RenameJob::Run(rx) => (rx, false),
            RenameJob::Undo(rx) => (rx, true),
        };
        let report = match rx.try_recv() {
            Ok(report) => report,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.rename_job = None;
                return;
            }
        };
        self.rename_job = None;
        let moves: Vec<(PathBuf, PathBuf)> = report
            .journal
            .moved
            .iter()
            .map(|moved| (moved.old.clone(), moved.new.clone()))
            .collect();
        self.apply_moves(&moves, ctx);
        let done = moves.len();
        let mut message = if undo {
            format!("Moved {} back.", files(done))
        } else {
            format!(
                "Renamed {}. Tools → Undo last rename moves them back.",
                files(done)
            )
        };
        if let Some((path, error)) = report.failed.first() {
            message.push_str(&format!(
                " {} could not be moved, for example {}: {error}",
                report.failed.len(),
                path.display()
            ));
        }
        if !undo && done > 0 {
            self.last_rename = Some(report.journal);
        } else if undo && !report.failed.is_empty() {
            // Keep what could not be moved back, so the user can try again.
            let undone: HashSet<String> = moves
                .iter()
                .map(|(_, old)| library::path_key(old))
                .collect();
            let mut journal = load_journal(&self.library_path).unwrap_or_default();
            journal
                .moved
                .retain(|moved| !undone.contains(&library::path_key(&moved.old)));
            self.last_rename = Some(journal).filter(|journal| !journal.moved.is_empty());
        }
        self.show_notice(message);
    }

    /// Points playlists, statistics and cover links at the new paths.
    fn apply_moves(&mut self, moves: &[(PathBuf, PathBuf)], ctx: &egui::Context) {
        if moves.is_empty() {
            return;
        }
        let by_key: HashMap<String, &PathBuf> = moves
            .iter()
            .map(|(old, new)| (library::path_key(old), new))
            .collect();
        let mut lists = HashSet::new();
        for (list, playlist) in self.library.playlists.iter_mut().enumerate() {
            for track in &mut playlist.tracks {
                if let Some(new) = by_key.get(&library::path_key(track)) {
                    *track = (*new).clone();
                    lists.insert(list);
                }
            }
        }
        for list in lists {
            self.views.remove(&list);
            self.indexing.remove(&list);
            self.request_index(list, ctx);
        }
        let mut listening = false;
        for (old, new) in moves {
            listening |= std::sync::Arc::make_mut(&mut self.listening).rename_song(old, new);
            if let Some(url) = self.library.artwork_urls.remove(old) {
                self.library.artwork_urls.insert(new.clone(), url);
            }
        }
        self.library.rebuild_locations();
        self.library_generation += 1;
        self.invalidate_search();
        self.thumbs.invalidate_all();
        self.playlist_art.clear();
        self.save();
        self.sync_cache_paths();
        if listening {
            self.listening_ranks = None;
            self.save_listening();
        }
    }
}
