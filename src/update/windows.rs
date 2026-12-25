use crate::digest;
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::Command,
};
use windows::Win32::{
    Foundation::{CloseHandle, WAIT_OBJECT_0},
    System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
};

const PREFIX: &str = ".rust-player-update-";
const CLEANUP: &str = "RUST_PLAYER_FINISHED_UPDATE";

pub(super) fn helper(current: &Path) -> io::Result<tempfile::TempPath> {
    let dir = current
        .parent()
        .ok_or_else(|| io::Error::other("Missing install folder"))?;
    let mut copy = tempfile::Builder::new()
        .prefix(PREFIX)
        .rand_bytes(16)
        .suffix(".exe")
        .tempfile_in(dir)?;
    io::copy(&mut fs::File::open(current)?, &mut copy)?;
    copy.as_file().sync_all()?;
    Ok(copy.into_temp_path())
}

fn is_helper(name: &str) -> bool {
    name.strip_prefix(PREFIX)
        .and_then(|n| n.strip_suffix(".exe"))
        .is_some_and(|id| id.len() == 16 && id.bytes().all(|c| c.is_ascii_alphanumeric()))
}

pub(crate) fn startup() {
    if env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--internal-update")) {
        run();
        std::process::exit(0);
    }
    // A background install does not spawn the new player. Pick up its
    // generated helper name on the next normal launch instead.
    let cleanup = env::var(CLEANUP).ok().or_else(|| {
        let marker = env::current_exe()
            .ok()?
            .with_extension("exe.update-cleanup");
        let name = fs::read_to_string(&marker).ok()?;
        if !is_helper(&name) {
            return None;
        }
        let _ = fs::remove_file(marker);
        Some(name)
    });
    // Only remove a generated sibling, never an arbitrary path passed by the caller.
    if let (Some(name), Ok(current)) = (cleanup, env::current_exe())
        && is_helper(&name)
        && current.file_name() != Some(name.as_ref())
    {
        let path = current.with_file_name(name);
        let _ = std::thread::Builder::new()
            .name("update-cleanup".into())
            .spawn(move || {
                for _ in 0..50 {
                    match fs::remove_file(&path) {
                        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                            std::thread::sleep(std::time::Duration::from_millis(100))
                        }
                        _ => break,
                    }
                }
            });
    }
}

fn arg(key: &str) -> io::Result<std::ffi::OsString> {
    env::args_os()
        .skip_while(|v| v != key)
        .nth(1)
        .ok_or_else(|| io::Error::other("Missing update argument"))
}
fn replace() -> Result<(), Box<dyn std::error::Error>> {
    let exe = env::current_exe()?;
    if !exe
        .file_name()
        .and_then(|s| s.to_str())
        .is_some_and(is_helper)
    {
        return Err("Invalid updater instance".into());
    }
    let source = PathBuf::from(arg("--source")?);
    let target = PathBuf::from(arg("--target")?);
    let proof = arg("--proof")?;
    let expected = super::verify_proof(proof.to_str().ok_or("Invalid update proof")?)?;
    let pid: u32 = arg("--wait-pid")?.to_string_lossy().parse()?;
    if !target
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
        || target.canonicalize()? == exe.canonicalize()?
        || source.canonicalize()? == target.canonicalize()?
    {
        return Err("Invalid update target".into());
    }
    let dir = target.parent().ok_or("Missing install folder")?;
    if dir.canonicalize()?
        != env::current_exe()?
            .parent()
            .ok_or("Missing updater folder")?
            .canonicalize()?
    {
        return Err("Install folder does not match the updater".into());
    }
    let mut staged = tempfile::NamedTempFile::new_in(dir).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("Cannot stage update. Check write access to the player folder. {error}"),
        )
    })?;
    // Verify while copying: a wrong digest discards the staged file instead
    // of reading the installer twice.
    digest::copy_verified(fs::File::open(&source)?, &mut staged, expected)?;
    staged.as_file().sync_all()?;
    unsafe {
        match OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            Ok(handle) => {
                let result = WaitForSingleObject(handle, 90_000);
                CloseHandle(handle)?;
                if result != WAIT_OBJECT_0 {
                    return Err("Player is still running".into());
                }
            }
            Err(e) if e.code().0 as u32 == 0x80070057 => (),
            Err(e) => return Err(e.into()),
        }
    }
    if env::args_os().nth(2).as_deref() == Some(std::ffi::OsStr::new("--no-restart")) {
        install_on_exit(staged, &target, &exe)?;
    } else {
        install(staged, &target)?;
    }
    // The new player is already installed. A stale staged file is
    // cosmetic; failing the whole update here would misreport success.
    let _ = fs::remove_file(source);
    Ok(())
}

fn install_on_exit(staged: tempfile::NamedTempFile, target: &Path, exe: &Path) -> io::Result<()> {
    use std::io::Write;
    let marker = target.with_extension("exe.update-cleanup");
    let name = exe
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| is_helper(n))
        .ok_or_else(|| io::Error::other("Invalid helper name"))?;
    // Keep a marker even if replacement fails so the temporary helper can
    // be removed on the next launch. Never overwrite an unrelated file.
    if let Ok(mut file) = fs::File::create_new(marker) {
        file.write_all(name.as_bytes())?;
    }
    replace_target(staged, target)?;
    Ok(())
}

