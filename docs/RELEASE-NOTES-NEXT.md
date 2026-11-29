# Rust Player v0.8.1

Rust Player opens faster on Windows 10 and 11 x64. Libraries with ordinary playlists now skip the smart-playlist metadata scan during startup. Saved smart playlists keep their entries and track IDs available while the background indexer checks their source tracks.

In a local Windows test with 1,973 playlist entries, median time to a visible window fell from 1.00 s to 0.82 s. The first painted interface appeared after 0.88 s, down from 1.02 s. Each build ran three times with the Windows file cache warm and playback restoration disabled. Cold-start times may differ.

Download and extract **Rust-Player-v0.8.1-Windows-x64.zip**, then start **rust-player.exe**. Keep **Rust-Player-Updater.exe** beside the player for in-app updates. The standalone versioned EXE is the update payload.

The Windows release-mode regression suite passed 212 tests. The smart-playlist refresh was also checked with two source playlists. DAC capture and listening checks remain outstanding.
