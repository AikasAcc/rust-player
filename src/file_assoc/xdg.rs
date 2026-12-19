//! Linux file association, the way `xdg-mime default` does it: a `.desktop`
//! file in the user's applications folder, and the player as the default for
//! the audio MIME types in the user's `mimeapps.list`. Desktops (GNOME, KDE,
//! Xfce and others) and `xdg-open` read both.

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};

const DESKTOP_ID: &str = "rust-player.desktop";
const SECTION: &str = "[Default Applications]";
const ICON: &[u8] = include_bytes!("../../assets/icon.png");

/// MIME types of the formats the importer understands. Disc images (`.iso`)
/// and video containers are left to other programs.
pub const MIME_TYPES: &[&str] = &[
    "audio/mpeg",
    "audio/x-mpeg",
    "audio/mp3",
    "audio/x-mp3",
    "audio/flac",
    "audio/x-flac",
    "audio/wav",
    "audio/x-wav",
    "audio/vnd.wave",
    "audio/ogg",
    "audio/x-vorbis+ogg",
    "audio/x-opus+ogg",
    "audio/opus",
    "audio/mp4",
    "audio/x-m4a",
    "audio/aac",
    "audio/x-aac",
    "audio/x-aiff",
    "audio/aiff",
    "audio/x-caf",
    "audio/x-matroska",
    "audio/webm",
    "audio/x-ape",
    "audio/x-dsf",
    "audio/x-dff",
    "audio/x-wavpack",
    "application/x-cue",
];

fn home_dir(variable: &str, fallback: &str) -> Result<PathBuf, String> {
    std::env::var_os(variable)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| Path::new(&home).join(fallback)))
        .ok_or_else(|| "HOME is not set.".to_owned())
}

fn applications_dir() -> Result<PathBuf, String> {
    Ok(home_dir("XDG_DATA_HOME", ".local/share")?.join("applications"))
}

fn mimeapps_path() -> Result<PathBuf, String> {
    Ok(home_dir("XDG_CONFIG_HOME", ".config")?.join("mimeapps.list"))
}

/// Quotes a path for the `Exec` key of a desktop entry.
fn exec_quote(path: &Path) -> String {
    let mut quoted = String::from("\"");
    for character in path.to_string_lossy().chars() {
        if matches!(character, '"' | '`' | '$' | '\\') {
            quoted.push('\\');
        }
        quoted.push(character);
    }
    quoted.push('"');
    // `%` is a field code in Exec lines; a literal one is written twice.
    quoted.replace('%', "%%")
}

pub fn desktop_entry(exe: &Path, icon: &Path) -> String {
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=Rust Player\n\
         Comment=Music player and library\n\
         Exec={} %F\n\
         Icon={}\n\
         Terminal=false\n\
         Categories=AudioVideo;Audio;Player;\n\
         MimeType={};\n",
        exec_quote(exe),
        icon.display(),
        MIME_TYPES.join(";")
    )
}

/// `text` with `[Default Applications]` pointing every MIME type at `id`.
pub fn set_defaults(text: &str, id: &str) -> String {
    edit_defaults(text, |lines| {
        lines.retain(|line| !MIME_TYPES.contains(&key(line)));
        lines.extend(MIME_TYPES.iter().map(|mime| format!("{mime}={id};")));
    })
}

/// `text` without the defaults that still point at `id`.
pub fn clear_defaults(text: &str, id: &str) -> String {
    edit_defaults(text, |lines| {
        lines.retain(|line| first_value(line) != Some(id));
    })
}

/// Whether `text` makes `id` the default for MP3, the representative type.
pub fn is_default(text: &str, id: &str) -> bool {
    section_lines(text).any(|line| key(line) == "audio/mpeg" && first_value(line) == Some(id))
}

fn key(line: &str) -> &str {
    line.split_once('=').map_or("", |(key, _)| key.trim())
}

fn first_value(line: &str) -> Option<&str> {
    let (_, value) = line.split_once('=')?;
    value.split(';').map(str::trim).find(|id| !id.is_empty())
}

fn section_lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .skip_while(|line| line.trim() != SECTION)
        .skip(1)
        .take_while(|line| !line.trim_start().starts_with('['))
}

