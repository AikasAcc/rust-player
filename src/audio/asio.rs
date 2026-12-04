//! ASIO output through cpal's ASIO host. Only built with the `asio` feature,
//! which needs Steinberg's ASIO SDK at build time; see the README.

use cpal::{
    BufferSize, Device, ErrorKind, FromSample, I24, SampleFormat, SizedSample, Stream,
    StreamConfig, SupportedBufferSize,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use rtrb::Consumer;
use std::{
    sync::{Arc, Mutex, MutexGuard, atomic::Ordering::*},
    thread,
    time::{Duration, Instant},
};

use super::{
    AsioDriver, AsioSettings, Backend, OutputFormat, OutputMode, OutputOptions, RenderState,
    decoder::{SampleKind, SourceFormat},
    pcm::{self, Encoding, normalized, random},
    shared::label,
};

/// ASIO loads one driver at a time. Listing the drivers and opening one each
/// load drivers in turn, so they take this lock and never run together.
static LOADING: Mutex<()> = Mutex::new(());

fn loading() -> MutexGuard<'static, ()> {
    LOADING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn host() -> Result<cpal::Host, String> {
    cpal::host_from_id(cpal::HostId::Asio).map_err(|error| error.to_string())
}

/// The sample rates a driver accepts, lowest first.
fn rates(device: &Device) -> Vec<u32> {
    let mut rates: Vec<u32> = device
        .supported_output_configs()
        .map(|configs| configs.map(|config| config.min_sample_rate()).collect())
        .unwrap_or_default();
    rates.sort_unstable();
    rates.dedup();
    rates
}

/// The installed ASIO drivers with outputs. Each one is loaded briefly to
/// read its channels and rates, so this runs off the UI thread. While a
/// stream holds one driver, ASIO cannot load another, and the list stops
/// there.
pub fn drivers() -> Result<Vec<AsioDriver>, String> {
    let _loading = loading();
    let devices = host()?
        .output_devices()
        .map_err(|error| error.to_string())?;
    Ok(devices
        .filter_map(|device| {
            let config = device.default_output_config().ok()?;
            let buffer = match config.buffer_size() {
                SupportedBufferSize::Range { min, max } => Some((*min, *max)),
                SupportedBufferSize::Unknown => None,
            };
            Some(AsioDriver {
                name: label(&device),
                channels: config.channels(),
                rates: rates(&device),
                buffer,
                sample: config.sample_format().to_string(),
            })
        })
        .collect())
}

/// The exact encoding cpal uses for a driver's sample format.
fn encoding(sample: SampleFormat) -> Option<Encoding> {
    match sample {
        SampleFormat::I16 => Some(pcm::PCM16),
        SampleFormat::I24 => Some(pcm::PCM24),
        SampleFormat::I32 => Some(pcm::PCM32),
        SampleFormat::F32 => Some(Encoding::Float32),
        _ => None,
    }
}

/// What the output opens for a source: the rate, the channels and whether
/// the samples pass unchanged.
#[derive(Debug, PartialEq, Eq)]
struct Plan {
    rate: u32,
    channels: u16,
    direct: Option<SampleKind>,
}

fn plan(
    source: &SourceFormat,
    settings: &AsioSettings,
    options: OutputOptions,
    driver: (&[u32], u32, u16, SampleFormat),
) -> Result<Plan, String> {
    let (rates, current, max_channels, sample) = driver;
    let channels = settings
        .channels
        .unwrap_or(source.channels)
        .clamp(1, max_channels.max(1));
    let rate = if rates.contains(&source.rate) {
        source.rate
    } else if rates.contains(&current) {
        current
    } else {
        rates.last().copied().unwrap_or(current)
    };
    let same = rate == source.rate && channels == source.channels;
    if !same && !options.convert_exclusive {
        return Err(format!(
            "The ASIO driver cannot open {} Hz with {} channels. Allow format conversion to play it.",
            source.rate, source.channels
        ));
    }
    let untouched =
        !options.software_gain && !options.replay_gain.enabled() && !options.effects_requested;
    let exact = encoding(sample)
        .is_some_and(|encoding| pcm::exact_encodings(source.kind).contains(&encoding));
    Ok(Plan {
        rate,
        channels,
        direct: (same && untouched && exact).then_some(source.kind),
    })
}

pub struct Asio {
    /// Held until the stream runs, so no listing loads another driver
    /// between finding this one and starting it.
    _loading: MutexGuard<'static, ()>,
    device: Device,
    config: StreamConfig,
    sample: SampleFormat,
    output: OutputFormat,
}

impl Asio {
    pub fn open(
        settings: &AsioSettings,
        source: &SourceFormat,
        options: OutputOptions,
    ) -> Result<Self, String> {
        let host = host()?;
        // The previous track can still hold its driver for a moment.
        let deadline = Instant::now() + Duration::from_secs(2);
        let (device, loading) = loop {
            let loading = loading();
            let found = host
                .output_devices()
                .map_err(|error| error.to_string())?
                .find(|device| {
                    settings
                        .driver
                        .as_deref()
                        .is_none_or(|name| label(device) == name)
                });
            match found {
                Some(device) => break (device, loading),
                None if Instant::now() < deadline => {
                    drop(loading);
                    thread::sleep(Duration::from_millis(40));
                }
                None => {
                    return Err(match &settings.driver {
                        Some(name) => format!("The ASIO driver \"{name}\" is not available"),
                        None => "No ASIO driver could be opened".into(),
                    });
                }
            }
        };
        let default = device
            .default_output_config()
            .map_err(|error| error.to_string())?;
        let sample = default.sample_format();
        let plan = plan(
            source,
            settings,
            options,
            (
                &rates(&device),
                default.sample_rate(),
                default.channels(),
                sample,
            ),
        )?;
        let buffer_size = match (settings.buffer, default.buffer_size()) {
            (Some(frames), SupportedBufferSize::Range { min, max }) => {
                BufferSize::Fixed(frames.clamp(*min, *max))
            }
            (Some(frames), SupportedBufferSize::Unknown) => BufferSize::Fixed(frames),
            (None, _) => BufferSize::Default,
        };
        let name = label(&device);
        let output = OutputFormat {
            id: name.clone(),
            device: name,
            rate: plan.rate,
            channels: plan.channels,
            sample: encoding(sample).map_or_else(|| sample.to_string(), |e| e.label().into()),
            buffer_frames: None,
            dither: plan.direct.is_none()
                && !matches!(sample, SampleFormat::F32 | SampleFormat::F64),
            mode: OutputMode::Asio,
            direct: plan.direct,
            software_gain: options.software_gain,
            transition_fades: false,
            effects: Default::default(),
        };
        Ok(Self {
            _loading: loading,
            device,
            config: StreamConfig {
                channels: plan.channels,
                sample_rate: plan.rate,
                buffer_size,
            },
            sample,
            output,
        })
    }

    fn stream<T: Word>(&self, mut render: Renderer) -> Result<Stream, String> {
        let state = Arc::clone(&render.state);
        self.device
            .build_output_stream(
                self.config,
                move |buffer: &mut [T], _| render.fill(buffer),
                move |error| match error.kind() {
                    ErrorKind::Xrun => {
                        state.underruns.fetch_add(1, Relaxed);
                    }
                    ErrorKind::RealtimeDenied => state.priority_denied.store(true, Relaxed),
                    _ => state.output_lost.store(true, Relaxed),
                },
                None,
            )
            .map_err(|error| error.to_string())
    }
}

impl Backend for Asio {
    type Stream = Stream;

    fn format(&self) -> &OutputFormat {
        &self.output
    }

    fn start(
        self,
        consumer: Consumer<u32>,
        state: Arc<RenderState>,
    ) -> Result<(Stream, Option<u32>), String> {
        let dither = self
            .output
            .dither
            .then(|| 2_f64.powi(1 - self.sample.bits_per_sample() as i32));
        let running = Arc::clone(&state);
        let renderer = Renderer {
            consumer,
            state,
            channels: usize::from(self.config.channels),
            direct: self.output.direct,
            software_gain: self.output.software_gain,
            dither,
            rng: 0x2545f491,
        };
        let stream = match self.sample {
            SampleFormat::F32 => self.stream::<f32>(renderer),
            SampleFormat::F64 => self.stream::<f64>(renderer),
            SampleFormat::I16 => self.stream::<i16>(renderer),
            SampleFormat::I24 => self.stream::<I24>(renderer),
            SampleFormat::I32 => self.stream::<i32>(renderer),
            other => Err(format!("Unsupported ASIO sample format: {other}")),
        }?;
        let frames = stream.buffer_size().ok();
        stream.play().map_err(|error| error.to_string())?;
        running.running.store(true, Release);
        Ok((stream, frames))
    }
}

/// A driver sample that a canonical sample can be written to unchanged.
trait Word: SizedSample + FromSample<f64> + Send + 'static {
    /// `canonical` is left-aligned integer PCM or the bits of an f32, as the
    /// decoder hands them over for direct output.
    fn exact(canonical: u32) -> Self;
}

