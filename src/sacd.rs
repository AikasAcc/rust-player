//! SACD images (`.iso`): the stereo area's tracks, read as DSD.
//!
//! An image is a list of 2048-byte sectors. The master TOC at sector 510
//! points to the area TOCs (stereo and multichannel). An area TOC is
//! followed by sectors that hold the track list (`SACDTRL1`: start sector
//! and length, `SACDTRL2`: start time and duration) and the track text
//! (`SACDTTxt`). Audio sectors carry packets; plain DSD packets put
//! together give the byte-interleaved, MSB-first DSD64 stream the DSD
//! decoder already plays.
//!
//! Written from the published structure of the format, without code from
//! other SACD readers. DST-compressed areas are refused with a clear
//! message: no DST decoder with a license that fits this project exists.
//!
//! Tracks are addressed like CUE tracks: `album.iso\3` is track 3.

use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::Duration,
};

const SECTOR: usize = 2048;
const MASTER_TOC: u64 = 510;
const MASTER_TEXT: u64 = 511;
/// DSD64: 2,822,400 one-bit samples per second and channel.
pub const RATE: u32 = 2_822_400;
/// SACD frames per second, as in its time codes.
const FRAMES_PER_SECOND: u32 = 75;
/// DSD bytes per channel in one frame (2,822,400 / 8 / 75).
const FRAME_BYTES: u64 = 4704;
const DATA_TYPE_AUDIO: u8 = 2;
/// Audio is handed out in blocks of about this many bytes.
const BLOCK: usize = 32 * 1024;

pub const DST_MESSAGE: &str = "This SACD image is DST-compressed. Rust Player can only play \
     SACD images with plain DSD: there is no DST decoder with a license it can use.";

pub fn is_iso(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("iso"))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    pub number: u32,
    pub title: String,
    pub performer: String,
    /// First sector and number of sectors.
    pub start: u32,
    pub length: u32,
    /// Start and length in SACD frames (1/75 s).
    pub start_frame: u32,
    pub frames: u32,
}

