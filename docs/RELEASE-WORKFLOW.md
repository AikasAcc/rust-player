# Release workflow (Windows PC only)

Scope: **Windows 10/11 x64 desktop builds only**. Android is not part of this
workflow. The `android/` directory in this worktree stays untracked and is neither
built, packaged, tagged nor published. Nothing in this document or in the scripts
creates a commit, tag, push or GitHub release by itself.

## Approval gates

Every step that changes shared state requires explicit maintainer approval:

| Step | Automatic? | Approval needed |
|---|---|---|
| Local checks and package build | Yes | No |
| Commit of the changes to be released | No | Yes |
| Push to `origin` | No | Yes |
| Lightweight/annotated version tag | No | Yes |
| GitHub release creation, assets, prerelease flag | No | Yes |
| Promoting a release candidate to stable | No | Yes |

The scripts in `scripts/` deliberately stop at the package boundary.

## Local package checks

The first build writes to `target/release-package/<version>`. If the version folder already exists, the script leaves it untouched and prints a fresh path under `target/package-rebuilds/<timestamp>/<version>`. Use the printed path for the current assets. The script reopens the ZIP and compares its six entries against the updater executable and staged documents.

See the [0.11.0 release notes](RELEASE-NOTES-0.11.0.md) for the RC10 verification scope. Linux CI now verifies the archive and updater hashes, checks that the installed binary is executable and matches the updater, then starts a copy from the unpacked archive.

## Release history

- **v0.11.0** includes a Windows x64 distribution and a Linux x86_64 preview. See the [release notes](RELEASE-NOTES-0.11.0.md) for features, checks and limitations. The Linux workflow supplies a tar.gz archive and a standalone updater binary with matching SHA-256 files.

- Previous stable: **v0.10.0**, `prerelease = false`, tag `v0.10.0` at commit `cfc2dcb`, published 2026-12-07: the same program as v0.10.0-rc3 with the version number changed. The listening test, the manual checklist and the hardware checks were not performed; the release notes state them as outstanding. Its four assets (ZIP, EXE and their `.sha256` files) were checked against the local package after upload.
- Superseded preview: **v0.10.0-rc3**, `prerelease = true`: the OpenHome queue for UPnP control points (off by default) and three fixes from tests with a phone: the home-network address instead of a VPN's, the renderer's accepted formats with both UPnP devices on, and sent tracks that stop at their end. The remote control from a phone, UPnP with BubbleUPnP and the OpenHome queue were checked by the user. Promotion to v0.10.0 needs the listening test, the manual checklist and the hardware checks listed in its release notes.
- Superseded preview: **v0.10.0-rc2**, `prerelease = true`: everything since rc1 (internet radio, free layout, DSP chain and CLAP plugins, small analysis tools, FFmpeg formats and archives, Discogs/AcoustID tags, CD ripping, UPnP client, server and renderer, DoP, queries, ratings, plugin API v2, script panels, remote control, large-library speed-ups, SACD images) and two fixes from end-to-end tests. Promotion to v0.10.0 needs the listening test, the manual checklist and the network and hardware checks listed in its release notes.
- Superseded preview: **v0.10.0-rc1**, `prerelease = true`: foobar2000-style title formatting and columns, Opus, global hotkeys, album list and folder watching, renaming files by pattern, converter, multi-value tags and MusicBrainz, spectrum and waveform seekbar, faster search and scans, portable mode, crossfade and layout presets. Promotion to v0.10.0 needs the listening test and the manual checklist.
- Previous stable: **v0.9.0**, `prerelease = false`, tag `v0.9.0` at commit `b6ae3a7`: background track opening, faster startup with long listening histories, more lyrics services, optional automatic lyrics saving, removal of the Last.fm love buttons. Its four assets (ZIP, EXE and their `.sha256` files) were checked against the local package after upload; the separately attached `CHANGELOG.md` and `RELEASE-NOTES-NEXT.md` were removed afterwards because both are inside the ZIP.
- Previous stable: **v0.8.1**, Windows x64 startup performance patch.
- Previous stable: **v0.8.0**, tag `v0.8.0`.
- Previous stable: **v0.7.0**, `prerelease = false`, tag `v0.7.0` at commit `d4617392db892be4dfd6e18c80c60120b2891e63`. It remains unchanged.
- Previous stable: **v0.6.1**, `prerelease = false`, tag `v0.6.1` at commit `6913d05a17684059570c1b81f404ee8fa8be76ac`. It remains unchanged.
- Previous stable: **v0.6.0**, `prerelease = false`, tag `v0.6.0` at commit `d9b7ffd5f79815f6fa3f099f7e0bc6ae8000cdc6`. It remains unchanged.
- Superseded preview: **v0.6.0-rc1**, `prerelease = true`, tag `v0.6.0-rc1` at commit `f0e05adca0b405af7e9012956fa34be155b56633`. It remains unchanged.
- The ZIP and updater SHA-256 checksums are attached to each release.
- The work after `f0e05ad` is included in `v0.6.0`: identity cleanup, backup fix, benchmark tooling, parity features, MP1/MP2, ADPCM, MKA/MKV, Monkey's Audio, DSD-to-PCM, ReplayGain, tag editor, bit-perfect preset, WavPack and the hardware verification guide. The facet filter fixes are included in `v0.6.1`. Explorer double-click, liquid glass, saved themes, font fallbacks, search, codec, DSP, persistence and package fixes are included in `v0.7.0`. The mini player, full-window lyrics, clickable artist/album filters and playlist rendering fixes are included in `v0.8.0`. The smart-playlist startup fix is included in `v0.8.1`.

