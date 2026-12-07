//! Renaming and moving files by a title-format pattern, such as
//! `%album artist%\[%date% - ]%album%\%tracknumber% %title%`.
//!
//! `plan` turns tracks into a preview (target path or the reason a file is
//! left alone), `execute` moves the files on a worker thread and returns a
//! journal, and the same journal reversed undoes the operation.

use crate::{
    library::{TrackInfo, path_key},
    title_format::{Fields, Script, Track},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
};

pub const DEFAULT_PATTERN: &str = r"%album artist%\[%date% - ]%album%\%tracknumber% %title%";

pub const PRESETS: &[(&str, &str)] = &[
    ("Artist\\Year - Album\\Number Title", DEFAULT_PATTERN),
    (
        "Artist\\Year - Album\\Disc-Number Title",
        r"%album artist%\[%date% - ]%album%\[%discnumber%-]%tracknumber% %title%",
    ),
    (
        "Artist\\Album\\Number - Title",
        r"%album artist%\%album%\%tracknumber% - %title%",
    ),
    ("Artist - Title (same folder)", "%artist% - %title%"),
    ("Number. Title (same folder)", "%tracknumber%. %title%"),
];

/// Windows refuses longer paths unless long-path support is switched on.
const MAX_PATH: usize = 259;
const MAX_COMPONENT: usize = 120;

/// Lyrics files next to a track that move with it.
pub const SIDECARS: &[&str] = &["lrc", "txt"];

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Move,
    Unchanged,
    /// Two tracks would get the same name, or the name is taken on disk.
    Conflict(String),
    Skipped(String),
}

#[derive(Clone, Debug)]
pub struct Item {
    pub old: PathBuf,
    pub new: PathBuf,
    pub status: Status,
}

#[derive(Clone, Debug, Default)]
pub struct Options {
    pub pattern: String,
    /// Base folder for relative patterns; `None` keeps each file's folder.
    pub destination: Option<PathBuf>,
}

/// Field values cannot add folders: a `/` in "AC/DC" becomes `_`.
struct SafeFields<'a>(&'a dyn Fields);

impl Fields for SafeFields<'_> {
    fn field(&self, name: &str) -> Option<String> {
        self.0
            .field(name)
            .map(|value| value.replace(['/', '\\'], "_"))
    }
}

/// Makes one folder or file name valid on Windows.
pub fn clean_component(name: &str) -> String {
    let mut cleaned: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    if cleaned.chars().count() > MAX_COMPONENT {
        cleaned = cleaned.chars().take(MAX_COMPONENT).collect();
    }
    let cleaned = cleaned.trim_start().trim_end_matches(['.', ' ']);
    if cleaned.is_empty() {
        return "_".to_owned();
    }
    let stem = cleaned.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        format!("_{cleaned}")
    } else {
        cleaned.to_owned()
    }
}

/// The target path for one track, without checking the disk.
pub fn target(script: &Script, options: &Options, old: &Path, info: Option<&TrackInfo>) -> PathBuf {
    target_with_extension(script, options, old, info, old.extension())
}

/// Like `target`, with another file extension (used by the converter).
pub fn target_with_extension(
    script: &Script,
    options: &Options,
    old: &Path,
    info: Option<&TrackInfo>,
    extension: Option<&std::ffi::OsStr>,
) -> PathBuf {
    let fields = Track::new(info, old);
    let text = script.format(&SafeFields(&fields));
    let mut parts = text
        .split(['\\', '/'])
        .filter(|part| !part.trim().is_empty());
    let mut path = PathBuf::new();
    let first = parts.next().unwrap_or("");
    let drive =
        first.len() == 2 && first.ends_with(':') && first.as_bytes()[0].is_ascii_alphabetic();
    if drive {
        path.push(format!("{first}\\"));
    } else {
        path = options
            .destination
            .clone()
            .or_else(|| old.parent().map(Path::to_path_buf))
            .unwrap_or_default();
        path.push(clean_component(first));
    }
    for part in parts {
        path.push(clean_component(part));
    }
    if let Some(extension) = extension {
        let mut name = path.file_name().unwrap_or_default().to_os_string();
        name.push(".");
        name.push(extension);
        path.set_file_name(name);
    }
    path
}