impl Track {
    pub fn duration(&self) -> Duration {
        Duration::from_secs_f64(f64::from(self.frames) / f64::from(FRAMES_PER_SECOND))
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Disc {
    pub album: String,
    pub artist: String,
    pub channels: usize,
    /// The area is DST-compressed; its tracks cannot be played.
    pub dst: bool,
    pub tracks: Vec<Track>,
}

fn u16_at(data: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([data[at], data[at + 1]])
}

fn u32_at(data: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
}

fn read_sector(file: &mut File, sector: u64, buffer: &mut [u8; SECTOR]) -> Result<(), String> {
    file.seek(SeekFrom::Start(sector * SECTOR as u64))
        .and_then(|_| file.read_exact(buffer))
        .map_err(|_| "The SACD image is shorter than its table of contents says".to_owned())
}

/// A NUL-terminated text at `at` in `data`, in the area's character set.
fn text_at(data: &[u8], at: usize, charset: u8) -> String {
    let Some(rest) = data.get(at..) else {
        return String::new();
    };
    let bytes = &rest[..rest
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(rest.len())];
    let text = match charset & 7 {
        3 => encoding_rs::SHIFT_JIS.decode(bytes).0.into_owned(),
        4 => encoding_rs::EUC_KR.decode(bytes).0.into_owned(),
        5 => encoding_rs::GBK.decode(bytes).0.into_owned(),
        6 => encoding_rs::BIG5.decode(bytes).0.into_owned(),
        // ISO 646 and ISO 8859-1.
        _ => bytes.iter().map(|&byte| char::from(byte)).collect(),
    };
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_owned()
}

/// Title and performer of each track from a `SACDTTxt` sector.
fn track_texts(sector: &[u8], count: usize, charset: u8) -> Vec<(String, String)> {
    let mut texts = vec![(String::new(), String::new()); count];
    for (index, text) in texts.iter_mut().enumerate() {
        let position = usize::from(u16_at(sector, 8 + index * 2));
        if position == 0 || position >= sector.len() {
            continue;
        }
        let items = sector[position];
        let mut at = position + 4;
        for _ in 0..items {
            let Some(&kind) = sector.get(at) else {
                break;
            };
            at += 2;
            let value = text_at(sector, at, charset);
            match kind {
                0x01 => text.0 = value,
                0x02 => text.1 = value,
                _ => {}
            }
            // Past the text and the zeros that pad it.
            while sector.get(at).is_some_and(|&byte| byte != 0) {
                at += 1;
            }
            while sector.get(at) == Some(&0) {
                at += 1;
            }
        }
    }
    texts
}

/// Reads the table of contents of the stereo area, or of the multichannel
/// area on a disc without one.
pub fn read(path: &Path) -> Result<Disc, String> {
    let mut file =
        File::open(path).map_err(|error| format!("Could not open the image: {error}"))?;
    let mut sector = [0; SECTOR];
    read_sector(&mut file, MASTER_TOC, &mut sector).map_err(|_| "Not an SACD image")?;
    if &sector[..8] != b"SACDMTOC" {
        return Err("Not an SACD image".into());
    }
    let (stereo, multichannel) = (u32_at(&sector, 64), u32_at(&sector, 72));
    let master_charset = sector[136 + 2];
    let area = if stereo != 0 { stereo } else { multichannel };
    if area == 0 {
        return Err("The SACD image has no audio area".into());
    }
    let mut disc = Disc::default();
    if read_sector(&mut file, MASTER_TEXT, &mut sector).is_ok() && &sector[..8] == b"SACDText" {
        disc.album = text_at(&sector, usize::from(u16_at(&sector, 16)), master_charset);
        disc.artist = text_at(&sector, usize::from(u16_at(&sector, 18)), master_charset);
    }

    read_sector(&mut file, u64::from(area), &mut sector)?;
    if &sector[..8] != b"TWOCHTOC" && &sector[..8] != b"MULCHTOC" {
        return Err("The SACD image's audio area is damaged".into());
    }
    let size = u64::from(u16_at(&sector, 10)).clamp(1, 64);
    disc.dst = sector[21] & 0x0f == 0;
    disc.channels = usize::from(sector[32]);
    let count = usize::from(sector[69]).min(99);
    let charset = sector[88 + 2];
    if !(1..=6).contains(&disc.channels) || count == 0 {
        return Err("The SACD image's audio area is damaged".into());
    }

    let mut tracks: Vec<Track> = (0..count)
        .map(|index| Track {
            number: index as u32 + 1,
            ..Track::default()
        })
        .collect();
    let (mut sectors, mut times, mut texts) = (false, false, false);
    for offset in 1..size {
        read_sector(&mut file, u64::from(area) + offset, &mut sector)?;
        match &sector[..8] {
            b"SACDTRL1" => {
                for (index, track) in tracks.iter_mut().enumerate() {
                    track.start = u32_at(&sector, 8 + index * 4);
                    track.length = u32_at(&sector, 1028 + index * 4);
                }
                sectors = true;
            }
            b"SACDTRL2" => {
                let frames = |at: usize| {
                    u32::from(sector[at]) * 60 * FRAMES_PER_SECOND
                        + u32::from(sector[at + 1]) * FRAMES_PER_SECOND
                        + u32::from(sector[at + 2])
                };
                for (index, track) in tracks.iter_mut().enumerate() {
                    track.start_frame = frames(8 + index * 4);
                    track.frames = frames(1028 + index * 4);
                }
                times = true;
            }
            // Only the first language's text.
            b"SACDTTxt" if !texts => {
                for (track, (title, performer)) in
                    tracks.iter_mut().zip(track_texts(&sector, count, charset))
                {
                    track.title = title;
                    track.performer = performer;
                }
                texts = true;
            }
            _ => {}
        }
    }
    if !sectors || !times {
        return Err("The SACD image has no track list".into());
    }
    for track in &mut tracks {
        if track.title.is_empty() {
            track.title = format!("Track {}", track.number);
        }
        if track.performer.is_empty() {
            track.performer = disc.artist.clone();
        }
    }
    disc.tracks = tracks;
    Ok(disc)
}

/// The playlist entries of an image: one per track.
pub fn entries(path: &Path) -> Result<Vec<PathBuf>, String> {
    Ok(read(path)?
        .tracks
        .iter()
        .map(|track| path.join(track.number.to_string()))
        .collect())
}

/// What one audio sector holds.
#[derive(Default)]
struct Sector {
    audio: Vec<u8>,
    /// Where frames start in `audio`, with their time code in frames.
    frames: Vec<(usize, u32)>,
}

fn parse_sector(data: &[u8; SECTOR]) -> Result<Sector, String> {
    let header = data[0];
    if header & 1 != 0 {
        return Err(DST_MESSAGE.into());
    }
    let frame_count = usize::from((header >> 2) & 7);
    let packet_count = usize::from(header >> 5);
    let mut at = 1;
    let packets: Vec<(bool, u8, usize)> = (0..packet_count)
        .map(|index| {
            let (first, second) = (data[at + index * 2], data[at + index * 2 + 1]);
            (
                first >> 7 == 1,
                (first >> 3) & 7,
                usize::from(first & 7) << 8 | usize::from(second),
            )
        })
        .collect();
    at += packet_count * 2;
    let times: Vec<u32> = (0..frame_count)
        .map(|index| {
            let time = &data[at + index * 3..at + index * 3 + 3];
            u32::from(time[0]) * 60 * FRAMES_PER_SECOND
                + u32::from(time[1]) * FRAMES_PER_SECOND
                + u32::from(time[2])
        })
        .collect();
    at += frame_count * 3;
    let mut sector = Sector::default();
    let mut times = times.into_iter();
    for (frame_start, kind, length) in packets {
        let packet = data
            .get(at..at + length)
            .ok_or("The SACD image has a damaged audio sector")?;
        at += length;
        if kind != DATA_TYPE_AUDIO {
            continue;
        }
        if frame_start && let Some(time) = times.next() {
            sector.frames.push((sector.audio.len(), time));
        }
        sector.audio.extend_from_slice(packet);
    }
    Ok(sector)
}

/// The DSD bytes of one track, byte-interleaved and MSB first.
pub struct TrackReader {
    file: File,
    track: Track,
    channels: usize,
    next: u32,
    end: u32,
    carry: Vec<u8>,
    /// Bytes still to drop after a seek.
    skip: u64,
}

impl TrackReader {
    pub fn open(path: &Path, number: u32) -> Result<(Self, Duration), String> {
        let disc = read(path)?;
        if disc.dst {
            return Err(DST_MESSAGE.into());
        }
        let track = disc
            .tracks
            .into_iter()
            .find(|track| track.number == number)
            .ok_or_else(|| format!("The SACD image has no track {number}"))?;
        let file =
            File::open(path).map_err(|error| format!("Could not open the image: {error}"))?;
        let duration = track.duration();
        Ok((
            Self {
                file,
                next: track.start,
                end: track.start.saturating_add(track.length),
                track,
                channels: disc.channels,
                carry: Vec::new(),
                skip: 0,
            },
            duration,
        ))
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    fn sector(&mut self, index: u32) -> Result<Sector, String> {
        let mut data = [0; SECTOR];
        read_sector(&mut self.file, u64::from(index), &mut data)?;
        parse_sector(&data)
    }

    fn take(&mut self, mut audio: Vec<u8>) {
        let dropped = self.skip.min(audio.len() as u64) as usize;
        self.skip -= dropped as u64;
        if self.carry.is_empty() && dropped == 0 {
            self.carry = audio;
        } else {
            self.carry.extend_from_slice(&audio[dropped..]);
            audio.clear();
        }
    }

    /// The next bytes: whole channel groups, `None` at the end of the track.
    pub fn next_block(&mut self) -> Result<Option<Vec<u8>>, String> {
        while self.carry.len() < BLOCK && self.next < self.end {
            let sector = self.sector(self.next)?;
            self.next += 1;
            self.take(sector.audio);
        }
        let whole = if self.next < self.end {
            self.carry.len() / self.channels * self.channels
        } else {
            self.carry.len() - self.carry.len() % self.channels
        };
        if whole == 0 {
            return Ok(None);
        }
        let rest = self.carry.split_off(whole);
        Ok(Some(std::mem::replace(&mut self.carry, rest)))
    }

    /// Moves so the next bytes start `bytes_per_channel` into the track.
    /// Finds the frame by its time code near where it should be, so a seek
    /// reads only a few sectors.
    pub fn seek(&mut self, bytes_per_channel: u64) -> Result<(), String> {
        let channels = self.channels as u64;
        let target = (bytes_per_channel / FRAME_BYTES) as u32;
        let within = bytes_per_channel % FRAME_BYTES * channels;
        let start = self.track.start;
        let mut back = 8u32;
        let estimate = if self.track.frames == 0 {
            start
        } else {
            start.saturating_add(
                (u64::from(target) * u64::from(self.track.length) / u64::from(self.track.frames))
                    as u32,
            )
        };
        let mut from = estimate.saturating_sub(back).max(start);
        for _ in 0..16 {
            if from > start {
                // The first frame that starts at or after `from`.
                let mut found = None;
                for index in from..self.end.min(from + 64) {
                    let sector = self.sector(index)?;
                    if let Some(&(offset, time)) = sector.frames.first() {
                        found = Some((index, sector.audio, offset, time));
                        break;
                    }
                }
                let Some((index, audio, offset, time)) = found else {
                    break;
                };
                let frame = time.checked_sub(self.track.start_frame).unwrap_or(time);
                if frame > target {
                    back = back.saturating_mul(2);
                    from = estimate.saturating_sub(back).max(start);
                    continue;
                }
                self.next = index + 1;
                self.carry.clear();
                self.skip = u64::from(target - frame) * FRAME_BYTES * channels + within;
                self.take(audio[offset..].to_vec());
                return Ok(());
            }
            break;
        }
        // From the start of the track.
        self.next = start;
        self.carry.clear();
        self.skip = u64::from(target) * FRAME_BYTES * channels + within;
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The DSD bytes of frame `frame` of a test image.
    pub fn frame_bytes(frame: usize, channels: usize) -> Vec<u8> {
        (0..FRAME_BYTES as usize * channels)
            .map(|index| ((frame * 31 + index * 7) % 251) as u8)
            .collect()
    }

    fn time(frames: u32) -> [u8; 3] {
        [
            (frames / FRAMES_PER_SECOND / 60) as u8,
            (frames / FRAMES_PER_SECOND % 60) as u8,
            (frames % FRAMES_PER_SECOND) as u8,
        ]
    }

    /// Packs frames into audio sectors as an SACD does: up to seven
    /// packets and seven frame starts per sector.
    fn pack(frames: &[Vec<u8>], first_time: u32, dst: bool) -> Vec<[u8; SECTOR]> {
        let mut sectors = Vec::new();
        let (mut frame, mut offset) = (0, 0);
        while frame < frames.len() {
            let mut packets: Vec<(bool, &[u8])> = Vec::new();
            let mut times = Vec::new();
            let mut used = 1;
            while packets.len() < 7 && frame < frames.len() {
                let starts = offset == 0;
                let overhead = 2 + if starts { 3 } else { 0 };
                if starts && times.len() == 7 || used + overhead >= SECTOR {
                    break;
                }
                let length = (SECTOR - used - overhead)
                    .min(2045)
                    .min(frames[frame].len() - offset);
                packets.push((starts, &frames[frame][offset..offset + length]));
                if starts {
                    times.push(time(first_time + frame as u32));
                }
                used += overhead + length;
                offset += length;
                if offset == frames[frame].len() {
                    frame += 1;
                    offset = 0;
                }
            }
            let mut sector = [0; SECTOR];
            sector[0] = (packets.len() as u8) << 5 | (times.len() as u8) << 2 | u8::from(dst);
            let mut at = 1;
            for (starts, data) in &packets {
                let length = data.len();
                sector[at] = u8::from(*starts) << 7 | DATA_TYPE_AUDIO << 3 | (length >> 8) as u8;
                sector[at + 1] = length as u8;
                at += 2;
            }
            for time in &times {
                sector[at..at + 3].copy_from_slice(time);
                at += 3;
            }
            for (_, data) in &packets {
                sector[at..at + data.len()].copy_from_slice(data);
                at += data.len();
            }
            sectors.push(sector);
        }
        sectors
    }

    /// An SACD image with a stereo area of two tracks (`frames` frames
    /// each), and the bytes each track should play.
    pub fn write_image(path: &Path, frames: [usize; 2], dst: bool) -> [Vec<u8>; 2] {
        const AREA: usize = 540;
        const AUDIO: usize = 600;
        let mut image = vec![[0u8; SECTOR]; AUDIO];
        let master = &mut image[510];
        master[..8].copy_from_slice(b"SACDMTOC");
        master[64..68].copy_from_slice(&(AREA as u32).to_be_bytes());
        master[136 + 2] = 2;
        let text = &mut image[511];
        text[..8].copy_from_slice(b"SACDText");
        text[16..18].copy_from_slice(&64u16.to_be_bytes());
        text[18..20].copy_from_slice(&96u16.to_be_bytes());
        text[64..76].copy_from_slice(b"Test Albu\xe9m\0");
        text[96..107].copy_from_slice(b"Test Artist");

        let area = &mut image[AREA];
        area[..8].copy_from_slice(b"TWOCHTOC");
        area[10..12].copy_from_slice(&5u16.to_be_bytes());
        area[20] = 4;
        area[21] = if dst { 0 } else { 2 };
        area[32] = 2;
        area[69] = 2;
        area[88 + 2] = 2;

        let all: Vec<Vec<u8>> = (0..frames[0] + frames[1])
            .map(|frame| frame_bytes(frame, 2))
            .collect();
        let first = pack(&all[..frames[0]], 0, dst);
        let second = pack(&all[frames[0]..], frames[0] as u32, dst);
        let (first_len, second_len) = (first.len() as u32, second.len() as u32);
        let list = &mut image[AREA + 1];
        list[..8].copy_from_slice(b"SACDTRL1");
        list[8..12].copy_from_slice(&(AUDIO as u32).to_be_bytes());
        list[12..16].copy_from_slice(&(AUDIO as u32 + first_len).to_be_bytes());
        list[1028..1032].copy_from_slice(&first_len.to_be_bytes());
        list[1032..1036].copy_from_slice(&second_len.to_be_bytes());
        let times = &mut image[AREA + 2];
        times[..8].copy_from_slice(b"SACDTRL2");
        times[12..15].copy_from_slice(&time(frames[0] as u32));
        times[1028..1031].copy_from_slice(&time(frames[0] as u32));
        times[1032..1035].copy_from_slice(&time(frames[1] as u32));
        let texts = &mut image[AREA + 3];
        texts[..8].copy_from_slice(b"SACDTTxt");
        texts[8..10].copy_from_slice(&64u16.to_be_bytes());
        texts[10..12].copy_from_slice(&128u16.to_be_bytes());
        // Track 1: title and performer; track 2: title only.
        texts[64] = 2;
        texts[68..80].copy_from_slice(b"\x01\x20Opening\0\0\0");
        texts[80..90].copy_from_slice(b"\x02\x20Soloist\0");
        texts[128] = 1;
        texts[132..143].copy_from_slice(b"\x01\x20Finale\0\0\0");

        image.extend(first);
        image.extend(second);
        std::fs::write(path, image.concat()).unwrap();
        [all[..frames[0]].concat(), all[frames[0]..].concat()]
    }

    fn read_all(reader: &mut TrackReader) -> Vec<u8> {
        let mut bytes = Vec::new();
        while let Some(block) = reader.next_block().unwrap() {
            assert_eq!(block.len() % 2, 0, "whole channel groups");
            bytes.extend(block);
        }
        bytes
    }

    #[test]
    fn reads_the_track_list_and_texts() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("album.iso");
        write_image(&path, [20, 30], false);
        let disc = read(&path).unwrap();
        assert_eq!(disc.album, "Test Albuém");
        assert_eq!(disc.artist, "Test Artist");
        assert_eq!(disc.channels, 2);
        assert!(!disc.dst);
        let names: Vec<_> = disc
            .tracks
            .iter()
            .map(|track| (track.number, track.title.as_str(), track.performer.as_str()))
            .collect();
        assert_eq!(
            names,
            [(1, "Opening", "Soloist"), (2, "Finale", "Test Artist")]
        );
        assert_eq!(disc.tracks[1].start_frame, 20);
        assert_eq!(disc.tracks[1].duration(), Duration::from_millis(400));
        assert_eq!(entries(&path).unwrap(), [path.join("1"), path.join("2")]);
        let other = folder.path().join("windows.iso");
        std::fs::write(&other, vec![0; 600 * SECTOR]).unwrap();
        assert_eq!(read(&other).unwrap_err(), "Not an SACD image");
    }

    #[test]
    fn plays_the_exact_bytes_of_each_track_and_seeks_by_time_code() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("album.iso");
        let expected = write_image(&path, [20, 30], false);
        for (number, bytes) in [(1, &expected[0]), (2, &expected[1])] {
            let (mut reader, _) = TrackReader::open(&path, number).unwrap();
            assert!(read_all(&mut reader) == *bytes, "track {number}");
        }
        let (mut reader, _) = TrackReader::open(&path, 2).unwrap();
        for frames in [0u64, 1, 7, 13, 29] {
            let per_channel = frames * FRAME_BYTES + 100;
            reader.seek(per_channel).unwrap();
            let played = read_all(&mut reader);
            assert!(
                played == expected[1][per_channel as usize * 2..],
                "seek to frame {frames}"
            );
        }
    }

    /// Writes sample images for checks in the running player:
    /// `RP_FIXTURES=<folder> cargo test write_sample_files -- --ignored`.
    #[test]
    #[ignore = "Writes sample files into the folder in RP_FIXTURES"]
    fn write_sample_files_sacd() {
        let folder = PathBuf::from(std::env::var("RP_FIXTURES").unwrap());
        write_image(&folder.join("album.iso"), [75, 150], false);
        write_image(&folder.join("dst.iso"), [75, 150], true);
    }

    #[test]
    fn an_image_imports_as_tracks_with_tags_and_plays_as_pcm() {
        use crate::audio::decoder::Source;
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("album.iso");
        write_image(&path, [75, 150], false);
        assert!(crate::library::supported(&path));
        let entries = crate::cue::entries_from_source(&path).unwrap().unwrap();
        assert_eq!(entries, [path.join("1"), path.join("2")]);
        let track = &entries[1];
        assert!(crate::library::supported(track));
        let info = crate::library::TrackInfo::read(track);
        assert_eq!(info.title, "Finale");
        assert_eq!(info.artist, "Test Artist");
        assert_eq!(info.album, "Test Albuém");
        assert_eq!(info.number, Some(2));
        assert_eq!(info.duration, Some(Duration::from_secs(2)));
        let media = crate::library::Media::read(track);
        assert_eq!(
            (media.title.as_str(), media.track_number),
            ("Finale", Some(2))
        );

        let mut source = Source::open(track).unwrap();
        assert_eq!(source.info.channels, 2);
        assert_eq!(source.duration, Some(Duration::from_secs(2)));
        let mut scratch = None;
        let mut frames = 0;
        while let Some(samples) = source.next::<f32>(&mut scratch).unwrap() {
            frames += samples.len() / 2;
        }
        let rate = source.info.rate as usize;
        assert!(
            frames.abs_diff(rate * 2) <= rate / 100,
            "{frames} frames at {rate} Hz"
        );
        source.seek(Duration::from_millis(1500)).unwrap();
        let mut rest = 0;
        while let Some(samples) = source.next::<f32>(&mut scratch).unwrap() {
            rest += samples.len() / 2;
        }
        assert!(
            rest.abs_diff(rate / 2) <= rate / 100,
            "{rest} frames after the seek"
        );
    }

    #[test]
    fn dst_images_are_refused_with_a_reason() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("dst.iso");
        write_image(&path, [5, 5], true);
        assert!(read(&path).unwrap().dst);
        assert_eq!(TrackReader::open(&path, 1).err().unwrap(), DST_MESSAGE);
    }
}
