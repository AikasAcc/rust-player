//! A pretend output device for tests. Every test build plays through it
//! instead of WASAPI or ASIO, so tests never make a sound on the listener's
//! PC. It keeps the words the player sends, which lets tests check bit-perfect
//! output such as DoP without a DAC.

use rtrb::Consumer;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{
            AtomicBool,
            Ordering::{Acquire, Relaxed, Release},
        },
    },
    time::Duration,
};

use super::{Backend, OutputFormat, OutputMode, OutputOptions, RenderState, decoder::SourceFormat};

/// At most this many words are kept per playback.
const KEEP: usize = 4_000_000;

/// What the pretend device can do and what it received last.
#[derive(Default)]
pub struct Device {
    /// Takes the source format unchanged in Exclusive and ASIO mode, like a
    /// DAC that can play the file bit-perfectly.
    pub bit_perfect: AtomicBool,
    pub last: Mutex<Option<Arc<Recording>>>,
}

#[derive(Default)]
pub struct Recording {
    pub format: Mutex<Option<OutputFormat>>,
    /// The raw ring words: canonical integers when `direct`, else f32 bits.
    pub words: Mutex<Vec<u32>>,
}

pub static DEVICE: std::sync::LazyLock<Device> = std::sync::LazyLock::new(Device::default);

pub struct Capture {
    output: OutputFormat,
    recording: Arc<Recording>,
}

impl Capture {
    pub fn open(info: &SourceFormat, options: OutputOptions) -> Self {
        let exclusive = matches!(options.mode, OutputMode::Exclusive | OutputMode::Asio);
        let direct = (DEVICE.bit_perfect.load(Relaxed)
            && exclusive
            && !options.software_gain
            && !options.replay_gain.enabled()
            && !options.effects_requested)
            .then_some(info.kind);
        let output = OutputFormat {
            id: "test-capture".into(),
            device: "Test capture".into(),
            rate: info.rate,
            channels: info.channels,
            sample: if direct.is_some() { "i32" } else { "f32" }.into(),
            buffer_frames: None,
            dither: false,
            mode: if exclusive {
                options.mode
            } else {
                OutputMode::Shared
            },
            direct,
            software_gain: !exclusive || options.software_gain,
            transition_fades: options.mode == OutputMode::Exclusive && options.transition_fades,
            effects: Default::default(),
        };
        let recording = Arc::new(Recording::default());
        *recording.format.lock().unwrap() = Some(output.clone());
        *DEVICE
            .last
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::clone(&recording));
        Self { output, recording }
    }
}

/// Stops the reading thread when playback ends.
pub struct Stream(Arc<AtomicBool>);

impl Drop for Stream {
    fn drop(&mut self) {
        self.0.store(true, Relaxed);
    }
}

impl Backend for Capture {
    type Stream = Stream;

    fn format(&self) -> &OutputFormat {
        &self.output
    }

    fn start(
        self,
        mut consumer: Consumer<u32>,
        state: Arc<RenderState>,
    ) -> Result<(Stream, Option<u32>), String> {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let channels = usize::from(self.output.channels);
        // 10 ms of audio every 2 ms: five times real time.
        let period = (self.output.rate as usize / 100).max(1) * channels;
        let recording = self.recording;
        std::thread::spawn(move || {
            while !stopped.load(Relaxed) {
                std::thread::sleep(Duration::from_millis(2));
                if state.drain.load(Acquire) {
                    let pending = consumer.slots();
                    if let Ok(chunk) = consumer.read_chunk(pending) {
                        chunk.commit_all();
                    }
                    state.drain.store(false, Release);
                }
                if !state.ready.load(Acquire) || state.paused.load(Relaxed) {
                    state.running.store(false, Release);
                    continue;
                }
                state.running.store(true, Release);
                let eof = state.eof.load(Acquire);
                let count = period.min(consumer.slots()) / channels * channels;
                if let Ok(chunk) = consumer.read_chunk(count) {
                    let (head, tail) = chunk.as_slices();
                    let mut words = recording.words.lock().unwrap();
                    let room = KEEP.saturating_sub(words.len());
                    words.extend(head.iter().chain(tail).take(room));
                    drop(words);
                    chunk.commit_all();
                }
                let frames = (count / channels) as u64;
                state.listened_frames.fetch_add(frames, Relaxed);
                state.frames.fetch_add(frames, Release);
                if eof && consumer.is_empty() {
                    state.drained.store(true, Release);
                }
            }
            state.running.store(false, Release);
        });
        Ok((Stream(stop), Some(period as u32 / channels as u32)))
    }
}
