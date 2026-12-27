## Background playback and Jellyfin fixes

- Rust Player now processes playback events and advances the queue even when the main window is minimized or fully covered.
- Jellyfin audio streams now have a 30-second timeout per read. Long tracks can keep the same connection open while data continues to arrive.

## Installation

Use the built-in updater from v0.14.2, or download the **Windows x64 ZIP**, **Linux x86_64 AppImage** or **Linux x86_64 tar.gz** below. Keep your portable data folder when upgrading.

The standalone Windows and Linux executables have matching Ed25519 signatures for the updater. SHA-256 checksums are provided for all downloads.

[Full changelog](https://github.com/AikasAcc/rust-player/compare/v0.14.2...v0.14.3)
