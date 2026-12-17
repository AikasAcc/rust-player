# Rust Player 0.11.0

Windows x64 and Linux x86_64 (preview).

## Highlights

- Browse albums in a grid. Hover over a cover to play the album, or right-click for playlist and queue actions.
- Drop an image on a playlist to set its cover. Choose an automatic collage or let the current theme supply a colored placeholder. Custom covers refer to the original file, so keep it in place.
- Choose artwork-based accents, reduce motion or keep the mini-player controls visible under **Settings → Appearance**.
- Review monthly and yearly listening time under **Activity → Overview**. Recording starts with this feature and uses UTC.
- Set a countdown or stop at the end of the current track under **Tools → Sleep timer**.
- Use **Tools → Find duplicates** to compare paths, identical files and possible alternate editions. Review suggestions before removing a playlist entry. The audio files stay on disk.
- Startup prepares fonts and indexes playlists in the background. Hidden spectrum panels stop sampling, and stopping playback cancels pending waveform analysis.

## Install and update

Extract the Windows x64 ZIP to a writable folder and run **rust-player.exe**. If an older installation reports a missing updater, switch manually once using the ZIP. The built-in updater uses the standalone EXE asset.

On Linux, extract the x86_64 tar.gz archive and run `./rust-player` from the extracted directory. Linux desktop and device support is still in preview. The bare Linux binary is for in-app updates.

With startup checks enabled, automatic updates default to downloading verified stable releases and installing them on exit. Use **Settings → General → Updates** to change this. The header button installs an available update and restarts the player. Dismiss a single version with **×**. Hiding the button leaves automatic updates enabled.

## Verification and limits

The following checks cover the release candidate with the same player source code.

- [Windows RC10](https://github.com/AikasAcc/rust-player/actions/runs/49945767836) passed formatting, strict Clippy and 461 release tests on commit `400ae48`. The default run skipped 22 tests. Three of those passed separately for FFmpeg decode and seek, DSF fixture generation and stereo resampling.
- The RC9 to RC10 offline update on exit preserved the test library and matched the expected executable hash. The published GitHub update path still needs a live check.
- [Linux CI](https://github.com/AikasAcc/rust-player/actions/runs/49945767905) passed 450 tests and skipped 21 on the same commit. Package and updater checksums passed. The extracted player started under Xvfb. The screenshot confirms that the logo and sort arrow render without the optional symbol font.
- Hardware listening, long playback sessions, physical device changes and Wayland remain outside this verification.
- Check the SHA-256 file for your chosen download before running it.
