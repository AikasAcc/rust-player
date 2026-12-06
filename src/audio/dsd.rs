//! DSF/DFF playback as a separate source path.
//!
//! A PCM-only output cannot carry DSD bit-perfectly, so the 1-bit stream is
//! decimated to floats by `dsd-pcm` (linear-phase FIR cascade, 88.2/96 kHz
//! for DSD64/48 kHz-family files). `dsd-reader` normalises both containers to
//! MSB-first interleaved bytes. Seeking rebuilds the reader and resets the
//! filter state, because the decimator has no random-access API.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use dsd_pcm::Decimator;
use dsd_reader::{DSD_64_RATE, DsdIter, DsdReader};
use id3::TagLike;
use symphonia::core::conv::ConvertibleSample;

use super::decoder::{SampleKind, SourceFormat, frames_for};

/// Where DSD bytes come from: a DSF/DFF file, or a track of an SACD image.
#[derive(Clone, Debug)]
pub(crate) enum Origin {
    File(PathBuf),
    Iso(PathBuf, u32),
}

enum Blocks {
    File(DsdIter),
    Iso(Box<crate::sacd::TrackReader>),
}

/// Interleaved MSB-first DSD bytes from either origin.
struct Stream {
    origin: Origin,
    blocks: Blocks,
    out_block: u32,
    channels: usize,
}

fn open_container(path: &Path) -> Result<(DsdReader, u32, usize, Option<Duration>), String> {
    let reader =
        DsdReader::from_container(path.to_path_buf()).map_err(|error| error.to_string())?;
    // `dsd_rate()` is the DSD64 multiplier (1, 2, 4, 8), not Hz.
    let rate = u32::try_from(reader.dsd_rate())
        .ok()
        .and_then(|multiplier| multiplier.checked_mul(DSD_64_RATE))
        .ok_or_else(|| "Unsupported DSD rate".to_string())?;
    let channels = reader.channels_num();
    if rate == 0 || !(1..=32).contains(&channels) {
        return Err("Unsupported DSD stream format".into());
    }
    // `audio_length()` counts the bytes of all channels; each byte holds
    // eight one-bit samples of one channel.
    let bytes = reader.audio_length();
    let duration =
        Duration::try_from_secs_f64(bytes as f64 * 8.0 / (channels as f64 * rate as f64))
            .ok()
            .filter(|duration| !duration.is_zero());
    Ok((reader, rate, channels, duration))
}

fn iterator(reader: &DsdReader, out_block: u32) -> Result<DsdIter, String> {
    // `out_lsbf = false` gives MSB-first bytes, the decimator's default order.
    reader
        .interl_iter(false, Some(out_block))
        .map_err(|error| error.to_string())
}

impl Stream {
    /// The stream, its DSD rate in Hz and its duration.
    fn open(origin: &Origin) -> Result<(Self, u32, Option<Duration>), String> {
        match origin {
            Origin::File(path) => {
                let (reader, rate, channels, duration) = open_container(path)?;
                let input_block = reader.block_size().max(1);
                // A smaller output block keeps seeks fine-grained; it must
                // divide the container's block size exactly.
                let out_block = [4096, 2048, 1024, 512, 256, 128, 64, 32, 16, 8, 4, 2, 1]
                    .into_iter()
                    .find(|&size| size <= input_block && input_block % size == 0)
                    .unwrap_or(1);
                let iter = iterator(&reader, out_block)?;
                Ok((
                    Self {
                        origin: origin.clone(),
                        blocks: Blocks::File(iter),
                        out_block,
                        channels,
                    },
                    rate,
                    duration,
                ))
            }
            Origin::Iso(path, number) => {
                let (reader, duration) = crate::sacd::TrackReader::open(path, *number)?;
                let channels = reader.channels();
                Ok((
                    Self {
                        origin: origin.clone(),
                        blocks: Blocks::Iso(Box::new(reader)),
                        out_block: 1,
                        channels,
                    },
                    crate::sacd::RATE,
                    Some(duration),
                ))
            }
        }
    }

