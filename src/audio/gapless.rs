use std::{borrow::Cow, path::PathBuf, time::Duration};
use symphonia::core::{audio::SampleBuffer, conv::ConvertibleSample};

use super::{
    Event,
    decoder::{Source, SourceFormat},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Next {
    pub path: PathBuf,
    pub target: NextTarget,
    pub generation: u64,
    /// Overlap with the end of the current track. `None` keeps the
    /// transition gapless.
    pub crossfade: Option<Duration>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NextTarget {
    Playlist(usize),
    Queue(u64, crate::Track),
    Repeat(crate::Track),
}

pub struct Transition {
    pub next: Next,
    pub source: SourceFormat,
    pub duration: Option<Duration>,
    pub listened_at_boundary: Duration,
}

pub(super) struct Handoff {
    pub next: Next,
    pub previous: Source,
    pub boundary: u64,
}

/// Equal-power crossfade of `tail` (the end of one track) into `head` (the
/// start of the next), both interleaved with `channels` channels. The result
/// is as long as the longer of the two; the overlap is `tail`'s length.
pub(super) fn crossfade(tail: &[f32], head: &[f32], channels: usize) -> Vec<f32> {
    let frames = tail.len() / channels.max(1);
    let mut mixed = Vec::with_capacity(tail.len().max(head.len()));
    for (frame, samples) in tail.chunks_exact(channels.max(1)).enumerate() {
        let angle = (frame as f32 + 0.5) / frames as f32 * std::f32::consts::FRAC_PI_2;
        let (rise, fall) = angle.sin_cos();
        for (channel, sample) in samples.iter().enumerate() {
            let incoming = head.get(frame * channels + channel).copied().unwrap_or(0.0);
            mixed.push(sample * fall + incoming * rise);
        }
    }
    mixed.extend_from_slice(head.get(mixed.len()..).unwrap_or_default());
    mixed
}

pub(super) fn compatible(current: &SourceFormat, next: &SourceFormat) -> bool {
    current.rate == next.rate && current.mask == next.mask && current.kind == next.kind
}

pub(super) fn next_packet<'a, T: ConvertibleSample>(
    source: &mut Source,
    scratch: &'a mut Option<SampleBuffer<T>>,
    report: &impl Fn(Event),
) -> Option<Cow<'a, [T]>> {
    match source.next(scratch) {
        Ok(samples) => samples,
        Err(error) => {
            report(Event::Error(format!("Could not decode audio: {error}")));
            None
        }
    }
}
