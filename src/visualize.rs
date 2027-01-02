//! Spectrum analyser and waveform seekbar data.
//!
//! The spectrum reads the samples that are audible right now from a small tap
//! the decoder fills (see `audio::AudioTrack::audible_window`) and runs a
//! 2048-point FFT on the UI thread, at the rendering cadence while it is shown.
//! Waveforms decode the whole track once on a worker thread and keep the peaks
//! in a small file per track, so a track that was seen before draws at once.

use crate::audio::{OutputOptions, decoder::Source};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc,
    },
    thread,
    time::UNIX_EPOCH,
};

/// Samples per analysis window: 46 ms at 44.1 kHz, about 21 Hz per bin.
pub const FFT_SIZE: usize = 2048;
/// Bars drawn by the spectrum.
pub const BANDS: usize = 28;
/// Level shown as an empty bar.
const FLOOR_DB: f32 = -66.0;
/// Bars fall by this share of their height per second.
const FALL_PER_SECOND: f32 = 1.4;
/// Lowest and highest analysed frequency.
const LOW_HZ: f32 = 40.0;
const HIGH_HZ: f32 = 16_000.0;
/// Music loses energy towards the treble; tilting by a few dB per octave keeps
/// the upper bars from looking empty.
const TILT_DB_PER_OCTAVE: f32 = 3.0;

// Each stage uses a stride through the same unit circle. Initialise on
// first use so a hidden visualizer does not pay for trigonometry.
static ROOTS: std::sync::LazyLock<[(f32, f32); FFT_SIZE / 2]> = std::sync::LazyLock::new(|| {
    std::array::from_fn(|k| {
        let angle = -std::f64::consts::TAU / FFT_SIZE as f64;
        let (sin, cos) = (angle * k as f64).sin_cos();
        (cos as f32, sin as f32)
    })
});

// Permute while applying the window so the transform needs no swap pass.
const REVERSED: [usize; FFT_SIZE / 2] = {
    let mut bins = [0; FFT_SIZE / 2];
    let mut i: usize = 0;
    while i < bins.len() {
        bins[i] = i.reverse_bits() >> (usize::BITS - bins.len().ilog2());
        i += 1;
    }
    bins
};

#[cfg(test)]
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    for i in 0..n {
        let j = i.reverse_bits() >> (usize::BITS - n.ilog2());
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    butterflies(re, im);
}

fn butterflies(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    debug_assert!((n == FFT_SIZE || n == FFT_SIZE / 2) && im.len() == n);
    let roots = &*ROOTS;
    let mut len = 2;
    while len <= n {
        let half = len / 2;
        let stride = FFT_SIZE / len;
        for start in (0..n).step_by(len) {
            for k in 0..half {
                let (wr, wi) = roots[k * stride];
                let (a, b) = (start + k, start + k + half);
                let tr = re[b] * wr - im[b] * wi;
                let ti = re[b] * wi + im[b] * wr;
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
            }
        }
        len <<= 1;
    }
}

pub struct Spectrum {
    /// Mono samples of the current window, filled by the caller.
    pub window: Vec<f32>,
    re: Vec<f32>,
    im: Vec<f32>,
    hann: Vec<f32>,
    layout: Option<BandLayout>,
    analysed: Vec<f32>,
    targets: [f32; BANDS],
    /// Bar heights between 0 and 1.
    pub levels: [f32; BANDS],
    pub trace: [f32; FFT_SIZE],
    pub fps: f32,
    frames: u32,
    span: f32,
}

impl Default for Spectrum {
    fn default() -> Self {
        let hann = (0..FFT_SIZE)
            .map(|i| {
                let phase = 2.0 * std::f32::consts::PI * i as f32 / (FFT_SIZE - 1) as f32;
                0.5 - 0.5 * phase.cos()
            })
            .collect();
        Self {
            window: vec![0.0; FFT_SIZE],
            re: vec![0.0; FFT_SIZE / 2],
            im: vec![0.0; FFT_SIZE / 2],
            hann,
            layout: None,
            analysed: Vec::new(),
            targets: [0.; BANDS],
            levels: [0.0; BANDS],
            trace: [0.; FFT_SIZE],
            fps: 0.,
            frames: 0,
            span: 0.,
        }
    }
}

