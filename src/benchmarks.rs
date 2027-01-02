use super::*;
use std::hint::black_box;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

struct Row {
    scenario: &'static str,
    size: usize,
    micros: u128,
}

fn record(rows: &mut Vec<Row>, scenario: &'static str, size: usize, micros: u128) {
    println!("{scenario},{size},{micros}");
    rows.push(Row {
        scenario,
        size,
        micros,
    });
}

/// Machine-readable raw data for docs/BENCHMARK-REPORT.md.
fn write_csv(name: &str, rows: &[Row]) {
    let _ = std::fs::create_dir_all("target");
    let mut csv = String::from("scenario,size,micros\n");
    for row in rows {
        csv.push_str(&format!("{},{},{}\n", row.scenario, row.size, row.micros));
    }
    std::fs::write(format!("target/benchmark-{name}.csv"), csv).expect("write benchmark CSV");
}

#[derive(Default)]
struct ProcessUsage {
    user_micros: u128,
    kernel_micros: u128,
    page_faults: u32,
    peak_working_set: usize,
    working_set: usize,
}

#[cfg(windows)]
fn process_usage() -> ProcessUsage {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

    fn ticks(time: FILETIME) -> u128 {
        ((u128::from(time.dwHighDateTime) << 32) | u128::from(time.dwLowDateTime)) / 10
    }

    let process = unsafe { GetCurrentProcess() };
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    let (user_micros, kernel_micros) =
        if unsafe { GetProcessTimes(process, &mut creation, &mut exit, &mut kernel, &mut user) }
            .is_ok()
        {
            (ticks(user), ticks(kernel))
        } else {
            (0, 0)
        };
    let mut memory = PROCESS_MEMORY_COUNTERS {
        cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    let (page_faults, peak_working_set, working_set) =
        if unsafe { GetProcessMemoryInfo(process, &mut memory, memory.cb) }.is_ok() {
            (
                memory.PageFaultCount,
                memory.PeakWorkingSetSize,
                memory.WorkingSetSize,
            )
        } else {
            (0, 0, 0)
        };
    ProcessUsage {
        user_micros,
        kernel_micros,
        page_faults,
        peak_working_set,
        working_set,
    }
}

#[cfg(not(windows))]
fn process_usage() -> ProcessUsage {
    ProcessUsage::default()
}

/// Wall/CPU/memory context for one ignored benchmark process. The values are
/// process-wide, so they describe this benchmark run and nothing else.
struct BenchRun {
    name: &'static str,
    started_unix_secs: u64,
    started: Instant,
}

impl BenchRun {
    fn new(name: &'static str) -> Self {
        Self {
            name,
            started_unix_secs: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            started: Instant::now(),
        }
    }

    fn finish(self, rows: &[Row]) {
        let wall_micros = self.started.elapsed().as_micros();
        let usage = process_usage();
        write_csv(self.name, rows);
        let meta = format!(
            "key,value\n\
             started_unix_secs,{}\n\
             wall_micros,{}\n\
             cpu_user_micros,{}\n\
             cpu_kernel_micros,{}\n\
             page_faults,{}\n\
             peak_working_set_bytes,{}\n\
             profile,release\n",
            self.started_unix_secs,
            wall_micros,
            usage.user_micros,
            usage.kernel_micros,
            usage.page_faults,
            usage.peak_working_set,
        );
        std::fs::write(format!("target/benchmark-{}.meta.csv", self.name), meta)
            .expect("write benchmark metadata CSV");
    }
}

#[test]
#[ignore = "Run individually with --ignored --nocapture --test-threads=1"]
fn library_search_scale() {
    let run = BenchRun::new("search");
    let mut rows = Vec::new();
    for n in [1000, 10000, 50000, 100000] {
        let mut list = Library::default().playlists.remove(0);
        let mut tracks: Vec<_> = (0..n)
            .map(|i| {
                list.tracks.push(PathBuf::from(format!(
                    "Music/Album {}/Track {i}.flac",
                    i / 12
                )));
                TrackInfo {
                    title: format!("Track {i}"),
                    artist: format!("Artist {}", i % 100),
                    album: format!("Album {}", i / 12),
                    album_artist: format!("Artist {}", i % 100),
                    ..Default::default()
                }
            })
            .collect();
        let start = Instant::now();
        for (p, t) in list.tracks.iter().zip(&mut tracks) {
            t.prepare_search(p);
        }
        let view = PlaylistView::build(tracks, Sort::Album, false);
        record(&mut rows, "build", n, start.elapsed().as_micros());
        for _ in 0..7 {
            let start = Instant::now();
            // Quote the literal phrase so the query parser doesn't interpret NOT as an operator.
            let result = SearchResults::new(
                0,
                black_box(r#""not present""#),
                &list,
                Some(&view),
                &Default::default(),
            );
            assert_eq!(result.count, 0);
            record(&mut rows, "search", n, start.elapsed().as_micros());
        }
        // A single unquoted word: same miss, no phrase. If this costs the
        // same as the phrase, the query form does not explain a slowdown.
        for _ in 0..7 {
            let start = Instant::now();
            let result = SearchResults::new(
                0,
                black_box("absent"),
                &list,
                Some(&view),
                &Default::default(),
            );
            assert_eq!(result.count, 0);
            record(&mut rows, "search_word", n, start.elapsed().as_micros());
        }
    }
    run.finish(&rows);
}

fn save_bench_library(n: usize) -> Library {
    let mut library = Library::default();
    let mut playlist = library.playlists.remove(0);
    for i in 0..n {
        playlist.tracks.push(PathBuf::from(format!(
            "Music/Album {}/Track {i}.flac",
            i / 12
        )));
        playlist.ids.push(TrackId(i as u64 + 1));
    }
    library.playlists.push(playlist);
    library
}

/// Cost breakdown for the persistence path that Audit 6 wants to move off the
/// UI thread: serialize, atomic write (fsync + persist), and both together.
#[test]
#[ignore = "Run individually with --ignored --nocapture --test-threads=1"]
fn library_save_scale() {
    let run = BenchRun::new("save");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.json");
    let mut rows = Vec::new();
    for n in [1000, 10000, 50000, 100000] {
        let library = save_bench_library(n);
        let bytes = serde_json::to_vec(&library).unwrap();
        for _ in 0..3 {
            let start = Instant::now();
            let snapshot = serde_json::to_vec(black_box(&library)).unwrap();
            record(&mut rows, "serialize", n, start.elapsed().as_micros());
            black_box(snapshot);

            let start = Instant::now();
            library::save_bytes(black_box(&bytes), &path).unwrap();
            record(&mut rows, "write_only", n, start.elapsed().as_micros());

            let start = Instant::now();
            library::save_json(black_box(&library), &path).unwrap();
            record(&mut rows, "save_json", n, start.elapsed().as_micros());
        }

        // New UI path: serialize and queue; the worker's fsync is not counted.
        let mut worker = save_worker::SaveWorker::new();
        let worker_path = dir.path().join("worker.json");
        for _ in 0..3 {
            let start = Instant::now();
            let bytes = serde_json::to_vec(black_box(&library)).unwrap();
            worker.enqueue(worker_path.clone(), bytes);
            record(&mut rows, "ui_path", n, start.elapsed().as_micros());
        }
        let _ = worker.finish();
    }
    run.finish(&rows);
}

/// NTFS allows at most 1,023 hard links per file, so every block of this many
/// test files links to its own copy of the seed WAV.
const LINKS_PER_SEED: usize = 1000;

/// `n` small PCM WAV files in a fresh directory, created as hard links so a
/// 100,000-file library needs only about 100 real files on disk.
fn wav_library(n: usize) -> (tempfile::TempDir, Vec<PathBuf>) {
    let dir = tempfile::tempdir().unwrap();
    let template = dir.path().join("template.wav");
    crate::audio::setup::tone(&template, 48000).unwrap();
    let mut seed = PathBuf::new();
    let paths = (0..n)
        .map(|i| {
            if i % LINKS_PER_SEED == 0 {
                seed = dir.path().join(format!("seed-{}.wav", i / LINKS_PER_SEED));
                std::fs::copy(&template, &seed).unwrap();
            }
            let folder = dir.path().join(format!("album-{}", i / 12));
            if i % 12 == 0 {
                std::fs::create_dir_all(&folder).unwrap();
            }
            let path = folder.join(format!("{i}.wav"));
            std::fs::hard_link(&seed, &path).unwrap();
            path
        })
        .collect();
    (dir, paths)
}

/// Metadata scan of 1k–100k files: one cold pass (empty cache) and three
/// incremental passes that reuse the cache because size and time match.
#[test]
#[ignore = "Creates up to 100,000 temporary PCM WAV links"]
fn tag_scan() {
    let run = BenchRun::new("tag_scan");
    let mut rows = Vec::new();
    for n in [1000, 10000, 50000, 100000] {
        let (dir, paths) = wav_library(n);
        let passes = crate::metadata_cache::measure(&paths, &dir.path().join("cache.json"));
        for (pass, micros) in passes.into_iter().enumerate() {
            let scenario = if pass == 0 {
                "tag_scan_cold"
            } else {
                "tag_scan_incremental"
            };
            record(&mut rows, scenario, n, micros);
        }
    }
    run.finish(&rows);
}

/// A gradient cover as JPEG bytes, `edge` pixels square.
fn cover_jpeg(edge: u32) -> Vec<u8> {
    let image = image::RgbImage::from_fn(edge, edge, |x, y| {
        image::Rgb([(x * 255 / edge) as u8, (y * 255 / edge) as u8, 128])
    });
    let mut bytes = Vec::new();
    image
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Jpeg,
        )
        .unwrap();
    bytes
}

/// Artwork cost per track for typical cover sizes: reading the cover bytes
/// (tags plus a `cover.jpg` sidecar), the 48 px playlist thumbnail (read,
/// decode, resize) and a full decode as used for the Now Playing panel.
#[test]
#[ignore = "Run individually with --ignored --nocapture --test-threads=1"]
fn artwork_scale() {
    const ROUNDS: usize = 200;
    let run = BenchRun::new("artwork");
    let mut rows = Vec::new();
    for (edge, read, thumb, decode) in [
        (
            600,
            "cover_read_600px",
            "thumbnail_600px",
            "full_decode_600px",
        ),
        (
            1500,
            "cover_read_1500px",
            "thumbnail_1500px",
            "full_decode_1500px",
        ),
        (
            3000,
            "cover_read_3000px",
            "thumbnail_3000px",
            "full_decode_3000px",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let track = dir.path().join("track.wav");
        crate::audio::setup::tone(&track, 48000).unwrap();
        let jpeg = cover_jpeg(edge);
        std::fs::write(dir.path().join("cover.jpg"), &jpeg).unwrap();

        let started = Instant::now();
        for _ in 0..ROUNDS {
            assert!(black_box(Media::read(&track)).cover.is_some());
        }
        record(&mut rows, read, ROUNDS, started.elapsed().as_micros());

        let mut decoder = thumbnails::ThumbnailDecoder::default();
        let started = Instant::now();
        for _ in 0..ROUNDS {
            assert!(black_box(decoder.read(&track)).is_some());
        }
        record(&mut rows, thumb, ROUNDS, started.elapsed().as_micros());

        let started = Instant::now();
        for _ in 0..ROUNDS {
            black_box(image::load_from_memory(&jpeg).unwrap().to_rgba8());
        }
        record(&mut rows, decode, ROUNDS, started.elapsed().as_micros());
    }
    run.finish(&rows);
}

/// UI-thread cost of a track change: the old path called `Media::read`
/// synchronously, the new path shows `Media::placeholder` and reads tags on a
/// worker. Both run against the same tagged WAV so the delta is the tag parse.
#[test]
#[ignore = "Run individually with --ignored --nocapture --test-threads=1"]
fn media_read_scale() {
    let run = BenchRun::new("media");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("track.wav");
    crate::audio::setup::tone(&path, 48000).unwrap();
    let mut rows = Vec::new();
    for (scenario, full) in [("media_placeholder", false), ("media_read", true)] {
        let started = Instant::now();
        for _ in 0..1000 {
            let media = if full {
                Media::read(&path)
            } else {
                Media::placeholder(&path)
            };
            black_box(media.title);
        }
        let micros = started.elapsed().as_micros();
        println!("{scenario},1000,{micros}");
        rows.push(Row {
            scenario,
            size: 1000,
            micros,
        });
    }
    run.finish(&rows);
}

/// The tags of generated track `i`: 12 tracks per album, 4 albums per artist.
fn generated_tags(i: usize) -> TrackInfo {
    const GENRES: [&str; 8] = [
        "Rock",
        "Jazz",
        "Pop",
        "Classical",
        "Electronic",
        "Folk",
        "Hip-Hop",
        "Metal",
    ];
    let album = i / 12;
    let artist = album / 4;
    TrackInfo {
        title: format!("Track {i} of album {album}"),
        artist: format!("Artist {artist:05}"),
        album: format!("Album {album:06}"),
        album_artist: format!("Artist {artist:05}"),
        genre: GENRES[artist % GENRES.len()].into(),
        year: Some(1960 + (album % 60) as u16),
        disc: Some(1),
        number: Some((i % 12 + 1) as u32),
        duration: Some(Duration::from_secs(120 + (i % 300) as u64)),
        rating: i.is_multiple_of(7).then_some((i % 5 + 1) as u8),
        ..TrackInfo::default()
    }
}

/// A generated library of `n` tracks: one playlist, tags as a tag scan would
/// find them, and listening data with a date added (and some plays) for
/// every track, as Rust Player keeps it since ratings and statistics.
fn large_library(n: usize) -> (Library, listening::Listening, Vec<TrackInfo>) {
    let mut library = Library::default();
    let mut listening = listening::Listening::default();
    let mut tracks = Vec::with_capacity(n);
    let list = &mut library.playlists[0];
    list.sort = Sort::Album;
    let now = listening::now();
    for i in 0..n {
        let album = i / 12;
        let artist = album / 4;
        let path = PathBuf::from(format!(
            "D:/Music/Artist {artist:05}/Album {album:06}/{:02} Track {i}.flac",
            i % 12 + 1
        ));
        list.tracks.push(path.clone());
        list.ids.push(TrackId(i as u64 + 1));
        tracks.push(generated_tags(i));
        let song = listening.songs.entry(path).or_default();
        song.added = now - (i as u64 % 400) * 86_400;
        if i.is_multiple_of(3) {
            song.plays = (i % 40) as u64 + 1;
            song.first = song.added;
            song.last = now - (i as u64 % 30) * 86_400;
        }
    }
    library.rebuild_locations();
    (library, listening, tracks)
}

/// Start, search, sorting, the album list and memory with 100,000 and
/// 250,000 generated tracks. Rows ending in `_mib` hold the working set
/// added since the size started, in MiB rather than µs.
#[test]
#[ignore = "Run individually with --ignored --nocapture --test-threads=1"]
fn large_library_scale() {
    let run = BenchRun::new("large_library");
    let dir = tempfile::tempdir().unwrap();
    let mut rows = Vec::new();
    for n in [100_000, 250_000] {
        let (library, listening, tags) = large_library(n);
        let folder = dir.path().join(n.to_string());
        std::fs::create_dir_all(&folder).unwrap();
        let library_path = folder.join("library.json");
        let listening_path = folder.join("listening.json");

        let start = Instant::now();
        let bytes = serde_json::to_vec(black_box(&library)).unwrap();
        record(&mut rows, "save_library", n, start.elapsed().as_micros());
        library::save_bytes(&bytes, &library_path).unwrap();
        let start = Instant::now();
        let bytes = serde_json::to_vec(black_box(&listening)).unwrap();
        record(&mut rows, "save_listening", n, start.elapsed().as_micros());
        library::save_bytes(&bytes, &listening_path).unwrap();
        drop((library, listening));

        // Start: the files the player reads before its window opens.
        let start = Instant::now();
        let library = Library::load(&library_path).unwrap();
        record(&mut rows, "load_library", n, start.elapsed().as_micros());
        let start = Instant::now();
        let listening = listening::Listening::load(&listening_path).unwrap();
        record(&mut rows, "load_listening", n, start.elapsed().as_micros());
        assert_eq!(library.playlists[0].tracks.len(), n);
        drop((library, listening));
        // What the player does: both files at once.
        let start = Instant::now();
        let (library, listening) = read_library_files(&library_path);
        record(&mut rows, "load_both", n, start.elapsed().as_micros());
        let (library, listening) = (library.unwrap(), listening.unwrap());

        // The tags arrive from the metadata cache; then the view is built.
        let start = Instant::now();
        let mut tags = tags;
        for (track, path) in tags.iter_mut().zip(&library.playlists[0].tracks) {
            track.prepare_search(path);
        }
        record(&mut rows, "prepare_search", n, start.elapsed().as_micros());
        // The player moves the tags into the view, so the copy is not timed.
        let copy = tags.clone();
        let start = Instant::now();
        let view = PlaylistView::for_list(copy, &library, &listening, 0);
        record(&mut rows, "view_album", n, start.elapsed().as_micros());

        let mut sorted = Library::default();
        sorted.playlists = vec![library.playlists[0].clone()];
        sorted.rebuild_locations();
        for (scenario, sort, format) in [
            ("sort_title", Sort::Title, ""),
            ("sort_artist", Sort::Artist, ""),
            ("sort_duration", Sort::Duration, ""),
            ("sort_format_rating", Sort::Format, "%rating%|%artist%"),
        ] {
            sorted.playlists[0].sort = sort;
            sorted.playlists[0].sort_format = format.into();
            let copy = tags.clone();
            let start = Instant::now();
            let view = PlaylistView::for_list(copy, &sorted, &listening, 0);
            record(&mut rows, scenario, n, start.elapsed().as_micros());
            black_box(view);
        }

        let list = &library.playlists[0];
        for (scenario, text) in [
            ("search_word", "absent"),
            ("search_artist", "artist 00042"),
            ("search_query", "artist HAS 00042 AND %date% AFTER 1990"),
            (
                "search_rating",
                "rating GREATER 3 SORT DESCENDING BY rating",
            ),
        ] {
            let start = Instant::now();
            let found = SearchResults::new(0, black_box(text), list, Some(&view), &listening);
            record(&mut rows, scenario, n, start.elapsed().as_micros());
            black_box(found.count);
        }

        let universe: Vec<SmartSource> = list
            .tracks
            .iter()
            .zip(&tags)
            .map(|(path, info)| SmartSource {
                path: path.clone(),
                info: info.clone(),
                stats: listening.stats(path),
            })
            .collect();
        let start = Instant::now();
        let members = smart_query_members(
            "added DURING LAST 2 WEEKS SORT BY artist",
            black_box(&universe),
            listening::now(),
        );
        record(&mut rows, "smart_playlist", n, start.elapsed().as_micros());
        assert!(!members.is_empty());
        drop(universe);

        let items: Vec<_> = list
            .tracks
            .iter()
            .zip(&tags)
            .enumerate()
            .map(|(index, (path, info))| {
                (
                    album_tree::Entry {
                        list: 0,
                        index,
                        path: path.clone(),
                    },
                    info.clone(),
                )
            })
            .collect();
        let start = Instant::now();
        let tree = album_tree::build("%album artist%|%album%", items).unwrap();
        record(&mut rows, "album_list", n, start.elapsed().as_micros());

        drop((tree, view, tags, library, listening));
        // Memory in fresh processes: a heap keeps what it once held, so
        // this process cannot show what each step needs.
        for step in ["loaded", "view", "album_list"] {
            let mib = memory_probe(&folder, n, step);
            record(&mut rows, step_row(step), n, mib);
        }
    }
    run.finish(&rows);
}

fn step_row(step: &str) -> &'static str {
    match step {
        "loaded" => "memory_loaded_mib",
        "view" => "memory_view_mib",
        _ => "memory_album_list_mib",
    }
}

/// Runs `large_library_memory_probe` in a new process and returns the
/// working set it reports, in MiB.
fn memory_probe(folder: &Path, n: usize, step: &str) -> u128 {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "benchmarks::large_library_memory_probe",
            "--exact",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("RP_PROBE_FOLDER", folder)
        .env("RP_PROBE_TRACKS", n.to_string())
        .env("RP_PROBE_STEP", step)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines()
        .find_map(|line| Some(line.split_once("PROBE_MIB ")?.1))
        .and_then(|mib| mib.trim().parse().ok())
        .unwrap_or_else(|| panic!("memory probe printed no result: {text}"))
}

/// Started by `large_library_scale`: loads the library like the player,
/// then builds the playlist view and album list as far as `RP_PROBE_STEP`
/// says, and prints how much the working set grew. Does nothing without it.
#[test]
#[ignore = "Started by large_library_scale"]
fn large_library_memory_probe() {
    let (Ok(folder), Ok(n), Ok(step)) = (
        std::env::var("RP_PROBE_FOLDER"),
        std::env::var("RP_PROBE_TRACKS"),
        std::env::var("RP_PROBE_STEP"),
    ) else {
        return;
    };
    let n: usize = n.parse().unwrap();
    let before = process_usage().working_set;
    let (library, listening) = read_library_files(&Path::new(&folder).join("library.json"));
    let (library, listening) = (library.unwrap(), listening.unwrap());
    let mut kept: Vec<Box<dyn std::any::Any>> = Vec::new();
    if step != "loaded" {
        let tags: Vec<TrackInfo> = library.playlists[0]
            .tracks
            .iter()
            .enumerate()
            .map(|(index, path)| {
                let mut tags = generated_tags(index);
                tags.prepare_search(path);
                tags
            })
            .collect();
        assert_eq!(tags.len(), n);
        if step == "album_list" {
            let items = library.playlists[0]
                .tracks
                .iter()
                .zip(&tags)
                .enumerate()
                .map(|(index, (path, info))| {
                    (
                        album_tree::Entry {
                            list: 0,
                            index,
                            path: path.clone(),
                        },
                        info.clone(),
                    )
                })
                .collect();
            kept.push(Box::new(
                album_tree::build("%album artist%|%album%", items).unwrap(),
            ));
        }
        kept.push(Box::new(PlaylistView::for_list(
            tags, &library, &listening, 0,
        )));
    }
    let used = process_usage().working_set.saturating_sub(before);
    println!(
        "
PROBE_MIB {}",
        used >> 20
    );
    black_box((kept, library, listening));
}

#[test]
#[ignore = "Isolated 100k startup and playlist interaction probe"]
fn startup_action_probe() {
    use egui_kittest::kittest::Queryable;
    let n = 100_000;
    let mut rows = Vec::new();
    let dir = tempfile::tempdir().unwrap();
    let paths: Vec<_> = (0..n)
        .map(|i| dir.path().join("missing").join(format!("Track {i}.wav")))
        .collect();
    for _ in 0..5 {
        let mut test = crate::ui_tests::TestPlayer::with_library(|l| {
            l.playlists[0].tracks = paths.clone();
            l.playlists[0].sort = Sort::Album;
        });
        let start = Instant::now();
        test.harness.get_by_label("Tracks").click();
        for _ in 0..8 {
            test.harness.step();
            if test.player().library.playlists[0].sort == Sort::Title {
                break;
            }
        }
        assert_eq!(test.player().library.playlists[0].sort, Sort::Title);
        record(&mut rows, "tracks_click", n, start.elapsed().as_micros());
        test.wait_for("index", |p| p.views.contains_key(&0));
        test.player().exit();
    }
    for _ in 0..5 {
        let cpu = process_usage();
        let start = Instant::now();
        let tracks = metadata_cache::scan_for_test(&paths, &dir.path().join("cache.json"));
        record(&mut rows, "scan_missing", n, start.elapsed().as_micros());
        assert_eq!(tracks.len(), n);
        let after = process_usage();
        record(
            &mut rows,
            "scan_cpu",
            n,
            after.user_micros + after.kernel_micros - cpu.user_micros - cpu.kernel_micros,
        );
        println!(
            "working {} peak {}",
            after.working_set, after.peak_working_set
        );
    }
    write_csv("startup-action", &rows);
}

#[test]
#[ignore = "Isolated spectrum analysis and UI cost, no output device"]
fn spectrum_cost() {
    let mut rows = Vec::new();
    let mut spectrum = visualize::Spectrum::default();
    for rate in [44100, 48000, 96000, 192000, 384000] {
        spectrum.window = (0..visualize::FFT_SIZE)
            .map(|i| 0.5 * (i as f32 * std::f32::consts::TAU * 1000. / rate as f32).sin())
            .collect();
        for _ in 0..6 {
            let start = Instant::now();
            for _ in 0..3000 {
                black_box(&mut spectrum).analyse(rate, 1. / 30.);
            }
            record(
                &mut rows,
                "fft_3000",
                rate as usize,
                start.elapsed().as_micros(),
            );
        }
    }
    let mut test = crate::ui_tests::TestPlayer::new();
    for (name, on, minimized) in [
        ("off", false, false),
        ("visible", true, false),
        ("minimized", true, true),
    ] {
        test.player().library.spectrum = on;
        test.harness
            .input_mut()
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .minimized = Some(minimized);
        test.settle();
        for _ in 0..6 {
            let start = process_usage();
            for _ in 0..1000 {
                test.harness.step();
            }
            let end = process_usage();
            record(
                &mut rows,
                name,
                1000,
                end.kernel_micros + end.user_micros - start.kernel_micros - start.user_micros,
            );
        }
    }
    write_csv("spectrum", &rows);
}

/// Run in a fresh process for each sample. No desktop, audio or network access.
#[cfg(windows)]
#[test]
#[ignore = "Release comparison with the headless player"]
fn desktop_frame_cost() {
    let start = Instant::now();
    let mut test = crate::ui_tests::TestPlayer::with_library(|l| {
        l.playlists[0].tracks = (0..2000)
            .map(|i| PathBuf::from(format!("missing/Track {i}.wav")))
            .collect();
        l.playlists[0].sort = Sort::Album;
    });
    let startup = start.elapsed().as_micros();
    test.wait_for("index", |p| p.views.contains_key(&0));
    test.settle();
    let before = process_usage();
    let start = Instant::now();
    for _ in 0..600 {
        test.harness.step();
    }
    let wall = start.elapsed().as_micros();
    let after = process_usage();
    let cpu = after.user_micros + after.kernel_micros - before.user_micros - before.kernel_micros;
    println!(
        "FRAME_SAMPLE {startup} {wall} {cpu} {} {}",
        after.working_set, after.peak_working_set
    );
    test.player().exit();
}

#[test]
#[ignore = "Layout cost with a large filter collection"]
fn expanded_filters_cost() {
    let mut test = crate::ui_tests::TestPlayer::new();
    let player = test.player();
    player.facets = Some(FacetCache {
        list: player.library.selected,
        values: (0..2000)
            .map(|i| search::Facet {
                kind: search::FacetKind::Artist,
                value: format!("Artist {i:04}"),
                count: 1,
            })
            .collect(),
        preview: (0..6).collect(),
    });
    player.facets_expanded = true;
    test.settle();
    let start = Instant::now();
    for _ in 0..30 {
        test.harness.step();
    }
    println!("FILTER_SAMPLE {}", start.elapsed().as_micros());
    test.player().exit();
}

/// Keep data generation outside the timed regions and use a realistic
/// mix of shared album credits, guest artists and multi-valued genres.
#[test]
#[ignore = "Release comparison with 50,000 generated tracks"]
fn library_interaction_cost() {
    let (library, listening, mut tags) = large_library(50_000);
    for (i, t) in tags.iter_mut().enumerate() {
        if i % 4 == 0 {
            t.artist.push_str("; Guest");
            t.genre.push_str(" / Pop");
        }
    }
    let start = Instant::now();
    let facets = search::collect_facets(black_box(&tags), usize::MAX);
    let filter = start.elapsed().as_micros();
    let start = Instant::now();
    let view = PlaylistView::for_list(tags, &library, &listening, 0);
    let album = start.elapsed().as_micros();
    println!(
        "LIBRARY_SAMPLE {filter} {album} {} {}",
        facets.len(),
        view.rows.len()
    );
    black_box((facets, view));
}

#[test]
#[ignore = "Measure visible hearts against the original linear search"]
fn favorite_membership_cost() {
    let (mut library, _, _) = large_library(20_000);
    let list = library.favorites_index_or_create();
    library.playlists[list].tracks = library.playlists[0]
        .tracks
        .iter()
        .step_by(2)
        .cloned()
        .collect();
    library.rebuild_locations();
    library.migrate_favorite_ids();
    let rows = &library.playlists[0].ids[..2_000];
    for indexed in [false, true] {
        let start = Instant::now();
        let hits = rows
            .iter()
            .filter(|&&id| {
                let lib = black_box(&library);
                if indexed {
                    lib.is_favorite_id(id)
                } else {
                    lib.favorite_ids.contains(&Some(id)) || lib.playlists[list].ids.contains(&id)
                }
            })
            .count();
        let elapsed = start.elapsed().as_nanos();
        assert_eq!(hits, 1000);
        println!("HEART_SAMPLE {indexed} {elapsed}");
    }
}

/// Run in a separate process so the working set delta covers just undo history.
#[cfg(windows)]
#[test]
#[ignore = "isolated memory and timing benchmark"]
fn playlist_edit_memory() {
    let mut test = crate::ui_tests::TestPlayer::new();
    let player = test.player();
    let n = 1766;
    let list = 0;
    let paths: Vec<_> = (0..n)
        .map(|i| {
            PathBuf::from(format!(
                "C:/Music/Artist {}/Album {}/Track {i}.flac",
                i / 48,
                i / 12
            ))
        })
        .collect();
    let tags = paths
        .iter()
        .enumerate()
        .map(|(i, path)| {
            let mut info = generated_tags(i);
            info.prepare_search(path);
            info
        })
        .collect();
    player.library.playlists[list].tracks = paths;
    player.library.rebuild_locations();
    player
        .views
        .insert(list, PlaylistView::build(tags, library::Sort::Added, false));
    let before = process_usage().working_set;
    let start = Instant::now();
    for index in 0..64 {
        player.record_edit(list);
        let p = &mut player.library.playlists[list];
        p.tracks.swap(index, index + 1);
        p.ids.swap(index, index + 1);
        player
            .views
            .get_mut(&list)
            .unwrap()
            .tracks
            .swap(index, index + 1);
    }
    let elapsed = start.elapsed();
    let delta = process_usage().working_set.saturating_sub(before);
    assert_eq!(player.undo.len(), 64);
    println!(
        "64 edits, delta KiB {}, time us {}",
        delta / 1024,
        elapsed.as_micros()
    );
}
