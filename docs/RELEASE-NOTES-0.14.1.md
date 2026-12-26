# Rust Player v0.14.1

## Changes

- The spectrum reuses frequency bands at the same sample rate. While waiting for new artwork, the player avoids repeatedly redrawing a static accent or background.
- Artwork colors and playlist backgrounds fade smoothly when tracks change, including when you skip again during a transition. Adjust the two fade durations independently in Settings.
- On Windows, Spotify playlist discovery waits for delayed rows and SoundCloud can fill gaps in artist feeds.
- Linux desktop controls now use Playwire and zbus 6. The player publishes track metadata and playback state over MPRIS.
- Profile imports reset converter paths and plugin permissions, remove CLAP slots from active settings and saved presets, reject network paths and turn off remote control, DLNA and online integrations. Review the import dialog before replacing a profile.
- Rust Player now verifies an Ed25519 signature as well as SHA-256 before installing an update. Update preferences are unchanged.
- Updated the JSON and font dependencies and split the playlist and transport UI into smaller modules.

## Installation

Download the Windows x64 ZIP or Linux x86_64 tar.gz archive. Verify its checksum and extract it to a writable folder. Keep your portable data folder when upgrading.

For the first switch from a checksum-only build, install a separately verified copy manually. Earlier versions cannot validate the new update signatures. The raw Windows and Linux executables and their matching .sig files are for the built-in updater. Keep each signature alongside its corresponding executable on the release page. Update signing is separate from Windows Authenticode.
