# Signing Rust Player updates

The initial public key file disables installation. A maintainer needs OpenSSL 3 and a private folder outside the checkout. Run these once from the repository root in PowerShell. Use a fresh filename, choose a strong passphrase and keep a protected offline backup.

```powershell
$key = Join-Path $HOME 'rust-player-private.pem'
if (Test-Path -LiteralPath $key) { throw 'Key already exists' }
openssl genpkey -algorithm ED25519 -aes-256-cbc -out $key
if ($LASTEXITCODE -ne 0) { throw 'Key creation failed' }
openssl pkey -in $key -pubout -out src/update/public.pem
```

Review and commit only `src/update/public.pem` before building both platforms. Never send anyone the private key. Install the first trusted build manually after independent verification. Existing SHA-only installations cannot authenticate that first upgrade.

For each release, finish packaging and any platform signing first. Sign the final raw executables on a trusted machine. Substitute the actual release version.

```powershell
./scripts/sign-update.ps1 -Asset ./Rust-Player-v0.14.1-Windows-x64.exe -PrivateKey $key
./scripts/sign-update.ps1 -Asset ./Rust-Player-v0.14.1-linux-x86_64 -PrivateKey $key
```

Publish each executable with its corresponding `.sig` sibling. The signature is raw Ed25519 over ASCII `rust-player-update-v1`, the exact asset filename and lowercase SHA-256 hex, each followed by LF. The updater verifies this against the pinned key and hashes the actual bytes during staging and replacement. Missing signatures block installation. Changing keys requires a transition release trusted by the previous key or a fresh manual installation.
