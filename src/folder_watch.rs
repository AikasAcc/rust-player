//! Optional folder watching per playlist. A watched playlist picks up audio
//! files that appear in its folder (also those added while Rust Player was
//! closed) and re-reads tags of files that change. Nothing is ever removed:
//! deleted files show up as missing like before.

use crate::{Player, library};
use eframe::egui;
use notify::{
    EventKind, RecommendedWatcher, RecursiveMode, Watcher,
    event::{ModifyKind, RenameMode},
};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

/// Waits for a burst of changes (a copy, a tag edit) to settle.
const SETTLE: Duration = Duration::from_millis(1500);

#[derive(Default)]
pub struct FolderWatch {
    watcher: Option<RecommendedWatcher>,
    events: Option<Receiver<notify::Result<notify::Event>>>,
    watched: Vec<PathBuf>,
    added: HashSet<PathBuf>,
    modified: HashSet<PathBuf>,
    settle_at: Option<Instant>,
    scans: Vec<Receiver<Vec<PathBuf>>>,
    pub error: Option<String>,
}

/// Whether `path` lies in `folder` (or is it), ignoring case like Windows.
pub fn inside(path: &Path, folder: &Path) -> bool {
    // Keys end every component with a separator, so a prefix match cannot
    // confuse "Rock" with "Rockabilly".
    library::path_key(path).starts_with(&library::path_key(folder))
}

/// Sorts a notify event into added and modified paths.
fn classify(event: notify::Event, added: &mut HashSet<PathBuf>, modified: &mut HashSet<PathBuf>) {
    match event.kind {
        EventKind::Create(_) | EventKind::Modify(ModifyKind::Name(RenameMode::To)) => {
            added.extend(event.paths);
        }
        EventKind::Modify(ModifyKind::Name(RenameMode::Both)) => {
            added.extend(event.paths.into_iter().skip(1));
        }
        EventKind::Modify(ModifyKind::Name(_)) | EventKind::Remove(_) => {}
        EventKind::Modify(_) => modified.extend(event.paths),
        _ => {}
    }
}

impl Player {
    fn watched_folders(&self) -> Vec<PathBuf> {
        let mut folders: Vec<PathBuf> = self
            .library
            .playlists
            .iter()
            .filter(|playlist| playlist.smart_query.is_none())
            .filter_map(|playlist| playlist.watch_folder.clone())
            .collect();
        folders.sort();
        folders.dedup();
        folders
    }

    pub(crate) fn update_folder_watch(&mut self, ctx: &egui::Context) {
        let wanted = self.watched_folders();
        if wanted != self.folder_watch.watched {
            self.restart_folder_watch(&wanted, ctx);
        }
        let watch = &mut self.folder_watch;
        if let Some(events) = &watch.events {
            let mut got = false;
            for event in events.try_iter() {
                match event {
                    Ok(event) => {
                        classify(event, &mut watch.added, &mut watch.modified);
                        got = true;
                    }
                    Err(error) => watch.error = Some(error.to_string()),
                }
            }
            if got {
                watch.settle_at = Some(Instant::now() + SETTLE);
                ctx.request_repaint_after(SETTLE);
            }
        }
        if watch.settle_at.is_some_and(|at| Instant::now() >= at) {
            watch.settle_at = None;
            let added: Vec<PathBuf> = watch.added.drain().collect();
            let mut modified: Vec<PathBuf> = watch.modified.drain().collect();
            // Some tag editors save by replacing the file, which arrives as
            // a new file at a known path.
            modified.extend(added.iter().cloned());
            self.reread_changed(&modified, ctx);
            self.scan_for_new(added, ctx);
        } else if let Some(at) = watch.settle_at {
            ctx.request_repaint_after(at.saturating_duration_since(Instant::now()));
        }
        self.finish_folder_scans(ctx);
    }

    fn restart_folder_watch(&mut self, wanted: &[PathBuf], ctx: &egui::Context) {
        let new: Vec<PathBuf> = wanted
            .iter()
            .filter(|folder| !self.folder_watch.watched.contains(folder))
            .cloned()
            .collect();
        let watch = &mut self.folder_watch;
        watch.watcher = None;
        watch.events = None;
        watch.error = None;
        watch.watched = wanted.to_vec();
        if !wanted.is_empty() {
            let (tx, rx) = mpsc::channel();
            let repaint = ctx.clone();
            let handler = move |event| {
                let _ = tx.send(event);
                repaint.request_repaint();
            };
            match notify::recommended_watcher(handler) {
                Ok(mut watcher) => {
                    let mut failed = Vec::new();
                    for folder in wanted {
                        if let Err(error) = watcher.watch(folder, RecursiveMode::Recursive) {
                            failed.push(format!("{}: {error}", folder.display()));
                        }
                    }
                    if !failed.is_empty() {
                        watch.error = Some(failed.join("\n"));
                    }
                    watch.watcher = Some(watcher);
                    watch.events = Some(rx);
                }
                Err(error) => watch.error = Some(error.to_string()),
            }
        }
        // Catch up on files added while the folder was not watched.
        self.scan_for_new(new, ctx);
    }

