#[cfg(windows)]
pub(crate) mod windows;
use crate::artwork;
use base64::{Engine, engine::general_purpose::STANDARD};
use eframe::egui;
use serde::Deserialize;
use std::{
    io::Read,
    path::PathBuf,
    process::Command,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};

const RELEASE_API: &str = "https://api.github.com/repos/AikasAcc/rust-player/releases/latest";
const MAX_INSTALLER_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub page_url: String,
    download_url: String,
    sha256: String,
}

#[derive(Default)]
pub enum State {
    #[default]
    Idle,
    Checking(Receiver<Result<Option<Release>, String>>),
    UpToDate,
    Available(Release),
    Downloading(Receiver<Result<(tempfile::TempPath, String), String>>),
    Ready((tempfile::TempPath, String)),
    Installing,
    Failed(String),
}

#[derive(Default)]
pub struct Controls {
    pub version: Option<String>,
    pub restart_requested: bool,
}

impl Controls {
    pub fn visible(&self, state: &State, library: &crate::Library) -> bool {
        library.show_update_button
            && self
                .version
                .as_deref()
                .is_some_and(|version| library.dismissed_update.as_deref() != Some(version))
            && matches!(
                state,
                State::Available(_) | State::Downloading(_) | State::Ready(_)
            )
    }
}

impl crate::Player {
    pub(crate) fn update_now(&mut self, ctx: &egui::Context) {
        if crate::paths::appimage().is_some() {
            ctx.open_url(egui::OpenUrl::new_tab(
                "https://github.com/AikasAcc/rust-player/releases/latest",
            ));
            return;
        }
        match self.updater {
            State::Available(_) | State::Downloading(_) => {
                self.update_controls.restart_requested = true;
                self.updater.download(ctx);
            }
            State::Ready(_) => {
                self.update_controls.restart_requested = false;
                match self.updater.install(true) {
                    Ok(()) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                    Err(error) => self.status = error,
                }
            }
            _ => {}
        }
    }

    pub(crate) fn poll_updates(&mut self, ctx: &egui::Context) {
        let pending = matches!(self.updater, State::Downloading(_));
        self.updater.poll(ctx);
        match &self.updater {
            State::Available(release) => {
                if self.update_controls.version.as_ref() != Some(&release.version) {
                    self.update_controls.version = Some(release.version.clone());
                }
                if self.library.auto_install_enabled() && !crate::credentials::sandboxed() {
                    self.updater.download(ctx);
                }
            }
            State::Ready(_) if self.update_controls.restart_requested => self.update_now(ctx),
            State::Failed(error) => {
                if pending {
                    self.status = error.clone();
                }
                self.update_controls.restart_requested = false;
            }
            _ => {}
        }
    }
}

impl crate::Library {
    pub fn auto_install_enabled(&self) -> bool {
        self.check_for_updates && self.automatic_updates && crate::paths::appimage().is_none()
    }
}

#[derive(Deserialize)]
struct ApiRelease {
    tag_name: String,
    html_url: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<ApiAsset>,
}

#[derive(Deserialize)]
struct ApiAsset {
    name: String,
    browser_download_url: String,
    digest: Option<String>,
}

impl State {
    pub fn check(&mut self, ctx: &egui::Context, current: &str) {
        if matches!(
            self,
            Self::Checking(_) | Self::Downloading(_) | Self::Ready(_) | Self::Installing
        ) {
            return;
        }
        let (sender, receiver) = mpsc::channel();
        let current = current.to_owned();
        let repaint = ctx.clone();
        thread::spawn(move || {
            let _ = sender.send(fetch_release(&current));
            repaint.request_repaint();
        });
        *self = Self::Checking(receiver);
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        let next = match self {
            Self::Checking(receiver) => {
                received(receiver, "Update check").map(|result| match result {
                    Ok(Some(release)) => Self::Available(release),
                    Ok(None) => Self::UpToDate,
                    Err(error) => Self::Failed(error),
                })
            }
            Self::Downloading(receiver) => {
                received(receiver, "Update download").map(|result| match result {
                    Ok(path) => Self::Ready(path),
                    Err(error) => Self::Failed(error),
                })
            }
            _ => None,
        };
        if let Some(next) = next {
            *self = next;
            ctx.request_repaint();
        }
    }

