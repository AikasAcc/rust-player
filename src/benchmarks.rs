use super::*;
use std::hint::black_box;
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
    let (page_faults, peak_working_set) =
        if unsafe { GetProcessMemoryInfo(process, &mut memory, memory.cb) }.is_ok() {
            (memory.PageFaultCount, memory.PeakWorkingSetSize)
        } else {
            (0, 0)
        };
    ProcessUsage {
        user_micros,
        kernel_micros,
        page_faults,
        peak_working_set,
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

        let started = Instant::now();
        for _ in 0..ROUNDS {
            assert!(black_box(thumbnails::thumbnail(&track)).is_some());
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
