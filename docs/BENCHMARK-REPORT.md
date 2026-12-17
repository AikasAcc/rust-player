# Benchmark report

Purpose: reproducible, machine-evaluable micro-measurements as the basis for the
UI-thread offload (audit item 6). **Limitation:** these are compute times in release
test processes. They are neither UI frame times nor audio measurements.

## Windows preview 0.11.0-rc10 · 2026-12-17

[Raw measurements](benchmarks/0.11.0-rc10/)

Four launches of a portable release build with the UI capture feature, 16 sample tracks, updates and restore disabled. Polling for the visible Rust Player window on display 2 gave **233–291 ms**, median **260.5 ms**. Internal first UI construction took 206–234 ms. These repeated launches do not measure a cold boot.

| Synthetic tracks | Load library and history together | Word search | Additional working set after load | With playlist view | With album list |
|---:|---:|---:|---:|---:|---:|
| 100,000 | 126.9 ms | 8.1 ms | 63 MiB | 114 MiB | 137 MiB |
| 250,000 | 264.6 ms | 12.7 ms | 195 MiB | 323 MiB | 380 MiB |

One large_library_scale run took 7.46 s and used 5.25 CPU seconds in the parent benchmark process. Each memory column is a separate process delta, not an additive cost. In large_library.csv the memory_*_mib rows are MiB despite the shared micros column name. These numbers include synthetic data preparation in the overall run time. No playback or long-term leak conclusion follows from them.

Run each of large_library_scale, startup_action_probe and library_search_scale separately with `cargo test --release --locked benchmarks::<name> -- --exact --ignored --nocapture --test-threads=1`.

### Local regression checks

- 23 UI tests passed, including transport alignment across 12 theme configurations, 4 display scales and 3 window sizes. General settings and Windows XP were also inspected on display 2.
- 18 updater tests passed. A separate offline installation used a copy of the RC9 helper with the RC10 Windows binary and its matching checksum in a temporary directory. A short-lived process simulated the player exit. The old executable stayed intact while waiting. After exit the installed hash matched RC10, the library hash was unchanged, the staged download was removed and a cleanup marker was present.
- Live release discovery, download, automatic relaunch, next-start helper cleanup, Linux runtime and hardware playback remain unverified in this pass.

## Windows preview 0.11.0-rc8 · 2026-12-17

Windows 11 Pro, Ryzen 7 5700X, 31.93 GiB RAM, Rust 1.100.0. No window, output device or playback. [Comparison samples](benchmarks/0.11.0-rc8/fft-comparison.csv) cover the standalone spectrum routines extracted from each revision and compiled with rustc -O. Four alternating series, each with a warmup and five batches of 3,000 analyses of the same 1 kHz sine at half amplitude. Timings are median wall microseconds per analysis (20 batches per rate and build). This is not whole-player CPU usage.

| Sample rate | RC7 µs | RC8 µs | Reduction |
| ---: | ---: | ---: | ---: |
| 44100 | 41.29 | 25.92 | 37.2% |
| 48000 | 39.56 | 24.07 | 39.2% |
| 96000 | 39.82 | 22.95 | 42.4% |
| 192000 | 39.00 | 22.05 | 43.5% |
| 384000 | 39.41 | 21.67 | 45.0% |

A separate comparison of silence, impulses, sine waves and deterministic noise over 1,000 windows per rate returned identical bits for all 140,000 band values. Regression tests also compare selected FFT bins to direct DFT sums. The optimized loop uses the same coefficients across stages and builds its table only on first use.

[RC8 process measurements](benchmarks/0.11.0-rc8/benchmark-spectrum.csv) are reproducible via `cargo test --release --locked spectrum_cost -- --ignored --nocapture --test-threads=1`. The first sample per scenario is warmup. Rows named fft_3000 measure total wall microseconds for 3,000 iterations. The other rows measure Windows user plus kernel CPU microseconds for 1,000 forced headless frames without playback. The medians were 140.625 ms with the spectrum off, 140.625 ms visible and 140.625 ms minimized. The timer steps were about 15.625 ms per batch. These timings do not resolve a difference in idle UI cost. A separate visibility test checks that minimization stops analysis, clears stale state and resumes on restore.