/// Preview of the whole operation. `exists` asks the disk; tests fake it.
pub fn plan(
    options: &Options,
    tracks: &[(PathBuf, Option<TrackInfo>)],
    exists: &dyn Fn(&Path) -> bool,
) -> Result<Vec<Item>, String> {
    let pattern = if options.pattern.trim().is_empty() {
        DEFAULT_PATTERN
    } else {
        &options.pattern
    };
    let script = Script::parse(pattern)?;
    let moving: std::collections::HashSet<String> =
        tracks.iter().map(|(old, _)| path_key(old)).collect();
    let mut items: Vec<Item> = tracks
        .iter()
        .map(|(old, info)| {
            if crate::cue::reference(old).is_some() {
                return Item {
                    old: old.clone(),
                    new: old.clone(),
                    status: Status::Skipped("Track inside a CUE sheet".into()),
                };
            }
            if crate::archive::is_member(old) {
                return Item {
                    old: old.clone(),
                    new: old.clone(),
                    status: Status::Skipped("Track inside an archive".into()),
                };
            }
            let new = target(&script, options, old, info.as_ref());
            let status = if new == *old {
                Status::Unchanged
            } else if new.as_os_str().len() > MAX_PATH {
                Status::Conflict(format!("Path is longer than {MAX_PATH} characters"))
            } else if path_key(&new) != path_key(old)
                && !moving.contains(&path_key(&new))
                && exists(&new)
            {
                Status::Conflict("A file with this name already exists".into())
            } else {
                Status::Move
            };
            Item {
                old: old.clone(),
                new,
                status,
            }
        })
        .collect();
    // Two tracks aiming at one name, or at a file another track is leaving
    // only later in the run, are both left alone.
    let mut targets: HashMap<String, Vec<usize>> = HashMap::new();
    for (index, item) in items.iter().enumerate() {
        if item.status == Status::Move {
            targets.entry(path_key(&item.new)).or_default().push(index);
        }
    }
    for indices in targets.values().filter(|indices| indices.len() > 1) {
        for &index in indices {
            items[index].status = Status::Conflict("Another track gets the same name".into());
        }
    }
    let sources: HashMap<String, usize> = items
        .iter()
        .enumerate()
        .filter(|(_, item)| item.status == Status::Move)
        .map(|(index, item)| (path_key(&item.old), index))
        .collect();
    for (index, item) in items.iter_mut().enumerate() {
        if item.status == Status::Move
            && let Some(&other) = sources.get(&path_key(&item.new))
            && other != index
        {
            item.status = Status::Conflict("Takes the name of another track being renamed".into());
        }
    }
    Ok(items)
}

/// One completed move, in the order it happened.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Moved {
    pub old: PathBuf,
    pub new: PathBuf,
    /// Lyrics files moved along with the track.
    #[serde(default)]
    pub sidecars: Vec<(PathBuf, PathBuf)>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Journal {
    pub moved: Vec<Moved>,
    /// Folders removed because the move left them empty.
    pub removed_folders: Vec<PathBuf>,
    /// Folders the move created; undo removes them again when empty.
    pub created_folders: Vec<PathBuf>,
}

#[derive(Debug, Default)]
pub struct Report {
    pub journal: Journal,
    pub failed: Vec<(PathBuf, String)>,
}

fn move_file(old: &Path, new: &Path, created: &mut Vec<PathBuf>) -> io::Result<()> {
    if let Some(parent) = new.parent() {
        let missing: Vec<PathBuf> = parent
            .ancestors()
            .take_while(|folder| !folder.as_os_str().is_empty() && !folder.exists())
            .map(Path::to_path_buf)
            .collect();
        fs::create_dir_all(parent)?;
        created.extend(missing.into_iter().rev());
    }
    if path_key(old) != path_key(new) && fs::symlink_metadata(new).is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "a file with this name already exists",
        ));
    }
    match fs::rename(old, new) {
        Ok(()) => Ok(()),
        // ERROR_NOT_SAME_DEVICE: another drive needs copy and delete.
        Err(error) if error.raw_os_error() == Some(17) => {
            fs::copy(old, new)?;
            if let Err(error) = fs::remove_file(old) {
                let _ = fs::remove_file(new);
                return Err(error);
            }
            Ok(())
        }
        Err(error) => Err(error),
    }
}