/// Rewrites the lines of `[Default Applications]`, creating the section if
/// needed, and keeps every other line as it was.
fn edit_defaults(text: &str, change: impl FnOnce(&mut Vec<String>)) -> String {
    let mut before = Vec::new();
    let mut section = Vec::new();
    let mut after = Vec::new();
    let mut state = 0;
    for line in text.lines() {
        match state {
            0 if line.trim() == SECTION => state = 1,
            0 => before.push(line.to_owned()),
            1 if line.trim_start().starts_with('[') => {
                state = 2;
                after.push(line.to_owned());
            }
            1 => section.push(line.to_owned()),
            _ => after.push(line.to_owned()),
        }
    }
    while section.last().is_some_and(|line| line.trim().is_empty()) {
        section.pop();
    }
    change(&mut section);
    let mut out = before;
    if out.last().is_some_and(|line| !line.trim().is_empty()) {
        out.push(String::new());
    }
    if !section.is_empty() {
        out.push(SECTION.to_owned());
        out.extend(section);
        if !after.is_empty() {
            out.push(String::new());
        }
    }
    out.extend(after);
    while out.first().is_some_and(|line| line.trim().is_empty()) {
        out.remove(0);
    }
    let mut text = out.join("\n");
    text.push('\n');
    text
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let folder = path.parent().ok_or("Missing folder")?;
    fs::create_dir_all(folder).map_err(|error| format!("{}: {error}", folder.display()))?;
    let mut file = tempfile::NamedTempFile::new_in(folder).map_err(|error| error.to_string())?;
    file.write_all(bytes).map_err(|error| error.to_string())?;
    file.as_file()
        .sync_all()
        .map_err(|error| error.to_string())?;
    file.persist(path)
        .map_err(|error| error.error.to_string())?;
    Ok(())
}

fn read_mimeapps() -> Result<(PathBuf, String), String> {
    let path = mimeapps_path()?;
    match fs::read_to_string(&path) {
        Ok(text) => Ok((path, text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok((path, String::new())),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

/// Lets menus pick up the new entry at once; it is optional.
fn refresh_menus(applications: &Path) {
    let _ = Command::new("update-desktop-database")
        .arg(applications)
        .output();
}

pub fn register() -> Result<(), String> {
    let exe = match crate::paths::appimage() {
        Some(path) => path.to_owned(),
        None => std::env::current_exe().map_err(|error| error.to_string())?,
    };
    let icon = crate::paths::data_dir().folder.join("rust-player.png");
    write_atomic(&icon, ICON)?;
    let applications = applications_dir()?;
    write_atomic(
        &applications.join(DESKTOP_ID),
        desktop_entry(&exe, &icon).as_bytes(),
    )?;
    let (path, text) = read_mimeapps()?;
    write_atomic(&path, set_defaults(&text, DESKTOP_ID).as_bytes())?;
    refresh_menus(&applications);
    Ok(())
}

pub fn unregister() -> Result<(), String> {
    let (path, text) = read_mimeapps()?;
    if text.contains(DESKTOP_ID) {
        write_atomic(&path, clear_defaults(&text, DESKTOP_ID).as_bytes())?;
    }
    let applications = applications_dir()?;
    match fs::remove_file(applications.join(DESKTOP_ID)) {
        Ok(()) => refresh_menus(&applications),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    Ok(())
}

pub fn is_registered() -> bool {
    read_mimeapps().is_ok_and(|(_, text)| is_default(&text, DESKTOP_ID))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sets_and_clears_only_our_defaults() {
        let original = "[Added Associations]\nimage/png=viewer.desktop;\n\n[Default Applications]\naudio/mpeg=other.desktop;\ntext/plain=editor.desktop;\n";
        let set = set_defaults(original, DESKTOP_ID);
        assert!(is_default(&set, DESKTOP_ID));
        assert!(set.contains("image/png=viewer.desktop;"));
        assert!(set.contains("text/plain=editor.desktop;"));
        assert!(!set.contains("other.desktop"));
        assert_eq!(set.matches("audio/mpeg=").count(), 1);
        // Setting twice changes nothing.
        assert_eq!(set_defaults(&set, DESKTOP_ID), set);

        let cleared = clear_defaults(&set, DESKTOP_ID);
        assert!(!cleared.contains(DESKTOP_ID));
        assert!(cleared.contains("text/plain=editor.desktop;"));
        assert!(cleared.contains("image/png=viewer.desktop;"));
        assert!(!is_default(&cleared, DESKTOP_ID));
    }

    #[test]
    fn creates_the_section_in_an_empty_file() {
        let set = set_defaults("", DESKTOP_ID);
        assert!(set.starts_with("[Default Applications]\n"));
        assert!(is_default(&set, DESKTOP_ID));
        assert_eq!(clear_defaults(&set, DESKTOP_ID).trim(), "");
    }

    #[test]
    fn another_players_default_is_kept_on_removal() {
        let text = "[Default Applications]\naudio/mpeg=other.desktop;rust-player.desktop;\n";
        assert_eq!(clear_defaults(text, DESKTOP_ID), text);
    }

    #[test]
    fn exec_line_quotes_the_path() {
        let entry = desktop_entry(
            Path::new("/home/me/My \"Apps\"/100%/rust-player"),
            Path::new("/icon.png"),
        );
        assert!(entry.contains(r#"Exec="/home/me/My \"Apps\"/100%%/rust-player" %F"#));
        assert!(entry.contains("MimeType=audio/mpeg;"));
    }
}