455 package tests passed, 22 ignored by default including the benchmark run separately. ZIP and standalone executable hashes matched. Actual playback CPU usage, underruns, monitor changes, native Linux and extended hardware sessions remain unverified.

## Windows preview 0.11.0-rc7 · 2026-12-16

Windows 11 Pro, Ryzen 7 5700X, 31.93 GiB RAM, Rust 1.100.0. Release builds with no playback. These tests use synthetic missing WAV paths. They do not measure tag decoding on real music, time to first sound or audio stability.

### Playlist interaction and offline scan

Five repetitions per build of `cargo test --release --locked startup_action_probe -- --ignored --nocapture --test-threads=1`. The RC6 baseline includes the new test harness. RC7 measurements were taken after the scan and sort changes, before later UI and installer work. The probe creates 100,000 distinct entries in one absent directory. It measures the headless Tracks click through the frame where the sort becomes Title. It then measures five independent cache scans with process CPU time summed across threads. Memory is the Windows process peak working set across the complete probe, including fixture construction. Timings are medians.

| Build | Tracks click ms | Missing folder scan ms | Scan CPU ms | Peak working set MiB |
| --- | ---: | ---: | ---: | ---: |
| [rc6](benchmarks/0.11.0-rc7/rc6-action.csv) | 33.59 | 3591.45 | 13937.50 | [258.8](benchmarks/0.11.0-rc7/rc6-memory.csv) |
| [rc7](benchmarks/0.11.0-rc7/rc7-action.csv) | 18.68 | 87.82 | 312.50 | [208.1](benchmarks/0.11.0-rc7/rc7-memory.csv) |

Sorting no longer sends the indexer an unchanged file set. The scan avoids reopening absent files and no longer allocates several full-size vectors of optional cache entries. Memory sampled after a scan stayed near 127 MiB in both runs. The lower peak does not imply less idle memory.

### Packaged Windows launch

[Alternating comparison](../scripts/compare-startup.ps1) with -RequirePlayerTitle, one warmup and ten measured runs per build and size. [Raw timings](benchmarks/0.11.0-rc7/startup.csv) and [binary hashes](benchmarks/0.11.0-rc7/builds.csv). The visibility and WM_NULL columns are both elapsed time since process launch. Private memory is sampled one second after the message reply.

| Entries | Build | Median visible ms (range) | Median reply ms (range) | Median private MiB |
| ---: | --- | ---: | ---: | ---: |
| 0 | rc6 | 269.5 (250–288) | 309.5 (282–350) | 148.6 |
| 0 | rc7 | 257.5 (243–288) | 310.5 (287–357) | 153.1 |
| 100000 | rc6 | 267.5 (252–281) | 334.5 (314–377) | 253.7 |
| 100000 | rc7 | 273.0 (239–285) | 341.0 (305–411) | 256.0 |

The large-profile medians against RC6 moved up by 5.5 ms to visibility and 6.5 ms to WM_NULL. The ranges overlap and the result does not establish a native responsiveness improvement. The 1-second private-memory values also rose slightly. RC7 has normally completed the missing-directory scan by this sample, whereas RC6 is still scanning. This is a different metric from peak working set in the test process.

### Original RC4 reference check

A second [series](benchmarks/0.11.0-rc7/rc4-comparison.csv) uses the [original RC4 and current RC7 binaries](benchmarks/0.11.0-rc7/rc4-builds.csv) to revisit the earlier 59 ms observation. Same settings and sample counts as above.

| Entries | Build | Median visible ms (range) | Median reply ms (range) | Median private MiB |
| ---: | --- | ---: | ---: | ---: |
| 0 | rc4 | 286.0 (258–303) | 348.0 (303–370) | 147.9 |
| 0 | rc7 | 264.0 (238–299) | 319.5 (299–337) | 153.6 |
| 100000 | rc4 | 298.5 (288–312) | 358.5 (326–476) | 269.8 |
| 100000 | rc7 | 262.5 (247–331) | 332.5 (303–398) | 252.1 |

Against RC4 the large-library response was 26 ms earlier and visibility was 36 ms earlier. This run did not reproduce the earlier RC5 regression. The two comparisons use different time windows. Do not mix their baselines or interpret WM_NULL as a guarantee of interactivity.

### RC7 checks

