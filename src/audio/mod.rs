mod ape;
#[cfg(feature = "asio")]
mod asio;
#[cfg(test)]
pub(crate) mod capture;
pub mod clap;
mod convert;
pub(crate) mod decoder;
#[cfg(windows)]
mod device_events;
pub(crate) mod dsd;
pub mod dsp;
#[cfg(windows)]
mod exclusive;
#[cfg(not(windows))]
#[path = "exclusive_stub.rs"]
mod exclusive;

/// How the system's own default output is named in device lists.
#[cfg(windows)]
pub const DEFAULT_DEVICE: &str = "Windows default";
#[cfg(not(windows))]
pub const DEFAULT_DEVICE: &str = "System default";
#[cfg(windows)]
pub const DEFAULT_DEVICE_NOTE: &str =
    "Using the Windows default while the saved device is unavailable.";
#[cfg(not(windows))]
pub const DEFAULT_DEVICE_NOTE: &str =
    "Using the system default while the saved device is unavailable.";
pub mod ffmpeg;
mod gapless;
pub mod loudness;
pub(crate) mod opus;
mod pcm;
pub mod replaygain;
pub mod setup;
mod shared;
#[cfg(test)]
mod tests;
pub(crate) mod wavpack;

use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*},
        mpsc::{self, Receiver},
    },
    thread,
    time::{Duration, Instant},
};

use eframe::egui;
use rtrb::{Consumer, RingBuffer};
use serde::{Deserialize, Serialize};

use self::{
    convert::Converter,
    decoder::{Source, SourceFormat},
    exclusive::Exclusive,
    shared::Shared,
};
use decoder::SampleKind;
pub use decoder::container_duration;
pub use gapless::{Next, NextTarget, Transition};

const NO_SEEK: u64 = u64::MAX;

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub enum OutputMode {
    #[default]
    Shared,
    Exclusive,
    /// Only plays in builds with the `asio` feature; others use Shared.
    Asio,
}

/// Whether this build can play through ASIO.
pub const ASIO_BUILT: bool = cfg!(feature = "asio");

/// The ASIO driver and how it is opened. Kept in every build, so a library
/// saved by an ASIO build loads anywhere.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct AsioSettings {
    /// The driver's name; `None` takes the first one installed.
    pub driver: Option<String>,
    /// Output channels to open; `None` follows the track.
    pub channels: Option<u16>,
    /// Buffer size in frames; `None` keeps the driver's own.
    pub buffer: Option<u32>,
}

/// An installed ASIO driver, as the settings list it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AsioDriver {
    pub name: String,
    pub channels: u16,
    pub rates: Vec<u32>,
    pub buffer: Option<(u32, u32)>,
    pub sample: String,
}

/// The installed ASIO drivers. Loading a driver can take a while, so this
/// runs on a thread of its own.
#[derive(Default)]
pub struct AsioDrivers {
    pub list: Option<Result<Vec<AsioDriver>, String>>,
    pending: Option<Receiver<Result<Vec<AsioDriver>, String>>>,
}

impl AsioDrivers {
    pub fn refresh(&mut self, ctx: &egui::Context) {
        if self.pending.is_some() {
            return;
        }
        let (sender, receiver) = mpsc::channel();
        let ctx = ctx.clone();
        let spawned = thread::Builder::new()
            .name("asio-drivers".into())
            .spawn(move || {
                #[cfg(feature = "asio")]
                let list = asio::drivers();
                #[cfg(not(feature = "asio"))]
                let list = Err("This build has no ASIO support".into());
                let _ = sender.send(list);
                ctx.request_repaint();
            });
        match spawned {
            Ok(_) => self.pending = Some(receiver),
            Err(error) => self.list = Some(Err(error.to_string())),
        }
    }

