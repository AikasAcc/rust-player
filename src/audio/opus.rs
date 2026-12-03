//! Opus playback. Symphonia 0.5 demuxes Ogg Opus (and Matroska `A_OPUS`) but
//! has no Opus decoder; `symphonia-opus` is a pure-Rust decoder written for
//! Symphonia 0.6. This adapter feeds 0.5 packets into it and hands back a 0.5
//! buffer, applying the demuxer's gapless trim (pre-skip and end padding) the
//! way Symphonia 0.5's own decoders do.
//!
//! Symphonia 0.5's Ogg reader reports the Opus pre-skip as the codec delay
//! but does not trim it, so the decoder drops it from the first packets and
//! `decoder.rs` shifts seek targets and the duration by the same amount.

use std::sync::OnceLock;
use symphonia::core::{
    audio::{AsAudioBufferRef, AudioBuffer, AudioBufferRef, Channels, Signal, SignalSpec},
    codecs::{
        CODEC_TYPE_OPUS, CodecDescriptor, CodecParameters, CodecRegistry, Decoder, DecoderOptions,
        FinalizeResult,
    },
    errors::{Error, Result},
    formats::Packet,
    support_codec,
};
use symphonia_core_06::{
    codecs::audio::{AudioCodecParameters, AudioDecoder, AudioDecoderOptions, well_known},
    packet::PacketRef,
    units::{Duration, Timestamp},
};

/// Opus always decodes at 48 kHz; one packet holds at most 120 ms.
const RATE: u32 = 48_000;
const MAX_FRAMES: u64 = 5_760;

/// Symphonia's codecs plus Opus. Use this instead of `get_codecs()`.
pub fn codecs() -> &'static CodecRegistry {
    static CODECS: OnceLock<CodecRegistry> = OnceLock::new();
    CODECS.get_or_init(|| {
        let mut registry = CodecRegistry::new();
        symphonia::default::register_enabled_codecs(&mut registry);
        registry.register_all::<OpusDecoder>();
        registry
    })
}

pub struct OpusDecoder {
    inner: symphonia_opus::OpusDecoder,
    params: CodecParameters,
    buffer: AudioBuffer<f32>,
    interleaved: Vec<f32>,
    /// Pre-skip frames still to drop at the start of the stream. A seek
    /// resets it to zero; `decoder.rs` then accounts for the offset.
    pre_skip: usize,
}

impl Decoder for OpusDecoder {
    fn try_new(params: &CodecParameters, _options: &DecoderOptions) -> Result<Self> {
        let header = params
            .extra_data
            .clone()
            .ok_or(Error::Unsupported("opus: missing OpusHead"))?;
        // Matroska leaves the layout and delay unset; OpusHead has both.
        let channels = params
            .channels
            .or_else(|| head_channels(&header))
            .ok_or(Error::Unsupported("opus: missing channel layout"))?;
        let pre_skip = params
            .delay
            .or_else(|| Some(u16::from_le_bytes([*header.get(10)?, *header.get(11)?]).into()))
            .unwrap_or(0);
        let mut modern = AudioCodecParameters::new();
        modern
            .for_codec(well_known::CODEC_ID_OPUS)
            .with_sample_rate(RATE)
            .with_extra_data(header);
        let inner = symphonia_opus::OpusDecoder::try_new(&modern, &AudioDecoderOptions::default())
            .map_err(|_| Error::Unsupported("opus: unsupported stream"))?;
        Ok(Self {
            inner,
            params: params.clone(),
            buffer: AudioBuffer::new(MAX_FRAMES, SignalSpec::new(RATE, channels)),
            interleaved: Vec::new(),
            pre_skip: pre_skip as usize,
        })
    }

