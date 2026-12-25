use crate::{Player, library::Library, listening::Listening, play_queue::PlayQueue};
use eframe::egui;
use std::{
    collections::HashMap,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use tempfile::TempDir;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};
const FILES: [&str; 6] = [
    "library.json",
    "listening.json",
    "queue.json",
    "window.json",
    "playback.json",
    "spotify-client-id.json",
];
const MAX: u64 = 512 * 1024 * 1024;
#[derive(Default)]
pub(super) struct Transfer {
    pending: Option<PathBuf>,
    pub ready: Option<TempDir>,
    status: String,
}
fn assets(l: &mut Library, mut f: impl FnMut(&mut PathBuf) -> io::Result<()>) -> io::Result<()> {
    for p in [
        &mut l.font,
        &mut l.background.path,
        &mut l.audio_dsp.impulse,
    ]
    .into_iter()
    .flatten()
    {
        f(p)?;
    }
    for t in &mut l.named_themes {
        for p in [&mut t.font, &mut t.background.path].into_iter().flatten() {
            f(p)?;
        }
    }
    for p in &mut l.playlists {
        if let crate::playlist_art::Choice::File(path) = &mut p.cover {
            f(path)?;
        }
    }
    for p in &mut l.plugins {
        f(&mut p.path)?;
    }
    for p in &mut l.dsp_presets {
        if let Some(path) = &mut p.settings.impulse {
            f(path)?;
        }
    }
    Ok(())
}
fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Invalid, incomplete or oversized Rust Player backup",
    )
}
fn export(
    root: &Path,
    path: &Path,
    library: &Library,
    history: &Listening,
    queue: &PlayQueue,
) -> io::Result<usize> {
    let mut l: Library = serde_json::from_slice(&serde_json::to_vec(library)?)?;
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().ok_or_else(invalid)?)?;
    let mut z = ZipWriter::new(tmp.as_file_mut());
    let mut total = 0;
    let mut add = |name: &str, data: &[u8]| -> io::Result<()> {
        total += data.len() as u64;
        if total > MAX {
            return Err(invalid());
        }
        z.start_file(name, SimpleFileOptions::default())?;
        z.write_all(data)
    };
    add("rust-player-profile", b"1")?;
    let mut paths = HashMap::<PathBuf, PathBuf>::new();
    let mut missing = 0;
    assets(&mut l, |p| {
        if let Some(name) = paths.get(p) {
            *p = name.clone();
            return Ok(());
        }
        if !p.is_file() {
            missing += 1;
            return Ok(());
        }
        if fs::metadata(&p)?.len() > MAX {
            return Err(invalid());
        }
        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("bin");
        if !ext.chars().all(|c| c.is_ascii_alphanumeric()) {
            return Err(invalid());
        }
        let name = format!("assets/{}.{}", paths.len(), ext);
        add(&name, &fs::read(&p)?)?;
        paths.insert(p.clone(), name.clone().into());
        *p = name.into();
        Ok(())
    })?;
    add(FILES[0], &serde_json::to_vec(&l)?)?;
    add(FILES[1], &serde_json::to_vec(history)?)?;
    add(FILES[2], &serde_json::to_vec(queue)?)?;
    for name in &FILES[3..] {
        let src = root.join(name);
        if src.is_file() {
            add(name, &fs::read(src)?)?;
        }
    }
    z.finish()?.sync_all()?;
    tmp.persist(path)?;
    Ok(missing)
}
// Paths occur in both JSON values and map keys (including playback history).
fn network_path(value: &str) -> bool {
    let v = value.trim_start();
    let v = if v.get(..5).is_some_and(|s| s.eq_ignore_ascii_case("file:")) {
        &v[5..]
    } else {
        v
    };
    matches!(v.as_bytes(), [b'/' | b'\\', b'/' | b'\\', ..])
        && !v
            .starts_with(r"\\?\")
            .then(|| &v[4..])
            .is_some_and(|p| matches!(p.as_bytes(), [b'a'..=b'z' | b'A'..=b'Z', b':', b'\\', ..]))
}
fn check_paths(value: &serde_json::Value) -> io::Result<()> {
    use serde_json::Value;
    match value {
        Value::String(s) if network_path(s) => Err(io::Error::other(
            "Network paths are not allowed in profiles",
        )),
        Value::Array(a) => a.iter().try_for_each(check_paths),
        Value::Object(o) => o.iter().try_for_each(|(k, v)| {
            if network_path(k) {
                Err(invalid())
            } else {
                check_paths(v)
            }
        }),
        _ => Ok(()),
    }
}
fn secure_import(l: &mut Library, root: &Path) {
    l.converter.flac = None;
    l.converter.lame = None;
    l.converter.opusenc = None;
    l.converter.ffmpeg = None;
    l.converter.destination = None;
    l.fpcalc_path = None;
    l.ffmpeg_decoding = false;
    l.archives = false;
    l.audio_dsp.plugins.clear();
    for preset in &mut l.dsp_presets {
        preset.settings.plugins.clear();
    }
    for plugin in &mut l.plugins {
        plugin.enabled = false;
        plugin.allow_changes = false;
    }
    if let Some(dock) = &mut l.dock {
        for (_, tab) in dock.iter_all_tabs_mut() {
            tab.script = None;
        }
    }
    l.remote = Default::default();
    l.dlna.server = false;
    l.dlna.renderer = false;
    l.dlna.openhome = false;
    l.discord_enabled = false;
    l.discord_local_upload = false;
    l.lastfm_enabled = false;
    l.lastfm_now_playing = false;
    l.online_lyrics = false;
    l.online_artwork = false;
    l.deezer_artwork = false;
    l.rating_tags = false;
    l.auto_save_lyrics = false;
    l.restore_last_track = false;
    l.global_hotkeys.clear();
    for playlist in &mut l.playlists {
        playlist.watch_folder = None;
    }
    let current: Library = fs::File::open(root.join(FILES[0]))
        .ok()
        .and_then(|f| serde_json::from_reader(f).ok())
        .unwrap_or_default();
    l.check_for_updates = current.check_for_updates;
    l.automatic_updates = current.automatic_updates;
}
fn prepare(root: &Path, path: &Path) -> io::Result<TempDir> {
    if network_path(&path.to_string_lossy()) {
        return Err(invalid());
    }
    let mut zip = ZipArchive::new(fs::File::open(path)?)?;
    let stage = tempfile::Builder::new()
        .prefix("imported-")
        .tempdir_in(root)?;
    let dir = stage.path();
    fs::create_dir(dir.join("assets"))?;
    let mut left = MAX;
    let mut read = |name: &str| -> io::Result<Vec<u8>> {
        let entry = zip.by_name(name)?;
        if entry.size() > left {
            return Err(invalid());
        }
        let mut v = vec![];
        entry.take(left + 1).read_to_end(&mut v)?;
        left = left.checked_sub(v.len() as u64).ok_or_else(invalid)?;
        Ok(v)
    };
    if read("rust-player-profile")? != b"1" {
        return Err(invalid());
    }
    let data = read(FILES[0])?;
    if !serde_json::from_slice::<serde_json::Value>(&data)?["playlists"].is_array() {
        return Err(invalid());
    }
    let mut l: Library = serde_json::from_slice(&data)?;
    secure_import(&mut l, root);
    check_paths(&serde_json::to_value(&l)?)?;
    assets(&mut l, |p| {
        if !p.starts_with("assets") {
            return Ok(());
        }
        let name = p
            .to_str()
            .and_then(|v| v.strip_prefix("assets/"))
            .ok_or_else(invalid)?;
        let (id, ext) = name.split_once('.').ok_or_else(invalid)?;
        if id.is_empty()
            || !id.bytes().all(|b| b.is_ascii_digit())
            || ext.is_empty()
            || !ext.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            return Err(invalid());
        }
        let dest = dir.join("assets").join(name);
        if !dest.exists() {
            fs::write(&dest, read(&format!("assets/{name}"))?)?;
        }
        *p = dest;
        Ok(())
    })?;
    fs::write(dir.join(FILES[0]), serde_json::to_vec(&l)?)?;
    for name in &FILES[1..3] {
        let bytes = read(name)?;
        check_paths(&serde_json::from_slice(&bytes)?)?;
        if *name == FILES[1] {
            serde_json::from_slice::<Listening>(&bytes)?;
        } else {
            serde_json::from_slice::<PlayQueue>(&bytes)?;
        }
        fs::write(dir.join(name), bytes)?;
    }
    for name in &FILES[3..] {
        if zip.index_for_name(name).is_some() {
            let mut data = vec![];
            zip.by_name(name)?
                .take(1024 * 1024 + 1)
                .read_to_end(&mut data)?;
            if data.len() > 1024 * 1024 {
                return Err(invalid());
            }
            check_paths(&serde_json::from_slice(&data)?)?;
            fs::write(dir.join(name), data)?;
        }
    }
    Ok(stage)
}
pub(super) fn install(stage: TempDir) -> io::Result<()> {
    let root = stage.path().parent().ok_or_else(invalid)?.to_owned();
    let backup = tempfile::Builder::new()
        .prefix("before-import-")
        .tempdir_in(&root)?;
    for name in FILES {
        let old = root.join(name);
        if old.try_exists()? {
            fs::copy(old, backup.path().join(name))?;
        }
    }
    let backup = backup.keep();
    let dir = stage.keep();
    for (i, name) in FILES.iter().enumerate() {
        if !dir.join(name).exists() {
            continue;
        }
        if let Err(err) =
            tempfile::TempPath::try_from_path(dir.join(name))?.persist(root.join(name))
        {
            for prev in FILES[..i].iter().rev() {
                if backup.join(prev).exists() {
                    fs::copy(backup.join(prev), root.join(prev))?;
                } else {
                    let _ = fs::remove_file(root.join(prev));
                }
            }
            return Err(err.error);
        }
    }
    Ok(())
}
impl Player {
    pub(super) fn profile_ui(&mut self, ui: &mut egui::Ui) {
        let Some(root) = self.library_path.parent() else {
            return;
        };
        let state = &mut self.dialogs.profile;
        ui.heading("Profile backup");
        ui.weak("Settings, themes, fonts, artwork, DSP, scripts, playlists, queue and listening history. Keep this ZIP private. Music, apps, login sessions and system credentials stay on this device.");
        let dialog = || rfd::FileDialog::new().add_filter("Rust Player profile", &["zip"]);
        if state.ready.is_some() {
            ui.label("Profile ready. Close and reopen Rust Player to apply it. Your previous profile is saved in a before-import folder.");
            if ui.button("Cancel import").clicked() {
                state.ready = None;
            }
        } else if let Some(path) = state.pending.clone() {
            ui.label(format!("Replace your profile with {} on exit? Only import trusted backups. CLAP slots, tool paths, panel scripts, watched folders and global shortcuts are removed. Script plugins and permissions, external decoding, remote control, DLNA, online services, automatic writes and playback restore are disabled. Network paths are rejected.",path.display()));
            ui.horizontal(|ui| {
                if ui.button("Replace profile on exit").clicked() {
                    match prepare(root, &path) {
                        Ok(stage) => state.ready = Some(stage),
                        Err(e) => state.status = format!("Import failed: {e}"),
                    }
                    state.pending = None;
                }
                if ui.button("Cancel").clicked() {
                    state.pending = None;
                }
            });
        } else {
            ui.horizontal(|ui| {
                if ui.button("Export profile…").clicked()
                    && let Some(path) = dialog()
                        .set_file_name("Rust-Player-Profile.zip")
                        .save_file()
                {
                    state.status = match export(
                        root,
                        &path,
                        &self.library,
                        &self.listening,
                        &self.play_queue,
                    ) {
                        Ok(0) => "Profile exported.".into(),
                        Ok(n) => format!("Exported. {n} missing files kept as paths."),
                        Err(e) => format!("Export failed: {e}"),
                    };
                }
                if ui.button("Import profile…").clicked() {
                    state.status.clear();
                    state.pending = dialog().pick_file();
                }
            });
        }
        if !state.status.is_empty() {
            ui.label(&state.status);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restores_assets_settings_and_keeps_previous_profile() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let mut l = Library::default();
        l.volume = 0.31;
        l.font = Some(root.join("font.ttf"));
        fs::write(root.join("font.ttf"), b"font").unwrap();
        l.background.path = l.font.clone();
        l.named_themes.push(crate::theme::NamedTheme {
            name: "Custom".into(),
            theme: l.theme,
            font: l.font.clone(),
            background: l.background.clone(),
        });
        l.playlists[0].cover = crate::playlist_art::Choice::File(root.join("cover.png"));
        fs::write(root.join("cover.png"), b"art").unwrap();
        fs::write(root.join("credentials.json"), b"secret").unwrap();
        fs::write(root.join("library.json"), b"old").unwrap();
        let path = root.join("backup.zip");
        export(
            root,
            &path,
            &l,
            &Listening::default(),
            &PlayQueue::default(),
        )
        .unwrap();
        let mut archive = ZipArchive::new(fs::File::open(&path).unwrap()).unwrap();
        assert!(archive.by_name("credentials.json").is_err());
        fs::remove_file(root.join("font.ttf")).unwrap();
        fs::remove_file(root.join("cover.png")).unwrap();
        let stage = prepare(root, &path).unwrap();
        install(stage).unwrap();
        let restored: Library =
            serde_json::from_slice(&fs::read(root.join("library.json")).unwrap()).unwrap();
        assert_eq!(restored.volume, l.volume);
        assert_eq!(restored.named_themes[0].font, restored.font);
        let crate::playlist_art::Choice::File(ref art) = restored.playlists[0].cover else {
            panic!()
        };
        assert_eq!(fs::read(art).unwrap(), b"art");
        assert_eq!(restored.background.path, restored.font);
        assert_eq!(fs::read(restored.font.unwrap()).unwrap(), b"font");
        assert!(
            fs::read_dir(root)
                .unwrap()
                .flatten()
                .any(|e| fs::read(e.path().join("library.json")).is_ok_and(|v| v == b"old"))
        );
    }
    #[test]
    fn untrusted_profile_cannot_enable_code_or_network_services() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut l = Library::default();
        l.converter.ffmpeg = Some(r"\\host\evil.exe".into());
        l.converter.flac = l.converter.ffmpeg.clone();
        l.converter.lame = l.converter.ffmpeg.clone();
        l.converter.opusenc = l.converter.ffmpeg.clone();
        l.fpcalc_path = l.converter.ffmpeg.clone();
        l.remote.enabled = true;
        l.dlna.server = true;
        l.dlna.renderer = true;
        l.dlna.openhome = true;
        l.discord_local_upload = true;
        l.audio_dsp.plugins.push(crate::audio::clap::Slot {
            key: 1,
            path: "evil.clap".into(),
            id: "x".into(),
            name: "evil".into(),
            enabled: true,
            state: vec![1],
        });
        l.dsp_presets.push(crate::audio::dsp::Preset {
            name: "evil".into(),
            settings: l.audio_dsp.clone(),
        });
        let script = root.join("evil.rhai");
        fs::write(&script, b"test").unwrap();
        l.plugins.push(crate::plugins::PluginConfig {
            path: script,
            enabled: true,
            allow_changes: true,
        });
        let path = root.join("evil.zip");
        export(
            root,
            &path,
            &l,
            &Listening::default(),
            &PlayQueue::default(),
        )
        .unwrap();
        let stage = prepare(root, &path).unwrap();
        let safe: Library =
            serde_json::from_slice(&fs::read(stage.path().join(FILES[0])).unwrap()).unwrap();
        assert!(
            [
                safe.converter.ffmpeg,
                safe.converter.lame,
                safe.converter.flac,
                safe.converter.opusenc,
                safe.fpcalc_path
            ]
            .iter()
            .all(Option::is_none)
        );
        assert!(
            safe.audio_dsp.plugins.is_empty() && safe.dsp_presets[0].settings.plugins.is_empty()
        );
        assert!(!safe.plugins[0].enabled && !safe.plugins[0].allow_changes);
        assert!(
            !safe.remote.enabled
                && !safe.dlna.server
                && !safe.dlna.renderer
                && !safe.dlna.openhome
                && !safe.discord_local_upload
        );
        l.playlists[0].tracks.push(r"\\host\share\x.mp3".into());
        export(
            root,
            &path,
            &l,
            &Listening::default(),
            &PlayQueue::default(),
        )
        .unwrap();
        assert!(prepare(root, &path).is_err());
        assert!(check_paths(&serde_json::json!({"//host/share":1})).is_err());
    }
    #[test]
    fn rejects_broken_backup() {
        let temp = tempfile::tempdir().unwrap();
        let p = temp.path().join("bad.zip");
        fs::write(temp.path().join("library.json"), b"current").unwrap();
        fs::write(&p, b"bad").unwrap();
        assert!(prepare(temp.path(), &p).is_err());
        assert_eq!(
            fs::read(temp.path().join("library.json")).unwrap(),
            b"current"
        );
    }
}