impl Word for i16 {
    fn exact(canonical: u32) -> Self {
        ((canonical as i32) >> 16) as i16
    }
}

impl Word for I24 {
    fn exact(canonical: u32) -> Self {
        I24::new_unchecked((canonical as i32) >> 8)
    }
}

impl Word for i32 {
    fn exact(canonical: u32) -> Self {
        canonical as i32
    }
}

impl Word for f32 {
    fn exact(canonical: u32) -> Self {
        f32::from_bits(canonical)
    }
}

impl Word for f64 {
    fn exact(canonical: u32) -> Self {
        f64::from(f32::from_bits(canonical))
    }
}

struct Renderer {
    consumer: Consumer<u32>,
    state: Arc<RenderState>,
    channels: usize,
    direct: Option<SampleKind>,
    software_gain: bool,
    dither: Option<f64>,
    rng: u32,
}

impl Renderer {
    fn fill<T: Word>(&mut self, output: &mut [T]) {
        if self.state.drain.load(Acquire) {
            let pending = self.consumer.slots();
            if let Ok(chunk) = self.consumer.read_chunk(pending) {
                chunk.commit_all();
            }
            self.state.drain.store(false, Release);
        }
        let audible = self.state.ready.load(Acquire) && !self.state.paused.load(Relaxed);
        if !audible {
            output.fill(T::from_sample(0.0));
            return;
        }
        // Acquire EOF before counting available samples, so the last writes are visible.
        let eof = self.state.eof.load(Acquire);
        let count = output.len().min(self.consumer.slots()) / self.channels * self.channels;
        let gain = if self.software_gain {
            f64::from(f32::from_bits(self.state.volume.load(Relaxed)))
        } else {
            1.0
        };
        if let Ok(chunk) = self.consumer.read_chunk(count) {
            let (head, tail) = chunk.as_slices();
            for (slot, &sample) in output.iter_mut().zip(head.iter().chain(tail)) {
                *slot = if self.direct.is_some() {
                    T::exact(sample)
                } else {
                    let scaled = normalized(sample, None) * gain;
                    let value = match self.dither {
                        Some(lsb) if gain != 0.0 => {
                            (scaled / lsb + random(&mut self.rng) - random(&mut self.rng)).round()
                                * lsb
                        }
                        _ => scaled,
                    };
                    T::from_sample(value.clamp(-1.0, 1.0 - f64::EPSILON))
                };
            }
            chunk.commit_all();
        }
        output[count..].fill(T::from_sample(0.0));
        let frames = (count / self.channels) as u64;
        self.state.listened_frames.fetch_add(frames, Relaxed);
        self.state.frames.fetch_add(frames, Release);
        if eof && self.consumer.is_empty() {
            self.state.drained.store(true, Release);
        } else if count < output.len() {
            self.state.underruns.fetch_add(1, Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(rate: u32, channels: u16, kind: SampleKind) -> SourceFormat {
        SourceFormat {
            codec: "test",
            rate,
            channels,
            mask: 0,
            bits: None,
            kind,
            gain: None,
        }
    }

    #[test]
    fn direct_words_keep_every_bit() {
        let sample = 0x1234_5600_u32 | 0x8000_0000;
        assert_eq!(i16::exact(sample), (sample >> 16) as u16 as i16);
        assert_eq!(I24::exact(sample).inner(), (sample as i32) >> 8);
        assert_eq!(i32::exact(sample), sample as i32);
        assert_eq!(f32::exact(0.25_f32.to_bits()), 0.25);
    }

    #[test]
    fn plans_follow_the_driver_and_the_options() {
        let rates = [44_100, 48_000, 96_000];
        let options = OutputOptions::default();
        let settings = AsioSettings::default();
        let cd = source(44_100, 2, SampleKind::Integer(16));
        // Untouched when the driver takes the source as it is.
        let plan_for = |source: &SourceFormat, settings: &AsioSettings, options, sample| {
            plan(source, settings, options, (&rates, 48_000, 8, sample))
        };
        assert_eq!(
            plan_for(&cd, &settings, options, SampleFormat::I32),
            Ok(Plan {
                rate: 44_100,
                channels: 2,
                direct: Some(SampleKind::Integer(16)),
            })
        );
        // Float drivers and software volume convert.
        assert_eq!(
            plan_for(&cd, &settings, options, SampleFormat::F32)
                .unwrap()
                .direct,
            None
        );
        let gain = OutputOptions {
            software_gain: true,
            ..options
        };
        assert_eq!(
            plan_for(&cd, &settings, gain, SampleFormat::I32)
                .unwrap()
                .direct,
            None
        );
        // A rate the driver lacks needs conversion to be allowed.
        let odd = source(88_200, 2, SampleKind::Integer(24));
        assert!(plan_for(&odd, &settings, options, SampleFormat::I32).is_err());
        let convert = OutputOptions {
            convert_exclusive: true,
            ..options
        };
        let converted = plan_for(&odd, &settings, convert, SampleFormat::I32).unwrap();
        assert_eq!((converted.rate, converted.direct), (48_000, None));
        // Chosen channels are kept within the driver's outputs.
        let wide = AsioSettings {
            channels: Some(12),
            ..settings
        };
        assert_eq!(
            plan_for(&cd, &wide, convert, SampleFormat::I32)
                .unwrap()
                .channels,
            8
        );
    }
}
