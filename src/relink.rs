use crate::{Player, TrackId, TrackInfo, cue, library::same_path};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::mpsc,
};

pub fn exists(path: &Path) -> bool {
    if crate::stream::is_stream(path) {
        // Radio and media server entries live on the network; opening them
        // tells whether they are there.
        true
    } else if cue::reference(path).is_some() {
        cue::resolve(path)
            .ok()
            .flatten()
            .is_some_and(|t| t.audio.is_file())
    } else if let Some((archive, _)) = crate::archive::split(path) {
        archive.is_file()
    } else {
        path.is_file()
    }
}
type Change = (TrackId, PathBuf, PathBuf);

/// A file that could replace a missing one, with its tags for the choice dialog.
pub struct Candidate {
    pub path: PathBuf,
    pub info: TrackInfo,
}

/// A missing track with several same-name files that its tags cannot tell
/// apart. The listener picks one; nothing is guessed.
pub struct Ambiguous {
    pub id: TrackId,
    pub old: PathBuf,
    pub old_info: Option<TrackInfo>,
    pub candidates: Vec<Candidate>,
}

pub struct ResultSet {
    changes: Vec<Change>,
    ambiguous: Vec<Ambiguous>,
    not_found: usize,
}

enum Choice<T> {
    One(PathBuf),
    Ask(Vec<T>),
    NotFound,
}

fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase()
}

/// Whether `new` agrees with every tag the missing track had.
fn tags_match(old: &TrackInfo, new: &TrackInfo) -> bool {
    [
        (&old.title, &new.title),
        (&old.album, &new.album),
        (&old.artist, &new.artist),
    ]
    .into_iter()
    .all(|(a, b)| a.is_empty() || a.eq_ignore_ascii_case(b))
}