    /// The next bytes; empty when a block held none, `None` at the end.
    fn next(&mut self) -> Result<Option<Vec<u8>>, String> {
        match &mut self.blocks {
            Blocks::File(iter) => Ok(iter.next().map(|(_, buffers)| {
                buffers
                    .into_iter()
                    .next()
                    .map(Vec::from)
                    .unwrap_or_default()
            })),
            Blocks::Iso(reader) => reader.next_block(),
        }
    }

    /// Moves to `bytes_per_channel` into the track. A file moves to the
    /// block before and returns that block and how many bytes per channel
    /// of it to drop; an SACD track moves exactly.
    fn seek(&mut self, bytes_per_channel: u64) -> Result<Option<(Vec<u8>, usize)>, String> {
        let path = match (&mut self.blocks, &self.origin) {
            (Blocks::Iso(reader), _) => {
                reader.seek(bytes_per_channel)?;
                return Ok(None);
            }
            (Blocks::File(_), Origin::File(path)) => path.clone(),
            (Blocks::File(_), Origin::Iso(..)) => unreachable!("an SACD track is read as Iso"),
        };
        let block = u64::from(self.out_block);
        let skip = bytes_per_channel / block;
        let remainder = (bytes_per_channel % block) as usize;
        let (reader, _, _, _) = open_container(&path)?;
        let mut iter = iterator(&reader, self.out_block)?;
        for _ in 0..skip {
            if iter.next().is_none() {
                break;
            }
        }
        self.blocks = Blocks::File(iter);
        if remainder > 0
            && let Some(bytes) = self.next()?
            && !bytes.is_empty()
        {
            return Ok(Some((bytes, remainder)));
        }
        Ok(None)
    }
}

pub(super) struct DsdSource {
    stream: Stream,
    decimator: Decimator,
    channels: usize,
    pending: Vec<f64>,
    decoded: Vec<f64>,
    drained: bool,
}

impl DsdSource {
    pub(super) fn open(
        path: &Path,
        gain: Option<f32>,
    ) -> Result<(Self, SourceFormat, Option<Duration>), String> {
        Self::open_origin(Origin::File(path.to_path_buf()), gain)
    }

    pub(super) fn open_origin(
        origin: Origin,
        gain: Option<f32>,
    ) -> Result<(Self, SourceFormat, Option<Duration>), String> {
        let (stream, rate, duration) = Stream::open(&origin)?;
        let channels = stream.channels;
        let decimator = Decimator::new(rate, channels).map_err(|error| error.to_string())?;
        let mask = if channels >= 32 {
            u32::MAX
        } else {
            (1u32 << channels) - 1
        };
        let info = SourceFormat {
            codec: "DSD→PCM",
            rate: decimator.output_rate(),
            channels: channels as u16,
            mask,
            bits: None,
            kind: SampleKind::Float32,
            gain,
        };
        Ok((
            Self {
                stream,
                decimator,
                channels,
                pending: Vec::new(),
                decoded: Vec::new(),
                drained: false,
            },
            info,
            duration,
        ))
    }

    fn convert(&mut self, bytes: &[u8]) -> Result<(), String> {
        if bytes.is_empty() {
            return Ok(());
        }
        self.decoded.clear();
        self.decimator
            .process_interleaved(bytes, &mut self.decoded)
            .map_err(|error| error.to_string())?;
        self.pending.append(&mut self.decoded);
        Ok(())
    }

    pub(super) fn next<T: ConvertibleSample>(&mut self) -> Result<Option<Vec<T>>, String> {
        while self.pending.is_empty() {
            if self.drained {
                return Ok(None);
            }
            let Some(bytes) = self.stream.next()? else {
                self.decoded.clear();
                self.decimator.finish(&mut self.decoded);
                self.pending.append(&mut self.decoded);
                self.drained = true;
                break;
            };
            self.convert(&bytes)?;
        }
        Ok(Some(
            std::mem::take(&mut self.pending)
                .into_iter()
                .map(T::from_sample)
                .collect(),
        ))
    }