impl Spectrum {
    pub fn clear(&mut self) {
        self.window.fill(0.);
        self.levels.fill(0.);
        self.trace.fill(0.);
        self.frames = 0;
        self.span = 0.;
        self.fps = 0.;
    }
    pub fn record_frame(&mut self, dt: f32) {
        if dt <= 0. {
            return;
        }
        self.frames += 1;
        self.span += dt;
        if self.span >= 1. {
            self.fps = self.frames as f32 / self.span;
            self.frames = 0;
            self.span = 0.;
        }
    }
    pub fn animate_trace(&mut self, dt: f32) {
        let a = 1. - (-dt / 0.008).exp();
        for (shown, sample) in self.trace.iter_mut().zip(&self.window) {
            *shown += a * (sample - *shown);
        }
    }

    // Pack even and odd real samples into one half-size complex transform.
    // Reconstruct conjugate pairs in place. The display never uses Nyquist.
    fn real_fft(&mut self) {
        let n = FFT_SIZE / 2;
        for (i, &bin) in REVERSED.iter().enumerate() {
            self.re[bin] = self.window[2 * i] * self.hann[2 * i];
            self.im[bin] = self.window[2 * i + 1] * self.hann[2 * i + 1];
        }
        butterflies(&mut self.re, &mut self.im);
        self.re[0] += self.im[0];
        self.im[0] = 0.;
        let roots = &*ROOTS;
        for k in 1..=n / 2 {
            let j = n - k;
            let (wr, wi) = roots[k];
            let er = (self.re[k] + self.re[j]) * 0.5;
            let ei = (self.im[k] - self.im[j]) * 0.5;
            let odd_r = (self.im[k] + self.im[j]) * 0.5;
            let odd_i = (self.re[j] - self.re[k]) * 0.5;
            let tr = wr * odd_r - wi * odd_i;
            let ti = wr * odd_i + wi * odd_r;
            self.re[k] = er + tr;
            self.im[k] = ei + ti;
            self.re[j] = er - tr;
            self.im[j] = ti - ei;
        }
    }

    /// Analyses `window` (sampled at `rate`) and moves the bars towards it.
    /// Bars rise at once and fall smoothly over `seconds` since the last call.
    pub fn analyse(&mut self, rate: u32, seconds: f32) {
        let rate_changed = self
            .layout
            .as_ref()
            .is_none_or(|layout| layout.rate != rate);
        if rate_changed {
            self.layout = Some(BandLayout::new(rate));
        }
        // Multiple renders can observe the same audio packet. Reuse only
        // the transform, never the animated levels or their frame timing.
        if rate_changed || self.analysed != self.window {
            self.real_fft();
            self.targets = self.layout.as_ref().unwrap().levels(&self.re, &self.im);
            self.analysed.clone_from(&self.window);
        }
        // Capture packets arrive more slowly than a high-refresh display.
        let attack = 1. - (-seconds / 0.009).exp();
        for (level, target) in self.levels.iter_mut().zip(self.targets) {
            *level = if target >= *level {
                *level + (target - *level) * attack
            } else {
                (*level - FALL_PER_SECOND * seconds).max(target)
            };
        }
    }

    /// Lets the bars fall while nothing is playing.
    pub fn fall(&mut self, seconds: f32) {
        for level in &mut self.levels {
            *level = (*level - FALL_PER_SECOND * seconds).max(0.0);
        }
    }

    pub fn is_silent(&self) -> bool {
        self.levels.iter().all(|level| *level <= 0.0)
    }
}

// Band edges and equalization are fixed until the sample rate changes.
struct BandLayout {
    rate: u32,
    bins: [(usize, usize, f32); BANDS],
}

impl BandLayout {
    fn new(rate: u32) -> Self {
        Self {
            rate,
            bins: {
                let rate = rate.max(1) as f32;
                let bin_hz = rate / FFT_SIZE as f32;
                let high = HIGH_HZ.min(rate * 0.48).max(LOW_HZ * 2.0);
                let ratio = high / LOW_HZ;
                let edge = |band: usize| LOW_HZ * ratio.powf(band as f32 / BANDS as f32);
                let last_bin = FFT_SIZE / 2 - 1;
                std::array::from_fn(|band| {
                    let (low, high) = (edge(band), edge(band + 1));
                    let first = ((low / bin_hz).floor() as usize).clamp(1, last_bin);
                    let end = ((high / bin_hz).ceil() as usize).clamp(first + 1, last_bin + 1);
                    let tilt = TILT_DB_PER_OCTAVE * ((low * high).sqrt() / 1_000.0).log2();
                    (first, end, tilt)
                })
            },
        }
    }

