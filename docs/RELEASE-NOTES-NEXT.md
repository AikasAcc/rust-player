# Rust Player v0.10.0

The stable release of v0.10.0 for Windows 10 and 11 x64. The in-app updater offers it to v0.9.0 and to the v0.10.0 previews. The program is the same as v0.10.0-rc3; only the version number changed.

**What is new since v0.9.0**

- **Playlists and the library:** your own columns and title formats in the style of foobar2000, sorting by any column, an album list, watched folders, ratings and the date a track was added, foobar2000-style queries for search and smart playlists, and faster search, scans and start with large libraries.
- **Playback:** Opus, internet radio, crossfade, native DSD as DoP, SACD images, more formats through FFmpeg, music inside ZIP and 7z archives, and a DSP chain with volume leveler, limiter, presets and CLAP plugins.
- **Tools:** renaming and moving files by their tags (with undo), a converter, CD ripping with MusicBrainz and AccurateRip, tags from MusicBrainz and Discogs, identifying tracks by sound, dynamic range, file checks and ABX.
- **Network:** a remote control for phones and browsers, media servers in the local network, and Rust Player as a UPnP/DLNA media server and renderer with an OpenHome queue.
- **Look and use:** a free panel layout, layout presets, a spectrum and a waveform seekbar, global hotkeys, script panels, plugin API v2 and a portable mode.

New features that touch the network, your files or the sound are off until you turn them on. The first start after updating from v0.9.0 reads the tags of your music once more, so that tracks with several artists or genres are listed correctly. Every change is described in `CHANGELOG.md` in the ZIP.

Download and extract **Rust-Player-v0.10.0-Windows-x64.zip**, then start **rust-player.exe**. Keep **Rust-Player-Updater.exe** beside the player for in-app updates. The standalone versioned EXE is the update payload.

Checked by the user with rc3: the remote control from an Android phone, UPnP with BubbleUPnP as renderer and the OpenHome queue. Not checked: DAC captures and listening tests, DoP on a DAC with a DSD indicator, real SACD rips, and the manual checklist. Please report problems on GitHub.