fn sidecar(path: &Path, extension: &str) -> PathBuf {
    path.with_extension(extension)
}

/// Removes `folder` and its parents while they are empty.
fn remove_empty(mut folder: PathBuf, removed: &mut Vec<PathBuf>) {
    while folder.parent().is_some() && fs::remove_dir(&folder).is_ok() {
        removed.push(folder.clone());
        if !folder.pop() {
            break;
        }
    }
}

pub fn execute(
    items: &[(PathBuf, PathBuf)],
    move_sidecars: bool,
    remove_empty_folders: bool,
) -> Report {
    let mut report = Report::default();
    for (old, new) in items {
        if let Err(error) = move_file(old, new, &mut report.journal.created_folders) {
            report.failed.push((old.clone(), error.to_string()));
            continue;
        }
        let mut moved = Moved {
            old: old.clone(),
            new: new.clone(),
            sidecars: Vec::new(),
        };
        if move_sidecars {
            for extension in SIDECARS {
                let (from, to) = (sidecar(old, extension), sidecar(new, extension));
                if from.is_file()
                    && move_file(&from, &to, &mut report.journal.created_folders).is_ok()
                {
                    moved.sidecars.push((from, to));
                }
            }
        }
        report.journal.moved.push(moved);
    }
    if remove_empty_folders {
        let mut folders: Vec<PathBuf> = report
            .journal
            .moved
            .iter()
            .filter_map(|moved| moved.old.parent().map(Path::to_path_buf))
            .collect();
        folders.sort();
        folders.dedup();
        // Deepest first, so a parent is only tried after its children.
        folders.sort_by_key(|folder| std::cmp::Reverse(folder.components().count()));
        for folder in folders {
            remove_empty(folder, &mut report.journal.removed_folders);
        }
    }
    report
}