## Prepare a release

1. Set the version in `Cargo.toml` as `X.Y.Z` (or `X.Y.Z-rcN` for a preview). The
   Git tag and the asset labels add the leading `v`: `vX.Y.Z` or `vX.Y.Z-rcN`.
   `scripts/package-release.ps1` rejects a label that does not exactly match the
   `[package]` version in `Cargo.toml`.
2. Update `docs/CHANGELOG.md` and `docs/RELEASE-NOTES-<version>.md` (or `docs/RELEASE-NOTES-NEXT.md` for a preview). Both are English by convention because they are GitHub-facing.
3. Review `docs/TESTING.md`, `docs/AUDIO-TESTING.md` and
   `docs/HARDWARE-VERIFICATION.md`. Digital captures at the DAC input and
   listening tests are checks for the user or a named maintainer on their own
   hardware; this workflow does not perform them. A release body must state
   them as outstanding unless dated evidence has been recorded and approved.
4. Run the local package script (section below). Do not publish artifacts that were produced from a dirty or unapproved commit.

## Build the package locally

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/package-release.ps1 -Version v0.9.0
```

The script runs, in order:

```text
cargo fmt --check
cargo clippy --release --locked --all-targets -- -D warnings
cargo test --release --locked
cargo build --profile dist --locked --target-dir target/package-build
```

It then assembles `target/release-package/<version>/`. The ZIP contains:

- `rust-player.exe` from `target/package-build/dist/` for a stable build
- `LICENSE`, `THIRD-PARTY-NOTICES.md` and generated `THIRD-PARTY-LICENSES.txt`
- `CHANGELOG.md` and the versioned release notes from `docs/`

Alongside the ZIP, the script produces:

- `Rust-Player-<version>-Windows-x64.zip`
- `Rust-Player-<version>-Windows-x64.zip.sha256` with `<hash>  <filename>`
- `Rust-Player-<version>-Windows-x64.exe`, a copy of `rust-player.exe` named for
  the in-app updater (`src/update.rs` expects this release asset and a GitHub
  `sha256:` digest)
- `Rust-Player-<version>-Windows-x64.exe.sha256` for that asset

`<version>` includes the leading `v`. The notice bundle is generated from local
Cargo package sources for the build; it copies upstream license files verbatim
where present and does not invent text. GitHub computes the asset digest from the
uploaded EXE; after an approved upload, compare it with the local `.sha256` file.
No Git or GitHub write is made by the script.

The archive is not byte-reproducible because ZIP metadata contains timestamps;
the checksum identifies the produced file and must be uploaded alongside it.
`v0.6.0-rc1` contained only the executable; including the notices and notes in the
ZIP is the corrected convention for later packages. Published v0.6.0/v0.6.1/v0.7.0
artifacts were not changed by this documentation update.

## CI package artifact

`.github/workflows/windows-package.yml` runs the same script on `windows-latest`.
It triggers on pushed `v*` tags or manually via `workflow_dispatch` with a version
input, and uploads the ZIP, its `.sha256`, the updater EXE and its `.sha256` as the
`windows-x64-package` artifact.

This is a **verification artifact only**: the workflow has `contents: read`, does
not create a release and does not upload to GitHub Releases. Publishing the
artifact still requires the approval gates above.

## Verify before publishing

- Extract the ZIP on a clean Windows 10 and a Windows 11 profile and start
  `rust-player.exe`. Confirm that `LICENSE`,
  `THIRD-PARTY-NOTICES.md` and `THIRD-PARTY-LICENSES.txt` are present.
- Run the player alone in a writable test directory with a portable.txt marker.
  Test an update to a newer version and confirm restart, the installed digest
  and removal of the temporary update executable. Use a newer version number
  than the current stable release before publishing changes to the updater.
- Confirm the SHA-256 of the downloaded archive and of the updater asset:

```powershell
Get-FileHash -Algorithm SHA256 -Path Rust-Player-v0.9.0-Windows-x64.zip
Get-FileHash -Algorithm SHA256 -Path Rust-Player-v0.9.0-Windows-x64.exe
```

- Work through the manual checklist in `docs/TESTING.md`. For audio changes, follow `docs/AUDIO-TESTING.md` and record the device, driver, source format, negotiated output format and underruns. Do not describe user-side hardware captures or listening checks as performed by the maintainer unless dated evidence exists.
- Check that the release body matches `docs/CHANGELOG.md`.

## Publish (only after approval)

1. Commit the reviewed source and documentation changes, then push them.
2. Create the tag on the pushed commit, for example `git tag -a v0.6.0-rc2 -m "v0.6.0-rc2"`.
3. Create the GitHub release at
   `https://github.com/AikasAcc/rust-player/releases/new` with the new tag, the
   changelog text as body, and `prerelease = true` for `rc` versions.