    fn supported_codecs() -> &'static [CodecDescriptor] {
        &[support_codec!(CODEC_TYPE_OPUS, "opus", "Opus")]
    }

    fn reset(&mut self) {
        self.inner.reset();
        self.buffer.clear();
        self.pre_skip = 0;
    }

    fn codec_params(&self) -> &CodecParameters {
        &self.params
    }

    fn decode(&mut self, packet: &Packet) -> Result<AudioBufferRef<'_>> {
        let input = PacketRef::new(0, Timestamp::new(0), Duration::new(0), &packet.data);
        let decoded = self
            .inner
            .decode_ref(&input)
            .map_err(|_| Error::DecodeError("opus: invalid packet"))?;
        let frames = decoded.frames();
        decoded.copy_to_vec_interleaved(&mut self.interleaved);
        let channels = self.buffer.spec().channels.count();
        if frames as u64 > MAX_FRAMES || self.interleaved.len() != frames * channels {
            return Err(Error::DecodeError("opus: unexpected packet layout"));
        }
        self.buffer.clear();
        self.buffer.render_reserved(Some(frames));
        for channel in 0..channels {
            let plane = self.buffer.chan_mut(channel);
            for (frame, sample) in plane.iter_mut().enumerate() {
                *sample = self.interleaved[frame * channels + channel];
            }
        }
        let end = (packet.trim_end() as usize).min(frames);
        let start = (packet.trim_start() as usize + self.pre_skip).min(frames - end);
        self.pre_skip = self.pre_skip.saturating_sub(frames - end);
        self.buffer.trim(start, end);
        Ok(self.buffer.as_audio_buffer_ref())
    }

    fn finalize(&mut self) -> FinalizeResult {
        FinalizeResult::default()
    }

    fn last_decoded(&self) -> AudioBufferRef<'_> {
        self.buffer.as_audio_buffer_ref()
    }
}

/// Channel count from an OpusHead packet, as the first `n` speaker bits.
fn head_channels(header: &[u8]) -> Option<Channels> {
    let count = u32::from(*header.get(9)?);
    if !header.starts_with(b"OpusHead") || !(1..=8).contains(&count) {
        return None;
    }
    Channels::from_bits((1 << count) - 1)
}

#[cfg(test)]
mod tests {
    use super::super::decoder::Source;
    use std::time::Duration;

    /// One second of a 440 Hz stereo sine, encoded with libopus at 64 kbit/s.
    const SINE: &[u8] = include_bytes!("testdata/sine-1s.opus");

    fn fixture() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sine.opus");
        std::fs::write(&path, SINE).unwrap();
        (dir, path)
    }

    fn decode_all(source: &mut Source) -> Vec<f32> {
        let mut scratch = None;
        let mut samples = Vec::new();
        while let Some(chunk) = source.next::<f32>(&mut scratch).unwrap() {
            samples.extend_from_slice(&chunk);
        }
        samples
    }

    #[test]
    fn opus_decodes_gaplessly_to_its_exact_length() {
        let (_dir, path) = fixture();
        let mut source = Source::open(&path).unwrap();
        assert_eq!(source.info.codec, "opus");
        assert_eq!((source.info.rate, source.info.channels), (48_000, 2));
        let samples = decode_all(&mut source);
        // Pre-skip and end padding are trimmed: exactly one second remains.
        assert_eq!(samples.len(), 48_000 * 2);
        let peak = samples.iter().fold(0.0_f32, |peak, s| peak.max(s.abs()));
        // ffmpeg's sine source peaks at 1/8; ffmpeg decodes this file to -20.9 dB.
        assert!((0.08..0.1).contains(&peak), "peak {peak}");
        let duration = source.duration.unwrap();
        assert!(duration.abs_diff(Duration::from_secs(1)) < Duration::from_millis(1));
    }

    #[test]
    fn opus_in_webm_plays() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sine.webm");
        std::fs::write(&path, include_bytes!("testdata/sine-1s.webm")).unwrap();
        let mut source = Source::open(&path).unwrap();
        assert_eq!(source.info.codec, "opus");
        let frames = decode_all(&mut source).len() / 2;
        // Matroska stores no end padding, so only the pre-skip is trimmed.
        assert!((48_000..=48_960).contains(&frames), "{frames} frames");
    }

    #[test]
    fn opus_seeks_to_the_requested_position() {
        let (_dir, path) = fixture();
        let mut source = Source::open(&path).unwrap();
        source.seek(Duration::from_millis(500)).unwrap();
        let remaining = decode_all(&mut source).len() / 2;
        assert!(
            remaining.abs_diff(24_000) <= 960,
            "{remaining} frames after seeking to 0.5 s"
        );
    }
}