/// One same-name file is taken as is. Several are narrowed by the old tags;
/// if exactly one agrees it is taken, otherwise the listener chooses among the
/// files that agree (or all of them when none does).
fn choose(
    paths: Vec<PathBuf>,
    old: Option<&TrackInfo>,
    read: impl Fn(&Path) -> TrackInfo,
) -> Choice<Candidate> {
    match paths.len() {
        0 => return Choice::NotFound,
        1 => return Choice::One(paths.into_iter().next().unwrap_or_default()),
        _ => {}
    }
    let candidates: Vec<Candidate> = paths
        .into_iter()
        .map(|path| {
            let info = read(&path);
            Candidate { path, info }
        })
        .collect();
    let usable = old.filter(|old| !old.artist.is_empty() || !old.album.is_empty());
    let Some(old) = usable else {
        return Choice::Ask(candidates);
    };
    let (matching, other): (Vec<_>, Vec<_>) = candidates
        .into_iter()
        .partition(|candidate| tags_match(old, &candidate.info));
    match matching.len() {
        1 => Choice::One(
            matching
                .into_iter()
                .next()
                .map(|c| c.path)
                .unwrap_or_default(),
        ),
        0 => Choice::Ask(other),
        _ => Choice::Ask(matching),
    }
}
impl Player {
    pub fn find_missing(&mut self, list: usize, ctx: &eframe::egui::Context) {
        if self.relink.is_some() {
            return;
        }
        let Some(root) = rfd::FileDialog::new()
            .set_title("Find missing files in folder")
            .pick_folder()
        else {
            return;
        };
        let p = &self.library.playlists[list];
        let entries = p
            .ids
            .iter()
            .zip(&p.tracks)
            .enumerate()
            .map(|(i, (&id, path))| {
                (
                    id,
                    path.clone(),
                    self.views.get(&list).and_then(|v| v.tracks.get(i)).cloned(),
                )
            })
            .collect::<Vec<_>>();
        let (tx, rx) = mpsc::channel();
        self.relink = Some(rx);
        self.status = "Finding missing files…".into();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let missing: Vec<_> = entries.into_iter().filter(|(_, p, _)| !exists(p)).collect();
            let mut names: HashMap<String, Vec<PathBuf>> = missing
                .iter()
                .map(|(_, p, _)| {
                    (
                        name(cue::reference(p).map_or(p.as_path(), |(s, _)| s)),
                        Vec::new(),
                    )
                })
                .collect();
            if !names.is_empty() {
                for f in walkdir::WalkDir::new(root)
                    .into_iter()
                    .flatten()
                    .filter(|f| f.file_type().is_file())
                {
                    if let Some(candidates) = names.get_mut(&name(f.path())) {
                        candidates.push(f.into_path());
                    }
                }
            }
            let mut result = ResultSet {
                changes: Vec::new(),
                ambiguous: Vec::new(),
                not_found: 0,
            };
            for (id, old, info) in missing {
                let cue = cue::reference(&old);
                let mut choices = Vec::new();
                if let Some(candidates) = names.get(&name(cue.map_or(old.as_path(), |(s, _)| s))) {
                    choices.extend(
                        candidates
                            .iter()
                            .map(|p| cue.map_or_else(|| p.clone(), |(_, n)| p.join(n.to_string())))
                            .filter(|p| exists(p)),
                    );
                }
                match choose(choices, info.as_ref(), TrackInfo::read) {
                    Choice::One(new) => result.changes.push((id, old, new)),
                    Choice::Ask(candidates) => result.ambiguous.push(Ambiguous {
                        id,
                        old,
                        old_info: info,
                        candidates,
                    }),
                    Choice::NotFound => result.not_found += 1,
                }
            }
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }
    pub fn finish_relink(&mut self, ctx: &eframe::egui::Context) {
        let Some(rx) = &self.relink else { return };
        let result = match rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => {
                self.relink = None;
                self.status = "Folder scan interrupted.".into();
                return;
            }
        };
        self.relink = None;
        let count = self.apply_relinks(result.changes, ctx);
        let choose = result.ambiguous.len();
        self.dialogs.relink_choices.extend(result.ambiguous);
        let mut status = format!("Relinked {count} files");
        if choose > 0 {
            status.push_str(&format!(" · {choose} need your choice"));
        }
        if result.not_found > 0 {
            status.push_str(&format!(" · {} not found", result.not_found));
        }
        self.status = status;
    }

    /// A "Missing" mark is only set while a playlist is indexed. When the
    /// window regains focus (for example after moving a file back in
    /// Explorer), the marked rows are checked again on a worker thread.
    pub fn recheck_missing_on_focus(&mut self, ctx: &eframe::egui::Context) {
        let focused = ctx.input(|input| input.focused);
        let regained = focused && !self.window_focused;
        self.window_focused = focused;
        if regained && self.missing_check.is_none() {
            self.recheck_missing(ctx);
        }
    }

    pub fn recheck_missing(&mut self, ctx: &eframe::egui::Context) {
        let rows: Vec<(TrackId, PathBuf)> = self
            .views
            .iter()
            .flat_map(|(&list, view)| {
                let playlist = &self.library.playlists[list];
                view.tracks
                    .iter()
                    .enumerate()
                    .filter(|(_, info)| info.missing)
                    .filter_map(move |(index, _)| {
                        Some((
                            *playlist.ids.get(index)?,
                            playlist.tracks.get(index)?.clone(),
                        ))
                    })
            })
            .collect();
        if rows.is_empty() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.missing_check = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(returned(rows, exists));
            ctx.request_repaint();
        });
    }

    pub fn finish_missing_check(&mut self) {
        let Some(rx) = &self.missing_check else {
            return;
        };
        let found = match rx.try_recv() {
            Ok(found) => found,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Vec::new(),
        };
        self.missing_check = None;
        // Re-index the affected playlists so the rows get their tags back.
        let lists: HashSet<usize> = found
            .into_iter()
            .filter_map(|id| self.library.locate(id).map(|(list, _)| list))
            .collect();
        for list in lists {
            self.views.remove(&list);
            self.indexing.remove(&list);
            self.invalidate_search();
        }
    }

    /// Clears the mark on a row whose file just opened successfully.
    pub fn clear_missing(&mut self, id: TrackId) {
        if let Some((list, index)) = self.library.locate(id)
            && let Some(info) = self
                .views
                .get_mut(&list)
                .and_then(|view| view.tracks.get_mut(index))
            && info.missing
        {
            info.missing = false;
            self.invalidate_search();
        }
    }

    /// Points each track at its new file. A track that was edited or moved
    /// while the scan ran (its path no longer matches `old`) is left alone.
    pub(crate) fn apply_relinks(
        &mut self,
        changes: Vec<Change>,
        ctx: &eframe::egui::Context,
    ) -> usize {
        let mut lists = HashSet::new();
        let mut count = 0;
        for (id, old, new) in changes {
            if let Some((list, i)) = self.library.locate(id)
                && same_path(&self.library.playlists[list].tracks[i], &old)
            {
                self.library.playlists[list].tracks[i] = new;
                lists.insert(list);
                count += 1;
            }
        }
        for list in lists {
            self.views.remove(&list);
            self.indexing.remove(&list);
        }
        if count > 0 {
            self.refresh_smart_playlists(ctx);
            self.save();
        }
        count
    }

    /// Asks which file replaces a missing track when several fit equally.
    pub fn relink_choice_dialog(&mut self, ctx: &eframe::egui::Context) {
        use eframe::egui;
        let Some(pending) = self.dialogs.relink_choices.front() else {
            return;
        };
        let remaining = self.dialogs.relink_choices.len();
        let mut open = true;
        let mut picked = None;
        let mut skip = false;
        let mut skip_all = false;
        let screen = ctx.content_rect().shrink(16.0);
        egui::Window::new("Choose the missing file")
            .id(egui::Id::new("relink-choice"))
            .open(&mut open)
            .collapsible(false)
            .default_width(560.0_f32.min(screen.width()))
            .max_width(screen.width())
            .max_height(screen.height())
            .show(ctx, |ui| {
                let file = pending.old.file_name().map_or_else(
                    || pending.old.display().to_string(),
                    |n| n.to_string_lossy().into_owned(),
                );
                ui.label(egui::RichText::new(file).strong());
                ui.weak(format!("Was: {}", pending.old.display()));
                if let Some(old) = &pending.old_info {
                    let tags = describe(old);
                    if !tags.is_empty() {
                        ui.weak(format!("Tags: {tags}"));
                    }
                }
                ui.add_space(6.0);
                ui.label(format!(
                    "{} files with this name fit equally. Which one is it?",
                    pending.candidates.len()
                ));
                egui::ScrollArea::vertical()
                    .max_height((screen.height() - 220.0).max(120.0))
                    .show(ui, |ui| {
                        for (index, candidate) in pending.candidates.iter().enumerate() {
                            egui::Frame::group(ui.style()).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(
                                    egui::RichText::new(candidate.path.display().to_string())
                                        .monospace(),
                                );
                                let tags = describe(&candidate.info);
                                ui.weak(if tags.is_empty() {
                                    "No tags".to_string()
                                } else {
                                    tags
                                });
                                if ui.button("Use this file").clicked() {
                                    picked = Some(index);
                                }
                            });
                        }
                    });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    skip = ui
                        .button("Skip")
                        .on_hover_text("Leave this track missing")
                        .clicked();
                    if remaining > 1 {
                        skip_all = ui
                            .button(format!("Skip all {remaining}"))
                            .on_hover_text("Leave every remaining track missing")
                            .clicked();
                        ui.weak(format!("1 of {remaining}"));
                    }
                });
            });
        if let Some(index) = picked
            && let Some(pending) = self.dialogs.relink_choices.pop_front()
            && let Some(candidate) = pending.candidates.into_iter().nth(index)
        {
            let name = candidate.path.display().to_string();
            if self.apply_relinks(vec![(pending.id, pending.old, candidate.path)], ctx) == 1 {
                self.status = format!("Relinked {name}");
            } else {
                self.status = "That track changed meanwhile; it was not relinked.".into();
            }
        } else if skip {
            self.dialogs.relink_choices.pop_front();
        } else if skip_all || !open {
            let skipped = self.dialogs.relink_choices.len();
            self.dialogs.relink_choices.clear();
            self.status = format!("Left {skipped} tracks missing.");
        }
    }
}

