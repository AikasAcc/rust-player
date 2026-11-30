# Benchmark report

Purpose: reproducible, machine-evaluable micro-measurements as the basis for the
UI-thread offload (audit item 6). **Limitation:** these are compute times in release
test processes. They are neither UI frame times nor audio measurements.

## Environment

- Windows 11 Pro, AMD Ryzen 7 5700X (8 physical / 16 logical cores), 31.93 GiB RAM
- Rust 1.100.0 (pinned via `rust-toolchain.toml`), Cargo's default release profile (no `[profile.release]` override in `Cargo.toml`)
- One ignored test per process, `--test-threads=1`; inputs pass through `black_box`
- Latest run `2026-11-30_145450` at commit `308dc96` (benchmark code committed; the
  three dirty files were unrelated line-ending and documentation changes). Its raw
  data is published in [`docs/benchmarks/2026-11-30_145450/`](benchmarks/2026-11-30_145450/):
  every `benchmark-*.csv`, every `benchmark-*.meta.csv` and `environment.txt`
  (without the local working-directory line).
- Earlier run `2026-11-26_072551`, commit `f0e05ad...` with a dirty worktree. Its
  numbers are kept below where they are labeled as the earlier run; its raw files
  were not archived in the repository.

## Reproduction

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/run-benchmarks.ps1
```

The script runs all five ignored benchmarks and archives the result under
`target/benchmark-runs/<timestamp>/`. To publish a run, copy its CSV files and
`environment.txt` to `docs/benchmarks/<timestamp>/` and drop the `cwd=` line, which
contains a local user path. The archive contains:

- `environment.txt`: timestamp, working directory, rustc/cargo versions, commit,
  dirty-file count, CPU, core counts, RAM, OS, profile and thread count
- `<benchmark>.out.log` / `<benchmark>.err.log`: complete test output
- `benchmark-*.csv`: raw rows, columns `scenario,size,micros`
- `benchmark-*.meta.csv`: process context as `key,value` — wall time, CPU user and
  kernel time (Windows `GetProcessTimes`), page faults, peak working set
  (`GetProcessMemoryInfo`), start time and profile

Manual equivalent, if the script is not available:

```powershell
cargo test --release --locked -- --ignored --nocapture --test-threads=1 benchmarks::library_search_scale
cargo test --release --locked -- --ignored --nocapture --test-threads=1 benchmarks::tag_scan
cargo test --release --locked -- --ignored --nocapture --test-threads=1 benchmarks::library_save_scale
cargo test --release --locked -- --ignored --nocapture --test-threads=1 benchmarks::media_read_scale
cargo test --release --locked -- --ignored --nocapture --test-threads=1 benchmarks::artwork_scale
```

## Process-level context of the latest run

| Benchmark | Wall | CPU user | CPU kernel | Page faults | Peak working set |
|---|---:|---:|---:|---:|---:|
| `library_search_scale` | 0.337 s | 0.312 s | 0.031 s | 33,571 | 70.1 MiB |
| `tag_scan` | 176.2 s | 10.2 s | 288.5 s | 765,920 | 468.9 MiB |
| `library_save_scale` | 0.186 s | 0.109 s | 0.047 s | 35,384 | 31.1 MiB |
| `media_read_scale` | 0.162 s | 0.031 s | 0.141 s | 1,963 | 7.4 MiB |
| `artwork_scale` | 20.5 s | 17.6 s | 2.8 s | 5,911,867 | 68.9 MiB |

CPU times are process-wide and quantized to roughly 15.6 ms by Windows; they can
exceed wall time when a benchmark uses worker threads (`tag_scan`). The working set
is the process high-water mark, not a per-scenario allocation. These values provide
context for outliers; the comparable numbers are the microsecond rows below.

`tag_scan` now creates 161,000 test files (1k + 10k + 50k + 100k). Most of its wall
and kernel time is file creation, not scanning: the four scans per size add up to
about 41 s. Its peak working set includes the 100,000-entry cache and result list.

## Library search and view construction

All times are in microseconds. The search ran seven times per size; the first value
includes cold-cache effects.

Latest run:

| Tracks | Build | Search 1 | Searches 2–7 (range) |
|---:|---:|---:|---:|
| 1,000 | 820 | 284 | 82–226 |
| 10,000 | 8,754 | 1,245 | 930–1,156 |
| 50,000 | 43,090 | 5,573 | 3,833–5,229 |
| 100,000 | 84,111 | 10,202 | 10,020–10,670 |

Earlier run (`2026-11-26`):

| Tracks | Build | Search 1 | Searches 2–7 (range) |
|---:|---:|---:|---:|
| 1,000 | 628 | 19 | 10–11 |
| 10,000 | 7,429 | 402 | 105–190 |
| 50,000 | 41,419 | 991 | 514–944 |
| 100,000 | 86,071 | 2,094 | 1,914–2,211 |

Interpretation: view construction is unchanged and scales approximately linearly.
A warm search over 100,000 tracks now takes about 10 ms instead of about 2 ms. The
benchmark's query was changed to a quoted phrase (`"not present"`) after the
earlier run so that the parser does not read `not` as an operator, and search
gained `genre:`/`year:` facets in between, so the two runs did not necessarily
measure the same work. A search runs once per edit of the search box after an
80 ms debounce, so 10 ms is still below a frame at 60 Hz. Whether the difference
is the query or the search code is an open point below.

## Metadata scan (1,000 to 100,000 files)

One cold pass (empty cache) and three incremental passes per size, over hard-linked
PCM WAV files in 12-file album folders. Times in milliseconds:

| Files | Cold | Incremental (range) | Incremental per file |
|---:|---:|---:|---:|
| 1,000 | 597 | 191–194 | ~0.19 ms |
| 10,000 | 1,427 | 494–556 | ~0.05 ms |
| 50,000 | 7,214 | 2,695–2,803 | ~0.055 ms |
| 100,000 | 14,361 | 5,376–5,673 | ~0.055 ms |

Earlier run (`2026-11-26`, 1,000 files only): 603 ms cold, 191–195 ms incremental.

Interpretation: both passes scale linearly from 10,000 files on. An incremental scan
reuses cached metadata when file size and modification time match, so it only reads
file stamps: about 5.5 s for 100,000 files, against about 14.4 s cold. The 1,000-file
row is dominated by fixed start-up costs (thread spawn, cache load and save). The
scan runs on the indexer worker, so these times delay metadata, not the window.
These figures concern metadata, not audio decoding.

## Persistence path — before and after the offload

`library_save_scale` measures three scenarios per size (three repetitions each):

- `save_json`: old path, serialization + `tempfile` + `fsync` + `persist` **in the calling thread**.
- `serialize`: only `serde_json::to_vec`.
- `ui_path`: serialization + enqueuing in the background writer — what the UI thread still does today. The worker's `fsync` work is **not** counted here.

Latest run (`2026-11-30`):

| Tracks | `ui_path` | `serialize` | `save_json` |
|---:|---:|---:|---:|
| 1,000 | 51–68 µs | 53–76 µs | 1.41–1.70 ms |
| 10,000 | 357–440 µs | 492–526 µs | 2.33–2.60 ms |
| 50,000 | 2.07–2.20 ms | 2.16–2.38 ms | 4.72–5.11 ms |
| 100,000 | 5.03–5.24 ms | 4.22–4.52 ms | 8.63–10.22 ms |

Baseline (before the offload, warm):

| Tracks | `serialize` | `save_json` (UI thread) |
|---:|---:|---:|
| 1,000 | 49–67 µs | 1.39–1.87 ms |
| 10,000 | 354–491 µs | 2.02–2.84 ms |
| 50,000 | 1.63–1.69 ms | 4.45–4.75 ms |
| 100,000 | 3.79–4.45 ms | 8.25–8.42 ms |

Run after the offload (`2026-11-26`):

| Tracks | `ui_path` | `serialize` | `save_json` (comparison in the same run) |
|---:|---:|---:|---:|
| 1,000 | 47–67 µs | 43–76 µs | 1.42–1.53 ms |
| 10,000 | 315–438 µs | 316–434 µs | 2.12–2.23 ms |
| 50,000 | 1.85–2.12 ms | 1.99–2.09 ms | 4.97–5.43 ms |
| 100,000 | 4.87–5.07 ms | 4.30–4.89 ms | 8.99–15.14 ms |

**Important context:** absolute disk latency varies greatly between runs (the
100,000-track `save_json` line includes a 15.14 ms outlier here). The cause is
likely antivirus scanning and cache state, not the code. Only values from the same
run are comparable. Within this run, UI-thread overhead at 100,000 tracks dropped by
roughly a factor of 2 versus `save_json`; earlier runs showed a factor of 8–15 because
disk latency was higher. The invariant result is that serialization remains and the
unpredictable `fsync`/`persist` work moved to the worker, which also coalesces
snapshots per path.

## Track changes — before and after the offload

`media_read_scale` runs 1,000 times against the same tagged PCM WAV file:

| Scenario | 1,000 runs (`2026-11-26`) | 1,000 runs (`2026-11-30`) | per call |
|---|---:|---:|---:|
| `media_placeholder` (used in the UI thread today) | 224 µs | 146 µs | ~0.2 µs |
| `media_read` (formerly synchronous in the UI thread, now a worker) | 165,396 µs | 160,623 µs | ~160 µs |

Interpretation: tag and cover parsing previously cost around 165 µs **per track
change on the UI thread** — higher for a FLAC with an embedded cover or a large CUE
file. The UI thread now only sets a track snapshot and enqueues the full read
operation on an `mpsc` channel. `finish_media_job()` takes the result, cover and
lyrics over on the UI thread and discards results via a generation if the user has
already selected the next track in the meantime. The properties dialog uses the
same pattern via `property_jobs`.

## Artwork

`artwork_scale` places a gradient JPEG cover as `cover.jpg` next to a PCM WAV and
measures 200 rounds of three steps per cover size:

- `cover_read`: `Media::read`, i.e. tags plus reading the sidecar bytes.
- `thumbnail`: the 48 px playlist thumbnail (`thumbnails::thumbnail`): read, decode
  and resize. Runs on the thumbnail worker, one cover at a time.
- `full_decode`: decoding the JPEG to RGBA, as for the Now Playing panel and the
  artwork viewer. Runs on the media worker.

Per cover, in milliseconds (200 rounds each, `2026-11-30`):

| Cover | `cover_read` | `thumbnail` | `full_decode` |
|---:|---:|---:|---:|
| 600 × 600 | 0.15 | 2.2 | 1.2 |
| 1500 × 1500 | 0.14 | 10.6 | 6.3 |
| 3000 × 3000 | 0.15 | 55.8 | 25.0 |

Interpretation: reading the bytes is cheap and independent of size. The 48 px
thumbnail cost about twice a full decode, because it decoded the whole image and
then resampled it with a triangle filter. With large covers a scrolling playlist
therefore filled its thumbnails slowly (one worker, about 18 covers per second at
3000 px). The UI thread was not blocked.

**After the change** the thumbnail is taken from a view of the centered square with
`imageops::thumbnail` (block averaging, no copy of the cropped image). Same machine,
`artwork_scale` run directly after the change, per cover in milliseconds:

| Cover | `thumbnail` before | `thumbnail` after | Speed-up | `full_decode` (same run) |
|---:|---:|---:|---:|---:|
| 600 × 600 | 2.2 | 1.3 | ~1.7× | 1.1 |
| 1500 × 1500 | 10.6 | 6.0 | ~1.8× | 6.2 |
| 3000 × 3000 | 55.8 | 23.4 | ~2.4× | 24.1 |

A thumbnail now costs about as much as decoding the JPEG, so decoding is the
remaining limit (about 43 covers per second at 3000 px). The crop is unchanged: wide
or tall covers still show their middle square, covered by a unit test. The "after"
rows are from a single `artwork_scale` run and are not in the published raw data of
`2026-11-30_145450`.

## UI frame time (opt-in)

The app can log one row per `eframe::App::update` call:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/run-frame-log.ps1
```

