//! Rip audio CDs: read the tracks, name them through MusicBrainz, check
//! them with AccurateRip and save them with the converter's presets.

use crate::cd::{self, Toc};
use crate::convert::{self, PRESETS};
use crate::musicbrainz::{self, Release};
use crate::*;
use lofty::tag::ItemKey;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

#[derive(Clone)]
enum State {
    Waiting,
    Reading(f32),
    Read,
    Encoding,
    Done(String),
    Failed(String),
}

struct Row {
    number: u8,
    selected: bool,
    title: String,
    artist: String,
    length: Duration,
    recording: String,
    track_id: String,
    state: State,
}

enum Event {
    Row(usize, State),
    Status(String),
    Finished(String),
}

struct Running {
    rx: mpsc::Receiver<Event>,
    cancel: Arc<AtomicBool>,
    status: String,
    finished: Option<String>,
}

type Scan = (Vec<char>, Option<(char, Result<Toc, String>)>);

/// (title, result) per row, the album, and the final message.
#[cfg(test)]
pub type TestView = (Vec<(String, Option<String>)>, String, Option<String>);

pub(crate) struct RipDialog {
    drives: Vec<char>,
    drive: Option<char>,
    scan_rx: Option<mpsc::Receiver<Scan>>,
    toc: Option<Result<Toc, String>>,
    releases: Option<Result<Vec<Release>, String>>,
    releases_rx: Option<mpsc::Receiver<Result<Vec<Release>, String>>>,
    chosen: Option<usize>,
    album: String,
    album_artist: String,
    date: String,
    genre: String,
    /// Disc number and disc count.
    disc: (u32, u32),
    /// MusicBrainz release and release group of the chosen release.
    release_ids: Option<(String, Option<String>)>,
    rows: Vec<Row>,
    preset: String,
    pattern: String,
    destination: Option<PathBuf>,
    offset: i32,
    run: Option<Running>,
}

/// One track to rip and what it is called.
struct Job {
    row: usize,
    number: u8,
    info: library::TrackInfo,
    fields: Vec<(ItemKey, String)>,
}

fn music_folder() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join("Music"))
}

fn release_label(release: &Release) -> String {
    let mut parts = vec![format!(
        "{} — {}",
        release.title,
        musicbrainz::credit_text(&release.artist_credit)
    )];
    if let Some(date) = release.date.as_deref().filter(|date| !date.is_empty()) {
        parts.push(date.to_owned());
    }
    if release.media.len() > 1 {
        parts.push(format!("{} discs", release.media.len()));
    }
    parts.join(" · ")
}

impl RipDialog {
    /// Titles and results of the rows, the album name and the final
    /// message, for the headless UI tests.
    #[cfg(test)]
    pub fn test_view(&self) -> TestView {
        let rows = self
            .rows
            .iter()
            .map(|row| {
                let result = match &row.state {
                    State::Done(text) | State::Failed(text) => Some(text.clone()),
                    _ => None,
                };
                (row.title.clone(), result)
            })
            .collect();
        let finished = self.run.as_ref().and_then(|run| run.finished.clone());
        (rows, self.album.clone(), finished)
    }

