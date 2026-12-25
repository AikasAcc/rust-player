# Signing Rust Player updates

The public key in src/update/public.pem is pinned at compile time. Install the first trusted build manually after independent verification. Existing SHA-only installations cannot authenticate that first upgrade.

Use PowerShell 7 on the signing PC under the original Windows account. The default signer uses Cargo, Git for Windows OpenSSL 3 and the CurrentUser DPAPI vault at %LOCALAPPDATA%\RustPlayerSigning\release-ed25519.dpapi. It sends decrypted DER directly through a pipe. Never share the vault or run unreviewed scripts under this account. A vault copy alone does not provide portable recovery. Arrange an encrypted offline backup before relying on the key in production.

For each release, finish packaging and any platform signing first. Sign both final raw executables from the repository root. Substitute the actual version. For a separately managed encrypted PEM key, provide -PrivateKey with its path outside the repository and have OpenSSL 3 on PATH.

```powershell
./scripts/sign-update.ps1 -Asset ./Rust-Player-v0.14.1-Windows-x64.exe
./scripts/sign-update.ps1 -Asset ./Rust-Player-v0.14.1-linux-x86_64
```

Publish each executable with its corresponding `.sig` sibling. The signature is raw Ed25519 over ASCII `rust-player-update-v1`, the exact asset filename and lowercase SHA-256 hex, each followed by LF. The updater verifies this against the pinned key and hashes the actual bytes during staging and replacement. Missing signatures block installation. Changing keys requires a transition release trusted by the previous key or a fresh manual installation.