    pub(super) fn seek(&mut self, position: Duration) -> Result<(), String> {
        let frames = frames_for(position, self.decimator.output_rate());
        let factor = u64::from(self.decimator.factor());
        let bytes_per_channel = frames.saturating_mul(factor) / 8;
        let first = self.stream.seek(bytes_per_channel)?;
        self.decimator.reset();
        self.pending.clear();
        self.decoded.clear();
        self.drained = false;
        if let Some((bytes, remainder)) = first {
            self.convert(&bytes)?;
            let drop_frames = remainder as u64 * 8 / factor;
            if let Ok(drop) = usize::try_from(drop_frames.saturating_mul(self.channels as u64)) {
                self.pending.drain(..drop.min(self.pending.len()));
            }
        }
        Ok(())
    }
}

/// The codec name of a DoP source. Its samples must reach the DAC unchanged.
pub const DOP: &str = "DoP";

/// DSD over PCM (DoP 1.1): every 24-bit sample carries 16 DSD bits of one
/// channel under a marker byte that alternates between 0x05 and 0xFA, at a
/// sixteenth of the DSD rate. A DAC that knows DoP turns it back into DSD;
/// any change to the samples on the way turns it into noise, so this source
/// is only used for untouched (bit-perfect) Exclusive or ASIO output.
pub(super) struct DopSource {
    stream: Stream,
    channels: usize,
    /// Interleaved bytes not yet packed (less than one DoP frame).
    carry: Vec<u8>,
    /// The marker of the next frame: 0x05 when false, 0xFA when true.
    marker: bool,
    rate: u32,
    drained: bool,
}

/// Packs interleaved MSB-first DSD bytes (one byte per channel in turn)
/// into DoP frames, left-aligned in 32-bit samples. Leaves an incomplete
/// frame in `bytes`.
pub(super) fn pack_dop(
    bytes: &mut Vec<u8>,
    channels: usize,
    marker: &mut bool,
    out: &mut Vec<i32>,
) {
    let frame = channels * 2;
    let whole = bytes.len() / frame * frame;
    for chunk in bytes[..whole].chunks_exact(frame) {
        let mark: u32 = if *marker { 0xFA } else { 0x05 };
        for channel in 0..channels {
            let first = u32::from(chunk[channel]);
            let second = u32::from(chunk[channels + channel]);
            out.push(((mark << 24) | (first << 16) | (second << 8)) as i32);
        }
        *marker = !*marker;
    }
    bytes.drain(..whole);
}

impl DopSource {
    pub(super) fn open(path: &Path) -> Result<(Self, SourceFormat, Option<Duration>), String> {
        Self::open_origin(Origin::File(path.to_path_buf()))
    }

    pub(super) fn open_origin(
        origin: Origin,
    ) -> Result<(Self, SourceFormat, Option<Duration>), String> {
        let (stream, rate, duration) = Stream::open(&origin)?;
        let channels = stream.channels;
        let mask = if channels >= 32 {
            u32::MAX
        } else {
            (1u32 << channels) - 1
        };
        let info = SourceFormat {
            codec: DOP,
            rate: rate / 16,
            channels: channels as u16,
            mask,
            bits: Some(24),
            kind: SampleKind::Integer(24),
            gain: None,
        };
        Ok((
            Self {
                stream,
                channels,
                carry: Vec::new(),
                marker: false,
                rate,
                drained: false,
            },
            info,
            duration,
        ))
    }

    pub(super) fn origin(&self) -> &Origin {
        &self.stream.origin
    }

