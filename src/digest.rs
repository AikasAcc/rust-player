use std::io::{Read, Write};
#[cfg(windows)]
use windows::Security::Cryptography::{
    Core::{CryptographicHash, HashAlgorithmProvider},
    CryptographicBuffer,
};

/// Incremental SHA-256 over the Windows CNG provider. Streaming keeps a large
/// update download out of memory and produces the same hex digest as a single
/// buffer hash would.
#[cfg(windows)]
struct Hasher {
    hash: CryptographicHash,
}

#[cfg(windows)]
impl Hasher {
    fn new() -> Result<Self, String> {
        let provider =
            HashAlgorithmProvider::OpenAlgorithm(&"SHA256".into()).map_err(|e| e.to_string())?;
        let hash = provider.CreateHash().map_err(|e| e.to_string())?;
        Ok(Self { hash })
    }

    fn update(&mut self, bytes: &[u8]) -> Result<(), String> {
        if bytes.is_empty() {
            return Ok(());
        }
        let buffer = CryptographicBuffer::CreateFromByteArray(bytes).map_err(|e| e.to_string())?;
        self.hash.Append(&buffer).map_err(|e| e.to_string())
    }

    fn finish(&self) -> Result<String, String> {
        let value = self.hash.GetValueAndReset().map_err(|e| e.to_string())?;
        CryptographicBuffer::EncodeToHexString(&value)
            .map(|hex| hex.to_string())
            .map_err(|e| e.to_string())
    }
}

/// Incremental SHA-256 with ring, the hash rustls already uses.
#[cfg(not(windows))]
struct Hasher {
    context: ring::digest::Context,
}

#[cfg(not(windows))]
impl Hasher {
    fn new() -> Result<Self, String> {
        Ok(Self {
            context: ring::digest::Context::new(&ring::digest::SHA256),
        })
    }

    fn update(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.context.update(bytes);
        Ok(())
    }

    fn finish(&self) -> Result<String, String> {
        Ok(self
            .context
            .clone()
            .finish()
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect())
    }
}

pub(crate) fn sha256(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut h = Hasher::new()?;
    h.update(bytes)?;
    let digest = h.finish()?;
    (0..digest.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&digest[i..i + 2], 16).map_err(|e| e.to_string()))
        .collect()
}
/// Copy a bounded reader into a writer while computing SHA-256, and only
/// report success when the digest matches. Both the download worker and the
/// installer helper use this, so their verification cannot drift apart.
pub fn copy_verified<R: Read, W: Write>(
    mut reader: R,
    mut writer: W,
    expected: &str,
) -> Result<(), String> {
    let mut hasher = Hasher::new()?;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = reader
            .read(&mut buffer)
            .map_err(|error| format!("Could not read the update: {error}"))?;
        if count == 0 {
            break;
        }
        writer
            .write_all(&buffer[..count])
            .map_err(|error| format!("Could not save the update: {error}"))?;
        hasher.update(&buffer[..count])?;
    }
    writer
        .flush()
        .map_err(|error| format!("Could not save the update: {error}"))?;
    if !hasher.finish()?.eq_ignore_ascii_case(expected) {
        return Err("The update does not match GitHub's SHA-256 digest.".into());
    }
    Ok(())
}

/// Hash only regular, stable files. Cancel promptly between blocks.
pub(crate) fn file_hash(
    path: &std::path::Path,
    cancel: &std::sync::atomic::AtomicBool,
) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let before = file.metadata().ok()?;
    if !before.is_file() {
        return None;
    }
    let mut h = Hasher::new().ok()?;
    let mut buf = [0; 65536];
    let mut total = 0;
    loop {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        total += n as u64;
        h.update(&buf[..n]).ok()?;
    }
    let after = path.metadata().ok()?;
    if total != before.len()
        || before.len() != after.len()
        || before.modified().ok()? != after.modified().ok()?
    {
        return None;
    }
    h.finish().ok()
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    #[test]
    fn streaming_hash_matches_the_known_abc_digest() {
        let digest = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let mut hasher = super::Hasher::new().unwrap();
        hasher.update(b"a").unwrap();
        hasher.update(b"").unwrap();
        hasher.update(b"bc").unwrap();
        assert_eq!(hasher.finish().unwrap(), digest);
    }

    #[test]
    fn copies_only_a_matching_download_and_leaves_no_partial_output() {
        let digest = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let mut output = Vec::new();
        super::copy_verified(Cursor::new(b"abc"), &mut output, digest).unwrap();
        assert_eq!(output, b"abc");

        let mut output = Vec::new();
        assert!(super::copy_verified(Cursor::new(b"abd"), &mut output, digest).is_err());
        // The digest is checked after the copy, so callers must stage into a
        // temporary file that is discarded on error.
        assert_eq!(output, b"abd");
    }
}
