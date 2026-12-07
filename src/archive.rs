//! Music inside ZIP and 7z archives. A file in an archive has a path that
//! continues past the archive, such as `album.zip\CD1\01 Song.flac`. Before a
//! member is decoded or its tags are read it is extracted to a cache folder
//! in the temporary directory; members are read-only.

use std::{
    collections::HashMap,
    fs::{self, File},
    hash::{Hash, Hasher},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime},
};

pub const KINDS: &[&str] = &["zip", "7z"];

/// Extracted copies kept before the oldest are deleted.
const CACHE_LIMIT: u64 = 2 * 1024 * 1024 * 1024;
/// How much more of a 7z archive is extracted in the same pass as the member
/// asked for. A solid archive decodes everything before a member anyway, so
/// keeping the album's other tracks saves decoding them again.
const SEVEN_ZIP_AHEAD: u64 = 1024 * 1024 * 1024;

static ENABLED: AtomicBool = AtomicBool::new(false);

pub fn set_enabled(enabled: bool) {
    ENABLED.store(enabled, Ordering::Relaxed);
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

fn kind_of(path: &Path) -> Option<&'static str> {
    let extension = path.extension()?.to_str()?;
    KINDS
        .iter()
        .find(|kind| extension.eq_ignore_ascii_case(kind))
        .copied()
}

/// An archive file the library should open, when archives are on.
pub fn is_archive(path: &Path) -> bool {
    enabled() && kind_of(path).is_some()
}

/// The archive and the member name (with `/`) of a path inside an archive.
/// Looks only at the path, not the disk.
pub fn split(path: &Path) -> Option<(&Path, String)> {
    let mut archive = path.parent()?;
    loop {
        if kind_of(archive).is_some() {
            let inner = path.strip_prefix(archive).ok()?;
            let name = inner
                .components()
                .map(|part| part.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            return (!name.is_empty()).then_some((archive, name));
        }
        archive = archive.parent()?;
    }
}

pub fn is_member(path: &Path) -> bool {
    split(path).is_some()
}

fn wanted(name: &str) -> bool {
    let path = Path::new(name);
    // A CUE sheet inside an archive would point at files the player cannot
    // reach; playlists inside are not music.
    !crate::cue::is_sheet(path) && kind_of(path).is_none() && crate::library::supported(path)
}

/// The playable members of an archive, in natural name order.
pub fn entries(archive: &Path) -> Result<Vec<PathBuf>, String> {
    let mut names = match kind_of(archive) {
        Some("zip") => {
            let file = File::open(archive).map_err(|error| error.to_string())?;
            let zip = zip::ZipArchive::new(file).map_err(|error| error.to_string())?;
            zip.file_names()
                .filter_map(Result::ok)
                .filter(|name| !name.ends_with('/'))
                .map(|name| name.into_owned())
                .collect::<Vec<_>>()
        }
        Some(_) => sevenz_rust2::Archive::open(archive)
            .map_err(|error| error.to_string())?
            .files
            .iter()
            .filter(|entry| !entry.is_directory() && entry.has_stream())
            .map(|entry| entry.name().to_owned())
            .collect(),
        None => return Err("Not a ZIP or 7z archive".into()),
    };
    names.retain(|name| safe(name) && wanted(name));
    names.sort_by(|a, b| crate::library::natural_cmp(&a.to_lowercase(), &b.to_lowercase()));
    Ok(names
        .into_iter()
        .map(|name| {
            name.split(['/', '\\'])
                .fold(archive.to_path_buf(), |path, part| path.join(part))
        })
        .collect())
}

/// Member names that cannot leave the archive's own path.
fn safe(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['/', '\\'])
        && !name.contains(':')
        && name.split(['/', '\\']).all(|part| part != "..")
}

fn same_name(a: &str, b: &str) -> bool {
    let normal = |name: &str| name.replace('\\', "/").to_lowercase();
    normal(a) == normal(b)
}

struct Cached {
    file: PathBuf,
    size: u64,
    used: u64,
}