    fn levels(&self, re: &[f32], im: &[f32]) -> [f32; BANDS] {
        self.bins.map(|(first, end, tilt)| {
            let magnitude = (first..end)
                .map(|bin| re[bin] * re[bin] + im[bin] * im[bin])
                .fold(0.0_f32, f32::max)
                .sqrt();
            // A full-scale sine reads 0 dB: Hann halves the amplitude, one side of
            // the spectrum holds the other half.
            let amplitude = magnitude * 4.0 / FFT_SIZE as f32;
            let db = 20.0 * amplitude.max(1e-9).log10() + tilt;
            ((db - FLOOR_DB) / -FLOOR_DB).clamp(0.0, 1.0)
        })
    }
}

/// Peaks kept per track for the waveform seekbar.
pub const WAVEFORM_POINTS: usize = 600;
const WAVEFORM_MAGIC: &[u8] = b"RPWF1\n";

/// Decodes `path` and returns `WAVEFORM_POINTS` peak levels (0–255).
pub fn waveform(path: &Path, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
    if crate::stream::is_stream(path) {
        return Err(crate::stream::NO_END.into());
    }
    if cancel.load(Relaxed) {
        return Err("cancelled".into());
    }
    let mut source = Source::open_with_options(path, OutputOptions::default())?;
    let channels = usize::from(source.info.channels.max(1));
    // 10 ms blocks keep the intermediate list small even for long recordings.
    let block = (source.info.rate as usize / 100).max(1);
    let mut peaks = Vec::new();
    let (mut peak, mut frames) = (0.0_f32, 0);
    let mut scratch = None;
    while let Some(samples) = source.next::<f32>(&mut scratch)? {
        if cancel.load(Relaxed) {
            return Err("cancelled".into());
        }
        for frame in samples.chunks(channels) {
            peak = frame
                .iter()
                .fold(peak, |peak, sample| peak.max(sample.abs()));
            frames += 1;
            if frames == block {
                peaks.push(peak);
                (peak, frames) = (0.0, 0);
            }
        }
    }
    if frames != 0 {
        peaks.push(peak);
    }
    Ok(reduce(&peaks))
}

/// Shrinks or stretches `peaks` to `WAVEFORM_POINTS` bytes.
fn reduce(peaks: &[f32]) -> Vec<u8> {
    if peaks.is_empty() {
        return vec![0; WAVEFORM_POINTS];
    }
    let len = peaks.len();
    (0..WAVEFORM_POINTS)
        .map(|point| {
            let first = (point * len / WAVEFORM_POINTS).min(len - 1);
            let end = ((point + 1) * len / WAVEFORM_POINTS).clamp(first + 1, len);
            let peak = peaks[first..end].iter().fold(0.0_f32, |a, b| a.max(*b));
            (peak.clamp(0.0, 1.0) * 255.0).round() as u8
        })
        .collect()
}

/// Cache file name for `path`: changes whenever the audio file changes.
fn cache_name(path: &Path) -> Option<String> {
    let audio = crate::cue::resolve(path)
        .ok()
        .flatten()
        .map_or_else(|| path.to_path_buf(), |track| track.audio);
    // A file inside an archive changes with the archive.
    let audio = crate::archive::split(&audio)
        .map_or_else(|| audio.clone(), |(archive, _)| archive.to_path_buf());
    let meta = fs::metadata(audio).ok()?;
    let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    // FNV-1a; the file also stores the path, so a collision only costs a rescan.
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    let key = format!(
        "{}|{}|{}",
        path.to_string_lossy(),
        meta.len(),
        modified.as_nanos()
    );
    for byte in key.bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
    }
    Some(format!("{hash:016x}.bin"))
}