/// The tracks among `rows` whose file exists again.
fn returned(rows: Vec<(TrackId, PathBuf)>, exists: impl Fn(&Path) -> bool) -> Vec<TrackId> {
    rows.into_iter()
        .filter(|(_, path)| exists(path))
        .map(|(id, _)| id)
        .collect()
}

/// "Title · Artist · Album · 3:25", leaving out empty parts.
fn describe(info: &TrackInfo) -> String {
    let duration = info.duration.map(crate::time).unwrap_or_default();
    [
        info.title.as_str(),
        info.artist.as_str(),
        info.album.as_str(),
        duration.as_str(),
    ]
    .into_iter()
    .filter(|part| !part.trim().is_empty())
    .collect::<Vec<_>>()
    .join(" · ")
}
#[cfg(test)]
mod tests {
    use super::*;
    fn tagged(title: &str, artist: &str, album: &str) -> TrackInfo {
        TrackInfo {
            title: title.into(),
            artist: artist.into(),
            album: album.into(),
            ..TrackInfo::default()
        }
    }

    fn asked(choice: Choice<Candidate>) -> Vec<PathBuf> {
        match choice {
            Choice::Ask(candidates) => candidates.into_iter().map(|c| c.path).collect(),
            Choice::One(path) => panic!("expected a question, got {}", path.display()),
            Choice::NotFound => panic!("expected a question, got nothing"),
        }
    }

