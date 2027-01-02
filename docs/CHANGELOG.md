# Rust Player – Change Log

## v0.14.5

- Large playlists share unchanged track data across undo steps. Rust Player also frees the metadata index when it sits idle and reloads it when needed.
- The player reuses waveform geometry and spectrum calculations, batches track labels and reduces background overdraw. Animation timing and visual effects stay the same.
- On Windows, Rust Player shares read-only fallback font data and uses the segment heap.

## v0.14.4

- The playback bar and queue now show the current cover as soon as the window is restored, even if the song changed while Rust Player was minimized or fully covered.

## v0.14.3

- Lyrics searches ignore the 🅴 badge at the start or end of song titles. The displayed title stays unchanged. LRCLIB matches with a different duration can still supply plain lyrics.
- Rust Player now processes playback events and advances the queue even when the main window is minimized or fully covered.
- Jellyfin audio streams now have a 30-second timeout per read. Long tracks can keep the same connection open while data continues to arrive.

## v0.14.2

- Queue songs directly from YouTube Music, SoundCloud and Spotify search results. Click **+ Add** or right-click a song and choose **Add to Play Queue**. Spotify playback is available on Windows.
- Keep your playlist unchanged. Queued songs play in the order you choose, then playback returns to the previous playlist or search results, including shuffle order.
- Pending search entries survive a new search and a player restart. You can queue the same song more than once.

## v0.14.1

- The spectrum reuses frequency bands at the same sample rate. While waiting for new artwork, the player avoids repeatedly redrawing a static accent or background.
- Artwork colors and playlist backgrounds fade smoothly when tracks change, including when you skip again during a transition. Adjust the two fade durations independently in Settings.
- On Windows, Spotify playlist discovery waits for delayed rows and SoundCloud can fill gaps in artist feeds.
- Linux desktop controls now use Playwire and zbus 6. The player publishes track metadata and playback state over MPRIS.
- Profile imports reset converter paths and plugin permissions, remove CLAP slots from active settings and saved presets, reject network paths and turn off remote control, DLNA and online integrations. Review the import dialog before replacing a profile.
- Rust Player now verifies an Ed25519 signature as well as SHA-256 before installing an update. Update preferences are unchanged.
- Updated the JSON and font dependencies and split the playlist and transport UI into smaller modules.

## v0.14.0

- Home brings together frequently played tracks, playlists and recent listening. Play or queue a featured track without leaving Home.
- Choose Liquid or Satin under **Settings → Appearance → Player**. Liquid adds reflective controls and a record sleeve that picks up the artwork color.
- **Appearance → Wallpaper** adds Drift, Breathe, Orbit and Aurora. Adjust speed and intensity, or keep animation off. Aurora also works without artwork.
- Playlist navigation, search, queue controls and artwork have been refined. Windows animations use the fastest detected active display as their target.
- The player prepares upcoming local tracks and can prefetch a Spotify page on Windows. The Spotify Web Player still controls playback and may limit rapid skips. The experimental SpotiAds script is not included.
- Rendering uses smaller meshes for reflections and reuses the animated crop across wallpaper tiles. Home avoids unnecessary work when ranking large listening histories.

## v0.13.2

### Personalization

- Click the name at the top left to edit it in **Appearance → Header & icon**. The text stays in place. Clear it to restore Rust Player.
- Choose one of ten icon colors or import a PNG, ICO, JPEG or WebP. Windows now loads the saved choice at startup and gives each pinned icon a distinct file to avoid stale colors.
- Alt+Tab shows the song and artist during playback. Existing custom title formats for local tracks are preserved.

### Spotify on Windows

- Rapid skips now prioritize the latest selection. The player checks the track identity and waits for playback progress before accepting a new track.
- A stalled session can reconnect once. Spotify still controls playback availability and ad breaks.
- The taskbar controls follow the current Rust Player queue during Spotify playback.

## v0.13.1

### Playback

- **Match loudness automatically** now remembers a correction for each song across restarts. On first play, it measures five seconds of audible music, then eases into a fixed level. Use **Clear learned levels** to start over.
- Spotify gets up to 4 dB of extra compensation at low volume. You can adjust **Spotify level** independently. The master volume stays unchanged.

### Spotify and display

- On Windows, connect Spotify from the sidebar and refresh playlists without importing a file. The sidebar shows progress while scanning. Playback and library access depend on the Spotify Web Player.
- The Spotify playback timer now advances between status updates.
- Spectrum animations adapt to the display refresh rate. Enable **Limit to 30 FPS** to reduce power use.
- Refined the header, track details and theme colors.

## v0.13.0

## Music and playlists

- Search SoundCloud by artist, handle or title. Open an artist card to browse that profile’s uploads.
- On Windows, connect the Spotify Web Player to browse playlists and control playback from Rust Player. Availability depends on Spotify, your account and region.
- Right-click the currently playing track to save it to a local playlist. Streaming plays now appear in Listening activity.
- Improved crossfades for mixed playlists and reduced background work during web playback.

## Covers and profiles

- Right-click a playlist and choose **Generate cover** for a randomized 2×2 collage. The progress message clears when generation ends. **Remove cover** restores the themed placeholder.
- Export and import a profile ZIP to transfer settings, themes, playlists and listening history. Keep the archive private.

## v0.12.3

### YouTube Music

- Sign in with **Add → Music services → YouTube Music → Sign in with Google OAuth JSON…**. Select a Google Desktop OAuth client file, then approve access in the browser. Client details and the session stay in memory.
- Use **+ Add → YouTube Music** to save songs. After YouTube confirms a write, an unmodified local copy updates without leaving search. Local edits are preserved.
- Search, queue and playback artwork request sharper images where available. The mini player requests artwork up to 768 px. Older thumbnails remain a fallback.
- On Windows, fullscreen entry now requires confirmation from the active video page after user interaction. Switching tracks clears stale fullscreen state.

### Linux preview

