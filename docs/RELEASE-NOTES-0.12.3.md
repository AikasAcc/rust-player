## YouTube Music

- Sign in with **Add → Music services → YouTube Music → Sign in with Google OAuth JSON…**. Select a Google Desktop OAuth client file, then approve access in the browser. Client details and the session stay in memory.
- Use **+ Add → YouTube Music** to save songs. After YouTube confirms a write, an unmodified local copy updates without leaving search. Local edits are preserved.
- Search, queue and playback artwork request sharper images where available. The mini player requests artwork up to 768 px. Older thumbnails remain a fallback.
- On Windows, fullscreen entry now requires confirmation from the active video page after user interaction. Switching tracks clears stale fullscreen state.

## Linux preview

- Use **Ctrl+K** for online search and **Ctrl+F** to filter a playlist. YouTube plays in a separate WebKitGTK window with transport, queue, lyrics and Last.fm in Rust Player.
- Video playback requires system Python 3, PyGObject, GTK 3, WebKitGTK 4.1 and GStreamer codecs, including for AppImage users. See [setup](https://github.com/AikasAcc/rust-player/blob/v0.12.3/docs/MUSIC-SERVICES.md#linux-video-playback). Windows audio loopback visualizations are unavailable on Linux.
- Public search works without Google credentials. Google account sync requires YouTube Data API v3. Some saved or Music-only lists may be unavailable.

## Downloads

Use the Windows x64 ZIP or EXE, or the Linux x86_64 AppImage or tar.gz. The bare Linux binary is for the updater.

[Full changelog](https://github.com/AikasAcc/rust-player/compare/v0.12.2...v0.12.3)
