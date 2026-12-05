//! Whole-file tools: the dynamic range meter and the file check. Both decode
//! every sample, so they run on worker threads with progress and cancelling.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock, RwLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use crate::audio::{OutputOptions, decoder::Source};

pub const CANCELLED: &str = "Cancelled";

/// The tag names foobar2000's DR meter writes, so both players read each
/// other's values.
pub const TRACK_TAG: &str = "DYNAMIC RANGE";
pub const ALBUM_TAG: &str = "ALBUM DYNAMIC RANGE";

/// A measured track: the DR value before rounding, so an album can average
/// the exact values, plus the figures the report shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dr {
    pub value: f32,
    pub peak_db: f32,
    pub rms_db: f32,
    pub duration: Duration,
}

impl Dr {
    pub fn rounded(&self) -> u8 {
        round(self.value)
    }
}

fn round(value: f32) -> u8 {
    value.round().clamp(0.0, 99.0) as u8
}

/// The album value is the rounded mean of its tracks' values.
pub fn album_value(tracks: &[f32]) -> Option<u8> {
    (!tracks.is_empty()).then(|| round(tracks.iter().sum::<f32>() / tracks.len() as f32))
}

/// Per channel: the current three-second block and the finished ones.
#[derive(Default)]
struct Channel {
    squares: f64,
    peak: f32,
    blocks: Vec<(f64, f32)>,
    total_squares: f64,
    total_peak: f32,
}

impl Channel {
    fn close_block(&mut self, frames: usize) {
        if frames > 0 {
            let rms = (2.0 * self.squares / frames as f64).sqrt();
            self.blocks.push((rms, self.peak));
        }
        self.squares = 0.0;
        self.peak = 0.0;
    }

    /// 20·log10(second-highest block peak / RMS of the loudest 20 % blocks).
    fn dr(&mut self) -> Option<f64> {
        if self.blocks.is_empty() {
            return None;
        }
        let mut peaks: Vec<f32> = self.blocks.iter().map(|block| block.1).collect();
        peaks.sort_by(|a, b| b.total_cmp(a));
        let peak = f64::from(peaks.get(1).copied().unwrap_or(peaks[0]));
        self.blocks.sort_by(|a, b| b.0.total_cmp(&a.0));
        let top = ((self.blocks.len() as f64 * 0.2) as usize).max(1);
        let rms = (self.blocks[..top]
            .iter()
            .map(|block| block.0 * block.0)
            .sum::<f64>()
            / top as f64)
            .sqrt();
        (rms > 0.0 && peak > 0.0).then(|| 20.0 * (peak / rms).log10())
    }
}

fn decibels(value: f64) -> f32 {
    if value > 0.0 {
        (20.0 * value.log10()) as f32
    } else {
        f32::NEG_INFINITY
    }
}

