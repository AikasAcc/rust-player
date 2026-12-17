# Rust Player v0.11.1

Windows x64 and Linux x86_64 (preview).

## Linux compatibility

- The Linux package now builds on Debian 12. CI rejects binaries that require glibc newer than 2.36. This fixes the startup error about missing GLIBC_2.43 on older distributions.
- Audio setup, settings and the signal path now show ALSA. Windows-only WASAPI, ASIO and DoP controls are hidden on Linux.
- Portable profiles use PCM playback on Linux and keep their Windows output mode for the next Windows session. DSD files are decoded to PCM on Linux.

## Installation

- **Windows** — Extract the Windows x64 ZIP and run `rust-player.exe`. The built-in updater uses the standalone EXE. This patch makes no changes to Windows audio processing.
- **Linux** — Extract the Linux x86_64 tar.gz and run `./rust-player`. Install ALSA and a desktop portal with a file chooser or Zenity. If v0.11.0 cannot start because of glibc, download and extract this archive manually. Keep your existing data folder.
- Each archive and standalone updater binary has a matching SHA-256 file.

## Verification scope

The release candidate was tested on a Debian 13 virtual machine with X11, a virtual AC97 device and generated WAV audio. Physical audio hardware, extended listening and Wayland remain unverified for this patch.

[Full changelog](https://github.com/AikasAcc/rust-player/compare/v0.11.0...v0.11.1)
