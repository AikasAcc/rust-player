//! Online tag lookup (MusicBrainz, Discogs, identification by sound through
//! AcoustID) and cover actions for selected tracks.

use crate::musicbrainz::{self, Heard, Release, ReleaseHit, Source};
use crate::*;
use std::path::Path;

type Tracks = Vec<(PathBuf, Option<library::TrackInfo>)>;

pub(crate) struct MusicBrainzDialog {
    tracks: Tracks,
    artist: String,
    album: String,
    hits: Option<Result<Vec<ReleaseHit>, String>>,
    hits_rx: Option<mpsc::Receiver<Result<Vec<ReleaseHit>, String>>>,
    chosen: Option<usize>,
    release: Option<Result<Release, String>>,
    release_rx: Option<mpsc::Receiver<Result<Release, String>>>,
    with_genre: bool,
    with_cover: bool,
    source: Source,
    discogs_token: String,
    acoustid_key: String,
    fpcalc: Option<PathBuf>,
    /// Recordings AcoustID heard in the files.
    heard: Heard,
    identify_rx: Option<mpsc::Receiver<Identify>>,
    identified: usize,
    identify_error: Option<String>,
}

enum Identify {
    Progress(usize),
    Done(Result<(Heard, Vec<ReleaseHit>), String>),
}

impl MusicBrainzDialog {
    /// How many releases the search found, once it is done.
    #[cfg(test)]
    pub fn test_hits(&self) -> Option<usize> {
        match &self.hits {
            Some(Ok(hits)) => Some(hits.len()),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn test_release_loaded(&self) -> bool {
        matches!(self.release, Some(Ok(_)))
    }

    fn search(&mut self, ctx: &egui::Context) {
        let (tx, rx) = mpsc::channel();
        let (artist, album) = (self.artist.clone(), self.album.clone());
        let (source, token) = (self.source, self.discogs_token.clone());
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(match source {
                Source::MusicBrainz => musicbrainz::search(&artist, &album),
                Source::Discogs => crate::discogs::search(&artist, &album, &token),
            });
            repaint.request_repaint();
        });
        self.hits = None;
        self.hits_rx = Some(rx);
        self.chosen = None;
        self.release = None;
        self.release_rx = None;
    }

    fn choose(&mut self, index: usize, ctx: &egui::Context) {
        let Some(Ok(hits)) = &self.hits else { return };
        let Some(hit) = hits.get(index) else { return };
        let (tx, rx) = mpsc::channel();
        let id = hit.id.clone();
        let (source, token) = (self.source, self.discogs_token.clone());
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(match source {
                Source::MusicBrainz => musicbrainz::release(&id),
                Source::Discogs => crate::discogs::release(&id, &token),
            });
            repaint.request_repaint();
        });
        self.chosen = Some(index);
        self.release = None;
        self.release_rx = Some(rx);
    }

    /// Fingerprints every file with fpcalc and asks AcoustID which
    /// recordings they are. Stops when the dialog closes.
    fn identify(&mut self, ctx: &egui::Context) {
        let (tx, rx) = mpsc::channel();
        let files: Vec<PathBuf> = self.tracks.iter().map(|(path, _)| path.clone()).collect();
        let key = self.acoustid_key.clone();
        let configured = self.fpcalc.clone();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let result = (|| {
                let fpcalc = crate::acoustid::locate(configured.as_deref()).ok_or(
                    "fpcalc.exe was not found. Get it from acoustid.org/chromaprint and \
                     set it under Settings → Integrations.",
                )?;
                let mut found = Vec::new();
                let mut unreadable = None;
                for (index, path) in files.iter().enumerate() {
                    let print = crate::archive::local(path)
                        .and_then(|local| crate::acoustid::fingerprint(&fpcalc, &local));
                    match print {
                        // A broken service or key fails every file, so stop.
                        Ok(print) => {
                            found.push((path.clone(), crate::acoustid::lookup(&key, &print)?))
                        }
                        Err(error) => {
                            unreadable.get_or_insert(format!("{}: {error}", file_name(path)));
                        }
                    }
                    if tx.send(Identify::Progress(index + 1)).is_err() {
                        return Err(String::new());
                    }
                    repaint.request_repaint();
                }
                let (heard, hits) = crate::acoustid::rank(&found);
                if hits.is_empty() {
                    return Err(unreadable
                        .unwrap_or_else(|| "AcoustID does not know these recordings.".into()));
                }
                Ok((heard, hits))
            })();
            let _ = tx.send(Identify::Done(result));
            repaint.request_repaint();
        });
        self.identify_rx = Some(rx);
        self.identified = 0;
        self.identify_error = None;
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