/// Measures the dynamic range the way the DR meter does: three-second
/// blocks per channel, the second-highest block peak against the RMS of the
/// loudest fifth of the blocks, averaged over the channels.
pub fn measure(
    path: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(f32),
) -> Result<Dr, String> {
    if crate::stream::is_stream(path) {
        return Err(crate::stream::NO_END.into());
    }
    let mut source = Source::open_with_options(path, OutputOptions::default())?;
    let rate = source.info.rate as usize;
    let channels = usize::from(source.info.channels);
    let expected = source.duration;
    let block = rate * 3;
    let mut state: Vec<Channel> = (0..channels).map(|_| Channel::default()).collect();
    let mut in_block = 0;
    let mut frames = 0_u64;
    let mut buffer = None;
    while let Some(packet) = source.next::<f32>(&mut buffer)? {
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED.into());
        }
        for frame in packet.chunks_exact(channels) {
            for (channel, &sample) in state.iter_mut().zip(frame) {
                let square = f64::from(sample) * f64::from(sample);
                channel.squares += square;
                channel.total_squares += square;
                let level = sample.abs();
                channel.peak = channel.peak.max(level);
                channel.total_peak = channel.total_peak.max(level);
            }
            in_block += 1;
            if in_block == block {
                for channel in &mut state {
                    channel.close_block(block);
                }
                in_block = 0;
            }
        }
        frames += (packet.len() / channels) as u64;
        if let Some(expected) = expected.filter(|expected| !expected.is_zero()) {
            progress((frames as f64 / rate as f64 / expected.as_secs_f64()).min(1.0) as f32);
        }
    }
    if frames == 0 {
        return Err("The file holds no audio".into());
    }
    for channel in &mut state {
        channel.close_block(in_block);
    }
    let values: Vec<f64> = state.iter_mut().filter_map(Channel::dr).collect();
    if values.is_empty() {
        return Err("The track is silent".into());
    }
    let value = values.iter().sum::<f64>() / values.len() as f64;
    let peak = state
        .iter()
        .map(|channel| channel.total_peak)
        .fold(0.0, f32::max);
    let mean_square = state
        .iter()
        .map(|channel| channel.total_squares / frames as f64)
        .sum::<f64>()
        / channels as f64;
    Ok(Dr {
        value: value as f32,
        peak_db: decibels(f64::from(peak)),
        rms_db: decibels(mean_square.sqrt()),
        duration: Duration::from_secs_f64(frames as f64 / rate as f64),
    })
}

/// A file that decoded to the end.
#[derive(Clone, Debug, PartialEq)]
pub struct Checked {
    pub duration: Duration,
    /// Decoded fine, but something looks off, such as audio ending early.
    pub warning: Option<String>,
}

/// Decodes every packet and checks FLAC files against their MD5 checksum.
/// The first decoding error ends the check with its position.
pub fn check(
    path: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(f32),
) -> Result<Checked, String> {
    if crate::stream::is_stream(path) {
        return Err(crate::stream::NO_END.into());
    }
    let options = OutputOptions {
        verify_flac: true,
        ..OutputOptions::default()
    };
    let mut source = Source::open_with_options(path, options)?;
    let rate = f64::from(source.info.rate);
    let channels = usize::from(source.info.channels);
    let expected = source.duration;
    let mut frames = 0_u64;
    let mut buffer = None;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED.into());
        }
        let at = Duration::from_secs_f64(frames as f64 / rate);
        match source.next::<f32>(&mut buffer) {
            Ok(Some(packet)) => frames += (packet.len() / channels) as u64,
            Ok(None) => break,
            Err(error) => {
                return Err(format!(
                    "{error} (at {})",
                    crate::title_format::duration_text(at.as_secs())
                ));
            }
        }
        if let Some(expected) = expected.filter(|expected| !expected.is_zero()) {
            progress((frames as f64 / rate / expected.as_secs_f64()).min(1.0) as f32);
        }
    }
    if frames == 0 {
        return Err("The file holds no audio".into());
    }
    let duration = Duration::from_secs_f64(frames as f64 / rate);
    let warning = expected
        .filter(|expected| duration + Duration::from_millis(500) < *expected)
        .map(|expected| {
            format!(
                "Audio ends at {} of {}",
                crate::title_format::duration_text(duration.as_secs()),
                crate::title_format::duration_text(expected.as_secs())
            )
        });
    Ok(Checked { duration, warning })
}

/// Worker events for a batch. Indices are positions in the batch.
pub enum Event<T> {
    Started(usize),
    Progress(usize, f32),
    Finished(usize, Result<T, String>),
    /// Every worker stopped.
    Done,
}

pub struct Run<T> {
    pub events: mpsc::Receiver<Event<T>>,
    cancel: Arc<AtomicBool>,
}