fn replace_target(mut staged: tempfile::NamedTempFile, target: &Path) -> io::Result<()> {
    // Readers without FILE_SHARE_DELETE can briefly block MoveFileExW.
    // Retry the same verified file, never delete the installed version.
    let mut delays = [25, 50, 100, 200, 400, 800].into_iter();
    loop {
        let error = match staged.persist(target) {
            Ok(_) => return Ok(()),
            Err(error) => error,
        };
        if matches!(error.error.raw_os_error(), Some(5 | 32 | 33))
            && let Some(delay) = delays.next()
            && target
                .metadata()
                .is_ok_and(|m| m.is_file() && !m.permissions().readonly())
        {
            staged = error.file;
            std::thread::sleep(std::time::Duration::from_millis(delay));
            continue;
        }
        let kind = error.error.kind();
        return Err(io::Error::new(
            kind,
            format!(
                "Could not replace the player. Close other instances and check write access. {}",
                error.error
            ),
        ));
    }
}

fn install(staged: tempfile::NamedTempFile, target: &Path) -> io::Result<()> {
    let mut backup = tempfile::NamedTempFile::new_in(
        target
            .parent()
            .ok_or_else(|| io::Error::other("Missing folder"))?,
    )?;
    io::copy(&mut fs::File::open(target)?, &mut backup)?;
    backup.as_file().sync_all()?;
    let exe = env::current_exe()?;
    replace_target(staged, target)?;
    if let Err(error) = Command::new(target)
        .env(CLEANUP, exe.file_name().unwrap_or_default())
        .spawn()
    {
        if let Err(restore) = backup.persist(target) {
            // On a sharing violation never let TempPath delete the last good copy.
            let mut original = restore.file.into_temp_path();
            original.disable_cleanup(true);
            return Err(io::Error::other(format!(
                "Restart failed ({error}). Restore the previous player from {}",
                original.display()
            )));
        }
        return Err(error);
    }
    Ok(())
}

fn run() {
    if let Err(error) = replace() {
        rfd::MessageDialog::new()
            .set_title("Rust Player update")
            .set_description(error.to_string())
            .show();
        std::process::exit(1);
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn only_generated_siblings_can_be_cleaned_up() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let exe = dir.path().join("player.exe");
        fs::write(&exe, b"player")?;
        let copy = helper(&exe)?;
        assert_eq!(fs::read(&copy)?, b"player");
        let name = copy.file_name().unwrap().to_str().unwrap();
        assert!(is_helper(name));
        assert!(!is_helper(&format!("../{name}")));
        assert!(!is_helper("player.exe"));
        Ok(())
    }

    #[test]
    fn background_install_replaces_without_launching() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let target = dir.path().join("player.exe");
        fs::write(&target, b"old")?;
        let copy = helper(&target)?;
        let mut staged = tempfile::NamedTempFile::new_in(dir.path())?;
        staged.write_all(b"new")?;
        install_on_exit(staged, &target, &copy)?;
        assert_eq!(fs::read(&target)?, b"new");
        assert_eq!(
            fs::read_to_string(target.with_extension("exe.update-cleanup"))?,
            copy.file_name().unwrap().to_str().unwrap()
        );
        Ok(())
    }

    #[test]
    fn locked_executable_keeps_old_bytes() -> io::Result<()> {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir()?;
        let target = dir.path().join("player.exe");
        fs::write(&target, b"previous")?;
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&target)?;
        let mut staged = tempfile::NamedTempFile::new_in(dir.path())?;
        staged.write_all(b"new")?;
        let tmp = staged.path().to_owned();
        assert!(replace_target(staged, &target).is_err());
        assert!(!tmp.exists());
        drop(lock);
        assert_eq!(fs::read(target)?, b"previous");
        Ok(())
    }

    #[test]
    fn short_lived_reader_allows_verified_install() -> io::Result<()> {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir()?;
        let target = dir.path().join("player.exe");
        fs::write(&target, b"previous")?;
        let reader = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&target)?;
        let mut staged = tempfile::NamedTempFile::new_in(dir.path())?;
        staged.write_all(b"verified")?;
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(80));
            drop(reader);
        });
        let result = replace_target(staged, &target);
        release.join().unwrap();
        result?;
        assert_eq!(fs::read(target)?, b"verified");
        Ok(())
    }

    #[test]
    fn read_only_target_is_preserved() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let target = dir.path().join("player.exe");
        fs::write(&target, b"previous")?;
        let original = target.metadata()?.permissions();
        let mut perms = original.clone();
        perms.set_readonly(true);
        fs::set_permissions(&target, perms)?;
        let staged = tempfile::NamedTempFile::new_in(dir.path())?;
        let result = replace_target(staged, &target);
        fs::set_permissions(&target, original)?;
        assert!(result.unwrap_err().to_string().contains("write access"));
        assert_eq!(fs::read(&target)?, b"previous");
        Ok(())
    }

    #[test]
    fn restart_failure_restores_previous_executable() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let target = dir.path().join("player.exe");
        fs::write(&target, b"previous version")?;
        let mut staged = tempfile::NamedTempFile::new_in(dir.path())?;
        staged.write_all(b"invalid executable")?;
        assert!(install(staged, &target).is_err());
        assert_eq!(fs::read(&target)?, b"previous version");
        Ok(())
    }
}