    fn scan(&mut self, ctx: &egui::Context) {
        let (tx, rx) = mpsc::channel();
        let wanted = self.drive;
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let drives = cd::drives();
            let drive = wanted
                .filter(|letter| drives.contains(letter))
                .or_else(|| drives.first().copied());
            let toc = drive.map(|letter| {
                (
                    letter,
                    cd::Drive::open(letter).and_then(|drive| drive.toc()),
                )
            });
            let _ = tx.send((drives, toc));
            repaint.request_repaint();
        });
        self.scan_rx = Some(rx);
        self.toc = None;
        self.releases = None;
        self.releases_rx = None;
        self.chosen = None;
    }

    fn take_toc(&mut self, toc: &Toc, ctx: &egui::Context) {
        self.rows = toc
            .audio()
            .filter_map(|track| {
                let (start, end) = toc.range(track.number)?;
                Some(Row {
                    number: track.number,
                    selected: true,
                    title: format!("Track {:02}", track.number),
                    artist: String::new(),
                    length: Duration::from_secs_f64(f64::from(end - start) / 75.0),
                    recording: String::new(),
                    track_id: String::new(),
                    state: State::Waiting,
                })
            })
            .collect();
        self.album.clear();
        self.album_artist.clear();
        self.date.clear();
        self.genre.clear();
        self.disc = (1, 1);
        self.release_ids = None;
        let (tx, rx) = mpsc::channel();
        let (id, text) = (toc.musicbrainz_id(), toc.musicbrainz_toc());
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(musicbrainz::by_disc(&id, &text));
            repaint.request_repaint();
        });
        self.releases_rx = Some(rx);
    }

    /// Fills the names from a MusicBrainz release.
    fn apply(&mut self, index: usize) {
        let Some(Ok(releases)) = &self.releases else {
            return;
        };
        let Some(release) = releases.get(index) else {
            return;
        };
        let Some(Ok(toc)) = &self.toc else { return };
        let id = toc.musicbrainz_id();
        let medium = release
            .media
            .iter()
            .find(|medium| medium.discs.iter().any(|disc| disc.id == id))
            .or_else(|| {
                release
                    .media
                    .iter()
                    .find(|medium| medium.tracks.len() == self.rows.len())
            })
            .or_else(|| release.media.first());
        self.chosen = Some(index);
        self.album.clone_from(&release.title);
        self.album_artist = musicbrainz::credit_text(&release.artist_credit);
        self.date = release.date.clone().unwrap_or_default();
        let mut genres: Vec<_> = release.genres.iter().collect();
        genres.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
        self.genre = genres
            .iter()
            .take(3)
            .map(|genre| genre.name.clone())
            .collect::<Vec<_>>()
            .join(tagging::SEPARATOR);
        self.disc = (
            medium.map_or(1, |medium| medium.position),
            release.media.len().max(1) as u32,
        );
        self.release_ids = Some((
            release.id.clone(),
            release.release_group.as_ref().map(|group| group.id.clone()),
        ));
        for (row, track) in self
            .rows
            .iter_mut()
            .zip(medium.map(|medium| medium.tracks.as_slice()).unwrap_or(&[]))
        {
            row.title.clone_from(&track.title);
            row.artist = if track.artist_credit.is_empty() {
                self.album_artist.clone()
            } else {
                musicbrainz::credit_text(&track.artist_credit)
            };
            row.recording.clone_from(&track.recording.id);
            row.track_id.clone_from(&track.id);
        }
    }

    fn jobs(&self) -> Vec<Job> {
        let year = self.date.get(..4).and_then(|year| year.parse().ok());
        let total = self.rows.len().to_string();
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.selected)
            .map(|(index, row)| {
                let artist = if row.artist.trim().is_empty() {
                    self.album_artist.trim().to_owned()
                } else {
                    row.artist.trim().to_owned()
                };
                let info = library::TrackInfo {
                    title: row.title.trim().to_owned(),
                    artist,
                    album: self.album.trim().to_owned(),
                    album_artist: self.album_artist.trim().to_owned(),
                    genre: self.genre.trim().to_owned(),
                    year,
                    disc: Some(self.disc.0),
                    number: Some(u32::from(row.number)),
                    duration: Some(row.length),
                    ..Default::default()
                };
                let mut fields = vec![
                    (ItemKey::TrackTotal, total.clone()),
                    (ItemKey::DiscNumber, self.disc.0.to_string()),
                    (ItemKey::DiscTotal, self.disc.1.to_string()),
                    (ItemKey::RecordingDate, self.date.trim().to_owned()),
                ];
                if let Some((release, group)) = &self.release_ids {
                    fields.push((ItemKey::MusicBrainzReleaseId, release.clone()));
                    fields.push((ItemKey::MusicBrainzRecordingId, row.recording.clone()));
                    fields.push((ItemKey::MusicBrainzTrackId, row.track_id.clone()));
                    if let Some(group) = group {
                        fields.push((ItemKey::MusicBrainzReleaseGroupId, group.clone()));
                    }
                }
                fields.retain(|(_, value)| !value.is_empty());
                Job {
                    row: index,
                    number: row.number,
                    info,
                    fields,
                }
            })
            .collect()
    }
}

impl Player {
    pub(crate) fn open_rip_dialog(&mut self, ctx: &egui::Context) {
        if self.rip.is_some() {
            return;
        }
        let settings = &self.library.converter;
        let mut dialog = RipDialog {
            drives: Vec::new(),
            drive: None,
            scan_rx: None,
            toc: None,
            releases: None,
            releases_rx: None,
            chosen: None,
            album: String::new(),
            album_artist: String::new(),
            date: String::new(),
            genre: String::new(),
            disc: (1, 1),
            release_ids: None,
            rows: Vec::new(),
            preset: convert::preset(&settings.preset).id.to_owned(),
            pattern: settings.pattern.clone(),
            destination: settings.destination.clone().or_else(music_folder),
            offset: self.library.rip_offset,
            run: None,
        };
        dialog.scan(ctx);
        self.rip = Some(dialog);
    }