/// Moves everything in the journal back, last move first.
pub fn undo(journal: &Journal) -> Report {
    let mut report = Report::default();
    let mut recreated = Vec::new();
    for moved in journal.moved.iter().rev() {
        for (from, to) in moved.sidecars.iter().rev() {
            let _ = move_file(to, from, &mut recreated);
        }
        match move_file(&moved.new, &moved.old, &mut recreated) {
            Ok(()) => report.journal.moved.push(Moved {
                old: moved.new.clone(),
                new: moved.old.clone(),
                sidecars: Vec::new(),
            }),
            Err(error) => report.failed.push((moved.new.clone(), error.to_string())),
        }
    }
    // Only folders the rename created go, and only when empty again.
    for folder in journal.created_folders.iter().rev() {
        let _ = fs::remove_dir(folder);
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg_attr(not(windows), allow(dead_code))]
    fn info(artist: &str, album: &str, number: u32, title: &str) -> Option<TrackInfo> {
        Some(TrackInfo {
            title: title.into(),
            artist: artist.into(),
            album_artist: artist.into(),
            album: album.into(),
            number: Some(number),
            year: Some(1980),
            ..TrackInfo::default()
        })
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    fn options(pattern: &str, destination: &str) -> Options {
        Options {
            pattern: pattern.into(),
            destination: Some(PathBuf::from(destination)),
        }
    }

    #[test]
    fn cleans_names_for_windows() {
        assert_eq!(clean_component("What? Now: <live>"), "What_ Now_ _live_");
        assert_eq!(clean_component("Trailing dots... "), "Trailing dots");
        assert_eq!(clean_component("con"), "_con");
        assert_eq!(clean_component("COM1.txt"), "_COM1.txt");
        assert_eq!(clean_component("Comet"), "Comet");
        assert_eq!(clean_component("   "), "_");
    }

    // Windows path rules: drive letters, backslashes, case-insensitive names.
    #[cfg(windows)]
    #[test]
    fn builds_folders_from_the_pattern_and_keeps_the_extension() {
        let script =
            Script::parse(r"%album artist%\[%date% - ]%album%\%tracknumber% %title%").unwrap();
        let old = Path::new(r"D:\Inbox\x.FLAC");
        let new = target(
            &script,
            &options("", r"E:\Music"),
            old,
            info("AC/DC", "Back in Black", 1, "Hells Bells").as_ref(),
        );
        assert_eq!(
            new,
            PathBuf::from(r"E:\Music\AC_DC\1980 - Back in Black\01 Hells Bells.FLAC")
        );
        let same = Options::default();
        let new = target(
            &Script::parse("%title%").unwrap(),
            &same,
            old,
            info("A", "B", 1, "T?").as_ref(),
        );
        assert_eq!(new, PathBuf::from(r"D:\Inbox\T_.FLAC"));
        let absolute = target(
            &Script::parse(r"X:\%artist%\%title%").unwrap(),
            &same,
            old,
            info("A", "B", 1, "T").as_ref(),
        );
        assert_eq!(absolute, PathBuf::from(r"X:\A\T.FLAC"));
    }

    // Windows path rules: drive letters, backslashes, case-insensitive names.
    #[cfg(windows)]
    #[test]
    fn reports_collisions_and_existing_files() {
        let tracks = vec![
            (PathBuf::from(r"C:\in\1.mp3"), info("A", "B", 1, "Same")),
            (PathBuf::from(r"C:\in\2.mp3"), info("A", "B", 1, "Same")),
            (PathBuf::from(r"C:\in\3.mp3"), info("A", "B", 3, "Taken")),
            (
                PathBuf::from(r"C:\out\A\B\04 Fine.mp3"),
                info("A", "B", 4, "Fine"),
            ),
            (PathBuf::from(r"C:\in\5.mp3"), info("A", "B", 5, "Free")),
        ];
        let exists = |path: &Path| path.ends_with("03 Taken.mp3");
        let items = plan(
            &options(r"%artist%\%album%\%tracknumber% %title%", r"C:\out"),
            &tracks,
            &exists,
        )
        .unwrap();
        let conflict = |index: usize| matches!(items[index].status, Status::Conflict(_));
        assert!(conflict(0) && conflict(1) && conflict(2));
        assert_eq!(items[3].status, Status::Unchanged);
        assert_eq!(items[4].status, Status::Move);
        assert_eq!(items[4].new, PathBuf::from(r"C:\out\A\B\05 Free.mp3"));
        assert!(plan(&options("$if(", ""), &tracks, &exists).is_err());
    }

    // Windows path rules: drive letters, backslashes, case-insensitive names.
    #[cfg(windows)]
    #[test]
    fn a_case_only_rename_is_allowed() {
        let tracks = vec![(
            PathBuf::from(r"C:\in\title.mp3"),
            info("A", "B", 1, "Title"),
        )];
        let items = plan(&options("%title%", r"C:\in"), &tracks, &|_| true).unwrap();
        assert_eq!(items[0].status, Status::Move);
    }

    #[test]
    fn moves_files_with_lyrics_and_undoes_everything() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("in").join("a.flac");
        fs::create_dir_all(old.parent().unwrap()).unwrap();
        fs::write(&old, b"audio").unwrap();
        fs::write(old.with_extension("lrc"), b"lyrics").unwrap();
        let new = dir.path().join("out").join("Artist").join("01 A.flac");
        let report = execute(&[(old.clone(), new.clone())], true, true);
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert!(new.is_file() && new.with_extension("lrc").is_file());
        assert!(
            !old.parent().unwrap().exists(),
            "empty source folder is removed"
        );
        let back = undo(&report.journal);
        assert!(back.failed.is_empty(), "{:?}", back.failed);
        assert_eq!(fs::read(&old).unwrap(), b"audio");
        assert!(old.with_extension("lrc").is_file());
        assert!(
            !dir.path().join("out").exists(),
            "folders made by the rename are gone"
        );
    }

    #[test]
    fn never_overwrites_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let (old, new) = (dir.path().join("a.mp3"), dir.path().join("b.mp3"));
        fs::write(&old, b"a").unwrap();
        fs::write(&new, b"b").unwrap();
        let report = execute(&[(old.clone(), new.clone())], false, false);
        assert_eq!(report.failed.len(), 1);
        assert_eq!(fs::read(&new).unwrap(), b"b");
        assert!(old.is_file());
    }
}
