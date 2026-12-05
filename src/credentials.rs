//! Small secrets (API keys and tokens) in Windows Credential Manager, under
//! targets that belong to Rust Player. Nothing else is read from it.

use windows::{
    Win32::{
        Foundation::ERROR_NOT_FOUND,
        Security::Credentials::{
            CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree,
            CredReadW, CredWriteW,
        },
    },
    core::{PCWSTR, PWSTR},
};

static SANDBOX: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Keeps this process away from Credential Manager (reads find nothing and
/// writes fail) and from the internet (see `artwork::https_agent`). The
/// headless UI tests turn this on before starting a player.
#[cfg(test)]
pub fn sandbox() {
    SANDBOX.store(true, std::sync::atomic::Ordering::Relaxed);
}

pub fn sandboxed() -> bool {
    SANDBOX.load(std::sync::atomic::Ordering::Relaxed)
}

const SANDBOX_ERROR: &str = "Credential Manager is off in this test run.";

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// The stored text, or `None` when nothing is stored under `target`.
pub fn read(target: &str) -> Result<Option<String>, String> {
    if sandboxed() {
        return Ok(None);
    }
    let name = wide(target);
    let mut credential = std::ptr::null_mut();
    // Credential Manager owns the credential and its blob until CredFree.
    match unsafe { CredReadW(PCWSTR(name.as_ptr()), CRED_TYPE_GENERIC, 0, &mut credential) } {
        Err(error) if error.code() == ERROR_NOT_FOUND.to_hresult() => return Ok(None),
        Err(_) => return Err(format!("Could not read {target} from Credential Manager.")),
        Ok(()) => {}
    }
    let text = unsafe {
        let data = &*credential;
        if data.CredentialBlob.is_null() || data.CredentialBlobSize == 0 {
            String::new()
        } else {
            let bytes =
                std::slice::from_raw_parts(data.CredentialBlob, data.CredentialBlobSize as usize);
            String::from_utf8_lossy(bytes).into_owned()
        }
    };
    unsafe { CredFree(credential.cast()) };
    Ok((!text.is_empty()).then_some(text))
}

pub fn write(target: &str, value: &str) -> Result<(), String> {
    if sandboxed() {
        return Err(SANDBOX_ERROR.into());
    }
    let mut name = wide(target);
    let mut blob = value.as_bytes().to_vec();
    let credential = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(name.as_mut_ptr()),
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        ..Default::default()
    };
    // Both buffers remain valid for this call. Windows copies them into its store.
    unsafe { CredWriteW(&credential, 0) }
        .map_err(|_| format!("Could not save {target} in Credential Manager."))
}

pub fn delete(target: &str) -> Result<(), String> {
    if sandboxed() {
        return Err(SANDBOX_ERROR.into());
    }
    let name = wide(target);
    match unsafe { CredDeleteW(PCWSTR(name.as_ptr()), CRED_TYPE_GENERIC, 0) } {
        Ok(()) => Ok(()),
        Err(error) if error.code() == ERROR_NOT_FOUND.to_hresult() => Ok(()),
        Err(_) => Err(format!(
            "Could not remove {target} from Credential Manager."
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes to the current user's Credential Manager:
    /// `cargo test -- --ignored credentials`.
    #[test]
    #[ignore]
    fn credentials_round_trip() {
        let target = "Rust Player/Test credential";
        write(target, "secret äö").unwrap();
        assert_eq!(read(target).unwrap().as_deref(), Some("secret äö"));
        delete(target).unwrap();
        assert_eq!(read(target).unwrap(), None);
    }
}