    pub(super) fn next<T: ConvertibleSample>(&mut self) -> Result<Option<Vec<T>>, String> {
        let mut out = Vec::new();
        while out.is_empty() {
            if self.drained {
                return Ok(None);
            }
            let Some(bytes) = self.stream.next()? else {
                self.drained = true;
                break;
            };
            self.carry.extend_from_slice(&bytes);
            pack_dop(&mut self.carry, self.channels, &mut self.marker, &mut out);
        }
        if out.is_empty() {
            return Ok(None);
        }
        Ok(Some(out.into_iter().map(T::from_sample).collect()))
    }

    pub(super) fn seek(&mut self, position: Duration) -> Result<(), String> {
        let frames = frames_for(position, self.rate / 16);
        let bytes_per_channel = frames.saturating_mul(2);
        let first = self.stream.seek(bytes_per_channel)?;
        self.carry.clear();
        self.drained = false;
        if let Some((bytes, remainder)) = first {
            let drop = (remainder * self.channels).min(bytes.len());
            self.carry.extend_from_slice(&bytes[drop..]);
        }
        Ok(())
    }
}

/// The ID3 fields we can show for DSF/DFF files, which lofty cannot probe.
#[derive(Default)]
pub struct DsdMetadata {
    pub title: Option<String>,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub genre: String,
    pub year: Option<u16>,
    pub disc: Option<u32>,
    pub number: Option<u32>,
}