The headless grid fixture used 10,000 synthetic albums at 960 × 600. For 60 scroll jumps the measured median was 151 microseconds, p95 240 microseconds, maximum 336 microseconds. The end-of-list overshoot includes an extra settle frame. No GPU or actual cover decoding was measured. Main navigation and transport bounds were checked at three sizes, four pixel scales and twelve themes. Hardware display transitions remain untested.

The package suite passed 453 tests, with 21 ignored by default. The startup action probe ran separately. ZIP and EXE hashes matched, three fresh portable launches passed and the RC7 installer replaced an isolated RC6 with and without restart, preserving the test profile. The public GitHub update channel and native Linux were outside this test. Hardware playback and long runs remain deferred.

## Windows preview 0.11.0-rc5 · 2026-12-16

Windows 11 Pro, Ryzen 7 5700X, 31.93 GiB RAM, Rust 1.100.0. All runs used local portable fixtures with no playback, media keys, remote services or update checks. The large fixture contains 100,000 synthetic missing paths. These measurements do not measure decoder startup or first sound.

### First UI layout

[Stage probe](../scripts/measure-startup-stages.ps1) with five runs after a warmup. The baseline uses RC4 with only the opt-in timing markers added. RC5 uses the packaged binary with the same markers enabled. These runs were sequential. Times begin at Rust main entry and are retained in memory until exit. Graphics includes native initialization up to the app creation callback. Fonts measures the remaining UI-thread work after native controls are ready, including any wait for font loading. The last column is cumulative to the end of the first UI layout, before presentation. Other columns are medians of individual intervals in milliseconds and need not sum to the cumulative median.

| Entries | Build | Graphics | Library wait | Player | Native controls | Fonts | Layout | Total ms |
| ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 0 | [rc4](benchmarks/0.11.0-rc5/rc4-stages.csv) | 186.38 | 0.01 | 1.82 | 6.57 | 17.49 | 7.84 | 219.62 |
| 0 | [rc5](benchmarks/0.11.0-rc5/rc5-stages.csv) | 185.78 | 0.01 | 1.64 | 6.47 | 0.00 | 6.38 | 200.40 |
| 100000 | [rc4](benchmarks/0.11.0-rc5/rc4-stages.csv) | 193.31 | 0.01 | 12.22 | 6.58 | 17.59 | 20.11 | 250.50 |
| 100000 | [rc5](benchmarks/0.11.0-rc5/rc5-stages.csv) | 197.67 | 0.01 | 1.49 | 6.18 | 0.01 | 7.48 | 213.82 |

### Alternating packaged builds

[Window probe](../scripts/compare-startup.ps1) with two series of six trials each after a warmup for each profile and build. Results pool twelve observations per row. See the [second series](benchmarks/0.11.0-rc5/repeat.csv), [first series](benchmarks/0.11.0-rc5/startup.csv) and [binary hashes](benchmarks/0.11.0-rc5/builds.csv). The -RequirePlayerTitle switch excludes earlier windows without the Rust Player title. Reference RC4 and candidate RC5 used release binaries without diagnostic logging. Visible measures from process creation to the first positive IsWindowVisible poll for the named window, with 5 ms polling. Reply measures a WM_NULL response. Neither guarantees the playlist is ready. Private memory is sampled one second later.

| Entries | Build | Median visible ms (range) | Median reply ms | Median private MiB |
| ---: | --- | ---: | ---: | ---: |
| 0 | rc4 | 242.0 (227–271) | 267.5 | 147.5 |
| 0 | rc5 | 227.5 (224–243) | 256.5 | 148.0 |
| 100000 | rc4 | 312.0 (262–341) | 338.5 | 266.5 |
| 100000 | rc5 | 273.0 (220–297) | 397.5 | 249.0 |

The original untitled probe sometimes returned a visible window well before the first UI layout. The titled probe is used for both packaged builds here. Older visibility results using the untitled probe are not directly comparable.

An [intermediate build](benchmarks/0.11.0-rc5/early-builds.csv) overlapped default fonts and shared the path snapshot but still built the view in the GUI. Its [six large-profile trials](benchmarks/0.11.0-rc5/early.csv) showed the named window after 243 ms compared to 266 ms for RC4, but the median message reply was later at 363 ms versus 298 ms. This motivated moving initial built-in sorting and grouping to the indexer. Custom expressions and changed ordering still rebuild against live state.