impl<T> Run<T> {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

pub type Job<T> = fn(&Path, &AtomicBool, &mut dyn FnMut(f32)) -> Result<T, String>;

/// Runs `job` over `paths` on a few worker threads. `repaint` wakes the UI.
pub fn start<T: Send + 'static>(
    paths: Vec<PathBuf>,
    job: Job<T>,
    repaint: impl Fn() + Send + Sync + 'static,
) -> Run<T> {
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let workers = std::thread::available_parallelism()
        .map_or(2, |count| count.get() / 2)
        .clamp(1, 8)
        .min(paths.len().max(1));
    let paths = Arc::new(paths);
    let next = Arc::new(AtomicUsize::new(0));
    let running = Arc::new(AtomicUsize::new(workers));
    let repaint = Arc::new(repaint);
    for _ in 0..workers {
        let (paths, next, running, cancel, tx, repaint) = (
            paths.clone(),
            next.clone(),
            running.clone(),
            cancel.clone(),
            tx.clone(),
            repaint.clone(),
        );
        std::thread::spawn(move || {
            while !cancel.load(Ordering::Relaxed) {
                let index = next.fetch_add(1, Ordering::Relaxed);
                let Some(path) = paths.get(index) else {
                    break;
                };
                let _ = tx.send(Event::Started(index));
                repaint();
                let mut last = Instant::now();
                let mut progress = |fraction: f32| {
                    if last.elapsed() >= Duration::from_millis(150) {
                        last = Instant::now();
                        let _ = tx.send(Event::Progress(index, fraction));
                        repaint();
                    }
                };
                let result = job(path, &cancel, &mut progress);
                let _ = tx.send(Event::Finished(index, result));
                repaint();
            }
            if running.fetch_sub(1, Ordering::AcqRel) == 1 {
                let _ = tx.send(Event::Done);
                repaint();
            }
        });
    }
    Run { events: rx, cancel }
}

/// A measured value as the library keeps it for `%dynamic range%`.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct Stored {
    pub track: u8,
    #[serde(default)]
    pub album: Option<u8>,
}

/// The library's measured values, readable by title formatting without
/// passing the library into every format call. Keyed by `path_key`.
static STORED: LazyLock<RwLock<HashMap<String, Stored>>> = LazyLock::new(Default::default);

pub fn share(values: &HashMap<String, Stored>) {
    if let Ok(mut stored) = STORED.write() {
        stored.clone_from(values);
    }
}

pub fn stored(path: &Path) -> Option<Stored> {
    let stored = STORED.read().ok()?;
    if stored.is_empty() {
        return None;
    }
    stored.get(&crate::library::path_key(path)).copied()
}