pub fn metadata(path: &Path) -> Option<DsdMetadata> {
    let reader = DsdReader::from_container(path.to_path_buf()).ok()?;
    let tag = reader.tag().as_ref()?;
    let text = |value: Option<&str>| {
        value
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    let year = tag
        .year()
        .and_then(|year| u16::try_from(year).ok())
        .or_else(|| {
            tag.date_recorded()
                .and_then(|date| u16::try_from(date.year).ok())
        });
    Some(DsdMetadata {
        title: text(tag.title()),
        artist: text(tag.artist()).unwrap_or_default(),
        album: text(tag.album()).unwrap_or_default(),
        album_artist: text(tag.album_artist()).unwrap_or_default(),
        genre: tag
            .genre_parsed()
            .map(|genre| genre.trim().to_owned())
            .unwrap_or_default(),
        year: year.filter(|&year| year > 0),
        disc: tag.disc().filter(|&disc| disc > 0),
        number: tag.track().filter(|&track| track > 0),
    })
}

#[cfg(test)]
mod dop_tests {
    use super::*;

    #[test]
    fn packs_dsd_bytes_into_dop_frames_with_alternating_markers() {
        // Two channels: L bytes 0x11 0x22, R bytes 0x33 0x44, then half a frame.
        let mut bytes = vec![0x11, 0x33, 0x22, 0x44, 0x55, 0x66];
        let mut marker = false;
        let mut out = Vec::new();
        pack_dop(&mut bytes, 2, &mut marker, &mut out);
        assert_eq!(out, [0x0511_2200, 0x0533_4400]);
        assert_eq!(bytes, [0x55, 0x66]);
        bytes.extend_from_slice(&[0x77, 0x88]);
        pack_dop(&mut bytes, 2, &mut marker, &mut out);
        assert_eq!(out[2] as u32, 0xFA55_7700);
        assert_eq!(out[3] as u32, 0xFA66_8800);
        assert!(bytes.is_empty());
        // The low byte stays zero: valid 24-bit samples for direct output.
        assert!(out.iter().all(|sample| sample & 0xFF == 0));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::fs;

    fn frame(id: &[u8; 4], text: &str) -> Vec<u8> {
        let mut result = Vec::new();
        result.extend_from_slice(id);
        result.extend_from_slice(&((text.len() + 1) as u32).to_be_bytes());
        result.extend_from_slice(&[0, 0]);
        result.push(0); // UTF-8
        result.extend_from_slice(text.as_bytes());
        result
    }

    fn id3_tag() -> Vec<u8> {
        let mut frames = Vec::new();
        frames.extend(frame(b"TIT2", "DSD Title"));
        frames.extend(frame(b"TPE1", "DSD Artist"));
        frames.extend(frame(b"TALB", "DSD Album"));
        frames.extend(frame(b"TCON", "Jazz"));
        frames.extend(frame(b"TDRC", "1959"));
        let mut tag = Vec::from(b"ID3");
        tag.extend_from_slice(&[3, 0, 0]);
        let size = frames.len() as u32;
        tag.extend_from_slice(&[
            ((size >> 21) & 0x7f) as u8,
            ((size >> 14) & 0x7f) as u8,
            ((size >> 7) & 0x7f) as u8,
            (size & 0x7f) as u8,
        ]);
        tag.extend(frames);
        tag
    }

    /// Writes a silent DSF of about eight seconds for checks in the running
    /// player: `RP_FIXTURES=<folder> cargo test write_sample_files -- --ignored`.
    #[test]
    #[ignore = "Writes sample files into the folder in RP_FIXTURES"]
    fn write_sample_files_dsf() {
        let folder = std::path::PathBuf::from(std::env::var("RP_FIXTURES").unwrap());
        write_dsf(&folder.join("silence.dsf"), 700, None);
    }

    /// Minimal DSF: stereo DSD64, planar blocks of 4096 bytes, 0x69 silence.
    pub(crate) fn write_dsf(path: &Path, blocks: usize, tag: Option<&[u8]>) {
        let bytes_per_channel = blocks * 4096;
        let data = bytes_per_channel * 2;
        let tag_len = tag.map_or(0, <[u8]>::len);
        let metadata_offset = if tag.is_some() { 92 + data } else { 0 };
        let mut file = Vec::from(b"DSD ");
        file.extend_from_slice(&28u64.to_le_bytes());
        file.extend_from_slice(&((92 + data + tag_len) as u64).to_le_bytes());
        file.extend_from_slice(&(metadata_offset as u64).to_le_bytes());
        file.extend_from_slice(b"fmt ");
        file.extend_from_slice(&52u64.to_le_bytes());
        file.extend_from_slice(&1u32.to_le_bytes()); // version
        file.extend_from_slice(&0u32.to_le_bytes()); // DSD raw
        file.extend_from_slice(&2u32.to_le_bytes()); // stereo
        file.extend_from_slice(&2u32.to_le_bytes()); // channels
        file.extend_from_slice(&2_822_400u32.to_le_bytes());
        file.extend_from_slice(&1u32.to_le_bytes()); // LSB first
        file.extend_from_slice(&((bytes_per_channel * 8) as u64).to_le_bytes());
        file.extend_from_slice(&4096u32.to_le_bytes());
        file.extend_from_slice(&0u32.to_le_bytes());
        file.extend_from_slice(b"data");
        file.extend_from_slice(&((data + 12) as u64).to_le_bytes());
        file.extend(std::iter::repeat_n(0x69u8, data));
        if let Some(tag) = tag {
            file.extend_from_slice(tag);
        }
        fs::write(path, file).unwrap();
    }

    #[test]
    fn dsf_silence_decodes_to_float_pcm() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("silent.dsf");
        write_dsf(&path, 1, None);
        let (mut source, info, duration) = DsdSource::open(&path, None).unwrap();
        assert_eq!(info.rate, 88_200);
        assert_eq!(info.channels, 2);
        assert_eq!(info.kind, SampleKind::Float32);
        // 4096 bytes per channel are 32,768 one-bit samples at 2,822,400 Hz.
        let expected = 4096.0 * 8.0 / 2_822_400.0;
        let seconds = duration.unwrap().as_secs_f64();
        assert!((seconds - expected).abs() < 1e-6, "{seconds} s");
        let samples = source.next::<f32>().unwrap().expect("PCM block");
        // The first block loses the filter's group delay, so fewer than 1024
        // whole frames survive; later blocks and `finish` emit the rest.
        assert!(samples.len() >= 1400, "unexpected length {}", samples.len());
        assert!(
            samples
                .iter()
                .all(|sample| sample.is_finite() && sample.abs() < 0.05)
        );
        while source.next::<f32>().unwrap().is_some() {}
    }

    #[test]
    fn dsf_plays_as_dop_only_for_untouched_exclusive_output() {
        use super::super::{OutputMode, OutputOptions, decoder::Source};
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("dop.dsf");
        write_dsf(&path, 2, None);
        let options = OutputOptions {
            mode: OutputMode::Exclusive,
            dop: true,
            ..OutputOptions::default()
        };
        let mut source = Source::open_with_options(&path, options).unwrap();
        assert!(source.is_dop());
        assert_eq!(source.info.rate, 2_822_400 / 16);
        assert_eq!(source.info.kind, SampleKind::Integer(24));
        let mut scratch = None;
        let samples = source.next::<i32>(&mut scratch).unwrap().unwrap().to_vec();
        // 0x69 stored LSB-first is 0x96 MSB-first; markers alternate per frame.
        assert_eq!(samples[0] as u32, 0x0596_9600);
        assert_eq!(samples[1] as u32, 0x0596_9600);
        assert_eq!(samples[2] as u32, 0xFA96_9600);
        let mut frames = samples.len() / 2;
        while let Some(more) = source.next::<i32>(&mut scratch).unwrap() {
            frames += more.len() / 2;
        }
        // Two blocks of 4096 bytes per channel, two bytes per DoP frame.
        assert_eq!(frames, 4096);
        source
            .seek(Duration::from_secs_f64(2048.0 / 176_400.0))
            .unwrap();
        let rest = source.next::<i32>(&mut scratch).unwrap().unwrap().len();
        assert_eq!(rest, 2048 * 2);

        let pcm = source.into_pcm().unwrap();
        assert!(!pcm.is_dop());
        assert_eq!(pcm.info.kind, SampleKind::Float32);

        for blocked in [
            OutputOptions {
                software_gain: true,
                ..options
            },
            OutputOptions {
                transition_fades: true,
                ..options
            },
            OutputOptions {
                effects_requested: true,
                ..options
            },
            OutputOptions {
                mode: OutputMode::Shared,
                ..options
            },
            OutputOptions {
                dop: false,
                ..options
            },
        ] {
            assert!(!Source::open_with_options(&path, blocked).unwrap().is_dop());
        }
        let asio = OutputOptions {
            mode: OutputMode::Asio,
            transition_fades: true,
            ..options
        };
        // ASIO never fades; without ASIO in the build it plays through Shared.
        assert_eq!(
            Source::open_with_options(&path, asio).unwrap().is_dop(),
            super::super::ASIO_BUILT
        );
    }

    #[test]
    fn seeking_skips_dsd_blocks_before_decoding() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("long.dsf");
        write_dsf(&path, 4, None);
        let (mut source, _, _) = DsdSource::open(&path, None).unwrap();
        let first = source.next::<f32>().unwrap().expect("first block").len();
        source
            .seek(Duration::from_secs_f64(0.0058))
            .expect("seek into first block");
        let shifted = source
            .next::<f32>()
            .unwrap()
            .expect("block after seek")
            .len();
        assert!(
            shifted > 0 && shifted < first,
            "first={first}, shifted={shifted}"
        );
        source.seek(Duration::from_secs_f64(0.0232)).unwrap();
        let tail = source.next::<f32>().unwrap().expect("tail block").len();
        assert!(tail > 0, "first={first}, tail={tail}");
    }

    #[test]
    fn id3_tags_are_read_for_dsf_files() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("tagged.dsf");
        let tag = id3_tag();
        write_dsf(&path, 1, Some(&tag));
        let info = crate::library::TrackInfo::read(&path);
        assert_eq!(info.title, "DSD Title");
        assert_eq!(info.artist, "DSD Artist");
        assert_eq!(info.album, "DSD Album");
        assert_eq!(info.genre, "Jazz");
        assert_eq!(info.year, Some(1959));
        assert!(info.duration.is_some());
    }
}
