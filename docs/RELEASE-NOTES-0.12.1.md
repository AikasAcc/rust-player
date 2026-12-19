## YouTube playback on Windows

- Minimizing Rust Player on Windows now minimizes the embedded YouTube video with it. No separate video window opens.
- Restoring the player keeps the same video session and returns the video to its panel. Rust Player does not send a stop or pause command when minimized. Playback depends on YouTube and WebView2.
- Choose **Settings → Integrations → YouTube Music → Audio only** to disable video. Rust Player starts a matching local file or Jellyfin track from the beginning and continues in its source playlist. If no unique match exists, playback stops with a notice. This mode does not stream YouTube audio.
- Lyrics now use the playing video's YouTube Music timestamps when available. For other timed lyrics, right-click a line as you hear it and choose **Sync this line to video position**. **Reset timing** clears the adjustment. Changing tracks resets it automatically.
- Window button hints stay in the title bar, clear of the video panel.

## Downloads

- **Windows x64** · Extract the ZIP for the portable package or download the standalone EXE. The built-in updater uses the EXE.
- **Linux x86_64 preview** · Choose the AppImage or tar.gz archive. The bare binary is for the updater. This patch changes playback behavior only on Windows.
- Each download includes a corresponding SHA-256 checksum file.

[Full changelog](https://github.com/AikasAcc/rust-player/compare/v0.12.0...v0.12.1)