The script starts the release build with `RUST_PLAYER_FRAME_LOG` set, waits until
the player is closed, then archives `frames.csv`, `environment.txt` and a
`summary.txt` under `target/frame-log-runs/<timestamp>/`. It refuses to start when
a player is already running; it never stops one. The CSV contains `frame,micros`;
buffers are flushed every 120 frames and on exit. Without the environment variable
nothing is opened or formatted. No frame log was recorded for this report: it
requires an interactive session with a real library. Use the script while
reproducing a UI stall and compare p50/p95/p99 against the compute numbers above.

## Open measurement points

- Search: the latest run is about 5× slower than the earlier one at every size (see above). Measure the earlier query against the current code to tell a query change from a code change.
- Artwork in tags: covers are measured as sidecar files. An embedded cover changes how the bytes are read, not the decode and resize cost; a FLAC or MP3 with an embedded cover is not benchmarked yet.
- UI frame time under load: the logger and session script exist, but no interactive session was run; no data in this report.
- Playlist file import/export: offloaded via `mpsc`, but not benchmarked separately (file sizes and CUE share vary too much).
- CPU/memory: now captured per benchmark process; symbol-level profiling is still outstanding. `wpr.exe` is present but cannot enable the system-performance policy on this account (error `0xc5585011`), and the Windows `Process` counter set returns no data here, so no new trace could be recorded.
- Audio pump loop: no benchmark. Removing `Mutex` + `Next` clone per iteration is only logically tested (`queue_changes_are_observed_once_without_polling_the_mutex`); a listening test is outstanding.
