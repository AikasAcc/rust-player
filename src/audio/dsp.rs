use super::clap::{self, Host, Slot};
use super::{OutputOptions, decoder::Source};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const MAX_TAPS: usize = 16_384;
const MAX_BANDS: usize = 24;

/// One effect of the chain. The resampler is not one of them: it always
/// runs first, before the chain, when the output rate differs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Stage {
    Leveler,
    Channels,
    Eq,
    Fir,
    Crossfeed,
    Plugins,
    Limiter,
}

impl Stage {
    /// The order a new chain starts in. Equalizer, FIR and crossfeed keep
    /// the order they always had.
    pub const ALL: [Self; 7] = [
        Self::Leveler,
        Self::Channels,
        Self::Eq,
        Self::Fir,
        Self::Crossfeed,
        Self::Plugins,
        Self::Limiter,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Leveler => "Volume leveler",
            Self::Channels => "Mono / channel swap",
            Self::Eq => "Parametric EQ",
            Self::Fir => "FIR convolution",
            Self::Crossfeed => "Stereo crossfeed",
            Self::Plugins => "CLAP plugins",
            Self::Limiter => "Limiter",
        }
    }
}

/// How the channels are combined before the later stages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChannelMode {
    #[default]
    Off,
    Mono,
    Swap,
}

impl ChannelMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Mono => "Mono",
            Self::Swap => "Swap left and right",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub eq: bool,
    pub bands: Vec<Band>,
    pub preamp: f32,
    pub fir: bool,
    pub impulse: Option<PathBuf>,
    pub crossfeed: bool,
    /// The order the effects run in. Stages it lacks run last.
    pub order: Vec<Stage>,
    pub channels: ChannelMode,
    pub leveler: bool,
    /// The level the leveler aims for, as RMS in dBFS.
    pub leveler_target: f32,
    pub limiter: bool,
    /// The highest peak the limiter lets through, in dBFS.
    pub limiter_ceiling: f32,
    /// CLAP plugins, run one after another where the chain places them.
    pub plugins: Vec<Slot>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            eq: false,
            bands: Vec::new(),
            preamp: 0.0,
            fir: false,
            impulse: None,
            crossfeed: false,
            order: Stage::ALL.to_vec(),
            channels: ChannelMode::Off,
            leveler: false,
            leveler_target: -20.0,
            limiter: false,
            limiter_ceiling: -1.0,
            plugins: Vec::new(),
        }
    }
}

/// A named set of DSP settings, kept in the library.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    pub settings: Settings,
}

impl Settings {
    pub fn active(&self) -> bool {
        (self.eq && (!self.bands.is_empty() || self.preamp != 0.0))
            || (self.fir && self.impulse.is_some())
            || self.crossfeed
            || self.channels != ChannelMode::Off
            || self.leveler
            || self.limiter
            || self.plugins.iter().any(|slot| slot.enabled)
    }

    /// Every stage once, in the saved order; stages the saved order lacks
    /// follow in the default order.
    pub fn chain(&self) -> Vec<Stage> {
        let mut chain: Vec<Stage> = Vec::with_capacity(Stage::ALL.len());
        for stage in self.order.iter().chain(&Stage::ALL) {
            if !chain.contains(stage) {
                chain.push(*stage);
            }
        }
        chain
    }