    pub fn download(&mut self, ctx: &egui::Context) {
        let Self::Available(release) = self else {
            return;
        };
        let release = release.clone();
        let (sender, receiver) = mpsc::channel();
        let repaint = ctx.clone();
        thread::spawn(move || {
            let _ = sender.send(download_release(&release));
            repaint.request_repaint();
        });
        *self = Self::Downloading(receiver);
    }

    /// Linux allows replacing a running program: the new binary is verified
    /// again and swapped in with a rename. Only manual installs relaunch.
    #[cfg(not(windows))]
    pub fn install(&mut self, restart: bool) -> Result<(), String> {
        let result = (|| -> Result<(), String> {
            let current = std::env::current_exe().map_err(|error| error.to_string())?;
            let (staged, proof) = staged_download(self)?;
            let installed =
                verify_proof(&proof).and_then(|digest| install_binary(&staged, digest, &current));
            let _ = std::fs::remove_file(&staged);
            installed?;
            if restart {
                Command::new(&current)
                    .spawn()
                    .map_err(|error| format!("Updated, but could not restart: {error}"))?;
            }
            Ok(())
        })();
        *self = match &result {
            Ok(()) => State::Installing,
            Err(error) => State::Failed(error.clone()),
        };
        result
    }

    #[cfg(windows)]
    pub fn install(&mut self, restart: bool) -> Result<(), String> {
        let current = std::env::current_exe().map_err(|error| error.to_string())?;
        if !matches!(self, State::Ready(_)) {
            return Err("No verified update is ready to install.".into());
        }
        let mut updater = windows::helper(&current).map_err(|e| {
            format!("Cannot prepare update in the player folder. Check write access. {e}")
        })?;
        // The child must never see a path that this process can delete while
        // it is reading. Persist the verified download before spawning it.
        let (staged, proof) = staged_download(self)?;
        let started = Command::new(&updater)
            .arg("--internal-update")
            .args((!restart).then_some("--no-restart"))
            .arg("--wait-pid")
            .arg(std::process::id().to_string())
            .arg("--source")
            .arg(&staged)
            .arg("--proof")
            .arg(&proof)
            .arg("--target")
            .arg(&current)
            .spawn();
        if let Err(error) = started {
            let _ = std::fs::remove_file(&staged);
            let message = format!("Could not start the updater: {error}");
            *self = State::Failed(message.clone());
            return Err(message);
        }
        updater.disable_cleanup(true);
        // The child now owns the staged file. A second click must not try to
        // hand it over again while the updater is already replacing the player.
        *self = State::Installing;
        Ok(())
    }
}

/// Move the staged file out of the state machine and make it persistent. The
/// updater takes over ownership only after this succeeds.
fn staged_download(state: &mut State) -> Result<(PathBuf, String), String> {
    if !matches!(state, State::Ready(_)) {
        return Err("No verified update is ready to install.".into());
    }
    let State::Ready((download, digest)) = std::mem::take(state) else {
        return Err("No verified update is ready to install.".into());
    };
    match download.keep() {
        Ok(path) => Ok((path, digest)),
        Err(error) => {
            // The TempPath is already consumed here. Leave a visible reason
            // in the UI instead of silently falling back to Idle.
            let message = format!("Could not persist the downloaded update: {error}");
            *state = State::Failed(message.clone());
            Err(message)
        }
    }
}

/// Copies the verified download next to `target` and renames it over the
/// running binary, so a failure at any step leaves the old one in place.
#[cfg(not(windows))]
fn install_binary(
    staged: &std::path::Path,
    digest: &str,
    target: &std::path::Path,
) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let folder = target.parent().ok_or("Missing install folder")?;
    let mut copy = tempfile::NamedTempFile::new_in(folder)
        .map_err(|error| format!("Cannot write to {}: {error}", folder.display()))?;
    let source = std::fs::File::open(staged).map_err(|error| error.to_string())?;
    crate::digest::copy_verified(source, &mut copy, digest)?;
    copy.as_file()
        .set_permissions(std::fs::Permissions::from_mode(0o755))
        .map_err(|error| error.to_string())?;
    copy.as_file()
        .sync_all()
        .map_err(|error| error.to_string())?;
    copy.persist(target)
        .map_err(|error| format!("Could not replace the program: {}", error.error))?;
    Ok(())
}