    /// Takes a finished list; true while one is still being read.
    pub fn poll(&mut self) -> bool {
        if let Some(receiver) = &self.pending {
            match receiver.try_recv() {
                Ok(list) => {
                    self.list = Some(list);
                    self.pending = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.pending = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        self.pending.is_some()
    }
}

/// Sinc resampler effort. `High` preserves the previous 256-tap/Cubic
/// behaviour so existing profiles sound unchanged.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub enum ResamplerQuality {
    Fast,
    Balanced,
    #[default]
    High,
    Maximum,
}

impl ResamplerQuality {
    pub fn label(self) -> &'static str {
        match self {
            Self::Fast => "Fast (64 taps)",
            Self::Balanced => "Balanced (128 taps)",
            Self::High => "High (256 taps)",
            Self::Maximum => "Maximum (512 taps)",
        }
    }

    pub(super) fn sinc_len(self) -> usize {
        match self {
            Self::Fast => 64,
            Self::Balanced => 128,
            Self::High => 256,
            Self::Maximum => 512,
        }
    }

    pub(super) fn interpolation(self) -> rubato::SincInterpolationType {
        match self {
            Self::Fast => rubato::SincInterpolationType::Linear,
            Self::Balanced => rubato::SincInterpolationType::Quadratic,
            Self::High | Self::Maximum => rubato::SincInterpolationType::Cubic,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct OutputOptions {
    pub mode: OutputMode,
    pub convert_exclusive: bool,
    pub fallback_shared: bool,
    pub software_gain: bool,
    pub transition_fades: bool,
    pub replay_gain: replaygain::Settings,
    pub verify_flac: bool,
    pub reject_downmix: bool,
    pub resampler: ResamplerQuality,
    /// Sends DSD files as DoP to DACs that take it, in Exclusive or ASIO.
    pub dop: bool,
    #[serde(skip)]
    pub effects_requested: bool,
}

impl OutputOptions {
    /// DoP only works when nothing touches the samples on their way out.
    pub fn dop_possible(self) -> bool {
        self.dop
            && (self.mode == OutputMode::Exclusive || (self.mode == OutputMode::Asio && ASIO_BUILT))
            && !self.software_gain
            && !self.replay_gain.enabled()
            && !self.effects_requested
            && !(self.mode == OutputMode::Exclusive && self.transition_fades)
    }
}

pub struct OutputRequest {
    pub device: Option<String>,
    pub asio: AsioSettings,
    pub options: OutputOptions,
    pub after: Option<Arc<AtomicBool>>,
    pub dsp: dsp::Settings,
}

#[derive(Clone, Debug)]
pub struct OutputFormat {
    pub id: String,
    pub device: String,
    pub rate: u32,
    pub channels: u16,
    pub sample: String,
    pub buffer_frames: Option<u32>,
    pub dither: bool,
    pub mode: OutputMode,
    pub direct: Option<SampleKind>,
    pub software_gain: bool,
    pub transition_fades: bool,
    pub effects: dsp::Active,
}

trait Backend {
    type Stream;
    fn format(&self) -> &OutputFormat;
    fn start(
        self,
        consumer: Consumer<u32>,
        state: Arc<RenderState>,
    ) -> Result<(Self::Stream, Option<u32>), String>;
}

struct RenderState {
    next: Mutex<Option<Next>>,
    /// Bumped only when `next` actually changes. The decoder loop reads this
    /// atomic every iteration and touches the mutex only on a real update.
    next_epoch: AtomicU64,
    options: OutputOptions,
    dsp: dsp::Settings,
    closed: AtomicBool,
    paused: AtomicBool,
    ready: AtomicBool,
    drain: AtomicBool,
    eof: AtomicBool,
    drained: AtomicBool,
    ended: AtomicBool,
    output_lost: AtomicBool,
    priority_denied: AtomicBool,
    underruns: AtomicU64,
    frames: AtomicU64,
    listened_frames: AtomicU64,
    track_start: AtomicU64,
    origin_ns: AtomicU64,
    seek_ns: AtomicU64,
    volume: AtomicU32,
    rate: AtomicU32,
    running: AtomicBool,
    driver_error: std::sync::atomic::AtomicI32,
    /// Set while the spectrum is shown; the decoder then fills `tap`.
    tap_on: AtomicBool,
    tap: Mutex<Tap>,
}

/// The latest samples written to the output ring, mixed to mono and indexed
/// by output frame, so the spectrum can read exactly what is audible now.
/// Only the decoder thread writes it; the real-time callback never sees it.
#[derive(Default)]
struct Tap {
    samples: Vec<f32>,
    /// Output frame after the newest sample.
    end: u64,
}

impl Tap {
    /// Appends the frames of `chunk` that start at output frame `start`.
    fn write(
        &mut self,
        start: u64,
        chunk: &[u32],
        channels: usize,
        kind: Option<SampleKind>,
        size: usize,
    ) {
        if self.samples.len() != size {
            self.samples = vec![0.0; size];
            self.end = start;
        } else if start != self.end {
            // After a seek or when switched on mid-track, old samples would
            // otherwise sit next to new ones.
            self.samples.fill(0.0);
            self.end = start;
        }
        let scale = 1.0 / channels as f32;
        for frame in chunk.chunks_exact(channels) {
            let sum: f32 = frame
                .iter()
                .map(|&sample| match kind {
                    Some(SampleKind::Integer(_)) => sample as i32 as f32 / 2_147_483_648.0,
                    _ => f32::from_bits(sample),
                })
                .sum();
            let slot = (self.end % size as u64) as usize;
            self.samples[slot] = sum * scale;
            self.end += 1;
        }
    }

    /// Copies the frames just before output frame `until` into `out`;
    /// frames that are not held (yet) read as silence.
    fn window(&self, until: u64, out: &mut [f32]) {
        let size = self.samples.len() as u64;
        let oldest = self.end.saturating_sub(size);
        let first = until.saturating_sub(out.len() as u64).max(oldest);
        let end = until.min(self.end);
        if first >= end {
            out.fill(0.);
            return;
        }
        // The intersection is contiguous in time, so at most two copies
        // are needed even when it crosses the end of the ring.
        let start = out.len() - (until - first) as usize;
        let len = (end - first) as usize;
        let offset = (first % size) as usize;
        let head = len.min(self.samples.len() - offset);
        out[..start].fill(0.);
        out[start..start + head].copy_from_slice(&self.samples[offset..offset + head]);
        out[start + head..start + len].copy_from_slice(&self.samples[..len - head]);
        out[start + len..].fill(0.);
    }
}

impl RenderState {
    fn new(position: Duration, volume: f32, paused: bool) -> Self {
        Self {
            next: Mutex::new(None),
            next_epoch: AtomicU64::new(0),
            options: OutputOptions::default(),
            dsp: dsp::Settings::default(),
            closed: AtomicBool::new(false),
            paused: AtomicBool::new(paused),
            ready: AtomicBool::new(false),
            drain: AtomicBool::new(false),
            eof: AtomicBool::new(false),
            drained: AtomicBool::new(false),
            ended: AtomicBool::new(false),
            output_lost: AtomicBool::new(false),
            priority_denied: AtomicBool::new(false),
            underruns: AtomicU64::new(0),
            frames: AtomicU64::new(0),
            listened_frames: AtomicU64::new(0),
            track_start: AtomicU64::new(0),
            origin_ns: AtomicU64::new(nanoseconds(position)),
            seek_ns: AtomicU64::new(NO_SEEK),
            volume: AtomicU32::new(volume.clamp(0.0, 1.0).to_bits()),
            rate: AtomicU32::new(0),
            running: AtomicBool::new(false),
            driver_error: std::sync::atomic::AtomicI32::new(0),
            tap_on: AtomicBool::new(false),
            tap: Mutex::new(Tap::default()),
        }
    }

    /// Returns `Some(plan)` only when the queue changed since `seen`. The
    /// caller keeps `seen` locally, so the audio loop normally performs just
    /// one atomic load instead of locking and cloning `Next` every iteration.
    fn changed_next(&self, seen: &mut u64) -> Option<Option<Next>> {
        let epoch = self.next_epoch.load(Acquire);
        if epoch == *seen {
            return None;
        }
        *seen = epoch;
        Some(self.next.lock().ok().and_then(|plan| plan.clone()))
    }

    fn set_next(&self, next: Option<Next>) {
        if let Ok(mut plan) = self.next.lock()
            && *plan != next
        {
            *plan = next;
            drop(plan);
            // Publish after the mutex write; the decoder's Acquire load then
            // observes the new plan before it takes the lock.
            self.next_epoch.fetch_add(1, Release);
        }
    }
}

pub enum Event {
    Opened(OutputFormat),
    /// The track now decodes differently, as when DoP falls back to PCM.
    Decoding(SourceFormat),
    Transition(Transition),
    Warning(String),
    Error(String),
}

pub struct AudioTrack {
    pub media_bytes: Option<u64>,
    pub source: SourceFormat,
    pub output: Option<OutputFormat>,
    pub duration: Option<Duration>,
    pub failed: bool,
    state: Arc<RenderState>,
    events: Receiver<Event>,
    released: Arc<AtomicBool>,
    transition: Option<Transition>,
}

/// A probed track that has not started yet. Opening resolves CUE sheets,
/// reads the container and decodes a first packet, so it is file I/O and
/// belongs on a worker thread. Starting the prepared source is cheap.
pub struct PreparedSource(Source);

impl PreparedSource {
    pub fn open_stream_quality(
        path: &Path,
        options: OutputOptions,
        quality: crate::quality::Quality,
        position: Duration,
    ) -> Result<Self, String> {
        if crate::jellyfin::is_entry(path)
            && let Some(rate) = quality.bitrate()
        {
            return Source::transcode(path, rate, position).map(Self);
        }
        if let crate::quality::Quality::Variant(index) = quality {
            let alternate = crate::quality::alternate(path, index)?;
            return Self::open(&alternate, options);
        }
        Self::open(path, options)
    }
    pub fn open(path: &Path, options: OutputOptions) -> Result<Self, String> {
        Source::open_with_options(path, options).map(Self)
    }
}

impl AudioTrack {
    pub fn open(
        path: &Path,
        request: OutputRequest,
        position: Duration,
        volume: f32,
        paused: bool,
        ctx: &egui::Context,
    ) -> Result<Self, String> {
        let source = PreparedSource::open(path, request.options)?;
        Self::start(source, request, position, volume, paused, ctx)
    }

    /// Starts the decoder worker for a source prepared by `PreparedSource::open`.
    pub fn start(
        PreparedSource(source): PreparedSource,
        request: OutputRequest,
        position: Duration,
        volume: f32,
        paused: bool,
        ctx: &egui::Context,
    ) -> Result<Self, String> {
        let duration = source.duration;
        let position = if source.live {
            Duration::ZERO
        } else {
            bounded_position(position, duration)
        };
        let media_bytes = source.media_bytes;
        let source_format = source.info.clone();
        let mut render_state = RenderState::new(position, volume, paused);
        render_state.options = request.options;
        render_state.dsp = request.dsp;
        let state = Arc::new(render_state);
        let worker_state = Arc::clone(&state);
        let (tx, events) = mpsc::channel();
        let ctx = ctx.clone();
        let released = Arc::new(AtomicBool::new(false));
        let worker_released = Arc::clone(&released);
        thread::Builder::new()
            .name("audio-decoder".into())
            .spawn(move || {
                let _release = ReleaseOnDrop(worker_released);
                let report = |event| {
                    let _ = tx.send(event);
                    ctx.request_repaint();
                };
                if !wait_for_gate(request.after.as_deref(), Duration::from_secs(5)) {
                    report(Event::Warning(
                        "Gapless handoff timed out; starting track independently".into(),
                    ));
                }
                if worker_state.closed.load(Acquire) {
                    return;
                }
                let result = play(
                    source,
                    request.device.as_deref(),
                    &request.asio,
                    request.options,
                    position,
                    &worker_state,
                    &report,
                    || ctx.request_repaint(),
                );
                if let Err(error) = result {
                    worker_state.paused.store(true, Relaxed);
                    report(Event::Error(error));
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(Self {
            source: source_format,
            media_bytes,
            output: None,
            state,
            events,
            released,
            transition: None,
            duration,
            failed: false,
        })
    }

    pub fn queue_next(&self, next: Option<Next>) {
        self.state.set_next(next);
    }

    pub fn take_transition(&mut self) -> Option<Transition> {
        self.transition.take()
    }

    pub fn set_volume(&self, volume: f32) {
        self.state
            .volume
            .store(volume.clamp(0.0, 1.0).to_bits(), Relaxed);
    }

    pub fn release_gate(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.released)
    }

    pub fn bit_perfect_now(&self) -> bool {
        self.output
            .as_ref()
            .is_some_and(|output| output.direct.is_some() && !output.transition_fades)
            && self.state.running.load(Acquire)
            && self.state.ready.load(Acquire)
            && !self.state.drained.load(Acquire)
            && !self.is_paused()
            && !self.failed
            && !self.output_lost()
            && self.underruns() == 0
    }

    pub fn play(&self) {
        self.state.paused.store(false, Relaxed);
    }

    pub fn pause(&self) {
        self.state.paused.store(true, Relaxed);
    }

    pub fn is_paused(&self) -> bool {
        self.state.paused.load(Relaxed)
    }

    pub fn empty(&self) -> bool {
        self.state.ended.load(Acquire)
    }

    pub fn get_pos(&self) -> Duration {
        let requested = self.state.seek_ns.load(Relaxed);
        if requested != NO_SEEK {
            return Duration::from_nanos(requested);
        }
        let origin = Duration::from_nanos(self.state.origin_ns.load(Relaxed));
        let rate = self.state.rate.load(Relaxed);
        if rate == 0 {
            return origin;
        }
        let frames = self
            .state
            .frames
            .load(Relaxed)
            .saturating_sub(self.state.track_start.load(Relaxed));
        let played = Duration::from_secs_f64(frames as f64 / f64::from(rate));
        let position = origin.saturating_add(played);
        self.duration
            .map_or(position, |duration| position.min(duration))
    }

    /// Lets the decoder keep the audible samples for `audible_window`.
    pub fn set_tap(&self, on: bool) {
        if self.state.tap_on.swap(on, Relaxed)
            && !on
            && let Ok(mut tap) = self.state.tap.lock()
        {
            *tap = Tap::default();
        }
    }

    /// Fills `out` with the mono samples heard right now and returns the
    /// output rate, or `None` while nothing is being kept.
    pub fn audible_window(&self, out: &mut [f32]) -> Option<u32> {
        let rate = self.state.rate.load(Relaxed);
        let until = self.state.frames.load(Acquire);
        let tap = self.state.tap.lock().ok()?;
        if rate == 0 || tap.samples.is_empty() {
            return None;
        }
        tap.window(until, out);
        Some(rate)
    }

    pub fn listened(&self) -> Duration {
        let frames = self.state.listened_frames.load(Relaxed);
        let rate = self.state.rate.load(Relaxed).max(1);
        Duration::from_secs_f64(frames as f64 / f64::from(rate))
    }

    pub fn try_seek(&self, position: Duration) -> Result<(), String> {
        if self.output_lost() || self.failed {
            return Err("Audio device is unavailable".into());
        }
        let position = bounded_position(position, self.duration);
        self.state.ended.store(false, Release);
        self.state.seek_ns.store(nanoseconds(position), Release);
        Ok(())
    }

    pub fn output_lost(&self) -> bool {
        self.state.output_lost.load(Relaxed)
    }

    pub fn underruns(&self) -> u64 {
        self.state.underruns.load(Relaxed)
    }

    pub fn priority_denied(&self) -> bool {
        self.state.priority_denied.load(Relaxed)
    }

    pub fn poll(&mut self) -> Option<String> {
        let mut messages = Vec::new();
        for event in self.events.try_iter() {
            match event {
                Event::Opened(format) => self.output = Some(format),
                Event::Decoding(format) => self.source = format,
                Event::Transition(transition) => {
                    self.source = transition.source.clone();
                    self.duration = transition.duration;
                    self.transition = Some(transition);
                }
                Event::Warning(message) => messages.push(message),
                Event::Error(message) => {
                    self.failed = true;
                    messages.push(message);
                }
            }
        }
        (!messages.is_empty()).then(|| messages.join("; "))
    }
}

struct ReleaseOnDrop(Arc<AtomicBool>);

impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Release);
    }
}

impl Drop for AudioTrack {
    fn drop(&mut self) {
        self.state.paused.store(true, Relaxed);
        self.state.closed.store(true, Release);
    }
}

fn nanoseconds(value: Duration) -> u64 {
    value.as_nanos().min(u128::from(NO_SEEK - 1)) as u64
}

fn bounded_position(position: Duration, duration: Option<Duration>) -> Duration {
    duration.map_or(position, |duration| {
        position.min(duration.saturating_sub(Duration::from_millis(1)))
    })
}

#[allow(clippy::too_many_arguments)]
fn play(
    #[cfg_attr(not(test), allow(unused_mut))] mut source: Source,
    device: Option<&str>,
    asio: &AsioSettings,
    options: OutputOptions,
    position: Duration,
    state: &Arc<RenderState>,
    report: &impl Fn(Event),
    repaint: impl Fn(),
) -> Result<(), String> {
    // Tests never reach a real device; they play into the pretend one.
    #[cfg(test)]
    {
        let _ = (device, asio);
        let backend = capture::Capture::open(&source.info, options);
        if source.is_dop() && backend.format().direct.is_none() {
            source = dop_to_pcm(source, report)?;
            let backend = capture::Capture::open(&source.info, options);
            return pump(backend, source, position, state, report, repaint);
        }
        pump(backend, source, position, state, report, repaint)
    }
    #[cfg(not(test))]
    play_on_device(
        source, device, asio, options, position, state, report, repaint,
    )
}

#[cfg_attr(test, allow(dead_code))]
#[allow(clippy::too_many_arguments)]
fn play_on_device(
    mut source: Source,
    device: Option<&str>,
    asio: &AsioSettings,
    options: OutputOptions,
    position: Duration,
    state: &Arc<RenderState>,
    report: &impl Fn(Event),
    repaint: impl Fn(),
) -> Result<(), String> {
    if options.mode == OutputMode::Asio {
        #[cfg(feature = "asio")]
        match asio::Asio::open(asio, &source.info, options) {
            Ok(backend) if source.is_dop() && backend.format().direct.is_none() => {
                drop(backend);
                source = dop_to_pcm(source, report)?;
                return play(
                    source, device, asio, options, position, state, report, repaint,
                );
            }
            Ok(backend) => return pump(backend, source, position, state, report, repaint),
            Err(_) if source.is_dop() => {
                source = dop_to_pcm(source, report)?;
                return play(
                    source, device, asio, options, position, state, report, repaint,
                );
            }
            Err(error) if options.fallback_shared => {
                report(Event::Warning(format!("{error}. Using WASAPI Shared.")))
            }
            Err(error) => return Err(error),
        }
        #[cfg(not(feature = "asio"))]
        {
            let _ = asio;
            report(Event::Warning(
                "This build has no ASIO support. Using WASAPI Shared.".into(),
            ));
        }
    }
    if options.mode == OutputMode::Exclusive {
        match Exclusive::prepare(device, &source.info, options, Arc::clone(state)) {
            Ok(backend) if source.is_dop() && backend.format().direct.is_none() => {
                drop(backend);
                source = dop_to_pcm(source, report)?;
                return play(
                    source, device, asio, options, position, state, report, repaint,
                );
            }
            Ok(backend) => return pump(backend, source, position, state, report, repaint),
            Err(_) if source.is_dop() => {
                source = dop_to_pcm(source, report)?;
                return play(
                    source, device, asio, options, position, state, report, repaint,
                );
            }
            Err(error) if options.fallback_shared => {
                report(Event::Warning(format!("{error}. Using WASAPI Shared.")))
            }
            Err(error) => return Err(error),
        }
    }
    if source.is_dop() {
        // DoP must never reach a mixer: it would play as loud noise.
        source = dop_to_pcm(source, report)?;
    }
    let backend = Shared::open(device).inspect_err(|_| state.output_lost.store(true, Relaxed))?;
    pump(backend, source, position, state, report, repaint)
}

fn dop_to_pcm(source: Source, report: &impl Fn(Event)) -> Result<Source, String> {
    report(Event::Warning(
        "The device cannot take DoP bit-perfectly. DSD is converted to PCM.".into(),
    ));
    let source = source.into_pcm()?;
    report(Event::Decoding(source.info.clone()));
    Ok(source)
}

fn pump<B: Backend>(
    backend: B,
    mut source: Source,
    position: Duration,
    state: &Arc<RenderState>,
    report: &impl Fn(Event),
    repaint: impl Fn(),
) -> Result<(), String> {
    let mut output = backend.format().clone();
    if state.options.reject_downmix && source.info.channels > output.channels {
        return Err(format!(
            "This output has {} channels. Enable downmix to play {} channels.",
            output.channels, source.info.channels
        ));
    }
    let channels = usize::from(output.channels);
    let capacity_frames = (output.rate as usize).min(2_000_000 / channels);
    let (mut producer, consumer) = RingBuffer::new(capacity_frames * channels);
    let resampler = state.options.resampler;
    let new_converter = |source: &SourceFormat| {
        output
            .direct
            .is_none()
            .then(|| Converter::new(source, output.rate, output.channels, resampler))
            .transpose()
    };
    let mut converter = new_converter(&source.info)?;
    let make_effects = || dsp::Processor::new(&state.dsp, output.rate, channels);
    let (mut effects, warning) = make_effects();
    output.effects = effects.active;
    if let Some(warning) = warning {
        report(Event::Warning(format!("FIR bypassed: {warning}")));
    }
    if !position.is_zero()
        && let Err(error) = source.seek(position)
    {
        report(Event::Warning(format!(
            "Could not restore the audio position: {error}"
        )));
        state.origin_ns.store(0, Relaxed);
    }
    state.rate.store(output.rate, Relaxed);
    let (_stream, buffer_frames) =
        backend
            .start(consumer, Arc::clone(state))
            .inspect_err(|_| {
                state.output_lost.store(true, Relaxed);
            })?;
    output.buffer_frames = buffer_frames;
    let tail_time = buffer_frames.map_or(Duration::from_millis(30), |frames| {
        Duration::from_secs_f64(f64::from(frames) / f64::from(output.rate))
    });
    let warm_samples = (output.rate as usize / 10 * channels).min(capacity_frames * channels);
    report(Event::Opened(output.clone()));
    let mut pending = Vec::new();
    let mut converted = Vec::new();
    let mut float_samples = None;
    let mut integer_samples = None;
    let mut cursor = 0;
    let mut finished_decode = false;
    let mut flushed_resampler = false;
    let mut tail_since: Option<Instant> = None;
    let mut planned = None;
    let mut prepared = None;
    let mut handoff: Option<gapless::Handoff> = None;
    let mut submitted = 0_u64;
    let mut listened_at_seek = 0_u64;
    // Sentinel forces the first iteration to observe a plan queued before the
    // pump started. After that only epoch changes cost a mutex + clone.
    let mut seen_epoch = u64::MAX;
    let mut desired = None;
    while !state.closed.load(Acquire) {
        let driver_error = state.driver_error.load(Acquire);
        if driver_error != 0 {
            #[cfg(windows)]
            let message = exclusive::driver_message(windows::core::HRESULT(driver_error));
            #[cfg(not(windows))]
            let message = format!("The audio driver reported error {driver_error}");
            return Err(message);
        }
        if state.output_lost.load(Relaxed) {
            return Err("Audio output was interrupted".into());
        }
        if let Some(updated) = state.changed_next(&mut seen_epoch) {
            desired = updated;
        }
        let mut seek = state.seek_ns.swap(NO_SEEK, AcqRel);
        let rendered = state.frames.load(Acquire);
        // A seek always refers to the track the user currently sees. While a
        // gapless handoff is queued that is still the previous source, even if
        // its boundary was crossed in this same pump iteration. Cancel the
        // transition first so the seek cannot land on the next track by mistake.
        if seek != NO_SEEK
            && let Some(pending) = handoff.take()
        {
            source = pending.previous;
            planned = None;
        }
        if let Some(pending) = &handoff {
            if rendered > pending.boundary {
                let event = Transition {
                    next: pending.next.clone(),
                    source: source.info.clone(),
                    duration: source.duration,
                    listened_at_boundary: Duration::from_secs_f64(
                        (listened_at_seek + pending.boundary) as f64 / f64::from(output.rate),
                    ),
                };
                state.track_start.store(pending.boundary, Relaxed);
                state.origin_ns.store(0, Relaxed);
                // Only clear this request. A newer playlist edit might already be present.
                if let Ok(mut plan) = state.next.lock()
                    && plan.as_ref() == Some(&pending.next)
                {
                    *plan = None;
                    drop(plan);
                    state.next_epoch.fetch_add(1, Release);
                }
                // Re-observe on the next iteration: a newer plan may already
                // be queued, and `seen_epoch` still names the cleared one.
                if desired.as_ref() == Some(&pending.next) {
                    desired = None;
                }
                handoff = None;
                planned = None;
                report(Event::Transition(event));
            } else if (seek != NO_SEEK || desired.as_ref() != Some(&pending.next))
                && let Some(pending) = handoff.take()
            {
                source = pending.previous;
                if seek == NO_SEEK {
                    // Once the boundary is crossed, samples from the next track
                    // are already in the ring. Do not seek the restored source
                    // past its own end.
                    let elapsed = rendered
                        .min(pending.boundary)
                        .saturating_sub(state.track_start.load(Relaxed));
                    let position = Duration::from_nanos(state.origin_ns.load(Relaxed))
                        + Duration::from_secs_f64(elapsed as f64 / f64::from(output.rate));
                    seek = nanoseconds(bounded_position(position, source.duration));
                }
                planned = None;
            }
        }
        if seek != NO_SEEK {
            // Retire all queued samples before the producer resumes writing.
            state.ready.store(false, Release);
            state.drain.store(true, Release);
            let deadline = Instant::now() + Duration::from_secs(1);
            while state.drain.load(Acquire) && !state.closed.load(Acquire) {
                if state.output_lost.load(Relaxed) {
                    return Err("Audio device was lost during seek".into());
                }
                if Instant::now() >= deadline {
                    return Err("Audio output did not respond to the seek".into());
                }
                thread::sleep(Duration::from_millis(2));
            }
            if state.closed.load(Acquire) {
                break;
            }
            source
                .seek(Duration::from_nanos(seek))
                .map_err(|error| format!("Could not seek: {error}"))?;
            converter = new_converter(&source.info)?;
            effects = make_effects().0;
            pending.clear();
            prepared = None;
            planned = None;
            cursor = 0;
            finished_decode = false;
            flushed_resampler = false;
            tail_since = None;
            state.drained.store(false, Release);
            state.eof.store(false, Release);
            state.ended.store(false, Release);
            listened_at_seek = state.listened_frames.load(Relaxed);
            state.frames.store(0, Relaxed);
            state.track_start.store(0, Relaxed);
            submitted = 0;
            state.origin_ns.store(seek, Relaxed);
            repaint();
        }
        if handoff.is_none() && desired != planned {
            prepared = None;
            // Keep the current stream supplied before touching the next file.
            if finished_decode || capacity_frames * channels - producer.slots() >= warm_samples {
                planned = desired.clone();
                if let Some(candidate) = desired
                    .as_ref()
                    .filter(|_| !state.drained.load(Acquire))
                    .cloned()
                {
                    match Source::open_with_options(&candidate.path, state.options) {
                        // DoP may only follow on an output that passes it untouched.
                        Ok(next_source)
                            if gapless::compatible(&source.info, &next_source.info)
                                && (output.direct.is_some() || !next_source.is_dop()) =>
                        {
                            prepared = Some((candidate, next_source));
                        }
                        Ok(_) => {}
                        Err(error) => report(Event::Warning(format!(
                            "Could not prepare next track: {error}"
                        ))),
                    }
                }
            }
        }
        // Samples at the end of this track held back to mix into the next
        // one. Only for converted (float) output; bit-perfect output stays
        // untouched.
        let fade = match (&prepared, &handoff, &converter) {
            (Some((next, _)), None, Some(_)) => next.crossfade.map_or(0, |fade| {
                (fade.as_secs_f64() * f64::from(output.rate)) as usize * channels
            }),
            _ => 0,
        };
        let slots = producer.slots() / channels * channels;
        if pending.len() - cursor <= fade && slots != 0 && !finished_decode {
            if cursor == pending.len() {
                pending.clear();
                cursor = 0;
            } else if cursor >= 1 << 16 {
                // Keep the held-back tail; drop what was already written.
                pending.drain(..cursor);
                cursor = 0;
            }
            if let Some(SampleKind::Integer(bits)) = output.direct {
                if let Some(samples) =
                    gapless::next_packet::<i32>(&mut source, &mut integer_samples, report)
                {
                    let padding = u32::MAX.checked_shr(u32::from(bits)).unwrap_or(0);
                    if samples.iter().any(|&sample| (sample as u32) & padding != 0) {
                        return Err(
                            "The decoder returned values outside the declared PCM precision".into(),
                        );
                    }
                    pending.extend(samples.iter().map(|&sample| sample as u32));
                } else {
                    finished_decode = true;
                }
            } else if let Some(samples) =
                gapless::next_packet::<f32>(&mut source, &mut float_samples, report)
            {
                if let Some(converter) = &mut converter {
                    converted.clear();
                    converter.set_gain(source.info.gain.unwrap_or(1.0));
                    converter.push(&samples, &mut converted)?;
                    effects.process(&mut converted);
                    pending.extend(converted.iter().map(|sample| sample.to_bits()));
                } else {
                    pending.extend(samples.iter().map(|sample| sample.to_bits()));
                }
            } else {
                if let Some(converter) = &mut converter
                    && (prepared.is_none() || handoff.is_some() || fade != 0)
                {
                    converted.clear();
                    converter.finish(&mut converted)?;
                    effects.process(&mut converted);
                    pending.extend(converted.iter().map(|sample| sample.to_bits()));
                    // A crossfade starts the next track on its own converter.
                    flushed_resampler = fade == 0 && source.info.rate != output.rate;
                }
                finished_decode = true;
            }
        }
        let count = slots.min((pending.len() - cursor).saturating_sub(fade));
        if count != 0
            && let Ok(chunk) = producer.write_chunk_uninit(count)
        {
            chunk.fill_from_iter(pending[cursor..cursor + count].iter().copied());
            if state.tap_on.load(Relaxed)
                && let Ok(mut tap) = state.tap.lock()
            {
                tap.write(
                    submitted,
                    &pending[cursor..cursor + count],
                    channels,
                    output.direct,
                    capacity_frames + crate::visualize::FFT_SIZE * 2,
                );
            }
            cursor += count;
            submitted += (count / channels) as u64;
        }
        if finished_decode
            && fade != 0
            && !state.drained.load(Acquire)
            && let Some((next, mut ready)) = prepared.take()
        {
            // Decode as much of the next track as the held-back tail lasts,
            // through its own converter, and mix the two.
            let tail: Vec<f32> = pending[cursor..]
                .iter()
                .map(|&bits| f32::from_bits(bits))
                .collect();
            let mut incoming = new_converter(&ready.info)?;
            let mut head = Vec::with_capacity(tail.len());
            let mut head_ended = false;
            while head.len() < tail.len() {
                converted.clear();
                let Some(converter) = &mut incoming else {
                    break;
                };
                match gapless::next_packet::<f32>(&mut ready, &mut float_samples, report) {
                    Some(samples) => {
                        converter.set_gain(ready.info.gain.unwrap_or(1.0));
                        converter.push(&samples, &mut converted)?;
                    }
                    None => {
                        converter.finish(&mut converted)?;
                        head_ended = true;
                    }
                }
                effects.process(&mut converted);
                head.extend_from_slice(&converted);
                if head_ended {
                    break;
                }
            }
            pending = gapless::crossfade(&tail, &head, channels)
                .into_iter()
                .map(f32::to_bits)
                .collect();
            cursor = 0;
            converter = incoming;
            let previous = std::mem::replace(&mut source, ready);
            // The next track starts where the fade starts.
            handoff = Some(gapless::Handoff {
                next,
                previous,
                boundary: submitted,
            });
            finished_decode = head_ended;
            flushed_resampler = false;
            state.eof.store(false, Release);
            continue;
        }
        if finished_decode && cursor == pending.len() {
            if handoff.is_none()
                && !state.drained.load(Acquire)
                && !flushed_resampler
                && let Some((next, ready)) = prepared.take()
            {
                // A continuous sinc filter still holds some of the preceding track.
                let boundary = if source.info.rate != output.rate {
                    converter
                        .as_ref()
                        .map_or(submitted, Converter::target_frames)
                } else {
                    submitted
                };
                let previous = std::mem::replace(&mut source, ready);
                handoff = Some(gapless::Handoff {
                    next,
                    previous,
                    boundary,
                });
                finished_decode = false;
                state.eof.store(false, Release);
                // Keep filling the same ring without advertising end-of-stream.
                continue;
            }
            state.eof.store(true, Release);
        }
        if state.eof.load(Relaxed) || capacity_frames * channels - producer.slots() >= warm_samples
        {
            state.ready.store(true, Release);
        }
        if state.drained.load(Acquire) {
            let since = tail_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= tail_time && !state.ended.swap(true, AcqRel) {
                repaint();
            }
        }
        if slots == 0 || (finished_decode && cursor == pending.len()) {
            thread::sleep(Duration::from_millis(5));
        }
    }
    Ok(())
}

#[derive(Default)]
struct PendingDevices(Mutex<Option<shared::Devices>>);

impl PendingDevices {
    fn publish(&self, devices: shared::Devices) {
        self.0
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .replace(devices);
    }

    fn take(&self) -> Option<shared::Devices> {
        self.0.lock().unwrap_or_else(|err| err.into_inner()).take()
    }
}

pub struct DeviceMonitor {
    pub devices: shared::Devices,
    pending: Arc<PendingDevices>,
    closed: Arc<AtomicBool>,
    wake: mpsc::SyncSender<()>,
}

/// Re-read the list this long after the first of a burst of device events,
/// so one plug-in that fires several events costs one read.
const DEVICE_SETTLE: Duration = Duration::from_millis(250);
/// Without device events the list is polled at this interval.
const DEVICE_POLL: Duration = Duration::from_millis(1500);
/// With device events, still re-read now and then to catch renames.
const DEVICE_SAFETY_NET: Duration = Duration::from_secs(30);

impl DeviceMonitor {
    pub fn new(ctx: &egui::Context) -> Result<Self, String> {
        let pending = Arc::new(PendingDevices::default());
        let latest = Arc::clone(&pending);
        let closed = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&closed);
        let ctx = ctx.clone();
        let (wake, woken) = mpsc::sync_channel(1);
        let events_wake = wake.clone();
        thread::Builder::new()
            .name("audio-devices".into())
            .spawn(move || {
                #[cfg(windows)]
                let events = device_events::DeviceEvents::register(events_wake).ok();
                #[cfg(not(windows))]
                let events: Option<()> = {
                    drop(events_wake);
                    None
                };
                let interval = if events.is_some() {
                    DEVICE_SAFETY_NET
                } else {
                    DEVICE_POLL
                };
                let mut sent = None;
                while !stop.load(Acquire) {
                    let timeout = match shared::devices() {
                        Ok(devices) => {
                            if sent.as_ref() != Some(&devices) {
                                // Replace stale snapshots even while the UI is minimized.
                                latest.publish(devices.clone());
                                sent = Some(devices);
                                ctx.request_repaint();
                            }
                            interval
                        }
                        Err(_) => DEVICE_POLL,
                    };
                    if woken.recv_timeout(timeout).is_ok() && !stop.load(Acquire) {
                        thread::sleep(DEVICE_SETTLE);
                        let _ = woken.try_recv();
                    }
                }
                // `events` unregisters from Windows when the thread ends here.
            })
            .map_err(|error| error.to_string())?;
        Ok(Self {
            devices: shared::Devices::default(),
            pending,
            closed,
            wake,
        })
    }

    pub fn refresh(&mut self) -> bool {
        let Some(devices) = self.pending.take() else {
            return false;
        };
        if self.devices == devices {
            return false;
        }
        self.devices = devices;
        true
    }
}

impl Drop for DeviceMonitor {
    fn drop(&mut self) {
        self.closed.store(true, Release);
        let _ = self.wake.try_send(());
    }
}

/// Wait for a gapless handoff, but never let a stuck gate hold a decoder worker
/// forever. Returns `false` only after the timeout; `None` means no handoff.
fn wait_for_gate(gate: Option<&AtomicBool>, timeout: Duration) -> bool {
    let Some(gate) = gate else {
        return true;
    };
    let started = Instant::now();
    while !gate.load(Acquire) {
        if started.elapsed() >= timeout {
            return false;
        }
        thread::sleep(Duration::from_millis(5));
    }
    true
}

#[cfg(test)]
mod gate_tests {
    use super::*;

    #[test]
    fn gate_timeout_does_not_hold_the_worker_forever() {
        let stalled = AtomicBool::new(false);
        let started = Instant::now();
        assert!(!wait_for_gate(Some(&stalled), Duration::from_millis(25)));
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(wait_for_gate(None, Duration::from_millis(25)));
        let open = AtomicBool::new(true);
        assert!(wait_for_gate(Some(&open), Duration::from_millis(25)));
    }
}

#[cfg(test)]
mod queue_tests {
    use super::*;

    fn next(path: &'static str, generation: u64) -> Next {
        Next {
            path: path.into(),
            target: NextTarget::Playlist(generation as usize),
            generation,
            crossfade: None,
        }
    }

    #[test]
    fn queue_changes_are_observed_once_without_polling_the_mutex() {
        let state = RenderState::new(Duration::ZERO, 1.0, false);
        let mut seen = u64::MAX;
        assert_eq!(state.changed_next(&mut seen), Some(None));
        assert_eq!(state.changed_next(&mut seen), None);

        let first = next("a.wav", 1);
        state.set_next(Some(first.clone()));
        assert_eq!(state.changed_next(&mut seen), Some(Some(first.clone())));
        assert_eq!(state.changed_next(&mut seen), None);

        // An identical re-queue must not dirty the decoder's cache.
        state.set_next(Some(first));
        assert_eq!(state.changed_next(&mut seen), None);

        let second = next("b.wav", 2);
        state.set_next(Some(second.clone()));
        assert_eq!(state.changed_next(&mut seen), Some(Some(second)));
        assert_eq!(state.changed_next(&mut seen), None);

        state.set_next(None);
        assert_eq!(state.changed_next(&mut seen), Some(None));
        assert_eq!(state.changed_next(&mut seen), None);
    }
}