For 100,000 entries the window appeared earlier in both series (320.5 to 287 ms and 275 to 235.5 ms). Pooled private memory fell by about 17.5 MiB. The first message reply regressed in both series (360 to 403 ms and 302 to 358.5 ms). The pooled regression of 59 ms remains open. This probe cannot determine actual click latency. Measure the first handled playlist action and time spent applying index results before promoting this preview. With an empty profile the median reply improved by 11 ms and private memory increased by about 0.5 MiB.

Release checks passed including formatting, strict Clippy, 441 passing tests (20 ignored), package checksums, three extracted portable launches and an isolated RC4 to RC5 update with restart. Hardware playback, long runs and native Linux were outside this pass.

## Windows preview 0.11.0-rc4 · 2026-12-16

Windows 11 Pro, Ryzen 7 5700X, 31.93 GiB RAM, Rust 1.100.0, optimized release binaries. This investigation targets the extra private memory seen with RC3. No audio was played. These are short Windows process samples and do not establish long-term memory behavior.

### Isolating the playlist header

Three starts per setting on an empty portable profile. Each sample was taken 1.2 seconds after WaitForInputIdle. The RC4 isolation build includes the vector placeholder change, before the later worker and duplicate-finder edits. Reproduce the four modes with [the cover probe](../scripts/measure-playlist-covers.ps1) using -Version rc3 or rc4. See [RC3 samples](benchmarks/0.11.0-rc4/rc3-covers.csv) and [RC4 samples](benchmarks/0.11.0-rc4/rc4-covers.csv).

| Median private MiB | Both | Header only | Sidebar only | Neither |
| --- | ---: | ---: | ---: | ---: |
| rc3 | 158.91 | 158.84 | 148.55 | 148.17 |
| rc4 | 147.55 | 147.49 | 147.91 | 147.45 |

The increase was present with the large placeholder even with no tracks. After replacing the font-based placeholder with vector shapes, the four modes were within one MiB of each other. Actual artwork decode costs were outside this isolation test.

### Packaged preview comparison

[scripts/compare-startup.ps1](../scripts/compare-startup.ps1) alternated the RC3 reference and RC4 candidate, one warmup each then six runs per profile. Large profiles point to synthetic missing files. The visibility probe polls at 5 ms intervals. Reply measures WM_NULL response. Neither measures audio readiness. Private memory is sampled one second after reply. See [binary digests](benchmarks/0.11.0-rc4/builds.csv) and [raw samples](benchmarks/0.11.0-rc4/startup.csv).

| Entries | Build | Median visible ms | Median reply ms | Median private MiB |
| ---: | --- | ---: | ---: | ---: |
| 0 | RC3 | 55.5 | 74.0 | 158.7 |
| 0 | RC4 | 61.0 | 71.0 | 148.1 |
| 100000 | RC3 | 55.0 | 74.0 | 277.5 |
| 100000 | RC4 | 66.0 | 83.0 | 265.2 |

The first comparison showed an 11 ms higher median visibility time on the large fixture. We repeated the alternating run with the same binaries. [Repeat samples](benchmarks/0.11.0-rc4/repeat-startup.csv).

| Entries | Build | Median visible ms | Median reply ms | Median private MiB |
| ---: | --- | ---: | ---: | ---: |
| 0 | RC3 | 58.0 | 66.5 | 158.9 |
| 0 | RC4 | 55.0 | 72.5 | 147.5 |
| 100000 | RC3 | 57.0 | 72.5 | 275.5 |
| 100000 | RC4 | 63.5 | 81.5 | 263.2 |

Private memory fell by 10.6–11.4 MiB on the empty profile and by 12.3 MiB on the large fixture in both runs. The large fixture took 6.5–11 ms longer to show its window and 9 ms longer to answer the probe in RC4. This above-10% relative regression remains open. The empty profile did not reproduce a consistent delay. The probes do not identify a cause. The last large-profile memory sample in each arm of the repeat was unusually low and is retained in the data.

### Verification and limitations