fn load_cached(file: &Path, path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    let name = path.to_string_lossy();
    let expected = WAVEFORM_MAGIC.len() + name.len() + 1 + WAVEFORM_POINTS;
    let mut bytes = vec![0; expected];
    let mut input = fs::File::open(file).ok()?;
    if input.metadata().ok()?.len() != expected as u64 {
        return None;
    }
    input.read_exact(&mut bytes).ok()?;
    let rest = bytes.strip_prefix(WAVEFORM_MAGIC)?;
    let rest = rest.strip_prefix(name.as_bytes())?.strip_prefix(b"\n")?;
    (rest.len() == WAVEFORM_POINTS).then(|| rest.to_vec())
}

fn save_cached(file: &Path, path: &Path, peaks: &[u8]) {
    let mut bytes = WAVEFORM_MAGIC.to_vec();
    bytes.extend_from_slice(path.to_string_lossy().as_bytes());
    bytes.push(b'\n');
    bytes.extend_from_slice(peaks);
    // Concurrent requests for the same song must not share a scratch file.
    let _ = crate::library::save_bytes(&bytes, file);
}

struct Job {
    cancel: Arc<AtomicBool>,
    result: mpsc::Receiver<Option<Vec<u8>>>,
}

/// Waveform of the playing track, computed or loaded in the background.
pub struct Waveforms {
    folder: PathBuf,
    track: Option<PathBuf>,
    peaks: Option<Arc<[u8]>>,
    job: Option<Job>,
}