    pub(crate) fn rip_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.rip else {
            return;
        };
        if let Some(rx) = &dialog.scan_rx
            && let Ok((drives, scanned)) = rx.try_recv()
        {
            dialog.scan_rx = None;
            dialog.drives = drives;
            if let Some((letter, toc)) = scanned {
                dialog.drive = Some(letter);
                if let Ok(toc) = &toc {
                    dialog.take_toc(toc, ctx);
                }
                dialog.toc = Some(toc);
            }
        }
        if let Some(rx) = &dialog.releases_rx
            && let Ok(result) = rx.try_recv()
        {
            dialog.releases_rx = None;
            let found = matches!(&result, Ok(releases) if !releases.is_empty());
            dialog.releases = Some(result);
            if found {
                dialog.apply(0);
            }
        }
        if let Some(run) = &mut dialog.run {
            for event in run.rx.try_iter() {
                match event {
                    Event::Row(index, state) => {
                        if let Some(row) = dialog.rows.get_mut(index) {
                            row.state = state;
                        }
                    }
                    Event::Status(text) => run.status = text,
                    Event::Finished(text) => run.finished = Some(text),
                }
            }
        }
        let running = dialog
            .run
            .as_ref()
            .is_some_and(|run| run.finished.is_none());
        let mut open = true;
        let mut start = false;
        let mut offset_changed = false;
        egui::Window::new("Rip audio CD")
            .open(&mut open)
            .collapsible(false)
            .default_width(760.0)
            .default_height(560.0)
            .show(ctx, |ui| {
                ui.add_enabled_ui(!running, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Drive");
                        let mut chosen = dialog.drive;
                        egui::ComboBox::from_id_salt("rip drive")
                            .selected_text(
                                chosen.map_or("–".to_owned(), |letter| format!("{letter}:")),
                            )
                            .show_ui(ui, |ui| {
                                for &letter in &dialog.drives {
                                    ui.selectable_value(
                                        &mut chosen,
                                        Some(letter),
                                        format!("{letter}:"),
                                    );
                                }
                            });
                        let changed = chosen != dialog.drive;
                        dialog.drive = chosen;
                        if (ui
                            .add_enabled(dialog.scan_rx.is_none(), egui::Button::new("Read disc"))
                            .clicked()
                            || changed)
                            && dialog.scan_rx.is_none()
                        {
                            dialog.scan(ctx);
                        }
                        if dialog.scan_rx.is_some() {
                            ui.spinner();
                            ui.weak("Reading the table of contents…");
                        }
                    });
                });
                if dialog.scan_rx.is_none() && dialog.drives.is_empty() {
                    ui.weak("No CD or DVD drive found.");
                    return;
                }
                match &dialog.toc {
                    None => return,
                    Some(Err(error)) => {
                        ui.colored_label(ui.visuals().error_fg_color, error);
                        return;
                    }
                    Some(Ok(_)) => {}
                }
                ui.add_enabled_ui(!running, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("MusicBrainz");
                        let mut choose = None;
                        match &dialog.releases {
                            None => {
                                ui.spinner();
                                ui.weak("Looking up the disc…");
                            }
                            Some(Err(error)) => {
                                ui.colored_label(ui.visuals().error_fg_color, error);
                            }
                            Some(Ok(releases)) if releases.is_empty() => {
                                ui.weak(
                                    "This disc is not in MusicBrainz; enter the names yourself.",
                                );
                            }
                            Some(Ok(releases)) => {
                                let shown = dialog
                                    .chosen
                                    .and_then(|index| releases.get(index))
                                    .map_or_else(|| "Choose a release".to_owned(), release_label);
                                egui::ComboBox::from_id_salt("rip release")
                                    .width(480.0)
                                    .selected_text(shown)
                                    .show_ui(ui, |ui| {
                                        for (index, release) in releases.iter().enumerate() {
                                            if ui
                                                .selectable_label(
                                                    dialog.chosen == Some(index),
                                                    release_label(release),
                                                )
                                                .clicked()
                                            {
                                                choose = Some(index);
                                            }
                                        }
                                    });
                            }
                        }
                        if let Some(index) = choose {
                            dialog.apply(index);
                        }
                    });
                    egui::Grid::new("rip album").num_columns(4).show(ui, |ui| {
                        ui.label("Album artist");
                        ui.add(
                            egui::TextEdit::singleline(&mut dialog.album_artist)
                                .desired_width(250.0),
                        );
                        ui.label("Album");
                        ui.add(egui::TextEdit::singleline(&mut dialog.album).desired_width(250.0));
                        ui.end_row();
                        ui.label("Date");
                        ui.add(egui::TextEdit::singleline(&mut dialog.date).desired_width(250.0));
                        ui.label("Genre");
                        ui.add(egui::TextEdit::singleline(&mut dialog.genre).desired_width(250.0));
                        ui.end_row();
                    });
                });
                ui.separator();
                let height = (ui.available_height() - 110.0).max(140.0);
                egui::ScrollArea::vertical()
                    .id_salt("rip tracks")
                    .max_height(height)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        egui::Grid::new("rip grid")
                            .num_columns(6)
                            .striped(true)
                            .show(ui, |ui| {
                                ui.label("");
                                ui.strong("#");
                                ui.strong("Title");
                                ui.strong("Artist");
                                ui.strong("Length");
                                ui.strong("Status");
                                ui.end_row();
                                for row in &mut dialog.rows {
                                    ui.add_enabled(
                                        !running,
                                        egui::Checkbox::without_text(&mut row.selected),
                                    );
                                    ui.label(format!("{:02}", row.number));
                                    ui.add_enabled(
                                        !running,
                                        egui::TextEdit::singleline(&mut row.title)
                                            .desired_width(230.0),
                                    );
                                    ui.add_enabled(
                                        !running,
                                        egui::TextEdit::singleline(&mut row.artist)
                                            .hint_text(dialog.album_artist.as_str())
                                            .desired_width(170.0),
                                    );
                                    let seconds = row.length.as_secs();
                                    ui.label(format!("{}:{:02}", seconds / 60, seconds % 60));
                                    match &row.state {
                                        State::Waiting => {
                                            ui.weak("");
                                        }
                                        State::Reading(fraction) => {
                                            ui.add(
                                                egui::ProgressBar::new(*fraction)
                                                    .desired_width(150.0)
                                                    .text("Reading"),
                                            );
                                        }
                                        State::Read => {
                                            ui.weak("Read");
                                        }
                                        State::Encoding => {
                                            ui.weak("Saving…");
                                        }
                                        State::Done(text) => {
                                            ui.label(text);
                                        }
                                        State::Failed(error) => {
                                            ui.colored_label(ui.visuals().error_fg_color, error);
                                        }
                                    }
                                    ui.end_row();
                                }
                            });
                    });
                ui.separator();
                ui.add_enabled_ui(!running, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Format");
                        egui::ComboBox::from_id_salt("rip format")
                            .selected_text(convert::preset(&dialog.preset).label)
                            .show_ui(ui, |ui| {
                                for preset in PRESETS {
                                    ui.selectable_value(
                                        &mut dialog.preset,
                                        preset.id.to_owned(),
                                        preset.label,
                                    );
                                }
                            });
                        ui.label("Read offset");
                        offset_changed |= ui
                            .add(
                                egui::DragValue::new(&mut dialog.offset)
                                    .range(-3000..=3000)
                                    .suffix(" samples"),
                            )
                            .on_hover_text(
                                "Your drive's read offset correction, as listed in the \
                                 AccurateRip drive database (for example +6). Needed for \
                                 AccurateRip to recognise the rip.",
                            )
                            .changed();
                    });
                    ui.horizontal(|ui| {
                        ui.label("Folder");
                        match &dialog.destination {
                            Some(folder) => ui.monospace(folder.display().to_string()),
                            None => ui.weak("choose a folder"),
                        };
                        if ui.button("Choose…").clicked() {
                            let mut picker = rfd::FileDialog::new();
                            if let Some(folder) = &dialog.destination {
                                picker = picker.set_directory(folder);
                            }
                            if let Some(folder) = picker.pick_folder() {
                                dialog.destination = Some(folder);
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("File names");
                        ui.add(
                            egui::TextEdit::singleline(&mut dialog.pattern)
                                .hint_text(rename::DEFAULT_PATTERN)
                                .desired_width(420.0),
                        )
                        .on_hover_text("Title formatting, the same as for the converter.");
                    });
                });
                ui.horizontal(|ui| {
                    if running {
                        if ui.button("Cancel").clicked()
                            && let Some(run) = &dialog.run
                        {
                            run.cancel.store(true, Ordering::Relaxed);
                        }
                        ui.spinner();
                    } else {
                        let selected = dialog.rows.iter().filter(|row| row.selected).count();
                        start = ui
                            .add_enabled(
                                selected > 0 && dialog.destination.is_some(),
                                egui::Button::new(format!(
                                    "Rip {selected} {}",
                                    if selected == 1 { "track" } else { "tracks" }
                                )),
                            )
                            .clicked();
                    }
                    if let Some(run) = &dialog.run {
                        match &run.finished {
                            Some(text) => ui.strong(text),
                            None => ui.weak(&run.status),
                        };
                    }
                });
            });
        if offset_changed {
            self.library.rip_offset = dialog.offset;
            self.save();
        }
        let Some(dialog) = &mut self.rip else { return };
        if start
            && let (Some(letter), Some(Ok(toc)), Some(destination)) =
                (dialog.drive, &dialog.toc, dialog.destination.clone())
        {
            let jobs = dialog.jobs();
            for row in &mut dialog.rows {
                row.state = State::Waiting;
            }
            let settings = &mut self.library.converter;
            settings.preset = dialog.preset.clone();
            settings.pattern = dialog.pattern.clone();
            settings.destination = Some(destination.clone());
            let (tx, rx) = mpsc::channel();
            let cancel = Arc::new(AtomicBool::new(false));
            let task = Task {
                letter,
                toc: toc.clone(),
                offset: dialog.offset,
                jobs,
                settings: settings.clone(),
                destination,
                cancel: cancel.clone(),
                tx,
                repaint: ctx.clone(),
            };
            std::thread::spawn(move || task.run());
            dialog.run = Some(Running {
                rx,
                cancel,
                status: "Reading the disc…".into(),
                finished: None,
            });
            self.save();
        }
        if !open {
            if let Some(run) = self.rip.as_ref().and_then(|dialog| dialog.run.as_ref()) {
                run.cancel.store(true, Ordering::Relaxed);
            }
            self.rip = None;
        }
    }
}