- 439 tests passed, 20 optional tests skipped. Formatting, strict release Clippy, and ZIP and standalone SHA-256 checks passed. The executable extracted from the ZIP matched the standalone binary. A fresh portable profile with a custom cover launched twice.
- A local RC3 helper updated an isolated renamed player in a folder containing spaces and a non-ASCII character. The binary digest, cleanup and profile checks passed. The checks compared track count and contents of the first favorite, queue identity, history title, custom cover path, volume and the saved position on disk. Automatic playback restoration was off. The first probe compared differently normalized paths. The second needed another close request. A third run using a refreshed process handle and a three-second delay passed in one go.
- Native Linux testing is pending. The installed Ubuntu WSL2 distribution could not start because virtualization is disabled. Neither machine settings nor the public update channel were changed. No live hardware, exclusive output or long listening tests were performed for RC4.

## Windows preview 0.11.0-rc3 · 2026-12-16

Windows 11 Pro, Ryzen 7 5700X, 31.93 GiB RAM, Rust 1.100.0. Release builds on the same PC. We launched the RC2 package first, then RC3. Each portable profile had a warmup (row zero) and five measured runs. No audio, updates or media keys. The large profile refers to 100,000 synthetic missing files. Time starts before process creation and ends when the top-level window reports visible, polled at 5 ms intervals. Private memory is sampled one second later. These consecutive runs do not establish a speedup or measure time to first painted frame, audio readiness or sustained memory use.

| Profile | Build | Median visible ms (range) | Median private MiB | Samples |
| --- | --- | ---: | ---: | --- |
| empty | rc2 | 34 (32–37) | 148.0 | [CSV](benchmarks/0.11.0-rc3/rc2-startup.csv) |
| empty | rc3 | 31 (28–32) | 158.9 | [CSV](benchmarks/0.11.0-rc3/rc3-startup.csv) |
| large | rc2 | 36 (29–42) | 260.3 | [CSV](benchmarks/0.11.0-rc3/rc2-startup.csv) |
| large | rc3 | 31 (29–36) | 272.1 | [CSV](benchmarks/0.11.0-rc3/rc3-startup.csv) |

436 tests passed in the release suite with 20 opted out. Formatting and strict Clippy passed. Both package digests matched. A freshly extracted portable profile launched twice with the custom artwork path intact. A separate local update from RC2 to RC3 in a directory with spaces and a non-ASCII character used a renamed EXE, preserved 16 test entries and cleaned up the helper and download. The first restart poll after two seconds was inconclusive. A subsequent check found a responsive window and verified the new binary digest. Public downloads, Linux, extended listening, device changes and exclusive-mode tests remain outside this run.


### RC3 software benchmarks

One full run of scripts/run-benchmarks.ps1 and two repeats of the large-library test. See [raw metrics](benchmarks/0.11.0-rc3). Durations below are compute times. They exclude UI rendering. The historical comparison uses the two RC1 probe runs below, because the RC2 baseline here covered startup only.

- At 100,000 synthetic tracks the median of seven no-match phrase searches was 3.517 ms and a single word took 4.103 ms. The generated view took 59.542 ms.
- The empty-cache pass over 100,000 temporary WAV hard links took 4.625 s. The median of three unchanged passes was 0.972 s. Earlier RC1 cold passes took 3.859 and 4.463 s. The incremental passes were about 0.89 s. This run was slower. A single cold pass with different filesystem conditions is insufficient to attribute that difference to player code.
- At 250,000 entries the three word searches took 14.357, 13.819 and 13.764 ms. The rating-format sort initially took 192.175 ms. Repeats took 151.520 and 147.967 ms versus 139.949 and 141.084 ms previously. Loaded/view/album-list memory medians were 195/323/380 MiB, matching the prior probes.
- One-second private memory was about 11–12 MiB higher than RC2 in the startup sample. Further steady-state profiling is needed to explain the difference. The startup samples do not demonstrate a memory leak.

## Windows preview 0.11.0-rc1 · 2026-12-16

Windows 11 Pro, Ryzen 7 5700X, 31.93 GiB RAM, Rust 1.100.0. Default release profile. The reference is the local integrated-updater 0.10.0 build. The candidate is the player extracted from the RC ZIP. See [binary digests](benchmarks/0.11.0-rc1/builds.csv) and [raw samples](benchmarks/0.11.0-rc1/startup.csv).