impl Player {
    pub(crate) fn selected_tracks(&self, list: usize, indices: &[usize]) -> Tracks {
        let playlist = &self.library.playlists[list];
        let view = self.views.get(&list);
        let mut seen = HashSet::new();
        indices
            .iter()
            .filter_map(|&index| {
                let path = playlist.tracks.get(index)?;
                seen.insert(library::path_key(path)).then(|| {
                    let info = view.and_then(|view| view.tracks.get(index)).cloned();
                    (path.clone(), info)
                })
            })
            .collect()
    }

    pub(crate) fn open_musicbrainz(&mut self, list: usize, indices: &[usize], ctx: &egui::Context) {
        let tracks: Tracks = self
            .selected_tracks(list, indices)
            .into_iter()
            .filter(|(path, _)| crate::cue::reference(path).is_none())
            .collect();
        if tracks.is_empty() {
            self.show_notice("Tracks inside a CUE sheet cannot be tagged.");
            return;
        }
        let (artist, album) = musicbrainz::guess_terms(&tracks);
        self.tag_keys.poll();
        let mut dialog = MusicBrainzDialog {
            tracks,
            artist,
            album,
            hits: None,
            hits_rx: None,
            chosen: None,
            release: None,
            release_rx: None,
            with_genre: true,
            with_cover: false,
            source: Source::MusicBrainz,
            discogs_token: self.tag_keys.discogs.clone(),
            acoustid_key: self.tag_keys.acoustid.clone(),
            fpcalc: self.library.fpcalc_path.clone(),
            heard: Heard::new(),
            identify_rx: None,
            identified: 0,
            identify_error: None,
        };
        dialog.search(ctx);
        self.musicbrainz = Some(dialog);
    }