impl Waveforms {
    pub fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            track: None,
            peaks: None,
            job: None,
        }
    }

    /// Peaks for `path` once they are ready. The first call for a track
    /// starts a worker; a track that cannot be decoded simply has none.
    pub fn get(&mut self, path: &Path, ctx: &eframe::egui::Context) -> Option<Arc<[u8]>> {
        if crate::stream::is_stream(path) {
            self.forget();
            return None;
        }
        if self.track.as_deref() != Some(path) {
            self.forget();
            self.track = Some(path.to_path_buf());
            let cancel = Arc::new(AtomicBool::new(false));
            let (tx, result) = mpsc::channel();
            let (folder, path, flag, ctx) = (
                self.folder.clone(),
                path.to_path_buf(),
                Arc::clone(&cancel),
                ctx.clone(),
            );
            let spawned = thread::Builder::new()
                .name("waveform".into())
                .spawn(move || {
                    let file = cache_name(&path).map(|name| folder.join(name));
                    let peaks = file
                        .as_deref()
                        .and_then(|file| load_cached(file, &path))
                        .or_else(|| {
                            let peaks = waveform(&path, &flag).ok()?;
                            if flag.load(Relaxed) {
                                return None;
                            }
                            if let Some(file) = &file {
                                save_cached(file, &path, &peaks);
                            }
                            Some(peaks)
                        });
                    if tx.send(peaks).is_ok() {
                        ctx.request_repaint();
                    }
                });
            if spawned.is_ok() {
                self.job = Some(Job { cancel, result });
            }
        }
        if let Some(job) = &self.job {
            match job.result.try_recv() {
                Ok(peaks) => {
                    self.peaks = peaks.map(Arc::from);
                    self.job = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.job = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        self.peaks.clone()
    }

    /// Stops a running job and drops the current waveform.
    pub fn forget(&mut self) {
        if let Some(job) = self.job.take() {
            job.cancel.store(true, Relaxed);
        }
        self.track = None;
        self.peaks = None;
    }
}

impl Drop for Waveforms {
    fn drop(&mut self) {
        self.forget();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(hz: f32, rate: u32, amplitude: f32) -> Vec<f32> {
        (0..FFT_SIZE)
            .map(|i| amplitude * (2.0 * std::f32::consts::PI * hz * i as f32 / rate as f32).sin())
            .collect()
    }

    #[test]
    fn layout_follows_rate_changes() {
        let mut cached = Spectrum::default();
        for rate in [44100, 44100, 96000, 8000, 384000, 44100] {
            let mut fresh = Spectrum::default();
            cached.clear();
            cached.window = sine(1000., rate, 0.5);
            fresh.window.clone_from(&cached.window);
            cached.analyse(rate, 0.016);
            fresh.analyse(rate, 0.016);
            assert_eq!(cached.levels, fresh.levels);
        }
    }

    #[test]
    fn spectrum_reference_bins_at_multiple_rates() {
        for rate in [44100, 48000, 96000, 192000, 384000] {
            for hz in [125., 1000., 8000.] {
                let samples = sine(hz, rate, 0.5);
                let mut re = samples.clone();
                let mut im = vec![0.; FFT_SIZE];
                fft(&mut re, &mut im);
                let peak = (hz * FFT_SIZE as f32 / rate as f32).round() as usize;
                for k in [0, peak, peak + 1, FFT_SIZE / 2 - 1] {
                    let mut expected = (0., 0.);
                    for (n, &sample) in samples.iter().enumerate() {
                        let phase = -std::f64::consts::TAU * (n * k) as f64 / FFT_SIZE as f64;
                        let (sin, cos) = phase.sin_cos();
                        expected.0 += sample as f64 * cos;
                        expected.1 += sample as f64 * sin;
                    }
                    assert!((re[k] as f64 - expected.0).hypot(im[k] as f64 - expected.1) < 0.001);
                }
            }
        }
    }

    #[test]
    fn malformed_waveform_cache_is_ignored_and_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("peaks.bin");
        let song = Path::new("test.wav");
        fs::File::create(&file)
            .unwrap()
            .set_len(16 * 1024 * 1024)
            .unwrap();
        assert!(load_cached(&file, song).is_none());
        let peaks = vec![42; WAVEFORM_POINTS];
        save_cached(&file, song, &peaks);
        assert_eq!(load_cached(&file, song), Some(peaks));
    }

    #[test]
    fn waveform_worker_is_released_after_disconnect_or_close() {
        let path = Path::new("sample.wav");
        let mut waves = Waveforms::new(PathBuf::new());
        waves.track = Some(path.into());
        let (tx, result) = mpsc::channel();
        drop(tx);
        waves.job = Some(Job {
            cancel: Arc::default(),
            result,
        });
        assert!(waves.get(path, &eframe::egui::Context::default()).is_none());
        assert!(waves.job.is_none());
        let cancel = Arc::new(AtomicBool::new(false));
        let (_tx, result) = mpsc::channel();
        waves.job = Some(Job {
            cancel: cancel.clone(),
            result,
        });
        drop(waves);
        assert!(cancel.load(Relaxed));
    }

    #[test]
    fn repeated_packets_keep_animating_and_rate_changes_invalidate_targets() {
        let mut cached = Spectrum::default();
        let mut reference = Spectrum::default();
        cached.window = sine(1000., 48000, 0.5);
        for rate in [48000, 48000, 44100, 44100, 96000, 96000] {
            reference.window.clone_from(&cached.window);
            reference.analysed.clear();
            reference.analyse(rate, 1. / 320.);
            cached.analyse(rate, 1. / 320.);
            assert_eq!(cached.levels, reference.levels);
        }
        let before = cached.levels;
        cached.analyse(96000, 1. / 320.);
        assert_ne!(before, cached.levels);
    }

    #[test]
    fn compact_fft_matches_every_positive_bin() {
        let mut spectrum = Spectrum::default();
        for (i, s) in spectrum.window.iter_mut().enumerate() {
            *s = ((i * 317 % 157) as f32 - 70.) / 92.;
        }
        let mut re: Vec<_> = spectrum
            .window
            .iter()
            .zip(&spectrum.hann)
            .map(|(x, w)| x * w)
            .collect();
        let mut im = vec![0.; FFT_SIZE];
        fft(&mut re, &mut im);
        spectrum.real_fft();
        for k in 0..FFT_SIZE / 2 {
            assert!((spectrum.re[k] - re[k]).abs() < 0.0002, "real {k}");
            assert!((spectrum.im[k] - im[k]).abs() < 0.0002, "imaginary {k}");
        }
    }
    #[test]
    fn fft_finds_a_pure_tone() {
        let rate = 44_100;
        let hz = 1_000.0;
        let mut re = sine(hz, rate, 1.0);
        let mut im = vec![0.0; FFT_SIZE];
        fft(&mut re, &mut im);
        let loudest = (1..FFT_SIZE / 2)
            .max_by(|a, b| re[*a].hypot(im[*a]).total_cmp(&re[*b].hypot(im[*b])))
            .unwrap();
        let expected = (hz * FFT_SIZE as f32 / rate as f32).round() as usize;
        assert!(loudest.abs_diff(expected) <= 1, "{loudest} vs {expected}");
    }

    #[test]
    fn spectrum_interpolates_between_audio_packets_at_240_hz() {
        let mut s = Spectrum::default();
        for _ in 0..250 {
            s.record_frame(1. / 240.);
        }
        assert!((s.fps - 240.).abs() < 1.);
        s.window.fill(1.);
        s.animate_trace(1. / 240.);
        let first = s.trace[0];
        s.animate_trace(1. / 240.);
        assert!(first > 0. && first < s.trace[0] && s.trace[0] < 1.);
        s.clear();
        assert_eq!(s.fps, 0.);
    }
    #[test]
    fn spectrum_lights_the_band_of_the_tone_and_falls_in_silence() {
        let rate = 48_000;
        let mut spectrum = Spectrum {
            window: sine(1_000.0, rate, 0.5),
            ..Default::default()
        };
        spectrum.analyse(rate, 0.03);
        let loudest = (0..BANDS)
            .max_by(|a, b| spectrum.levels[*a].total_cmp(&spectrum.levels[*b]))
            .unwrap();
        let centre = |band: usize| {
            let ratio = HIGH_HZ / LOW_HZ;
            LOW_HZ * ratio.powf((band as f32 + 0.5) / BANDS as f32)
        };
        assert!((centre(loudest) / 1_000.0).log2().abs() < 0.4);
        // A −6 dBFS tone sits near the top of the 66 dB range.
        assert!(spectrum.levels[loudest] > 0.8);
        assert!(spectrum.levels[0] < 0.3);

        spectrum.window = vec![0.0; FFT_SIZE];
        spectrum.analyse(rate, 0.1);
        assert!(spectrum.levels[loudest] < 1.0 && spectrum.levels[loudest] > 0.5);
        spectrum.fall(2.0);
        assert!(spectrum.is_silent());
    }

    #[test]
    fn reduce_keeps_the_loudest_peak_of_each_point() {
        let mut peaks = vec![0.1; WAVEFORM_POINTS * 3];
        peaks[4] = 1.0;
        let reduced = reduce(&peaks);
        assert_eq!(reduced.len(), WAVEFORM_POINTS);
        assert_eq!(reduced[1], 255);
        assert_eq!(reduced[0], 26);
        // Short tracks are stretched instead of leaving gaps.
        assert_eq!(reduce(&[0.5, 1.0]).len(), WAVEFORM_POINTS);
        assert!(reduce(&[]).iter().all(|peak| *peak == 0));
    }

    #[test]
    fn waveform_is_computed_once_and_then_read_from_the_cache() {
        let dir = tempfile::tempdir().unwrap();
        let track = dir.path().join("tone.wav");
        // 16-bit stereo at 8 kHz: a silent first second, a loud second one.
        let mut data = Vec::new();
        for i in 0..16_000 {
            let value: i16 = if i < 8_000 { 0 } else { i16::MAX / 2 };
            data.extend_from_slice(&value.to_le_bytes());
            data.extend_from_slice(&(-value).to_le_bytes());
        }
        let mut wav = b"RIFF".to_vec();
        wav.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        for field in [16_u32, 0x0002_0001, 8_000, 32_000, 0x0010_0004] {
            wav.extend_from_slice(&field.to_le_bytes());
        }
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&(data.len() as u32).to_le_bytes());
        wav.extend_from_slice(&data);
        fs::write(&track, wav).unwrap();

        let peaks = waveform(&track, &AtomicBool::new(false)).unwrap();
        assert_eq!(peaks.len(), WAVEFORM_POINTS);
        assert_eq!(peaks[10], 0);
        assert!((126..=129).contains(&peaks[WAVEFORM_POINTS - 10]));

        let file = dir.path().join("cache").join(cache_name(&track).unwrap());
        save_cached(&file, &track, &peaks);
        assert_eq!(load_cached(&file, &track), Some(peaks));
        // Another path with the same name never reads this entry.
        assert_eq!(load_cached(&file, &dir.path().join("other.wav")), None);
        assert!(waveform(&track, &AtomicBool::new(true)).is_err());
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Mode {
    #[default]
    Bars,
    Line,
    Oscilloscope,
    Mirror,
    Dots,
}