/// Everything the rip worker needs.
struct Task {
    letter: char,
    toc: Toc,
    offset: i32,
    jobs: Vec<Job>,
    settings: convert::Settings,
    destination: PathBuf,
    cancel: Arc<AtomicBool>,
    tx: mpsc::Sender<Event>,
    repaint: egui::Context,
}

impl Task {
    fn send(&self, event: Event) {
        let _ = self.tx.send(event);
        self.repaint.request_repaint();
    }

    fn run(self) {
        let temp = std::env::temp_dir()
            .join("rust-player-rip")
            .join(std::process::id().to_string());
        let result = self.rip(&temp);
        let _ = std::fs::remove_dir_all(&temp);
        let text = match result {
            Ok(text) => text,
            Err(error) => error,
        };
        self.send(Event::Finished(text));
    }

    fn rip(&self, temp: &Path) -> Result<String, String> {
        let preset = convert::preset(&self.settings.preset);
        let tools = convert::Tools::locate(&self.settings);
        let encoder = convert::encoder(preset, &tools)?;
        std::fs::create_dir_all(temp)
            .map_err(|error| format!("Cannot create a temporary folder: {error}"))?;
        let mut drive = cd::Drive::open(self.letter)?;
        let audio: Vec<u8> = self.toc.audio().map(|track| track.number).collect();
        // (job, temporary WAV, checksums)
        let mut ripped = Vec::new();
        for (index, job) in self.jobs.iter().enumerate() {
            if self.cancel.load(Ordering::Relaxed) {
                break;
            }
            self.send(Event::Row(job.row, State::Reading(0.0)));
            let path = temp.join(format!("{:02}.wav", job.number));
            let result = (|| {
                let (start, end) = self.toc.range(job.number).ok_or("Not an audio track")?;
                let file = std::fs::File::create(&path)
                    .map_err(|error| format!("Cannot write the temporary file: {error}"))?;
                let mut out = BufWriter::with_capacity(1 << 20, file);
                out.write_all(&cd::wav_header((end - start) * cd::SAMPLES_PER_SECTOR))
                    .map_err(|error| error.to_string())?;
                let mut last = Instant::now();
                let ripped = cd::rip_track(
                    &mut drive,
                    &self.toc,
                    job.number,
                    self.offset,
                    audio.first() == Some(&job.number),
                    audio.last() == Some(&job.number),
                    &mut out,
                    &self.cancel,
                    |fraction| {
                        if last.elapsed() >= Duration::from_millis(200) {
                            last = Instant::now();
                            self.send(Event::Row(job.row, State::Reading(fraction)));
                        }
                    },
                )?;
                out.flush().map_err(|error| error.to_string())?;
                Ok::<_, String>(ripped)
            })();
            match result {
                Ok(done) => {
                    self.send(Event::Row(job.row, State::Read));
                    ripped.push((index, path, done.crc));
                }
                Err(error) => self.send(Event::Row(job.row, State::Failed(error))),
            }
        }
        drop(drive);
        if self.cancel.load(Ordering::Relaxed) {
            return Err(convert::CANCELLED.into());
        }
        self.send(Event::Status("Checking with AccurateRip…".into()));
        let pressings = cd::accuraterip(&self.toc).map(|answer| {
            answer
                .map(|bytes| cd::parse_accuraterip(&bytes))
                .unwrap_or_default()
        });
        let verdicts: Vec<String> = ripped
            .iter()
            .map(|(index, _, crc)| {
                let position = audio
                    .iter()
                    .position(|number| *number == self.jobs[*index].number)
                    .unwrap_or(0);
                match &pressings {
                    Ok(pressings) => cd::verify(pressings, position, crc).label(),
                    Err(_) => "AccurateRip unavailable".into(),
                }
            })
            .collect();
        let accurate = ripped
            .iter()
            .zip(&verdicts)
            .filter(|(_, verdict)| verdict.starts_with("Accurate"))
            .count();
        self.send(Event::Status(format!("Saving as {}…", preset.label)));
        let tracks: Vec<(PathBuf, Option<library::TrackInfo>)> = ripped
            .iter()
            .map(|(index, path, _)| (path.clone(), Some(self.jobs[*index].info.clone())))
            .collect();
        let plan = convert::plan(
            &self.settings.pattern,
            Some(&self.destination),
            preset,
            &tracks,
            &|path| path.exists(),
        )?;
        let mut batch_jobs = Vec::new();
        for (slot, job) in plan.iter().enumerate() {
            let row = self.jobs[ripped[slot].0].row;
            match &job.skip {
                Some(reason) => self.send(Event::Row(row, State::Failed(reason.clone()))),
                None => batch_jobs.push((
                    slot,
                    job.source.clone(),
                    job.info.clone(),
                    job.target.clone(),
                )),
            }
        }
        let targets: HashMap<usize, PathBuf> = batch_jobs
            .iter()
            .map(|(slot, _, _, target)| (*slot, target.clone()))
            .collect();
        let repaint = self.repaint.clone();
        let run = convert::start(
            convert::Batch {
                jobs: batch_jobs,
                encoder,
                preset,
                replay_gain: self.settings.replay_gain,
                workers: self.settings.workers(),
            },
            move || repaint.request_repaint(),
        );
        let mut saved = 0;
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                run.cancel();
            }
            match run.events.recv_timeout(Duration::from_millis(200)) {
                Ok(convert::Event::Started(slot)) => {
                    self.send(Event::Row(self.jobs[ripped[slot].0].row, State::Encoding));
                }
                Ok(convert::Event::Progress(..)) => {}
                Ok(convert::Event::Finished(slot, result)) => {
                    let (index, _, _) = &ripped[slot];
                    let job = &self.jobs[*index];
                    let result =
                        result.and_then(|()| tagging::write_fields(&targets[&slot], &job.fields));
                    let state = match result {
                        Ok(()) => {
                            saved += 1;
                            State::Done(verdicts[slot].clone())
                        }
                        Err(error) => State::Failed(error),
                    };
                    self.send(Event::Row(job.row, state));
                }
                Ok(convert::Event::Done) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
        if run.cancelled() {
            return Err(convert::CANCELLED.into());
        }
        let mut text = format!(
            "Saved {saved} of {} tracks in {}.",
            self.jobs.len(),
            self.destination.display()
        );
        match &pressings {
            Ok(pressings) if pressings.is_empty() => {
                text.push_str(" The disc is not in AccurateRip.");
            }
            Ok(_) => text.push_str(&format!(" {accurate} accurate.")),
            Err(error) => text.push_str(&format!(" {error}")),
        }
        Ok(text)
    }
}