    pub(crate) fn musicbrainz_dialog(&mut self, ctx: &egui::Context) {
        let busy = self.tag_job.is_some();
        let Some(dialog) = &mut self.musicbrainz else {
            return;
        };
        // Keys saved while the dialog is open count at once.
        self.tag_keys.poll();
        dialog.discogs_token.clone_from(&self.tag_keys.discogs);
        dialog.acoustid_key.clone_from(&self.tag_keys.acoustid);
        while let Some(rx) = &dialog.identify_rx
            && let Ok(event) = rx.try_recv()
        {
            match event {
                Identify::Progress(done) => dialog.identified = done,
                Identify::Done(result) => {
                    dialog.identify_rx = None;
                    match result {
                        Ok((heard, hits)) => {
                            dialog.heard = heard;
                            dialog.source = Source::MusicBrainz;
                            dialog.hits_rx = None;
                            dialog.hits = Some(Ok(hits));
                            dialog.choose(0, ctx);
                        }
                        Err(error) => {
                            dialog.identify_error = (!error.is_empty()).then_some(error);
                        }
                    }
                }
            }
        }
        if let Some(rx) = &dialog.hits_rx
            && let Ok(result) = rx.try_recv()
        {
            dialog.hits_rx = None;
            let single = matches!(&result, Ok(hits) if !hits.is_empty());
            dialog.hits = Some(result);
            if single {
                dialog.choose(0, ctx);
            }
        }
        if let Some(rx) = &dialog.release_rx
            && let Ok(result) = rx.try_recv()
        {
            dialog.release_rx = None;
            dialog.release = Some(result);
        }
        let mut open = true;
        let mut close = false;
        let mut write = None;
        egui::Window::new(format!("Tags from {}", dialog.source.label()))
            .id(egui::Id::new("tag lookup"))
            .open(&mut open)
            .collapsible(false)
            .default_width(760.0)
            .default_height(520.0)
            .show(ctx, |ui| {
                let mut search = false;
                ui.horizontal(|ui| {
                    for source in [Source::MusicBrainz, Source::Discogs] {
                        search |= ui
                            .selectable_value(&mut dialog.source, source, source.label())
                            .changed();
                    }
                    ui.separator();
                    let identifying = dialog.identify_rx.is_some();
                    if ui
                        .add_enabled(
                            !identifying && !dialog.acoustid_key.is_empty(),
                            egui::Button::new("Identify by sound"),
                        )
                        .on_hover_text(
                            "Fingerprints the files with Chromaprint's fpcalc and asks \
                             AcoustID which MusicBrainz recordings they are. Works without \
                             tags.",
                        )
                        .on_disabled_hover_text(
                            "Needs your AcoustID API key under Settings → Integrations.",
                        )
                        .clicked()
                    {
                        dialog.identify(ctx);
                    }
                    if identifying {
                        ui.spinner();
                        ui.weak(format!(
                            "{} of {} files",
                            dialog.identified,
                            dialog.tracks.len()
                        ));
                    } else if let Some(error) = &dialog.identify_error {
                        ui.colored_label(ui.visuals().error_fg_color, error);
                    } else if !dialog.heard.is_empty() {
                        ui.weak(format!("Heard {} files", dialog.heard.len()));
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Artist");
                    search |= ui
                        .add(egui::TextEdit::singleline(&mut dialog.artist).desired_width(220.0))
                        .lost_focus()
                        && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    ui.label("Album");
                    search |= ui
                        .add(egui::TextEdit::singleline(&mut dialog.album).desired_width(220.0))
                        .lost_focus()
                        && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    search |= ui
                        .add_enabled(dialog.hits_rx.is_none(), egui::Button::new("Search"))
                        .clicked();
                });
                if search {
                    dialog.search(ctx);
                }
                let mut choose = None;
                match &dialog.hits {
                    None => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.weak(format!("Searching {}…", dialog.source.label()));
                        });
                    }
                    Some(Err(error)) => {
                        ui.colored_label(ui.visuals().error_fg_color, error);
                    }
                    Some(Ok(hits)) if hits.is_empty() => {
                        ui.weak("No releases found. Try fewer or other words.");
                    }
                    Some(Ok(hits)) => {
                        egui::ScrollArea::vertical()
                            .id_salt("musicbrainz hits")
                            .max_height(150.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                for (index, hit) in hits.iter().enumerate() {
                                    if ui
                                        .selectable_label(dialog.chosen == Some(index), hit.label())
                                        .clicked()
                                        && dialog.chosen != Some(index)
                                    {
                                        choose = Some(index);
                                    }
                                }
                            });
                    }
                }
                if let Some(index) = choose {
                    dialog.choose(index, ctx);
                }
                ui.separator();
                if dialog.chosen.is_none() {
                    ui.weak("Choose a release to see the new tags.");
                } else {
                    match &dialog.release {
                        None => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.weak("Loading the release…");
                            });
                        }
                        Some(Err(error)) => {
                            ui.colored_label(ui.visuals().error_fg_color, error);
                        }
                        Some(Ok(release)) => {
                            ui.horizontal(|ui| {
                                ui.checkbox(&mut dialog.with_genre, "Genres");
                                let cover = match release.source {
                                    Source::MusicBrainz => "Front cover from the Cover Art Archive",
                                    Source::Discogs => "Front cover from Discogs",
                                };
                                ui.add_enabled(
                                    release.cover().is_some(),
                                    egui::Checkbox::new(&mut dialog.with_cover, cover),
                                );
                            });
                            let (matches, unmatched) = musicbrainz::match_tracks(
                                release,
                                &dialog.tracks,
                                dialog.with_genre,
                                &dialog.heard,
                            );
                            let old: HashMap<&Path, &library::TrackInfo> = dialog
                                .tracks
                                .iter()
                                .filter_map(|(path, info)| Some((path.as_path(), info.as_ref()?)))
                                .collect();
                            ui.horizontal_wrapped(|ui| {
                                ui.strong(format!(
                                    "{} of {} files matched",
                                    matches.len(),
                                    dialog.tracks.len()
                                ));
                                if !unmatched.is_empty() {
                                    ui.colored_label(
                                        ui.visuals().warn_fg_color,
                                        format!("· {} stay unchanged", unmatched.len()),
                                    );
                                }
                            });
                            let height = (ui.available_height() - 40.0).max(120.0);
                            egui::ScrollArea::both()
                                .id_salt("musicbrainz preview")
                                .max_height(height)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    egui::Grid::new("musicbrainz grid")
                                        .num_columns(4)
                                        .striped(true)
                                        .show(ui, |ui| {
                                            ui.strong("File");
                                            ui.strong("#");
                                            ui.strong("Title");
                                            ui.strong("Artist");
                                            ui.end_row();
                                            for found in &matches {
                                                let before = old.get(found.path.as_path());
                                                ui.label(file_name(&found.path)).on_hover_text(
                                                    found.path.display().to_string(),
                                                );
                                                ui.label(format!(
                                                    "{}-{:02}",
                                                    found.disc, found.number
                                                ));
                                                changed_label(
                                                    ui,
                                                    before.map(|info| info.title.as_str()),
                                                    &found.title,
                                                );
                                                changed_label(
                                                    ui,
                                                    before.map(|info| info.artist.as_str()),
                                                    &found.artist,
                                                );
                                                ui.end_row();
                                            }
                                            for path in &unmatched {
                                                ui.weak(file_name(path));
                                                ui.weak("–");
                                                ui.weak("no matching track");
                                                ui.weak("");
                                                ui.end_row();
                                            }
                                        });
                                });
                            ui.separator();
                            ui.horizontal(|ui| {
                                if ui
                                    .add_enabled(
                                        !matches.is_empty() && !busy,
                                        egui::Button::new(format!(
                                            "Write tags to {} {}",
                                            matches.len(),
                                            if matches.len() == 1 { "file" } else { "files" }
                                        )),
                                    )
                                    .on_hover_text(match release.source {
                                        Source::MusicBrainz => {
                                            "Writes title, artists, album, numbers, date and \
                                             MusicBrainz IDs into the files."
                                        }
                                        Source::Discogs => {
                                            "Writes title, artists, album, numbers, date, label \
                                             and catalog number into the files."
                                        }
                                    })
                                    .clicked()
                                {
                                    write = Some((
                                        matches,
                                        release.cover().filter(|_| dialog.with_cover),
                                    ));
                                }
                                if ui.button("Cancel").clicked() {
                                    close = true;
                                }
                            });
                        }
                    }
                }
            });
        if let Some((matches, cover)) = write {
            self.write_musicbrainz(matches, cover, ctx);
            close = true;
        }
        if !open || close {
            self.musicbrainz = None;
        }
    }

    fn write_musicbrainz(
        &mut self,
        matches: Vec<musicbrainz::Match>,
        cover_url: Option<String>,
        ctx: &egui::Context,
    ) {
        let total = matches.len();
        let (tx, rx) = mpsc::channel();
        let paint = ctx.clone();
        std::thread::spawn(move || {
            let cover = cover_url.map(|url| musicbrainz::download_cover(&url));
            for (index, found) in matches.iter().enumerate() {
                let mut result = tagging::write_fields(&found.path, &found.fields);
                if result.is_ok()
                    && let Some(cover) = &cover
                {
                    result = match cover {
                        Ok(image) => tagging::embed_cover(&found.path, image),
                        // Report a missing cover once, not for every file.
                        Err(error) if index == 0 => Err(error.clone()),
                        Err(_) => Ok(()),
                    };
                }
                let _ =
                    tx.send(result.map_err(|error| format!("{}: {error}", file_name(&found.path))));
                paint.request_repaint();
            }
        });
        self.tag_job = Some(TagJob {
            total,
            received: 0,
            errors: Vec::new(),
            rx,
            verb: "Tagged",
        });
        self.status = format!("Writing tags for {total} files…");
    }

    /// Runs `work` for every file on a worker thread and reports through the
    /// usual tag job status.
    pub(crate) fn start_file_job(
        &mut self,
        paths: Vec<PathBuf>,
        verb: &'static str,
        work: impl Fn(&Path) -> Result<(), String> + Send + 'static,
        ctx: &egui::Context,
    ) {
        if self.tag_job.is_some() || paths.is_empty() {
            return;
        }
        let total = paths.len();
        let (tx, rx) = mpsc::channel();
        let paint = ctx.clone();
        std::thread::spawn(move || {
            for path in &paths {
                let result = work(path).map_err(|error| format!("{}: {error}", file_name(path)));
                let _ = tx.send(result);
                paint.request_repaint();
            }
        });
        self.tag_job = Some(TagJob {
            total,
            received: 0,
            errors: Vec::new(),
            rx,
            verb,
        });
        self.status = format!("Working on {total} files…");
    }

    pub(crate) fn embed_cover_into(&mut self, list: usize, indices: &[usize], ctx: &egui::Context) {
        let paths: Vec<PathBuf> = self
            .selected_tracks(list, indices)
            .into_iter()
            .map(|(path, _)| path)
            .collect();
        let mut picker = rfd::FileDialog::new()
            .set_title("Image to embed as front cover")
            .add_filter("Images", &["jpg", "jpeg", "png", "gif", "bmp"]);
        // Covers usually sit next to the music, so start in the track's folder.
        if let Some(folder) = paths.first().and_then(|path| path.parent()) {
            picker = picker.set_directory(folder);
        }
        let Some(image) = picker.pick_file() else {
            return;
        };
        self.start_file_job(
            paths,
            "Embedded the cover in",
            move |path| {
                let bytes = std::fs::read(&image).map_err(|error| error.to_string())?;
                tagging::embed_cover(path, &bytes)
            },
            ctx,
        );
    }

    /// Rates the selected tracks with 1 to 5 stars; 0 clears the rating. The
    /// rating is kept with the listening statistics and, when chosen in
    /// Settings, also written into the files' tags on a worker thread.
    pub(crate) fn rate_tracks(
        &mut self,
        list: usize,
        indices: &[usize],
        stars: u8,
        ctx: &egui::Context,
    ) {
        let paths: Vec<PathBuf> = self
            .selected_tracks(list, indices)
            .into_iter()
            .map(|(path, _)| path)
            .collect();
        if paths.is_empty() {
            return;
        }
        for path in &paths {
            std::sync::Arc::make_mut(&mut self.listening).set_rating(path, stars);
        }
        self.save_listening();
        if self.smart_queries().any(|query| query.uses_stats()) {
            self.smart_refresh.again = true;
        }
        self.invalidate_search();
        if self
            .library
            .playlists
            .iter()
            .any(|playlist| playlist.sort == Sort::Format)
        {
            self.rebuild_views();
        }
        let tracks = if paths.len() == 1 {
            "1 track".to_owned()
        } else {
            format!("{} tracks", paths.len())
        };
        let notice = match stars {
            0 => format!("Cleared the rating of {tracks}"),
            1 => format!("Rated {tracks} with 1 star"),
            _ => format!("Rated {tracks} with {stars} stars"),
        };
        if !self.library.rating_tags {
            self.show_notice(notice);
            return;
        }
        let files: Vec<PathBuf> = paths
            .into_iter()
            .filter(|path| !crate::stream::is_stream(path))
            .collect();
        if self.tag_job.is_some() {
            self.status =
                format!("{notice}. Tags are being written, so the files keep their old rating.");
            return;
        }
        self.start_file_job(
            files,
            "Wrote the rating into",
            move |path| tagging::write_rating(path, stars),
            ctx,
        );
    }

    pub(crate) fn extract_covers(&mut self, list: usize, indices: &[usize], ctx: &egui::Context) {
        // One cover per folder is enough.
        let mut folders = HashSet::new();
        let paths: Vec<PathBuf> = self
            .selected_tracks(list, indices)
            .into_iter()
            .map(|(path, _)| path)
            .filter(|path| {
                let audio = crate::cue::reference(path).map_or(path.as_path(), |(sheet, _)| sheet);
                folders.insert(audio.parent().map(library::path_key))
            })
            .collect();
        self.start_file_job(
            paths,
            "Saved the cover of",
            |path| tagging::extract_cover(path).map(|_| ()),
            ctx,
        );
    }
}

fn changed_label(ui: &mut egui::Ui, before: Option<&str>, after: &str) {
    match before {
        Some(before) if before != after && !before.is_empty() => {
            ui.label(after).on_hover_text(format!("Was: {before}"));
        }
        Some(_) => {
            ui.weak(after);
        }
        None => {
            ui.label(after);
        }
    }
}