/// Writes `DYNAMIC RANGE` and, for an album, `ALBUM DYNAMIC RANGE`. Lofty's
/// generic tag has no free-form keys, so each container is handled itself.
pub fn write_tags(path: &Path, track: u8, album: Option<u8>) -> Result<(), String> {
    if crate::archive::is_member(path) {
        return Err("Files inside an archive are read-only".into());
    }
    use lofty::{
        ape::{ApeFile, ApeItem, ApeTag},
        config::{ParseOptions, WriteOptions},
        file::{AudioFile, FileType},
        flac::FlacFile,
        id3::v2::Id3v2Tag,
        iff::{aiff::AiffFile, wav::WavFile},
        mp4::{Atom, AtomData, AtomIdent, Ilst, Mp4File},
        mpeg::MpegFile,
        ogg::{OpusFile, VorbisComments, VorbisFile},
        tag::ItemValue,
        wavpack::WavPackFile,
    };

    if crate::cue::reference(path).is_some() {
        return Err("A CUE track shares its file; tag the whole file instead".into());
    }
    let error = |error: lofty::error::LoftyError| error.to_string();
    let track = track.to_string();
    let album = album.map(|album| album.to_string());
    let file_type = lofty::probe::Probe::open(path)
        .and_then(|probe| Ok(probe.guess_file_type()?))
        .map_err(error)?
        .file_type()
        .ok_or("Unknown file type")?;
    let mut file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let options = ParseOptions::new();
    let id3 = |tag: &mut Id3v2Tag| {
        tag.insert_user_text(TRACK_TAG.into(), track.clone());
        match &album {
            Some(album) => {
                tag.insert_user_text(ALBUM_TAG.into(), album.clone());
            }
            None => {
                tag.remove_user_text(ALBUM_TAG);
            }
        }
    };
    let vorbis = |tag: &mut VorbisComments| {
        let _ = tag.remove(TRACK_TAG).count();
        let _ = tag.remove(ALBUM_TAG).count();
        tag.insert(TRACK_TAG.into(), track.clone());
        if let Some(album) = &album {
            tag.insert(ALBUM_TAG.into(), album.clone());
        }
    };
    let ape = |tag: &mut ApeTag| -> Result<(), String> {
        tag.remove(ALBUM_TAG);
        tag.insert(ApeItem::new(TRACK_TAG.into(), ItemValue::Text(track.clone())).map_err(error)?);
        if let Some(album) = &album {
            tag.insert(
                ApeItem::new(ALBUM_TAG.into(), ItemValue::Text(album.clone())).map_err(error)?,
            );
        }
        Ok(())
    };
    let save = WriteOptions::default();
    match file_type {
        FileType::Mpeg => {
            let mut audio = MpegFile::read_from(&mut file, options).map_err(error)?;
            drop(file);
            if audio.id3v2().is_none() {
                audio.set_id3v2(Id3v2Tag::new());
            }
            audio.id3v2_mut().map(id3);
            audio.save_to_path(path, save).map_err(error)
        }
        FileType::Wav => {
            let mut audio = WavFile::read_from(&mut file, options).map_err(error)?;
            drop(file);
            if audio.id3v2().is_none() {
                audio.set_id3v2(Id3v2Tag::new());
            }
            audio.id3v2_mut().map(id3);
            audio.save_to_path(path, save).map_err(error)
        }
        FileType::Aiff => {
            let mut audio = AiffFile::read_from(&mut file, options).map_err(error)?;
            drop(file);
            if audio.id3v2().is_none() {
                audio.set_id3v2(Id3v2Tag::new());
            }
            audio.id3v2_mut().map(id3);
            audio.save_to_path(path, save).map_err(error)
        }
        FileType::Flac => {
            let mut audio = FlacFile::read_from(&mut file, options).map_err(error)?;
            drop(file);
            if audio.vorbis_comments().is_none() {
                audio.set_vorbis_comments(VorbisComments::default());
            }
            audio.vorbis_comments_mut().map(vorbis);
            audio.save_to_path(path, save).map_err(error)
        }
        FileType::Opus => {
            let mut audio = OpusFile::read_from(&mut file, options).map_err(error)?;
            drop(file);
            vorbis(audio.vorbis_comments_mut());
            audio.save_to_path(path, save).map_err(error)
        }
        FileType::Vorbis => {
            let mut audio = VorbisFile::read_from(&mut file, options).map_err(error)?;
            drop(file);
            vorbis(audio.vorbis_comments_mut());
            audio.save_to_path(path, save).map_err(error)
        }
        FileType::Mp4 => {
            let mut audio = Mp4File::read_from(&mut file, options).map_err(error)?;
            drop(file);
            if audio.ilst().is_none() {
                audio.set_ilst(Ilst::new());
            }
            let ident = |name: &'static str| AtomIdent::Freeform {
                mean: "com.apple.iTunes".into(),
                name: name.into(),
            };
            if let Some(ilst) = audio.ilst_mut() {
                let _ = ilst.remove(&ident(ALBUM_TAG)).count();
                ilst.insert(Atom::new(ident(TRACK_TAG), AtomData::UTF8(track.clone())));
                if let Some(album) = &album {
                    ilst.insert(Atom::new(ident(ALBUM_TAG), AtomData::UTF8(album.clone())));
                }
            }
            audio.save_to_path(path, save).map_err(error)
        }
        FileType::Ape => {
            let mut audio = ApeFile::read_from(&mut file, options).map_err(error)?;
            drop(file);
            if audio.ape().is_none() {
                audio.set_ape(ApeTag::new());
            }
            if let Some(tag) = audio.ape_mut() {
                ape(tag)?;
            }
            audio.save_to_path(path, save).map_err(error)
        }
        FileType::WavPack => {
            let mut audio = WavPackFile::read_from(&mut file, options).map_err(error)?;
            drop(file);
            if audio.ape().is_none() {
                audio.set_ape(ApeTag::new());
            }
            if let Some(tag) = audio.ape_mut() {
                ape(tag)?;
            }
            audio.save_to_path(path, save).map_err(error)
        }
        _ => Err("This file type cannot hold a dynamic range tag".into()),
    }
}

