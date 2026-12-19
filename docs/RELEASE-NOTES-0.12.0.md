# Rust Player v0.12.0

## Library and playback

- Browse artist pages, filter playlists, group releases with guest artists and use the mouse side buttons to navigate.
- Click a queue entry to play it. Queue covers are optional under Settings → Appearance → Player.
- Browse your Jellyfin library, add tracks to playlists and choose streaming quality. Original playback shows the available codec and bitrate.
- Improve startup and large-playlist handling, reduce obsolete artwork work and keep notifications from resizing the transport bar.

## Windows music services

- Search YouTube Music for songs, artists and albums. Play videos with the Rust Player transport, queue, shuffle and fullscreen controls. Matching local files take priority.
- Import playlists from supported services. Spotify imports provide metadata, not direct Spotify audio. Catalog and playback availability depend on the provider, region and WebView2.
- Enable **Settings → Appearance → Player → Show the waveform in the seekbar** to build YouTube waveforms as you listen. The local cache stores peak levels, not audio. Skipped portions fill in when played. This requires Windows process loopback support.
- Open your own YouTube playlists in the sidebar and save a search result to a connected playlist with **+ Add**. Writing to Google requires a Desktop OAuth client and sign-in. Local playlists stay local.
- Minimizing Rust Player moves the YouTube video into a small visible window. Resizing the video no longer ends playback. Settings stay beside the video.
- YouTube tracks support expanded lyrics, higher-resolution mini player art and Last.fm scrobbling.
- The compact video controls hide when the pointer leaves the video. Play and pause use pixel-aligned centers.
- Discord artwork matching has additional fallbacks. Optional local artwork uploads are public and disabled by default.

## Downloads

- **Windows x64** · Extract the ZIP for the portable package. The standalone EXE is also used by the built-in updater.
- **Linux x86_64 preview** · Choose the tar.gz archive or the AppImage. The bare Linux binary is for the updater. Windows WebView2 features are unavailable on Linux.
- Each download has a matching SHA-256 file. Back up your profile before downgrading.

[Full changelog](https://github.com/AikasAcc/rust-player/compare/v0.11.1...v0.12.0)