    pub fn import_eq(&mut self, file: &Path) -> Result<(), String> {
        use std::io::Read;
        let mut text = String::new();
        std::fs::File::open(file)
            .and_then(|f| f.take(65_537).read_to_string(&mut text))
            .map_err(|error| error.to_string())?;
        if text.len() > 65_536 {
            return Err("The EQ profile is larger than 64 KiB.".into());
        }
        let (preamp, bands) = parse_eq(&text)?;
        self.preamp = preamp;
        self.bands = bands;
        self.eq = true;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Band {
    kind: Filter,
    hz: f32,
    db: f32,
    q: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
enum Filter {
    Peak,
    LowShelf,
    HighShelf,
}

fn parse_eq(text: &str) -> Result<(f32, Vec<Band>), String> {
    let mut preamp = 0.0;
    let mut bands = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim().trim_start_matches('\u{feff}');
        let error = || format!("Invalid AutoEQ filter or value on line {}.", index + 1);
        if let Some(value) = line.strip_prefix("Preamp:") {
            preamp = value
                .split_whitespace()
                .next()
                .and_then(|value| value.parse::<f32>().ok())
                .filter(|value| (-40.0..=20.0).contains(value))
                .ok_or_else(error)?;
        } else if line.starts_with("Filter") {
            let (_, values) = line.split_once(':').ok_or_else(error)?;
            let words: Vec<_> = values.split_whitespace().collect();
            if words.first() == Some(&"OFF") {
                continue;
            }
            let kind = match words.get(1).copied() {
                Some("PK") => Filter::Peak,
                Some("LS" | "LSC") => Filter::LowShelf,
                Some("HS" | "HSC") => Filter::HighShelf,
                _ => return Err(error()),
            };
            let value = |key, range: std::ops::RangeInclusive<f32>| {
                words
                    .windows(2)
                    .find(|pair| pair[0] == key)
                    .and_then(|pair| pair[1].parse::<f32>().ok())
                    .filter(|value| range.contains(value))
                    .ok_or_else(error)
            };
            if words.first() != Some(&"ON") || bands.len() == MAX_BANDS {
                return Err(error());
            }
            bands.push(Band {
                kind,
                hz: value("Fc", 10.0..=40_000.0)?,
                db: value("Gain", -40.0..=20.0)?,
                q: value("Q", 0.05..=25.0)?,
            });
        }
    }
    if bands.is_empty() && preamp == 0.0 {
        return Err("No enabled AutoEQ filters were found.".into());
    }
    Ok((preamp, bands))
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Active {
    pub eq: bool,
    pub fir: bool,
    pub crossfeed: bool,
    pub channels: bool,
    pub leveler: bool,
    pub limiter: bool,
    pub plugins: bool,
}

impl Active {
    pub fn get(self, stage: Stage) -> bool {
        match stage {
            Stage::Leveler => self.leveler,
            Stage::Channels => self.channels,
            Stage::Eq => self.eq,
            Stage::Fir => self.fir,
            Stage::Crossfeed => self.crossfeed,
            Stage::Limiter => self.limiter,
            Stage::Plugins => self.plugins,
        }
    }

    fn any(self) -> bool {
        Stage::ALL.into_iter().any(|stage| self.get(stage))
    }
}

/// Slowly brings the level towards a target, between -12 and +12 dB. It
/// follows the RMS over a few seconds and leaves silence alone, so quiet
/// passages are not pumped up.
struct Leveler {
    target: f32,
    power: f32,
    gain: f32,
    follow: f32,
    glide: f32,
}

impl Leveler {
    const GATE: f32 = 1e-6; // -60 dBFS RMS

    fn new(target_db: f32, rate: u32) -> Self {
        let target = 10_f32.powf(target_db.clamp(-30.0, -10.0) / 10.0);
        let coefficient = |seconds: f32| 1.0 - (-1.0 / (seconds * rate as f32)).exp();
        Self {
            target,
            power: target,
            gain: 1.0,
            follow: coefficient(3.0),
            glide: coefficient(1.0),
        }
    }

    fn process(&mut self, frame: &mut [f32]) {
        let power = frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32;
        if power > Self::GATE {
            self.power += (power - self.power) * self.follow;
        }
        let wanted = (self.target / self.power.max(Self::GATE))
            .sqrt()
            .clamp(0.25, 4.0);
        self.gain += (wanted - self.gain) * self.glide;
        for sample in frame {
            *sample *= self.gain;
        }
    }
}

/// A brickwall limiter: the gain drops at once to keep every peak under
/// the ceiling and recovers over about 50 ms.
struct Limiter {
    ceiling: f32,
    gain: f32,
    release: f32,
}

impl Limiter {
    fn new(ceiling_db: f32, rate: u32) -> Self {
        Self {
            ceiling: 10_f32.powf(ceiling_db.clamp(-12.0, 0.0) / 20.0),
            gain: 1.0,
            release: 1.0 - (-1.0 / (0.05 * rate as f32)).exp(),
        }
    }

    fn process(&mut self, frame: &mut [f32]) {
        let peak = frame.iter().fold(0.0_f32, |peak, s| peak.max(s.abs()));
        self.gain += (1.0 - self.gain) * self.release;
        if peak * self.gain > self.ceiling {
            self.gain = self.ceiling / peak;
        }
        for sample in frame {
            *sample *= self.gain;
        }
    }
}

fn mix_channels(mode: ChannelMode, frame: &mut [f32]) {
    match mode {
        ChannelMode::Off => {}
        ChannelMode::Mono => {
            let mean = frame.iter().sum::<f32>() / frame.len() as f32;
            frame.fill(mean);
        }
        ChannelMode::Swap => {
            if frame.len() >= 2 {
                frame.swap(0, 1);
            }
        }
    }
}

struct Biquad {
    coeff: [f32; 5],
    memory: Vec<[f32; 2]>,
}

impl Biquad {
    fn new(band: Band, rate: u32, channels: usize) -> Option<Self> {
        if !(10.0..(rate as f32 * 0.49)).contains(&band.hz)
            || !(-40.0..=20.0).contains(&band.db)
            || !(0.05..=25.0).contains(&band.q)
        {
            return None;
        }
        let (sin, cos) = (std::f64::consts::TAU * f64::from(band.hz) / f64::from(rate)).sin_cos();
        let a = 10_f64.powf(f64::from(band.db) / 40.0);
        let alpha = sin / (2.0 * f64::from(band.q));
        let beta = 2.0 * a.sqrt() * alpha;
        let (p, m) = (a + 1.0, a - 1.0);
        let [b0, b1, b2, a0, a1, a2] = match band.kind {
            Filter::Peak => [
                1.0 + alpha * a,
                -2.0 * cos,
                1.0 - alpha * a,
                1.0 + alpha / a,
                -2.0 * cos,
                1.0 - alpha / a,
            ],
            Filter::LowShelf => [
                a * (p - m * cos + beta),
                2.0 * a * (m - p * cos),
                a * (p - m * cos - beta),
                p + m * cos + beta,
                -2.0 * (m + p * cos),
                p + m * cos - beta,
            ],
            Filter::HighShelf => [
                a * (p + m * cos + beta),
                -2.0 * a * (m + p * cos),
                a * (p + m * cos - beta),
                p - m * cos + beta,
                2.0 * (m - p * cos),
                p - m * cos - beta,
            ],
        };
        Some(Self {
            coeff: [b0, b1, b2, a1, a2].map(|x| (x / a0) as f32),
            memory: vec![[0.0; 2]; channels],
        })
    }

    fn process(&mut self, channel: usize, x: f32) -> f32 {
        let [b0, b1, b2, a1, a2] = self.coeff;
        let memory = &mut self.memory[channel];
        let y = b0 * x + memory[0];
        *memory = [b1 * x - a1 * y + memory[1], b2 * x - a2 * y];
        y
    }
}

struct Fir {
    taps: Vec<Vec<f32>>,
    histories: Vec<Vec<f32>>,
    cursor: usize,
}

impl Fir {
    fn load(path: &Path, rate: u32, channels: usize) -> Result<Self, String> {
        if channels > 2
            || !path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("wav"))
        {
            return Err("FIR requires a WAV impulse and mono or stereo output.".into());
        }
        let mut source = Source::open_with_options(path, OutputOptions::default())?;
        let input_channels = usize::from(source.info.channels);
        if input_channels > 2 || (input_channels == 2 && channels == 1) {
            return Err("Choose a mono impulse for mono output, or a mono or stereo impulse for stereo output.".into());
        }
        let mut response = vec![Vec::<f32>::new(); input_channels];
        let mut buffer = None;
        while let Some(packet) = source.next::<f32>(&mut buffer)? {
            if response[0].len() + packet.len() / input_channels > MAX_TAPS {
                return Err(format!(
                    "FIR impulses are limited to {MAX_TAPS} samples per channel."
                ));
            }
            for frame in packet.chunks_exact(input_channels) {
                for (response, sample) in response.iter_mut().zip(frame) {
                    response.push(if sample.is_finite() { *sample } else { 0.0 });
                }
            }
        }
        let ratio = f64::from(source.info.rate) / f64::from(rate);
        if source.info.rate != rate {
            let input: Vec<_> = (0..response[0].len())
                .flat_map(|frame| response.iter().map(move |channel| channel[frame]))
                .collect();
            let mut resampler = super::convert::Converter::new(
                &source.info,
                rate,
                source.info.channels,
                super::ResamplerQuality::High,
            )?;
            let mut output = Vec::new();
            resampler.push(&input, &mut output)?;
            resampler.finish(&mut output)?;
            for channel in &mut response {
                channel.clear();
            }
            for frame in output.chunks_exact(input_channels) {
                for (channel, sample) in response.iter_mut().zip(frame) {
                    channel.push(*sample * ratio as f32);
                }
            }
        }
        // The resampler decides the final tap count. Deriving the history size
        // from the pre-resample estimate can round one sample short and panic
        // on the first process() call.
        let length = response[0].len();
        if !(1..=MAX_TAPS).contains(&length) {
            return Err(format!(
                "The FIR impulse must fit {MAX_TAPS} samples at the output rate."
            ));
        }
        Ok(Self {
            taps: response,
            histories: vec![vec![0.0; length * 2]; channels],
            cursor: 0,
        })
    }

    fn process(&mut self, frame: &mut [f32]) {
        let length = self.taps[0].len();
        self.cursor = (self.cursor + length - 1) % length;
        for (channel, output) in frame.iter_mut().enumerate() {
            let history = &mut self.histories[channel];
            history[self.cursor] = *output;
            history[self.cursor + length] = *output;
            *output = history[self.cursor..self.cursor + length]
                .iter()
                .zip(&self.taps[channel % self.taps.len()])
                .map(|(sample, tap)| sample * tap)
                .sum();
        }
    }
}

pub(super) struct Processor {
    pub active: Active,
    chain: Vec<Stage>,
    channels: usize,
    preamp: f32,
    eq: Vec<Biquad>,
    fir: Option<Fir>,
    crossfeed: [f32; 2],
    low_pass: f32,
    mode: ChannelMode,
    leveler: Leveler,
    limiter: Limiter,
    plugins: Vec<Arc<Host>>,
    rate: u32,
}

impl Processor {
    pub fn new(settings: &Settings, rate: u32, channels: usize) -> (Self, Option<String>) {
        let preamp = if settings.eq && (-40.0..=20.0).contains(&settings.preamp) {
            10_f32.powf(settings.preamp / 20.0)
        } else {
            1.0
        };
        let eq: Vec<_> = settings
            .bands
            .iter()
            .take(MAX_BANDS)
            .copied()
            .filter(|_| settings.eq)
            .filter_map(|band| Biquad::new(band, rate, channels))
            .collect();
        let (fir, warning) = match settings.impulse.as_deref().filter(|_| settings.fir) {
            Some(path) => match Fir::load(path, rate, channels) {
                Ok(fir) => (Some(fir), None),
                Err(error) => (None, Some(error)),
            },
            None => (None, None),
        };
        let mode = match settings.channels {
            ChannelMode::Swap if channels != 2 => ChannelMode::Off,
            ChannelMode::Mono if channels < 2 => ChannelMode::Off,
            mode => mode,
        };
        // Loads the plugins, or only clears their past audio when they already
        // run in this format. One that fails is skipped; the settings show why.
        let plugins: Vec<_> = clap::rack()
            .enabled(&settings.plugins)
            .into_iter()
            .filter(|host| host.prepare(rate, channels))
            .collect();
        let active = Active {
            eq: !eq.is_empty() || preamp != 1.0,
            fir: fir.is_some(),
            crossfeed: settings.crossfeed && channels == 2,
            channels: mode != ChannelMode::Off,
            leveler: settings.leveler,
            limiter: settings.limiter,
            plugins: !plugins.is_empty(),
        };
        let chain = settings
            .chain()
            .into_iter()
            .filter(|stage| active.get(*stage))
            .collect();
        (
            Self {
                active,
                chain,
                channels,
                preamp,
                eq,
                fir,
                crossfeed: [0.0; 2],
                low_pass: 1.0 - (-std::f32::consts::TAU * 700.0 / rate as f32).exp(),
                mode,
                leveler: Leveler::new(settings.leveler_target, rate),
                limiter: Limiter::new(settings.limiter_ceiling, rate),
                plugins,
                rate,
            },
            warning,
        )
    }

    pub fn process(&mut self, samples: &mut [f32]) {
        if !self.active.any() {
            return;
        }
        // Plugins take whole blocks; the stages around them go frame by frame.
        let chain = std::mem::take(&mut self.chain);
        let mut parts = chain.split(|stage| *stage == Stage::Plugins);
        if let Some(before) = parts.next() {
            self.run_frames(before, samples);
        }
        if let Some(after) = parts.next() {
            for plugin in &self.plugins {
                plugin.process(samples, self.rate, self.channels);
            }
            self.run_frames(after, samples);
        }
        self.chain = chain;
    }

    fn run_frames(&mut self, stages: &[Stage], samples: &mut [f32]) {
        if stages.is_empty() {
            return;
        }
        for frame in samples.chunks_exact_mut(self.channels) {
            for &stage in stages {
                match stage {
                    Stage::Eq => {
                        for (channel, sample) in frame.iter_mut().enumerate() {
                            let mut value = *sample * self.preamp;
                            for filter in &mut self.eq {
                                value = filter.process(channel, value);
                            }
                            *sample = value;
                        }
                    }
                    Stage::Fir => {
                        if let Some(fir) = &mut self.fir {
                            fir.process(frame);
                        }
                    }
                    Stage::Crossfeed => {
                        for (low, sample) in self.crossfeed.iter_mut().zip(frame.iter()) {
                            *low += (*sample - *low) * self.low_pass;
                        }
                        frame[0] = (frame[0] + 0.16 * self.crossfeed[1]) / 1.16;
                        frame[1] = (frame[1] + 0.16 * self.crossfeed[0]) / 1.16;
                    }
                    Stage::Channels => mix_channels(self.mode, frame),
                    Stage::Leveler => self.leveler.process(frame),
                    Stage::Limiter => self.limiter.process(frame),
                    Stage::Plugins => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Write};

    fn write_impulse(path: &Path, rate: u32, frames: usize) {
        let bytes = (frames * 2) as u32;
        let mut wav = fs::File::create(path).unwrap();
        wav.write_all(b"RIFF").unwrap();
        wav.write_all(&(bytes + 36).to_le_bytes()).unwrap();
        wav.write_all(b"WAVEfmt \x10\x00\x00\x00\x01\x00\x01\x00")
            .unwrap();
        wav.write_all(&rate.to_le_bytes()).unwrap();
        wav.write_all(&(rate * 2).to_le_bytes()).unwrap();
        wav.write_all(b"\x02\x00\x10\x00data").unwrap();
        wav.write_all(&bytes.to_le_bytes()).unwrap();
        for index in 0..frames {
            let sample = if index % 2 == 0 { i16::MAX } else { i16::MIN };
            wav.write_all(&sample.to_le_bytes()).unwrap();
        }
    }

    #[test]
    fn a_resampled_impulse_sizes_its_history_after_the_resampler() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("impulse.wav");
        // 400 frames at 48 kHz become 368 at 44.1 kHz, while the old estimate
        // rounded this to 367 and indexed one sample past the history.
        write_impulse(&path, 48_000, 400);

        let mut fir = Fir::load(&path, 44_100, 1).expect("impulse loads");
        assert_eq!(fir.histories[0].len(), fir.taps[0].len() * 2);
        let mut frame = [0.5];
        fir.process(&mut frame);
        assert!(frame[0].is_finite());
    }

    #[test]
    fn old_chains_gain_the_new_stages_in_place() {
        let old: Settings = serde_json::from_str(r#"{"crossfeed":true}"#).unwrap();
        assert_eq!(old.chain(), Stage::ALL);
        assert!(old.active());
        let moved = Settings {
            order: vec![Stage::Crossfeed, Stage::Eq, Stage::Eq],
            ..Settings::default()
        };
        assert_eq!(
            moved.chain(),
            [
                Stage::Crossfeed,
                Stage::Eq,
                Stage::Leveler,
                Stage::Channels,
                Stage::Fir,
                Stage::Plugins,
                Stage::Limiter
            ]
        );
        assert!(!Settings::default().active());
        let disabled = Settings {
            plugins: vec![clap::Slot::default()],
            ..Settings::default()
        };
        assert!(!disabled.active());
    }

    #[test]
    fn effects_run_in_the_chosen_order() {
        let frames = |settings: &Settings, input: &[f32]| {
            let (mut processor, warning) = Processor::new(settings, 48_000, 2);
            assert!(warning.is_none());
            let mut samples = input.to_vec();
            processor.process(&mut samples);
            samples
        };
        let swap = Settings {
            channels: ChannelMode::Swap,
            ..Settings::default()
        };
        assert_eq!(frames(&swap, &[0.25, -0.5]), [-0.5, 0.25]);
        let mono = Settings {
            channels: ChannelMode::Mono,
            ..Settings::default()
        };
        assert_eq!(frames(&mono, &[0.25, -0.75]), [-0.25, -0.25]);
        // The limiter keeps every peak under its ceiling at once.
        let limit = Settings {
            limiter: true,
            limiter_ceiling: -6.0,
            ..Settings::default()
        };
        let loud: Vec<f32> = (0..4_800)
            .flat_map(|i| [(i as f32 * 0.1).sin(); 2])
            .collect();
        let ceiling = 10_f32.powf(-6.0 / 20.0) + 1e-6;
        assert!(frames(&limit, &loud).iter().all(|s| s.abs() <= ceiling));
        // A gain stage before the limiter is caught by it; after it, not.
        let eq = |order| Settings {
            eq: true,
            preamp: 6.0,
            order,
            ..limit.clone()
        };
        let before = frames(&eq(vec![Stage::Eq, Stage::Limiter]), &loud);
        let after = frames(&eq(vec![Stage::Limiter, Stage::Eq]), &loud);
        assert!(before.iter().all(|s| s.abs() <= ceiling));
        assert!(after.iter().any(|s| s.abs() > ceiling));
    }

    #[test]
    fn the_leveler_moves_towards_its_target_and_ignores_silence() {
        let settings = Settings {
            leveler: true,
            leveler_target: -20.0,
            ..Settings::default()
        };
        let (mut processor, _) = Processor::new(&settings, 1_000, 1);
        // A quiet tone at about -40 dBFS RMS is raised by the full 12 dB.
        let mut quiet: Vec<f32> = (0..20_000).map(|i| 0.014 * (i as f32).sin()).collect();
        processor.process(&mut quiet);
        assert!((processor.leveler.gain - 4.0).abs() < 0.05);
        let mut silence = vec![0.0; 5_000];
        processor.process(&mut silence);
        assert!((processor.leveler.gain - 4.0).abs() < 0.05);
        assert!(silence.iter().all(|s| *s == 0.0));
    }

    #[test]
    fn reads_autoeq_and_applies_an_impulse_across_packet_boundaries() {
        let text = "Preamp: -6 dB\nFilter 1: ON PK Fc 1000 Hz Gain 3 dB Q 1.0\nFilter 2: OFF PK Fc 400 Hz Gain 4 dB Q 1.2";
        let (preamp, bands) = parse_eq(text).unwrap();
        assert_eq!(preamp, -6.0);
        assert_eq!(bands.len(), 1);
        assert!(parse_eq("Filter 1: ON PK Fc 1000 Hz Gain 4 dB Q NaN").is_err());
        let mut fir = Fir {
            taps: vec![vec![0.5, 0.25]],
            histories: vec![vec![0.0; 4]],
            cursor: 0,
        };
        let mut impulse = [1.0];
        let mut next = [0.0];
        fir.process(&mut impulse);
        fir.process(&mut next);
        assert_eq!(impulse, [0.5]);
        assert_eq!(next, [0.25]);
    }
}
