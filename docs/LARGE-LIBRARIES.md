# Large libraries

Measured on 2026-12-06 with 100,000 and 250,000 generated tracks: what a
start, a search, a sort, a smart playlist, the album list and saving cost, and
how much memory the library takes. The benchmark is
`benchmarks::large_library_scale`; raw data of all runs is in
[`benchmarks/2026-12-06_large-library/`](benchmarks/2026-12-06_large-library/).

## Setup

- **Library:** one playlist with all tracks, 12 tracks per album and 4 albums
  per artist (20,834 albums for 250,000 tracks).
- **Tags:** each track has a title, artist, album, album artist, genre, year,
  disc and track number, length, and sometimes a rating.
- **Listening data:** every track has a date added, and every third track has
  plays. Rust Player keeps this since ratings and statistics, so `listening.json`
  grows with the library: 37 MB for 250,000 tracks.
- **Machine and settings:** Windows 11 Pro, AMD Ryzen 7 5700X, 32 GiB RAM,
  release build, one test thread.
- **Before and after:** "Before" is the code before this change (commit
  `feb114e`) with the same benchmark. Each value is the median of three runs.
- **Memory:** each step runs in a fresh process, because a heap keeps memory it
  once held and would distort the numbers. The value is the working set the
  step added.
- **Not measured here:** reading tags from the files. `benchmarks::tag_scan`
  measures that (see [BENCHMARK-REPORT.md](BENCHMARK-REPORT.md)), and it runs
  on a worker thread.

## Results

Times in milliseconds, memory in MiB. Rows marked *UI* run on the UI thread;
*start* runs before the window appears.

| Step | Where | 100k before | 100k after | 250k before | 250k after |
|---|---|---:|---:|---:|---:|
| Read `library.json` and `listening.json` | start | 565 | 200 | 1,542 | 614 |
| … only `library.json` | | 82 | 48 | 244 | 164 |
| … only `listening.json` | | 431 | 184 | 1,286 | 555 |
| Prepare search keys | worker | 28 | 29 | 67 | 63 |
| Build the playlist view (album order) | UI, once | 36 | 39 | 137 | 136 |
| Sort by title / artist / length | UI | 33–35 | 32–50 | 80–89 | 85 |
| Sort by `%rating%\|%artist%` | UI | 322 | 152 | 861 | 385 |
| Search one word | UI | 5 | 5 | 13 | 13 |
| Search `artist HAS … AND %date% AFTER 1990` | UI | 13 | 13 | 31 | 31 |
| Search `rating GREATER 3 SORT … BY rating` | UI | 94 | 74 | 247 | 194 |
| Smart playlist `added DURING LAST 2 WEEKS SORT BY artist` | worker | 2 | 2 | 5 | 5 |
| Album list (album artist, album) | worker | 69 | 64 | 171 | 145 |
| Serialize `library.json` | UI, each save | — | 7 | 16 | 17 |
| Serialize `listening.json` | UI, each play | 29 | 28 | 79 | 80 |
| Memory: library and listening data loaded | | 67 | 67 | 212 | 212 |
| Memory: plus the playlist view with tags | | 118 | 118 | 340 | 340 |
| Memory: plus the album list | | 144 | 144 | 404 | 404 |

The missing "before" value for serializing `library.json` with 100,000 tracks
was lost when the output was collected. The other two runs agree with the
value after the change.

## What was slow and what changed

- **Start.**
  - **Sorting the play statistics.** Loading `listening.json` sorted all
    songs by path, comparing paths part by part, and made a lookup key for
    each song while filling two maps. It now makes every key once, sorts by
    those keys and compares paths only between spellings of the same file.
  - **Reading both files at once.** Rust Player now reads `library.json` and
    `listening.json` at the same time. Start-up reading drops from 1.5 s to
    0.6 s with 250,000 tracks.
- **Lookup keys for paths.** Statistics, ratings, smart playlists and
  duplicate checks look up tracks by a key that ignores letter case and the
  kind of slash. Making that key walked the path part by part. Ordinary
  `X:\…` paths now take a direct route that gives the same key; a test checks
  the two against each other. This makes searches with ratings or play counts
  about a fifth faster.
- **Natural sort.** Custom sorts compare text so that "9" comes before "10".
  The comparison built new strings for every run of digits, millions of times
  per sort. It now compares bytes in place. Sorting 250,000 tracks by a
  custom format dropped from 0.86 s to 0.39 s.

## What is left

- **Saving after each play.** With 250,000 tracks, serializing
  `listening.json` takes 80 ms on the UI thread after every play. The write
  itself already happens on a worker thread. Moving the serializing there
  too would mean copying the play statistics first, which costs about as
  much.
- **Custom sorts.** A sort by a custom format still takes about 0.4 s at
  250,000 tracks, all on the UI thread. Formatting the sort key of every
  track is now the larger part of that.
- **Memory.** It grows linearly at about 1.6 KiB per track with the album
  list open.
  - **Duplicated paths.** The play statistics keep each path three times:
    as the saved spelling, as a lookup key and in the lookup table. A
    single table indexed by the key would need fewer copies; how much
    that saves is not measured yet.
  - **Why it waits.** That table needs its own save format, so it is left
    for a later change.
- **No query index.** Searches stay below 35 ms for 250,000 tracks unless
  they use statistics. An index for queries is not needed at these sizes.