/// `left` and `right` as 16-bit stereo PCM in a WAV file, for tests.
#[cfg(test)]
pub(crate) fn write_wav(path: &Path, rate: u32, frames: &[(f32, f32)]) {
    use std::io::Write;
    let mut pcm = Vec::with_capacity(frames.len() * 4);
    for (left, right) in frames {
        for sample in [left, right] {
            let value = (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16;
            pcm.extend(value.to_le_bytes());
        }
    }
    let mut file = std::fs::File::create(path).unwrap();
    let bytes = pcm.len() as u32;
    file.write_all(b"RIFF").unwrap();
    file.write_all(&(bytes + 36).to_le_bytes()).unwrap();
    file.write_all(b"WAVEfmt \x10\x00\x00\x00\x01\x00\x02\x00")
        .unwrap();
    file.write_all(&rate.to_le_bytes()).unwrap();
    file.write_all(&(rate * 4).to_le_bytes()).unwrap();
    file.write_all(b"\x04\x00\x10\x00data").unwrap();
    file.write_all(&bytes.to_le_bytes()).unwrap();
    file.write_all(&pcm).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(rate: u32, seconds: u32, amplitude: f32) -> Vec<(f32, f32)> {
        (0..rate * seconds)
            .map(|frame| {
                let value =
                    amplitude * (std::f32::consts::TAU * 441.0 * frame as f32 / rate as f32).sin();
                (value, value)
            })
            .collect()
    }

    fn measure_file(path: &Path) -> Result<Dr, String> {
        measure(path, &AtomicBool::new(false), &mut |_| {})
    }

    #[test]
    fn a_steady_sine_has_no_dynamic_range() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("sine.wav");
        write_wav(&path, 44_100, &sine(44_100, 9, 0.5));
        let dr = measure_file(&path).unwrap();
        assert_eq!(dr.rounded(), 0);
        assert!((dr.peak_db + 6.02).abs() < 0.1, "{}", dr.peak_db);
        assert_eq!(dr.duration.as_secs(), 9);
    }

    #[test]
    fn peaks_in_two_blocks_set_the_value() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("peaks.wav");
        let mut frames = sine(44_100, 15, 0.25);
        frames[1_000] = (1.0, 1.0);
        frames[44_100 * 4] = (1.0, 1.0);
        write_wav(&path, 44_100, &frames);
        // Second-highest peak 1.0 against an RMS of 0.25: 12 dB.
        assert_eq!(measure_file(&path).unwrap().rounded(), 12);
    }

    #[test]
    fn one_peak_alone_does_not_count() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("one peak.wav");
        let mut frames = sine(44_100, 15, 0.25);
        frames[1_000] = (1.0, 1.0);
        write_wav(&path, 44_100, &frames);
        assert_eq!(measure_file(&path).unwrap().rounded(), 0);
    }

    #[test]
    fn silence_has_no_value() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("silence.wav");
        write_wav(&path, 44_100, &vec![(0.0, 0.0); 44_100 * 4]);
        assert!(measure_file(&path).is_err());
    }

    #[test]
    fn the_album_value_averages_exact_track_values() {
        assert_eq!(album_value(&[7.4, 8.4]), Some(8));
        assert_eq!(album_value(&[7.4, 7.4]), Some(7));
        assert_eq!(album_value(&[]), None);
    }

    #[test]
    fn cancelling_stops_the_measurement() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("sine.wav");
        write_wav(&path, 44_100, &sine(44_100, 4, 0.5));
        let result = measure(&path, &AtomicBool::new(true), &mut |_| {});
        assert_eq!(result.unwrap_err(), CANCELLED);
    }

    #[test]
    fn checks_good_and_broken_files() {
        let directory = tempfile::tempdir().unwrap();
        let good = directory.path().join("good.wav");
        write_wav(&good, 44_100, &sine(44_100, 2, 0.5));
        let checked = check(&good, &AtomicBool::new(false), &mut |_| {}).unwrap();
        assert_eq!(checked.warning, None);
        assert_eq!(checked.duration.as_secs(), 2);

        // The header promises four seconds; only two are there.
        let short = directory.path().join("short.wav");
        let mut bytes = std::fs::read(&good).unwrap();
        let promised = (44_100_u32 * 4 * 4).to_le_bytes();
        bytes[40..44].copy_from_slice(&promised);
        std::fs::write(&short, bytes).unwrap();
        let result = check(&short, &AtomicBool::new(false), &mut |_| {});
        assert!(
            result.as_ref().is_err() || result.as_ref().unwrap().warning.is_some(),
            "{result:?}"
        );

        let garbage = directory.path().join("garbage.mp3");
        std::fs::write(&garbage, vec![0x55; 4_096]).unwrap();
        assert!(check(&garbage, &AtomicBool::new(false), &mut |_| {}).is_err());
    }

    #[test]
    fn batches_report_every_file() {
        let directory = tempfile::tempdir().unwrap();
        let paths: Vec<PathBuf> = (0..3)
            .map(|index| {
                let path = directory.path().join(format!("{index}.wav"));
                write_wav(&path, 44_100, &sine(44_100, 1, 0.5));
                path
            })
            .collect();
        let run = start(paths, check, || {});
        let mut finished = 0;
        for event in run.events.iter() {
            match event {
                Event::Finished(_, result) => {
                    assert!(result.is_ok());
                    finished += 1;
                }
                Event::Done => break,
                _ => {}
            }
        }
        assert_eq!(finished, 3);
    }

    #[test]
    fn writes_dynamic_range_tags() {
        use lofty::{config::ParseOptions, file::AudioFile, iff::wav::WavFile};
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("tagged.wav");
        write_wav(&path, 44_100, &sine(44_100, 1, 0.5));
        write_tags(&path, 9, Some(10)).unwrap();
        write_tags(&path, 8, None).unwrap();
        let mut file = std::fs::File::open(&path).unwrap();
        let wav = WavFile::read_from(&mut file, ParseOptions::new()).unwrap();
        let tag = wav.id3v2().unwrap();
        assert_eq!(tag.get_user_text(TRACK_TAG), Some("8"));
        assert_eq!(tag.get_user_text(ALBUM_TAG), None);
        // The audio is still intact.
        assert!(check(&path, &AtomicBool::new(false), &mut |_| {}).is_ok());
    }

    #[test]
    fn stored_values_are_found_by_path() {
        let path = Path::new(r"C:\Music\Stored DR Test.flac");
        let mut values = HashMap::new();
        values.insert(
            crate::library::path_key(path),
            Stored {
                track: 11,
                album: Some(10),
            },
        );
        share(&values);
        assert_eq!(stored(path).map(|stored| stored.track), Some(11));
        share(&HashMap::new());
        assert_eq!(stored(path), None);
    }
}