    #[test]
    fn unresolved_duplicates_are_never_guessed() {
        let paths: Vec<PathBuf> = ["a/music.wav", "b/music.wav"].map(Into::into).into();
        let no_tags = |_: &Path| TrackInfo::default();
        assert_eq!(asked(choose(paths.clone(), None, no_tags)), paths);
        assert!(matches!(
            choose(paths[..1].to_vec(), None, no_tags),
            Choice::One(path) if path == paths[0]
        ));
        assert!(matches!(
            choose(Vec::new(), None, no_tags),
            Choice::NotFound
        ));
    }

    #[test]
    fn the_listener_chooses_among_the_files_whose_tags_agree() {
        let paths: Vec<PathBuf> = ["a/song.flac", "b/song.flac", "c/song.flac"]
            .map(Into::into)
            .into();
        let old = tagged("Song", "Artist", "Album");
        // a and b both carry the old tags, c belongs to another album.
        let read = |path: &Path| {
            if path.starts_with("c") {
                tagged("Song", "Artist", "Other album")
            } else {
                tagged("Song", "Artist", "Album")
            }
        };
        assert_eq!(
            asked(choose(paths.clone(), Some(&old), read)),
            paths[..2].to_vec()
        );
        // When no file agrees, all of them are offered rather than none.
        let unrelated = |_: &Path| tagged("Else", "Someone", "Elsewhere");
        assert_eq!(asked(choose(paths.clone(), Some(&old), unrelated)), paths);
    }

    #[test]
    fn only_files_that_came_back_are_reported() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let back = dir.path().join("back.wav");
        let gone = dir.path().join("gone.wav");
        crate::audio::setup::tone(&back, 48_000)?;
        let rows = vec![(TrackId(1), back), (TrackId(2), gone)];
        assert_eq!(returned(rows, exists), vec![TrackId(1)]);
        Ok(())
    }

    #[test]
    fn a_returned_file_is_no_longer_missing_after_reindexing() -> std::io::Result<()> {
        // The cache keeps the last good tags; a missing scan must not replace them,
        // so re-indexing after the file returns yields the tags without the mark.
        let dir = tempfile::tempdir()?;
        let track = dir.path().join("song.wav");
        crate::audio::setup::tone(&track, 48_000)?;
        let hidden = dir.path().join("song.wav.moved");
        let cache_file = dir.path().join("cache.json");
        let paths = vec![track.clone()];
        let first = crate::metadata_cache::scan_for_test(&paths, &cache_file);
        assert!(!first[0].missing);
        std::fs::rename(&track, &hidden)?;
        assert!(crate::metadata_cache::scan_for_test(&paths, &cache_file)[0].missing);
        std::fs::rename(&hidden, &track)?;
        assert!(!crate::metadata_cache::scan_for_test(&paths, &cache_file)[0].missing);
        Ok(())
    }

    #[test]
    fn candidate_tags_are_shown_compactly() {
        let mut info = tagged("Song", "Artist", "");
        info.duration = Some(std::time::Duration::from_secs(205));
        assert_eq!(describe(&info), "Song · Artist · 3:25");
        assert_eq!(describe(&TrackInfo::default()), "");
    }

    #[test]
    fn metadata_picks_the_matching_duplicate() {
        let dir = tempfile::tempdir().unwrap();
        let wanted = dir.path().join("wanted.wav");
        let other = dir.path().join("other.wav");
        for path in [&wanted, &other] {
            crate::audio::setup::tone(path, 48_000).unwrap();
        }
        crate::tagging::write(
            &wanted,
            crate::tagging::Edit {
                title: "Song",
                artist: "Artist",
                album: "Album",
                album_artist: "Artist",
                track: "1",
            },
        )
        .unwrap();
        let old = TrackInfo {
            title: "Song".into(),
            artist: "Artist".into(),
            album: "Album".into(),
            ..TrackInfo::default()
        };
        let choices = vec![other, wanted.clone()];
        assert!(matches!(
            choose(choices, Some(&old), TrackInfo::read),
            Choice::One(path) if path == wanted
        ));
    }

    #[test]
    fn a_virtual_cue_track_is_missing_when_its_audio_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let audio = dir.path().join("disc.wav");
        crate::audio::setup::tone(&audio, 48_000).unwrap();
        let sheet = dir.path().join("disc.cue");
        std::fs::write(
            &sheet,
            b"FILE \"disc.wav\" WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00\n",
        )
        .unwrap();
        let track = sheet.join("1");
        assert!(exists(&track));
        assert!(!exists(&dir.path().join("gone.wav")));
        std::fs::remove_file(&audio).unwrap();
        assert!(!exists(&track));
    }
}