#[derive(Default)]
struct Cache {
    folder: Option<PathBuf>,
    files: HashMap<PathBuf, Cached>,
    clock: u64,
    /// One lock per archive, so two threads never extract the same file.
    busy: HashMap<PathBuf, Arc<Mutex<()>>>,
}

fn cache() -> &'static Mutex<Cache> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn key(path: &Path) -> PathBuf {
    PathBuf::from(path.to_string_lossy().to_lowercase())
}

/// This process's cache folder. Folders other runs left behind are removed
/// once they are a day old.
fn folder(cache: &mut Cache) -> io::Result<PathBuf> {
    if let Some(folder) = &cache.folder {
        return Ok(folder.clone());
    }
    let root = std::env::temp_dir().join("rust-player-archives");
    if let Ok(entries) = fs::read_dir(&root) {
        let day = Duration::from_secs(24 * 60 * 60);
        for entry in entries.flatten() {
            let old = entry
                .metadata()
                .and_then(|data| data.modified())
                .ok()
                .and_then(|time| SystemTime::now().duration_since(time).ok())
                .is_some_and(|age| age > day);
            if old {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
    let folder = root.join(std::process::id().to_string());
    fs::create_dir_all(&folder)?;
    cache.folder = Some(folder.clone());
    Ok(folder)
}

/// Where a member's copy goes: a folder per member keeps its file name, so
/// the extension still picks the decoder.
fn target(folder: &Path, member: &Path) -> PathBuf {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    key(member).hash(&mut hasher);
    let name = member
        .file_name()
        .map_or_else(|| "track".into(), |name| name.to_owned());
    folder.join(format!("{:016x}", hasher.finish())).join(name)
}

fn lookup(member: &Path) -> Option<PathBuf> {
    let mut cache = cache().lock().ok()?;
    cache.clock += 1;
    let clock = cache.clock;
    let entry = cache.files.get_mut(&key(member))?;
    entry.used = clock;
    entry.file.is_file().then(|| entry.file.clone())
}

fn remember(member: &Path, file: PathBuf, size: u64) {
    let Ok(mut cache) = cache().lock() else {
        return;
    };
    cache.clock += 1;
    let used = cache.clock;
    cache.files.insert(key(member), Cached { file, size, used });
    let mut total: u64 = cache.files.values().map(|entry| entry.size).sum();
    while total > CACHE_LIMIT && cache.files.len() > 1 {
        let Some(oldest) = cache
            .files
            .iter()
            .filter(|(_, entry)| entry.used != used)
            .min_by_key(|(_, entry)| entry.used)
            .map(|(key, _)| key.clone())
        else {
            break;
        };
        if let Some(entry) = cache.files.remove(&oldest) {
            total -= entry.size;
            let _ = fs::remove_file(&entry.file);
            if let Some(parent) = entry.file.parent() {
                let _ = fs::remove_dir(parent);
            }
        }
    }
}

fn write(reader: &mut dyn Read, file: &Path) -> io::Result<u64> {
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)?;
    }
    let partial = file.with_extension("partial");
    let mut out = io::BufWriter::new(File::create(&partial)?);
    let size = io::copy(reader, &mut out)?;
    out.flush()?;
    drop(out);
    fs::rename(&partial, file)?;
    Ok(size)
}

/// A file on disk with the member's bytes, extracting it when needed. Paths
/// outside archives come back unchanged. Touches the disk: never call it on
/// the UI thread.
pub fn local(path: &Path) -> Result<PathBuf, String> {
    let Some((archive, name)) = split(path) else {
        return Ok(path.to_path_buf());
    };
    if !enabled() {
        return Err("Playing files inside archives is turned off in Settings → Playback".into());
    }
    if let Some(file) = lookup(path) {
        return Ok(file);
    }
    let (lock, folder) = {
        let mut cache = cache().lock().map_err(|_| "Archive cache is unavailable")?;
        let folder = folder(&mut cache).map_err(|error| error.to_string())?;
        let lock = cache
            .busy
            .entry(key(archive))
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone();
        (lock, folder)
    };
    let _guard = lock.lock().map_err(|_| "Archive cache is unavailable")?;
    // Another thread may have extracted it while this one waited.
    if let Some(file) = lookup(path) {
        return Ok(file);
    }
    match kind_of(archive) {
        Some("zip") => extract_zip(archive, &name, path, &folder)?,
        Some(_) => extract_7z(archive, &name, &folder)?,
        None => return Err("Not a ZIP or 7z archive".into()),
    }
    lookup(path).ok_or_else(|| format!("{name} is not in {}", archive.display()))
}

fn extract_zip(archive: &Path, name: &str, member: &Path, folder: &Path) -> Result<(), String> {
    let file = File::open(archive).map_err(|error| error.to_string())?;
    let mut zip = zip::ZipArchive::new(file).map_err(|error| error.to_string())?;
    let Some(index) = (0..zip.len()).find(|&index| {
        zip.name_for_index(index)
            .and_then(Result::ok)
            .is_some_and(|entry| same_name(&entry, name))
    }) else {
        return Ok(());
    };
    let mut entry = zip.by_index(index).map_err(|error| error.to_string())?;
    let target = target(folder, member);
    let size = write(&mut entry, &target).map_err(|error| error.to_string())?;
    remember(member, target, size);
    Ok(())
}

fn extract_7z(archive: &Path, name: &str, folder: &Path) -> Result<(), String> {
    use sevenz_rust2::{ArchiveReader, EntryDecision, Password};
    let mut reader =
        ArchiveReader::open(archive, Password::empty()).map_err(|error| error.to_string())?;
    let mut found = false;
    let mut ahead = 0u64;
    let mut failure = None;
    let result = reader.for_each_entries_with_decision(|entry, data| {
        if entry.is_directory() {
            return Ok(EntryDecision::Continue);
        }
        let entry_name = entry.name();
        let path = entry_name
            .split(['/', '\\'])
            .fold(archive.to_path_buf(), |path, part| path.join(part));
        let asked = same_name(entry_name, name);
        let extra = !asked
            && ahead.saturating_add(entry.size()) <= SEVEN_ZIP_AHEAD
            && safe(entry_name)
            && wanted(entry_name)
            && lookup(&path).is_none();
        if asked || extra {
            let file = target(folder, &path);
            match write(data, &file) {
                Ok(size) => {
                    remember(&path, file, size);
                    if asked {
                        found = true;
                    } else {
                        ahead += size;
                    }
                }
                Err(error) if asked => {
                    failure = Some(error.to_string());
                    return Ok(EntryDecision::Stop);
                }
                Err(_) => {}
            }
        }
        Ok(if found && ahead >= SEVEN_ZIP_AHEAD {
            EntryDecision::Stop
        } else {
            EntryDecision::Continue
        })
    });
    if let Some(error) = failure {
        return Err(error);
    }
    if !found {
        result.map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Windows path rules: drive letters, backslashes, case-insensitive names.
    #[cfg(windows)]
    #[test]
    fn splits_paths_inside_archives() {
        let path = Path::new(r"C:\Music\Album.ZIP\CD1\01 Song.flac");
        let (archive, name) = split(path).unwrap();
        assert_eq!(archive, Path::new(r"C:\Music\Album.ZIP"));
        assert_eq!(name, "CD1/01 Song.flac");
        assert!(split(Path::new(r"C:\Music\Album.zip")).is_none());
        assert!(split(Path::new(r"C:\Music\01 Song.flac")).is_none());
        let (archive, name) = split(Path::new(r"C:\Music\a.7z\x.mp3")).unwrap();
        assert_eq!(archive, Path::new(r"C:\Music\a.7z"));
        assert_eq!(name, "x.mp3");
    }

    #[test]
    fn unsafe_member_names_are_ignored() {
        assert!(safe("CD1/01.flac"));
        assert!(!safe("../evil.flac"));
        assert!(!safe("/abs.flac"));
        assert!(!safe("C:/abs.flac"));
    }

    #[test]
    fn plays_from_a_zip() -> Result<(), String> {
        let folder = tempfile::tempdir().map_err(|error| error.to_string())?;
        let archive = folder.path().join("album.zip");
        {
            let file = File::create(&archive).map_err(|error| error.to_string())?;
            let mut zip = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            zip.start_file("B/02 two.mp3", options)
                .map_err(|error| error.to_string())?;
            zip.write_all(b"second")
                .map_err(|error| error.to_string())?;
            zip.start_file("A/10 ten.flac", options)
                .map_err(|error| error.to_string())?;
            zip.write_all(b"tenth").map_err(|error| error.to_string())?;
            zip.start_file("cover.jpg", options)
                .map_err(|error| error.to_string())?;
            zip.write_all(b"image").map_err(|error| error.to_string())?;
            zip.finish().map_err(|error| error.to_string())?;
        }
        set_enabled(true);
        let members = entries(&archive)?;
        assert_eq!(
            members,
            vec![
                archive.join("A").join("10 ten.flac"),
                archive.join("B").join("02 two.mp3")
            ]
        );
        let copy = local(&members[1])?;
        assert_eq!(
            fs::read(&copy).map_err(|error| error.to_string())?,
            b"second"
        );
        assert_eq!(copy.file_name().unwrap(), "02 two.mp3");
        assert!(local(&archive.join("missing.flac")).is_err());
        Ok(())
    }

    #[test]
    fn plays_from_a_7z() -> Result<(), String> {
        let folder = tempfile::tempdir().map_err(|error| error.to_string())?;
        let source = folder.path().join("source");
        fs::create_dir_all(source.join("CD1")).map_err(|error| error.to_string())?;
        fs::write(source.join("CD1").join("01 one.flac"), b"first").map_err(|e| e.to_string())?;
        fs::write(source.join("CD1").join("02 two.flac"), b"second").map_err(|e| e.to_string())?;
        let archive = folder.path().join("album.7z");
        sevenz_rust2::compress_to_path(&source, &archive).map_err(|error| error.to_string())?;
        set_enabled(true);
        let members = entries(&archive)?;
        assert_eq!(members.len(), 2);
        let copy = local(&members[1])?;
        assert_eq!(
            fs::read(&copy).map_err(|error| error.to_string())?,
            b"second"
        );
        // The other track came out in the same pass.
        assert!(lookup(&members[0]).is_some());
        Ok(())
    }
}

/// End-to-end check on real files: `M15_MUSIC=<folder> cargo test -- --ignored
/// archive_end_to_end`. The folder holds `Zip Album.zip`, `7z Album.7z` with
/// FLAC files and `Tone TTA.tta`; FFmpeg must be on PATH.
#[cfg(test)]
mod end_to_end {
    use std::path::PathBuf;

    #[test]
    #[ignore]
    fn archive_end_to_end() -> Result<(), String> {
        let folder = PathBuf::from(std::env::var("M15_MUSIC").map_err(|error| error.to_string())?);
        super::set_enabled(true);
        let tools = crate::convert::Tools::locate(&Default::default());
        let ffmpeg = tools
            .get(crate::convert::Tool::Ffmpeg)
            .map(|path| path.to_path_buf());
        crate::audio::ffmpeg::configure(true, ffmpeg);
        let (tracks, skipped) = crate::library::collect(vec![folder.clone()]);
        assert_eq!(skipped, 0);
        for track in &tracks {
            let info = crate::library::TrackInfo::read(track);
            let mut source = crate::audio::decoder::Source::open(track)?;
            let mut scratch = None;
            let mut frames = 0;
            while let Some(samples) = source.next::<f32>(&mut scratch)? {
                frames += samples.len() / usize::from(source.info.channels);
            }
            println!(
                "{} | {} | {} | {:?} | {frames} frames",
                track.strip_prefix(&folder).unwrap().display(),
                info.title,
                info.album,
                info.duration
            );
            assert!(info.duration.is_some());
            assert!(frames > 44100 * 19);
        }
        assert!(tracks.len() >= 6, "{tracks:?}");
        Ok(())
    }
}