/// The release asset this build installs.
fn asset_name(tag: &str) -> String {
    let version = tag.trim_start_matches('v');
    if cfg!(windows) {
        format!("Rust-Player-v{version}-Windows-x64.exe")
    } else {
        format!("Rust-Player-v{version}-linux-x86_64")
    }
}

fn fetch_release(current: &str) -> Result<Option<Release>, String> {
    let mut response = artwork::https_agent_with_timeout(std::time::Duration::from_secs(20))
        .get(RELEASE_API)
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", "Rust-Player-Updater")
        .call()
        .map_err(|error| format!("Update check failed: {error}"))?;
    let release: ApiRelease = response
        .body_mut()
        .read_json()
        .map_err(|error| format!("Could not read the update response: {error}"))?;
    release_from(release, current)
}

/// Pure validation of the GitHub response, kept separate from network I/O so
/// the asset name, URL and digest checks can be regression-tested offline.
fn release_from(release: ApiRelease, current: &str) -> Result<Option<Release>, String> {
    if release.draft || release.prerelease || !newer(&release.tag_name, current) {
        return Ok(None);
    }
    let expected = asset_name(&release.tag_name);
    let asset = release
        .assets
        .into_iter()
        .find(|asset| asset.name == expected)
        .ok_or_else(|| {
            format!(
                "Release {} has no update for this system ({expected}).",
                release.tag_name
            )
        })?;
    if asset.browser_download_url
        != format!(
            "https://github.com/AikasAcc/rust-player/releases/download/{}/{}",
            release.tag_name, expected
        )
    {
        return Err("Unexpected GitHub asset URL.".into());
    }
    let sha256 = asset
        .digest
        .as_deref()
        .and_then(|digest| digest.strip_prefix("sha256:"))
        .filter(|digest| digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or_else(|| "The release does not provide a usable SHA-256 digest.".to_owned())?;
    Ok(Some(Release {
        version: release.tag_name,
        page_url: release.html_url,
        download_url: asset.browser_download_url,
        sha256: sha256.to_ascii_lowercase(),
    }))
}

fn trusted_key(pem: &str) -> Result<[u8; 32], String> {
    let error =
        || "Update installation disabled: no valid Ed25519 release key configured.".to_owned();
    let body = pem
        .trim()
        .strip_prefix("-----BEGIN PUBLIC KEY-----")
        .and_then(|v| v.strip_suffix("-----END PUBLIC KEY-----"))
        .ok_or_else(error)?;
    let der = STANDARD
        .decode(body.split_whitespace().collect::<String>())
        .map_err(|_| error())?;
    der.strip_prefix(&[0x30, 0x2a, 0x30, 5, 6, 3, 0x2b, 0x65, 0x70, 3, 0x21, 0])
        .and_then(|key| key.try_into().ok())
        .ok_or_else(error)
}

fn verify_proof(proof: &str) -> Result<&str, String> {
    verify_for(
        proof,
        &trusted_key(include_str!("update/public.pem"))?,
        env!("CARGO_PKG_VERSION"),
    )
}
fn verify_for<'a>(proof: &'a str, key: &[u8; 32], current: &str) -> Result<&'a str, String> {
    let invalid = || "Invalid or missing release signature.".to_owned();
    let (version, rest) = proof.split_once(':').ok_or_else(invalid)?;
    let (digest, signature) = rest.split_once(':').ok_or_else(invalid)?;
    if !newer(version, current)
        || digest.len() != 64
        || !digest.bytes().all(|b| b.is_ascii_hexdigit())
        || signature.len() != 88
    {
        return Err(invalid());
    }
    let bytes = STANDARD.decode(signature).map_err(|_| invalid())?;
    let message = format!("rust-player-update-v1\n{}\n{digest}\n", asset_name(version));
    check_signature(key, message.as_bytes(), &bytes)?;
    Ok(digest)
}
fn check_signature(key: &[u8; 32], message: &[u8], signature: &[u8]) -> Result<(), String> {
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key)
        .verify(message, signature)
        .map_err(|_| "Release signature verification failed.".to_owned())
}