    fn scan_for_new(&mut self, paths: Vec<PathBuf>, ctx: &egui::Context) {
        let paths: Vec<PathBuf> = paths
            .into_iter()
            .filter(|path| path.is_dir() || library::supported(path))
            .collect();
        if paths.is_empty() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let (tracks, _) = library::collect(paths);
            let _ = tx.send(tracks);
            ctx.request_repaint();
        });
        self.folder_watch.scans.push(rx);
    }

    fn finish_folder_scans(&mut self, ctx: &egui::Context) {
        let mut found = Vec::new();
        self.folder_watch.scans.retain(|rx| match rx.try_recv() {
            Ok(tracks) => {
                found.extend(tracks);
                false
            }
            Err(mpsc::TryRecvError::Empty) => true,
            Err(mpsc::TryRecvError::Disconnected) => false,
        });
        if found.is_empty() {
            return;
        }
        let mut total = 0;
        for list in 0..self.library.playlists.len() {
            let playlist = &self.library.playlists[list];
            let Some(folder) = playlist.watch_folder.clone() else {
                continue;
            };
            if playlist.smart_query.is_some() {
                continue;
            }
            let mut known: HashSet<String> = playlist
                .tracks
                .iter()
                .map(|path| library::path_key(path))
                .collect();
            let new: Vec<PathBuf> = found
                .iter()
                .filter(|path| inside(path, &folder) && known.insert(library::path_key(path)))
                .cloned()
                .collect();
            if !new.is_empty() {
                total += new.len();
                self.append_to_playlist(list, new, ctx);
            }
        }
        if total > 0 {
            self.show_notice(if total == 1 {
                "Added 1 new track from a watched folder.".to_owned()
            } else {
                format!("Added {total} new tracks from watched folders.")
            });
        }
    }

    /// Re-reads playlists that contain a changed file; the metadata cache
    /// notices the new modification time and reads the tags again.
    fn reread_changed(&mut self, paths: &[PathBuf], ctx: &egui::Context) {
        if paths.is_empty() {
            return;
        }
        let changed: HashSet<String> = paths.iter().map(|path| library::path_key(path)).collect();
        let lists: Vec<usize> = self
            .library
            .playlists
            .iter()
            .enumerate()
            .filter(|(_, playlist)| {
                playlist
                    .tracks
                    .iter()
                    .any(|path| changed.contains(&library::path_key(path)))
            })
            .map(|(list, _)| list)
            .collect();
        for list in lists {
            self.views.remove(&list);
            self.indexing.remove(&list);
            self.request_index(list, ctx);
        }
        self.invalidate_search();
    }

    /// Playlist menu: start or stop watching a folder.
    pub(crate) fn choose_watch_folder(&mut self, list: usize) {
        let Some(folder) = rfd::FileDialog::new()
            .set_title("Folder to watch for this playlist")
            .pick_folder()
        else {
            return;
        };
        self.library.playlists[list].watch_folder = Some(folder.clone());
        self.save();
        self.show_notice(format!(
            "Watching {}. New audio files there are added to this playlist.",
            folder.display()
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{CreateKind, DataChange};

    // Windows path rules: drive letters, backslashes, case-insensitive names.
    #[cfg(windows)]
    #[test]
    fn paths_inside_a_folder_match_case_insensitively() {
        let folder = Path::new(r"C:\Music\Rock");
        assert!(inside(Path::new(r"c:\music\rock\a.flac"), folder));
        assert!(inside(
            Path::new(r"C:\Music\Rock\Sub\b.mp3"),
            Path::new(r"C:\Music\Rock\")
        ));
        assert!(!inside(Path::new(r"C:\Music\Rockabilly\c.mp3"), folder));
        assert!(!inside(Path::new(r"C:\Other\d.mp3"), folder));
    }

    #[test]
    fn sorts_events_into_added_and_modified() {
        let (mut added, mut modified) = (HashSet::new(), HashSet::new());
        let event = |kind, paths: &[&str]| notify::Event {
            kind,
            paths: paths.iter().map(PathBuf::from).collect(),
            attrs: Default::default(),
        };
        classify(
            event(EventKind::Create(CreateKind::File), &["a"]),
            &mut added,
            &mut modified,
        );
        classify(
            event(
                EventKind::Modify(ModifyKind::Name(RenameMode::Both)),
                &["old", "new"],
            ),
            &mut added,
            &mut modified,
        );
        classify(
            event(EventKind::Modify(ModifyKind::Data(DataChange::Any)), &["b"]),
            &mut added,
            &mut modified,
        );
        classify(
            event(
                EventKind::Modify(ModifyKind::Name(RenameMode::From)),
                &["gone"],
            ),
            &mut added,
            &mut modified,
        );
        let mut added: Vec<_> = added.into_iter().collect();
        added.sort();
        assert_eq!(added, [PathBuf::from("a"), PathBuf::from("new")]);
        assert_eq!(
            modified.into_iter().collect::<Vec<_>>(),
            [PathBuf::from("b")]
        );
    }
}