4. Upload four assets: the ZIP, its `.sha256` file, the versioned updater EXE
   and its `.sha256` file. The EXE asset name must match
   `Rust-Player-v<version>-Windows-x64.exe` exactly, otherwise in-app updates
   will not find it. `CHANGELOG.md` and `RELEASE-NOTES-NEXT.md` are not
   uploaded separately: both are inside the ZIP and the changelog is the
   release body.
5. Verify the published asset digests against `Get-FileHash` on the local files.
   In particular, check GitHub's `sha256:` digest for the EXE asset; that is the
   value `src/update.rs` requires.

The `gh` CLI is not installed in the current environment. `v0.6.0-rc1` was created
and updated through the GitHub REST API with a token obtained from the local Git
Credential Manager (`git credential fill`). No token is stored in the repository or
in these scripts.

## Published release body correction

The published v0.6.1 release body states that hardware capture and listening
checks were performed by the maintainer. Repository documentation does not
support that claim: `docs/HARDWARE-VERIFICATION.md` and `docs/RELEASE-NOTES-NEXT.md`
describe digital capture and listening checks as outstanding user-side work.
No GitHub write is made from this repository or by this workflow. After explicit
maintainer approval, the published release text needs a correction stamped by a
maintainer (name and date) that removes the performed-check claim and records the
approved wording. Until that correction is published, treat the claim as
unverified and do not repeat it in future release bodies.

## Promotion and rollback

- Keep `prerelease = true` until the listening test and the manual checklist pass. Promoting an `rc` to stable is a separate, explicitly approved action.
- Do not rewrite or delete a published tag. If a stable release is broken, publish a patch release and mark the old one as superseded in its description.
- For a preview, assets may be replaced and the release description corrected, but the fact and reason must be recorded in the description.
- Never move the stable link in the README to a preview tag.

## Deliberately out of scope

- Android: no build, no artifact, no tag. The untracked `android/` tree is untouched by this workflow.
- Automatic commits, pushes, merges, tags and releases.
- Signing the unsigned executable and SmartScreen reputation.
- Native DSD over ASIO without DoP, DSD inside WavPack, ASIO in the release ZIP, and VST.

## Linux assets

The `Linux checks and package` workflow builds on every push. Its
`linux-x86_64-package` artifact holds `Rust-Player-v<version>-linux-x86_64.tar.gz`,
its `.sha256`, and in `updater/` the bare binary `Rust-Player-v<version>-linux-x86_64`. Attach
the tar.gz and the bare binary to the GitHub release: Linux builds update
themselves only from the bare binary, by that exact name, and check GitHub's
SHA-256 digest of it.