### Startup comparison

Run scripts/compare-startup.ps1 with -Reference and -Candidate. Each portable profile has an unmeasured warmup (row zero), then ten trials in alternating order. No music is played. The large profile references 100,000 synthetic missing paths. These results do not describe decoding real files. Time starts before process creation. The first metric polls for a visible top-level window. The second waits for a WM_NULL response. Neither measures the first painted frame, library readiness or first sound. Private memory is sampled roughly one second after the response. Numbers are medians with observed min–max.

| Entries | Build | Visible ms | Message reply ms | Private MiB |
| ---: | --- | ---: | ---: | ---: |
| 0 | reference | 34.5 (31.0–49.0) | 44.5 (40.0–287.0) | 147.5 (146.2–152.8) |
| 0 | candidate | 38.0 (30.0–49.0) | 45.5 (39.0–276.0) | 147.2 (146.0–159.4) |
| 100000 | reference | 34.0 (25.0–39.0) | 37.0 (35.0–285.0) | 266.2 (265.1–271.5) |
| 100000 | candidate | 32.5 (27.0–39.0) | 38.5 (36.0–288.0) | 266.9 (265.1–272.4) |

Do not infer a startup improvement from small differences in these samples. Message replies include scheduling outliers. This short run cannot establish sustained memory use or rule out leaks.

### RC verification

- 431 regular tests passed and 20 opt-in tests were skipped by the standard command. Formatting and strict release Clippy passed.
- A separate 1-second Shared check on the Audient iD4 rendered 96,000 silent frames at 96 kHz stereo f32 with a 960-frame buffer, no device loss and zero underruns. The Exclusive query reported 96 kHz at 16/24 bits. No Exclusive stream was opened.
- ZIP and EXE checksums matched the sidecars. The extracted binary matched the standalone download byte for byte.
- An isolated 0.10.0 update process waited for a live test player, replaced it with RC1 in a writable path containing non-ASCII characters, restarted and cleaned up the temporary executable and download. A test playlist and update preference survived. On the first attempt an automated close shortly after restart required a second request. A repeat with a two-second delay closed normally.
- WSL2 reported disabled virtualization. Cross-checking the Linux Rust target stopped at a missing x86_64-linux-gnu-gcc. A native Linux run is pending.

### Library probes

Two complete RC runs, 18:04:08 and 18:06:43 local time. The earlier three runs overlapped code changes and are excluded. [Raw CSV files](benchmarks/0.11.0-rc1) include the complete per-scenario timings. No claim of speedup relative to an earlier build. Scan figures use generated WAV hard links on local storage. Each size has two empty-cache trials and six incremental passes. All figures below are medians.

| Files | Empty metadata cache ms | Incremental ms |
| ---: | ---: | ---: |
| 1000 | 241.6 | 7.3 |
| 10000 | 396.8 | 83.2 |
| 50000 | 2103.9 | 429.1 |
| 100000 | 4161.1 | 890.7 |

| Synthetic entries | Load library and listening ms | Word search ms | Artist search ms | Album tree process MiB |
| ---: | ---: | ---: | ---: | ---: |
| 100000 | 92.3 | 5.4 | 6.9 | 137.0 |
| 250000 | 239.2 | 12.6 | 17.4 | 380.0 |

These are in-process probes. The album tree is distinct from the cover grid. The search figures exclude input debounce and painting. Further checks include cold boot, real library playback under load, long-running resource measurements, Linux runtime, exclusive listening and public update delivery.

## Environment

- Windows 11 Pro, AMD Ryzen 7 5700X (8 physical / 16 logical cores), 31.93 GiB RAM
- Rust 1.100.0 (pinned via `rust-toolchain.toml`), Cargo's default release profile (no `[profile.release]` override in `Cargo.toml`)
- One ignored test per process, `--test-threads=1`; inputs pass through `black_box`
- Latest pair of runs, 2026-12-03, for the search and scan work:
  - `2026-12-03_215604` (**before**) at commit `9c32934`; the four dirty files were
    unrelated (two CI files, two untracked notes). Raw data:
    [`docs/benchmarks/2026-12-03_215604/`](benchmarks/2026-12-03_215604/).
  - `2026-12-03_220849` (**after**) on the same commit with the search and scan
    changes still uncommitted (`src/library.rs`, `src/search.rs`,
    `src/metadata_cache.rs`, `src/benchmarks.rs`; the other four dirty files as
    before). Raw data: [`docs/benchmarks/2026-12-03_220849/`](benchmarks/2026-12-03_220849/).
  - Both folders hold every `benchmark-*.csv`, every `benchmark-*.meta.csv` and
    `environment.txt` (without the local working-directory line).