fn download_release(release: &Release) -> Result<(tempfile::TempPath, String), String> {
    trusted_key(include_str!("update/public.pem"))?;
    let signature = artwork::https_agent_with_timeout(std::time::Duration::from_secs(20))
        .get(format!("{}.sig", release.download_url))
        .header("User-Agent", "Rust-Player-Updater")
        .call()
        .map_err(|e| format!("Release signature unavailable: {e}"))?
        .body_mut()
        .with_config()
        .limit(64)
        .read_to_vec()
        .map_err(|e| e.to_string())?;
    let proof = format!(
        "{}:{}:{}",
        release.version,
        release.sha256,
        STANDARD.encode(signature)
    );
    verify_proof(&proof)?;
    // Full release binaries can take minutes on a slow connection.
    let mut response = artwork::https_agent_with_timeout(std::time::Duration::from_secs(300))
        .get(&release.download_url)
        .header("Accept", "application/octet-stream")
        .header("User-Agent", "Rust-Player-Updater")
        .call()
        .map_err(|error| format!("Update download failed: {error}"))?;
    // ureq enforces the size limit while reading; hashing during the copy
    // avoids holding the whole installer (up to 256 MiB) in memory.
    let reader = response
        .body_mut()
        .with_config()
        .limit(MAX_INSTALLER_BYTES)
        .reader();
    let staged = stream_verified(reader, &release.sha256)?;
    Ok((staged, proof))
}

/// Copy a bounded reader to a temporary file while computing its digest. The
/// file is only handed to the updater after the digest matches.
fn stream_verified<R: Read>(reader: R, expected: &str) -> Result<tempfile::TempPath, String> {
    let mut file = tempfile::NamedTempFile::new().map_err(|e| e.to_string())?;
    crate::digest::copy_verified(reader, &mut file, expected)?;
    Ok(file.into_temp_path())
}

/// `try_recv().ok()` cannot distinguish "still running" from "worker died".
/// The latter must leave the Failed state, not spin forever in Checking.
fn received<T>(receiver: &Receiver<Result<T, String>>, task: &str) -> Option<Result<T, String>> {
    match receiver.try_recv() {
        Ok(result) => Some(result),
        Err(TryRecvError::Empty) => None,
        Err(TryRecvError::Disconnected) => Some(Err(format!("{task} stopped unexpectedly."))),
    }
}