- Use **Ctrl+K** for online search and **Ctrl+F** to filter a playlist. YouTube plays in a separate WebKitGTK window with transport, queue, lyrics and Last.fm in Rust Player.
- Video playback requires system Python 3, PyGObject, GTK 3, WebKitGTK 4.1 and GStreamer codecs, including for AppImage users. See [setup](https://github.com/AikasAcc/rust-player/blob/v0.12.3/docs/MUSIC-SERVICES.md#linux-video-playback). Windows audio loopback visualizations are unavailable on Linux.
- Public search works without Google credentials. Google account sync requires YouTube Data API v3. Some saved or Music-only lists may be unavailable.

## v0.12.2

- On Windows, the embedded YouTube video no longer covers the Tools menu, other popups or dialogs. You can click the controls over the video without resizing or restarting playback.
- Closing the menu restores the full video area.

## v0.12.1

- Minimizing Rust Player on Windows now minimizes the embedded YouTube video with it. No separate video window opens.
- Restoring the player keeps the same video session and returns the video to its panel. Rust Player does not send a stop or pause command when minimized. Playback depends on YouTube and WebView2.
- Choose **Settings → Integrations → YouTube Music → Audio only** to disable video. Rust Player starts a matching local file or Jellyfin track from the beginning and continues in its source playlist. If no unique match exists, playback stops with a notice. This mode does not stream YouTube audio.
- Lyrics now use the playing video's YouTube Music timestamps when available. For other timed lyrics, right-click a line as you hear it and choose **Sync this line to video position**. **Reset timing** clears the adjustment. Changing tracks resets it automatically.
- Window button hints stay in the title bar, clear of the video panel.

## v0.12.0

### Library and playback

- Browse artist pages, filter playlists, group releases with guest artists and use the mouse side buttons to navigate.
- Click a queue entry to play it. Queue covers are optional under Settings → Appearance → Player.
- Browse your Jellyfin library, add tracks to playlists and choose streaming quality. Original playback shows the available codec and bitrate.
- Improve startup and large-playlist handling, reduce obsolete artwork work and keep notifications from resizing the transport bar.

### Windows music services

- Search YouTube Music for songs, artists and albums. Play videos with the Rust Player transport, queue, shuffle and fullscreen controls. Matching local files take priority.
- Import playlists from supported services. Spotify imports provide metadata, not direct Spotify audio. Catalog and playback availability depend on the provider, region and WebView2.
- Enable **Settings → Appearance → Player → Show the waveform in the seekbar** to build YouTube waveforms as you listen. The local cache stores peak levels, not audio. Skipped portions fill in when played. This requires Windows process loopback support.
- Open your own YouTube playlists in the sidebar and save a search result to a connected playlist with **+ Add**. Writing to Google requires a Desktop OAuth client and sign-in. Local playlists stay local.
- Minimizing Rust Player moves the YouTube video into a small visible window. Resizing the video no longer ends playback. Settings stay beside the video.
- YouTube tracks support expanded lyrics, higher-resolution mini player art and Last.fm scrobbling.
- The compact video controls hide when the pointer leaves the video. Play and pause use pixel-aligned centers.
- Discord artwork matching has additional fallbacks. Optional local artwork uploads are public and disabled by default.

## v0.11.1

- Build the Linux preview on Debian 12 and check glibc requirements before packaging.
- Show ALSA in audio setup and the signal path on Linux. Keep Windows output preferences when using a portable profile on Linux.
- Use platform-neutral messages for shared audio device errors.

## v0.11.0

- Browse albums in a grid, add playlist covers and choose artwork-based accents.
- Review listening charts, set a sleep timer and find duplicate tracks without deleting audio files.
- Control automatic updates and install verified updates directly from the header.
- Improve startup and large-library navigation. Stop waveform work on playback stop and spectrum analysis when hidden.
- Keep the logo and sort direction visible without optional symbol fonts, including on Linux.

## v0.11.0-rc10 (local preview)

- Stopping playback now cancels pending waveform analysis. Invalid waveform cache entries are rejected before loading.
- Duplicate review wraps actions in narrow windows and shows full titles on hover. The player rechecks that a track can still be removed before changing the playlist.
- The project README now shows the library, album grid and appearance settings using sample tracks.

## v0.11.0-rc9 (local preview)

- Align the playback buttons vertically in the main window and mini player across theme densities.

## v0.11.0-rc8 (local preview)

- The spectrum now collects samples only when its panel or transport display is visible. Hidden tabs and minimized windows stop requesting samples. Multiple views share the same analysis.
- The display respects the 30 or 60 Hz analysis limit during scrolling and clears old levels on track changes. The transport reserves space for the optional spectrum on medium-sized windows.
- The FFT reuses precomputed coefficients. Audio output and the playback engine are unchanged.

## v0.11.0-rc7 (local preview)

- Switching playlists or sorting no longer copies the entire library into the metadata worker. Changing volume also avoids rebuilding the album grid and rewriting the queue.
- Scans use fewer temporary buffers and skip redundant file opens when an entire folder is missing. Cached tags stay available.
- The album grid skips offscreen artwork. Hover over a truncated album or the current track to see its title.
- Mini-player controls stay visible under the pointer. Streams without a timeline use a shorter panel. Escape closes the floating window.
- Updates allow up to five minutes for the binary download. Locked or read-only player files produce a clearer error. If both restart and rollback fail, the player keeps the previous executable and reports its location.

## v0.11.0-rc6 (local preview)

- Playlist tiles without artwork now vary by playlist name within the active theme. Favorites keeps its heart. Your images and album collages are unchanged.
- Click **Update** next to the logo to download, verify and restart. The small **×** dismisses that version only. Restore it or hide the button for all versions under **Settings → General → Updates**.
- Automatic updates are enabled by default when startup checks are enabled. The player downloads stable releases in the background, checks SHA-256 and installs a completed update on exit without reopening. Turn automatic updates off to keep manual installation. Hiding the button does not disable automatic updates.

## v0.11.0-rc5 (local preview)

- The player prepares its default fonts while Windows creates the graphics context. Saved custom fonts still take precedence and invalid files fall back to the default set.
- The initial metadata scan and the cache cleanup share a single snapshot of the library paths. The selected playlist is scanned first. Repeated entries keep their order and the cache retains files from other playlists.
- Standard sorting and grouping for the selected playlist now run on the indexing worker at startup. Changing the sort during a scan takes priority over the initial order. Custom expressions still use the current playback and favorites data.

## v0.11.0-rc4 (local preview)

- Playlist placeholders now use scalable vector artwork. This reduces memory use when a large header cover is visible and avoids missing symbols with custom fonts.
- The cover cache reuses its worker across changes and ignores obsolete results.
- **Tools → Find duplicates** now separates possible editions from exact matches. Recognized suffixes include live recordings, radio edits, album versions and remasters. Duration may differ in this group. Review the recordings before removing a reference. A scan never deletes files.

## v0.11.0-rc3 (local preview)

- Added custom and automatic playlist covers, playlist accents, cover sizing and total duration.
- Added listening charts with daily tracking, spectrum width and color controls, and file sizes and formats in duplicate review.

## v0.11.0-rc2 (local preview)

The library and settings now share a set of vector icons. Hover over an album for quick playback. The playback bar has a larger play button and a seek handle on hover. Expanded lyrics highlight the current line, and the mini-player keeps controls over the artwork.

## v0.11.0-rc1 (local preview)

- Added an album grid with playback, queue and playlist actions, a sleep timer, duplicate review and local listening summaries.
- Added cover accents, motion preferences, mini-player controls that hide when idle, line and oscilloscope views.
- Changed Windows updates to use a temporary copy of the player. A permanent updater executable is no longer required.
- Cached the short list of playlist filter suggestions and separated album thumbnails from small row artwork.

## How to read this file

- **Added** – something new you can use.
- **Fixed** – something that did not work correctly before.
- **Changed** – something works differently now.
- **Still not included** – a feature that is often asked for but is not in this build.

Unless a line says “edit tags”, “ReplayGain”, “dynamic range tags” or “rename”, Rust Player never writes to your music files. Your songs stay where they are.

## Unreleased

**Added**

- **Linux preview (x86_64, X11 and Wayland):** Rust Player now also builds for Linux. A GitHub Actions job builds and tests it, starts it on a virtual screen and packs a `.tar.gz` with a `.desktop` file. Media keys use MPRIS, global hotkeys work on X11, tokens are kept in a file only your user can read, Discord Rich Presence uses the Linux socket, **Set as default audio player** uses the desktop's `mimeapps.list`, CD ripping reads `/dev/srN`, and in-app updates replace the Linux binary after checking its SHA-256. WASAPI Exclusive, taskbar buttons and CLAP editor windows stay Windows-only; the app says so where they would appear. Not yet tested on real Linux desktops.

**Did not change**

- The Windows build behaves as before.

## v0.10.0

The stable release of v0.10.0 for Windows 10 and 11 x64. The in-app updater offers it to v0.9.0 and to the three previews. It contains everything from v0.10.0-rc1, rc2 and rc3 below; the program is the same as rc3, only the version number changed.

**What is new since v0.9.0, in short**

- **Playlists and the library:** your own columns and title formats in the style of foobar2000, sorting by any column, an album list, watched folders, ratings and the date a track was added, foobar2000-style queries for search and smart playlists, and faster search, scans and start with large libraries.
- **Playback:** Opus, internet radio, crossfade, native DSD as DoP, SACD images, more formats through FFmpeg, music inside ZIP and 7z archives, and a DSP chain with volume leveler, limiter, presets and CLAP plugins.
- **Tools:** renaming and moving files by their tags (with undo), a converter, CD ripping with MusicBrainz and AccurateRip, tags from MusicBrainz and Discogs, identifying tracks by sound, dynamic range, file checks and ABX.
- **Network:** a remote control for phones and browsers, media servers in the local network, and Rust Player as a UPnP/DLNA media server and renderer with an OpenHome queue.
- **Look and use:** a free panel layout, layout presets, a spectrum and a waveform seekbar, global hotkeys, script panels, plugin API v2 and a portable mode.

New features that touch the network, your files or the sound are off until you turn them on.

**Still not checked**

- Digital captures at the DAC input and listening tests, DoP on a DAC with a DSD indicator, real SACD rips and the manual checklist were not performed for this release. The remote control from an Android phone, UPnP with BubbleUPnP as renderer and the OpenHome queue were checked by the user with rc3.

**Still not included**

- VST plugins, native DSD over ASIO without DoP, DSD inside WavPack, DST-compressed SACD images and ASIO in the release ZIP.

## v0.10.0-rc3

The third preview of v0.10.0. It is marked as a pre-release on GitHub; the in-app updater of stable versions does not offer it. Everything below is new since v0.10.0-rc2 and comes from testing rc2 with a phone and real UPnP apps.

**Added**

- **Added:** A shared queue for apps such as BubbleUPnP (OpenHome). Turn on **Settings → Integrations → UPnP / DLNA → Keep the queue here (OpenHome)**; it is off by default. The app then keeps its queue in the **UPnP renderer** playlist: the phone and Rust Player show the same list, adding, removing and skipping work from both sides, and Rust Player plays the list on by itself, also when the phone is off. Cover art the app sent is shown on the phone again.

**Fixes found while testing**

- **Fixed:** With a VPN or a network accelerator running (one that routes all traffic through an address such as 198.18.0.1), Settings showed that address for the remote control and the UPnP devices, and the UPnP devices announced themselves there. Phones and TVs in the home network could not reach it. Rust Player now uses the computer's address in the home network.
- **Fixed:** With both UPnP options on, the renderer told other devices that it accepts no file types. Apps such as BubbleUPnP then sent no tracks to Rust Player: only Stop worked, not playing, skipping or the next track.
- **Fixed:** A track another device sent now stops at its end, so the sending app plays its next track itself. Before, Rust Player moved on to older entries of the "UPnP renderer" playlist. Play after Stop starts the sent track again instead of a track from the selected playlist.

## v0.10.0-rc2

The second preview of v0.10.0. It is marked as a pre-release on GitHub; the in-app updater of stable versions does not offer it. Everything below is new since v0.10.0-rc1.

**Fixes found while testing**

- **Fixed:** DSF and DFF files showed a length 64 times too short, for example 4.7 seconds for a five-minute track. The seek bar and the length column now show the real length. This bug was present since DSD playback was added.
- **Fixed:** The login page of the remote control could not be used in a browser: it answered "Request from another site". Logging in and out from a phone or browser works now.

**SACD images**

- **Added:** SACD images (`.iso`) open like a CUE sheet: every track of the stereo area becomes a playlist entry with its title, performer and the album name from the disc. Discs with only a multichannel area show that area instead.
- **Added:** The tracks play like DSF files: converted to PCM, or as DoP to a DAC that supports it, with seeking.
- **Changed:** DST-compressed images cannot be played, because there is no DST decoder with a license Rust Player can use. Starting such a track shows a message that says so. ISO files that are not SACD images are skipped when you add a folder.

**UPnP media server and renderer**

- **Added:** Rust Player can share its playlists in the local network as a UPnP/DLNA media server. Other devices see each playlist as a folder and play its local files, with seeking.
- **Added:** Rust Player can be a UPnP renderer: other devices send it a track and control play, pause, stop, seeking, volume and mute, and see its state change. Tracks sent here are kept in the **UPnP renderer** playlist.
- **Added:** Both are in **Settings → Integrations → UPnP / DLNA**, off by default, with the name other devices show and the port. They answer only addresses of the local network and accept only http addresses to play.
- **Changed:** The remote control and the UPnP devices share one small web server inside Rust Player. Nothing changes for the remote control.

**Remote control**

- **Added:** A small web page and JSON API to control Rust Player from a browser or script: play, pause, stop, previous and next, seek, volume and mute, the playlists, and playing a track from them. Similar to beefweb for foobar2000.
- **Added:** **Settings → Integrations → Remote control**, off by default. It listens on this computer only unless you allow other devices in the local network, and it never answers addresses outside it. Every request needs an access token, which is kept in Windows Credential Manager and can be replaced.
- **Added:** The API is described in `docs/REMOTE-CONTROL.md`.

**Large libraries**

- **Changed:** Rust Player starts faster with large libraries. It now reads the playlists and the play statistics at the same time, and reads the statistics in less than half the time it took before. With 250,000 tracks the files are read in 0.6 s instead of 1.5 s.
- **Changed:** Sorting by a custom format is about twice as fast. Searches and columns that use ratings or play counts are a little faster.
- **Added:** Measurements with 100,000 and 250,000 generated tracks in `docs/LARGE-LIBRARIES.md`: start, search, sorting, smart playlists, the album list, saving and memory. The benchmark is `benchmarks::large_library_scale`.

**Script panels**

- **Added:** A new panel for the free layout, **Script panel**, whose content a Rhai script draws: text, rectangles, lines and the cover, with click handlers that play, pause, skip or seek. Similar to JScript Panel in foobar2000.
- **Added:** An example panel, `examples/now-playing-panel.rhai`, in the source code: cover, title, rating, time and a progress bar you can click.
- **Changed:** Panel scripts run under the plugin limits, are read on a worker thread and cannot change tags, playlists or files. Nothing changes unless you add a script panel.
- **Fixed:** Plugin menu entries could fail with "Size of object map too large" when used on more than about 20 tracks.

**Plugin API v2**

- **Added:** Plugins can describe themselves in `plugin_info()` (API version 2) and get new hooks: a track change with all its tags, rating and play count, playback started/paused/stopped, their own entries in the track context menu under **Plugins**, and commands with a key inside the window.
- **Added:** Menu entries and commands see the selected tracks and the open playlist. They may ask to write tags and to add tracks to or remove them from playlists.
- **Added:** Such changes need your permission per plugin: **Plugins → Allow it to change tags and playlists**, off by default, shown only for plugins that ask for it. A plugin can only change tracks it was shown. Plugins still cannot open files, programs or the network.
- **Added:** A second example, `examples/pick-tracks.rhai`, in the source code.
- **Changed:** Nothing for existing plugins: `on_track(title, artist, album)` works as before. Scripts now have more room (200,000 steps per call, lists up to 5,000 tracks) so they can look at a whole playlist.

**Ratings and play statistics**

- **Added:** Right-click tracks → **Rating** gives them one to five stars or clears the rating. It works for several selected tracks at once.
- **Added:** Rust Player now notes the date each track is added to the library. Tracks added before this update have no date.
- **Added:** New fields `%rating%` and `%added%` for columns and formats, next to `%play_count%`, `%first_played%` and `%last_played%`. New function `$repeat(text,n)`, and two column presets: **Rating** (stars) and **Added**.
- **Added:** Search and smart playlists understand `rating` and `added`, for example `rating GREATER 3 SORT DESCENDING BY rating` or `added DURING LAST 2 WEEKS`. Smart playlists that use ratings update themselves when you rate a track.
- **Added:** Ratings already stored in the files (POPM in MP3, RATING in FLAC and Ogg, from Windows Media Player, MusicBee or foobar2000) are read and shown until you rate the track yourself.
- **Added:** **Settings → Playback → Also write ratings into the files' tags**, off by default. With it on, a rating is also written into the file on a worker thread.
- **Changed:** Nothing else. Ratings and dates are saved in `listening.json` with the play counts and follow files you rename in Rust Player. **Most played songs** still lists only tracks that were played.

**Queries and autoplaylists**

- **Added:** Search and smart playlists understand foobar2000-style conditions, written in capital letters: `HAS`, `IS`, `GREATER`, `LESS`, `EQUAL`, `AFTER`, `BEFORE`, `SINCE`, `MISSING`, `PRESENT` and `DURING LAST 2 WEEKS`, combined with `AND`, `OR`, `NOT` and brackets. Example: `artist HAS beatles AND (date AFTER 1965 OR playcount GREATER 3)`.
- **Added:** `SORT BY field` or `SORT DESCENDING BY field` at the end sorts the search result or the smart playlist.
- **Added:** Fields include title, artist, album, album artist, genre, date, track and disc number, length (`length LESS 3:00`), path, file name, play count, first played and last played.
- **Changed:** Smart playlists now update themselves in the background: when tracks are added or their tags change, after a counted play when the query uses play statistics, and every ten minutes for `DURING LAST` queries. The window no longer waits for this on large libraries.
- **Changed:** Nothing else: the simple search (`beatles help`, `artist:beatles -live`) works exactly as before. Lower-case words such as "is" or "has" stay normal search words.
- **Still not included:** Tag fields Rust Player does not read yet (they count as missing), and title formatting inside queries.

**Testing without a window**

- **Fixed:** Internet radio stations and tracks from media servers did not play: the player looked for them on disk and reported "Missing file". A library check could also mark them as missing.
- **Changed:** Playlist rows now have a name (number and title) for screen readers. The address and name fields of **Add… → Stream or radio address** are labelled too.
- **Added (for developers):** `cargo test` runs the whole player without a window and checks real user steps: DoP and its PCM fallback, radio, media servers, CD ripping with AccurateRip, Discogs tag lookup, and the transport buttons. The tests play into a pretend device, use pretend servers on this PC only, and never touch your library, your passwords or the internet. See [Headless UI tests](TESTING.md#headless-ui-tests).
- **Still not included:** Picture comparisons of the window (snapshot tests); the tests check names, values and what the player did.

**Native DSD (DoP)**

- **Added:** **Settings → Audio → Send DSD as DoP** plays DSF and DFF files natively on DACs that understand DSD over PCM, in WASAPI Exclusive or ASIO. DSD64 goes out as 176.4 kHz, DSD128 as 352.8 kHz, 24-bit, untouched.
- **Added:** **Signal path** shows “Native DSD as DoP” while it plays.
- **Changed:** Nothing by default. DoP only starts without software volume, ReplayGain, effects and Exclusive fades; if the device cannot open the DoP rate bit-perfectly, or the output is WASAPI Shared, the track is converted to PCM as before and a short message says so.
- **Still not included:** Native DSD over ASIO (without DoP), DSD inside WavPack, and checking that a DAC really locked to DoP; that needs a DAC with a DSD indicator (see the [hardware checks](HARDWARE-VERIFICATION.md#6-native-dsd-dop)).

**Media servers (UPnP/DLNA)**

- **Added:** **Tools → Media servers…** finds UPnP/DLNA media servers on your local network (a NAS, MinimServer, Plex, Jellyfin, Windows Media Player sharing and others), lets you open their folders and plays or adds their tracks.
- **Added:** Tracks from a media server keep their title, artist, album, number and length in the playlist, and you can seek in them.
- **Changed:** Nothing by default: the network is only searched while the window is open.
- **Still not included:** Cover art from the server, and converting or analysing tracks from a server. (Acting as a server or renderer: see **UPnP media server and renderer** above.)

**CD ripping**

- **Added:** **Tools → Rip audio CD…** reads an audio CD and saves the tracks with any converter format (FLAC, MP3, Opus, AAC or WAV), named and tagged by your file name pattern.
- **Added:** The disc is looked up on MusicBrainz by its disc ID; album, artists, titles, date, genres and MusicBrainz IDs are filled in and can be changed before ripping. Unknown discs can be named by hand.
- **Added:** Every track is checked against AccurateRip and marked "Accurate (confidence N)", "Not accurate" or "Not in AccurateRip". Set your drive's **Read offset** (from the AccurateRip drive list) once in the window so the check can match.
- **Changed:** Nothing by default: the player only touches the drive when you open the window.
- **Still not included:** Secure ripping with repeated reads, gap detection and hidden track one audio, CD-Text, and ripping a whole disc to one image with a CUE sheet.

**More tag sources**

- **Added:** Right-click → **Look up tags online…** (before: **Tags from MusicBrainz…**) can now also search **Discogs**. Discogs releases fill in title, artists, album, numbers, date, genres and styles, label and catalog number, and the front cover if you want it. You see every new tag before anything is written.
- **Added:** **Identify by sound** in the same window recognises tracks without usable tags: Chromaprint's `fpcalc.exe` fingerprints each file and AcoustID says which MusicBrainz recording it is. The album that most files belong to is offered first.
- **Added:** **Settings → Integrations → Tag sources** for your Discogs token, your AcoustID API key and the place of `fpcalc.exe`. Token and key are kept in Windows Credential Manager and sent only to Discogs or AcoustID.
- **Changed:** Nothing by default: without a token or key, the window works with MusicBrainz as before.
- **Still not included:** `fpcalc.exe` is not shipped with Rust Player; get it from acoustid.org. Files inside archives can be identified but not tagged.

**More formats**

- **Added:** **Settings → Playback → Decode other formats with FFmpeg** plays Musepack, TAK, TTA, WMA, AC-3, DTS and other formats the player cannot decode itself, using an FFmpeg you installed (the one set for the converter, or on PATH). Seeking works; title, artist, album and duration come from `ffprobe`. Nothing is downloaded.
- **Added:** **Settings → Playback → Play music inside ZIP and 7z archives**. Adding an archive adds the music inside it; tracks are extracted to a temporary folder before they play.
- **Changed:** Nothing by default: both settings start off.
- **Still not included:** Writing tags into files inside archives, encrypted archives, and 7z compression methods other than LZMA/LZMA2.

**Small tools**

- **Added:** Right-click → **Analyze → Dynamic range** measures the DR value of tracks and albums in the background, with progress and **Cancel**. The result shows up as `%dynamic range%` and `%album dynamic range%` (there is a **DR** column preset) and can be copied as a report.
- **Added:** **Write tags** in that window stores the values as `DYNAMIC RANGE` and `ALBUM DYNAMIC RANGE` dynamic range tags (the names foobar2000 uses) in FLAC, MP3, Ogg, Opus, M4A, WAV, AIFF, APE and WavPack files. Nothing is written unless you click it.
- **Added:** **Analyze → Check files** decodes whole files in parallel and lists decoding errors (with the position), FLAC MD5 mismatches and audio that ends early.
- **Added:** **Analyze → ABX compare** for two selected files, or one file and another you choose, with the score and the probability of guessing it.
- **Added:** The keys inside the window can be changed under **Settings → Hotkeys → Keys inside the window**, with several keys per command, conflicts shown, and new commands for seeking and volume.
- **Changed:** Nothing by default: the window keys stay as they were until you change them.
- **Still not included:** Reading DR tags written by other programs into `%dynamic range%`; only values measured here are shown.

**CLAP plugins**

- **Added:** CLAP effect plugins in the DSP chain: **Settings → Audio → DSP → CLAP plugins → Add plugin…** and pick a `.clap` file. Each plugin has its own switch, its place in the list and an **Edit** button that opens the plugin's own window. The plugins as a group move in the chain like any other effect.
- **Added:** What you set in a plugin's window is kept with your settings and in DSP presets.
- **Added:** Every plugin runs in a separate helper process. If a plugin crashes or stops responding, only that plugin is turned off; playback goes on, and **Retry** loads it again.
- **Changed:** Nothing for existing settings: no plugins are loaded until you add one.
- **Still not included:** VST plugins, and instrument plugins (a plugin needs an audio input to be used here).

**DSP chain**

- **Added:** **Settings → Audio → DSP** is now a chain: the effects run from top to bottom, and you drag a row (or use ↑ ↓) to change the order. Each effect has its own switch.
- **Added:** **Volume leveler** (evens out loud and quiet tracks slowly, by up to 12 dB, and leaves silence alone), **Mono / channel swap** and a **Limiter** that keeps every peak under a ceiling you choose.
- **Added:** DSP presets: save the whole chain under a name, load or delete it again.
- **Changed:** The signal path lists the effects in their order. During bit-perfect playback it says that DSP is off.
- **Changed:** Nothing for existing settings: the equalizer, FIR and crossfeed keep their order, and the new effects are off.
- **Still not included:** CLAP or VST plugins (CLAP: see above).

**ASIO output (build option)**

- **Added:** Builds made with `cargo build --features asio` play through ASIO drivers: **Settings → Audio → Output mode → ASIO**, with the driver, output channels and buffer size. Original samples reach the driver unchanged when its rate and sample format allow it; the signal path shows it.
- **Still not included:** ASIO in the release ZIP. Steinberg's ASIO SDK is licensed under GPLv3 or Steinberg's own agreement, which does not fit the MIT release. The README explains how to build it yourself.
- **Changed:** Nothing in the release build. A library saved with ASIO chosen plays through WASAPI Shared there.

**Free layout**

- **Added:** **Settings → Appearance → Free layout** turns the window's panels into tabs you can drag into splits and stacks: Library, Playlists, Playlist, Album list, Queue, Track, Cover, Lyrics and Spectrum. It starts from the layout preset you use.
- **Added:** Several panels of a kind, for example two album lists. A further album list keeps its own levels.
- **Added:** **Edit layout** (in Settings and as a button beside the lyrics button) is needed to move, add (**+**) or close panels, so they cannot be torn apart by accident. Splitters can always be resized. **Reset layout** returns to Classic.
- **Changed:** Nothing, unless you turn the free layout on. The layout is saved with the library; turning it off brings back the fixed areas.

**Internet radio**

- **Added:** **Add… → Stream or radio address** plays internet radio and other HTTP(S) audio streams (MP3, AAC, Ogg Vorbis/Opus, FLAC). Give the station a name, or paste the address of a station playlist (`.m3u`, `.pls`); the first stream in it is used. Streams sit in playlists like songs.
- **Added:** The song a station is playing (ICY `StreamTitle`) appears as title and artist in the player, the Windows media controls, Discord and plugins. The station name is shown as the album.
- **Added:** M3U and PLS playlists keep stream entries and their titles on import and export. Before, addresses in imported playlists were skipped.
- **Added:** When the connection drops, the player reconnects a few times before it gives up with a message.
- **Changed:** Streams have no seekbar, waveform, gapless join or crossfade, and are not scrobbled to Last.fm or searched for lyrics. Tag editing, renaming, converting and ReplayGain measuring skip them.
- **Not yet:** HLS streams (`.m3u8` with segments) and HE-AAC (AAC+) at full quality; HE-AAC stations play their basic AAC layer only.

## v0.10.0-rc1

A preview of v0.10.0. It is marked as a pre-release on GitHub; the in-app updater of stable versions does not offer it.

**Playlist columns**

- **Added:** **Settings → Columns** lets you add your own playlist columns between title and time, such as Year, Genre, Format or Folder, and reorder, resize or remove them. Columns that do not fit a narrow window hide from the left.
- **Added:** Columns and the title column accept title-format expressions in the style of foobar2000: fields like `%album artist%`, optional sections in `[ ]`, quoted text in `' '` and functions like `$if2`, `$upper`, `$num` or `$replace`. A preview shows the result for the selected track; a broken expression shows what is wrong.
- **Added:** Click a column header (#, Title, Time or your own column) to sort the playlist by it; click again to reverse. An arrow marks the sorted column. Drag the left edge of your own columns to resize them.
- **Added:** Group headers can use an expression too, for example by genre, year or folder, with presets in **Settings → Columns**.
- **Added:** New fields `%play_count%`, `%first_played%`, `%last_played%` and `%favorite%`, with ready-made **Plays**, **Last played** and **Favorite** columns. Play times are recorded from now on; for songs played earlier they are taken from the latest 1,000 plays in your listening history. Dates are shown as UTC days.
- **Added:** An optional window title expression, shown in the taskbar and Alt+Tab while a track is loaded.
- **Changed:** Nothing changes until you add a column or a format; the title column keeps its artist link and the album headers stay as before.

**Opus and global hotkeys**

- **Added:** Opus playback (`.opus`, and Opus inside WebM, MKA and MKV) with the pure-Rust `symphonia-opus` decoder. Ogg Opus plays gaplessly: the encoder delay at the start and the padding at the end are removed, and seeking lands on the requested time.
- **Added:** ReplayGain uses the `R128_TRACK_GAIN` and `R128_ALBUM_GAIN` tags of Opus files when no ReplayGain tags are present, converted from the R128 reference level (−23 LUFS) to ReplayGain's (−18 LUFS).
- **Added:** **Settings → Hotkeys** assigns system-wide keys for Play/Pause, Stop, Next, Previous, seeking 5 s, volume, Mute, Favorite, Shuffle and showing the window. They work while Rust Player is minimized or in the background. Letters and digits need Ctrl, Alt or Shift; F-keys also work alone. Keys used for two actions, or already taken by another program, are marked; taken keys are retried every few seconds and become active once the other program releases them. No hotkeys are set by default.
- **Not yet:** Musepack (`.mpc`). The only pure-Rust decoder is at an early stage and does not plug into Symphonia, so it is left out for now.

**Album list and watched folders**

- **Added:** **Album list** in the sidebar shows every track of your playlists once, as a tree: artist, then album, then tracks in disc and track order, with the number of tracks per group. The **View** menu switches to Genre → Artist → Album, Year → Album, Artist → Title or Folder; **Custom…** takes title-format levels separated by `|`, like foobar2000's album list. Tags are grouped in the background, so large libraries do not freeze the window.
- **Added:** Double-click a group or track in the album list to play it. It plays from a playlist called **Album list selection**, which the album list fills each time. Right-click for **Add to queue**, **Send to new playlist** and **Add to playlist**.
- **Added:** **Watch folder…** in a playlist's right-click menu. New audio files in that folder and its subfolders are added to the playlist automatically, also files added while Rust Player was closed; changed tags are read again. Removed files are never taken out of the playlist; they show as missing as before. **Stop watching folder** ends it and keeps the tracks. No folder is watched unless you choose one.

**Renaming and moving files**

- **Added:** Right-click tracks → **Rename / move files…** renames them from their tags with a pattern such as `%album artist%\[%date% - ]%album%\%tracknumber% %title%`. A backslash starts a folder; presets cover common layouts. Files stay in their current folder or move below a folder you choose.
- **Added:** A preview lists every new name before anything happens. Characters Windows does not allow, like `? : * " < > |` and slashes inside a tag, become `_`; trailing dots and spaces are dropped, reserved names such as `CON` get a prefix and over-long names are shortened. Files that would end up with the same name, or where a file already exists, are left alone and marked. Nothing is ever overwritten.
- **Added:** Same-name `.lrc` and `.txt` lyrics move along (can be turned off). Optionally, folders left empty are removed. Playlists, play statistics, favorites and covers follow the files.
- **Added:** **Tools → Undo last rename** moves the files of the last rename back, also after a restart, and removes the folders the rename created.

**Converter**

- **Added:** Right-click tracks → **Convert…** turns them into FLAC, MP3 (V0, V2 or 320 kbps), Opus (96, 128 or 160 kbps), AAC (.m4a) or WAV. Anything Rust Player can play can be converted, including APE, WavPack, DSD and tracks of a CUE sheet.
- **Added:** Conversion uses encoders you already have: `flac.exe`, `lame.exe` and `opusenc.exe`, or `ffmpeg.exe` for all formats. They are found on PATH or set under **Settings → Converter**; Rust Player downloads nothing. WAV needs no encoder.
- **Added:** Converted files go next to the source or below a folder you choose, named by a pattern such as `%album artist%\[%date% - ]%album%\%tracknumber% %title%` or **Same name as the source**. A preview shows every name first; existing files are never replaced.
- **Added:** Tags and embedded covers are copied into the new files. ReplayGain tags can be copied, left out, or measured again on the converted file.
- **Added:** Several files convert at once (**Settings → Converter → Files at once**), with a progress bar per file and **Cancel**. A cancelled or failed file leaves nothing half-written behind. Your source files are only read.

**Tagging**

- **Added:** Several artists or genres per track. Type them separated by `;` in **Edit tags** (for example `Daft Punk; Romanthony`); each one is written as its own tag value, the way foobar2000 and MusicBrainz Picard do it. Files that already carry several values show them joined with `;`, and the **Artist** and **Genre** filter chips list every name on its own.
- **Added:** Right-click tracks → **Tags from MusicBrainz…** looks up the album on MusicBrainz, lists matching releases (year, country, format, track count) and shows a preview of title, artist and track number for each file before anything is written. It fills title, artists, album, album artist, track and disc numbers, date, MusicBrainz IDs and, optionally, the top genres and the front cover from the Cover Art Archive. Files are matched by track number, then by title. Rust Player asks MusicBrainz at most once per second and identifies itself only by program name, version and project page.
- **Added:** Right-click → **Cover → Embed image…** puts a JPEG, PNG, GIF or BMP into the selected files as front cover, replacing the old one. **Cover → Save embedded cover to folder** writes it as `cover.jpg` (or `.png`) next to the music, once per folder; an existing file is never replaced.
- **Changed:** The first start after updating reads the tags of your music once more, so that tracks with several artists or genres are listed correctly. An older Rust Player started afterwards rebuilds its own cache the same way.

**Spectrum and waveform seekbar**

- **Added:** **Settings → Appearance → Show a spectrum beside the volume** draws 28 bars from 40 Hz to 16 kHz next to the volume control. It shows what you hear right now, not what is being decoded ahead, and keeps moving while muted. The window then redraws about 30 times a second while music plays; when the setting is off, the spectrum costs nothing.
- **Added:** **Settings → Appearance → Show the waveform in the seekbar** draws the playing track's waveform as the seekbar; the played part is coloured. Clicking and dragging seek as before. Each track is read once in the background (the seekbar stays plain until then) and its waveform is kept in a small file (well under 1 KB) in the `waveforms` folder next to your playlists, so it appears at once next time. A changed file is read again.
- **Changed:** Nothing changes until you turn either option on.

**Faster search and library scans**

- **Fixed:** Searching a large playlist was about five times slower than it needed to be. Since search also looks at folder names, every search lowercased the full path of every track again. The path is now prepared once with the other fields. With 100,000 tracks a search takes about 3 ms instead of about 10 ms; results are unchanged.
- **Fixed:** Reading a library for the first time is about three times faster: in a local test with 100,000 files about 3.8 s instead of about 12 s. File sizes and dates now come from one folder listing instead of opening each file, each file is checked only once, and up to eight files are read at the same time instead of four.
- **Fixed:** Checking an unchanged library for changes (on start and after edits) takes about 0.9 s instead of about 4.8 s for 100,000 files.

**Portable mode, crossfade and layout**

- **Added:** Portable mode. Put an empty file named `portable.txt` next to `rust-player.exe` and playlists, settings, caches and logs are kept in a `data` folder beside it instead of `%LOCALAPPDATA%\Rust Player`. If that folder cannot be written (for example under Program Files), the player says so and keeps using the usual place. **Settings → About** shows when portable mode is on and opens the settings folder.
- **Added:** **Settings → Playback → Crossfade** overlaps the end of a track with the start of the next one for up to 10 seconds when the track changes on its own. Tracks of the same album still follow each other gaplessly, so live albums and mixes are not faded. Off by default; bit-perfect (Exclusive, unconverted) output is never faded.
- **Added:** **Settings → Appearance → Layout** places the playlists on the left or right, the queue and track panel on the left, right or hidden, and the playback controls at the top or bottom, with the presets Classic, Mirrored and Focus. The default stays as before.

**Updates**

- **Fixed:** A preview build such as this one is offered the final version by the in-app updater. Before, version numbers with `-rc` could not be compared, so a preview would never have been updated.

**Still not included**

- Internet radio and streams, a freely arranged panel layout, ASIO, VST plugins, UPnP/DLNA, Musepack and native DSD/DoP.
- Digital captures at the DAC input and listening tests are user-side checks and have not been performed for this preview. How crossfades sound has not been checked by ear.

## v0.9.0

**Starting and switching tracks**

- **Fixed:** Rust Player starts much faster when you have a long listening history. Loading the listening statistics compared every song with every other song; with 1,371 songs that alone took about 0.75 s before the window could appear. In a local test the first frame now appears after about 0.23 s instead of about 1.07 s.
- **Changed:** Opening a track happens in the background. The window no longer freezes while a file is opened, which matters most on slow drives and network shares. The previous track keeps playing until the next one is ready, and **Opening …** appears in the status line if that takes longer than a moment.
- **Changed:** Pressing **Next** again while a track is still opening moves one track further instead of landing on the same track. Pressing **Play** while the last track is still being restored at startup starts it as soon as it is ready.
- **Changed:** Skipping unreadable or missing files keeps the same order and messages as before.

**Lyrics**

- **Added:** Online lyrics search now asks **LRCLIB**, **NetEase Cloud Music** and **lyrics.ovh**, in that order. Time-synced lyrics are preferred; plain text is only used when no service has synced lyrics. The status line shows which service supplied them. Each service receives only the title and artist.
- **Added:** **Settings → Integrations → Save lyrics found online next to the track** writes a `.lrc` (synced) or `.txt` file beside the audio file. It is **off by default** and never replaces an existing lyrics file.
- **Changed:** The lyrics preview in the side panel uses a larger font, more line spacing and more of the panel height. The current timed line stands out from the others.
- **Changed:** The **Expand** button is gone from the lyrics panel. Open the large lyrics view from **Tools → Large lyrics view**.
- **Fixed:** When a lyrics service cannot be reached, the message says so in plain words instead of showing an operating-system error number. An error only appears when no service answered.

**Windows and dialogs**

- **Fixed:** Close buttons of dialogs that overlap the toolbar can be clicked. Before, Windows treated that area as the title bar and moved the whole player instead.
- **Changed:** The album artwork window has a single close button in its title bar and never grows past the screen, so the button stays reachable. `Escape` still closes it.

**Removed**

- **Changed:** The two Last.fm love buttons are removed. They could not show whether a track was already loved. Scrobbling and Now Playing notifications are unchanged.

**Still not included**

- Digital captures at the DAC input and listening tests are user-side checks and have not been performed for this release.

## v0.8.1

- The window opens sooner for libraries without smart playlists because startup skips a full scan of their source files.
- Smart playlists keep their saved results while the background indexer reads metadata. Refreshing a smart playlist reuses indexed source tracks.

## v0.8.0

These changes are included in the v0.8.0 Windows download. The published v0.7.0 download is not changed.

**Finding and organizing music**

- **Added:** Click an artist name in a track row to filter the playlist by that artist. The artist shown at the bottom left of the player is a link as well. Click the same link again to remove the filter, or remove its chip above the list. Clicking the link does not select or start the row.
- **Added:** Album headings in the playlist are clickable. They add an `album:` filter; clicking again removes it. The heading still shows the album artist as a prefix, but the filter uses the plain album tag, so albums with special characters now find their tracks instead of showing “0 matching tracks”.
- **Fixed:** Long titles, album names and artists are shortened with `…` to fit their column. Text is no longer cut in the middle of a letter or drawn past the column, and the time column leaves room for hour-long durations at every font size.
- **Fixed:** Backgrounds reach the window edges and continue behind the playback bar; there is no unpainted rim.
- **Fixed:** While scrolling, rows are no longer painted as half lines over the playback bar. Cover art, track number, title and the favorite heart stay inside the scroll area.

**Windows and lyrics**

- **Added:** The new **Floating mini player** button opens a small always-on-top window with cover art, title, artist, favorite heart, previous/play/next, shuffle and a seek bar. Closing that window switches the button off again.
- **Added:** The new lyrics button, or **Expand** in the Lyrics panel, opens a full-window lyrics view. Timed lines follow the song, are highlighted and can be clicked to jump to that position; **Back to library** returns to the normal view. Each song keeps its own lyrics scroll position.
- **Fixed:** The cover image dialog closes with its **×** button, with `Escape` and with the window close button. It no longer comes straight back after being closed.

**Playing music and reliability**

- **Fixed:** The play/pause button now follows the same playback state as the Windows taskbar controls and media keys.
- **Fixed:** Search results no longer drop a row when the playlist changes while the view is being rebuilt.
- **Unchanged:** The audio path, resampler defaults, ReplayGain handling and volume behaviour are the same as in v0.7.0. These are interface changes; no music file is rewritten for them.

Still **not** included: native DSD/DoP, ASIO, VST plugins, UPnP/DLNA and video backgrounds.

## v0.7.0

These changes are included in the v0.7.0 Windows download:

**Finding and organizing music**

- **Added:** A **Settings → General → Open from Windows** section lets you register Rust Player as the default app for the audio files it can play. After that, double-clicking a song in Explorer opens it in the player and starts playing it. The association is per user, needs no administrator rights, and can be removed again with the **Remove association** button.
- **Changed:** The horizontal scroll bar under the filter chips is hidden. You can still scroll the row with the mouse wheel or by dragging it; only the visible bar is gone.
- **Added:** A **Liquid glass** option under the background settings adds a slowly moving refractive sheen and a soft glass highlight to wallpapers and cover art. Glass strength and flow speed are adjustable, and the image files are not modified.
- **Fixed:** The **Apply** and **Cancel** buttons on **Settings → Appearance** are now at the top of the theme editor, so they remain visible while the settings below are scrolled.
- **Fixed:** Tags and file names in Japanese, Chinese, Cyrillic, Greek, Arabic, Hindi and other scripts no longer show as empty boxes. Windows system fonts are used as fallbacks for characters the built-in text fonts do not contain; normal English text looks unchanged.
- **Fixed:** If you change a song title in its tags, the saved copy shown in the **Play next** list now updates as well. Before, that copy could keep the old title. The order of the list and your files do not change.
- **Fixed:** A plain search in quotes (for example `"best of"`) now looks for that phrase instead of including the quote marks in the search.
- **Fixed:** An unfinished `missing:` search (for example `missing:tru`) is ignored instead of hiding all your songs.
- **Fixed:** Favorites that were out of step with the Favorites playlist are rebuilt when the library opens. Before, a song could show a filled heart without appearing in Favorites.
- **Fixed:** Playlist cover images are refreshed after a tag or cover change. Before, an old cover could stay on screen until the player restarted.

**Playing music**

- **Fixed:** Monkey's Audio (`.ape`) files now play at the correct volume and channel layout. Before, quiet or multi-channel samples could be wrong.
- **Fixed:** ReplayGain loudness tags are now applied to Monkey's Audio, WavPack and DSD files, just like other formats.
- **Fixed:** Longer FIR correction filters now work across audio packet boundaries. Before, a filter could be cut off early.
- **Fixed:** Seeking while a gapless song change is in progress now stays on the song you still see on screen.
- **Fixed:** A decode problem during a gapless hand-off now shows an error instead of quietly skipping the song.
- **Fixed:** Losing an audio device no longer freezes the player; the problem is shown in the status area.
- **Fixed:** If exclusive audio setup takes too long, the player now closes the worker cleanly instead of leaving it running.

**Saving your data**

- **Fixed:** Saved themes stay in the list after you close and reopen Settings, and the last chosen theme is shown again. Before, a theme created with **Save as new** disappeared unless you pressed **Apply** first.
- **Fixed:** A repeated save request no longer creates a second backup while one is already being written.
- **Fixed:** A damaged queue with extreme IDs is repaired when it loads, so new **Play next** entries always get usable numbers.
- **Fixed:** The same song counted twice in listening history because Windows spelled its path differently is now merged into one entry.
- **Fixed:** Saving lyrics you edited next to a song now replaces the old file instead of reporting “already exists”.
- **Fixed:** A failed temporary-file cleanup no longer marks a successful update as failed.
- **Fixed:** Clicking the update button twice no longer hands the same downloaded file to the updater twice.

**Release package**

- **Fixed:** The Windows download now includes the updater program and the license notices. The updater asset and its checksum are also produced for GitHub releases.

## Earlier stable release: v0.8.0

This release adds a floating mini player, a full-window lyrics view and clickable artist and album filters, plus playlist rendering and artwork-dialog fixes. The audio path is unchanged from v0.7.0 and the default sound settings stay the same. Automated build, lint and regression checks passed. Hardware capture and listening checks remain user-side checks and are not claimed here.

## Earlier stable release: v0.7.0

This was the previous ready-to-use release for Windows 10/11 x64. It added Explorer double-click, liquid-glass backgrounds, saved themes, wider font fallback and search fixes, plus codec, DSP, persistence and release-package fixes. The published v0.7.0 and v0.6.1 downloads are left unchanged.

### In one minute

- The library starts faster and shows titles and cover art sooner.
- More audio file types work.
- Favorites, playlists and the “Play next” list are more reliable.
- Settings are saved more safely, and damaged files are backed up.
- You can filter and search your music like in a real music library.
- If you change nothing in the audio settings, the sound is exactly as before.

## Finding music

- **Filter chips** above the track list let you click **Artist**, **Album**, **Genre** or **Year**. Click the same chip again to remove that filter.
- **All filters** opens the full list of values instead of only the most common ones. The small filter bar can be scrolled sideways with the mouse wheel.
- The playlist search understands plain words as well as `artist:`, `album:`, `title:`, `albumartist:`, `genre:`, `year:`, `path:`, `file:` and `missing:`. Quoted phrases, `AND`, `OR`, `NOT` and a minus sign in front of a word also work.
- **Smart playlists** save a search. You can refresh them later; sorting, favorites and undo/redo still work.
- You can sort by title, artist, album or duration. Each playlist remembers its own sort order.
- Every song row has a heart, so favorites can be set directly in any playlist.

## Playlists and playback

- Double-click a playlist (or **Favorites**) to play it. With shuffle on, a random song starts; otherwise the first song in the visible order plays.
- You can drag songs to reorder “Date added” playlists, select several rows for queue/favorite/remove actions, and undo or redo edits with `Ctrl`+`Z` / `Ctrl`+`Shift`+`Z`.
- The same file can be in several playlists. Each entry stays independent, even if the file name is the same in different folders.
- Favorites stay with the right song after files are reordered, renamed or moved. A favorite whose original song was removed disappears instead of becoming a “ghost”.
- The **Play next** list is restored after a restart. If you delete the song that is currently playing, **Next** now picks the actually next song.
- Tracks added explicitly to the queue are stored in `queue.json`. Old, missing entries are discarded on load.
- Favorites are still a normal playlist. No extra “Favorites” folder is created and no music files are copied or moved.
- M3U/M3U8/PLS playlists can be imported. M3U export can use relative paths, so the playlist and music folder can be moved together.
- Gapless transitions avoid locks in the active work loop, and a stuck handoff gives up after five seconds with a warning instead of waiting forever. The sound itself is unchanged.

## More file types

Now supported:

- **MP1 and MP2** – older MPEG audio files.
- **ADPCM in WAV and CAF** – older recordings.
- **MKA and MKV** – audio inside these containers; in MKV with video, the player picks a playable audio track.
- **Monkey's Audio (`.ape`)** – lossless files with seeking and CUE offsets.
- **WavPack (`.wv`)** – integer, float and hybrid files with seeking and title/artist/album/genre/year/track tags. Hybrid files play from the `.wv` part; the optional `.wvc` correction file is not used.
- **DSF and DFF (DSD)** – converted to high-rate PCM (DSD64 becomes 88.2 kHz) so normal audio devices can play them. This is **not** native DSD or DoP.
- **CUE sheets** – external sheets with one or several audio files, plus CUE text embedded in FLAC files. Each CUE track appears as its own entry.

Still **not** included: SACD-ISO, native DSD/DoP, DSD inside WavPack, ASIO, VST plugins, UPnP/DLNA, video backgrounds and binary FLAC CUEDATA blocks. AAC/MP4 gapless joins are not guaranteed because reliable delay metadata is not available.

Building from source now also needs CMake and LLVM/libclang for WavPack.

## Titles, covers and tags appear faster

- The title appears immediately. Full tags, embedded cover art and lyrics are read in the background and filled in when ready.
- Fast skipping no longer shows details from an older song.
- **Track properties** opens immediately and says “Reading tags…” until the full information arrives. Edits you make in the meantime are not overwritten later.
- In Track properties you can change title, artist, album, album artist and track number.
- With several songs selected, **Edit tags…** can keep, set or clear those fields, plus genre and year. CUE virtual tracks are skipped; edit their source file instead.
- **Scan and write ReplayGain** measures loudness in the background and stores tags only. The music itself is untouched.
- Double-click the cover to open it. **Save next to track** writes `cover.png` beside the song and never replaces an existing cover.
- With Last.fm connected, the now-playing panel offers **♥ Last.fm** and **♡ Last.fm**.

## Settings are safer

- Settings, playlists, listening history and playback state are written in the background. On a normal exit, the player waits until everything is on disk.
- A new file replaces the old one only after it was written completely. A crash during writing does not damage the existing data.
- After saving, the folder itself is flushed, so the new file survives a power failure.
- If a file is unreadable, the player makes a backup such as `library.invalid-…` and rebuilds the data. Old backups are never deleted automatically.
- A missing `queue.json` on first start is normal and does not create a backup.
- A damaged CUE block in a FLAC file is reported in the log folder instead of looking like “no CUE sheet”.
- Updates are downloaded with low memory use: the installer is checked while it is written to disk.

## Sound settings (optional)

- Under **Settings → Audio** there are four resampler levels: Fast, Balanced, High and Maximum. **High is exactly the old setting**, so leaving the setting alone changes nothing.
- **Apply bit-perfect preset** switches to WASAPI Exclusive, no conversion, no DSP, no ReplayGain, no software volume and no fades. If the device cannot accept the original format, playback fails instead of silently processing it.
- FIR correction files can now be twice as long (16,384 instead of 2,048 samples per channel).
- AutoEQ profiles, WAV FIR convolution and stereo crossfeed remain available and off by default.
- [Hardware verification](HARDWARE-VERIFICATION.md) explains what software checks, loopback captures and listening tests can and cannot prove. A digital capture on your device is still needed to claim hardware bit-perfect playback.

## Keyboard shortcuts

`Space` play/pause · `N` next · `P` previous · `S` stop · `M` mute · `F` favorite · `Ctrl`+`S` shuffle · `Ctrl`+`←`/`→` previous/next · `Ctrl`+`Z` undo · `Ctrl`+`Shift`+`Z` or `Ctrl`+`Y` redo. Shortcuts are ignored while typing in a text field.

## For troubleshooting

- `scripts/run-benchmarks.ps1` repeats the four slow tests and saves measurements.
- `scripts/run-frame-log.ps1` records interface frame times while you use the player. It never stops a player that is already open.

## What stays the same

- Existing playlists, favorites, listening history, shortcuts and settings remain valid.
- No music files are moved, renamed or deleted.
- Existing `library.json`, `playback.json` and listening history are reused automatically.

## Please check after installing

1. Two songs with the same sample rate and bit depth one after the other: is the join free of clicks?
2. Skip forward and backward during playback: do positions stay correct?
3. Open a `.mp1`/`.mp2`, an ADPCM WAV and an `.mka` file.
4. Open a FLAC with an embedded CUE sheet: are titles and start positions right?
5. Open a `.ape` file and seek forward and backward.
6. Open a `.dsf` or `.dff` file: are the ID3 title and duration right, and does seeking work?

## Installation

Download the Windows ZIP, extract it and start `Rust-Player.exe`. There is no installer. A `.sha256` file is provided so you can check the download. Keep the updater helper beside the player.

## Older versions

- [v0.5.0 notes](RELEASE-NOTES-0.5.0.md)
- [v0.4.0 notes](RELEASE-NOTES-0.4.0.md)
- [early draft notes](RELEASE-NOTES-DRAFT.md)
