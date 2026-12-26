# Rust Player

A desktop music player for **Windows x64** and **Linux x86_64**. Play local files and Jellyfin libraries, search music services, and keep songs from different sources in one queue.

[Latest release](https://github.com/AikasAcc/rust-player/releases/latest) · [What's new in v0.14.2](docs/RELEASE-NOTES-0.14.2.md) · [Audio settings](#audio-output) · [Themes](#themes) · [Troubleshooting](#known-limits-and-troubleshooting)

![Liquid Home with a demo library](docs/liquid-home.png)

## Why I made Rust Player

I originally built Rust Player just for myself. I wanted my local files, my Jellyfin library, and songs from streaming services in one queue.

I'm not a big fan of AI, but I did use it to help build this player. I figured someone else might find it useful too, so I decided to share it here on GitHub as open source.

## Downloads

| Platform | v0.14.0 | Getting started |
| --- | --- | --- |
| Windows 10 and 11 | [Portable ZIP](https://github.com/AikasAcc/rust-player/releases/download/v0.14.0/Rust-Player-v0.14.0-Windows-x64.zip) | Extract the archive and run `rust-player.exe`. |
| Linux x86_64 (preview) | [AppImage](https://github.com/AikasAcc/rust-player/releases/download/v0.14.0/Rust-Player-v0.14.0-linux-x86_64.AppImage) · [tar.gz](https://github.com/AikasAcc/rust-player/releases/download/v0.14.0/Rust-Player-v0.14.0-linux-x86_64.tar.gz) | Make the AppImage executable or unpack the archive. See [Linux setup](#linux-preview). |

The [release page](https://github.com/AikasAcc/rust-player/releases/tag/v0.14.0) includes SHA-256 checksums. The Windows executable is unsigned and may trigger SmartScreen. [Code signing policy](docs/CODE-SIGNING.md) · [Privacy policy](docs/PRIVACY.md)

## Start listening

- **Local music** — Drop files or folders into a playlist. Use **Ctrl+F** to filter it, or browse by album and artist.
- **Jellyfin** — Open **Add → Media servers → Jellyfin** to connect over your network or Tailscale. [Connection guide](docs/JELLYFIN.md)
- **YouTube Music and SoundCloud** — Search with **Ctrl+K**. Try `yt:` or `sc:` to switch sources. Linux users need [additional playback packages](docs/MUSIC-SERVICES.md#linux-video-playback).
- **Spotify on Windows** — Open **Add → Music services → Spotify → Sign in to Web Player** to browse playlists. Availability depends on Spotify and your account. [Music services guide](docs/MUSIC-SERVICES.md)
- **Playlists** — Right-click the currently playing song to add it to a local playlist. Choose **Generate cover** from a playlist's menu for a randomized 2×2 collage.
- **Profiles** — Use **Export profile** and **Import profile** to move settings, themes, playlists and listening history. Keep profile archives private.

## Updates

- Click **Update** next to the logo to download, verify and restart. The small **×** dismisses that version only. Restore it or hide the button for all versions under **Settings → General → Updates**.
- Automatic updates are enabled by default when startup checks are enabled. The player downloads stable releases in the background, checks the pinned Ed25519 signature and SHA-256 and installs a completed update on exit without reopening. Turn automatic updates off to keep manual installation. Hiding the button does not disable automatic updates. Builds without a release key reject all installations. See [update signing](docs/UPDATE-SIGNING.md).

This build includes the Windows updater. Use **Settings → General** to check for
updates and install a verified release in a writable folder. A temporary copy
of the player replaces the executable after exit and is removed on restart.
If an older build reports a missing updater, manually replace the closed player
with this build once.

## Build from source

To build from source, run `cargo build --release --locked` with Rust 1.100.0 as
pinned in `rust-toolchain.toml`. Use `cargo run --locked` for a development run.
For repeatable checks, `scripts/run-benchmarks.ps1` archives benchmark data and
`scripts/run-frame-log.ps1` records an opt-in UI frame-time session; neither stops
an already running player.
[docs/LARGE-LIBRARIES.md](docs/LARGE-LIBRARIES.md) lists what start, search,
sorting and memory cost with 100,000 and 250,000 tracks.

Building from source requires the Windows SDK resource compiler with the MSVC toolchain, or MinGW-w64 `windres` and `ar` on PATH with the GNU toolchain. WavPack support additionally needs CMake and LLVM/libclang on PATH; `.cargo/config.toml` supplies the CMake policy level required by the bundled WavPack sources. The executable embeds the [Rust Player logo](assets/ATTRIBUTION.md) at 16 sizes. The app sets DPI-appropriate small and large window icons.

## Linux (preview)

Rust Player also builds for Linux x86_64 (X11 and Wayland). The Linux build is
a preview. Starting with 0.11.1, the Linux CI build targets Debian 12
(glibc 2.36) and checks the required glibc symbol versions before packaging.
Audio uses ALSA. A Windows profile keeps its WASAPI preferences for the
next Windows session. For file dialogs, install a desktop portal with a
file chooser backend or Zenity.

To build it, install Rust 1.100.0 and the build packages, then run
`cargo build --release --locked`. On Debian and Ubuntu:

```sh
sudo apt install libasound2-dev pkg-config cmake clang
```

The CI job packs `Rust-Player-v<version>-linux-x86_64.tar.gz` with the binary,
a `.desktop` file and the icon. Data is stored in `$XDG_DATA_HOME/rust-player`
(usually `~/.local/share/rust-player`), or next to the binary when
`portable.txt` is there.

What differs from Windows:

- Media keys and the desktop's player controls use MPRIS over D-Bus.
- Global hotkeys work on X11. Wayland does not let programs grab keys; bind
  `playerctl play-pause`, `playerctl next` and `playerctl previous` in your
  desktop's keyboard settings instead.
- **Set as default audio player** writes a `.desktop` file to
  `~/.local/share/applications` and sets the audio types in
  `~/.config/mimeapps.list`; **Remove association** only removes entries that
  still point at Rust Player.
- CD ripping reads `/dev/sr0` to `/dev/sr9`. Your user needs to be in the group
  that owns the drive (usually `cdrom` or `optical`).
- In-app updates download the release asset `Rust-Player-v<version>-linux-x86_64`,
  check its [release signature](docs/UPDATE-SIGNING.md) and SHA-256 digest and replace the running binary. The folder of the
  binary must be writable.
- Last.fm and other tokens are kept in `credentials.json` in the data folder,
  readable only by your user (mode 0600), instead of the Windows Credential
  Manager.
- Discord Rich Presence connects to the Discord socket in `$XDG_RUNTIME_DIR`
  (also the Flatpak and Snap locations).
- Not available on Linux, with a note in the app where it applies: WASAPI
  Exclusive output (pick an ALSA `hw:` device for a direct path instead),
  taskbar buttons and CLAP plugin editor windows (the plugins themselves run).
- The window uses the desktop's own title bar.

## Settings and media keys

Open **Settings** from the toolbar. **General** controls keyboard media keys. **Hotkeys** assigns system-wide keys (for example Ctrl+Alt+P for Play/Pause) that work while another program has focus; keys another program already uses are reported there. Below them, **Keys inside the window** lists the shortcuts that work while Rust Player has focus (Space, N, P, S, M, F, Ctrl+S and the others): add or remove keys per command, see conflicts with another command, a global hotkey or a key the window needs itself, and **Restore default keys**. **Audio** selects the output device and shows the audio path. **Playback** controls startup restore and lets **Previous** restart the current track once playback passes three seconds. **Appearance** opens the theme and font editor. **Integrations** provides access to lyrics, Discord, Last.fm, and plugins.

Windows System Media Transport Controls handle **Play/Pause**, **Previous** and **Next** while Rust Player is the active Windows media session, including when its window is minimized. Windows can show the track title, artist, album and local cover in its media controls. If registration fails, **General** reports whether the keys are available while Rust Player has focus.

Track changes show the title immediately; full tags, embedded cover and lyrics are read on a background thread and applied when ready. Rapid skipping discards stale results. The **Track properties** dialog opens right away and fills in its fields once the tag read finishes; edits made in the meantime are kept.

Open **Settings → About** to view the local crash log folder or copy format and output diagnostics. **GitHub** opens the project repository, and **Report a bug** opens the GitHub issue chooser. The same GitHub link is available under **Tools** in the header. Paste the diagnostics yourself if they help describe the issue.

If `library.json` cannot be read, Rust Player saves a copy as `library.invalid-*.json` next to the original before saving new settings. The same applies to playback, listening history, and metadata cache files. If the backup fails, Rust Player leaves the original file in place. Old backups are never deleted automatically — you can review and remove them yourself. Settings are written by a background thread, and the directory entry is flushed after each atomic replace so the new file survives a power loss; on a clean exit Rust Player waits for pending writes to finish.

## Audio output

The player decodes MPEG audio (MP1/MP2/MP3), FLAC, WAV, Ogg Vorbis, AAC, M4A/ALAC, AIFF, Opus (`.opus`, and Opus inside WebM/MKA), Monkey's Audio (`.ape`), WavPack (`.wv`), and supported audio inside CAF, MKA and MKV. ADPCM inside WAV and CAF is supported as well; in MKV with video, Rust Player uses the first decodable audio track. WavPack integer and float files seek normally; hybrid files decode the `.wv` part without an optional `.wvc` correction file, and DSD stored inside WavPack is not handled. DSF and DFF files play as DSD-to-PCM conversion (up to 96 kHz); with **Settings → Audio → Send DSD as DoP** they go to a DoP-capable DAC natively instead (WASAPI Exclusive or ASIO, without software volume, ReplayGain, effects or fades). SACD images (`.iso`) open like a CUE sheet: each track of the stereo area (or of the multichannel area on discs without one) becomes a playlist entry with the disc's titles and performers, and plays like DSF, including DoP. DST-compressed images cannot be played; Rust Player says so when you start one. CAF, AIFF and MKV containers can also hold encodings the player cannot decode.

**More formats through FFmpeg.** With **Settings → Playback → Decode other formats with FFmpeg**, Musepack (`.mpc`, `.mp+`, `.mpp`), TAK, TTA, WMA, AC-3/E-AC-3, DTS, OptimFROG, Shorten, Speex, RealAudio, AMR, AU and MLP/TrueHD files play through an FFmpeg you installed yourself; files the built-in decoders reject are tried with it as well. Rust Player uses the FFmpeg set under **Settings → Converter**, or the one on `PATH`, plus the `ffprobe` next to it for format, duration and tags. It downloads nothing. FFmpeg sends raw samples through a pipe; seeking starts it again at the new position. The setting is off by default.

**Music in ZIP and 7z archives.** With **Settings → Playback → Play music inside ZIP and 7z archives**, adding an archive (or a folder that holds one) adds the music inside it, in name order. A track's path continues past the archive, such as `Album.zip\CD1\01 Song.flac`. Before a track plays or its tags are read, it is extracted to `%TEMP%\rust-player-archives`; up to 2 GB of copies are kept, and for 7z the rest of the album is extracted in the same pass so a solid archive is not decoded again for every track. Files inside archives are read-only: tag editing, ReplayGain and DR tags, renaming and **Extract cover** skip them. ZIP files with Deflate and 7z files with LZMA/LZMA2 are supported; encrypted archives, other compression methods and CUE sheets inside archives are not. The setting is off by default.

Open or drop an external CUE sheet, whether it references one file or several, to add its tracks with their `INDEX 01` boundaries and titles. A CUE sheet embedded as text in a FLAC file is recognized as well. Each track keeps its own source file; the last track of a file plays to that file's end. The CUE sheet and its source files stay on disk. Rust Player can re-import its own M3U8 exports containing these entries. Other players can open the original CUE sheet.

**Settings → Audio** includes ReplayGain by track or album, preamp and peak-based clipping protection. ReplayGain runs before resampling and disables the bit-perfect indicator. Use **Scan and write ReplayGain** in a track's properties to measure the file (ITU-R BS.1770-4) and store `REPLAYGAIN_TRACK_GAIN` and `REPLAYGAIN_TRACK_PEAK` tags; only metadata changes, and the scan runs in the background while the current track keeps playing. You can also disable downmix and enable FLAC verification against the embedded MD5 during continuous playback. A seek or a CUE segment does not verify the entire FLAC.

**Gapless playback** is on by default under **Settings → Playback**. The player prepares the next item in the active playback order. Tracks with the same decoded sample format, sample rate and channel layout can share the active stream and keep the resampler running through the join. Format changes reopen the output for the next title. The **Repeat** setting can repeat the current track or the playlist.

WAV and FLAC have no encoder delay. MP3 uses delay and padding metadata when available. The current AAC/MP4 decoder does not expose reliable trimming for encoder delay and padding, so a gapless AAC/M4A join is not guaranteed.

Choose **Windows default** or a specific endpoint in **Settings → Audio**. A saved device is identified by its Windows endpoint ID. If it is unavailable, the player uses the Windows default and retains your preference. A change of output pauses the current track and restores its position. Press **Play** to continue.

**WASAPI Shared** is the default. In **Settings → Audio**, select **WASAPI Exclusive** to request the track's original rate and channel layout directly from the device. Exclusive bypasses software volume by default. Use your audio device to adjust listening volume. Format conversion, fallback to Shared, software gain and transition fades are separate opt-in settings.

**ASIO** is available only in builds made with the `asio` feature; the release ZIP does not include it. ASIO needs Steinberg's ASIO SDK, which is licensed under GPLv3 or Steinberg's own agreement, so a build with ASIO is for your own use: under GPLv3 you may only pass it on as a whole under GPLv3. To build it, install LLVM and run `cargo build --release --locked --features asio`. The build downloads the SDK from Steinberg, or uses the folder set in the `CPAL_ASIO_DIR` environment variable. In such a build, **Settings → Audio → Output mode → ASIO** offers the driver, the number of output channels and the buffer size. Like Exclusive, ASIO plays the original samples when the driver takes the track's rate and its sample format can hold them exactly, and software volume, ReplayGain and DSP stay off; gapless playback works as before. Format conversion, fallback to Shared and software volume are opt-in. A library saved by an ASIO build also opens in the release build, which then plays through WASAPI Shared.

**Settings → Audio → Signal path** shows each processing stage, its status, and its PCM format, from the decoder through ReplayGain, channel mapping, resampling, volume and dither to WASAPI and the selected device. It also shows buffer size and underruns. The player reports **Bit-perfect PCM at the Windows driver input** during direct Exclusive playback with the original samples, rate and channel layout. Lossless integer padding preserves the sample values. A digital capture is needed to verify the hardware path.

**Audio setup and PCM check** lists the shared mix format and driver-reported stereo Exclusive rates and bit depths. You can play a quiet half-second test tone, apply the selected endpoint and mode, or verify the generated PCM against the bytes written by the software FileBackend. The PCM hash tests the software path. See [hardware loopback testing](docs/TESTING.md#exclusive-playback) and the [hardware verification workflow](docs/HARDWARE-VERIFICATION.md) for capture procedures and the limits of each method.

**Settings → Audio → DSP** is a chain of effects that run from top to bottom: a volume leveler, mono or left/right swap, AutoEQ parametric profile import, mono or stereo WAV FIR convolution, stereo crossfeed for headphones and a limiter. Each one is switched on on its own; drag a row by its handle, or use the arrows, to change the order. The resampler always runs before the chain, with the quality chosen above it. Save the whole chain as a named preset and load it again from the preset list. Effects are off by default. FIR is limited to 16,384 samples per channel at the output rate. Active DSP changes the PCM and disables the bit-perfect indicator; during bit-perfect playback the signal path lists every effect as off.

**CLAP plugins** join the chain under **Settings → Audio → DSP → CLAP plugins**: **Add plugin…** reads a `.clap` file and lists the effects in it. Each plugin has its own switch and an **Edit** button for its own window; what you set there is saved with your settings and in DSP presets. Every plugin runs in a helper process of its own (Rust Player started again with `--clap-host`), so a plugin that crashes or stops responding is turned off without stopping playback; **Retry** loads it again. Plugins get the audio in blocks of up to 4,096 frames and may add their own latency, which the row shows. Instruments, VST and other plugin formats are not supported.

The decoder writes to a bounded ring buffer on a worker thread. The output callback reads the buffer without file access, locks, or allocation. The shared backend uses CPAL's Windows MMCSS audio priority. The Null backend exercises the same pipeline in `cargo test --release --locked`. See [Audio testing](docs/AUDIO-TESTING.md) for the test procedure and dependency notes.

## Playlists and playback

**Internet radio:** **Add… → Stream or radio address** adds a station by its stream address or its `.m3u`/`.pls` playlist address, with an optional name. The song the station is playing shows as title and artist. Streams cannot be seeked; the player reconnects after short dropouts. Nothing is recorded or saved to disk.

The right panel switches between **Queue** and **Track**. Lyrics appear beneath the artwork and song details in **Track**. The playback bar keeps the current song, timeline, and volume in view. Use **Ctrl+K** for [online music search](docs/MUSIC-SERVICES.md#online-search) and **Ctrl+F** to filter the current playlist.

The queue shows the remaining tracks in the current playlist pass, including the actual shuffle order. Right-click a song and select **Add to Play Queue** to play it before the upcoming playlist tracks. In the queue, drag songs within their group or right-click to move or remove them. Edits to upcoming tracks apply to the current playback order. Explicit **Add to Play Queue** entries are saved in `queue.json` and restored on the next start; the automatic remaining-playlist pass is session-only and is not restored.

The file picker accepts the formats listed under [Audio output](#audio-output). Click **+** next to **Playlists** and enter a name. Drop audio files and folders anywhere in the window to add them to the selected playlist. Folder import scans subfolders. You can also use **Add files** and **Add folder**. Double-click a track to play it, or double-click a playlist in the sidebar to play that playlist (a random track when shuffle is on, otherwise the first track in the current sort order). The shuffle button randomizes the remaining order without repeating tracks within that run. Playlists and settings are saved in `%LOCALAPPDATA%\Rust Player\library.json`.

Above the track list, **Artist**, **Album**, **Genre** and **Year** chips filter the
current playlist. Clicking a chip again removes that filter; **All filters** expands
the full cached list instead of only the most common values. Search also understands
field names such as `artist:`, `genre:` and `year:`, and foobar2000-style conditions
in capital letters: `artist HAS beatles AND (date AFTER 1965 OR playcount GREATER 3)`,
`genre MISSING`, `last_played DURING LAST 2 WEEKS`, ending with `SORT BY title` or
`SORT DESCENDING BY date`. A **smart playlist** (autoplaylist) stores such a search and
updates itself in the background when the library or the play counts change. You can select several rows with `Ctrl`/`Shift`
clicks for bulk queue, favorite, remove and **Edit tags…** actions, and undo or redo
playlist edits with `Ctrl+Z`/`Ctrl+Y` or the **Tools** menu.

The **Now playing** panel reads title, artist, album, cover and lyrics from available tags. If a cover is missing, put a file such as `cover.jpg` or `folder.png` next to the track. For lyrics, put a same-name `.lrc` or `.txt` file next to the track. Timestamped LRC lyrics highlight and follow the current line. Click a line to seek. Under **Settings → Appearance**, enable album covers beside track titles to show thumbnails in the playlist.

Use **Sort by** to choose **Title**, **Artist**, **Album**, or **Duration**. For duration, choose **Shortest first** or **Longest first**. Tracks with unknown durations stay at the end. Each playlist remembers its sort. **Date added** restores the original order. Playback follows the displayed order when shuffle is off.

**Album list** in the sidebar shows all tracks from your playlists as a tree (artist → album → tracks by default; other views and your own levels under **View**). Double-click to play a group, or right-click to queue it or send it to a playlist. A playlist can also **Watch folder…** (right-click it in the sidebar): new audio files in that folder are then added automatically and changed tags are read again.

To tidy files on disk, select tracks and right-click → **Rename / move files…**. Choose a pattern such as `%album artist%\[%date% - ]%album%\%tracknumber% %title%` or a preset, check the preview, then rename. Invalid characters are replaced, name conflicts are skipped and nothing is overwritten. Lyrics files move along, and playlists and play statistics follow. **Tools → Undo last rename** puts everything back.

To convert, select tracks and right-click → **Convert…**: choose FLAC, MP3, Opus, AAC or WAV, a destination and a file name pattern, then start. Tags and covers are copied; ReplayGain can be kept, left out or measured again. Rust Player uses `flac`, `lame`, `opusenc` or `ffmpeg` if they are installed (on PATH or set under **Settings → Converter**) and never downloads an encoder; WAV works without one. Several files convert in parallel and can be cancelled.

Right-click → **Analyze** holds three tools. **Dynamic range** measures each file the way the DR meter does (three-second blocks, the second-highest peak against the loudest fifth) and gives albums the rounded average of their tracks; the value is available as `%dynamic range%` and `%album dynamic range%` in title formatting (and as the **DR** column preset), **Write tags** stores it as `DYNAMIC RANGE` and `ALBUM DYNAMIC RANGE`, and **Copy report** copies a log. **Check files** decodes every file completely, checks FLAC files against their MD5 and lists errors and early endings per file; both run in parallel with progress and can be cancelled. **ABX compare** plays two selected files (or one and a file you pick) as A, B and X, keeps the position when you switch, and shows how many answers were right and the chance of getting that by guessing. ABX plays through its own stream: it pauses the player and counts no plays.

To fix tags, right-click → **Edit tags…** (separate several artists or genres with `;`) or **Look up tags online…**, which finds the album on MusicBrainz or Discogs, shows the new tags for every file and only writes after you confirm. **Identify by sound** in that window recognises untagged tracks through AcoustID, using Chromaprint's `fpcalc.exe` (not included; get it from acoustid.org). Discogs and AcoustID need your own token and API key under **Settings → Integrations → Tag sources**; they are kept in Windows Credential Manager. **Cover → Embed image…** and **Cover → Save embedded cover to folder** add or export front covers.

**Add… → Media servers… → Local network** searches the local network for UPnP/DLNA media servers. Open a server and its folders, then double-click a track to play it, or use **Play** or **Add to playlist** for the whole folder. The tracks are read over HTTP from the server, with seeking; their tags come from the server. Rust Player only searches while the window is open and opens no port of its own.

Rust Player can also be a UPnP device itself. **Settings → Integrations → UPnP / DLNA** has two switches, both off by default:

- **Share playlists with other devices (media server):** TVs, phones and other players in the local network see your playlists and can play their local files. Streams, CUE tracks and files inside archives are not offered.
- **Let other devices play music here (renderer):** apps such as BubbleUPnP, foobar2000 or Windows "Cast to device" can send a track to Rust Player and control play, pause, seeking and volume. Tracks sent this way are kept in the **UPnP renderer** playlist.
  - **Keep the queue here (OpenHome):** off by default. Apps that know OpenHome, such as BubbleUPnP, then keep their whole queue in the **UPnP renderer** playlist. The phone and Rust Player show the same list, changes on either side appear on the other, and Rust Player plays the list on by itself, also when the phone is off. Cover art the app sends with a track is handed back to it. The playlist keeps the order the tracks were added in.

Both use one port (8881 by default) and are announced in the local network. Windows may ask whether Rust Player may pass the firewall; another firewall such as Portmaster must also allow incoming connections from the local network for `rust-player.exe`. UPnP has no passwords, so every device in the local network can use what you turn on; Rust Player does not answer addresses outside the local network.

**Tools → Rip audio CD…** reads an audio CD, finds it on MusicBrainz by its disc ID, lets you correct the names, and saves the tracks with any converter format into the folder and file name pattern you choose. Each track is compared with AccurateRip; for that, enter your drive's read offset (as listed by AccurateRip) in the window once. Tracks are read to a temporary file first and removed after saving.

**Settings → Appearance** can add a spectrum beside the volume control and draw the track's waveform in the seekbar. Both are off by default; waveforms are computed in the background and kept for next time. Its **Layout** row moves the playlists, the queue and track panel and the playback controls to either side (or hides the panel), with the presets Classic, Mirrored and Focus. **Free layout** turns the panels (library, playlists, playlist, album list, queue, track, cover, lyrics, spectrum, script panel) into tabs you can drag into splits and stacks, also several of a kind; **Edit layout** unlocks moving, adding and closing them.

**Settings → Playback → Crossfade** overlaps tracks by up to 10 seconds when one ends and the next starts on its own. Tracks of the same album are never faded into each other.

The playlist shows album headers and columns for the playing marker, disc/track number, title/artist, and duration. **Sort by → Album** gathers matching albums and orders their tracks by disc and track number. Other sort modes show headers wherever the album changes in that order.

**Settings → Columns** adds your own columns between title and time, for example
**Year**, **Genre**, **Format** or **Folder**, and can replace the title column. Each
column is a title-format expression in the style of foobar2000: `%album artist%`
inserts a tag, `[ (%date%)]` appears only when the year is known, and functions such
as `$if2(%album artist%,%artist%)` or `$upper(%ext%)` transform the text. Each
expression shows a live preview; **Format syntax** lists all fields and functions.
Click a column header to sort by it (again to reverse) and drag the left edge of your
own columns to resize them. The same page sets the group headers (for example by
genre or folder) and an optional window title. Fields such as `%play_count%`,
`%last_played%`, `%added%` and `%rating%` come from your local listening history;
the **Rating** column preset shows stars with `$repeat(★,%rating%)`.

Hover the Rust Player icon on the Windows taskbar to use **Previous**, **Play/Pause**, **Next**, and **Shuffle** in the thumbnail preview.

Right-click a playlist for **Pin**, **Rename**, **Copy**, **Delete**, and **Export**. The **Favorites** playlist appears first, followed by playlists you have pinned. Drag a playlist within its pinned or unpinned group to change its position. Right-click a pinned playlist and choose **Unpin** to restore its original position. Copy makes another playlist inside Rust Player. Export creates a UTF-8 M3U8 with absolute file paths in the playlist's stored order. Use **Import…** to read local tracks from M3U, M3U8, or PLS files. Relative paths are based on the imported playlist's folder. Remote streams are skipped.

Right-click a track to remove it from the playlist. In **Date added** order, the same menu lets you move tracks up or down. These actions edit playlist entries and leave audio files on disk. The player restores your saved volume on startup.

Moved files are marked as missing. Use **Find missing files…** above the track list and pick a folder to search; each missing track is matched by file name. When several files share that name, the old title, artist and album tags decide. If the tags still fit more than one file, a dialog shows the candidates with their tags and lets you choose one, skip the track, or skip all remaining ones. Nothing is guessed, and only playlist entries change; audio files stay where they are.

Press the heart in the playback controls to add or remove the current track from **Favorites**. Every track row also has its own heart between the number and the title, so you can toggle favorites directly in any playlist. Use **Listening activity** to see your latest 1,000 play starts, most played songs, and most played artists. Play counts and history are stored locally. Pausing and resuming the same loaded track in the same session keeps its existing play count.

Right-click tracks and choose **Rating** to give them one to five stars, or **No rating**. Ratings, play counts, first and last play and the date a track was added are kept in `listening.json` and follow renamed files. Ratings already in the files' tags (POPM, RATING) are shown until you rate a track yourself. **Settings → Playback → Also write ratings into the files' tags** (off by default) also writes your ratings into the files: POPM like Windows Media Player for MP3, a RATING field from 0 to 100 for FLAC and Ogg. Search and smart playlists understand `rating GREATER 3`, `rating MISSING` and `added DURING LAST 30 DAYS`.

## Lyrics search

Use **Search** in the lyrics panel for the current track, or enable **Find missing lyrics online** to search automatically when local lyrics are unavailable. Online searches send title and artist to [LRCLIB](https://lrclib.net/docs), [NetEase Cloud Music](https://music.163.com/) and [KuGou](https://www.kugou.com/) as needed. The player also tries a shorter credit for featured artists. When the artist tag is missing, it can read an **Artist - Title** name. The first synchronized result wins. If none of these services returns text, the player tries [YouTube Music](https://music.youtube.com/) and then [lyrics.ovh](https://lyrics.ovh/). The status line names the source. Unofficial endpoints and regional availability can change. A matching timed result scrolls during playback.

**Save** writes a same-name `.lrc` (synced) or `.txt` file beside the track and replaces an earlier one. To save every online result automatically, enable **Settings → Integrations → Save lyrics found online next to the track**; it is off by default and never replaces an existing lyrics file. **Tools → Large lyrics view** shows the lyrics across the whole window.

The local-first lyrics workflow takes inspiration from [OpenLyrics](https://github.com/jacquesh/foo_openlyrics).

## Themes

**Library Desk** is the default palette. Its header mark follows the current theme accent and uses the locally installed Guifx v2 Transports font when available.

Open **Settings → Appearance** to preview a preset or edit the background, panel and button, text, and accent colors. **Choose font…** previews a local TTF or OTF as the interface font. **Apply** saves the theme and font path for the next start. **Cancel** or closing Settings restores the last applied theme. If a font file becomes unavailable, the player uses its default font.

Browse and share palettes through the [Rust Player community theme gallery](https://aikasacc.github.io/rust-player/). Download a JSON file and choose **Settings → Appearance → Themes → Import palette…**, then **Apply**. To share your palette, use **Export palette…** and paste the JSON into the [submission form](https://github.com/AikasAcc/rust-player/issues/new?template=theme-submission.yml).

Use **Saved themes** to save your current colors, font and playlist background under a name, then load, update, rename, duplicate or delete it. Changes in the editor take effect permanently with **Apply**.

Choose or drop an image while the Theme Editor is open. The playlist supports PNG, JPEG, WebP, GIF, BMP, TIFF and ICO, with Cover, Contain, Stretch, Tile and Center, as well as opacity, darkening and blur. Backgrounds and blur are off by default. GIF and animated WebP play at up to 30 FPS and can pause when the window loses focus. The player falls back to the theme color if the file is missing or invalid. Select **Copy the image into the player profile on Apply** to keep a local copy independent of your original file.

Choose **Current song cover** as your background source to follow the artwork shown in **Now playing**. Tracks without artwork use the theme color. **Animate blur** gently cycles between the set blur and a softer view of the same image. It works with image files and song covers and uses the same pause-on-focus-loss setting.

## Plugins

Open **Plugins**, choose **Add plugin…**, and select a local `.rhai` file. **Open Plugin Folder** opens the default folder for that picker in Explorer. Tick the plugin's checkbox to enable it. **Reload** picks up edits to the script. In a source checkout, try [track-summary.rhai](examples/track-summary.rhai); this example is repository-only and is not included in the release ZIP. Load a song and look under **Now playing → Plugin details**.

The v1 plugin hook is `fn on_track(title, artist, album)`. It receives three strings when a track is loaded and returns a short line of plain text. Rhai scripts run with execution and memory-related limits, without module imports or host functions for file and network access. Plugins use the selected file path and are disabled when first added.

**Plugin API v2** adds more hooks; [pick-tracks.rhai](examples/pick-tracks.rhai) uses all of them. All are optional, and v1 plugins keep working unchanged:

- `fn plugin_info()` returns `#{ api: 2, menu: [...], commands: [#{ name: "...", key: "Ctrl+Alt+5" }], permissions: ["changes"] }`. `api_version()` tells a script which API the player has (2).
- `fn on_track_change(track)` and `fn on_playback(state)` (`"playing"`, `"paused"` or `"stopped"`) return a line for **Plugin details**. A track is a map with `path`, `title`, `artist`, `album`, `album_artist`, `genre`, `date`, `tracknumber`, `discnumber`, `length` (seconds), `rating` and `play_count`; missing texts are empty and missing numbers are `()`.
- `fn on_menu(item, tracks, playlist)` runs when you choose the plugin's entry under **Plugins** in the track context menu. `fn on_command(name, tracks, playlist)` runs when you press the command's key inside the window. `tracks` are the selected tracks (or the playing one); `playlist` is `#{ name, count, tracks }` with up to 5,000 tracks.
- Both may return a status line or `#{ status: "...", changes: [...] }`. Changes are built with `set_tag(path, field, value)` (title, artist, album, album artist, genre, date, tracknumber, discnumber, comment, composer), `add_to_playlist(name, path)` (a new playlist is created if needed) and `remove_from_playlist(name, path)`.

Changes are applied only if the plugin asks for `permissions: ["changes"]` and you tick **Allow it to change tags and playlists** under its name in **Plugins**; this is off for every plugin. A plugin can only change tracks it was shown, smart playlists are left alone, and tags are written on a worker thread. Built-in keys win over plugin keys.

**Script panels** are panels of the free layout that a Rhai script draws, like JScript Panel in foobar2000. In **Edit layout**, click **+**, choose **Script panel** and pick a `.rhai` file; [now-playing-panel.rhai](examples/now-playing-panel.rhai) is an example. Right-click the panel to reload the script or choose another.

- `fn on_paint(width, height, now)` returns a list of shapes: `text(x, y, "...")` or `text(x, y, "...", #{ size, color, align })`, `rect(x, y, w, h, color)` (with an optional corner radius), `outline(x, y, w, h, color)`, `line(x1, y1, x2, y2, color)` and `cover(x, y, w, h)` for the playing track's artwork. Coordinates are whole pixels from the panel's top left corner. Colors are `"#rrggbb"`, `"#rrggbbaa"`, `[r, g, b, a]` or a theme color: `"text"`, `"weak"`, `"strong"`, `"accent"`, `"background"`.
- `now` is `#{ state, position, length, track }`: `"playing"`, `"paused"` or `"stopped"`, seconds, and the track map plugins get (or `()`). The panel paints again when one of these or its size changes.
- `fn on_click(x, y, now)` may return `"play_pause"`, `"next"`, `"previous"`, `"stop"`, `"mute"`, `"favorite"`, `"shuffle"` or `seek(seconds)`.
- `this` is a map the script keeps between calls, for its own state.

Panel scripts have the same limits as plugins (at most 2,000 shapes per paint) and cannot change tags, playlists or files. A script error is shown inside the panel.

## Discord Rich Presence

1. Open the Discord desktop client, then click **Discord** in Rust Player.
2. Enter the numeric Application ID for your app in the [Discord Developer Portal](https://discord.com/developers/applications).
3. Enable **Share what I’m listening to**. While playback is active, the player sends the title, artist and playback time to Discord. The album is shown in the artwork tooltip when available. Pausing or stopping clears the activity.
4. Enable **Look up artwork via Apple Music** to find public artwork. This sends track metadata to Apple's catalog. The lookup prefers an album match and can fall back to the same song and artist from another release. You can also save a public HTTPS image URL for the current track or a default asset from your Discord application. **Look up album covers via Deezer** optionally checks artist and album before Apple Music.

5. **Upload local covers when no online cover is available** is off by default. While sharing during playback, if no manual URL or catalog cover is available (including disabled searches or network failures), Rust Player can upload a re-encoded JPEG thumbnail of embedded or folder artwork to [Litterbox](https://litterbox.catbox.moe/tools.php) for one hour. Anyone with the link can view or copy the image. Discord may cache it longer. Turning this off stops future uploads and cannot retract previous ones. Only enable it for images you can share publicly. No audio, original filenames or tags are included in this upload.

**Refresh presence** sends the current playback state and retries an unsuccessful catalog lookup. The Discord window shows the lookup result and whether the desktop client accepted the artwork.

[Discord artwork support](https://discord.com/developers/docs/social-sdk/classdiscordpp_1_1ActivityAssets.html) · [Apple Search API](https://performance-partners.apple.com/search-api)

## Last.fm scrobbling

1. Create a [Last.fm API account](https://www.last.fm/api/account/create) to get an API key and shared secret.
2. Open **Settings → Integrations → Last.fm**, enter both values, and select **Connect to Last.fm**.
3. Approve the connection in your browser, return to Rust Player, and select **Finish connection**.
4. Turn on **Scrobble to Last.fm**. Optionally enable **Send Now Playing notifications** to publish the current track when playback starts. Both are off by default.

The player scrobbles tagged tracks longer than 30 seconds after half the track or four minutes of audio have played, whichever comes first. It sends artist, title, duration, and playback start time, along with album, album artist, track number, and MusicBrainz recording ID when available. Windows Credential Manager stores the API credentials and session. Pending scrobbles are stored in `lastfm-queue.json` in the player profile and retried after temporary errors, including after a restart. Use **Disconnect** to forget the saved connection and clear pending scrobbles. [Last.fm scrobbling rules](https://www.last.fm/api/scrobbling)

## Remote control

Rust Player can be controlled from a web browser, for example on your phone. It is off by default and opens no port until you turn it on.

1. Open **Settings → Integrations → Remote control** and turn on **Allow remote control over HTTP**. The default port is 8880.
2. Turn on **Allow other devices in the local network** only if a phone or another computer should reach it. Windows may then ask whether Rust Player may pass the firewall. Without it, only this computer can connect.
3. Open the address shown there and enter the **Access token**. The browser keeps it as a cookie.

The page shows the current track and position, play, pause, stop, previous and next, volume and mute, and your playlists; tapping a track plays it. Requests from addresses outside the local network are not answered. The token is stored in Windows Credential Manager; **New token** logs out every browser that used the old one. Scripts can use the same JSON API with `Authorization: Bearer <token>`; see [docs/REMOTE-CONTROL.md](docs/REMOTE-CONTROL.md).

**If the phone cannot open the page** although it works on this computer: a second firewall (for example Portmaster, ESET, Norton or Bitdefender) may block incoming connections before Windows sees them. Allow incoming connections from the local network for `rust-player.exe` there. A firewall rule belongs to one EXE file, so a copy in another folder needs its own. The phone must also be in the same network, not in a guest Wi-Fi.

## Playback and local data

Click or drag the progress bar to seek. Scroll over the **Volume** control to adjust the volume. Click the speaker to mute or restore your previous level. On restart, the last track and playback position are restored in a paused state.

Rust Player stores playlists, playback position, explicit **Play next** entries in
`queue.json`, listening activity, themes, fonts, plugin paths, and integration
settings under `%LOCALAPPDATA%\Rust Player`. Audio files stay at their original
paths. To keep everything next to the program instead, for example on a USB
stick, put an empty `portable.txt` beside `rust-player.exe`; the data then goes
into a `data` folder there. Apple Music artwork lookup, online lyrics search, Discord sharing, and Last.fm
scrobbling are separate features you can enable in the interface.

Rust Player keeps a metadata cache beside those settings. It stores tags and CUE track metadata, rebuilds itself if the cache becomes unreadable, and drops entries for tracks that are no longer in the library. Audio files are never moved or deleted by this process.

## Known limits and troubleshooting

| Symptom | What to check |
| --- | --- |
| Exclusive playback fails | Check the selected device's rates and channel layout, Windows exclusive-access settings, and whether another app owns the endpoint. Use Shared if you need both applications to play concurrently. |
| The bit-perfect indicator is missing | Check **Signal path** for the actual output mode, resampling, channel mapping, ReplayGain, software gain, DSP, transition fades and underruns. Use the [PCM and DAC checks](docs/TESTING.md#exclusive-playback) to verify the relevant part of the path. |
| A transition has a short gap | Check **Gapless playback** and the formats on both sides of the join. Rate or format changes require reopening the output. AAC/MP4 gapless trimming depends on the available metadata and decoder. |
| Windows media keys control another app | Enable **Settings → General → Use keyboard media keys** and make Rust Player the active Windows media session by starting playback. |
| Discord shows a placeholder | Enable artwork lookup or supply a public HTTPS cover URL or application asset. Check the lookup and RPC status in the Discord dialog. |
| A background falls back to the theme color | Open **Theme Editor** to check the file path and decoder message. Background files are limited to 64 MiB. An animation can contain up to 600 frames and 48 MiB of decoded image data after resizing. |

Native DSD without DoP, ASIO output, and video backgrounds are outside this build; DSF/DFF
are decoded to PCM unless DoP is on, and WavPack `.wv` files play with the limits described under
[Audio output](#audio-output). CUE support covers external single-file and multi-file
sheets plus embedded `CUESHEET` text in FLAC; a binary FLAC CUEDATA block is not read.
`cargo test` includes [headless UI tests](docs/TESTING.md#headless-ui-tests) that run the whole player without a window, a sound device or the internet. See the [manual regression checklist](docs/TESTING.md), [release notes](docs/RELEASE-NOTES-0.14.0.md), [release workflow (Windows PC only)](docs/RELEASE-WORKFLOW.md), and [completion report](docs/COMPLETION-REPORT.md).

[![Star History Chart](https://api.star-history.com/svg?repos=AikasAcc/rust-player&type=Date)](https://star-history.com/#AikasAcc/rust-player&Date)

## License

Rust Player is available under the [MIT License](LICENSE). Windows release archives
include `LICENSE`, `THIRD-PARTY-NOTICES.md` and a generated
`THIRD-PARTY-LICENSES.txt` with the collected upstream license texts.

