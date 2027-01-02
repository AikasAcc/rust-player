## Lower memory use and less work per frame

- Large playlists share unchanged track data across undo steps. Rust Player also frees the metadata index when it sits idle and reloads it when needed.
- The player reuses waveform geometry and spectrum calculations, batches track labels and reduces background overdraw. Animation timing and visual effects stay the same.
- On Windows, Rust Player shares read-only fallback font data and uses the segment heap.

## Installation

Use the built-in updater from v0.14.4, or download the **Windows x64 ZIP**, **Linux x86_64 AppImage** or **Linux x86_64 tar.gz** below. Keep your portable data folder when upgrading.

The standalone Windows and Linux executables have matching Ed25519 signatures for the updater. SHA-256 checksums are provided for all downloads.

[Full changelog](https://github.com/AikasAcc/rust-player/compare/v0.14.4...v0.14.5)
