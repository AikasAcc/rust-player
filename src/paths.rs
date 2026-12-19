//! Where Rust Player keeps playlists, settings, caches and logs.
//!
//! Normally that is `%LOCALAPPDATA%\Rust Player`. When a file named
//! `portable.txt` sits next to the EXE, everything goes into a `data` folder
//! beside it instead, so the player can run from a USB stick or a folder
//! that is copied between computers.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::OnceLock,
};

/// Mounted and extracted AppImages both run from a temporary directory.
pub(crate) fn appimage() -> Option<&'static Path> {
    static IMAGE: OnceLock<Option<PathBuf>> = OnceLock::new();
    IMAGE
        .get_or_init(|| {
            if !cfg!(target_os = "linux") {
                return None;
            }
            let directory = PathBuf::from(std::env::var_os("APPDIR")?);
            let image = PathBuf::from(std::env::var_os("APPIMAGE")?);
            (image.is_absolute()
                && directory.is_absolute()
                && std::env::current_exe().ok()?.starts_with(directory))
            .then_some(image)
        })
        .as_deref()
}

/// File next to the EXE that switches portable mode on.
pub const PORTABLE_MARKER: &str = "portable.txt";
/// Folder next to the EXE that holds the data in portable mode.
pub const PORTABLE_FOLDER: &str = "data";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataDir {
    pub folder: PathBuf,
    pub portable: bool,
    /// Why portable mode was asked for but could not be used.
    pub problem: Option<String>,
}

/// The data folder of this run, decided once at start.
pub fn data_dir() -> &'static DataDir {
    static DIR: OnceLock<DataDir> = OnceLock::new();
    DIR.get_or_init(|| {
        let installed = installed_folder();
        let exe_folder = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf));
        resolve(exe_folder.as_deref(), installed)
    })
}

/// `%LOCALAPPDATA%\Rust Player` on Windows; `$XDG_DATA_HOME/rust-player`
/// (usually `~/.local/share/rust-player`) elsewhere.
fn installed_folder() -> PathBuf {
    #[cfg(windows)]
    let folder = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("Rust Player");
    #[cfg(not(windows))]
    let folder = std::env::var_os("XDG_DATA_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .unwrap_or_else(std::env::temp_dir)
        .join("rust-player");
    folder
}

fn resolve(exe_folder: Option<&Path>, installed: PathBuf) -> DataDir {
    let normal = |problem| DataDir {
        folder: installed.clone(),
        portable: false,
        problem,
    };
    let Some(exe_folder) = exe_folder else {
        return normal(None);
    };
    if !exe_folder.join(PORTABLE_MARKER).is_file() {
        return normal(None);
    }
    let folder = exe_folder.join(PORTABLE_FOLDER);
    // A portable copy in a protected folder such as Program Files cannot save
    // anything; say so instead of silently losing every change.
    let writable = fs::create_dir_all(&folder).is_ok() && {
        let probe = folder.join(".write-test");
        let ok = fs::write(&probe, b"ok").is_ok();
        let _ = fs::remove_file(&probe);
        ok
    };
    if writable {
        DataDir {
            folder,
            portable: true,
            problem: None,
        }
    } else {
        normal(Some(format!(
            "{PORTABLE_MARKER} was found, but the folder next to Rust Player cannot be written. Settings are kept in the usual place."
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_marker_moves_the_data_next_to_the_exe() {
        let exe = tempfile::tempdir().unwrap();
        let installed = PathBuf::from("C:/Users/Someone/AppData/Local/Rust Player");
        let normal = resolve(Some(exe.path()), installed.clone());
        assert_eq!(normal.folder, installed);
        assert!(!normal.portable && normal.problem.is_none());
        assert!(!exe.path().join(PORTABLE_FOLDER).exists());

        fs::write(exe.path().join(PORTABLE_MARKER), "").unwrap();
        let portable = resolve(Some(exe.path()), installed.clone());
        assert_eq!(portable.folder, exe.path().join(PORTABLE_FOLDER));
        assert!(portable.portable && portable.problem.is_none());
        assert!(portable.folder.is_dir());
        // The write test leaves nothing behind.
        assert_eq!(fs::read_dir(&portable.folder).unwrap().count(), 0);
    }

    #[test]
    fn an_unwritable_portable_folder_falls_back_with_a_message() {
        let exe = tempfile::tempdir().unwrap();
        fs::write(exe.path().join(PORTABLE_MARKER), "").unwrap();
        // A file where the data folder should be makes it impossible to create.
        fs::write(exe.path().join(PORTABLE_FOLDER), "in the way").unwrap();
        let installed = PathBuf::from("C:/Users/Someone/AppData/Local/Rust Player");
        let result = resolve(Some(exe.path()), installed.clone());
        assert_eq!(result.folder, installed);
        assert!(!result.portable);
        assert!(result.problem.unwrap().contains(PORTABLE_MARKER));
    }
}