fn newer(candidate: &str, current: &str) -> bool {
    /// `X.Y.Z` or `X.Y.Z-rcN`. A release candidate sorts before its stable
    /// version, so a preview build is offered the final release.
    fn version(value: &str) -> Option<([u32; 3], u32)> {
        let value = value.strip_prefix('v').unwrap_or(value);
        let (numbers, candidate) = match value.split_once('-') {
            Some((numbers, suffix)) => (numbers, suffix.strip_prefix("rc")?.parse().ok()?),
            None => (value, u32::MAX),
        };
        let parts = numbers
            .split('.')
            .map(str::parse::<u32>)
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        Some((parts.try_into().ok()?, candidate))
    }
    version(candidate)
        .zip(version(current))
        .is_some_and(|(a, b)| a > b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn a_streamed_download_is_staged_only_when_its_digest_matches() {
        let payload = b"abc".to_vec();
        let digest = "00".repeat(32);
        let expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

        let staged = stream_verified(Cursor::new(&payload), expected).unwrap();
        assert_eq!(std::fs::read(&staged).unwrap(), payload);
        std::fs::remove_file(&staged).unwrap();

        let error = stream_verified(Cursor::new(&payload), &digest).unwrap_err();
        assert!(error.contains("SHA-256"), "{error}");
    }

    #[test]
    fn interrupted_stream_is_never_an_install_candidate() {
        struct Disconnect;
        impl Read for Disconnect {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::ConnectionReset.into())
            }
        }
        let partial = Cursor::new(b"abc").chain(Disconnect);
        let expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(
            stream_verified(partial, expected)
                .unwrap_err()
                .contains("Could not read")
        );
    }

    #[test]
    fn rejects_unsigned_and_tampered_updates() {
        // Public verification data only, RFC 8032 section 7.1, test 1.
        let hex = |s: &str| {
            (0..s.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
                .collect::<Vec<_>>()
        };
        let key: [u8; 32] = hex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a")
            .try_into()
            .unwrap();
        let signature = hex(
            "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b",
        );
        assert!(check_signature(&key, b"", &signature).is_ok());
        assert!(check_signature(&key, b"changed", &signature).is_err());
        assert!(trusted_key("").is_err());
        let hash = "aa".repeat(32);
        assert!(verify_for(&hash, &key, "0.1.0").is_err());
        assert!(
            verify_for(
                &format!("v1.0.0:{hash}:{}", STANDARD.encode(signature)),
                &key,
                "0.1.0"
            )
            .is_err()
        );
    }
    #[test]
    fn compares_release_versions() {
        assert!(newer("v0.4.2", "0.4.1"));
        assert!(!newer("v0.4.1", "0.4.1"));
        assert!(newer("v0.10.0", "0.9.0"));
        assert!(newer("v0.10.0", "0.10.0-rc1"));
        assert!(newer("v0.10.0-rc2", "0.10.0-rc1"));
        assert!(!newer("v0.10.0-rc1", "0.10.0"));
        assert!(!newer("v0.10.0-beta", "0.9.0"));
    }

    fn api(digest: Option<&str>, name: &str, url: &str) -> ApiRelease {
        ApiRelease {
            tag_name: "v0.7.0".into(),
            html_url: "https://github.com/AikasAcc/rust-player/releases/tag/v0.7.0".into(),
            draft: false,
            prerelease: false,
            assets: vec![ApiAsset {
                name: name.into(),
                browser_download_url: url.into(),
                digest: digest.map(str::to_owned),
            }],
        }
    }

    #[test]
    fn header_hides_one_version_and_arms_only_one_restart() {
        let mut test = crate::ui_tests::TestPlayer::new();
        assert!(!test.has("Update"));
        let mut release = release_from(valid_api(), "0.6.0").unwrap().unwrap();
        test.player().updater = State::Available(release.clone());
        test.settle();
        assert!(test.has("Update"));
        test.click("×");
        assert!(!test.has("Update"));
        assert_eq!(
            test.player().library.dismissed_update.as_deref(),
            Some("v0.7.0")
        );
        release.version = "v0.8.0".into();
        test.player().updater = State::Available(release);
        test.settle();
        assert!(test.has("Update"));
        test.player().library.show_update_button = false;
        test.settle();
        assert!(!test.has("Update"));
        test.player().library.show_update_button = true;
        let (sender, receiver) = mpsc::channel();
        test.player().updater = State::Downloading(receiver);
        test.settle();
        test.click("Update");
        assert!(test.player().update_controls.restart_requested);
        sender.send(Err("Test failure".into())).unwrap();
        test.settle();
        assert!(!test.player().update_controls.restart_requested);
        assert!(!test.has("Update"));
    }

    #[test]
    fn update_preferences_preserve_legacy_opt_out() {
        let mut library: crate::Library =
            serde_json::from_str(r#"{"check_for_updates":false}"#).unwrap();
        assert!(!library.auto_install_enabled());
        assert!(library.show_update_button);
        library.check_for_updates = true;
        assert!(library.auto_install_enabled());
        library.automatic_updates = false;
        library.show_update_button = false;
        let saved: crate::Library =
            serde_json::from_slice(&serde_json::to_vec(&library).unwrap()).unwrap();
        assert!(!saved.auto_install_enabled());
        assert!(!saved.show_update_button);
    }

    fn expected_url() -> String {
        format!(
            "https://github.com/AikasAcc/rust-player/releases/download/v0.7.0/{}",
            asset_name("v0.7.0")
        )
    }

    fn valid_api() -> ApiRelease {
        api(
            Some("sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"),
            &asset_name("v0.7.0"),
            &expected_url(),
        )
    }

    #[test]
    fn each_system_installs_its_own_asset() {
        let name = asset_name("v0.7.0");
        if cfg!(windows) {
            assert_eq!(name, "Rust-Player-v0.7.0-Windows-x64.exe");
        } else {
            assert_eq!(name, "Rust-Player-v0.7.0-linux-x86_64");
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn linux_install_swaps_in_the_verified_binary_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("rust-player");
        std::fs::write(&target, b"old").unwrap();
        let staged = dir.path().join("download");
        std::fs::write(&staged, b"abc").unwrap();
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(install_binary(&staged, &"00".repeat(32), &target).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"old");
        install_binary(&staged, abc, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"abc");
        let mode = std::fs::metadata(&target).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
    }

    #[test]
    fn a_valid_release_is_accepted_with_a_normalized_digest() {
        let release = release_from(valid_api(), "0.6.0").unwrap().unwrap();
        assert_eq!(release.version, "v0.7.0");
        assert_eq!(
            release.sha256,
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
        );
        assert!(release.download_url.ends_with(&asset_name("v0.7.0")));
    }

    #[test]
    fn drafts_prereleases_and_older_tags_are_skipped() {
        let mut candidate = valid_api();
        candidate.draft = true;
        assert!(release_from(candidate, "0.6.0").unwrap().is_none());
        let mut candidate = valid_api();
        candidate.prerelease = true;
        assert!(release_from(candidate, "0.6.0").unwrap().is_none());
        assert!(release_from(valid_api(), "0.7.0").unwrap().is_none());
    }

    #[test]
    fn wrong_asset_name_url_or_digest_is_rejected() {
        let expected_name = &asset_name("v0.7.0");
        let expected_url = &expected_url();
        let candidate = api(None, "wrong.exe", expected_url);
        assert!(
            release_from(candidate, "0.6.0")
                .unwrap_err()
                .contains("has no update for this system")
        );
        let candidate = api(None, expected_name, "https://evil.example/update.exe");
        assert!(
            release_from(candidate, "0.6.0")
                .unwrap_err()
                .contains("URL")
        );
        for digest in [
            None,
            Some("deadbeef"),
            Some("sha256:zz00000000000000000000000000000000000000000000000000000000000000"),
        ] {
            let candidate = api(digest, expected_name, expected_url);
            assert!(
                release_from(candidate, "0.6.0")
                    .unwrap_err()
                    .contains("SHA-256")
            );
        }
    }

    #[test]
    fn a_staged_download_survives_the_state_transition() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let path = file.path().to_path_buf();
        let mut state = State::Ready((file.into_temp_path(), "digest".into()));
        let (staged, digest) = staged_download(&mut state).unwrap();
        assert_eq!(staged, path);
        assert_eq!(digest, "digest");
        assert!(staged.is_file(), "the updater's source must not vanish");
        assert!(matches!(state, State::Idle));
        std::fs::remove_file(staged).unwrap();

        let mut idle = State::Idle;
        assert!(staged_download(&mut idle).is_err());
    }

    #[test]
    fn a_second_install_cannot_reuse_the_staged_download() {
        let ctx = egui::Context::default();
        let mut installing = State::Installing;
        assert!(staged_download(&mut installing).is_err());
        assert!(
            matches!(installing, State::Installing),
            "a failed install attempt must not erase the installing status"
        );
        installing.check(&ctx, "0.7.0");
        assert!(matches!(installing, State::Installing));
    }

    #[test]
    fn a_dead_worker_does_not_leave_the_ui_waiting() {
        let ctx = egui::Context::default();
        let (_, check) = mpsc::channel();
        let mut state = State::Checking(check);
        state.poll(&ctx);
        assert!(matches!(state, State::Failed(message) if message.contains("Update check")));

        let (_, download) = mpsc::channel();
        let mut state = State::Downloading(download);
        state.poll(&ctx);
        assert!(matches!(state, State::Failed(message) if message.contains("Update download")));
    }

    #[test]
    fn an_empty_channel_keeps_waiting() {
        let ctx = egui::Context::default();
        let (sender, check) = mpsc::channel();
        let mut state = State::Checking(check);
        state.poll(&ctx);
        assert!(matches!(state, State::Checking(_)));
        drop(sender);
    }
}
