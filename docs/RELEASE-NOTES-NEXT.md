# Rust Player v0.9.0

Rust Player starts faster, changes tracks without freezing the window and finds lyrics on more services. Windows 10 and 11 x64.

**Faster start.** Loading the listening statistics compared every song with every other song. With 1,973 playlist entries and 1,371 songs in the listening history, the median time from program start to the first painted frame fell from 1.07 s to 0.23 s in a local test (three starts each, warm Windows file cache, a copy of the same profile). Larger histories gain more; cold-start times may differ.

**Smooth track changes.** Files are opened on a background thread. The window stays responsive on slow drives and network shares, and **Opening …** appears when opening takes longer than a moment. A second **Next** while a track is opening moves one track further.

**More lyrics.** Online search asks LRCLIB, NetEase Cloud Music and lyrics.ovh, in that order, and prefers time-synced lyrics. Each service receives only the title and artist. A new setting, off by default, saves found lyrics as `.lrc` or `.txt` next to the track without replacing an existing file. The side-panel preview is larger; the large view moved to **Tools → Large lyrics view**.

**Fixes and removals.** Dialog close buttons over the toolbar can be clicked again, the artwork window has a single close button, and unreachable lyrics services report a plain message. The Last.fm love buttons are removed; scrobbling is unchanged.

Download and extract **Rust-Player-v0.9.0-Windows-x64.zip**, then start **rust-player.exe**. Keep **Rust-Player-Updater.exe** beside the player for in-app updates. The standalone versioned EXE is the update payload.

The Windows release-mode regression suite passed 235 tests. The three lyrics services were queried once with a known song. DAC capture and listening checks remain outstanding.