- Previous run `2026-11-30_145450` at commit `308dc96` (benchmark code committed; the
  three dirty files were unrelated line-ending and documentation changes). Its raw
  data is published in [`docs/benchmarks/2026-11-30_145450/`](benchmarks/2026-11-30_145450/).
- Earlier run `2026-11-26_072551`, commit `f0e05ad...` with a dirty worktree. Its
  numbers are kept below where they are labeled as the earlier run; its raw files
  were not archived in the repository.

## Reproduction

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/run-benchmarks.ps1
```

The script runs all six ignored benchmarks and archives the result under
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
cargo test --release --locked -- --ignored --nocapture --test-threads=1 benchmarks::large_library_scale
```

## Process-level context of the latest run

Run `2026-12-03_220849` (after the search and scan changes):

| Benchmark | Wall | CPU user | CPU kernel | Page faults | Peak working set |
|---|---:|---:|---:|---:|---:|
| `library_search_scale` | 0.282 s | 0.234 s | 0.063 s | 34,655 | 73.2 MiB |
| `tag_scan` | 135.5 s | 8.3 s | 159.1 s | 994,104 | 471.0 MiB |
| `library_save_scale` | 0.185 s | 0.063 s | 0.125 s | 35,884 | 31.6 MiB |
| `media_read_scale` | 0.158 s | 0.047 s | 0.109 s | 1,997 | 7.5 MiB |
| `artwork_scale` | 13.7 s | 11.0 s | 2.6 s | 5,724,921 | 69.1 MiB |

The run before the changes (`2026-12-03_215604`) took 0.331 s for
`library_search_scale` and 157.2 s (249.2 s kernel) for `tag_scan`; the other three
are within noise of the table above. `library_search_scale` now runs two queries per
size (see below), so its wall time is not directly comparable.

CPU times are process-wide and quantized to roughly 15.6 ms by Windows; they can
exceed wall time when a benchmark uses worker threads (`tag_scan`). The working set
is the process high-water mark, not a per-scenario allocation. These values provide
context for outliers; the comparable numbers are the microsecond rows below.

`tag_scan` creates 161,000 test files (1k + 10k + 50k + 100k). Most of its wall
and kernel time is file creation, not scanning: after the changes the four scans
per size add up to about 11 s (before: about 44 s). Its peak working set includes
the 100,000-entry cache and result list.

## Library search and view construction

All times are in microseconds. Each query ran seven times per size; the first value
includes cold-cache effects. `search` is the quoted phrase `"not present"`,
`search_word` the single word `absent`; both match nothing, so every track is
checked.

Before (`2026-12-03_215604`):

| Tracks | Build | `search` 1 | `search` 2–7 |
|---:|---:|---:|---:|
| 1,000 | 814 | 133 | 72–98 |
| 10,000 | 7,212 | 970 | 685–870 |
| 50,000 | 40,646 | 5,445 | 4,091–5,398 |
| 100,000 | 82,417 | 10,000 | 9,650–10,328 |

After (`2026-12-03_220849`):

| Tracks | Build | `search` 1 | `search` 2–7 | `search_word` 2–7 |
|---:|---:|---:|---:|---:|
| 1,000 | 774 | 63 | 16–27 | 18–19 |
| 10,000 | 6,459 | 284 | 131–160 | 170–209 |
| 50,000 | 37,520 | 1,794 | 654–1,331 | 852–986 |
| 100,000 | 79,650 | 3,469 | 2,884–3,448 | 3,801–4,603 |

Earlier runs for reference: `2026-11-30` measured 10,020–10,670 µs warm at 100,000
tracks, `2026-11-26` (morning) 1,914–2,211 µs.

**Cause of the 5× slowdown (resolved).** It was the search code, not the changed
query:

- Run on the old code, the single word `absent` cost the same as the quoted phrase
  (10.7–12.1 ms against 10.3–10.6 ms at 100,000 tracks, one separate run). The query
  form does not explain the difference.
- The fast `2026-11-26` run measured a search that only looked at title, artist,
  album, album artist and file name. Commit `56f0691` (the same afternoon) added the
  query language, where a plain word also matches the folder path. For every track
  whose tags did not contain the word, the search then turned the full path into a
  new lowercase string — two allocations per track and search, on paths that are
  longer than the tags.
- Fix: `TrackInfo::prepare_search` now stores the lowercased path as the last field
  of the prepared search key, so a plain word or `path:` filter is one substring
  test without allocation. Tracks without prepared metadata still fall back to the
  real path. The prepared key replaces the file name with the full path, so it
  costs about one path length of memory per track.

View construction (`Build`) is unchanged within noise. The first search after
building a view is still 1.2–3× slower than the following ones (cold caches).

## Metadata scan (1,000 to 100,000 files)

One cold pass (empty cache) and three incremental passes per size, over hard-linked
PCM WAV files in 12-file album folders. Times in milliseconds:

| Files | Cold before | Cold after | Incremental before | Incremental after |
|---:|---:|---:|---:|---:|
| 1,000 | 582 | 251 | 189–192 | 10–16 |
| 10,000 | 1,248 | 427 | 437–554 | 83–85 |
| 50,000 | 6,327 | 2,168 | 2,416–2,450 | 451–466 |
| 100,000 | 12,222 | 3,956 | 4,756–4,901 | 947–986 |

Before = `2026-12-03_215604`, after = `2026-12-03_220849`. The `2026-11-30` run
measured 14,361 ms cold and 5,376–5,673 ms incremental at 100,000 files.

What changed, and how much each part contributed (100,000 files, one separate
`tag_scan` run with the old worker count):

| Variant | Cold | Incremental |
|---|---:|---:|
| Before: per-file metadata, extra existence check, 4 workers | 12.2 s | 4.8 s |
| Folder listing, no extra check, 4 workers | 7.3 s | 1.1 s |
| Same with 8 workers (shipped) | 3.8–4.0 s | 0.9–1.0 s |

- **Stamps from one folder listing.** Before, every file's size and modification
  time came from `fs::metadata`, which on Windows opens the file, queries it and
  closes it again. The scan now sorts paths by folder and lists each folder that
  holds at least three of them once: `read_dir` returns size and time with the
  directory entry, without opening the file. The stamps are identical, so an
  existing cache stays valid (covered by a unit test). Symbolic links and CUE
  entries still use the per-file path.
- **No second existence check.** A file whose tags had to be read was afterwards
  checked again with `is_file()`; a stamp already proves that it exists.
- **Eight workers instead of four.** Tag reading waits on the disk; on this SSD
  the cold scan halves again. Eight is a compromise for spinning disks, where more
  parallel reads mostly add seeking; that was not measured.

An incremental scan is now dominated by loading and saving the JSON cache and by
one folder listing per album; the cold scan by opening each file for its tags.
Caveat: Windows documents that the size and time in a directory listing are not
always current on NTFS, mainly for files with several hard links and while a file
is still open for writing. Such a file can keep its old metadata until a later scan
sees the new stamp. The benchmark's hard links are never modified, and ordinary
music folders rarely contain hard links.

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

- Artwork in tags: covers are measured as sidecar files. An embedded cover changes how the bytes are read, not the decode and resize cost; a FLAC or MP3 with an embedded cover is not benchmarked yet.
- UI frame time under load: the logger and session script exist, but no interactive session was run; no data in this report.
- Playlist file import/export: offloaded via `mpsc`, but not benchmarked separately (file sizes and CUE share vary too much).
- Metadata scan on a spinning disk: the worker count (8) was only measured on an SSD.
- CPU/memory: now captured per benchmark process; symbol-level profiling is still outstanding. `wpr.exe` is present but cannot enable the system-performance policy on this account (error `0xc5585011`), and the Windows `Process` counter set returns no data here, so no new trace could be recorded.
- Audio pump loop: no benchmark. Removing `Mutex` + `Next` clone per iteration is only logically tested (`queue_changes_are_observed_once_without_polling_the_mutex`); a listening test is outstanding.
