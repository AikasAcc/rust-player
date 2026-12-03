# Rust Player v0.10.0-rc1 (preview)

A preview of v0.10.0 with the biggest set of new features so far: library tools in the style of foobar2000, with presets and previews instead of scripts. Windows 10 and 11 x64. This is a pre-release; stable installations are not updated to it.

**Columns and title formatting.** Add your own playlist columns and group headers with foobar2000-style expressions (`%album artist%`, `[ ]`, `$if2` and more), sort by any column, resize columns, and use play statistics such as `%play_count%` and `%last_played%`. The window title can use an expression too.

**Opus and global hotkeys.** Opus files play gaplessly with seeking and R128 gain. System-wide hotkeys for playback, volume and more can be set under **Settings → Hotkeys**; none are set by default.

**Album list and watched folders.** A tree of artists, albums and tracks, arranged by an expression, sends tracks to a playlist or the queue. Music folders can be watched so new and changed files are read automatically (off by default).

**Rename, convert, tag.** Rename and move files from their tags with a preview and full undo. Convert with installed encoders (`flac`, `lame`, `opusenc`, `ffmpeg`; nothing is downloaded) in parallel, keeping tags and covers. Several artists or genres per track, tags from MusicBrainz with a preview before writing, and embedding or saving covers.

**Look and speed.** An optional spectrum and a waveform seekbar (both off by default). Search in large playlists is about three times faster; reading a library for the first time is about three times faster in a local test with 100,000 files.

**Portable mode, crossfade, layout.** An empty `portable.txt` next to the EXE keeps all data beside it. Crossfade of up to 10 s for automatic track changes, never between tracks of the same album. Layout presets place the playlists, the side panel and the controls.

Download and extract **Rust-Player-v0.10.0-rc1-Windows-x64.zip**, then start **rust-player.exe**. Keep **Rust-Player-Updater.exe** beside the player for in-app updates. The standalone versioned EXE is the update payload.

Not checked yet: DAC captures, listening tests (including how crossfades sound) and the manual checklist. Please report problems on GitHub.
