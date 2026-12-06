# Rust Player v0.10.0-rc2 (preview)

The second preview of v0.10.0. It adds a large set of features since rc1. Windows 10 and 11 x64. This is a pre-release; stable installations are not updated to it. Everything new is off by default unless stated otherwise.

**Network.** Internet radio and other HTTP(S) streams with the song title from the station. Browse and play UPnP/DLNA media servers. Rust Player can also be a UPnP media server for its playlists and a UPnP renderer that other devices control. A remote control web page and JSON API with an access token (see `docs/REMOTE-CONTROL.md`).

**Formats.** SACD images (`.iso`) open like a CUE sheet and play as PCM or DoP (DST-compressed discs are not supported). Native DSD as DoP to capable DACs in WASAPI Exclusive or ASIO. Optional decoding of other formats through an installed FFmpeg, and music inside ZIP and 7z archives.

**Sound.** The DSP effects are now an ordered chain with presets, a volume leveler, mono/channel swap and a limiter. CLAP effect plugins, each in its own helper process. ASIO output as a build option (not in the release ZIP for license reasons).

**Library tools.** Ratings, date added and play statistics as fields. Foobar2000-style query conditions with `SORT BY`, and smart playlists that update in the background. Tags from Discogs and identification by sound (AcoustID, with your own `fpcalc.exe`). CD ripping with MusicBrainz names and AccurateRip checks. Dynamic range measurement, file checks and ABX comparison.

**Layout and scripting.** A free layout of dockable panels. Plugin API v2 with menu entries, commands and permitted changes. Script panels drawn by Rhai scripts.

**Speed.** Faster start and custom-format sorting with large libraries (measured with 100,000 and 250,000 tracks).

**Fixes.** DSF and DFF files showed a length 64 times too short. The remote control's login page did not work in a browser.

Download and extract **Rust-Player-v0.10.0-rc2-Windows-x64.zip**, then start **rust-player.exe**. Keep **Rust-Player-Updater.exe** beside the player for in-app updates. The standalone versioned EXE is the update payload.

Not checked yet: DAC captures and listening tests, DoP on a DAC with a DSD indicator, real SACD rips, UPnP with real devices, the remote control from a phone, and the manual checklist. Please report problems on GitHub.
