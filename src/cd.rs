//! Audio CDs: drives, the table of contents and raw sector reads through
//! Windows IOCTLs or the Linux CD-ROM ioctls, the MusicBrainz disc ID and AccurateRip checksums.

use std::{
    io::Write,
    sync::atomic::{AtomicBool, Ordering},
};

pub const SECTOR_BYTES: usize = 2352;
pub const SAMPLES_PER_SECTOR: u32 = 588;
/// Sectors before the first track that every TOC address counts.
const PREGAP: u32 = 150;
/// The gap between the last audio session and a data track on enhanced CDs.
const SESSION_GAP: u32 = 11_400;
/// Sectors read with one request.
const CHUNK: u32 = 24;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TocTrack {
    pub number: u8,
    /// First sector (LBA, without the two-second pregap).
    pub start: u32,
    pub audio: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Toc {
    pub tracks: Vec<TocTrack>,
    pub leadout: u32,
}

impl Toc {
    pub fn audio(&self) -> impl Iterator<Item = &TocTrack> {
        self.tracks.iter().filter(|track| track.audio)
    }

    /// Where the audio ends: the lead-out, or on an enhanced CD the data
    /// track's start less the session gap.
    pub fn audio_leadout(&self) -> u32 {
        let last_audio = self.audio().last().map_or(0, |track| track.number);
        self.tracks
            .iter()
            .find(|track| !track.audio && track.number > last_audio)
            .map_or(self.leadout, |data| data.start.saturating_sub(SESSION_GAP))
    }

    /// The sectors of an audio track: `[start, end)`.
    pub fn range(&self, number: u8) -> Option<(u32, u32)> {
        let index = self
            .tracks
            .iter()
            .position(|track| track.number == number && track.audio)?;
        let start = self.tracks[index].start;
        let end = match self.tracks.get(index + 1) {
            Some(next) if next.audio => next.start,
            Some(_) => self.audio_leadout(),
            None => self.leadout,
        };
        (end > start).then_some((start, end))
    }

    /// The disc ID MusicBrainz uses to find releases with this CD.
    pub fn musicbrainz_id(&self) -> String {
        let audio: Vec<&TocTrack> = self.audio().collect();
        let first = audio.first().map_or(1, |track| track.number);
        let last = audio.last().map_or(1, |track| track.number);
        let mut text = format!("{first:02X}{last:02X}{:08X}", self.audio_leadout() + PREGAP);
        for number in 1..=99u8 {
            let offset = audio
                .iter()
                .find(|track| track.number == number)
                .map_or(0, |track| track.start + PREGAP);
            text.push_str(&format!("{offset:08X}"));
        }
        base64(&sha1(text.as_bytes()))
            .replace('+', ".")
            .replace('/', "_")
            .replace('=', "-")
    }

    /// The TOC as MusicBrainz takes it for a fuzzy lookup.
    pub fn musicbrainz_toc(&self) -> String {
        let audio: Vec<&TocTrack> = self.audio().collect();
        let mut parts = vec![
            audio.first().map_or(1, |track| track.number).to_string(),
            audio.last().map_or(1, |track| track.number).to_string(),
            (self.audio_leadout() + PREGAP).to_string(),
        ];
        parts.extend(audio.iter().map(|track| (track.start + PREGAP).to_string()));
        parts.join(" ")
    }

    /// The disc IDs AccurateRip files its results under.
    pub fn accuraterip_ids(&self) -> (u32, u32, u32) {
        let audio: Vec<&TocTrack> = self.audio().collect();
        let leadout = self.audio_leadout();
        let mut id1 = leadout;
        let mut id2 = leadout.wrapping_mul(audio.len() as u32 + 1);
        for (index, track) in audio.iter().enumerate() {
            id1 = id1.wrapping_add(track.start);
            id2 = id2.wrapping_add(track.start.max(1).wrapping_mul(index as u32 + 1));
        }
        let digits = |mut value: u32| {
            let mut sum = 0;
            while value > 0 {
                sum += value % 10;
                value /= 10;
            }
            sum
        };
        let sum: u32 = audio
            .iter()
            .map(|track| digits((track.start + PREGAP) / 75))
            .sum();
        let first = audio.first().map_or(0, |track| track.start);
        let length = (leadout + PREGAP) / 75 - (first + PREGAP) / 75;
        let cddb = ((sum % 255) << 24) | (length << 8) | audio.len() as u32;
        (id1, id2, cddb)
    }

    pub fn accuraterip_url(&self) -> String {
        let (id1, id2, cddb) = self.accuraterip_ids();
        format!(
            "https://www.accuraterip.com/accuraterip/{:x}/{:x}/{:x}/dBAR-{:03}-{id1:08x}-{id2:08x}-{cddb:08x}.bin",
            id1 & 0xF,
            (id1 >> 4) & 0xF,
            (id1 >> 8) & 0xF,
            self.audio().count()
        )
    }
}

/// Reads a `CDROM_TOC` as `IOCTL_CDROM_READ_TOC` returns it.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub fn parse_toc(bytes: &[u8]) -> Result<Toc, String> {
    if bytes.len() < 4 {
        return Err("The drive returned no table of contents".into());
    }
    let (first, last) = (bytes[2], bytes[3]);
    if first == 0 || last < first || last > 99 {
        return Err("The disc has no readable tracks".into());
    }
    let mut tracks = Vec::new();
    let mut leadout = None;
    for entry in bytes[4..]
        .as_chunks::<8>()
        .0
        .iter()
        .take(usize::from(last - first) + 2)
    {
        let control = entry[1] & 0x0F;
        let number = entry[2];
        let (minutes, seconds, frames) = (
            u32::from(entry[5]),
            u32::from(entry[6]),
            u32::from(entry[7]),
        );
        let start = ((minutes * 60 + seconds) * 75 + frames).saturating_sub(PREGAP);
        if number == 0xAA {
            leadout = Some(start);
        } else {
            tracks.push(TocTrack {
                number,
                start,
                audio: control & 0x04 == 0,
            });
        }
    }
    let leadout = leadout.ok_or("The table of contents has no lead-out")?;
    if !tracks.iter().any(|track| track.audio) {
        return Err("This is not an audio CD".into());
    }
    Ok(Toc { tracks, leadout })
}

/// Something that hands out raw CD-DA sectors; the drive, or a test double.
pub trait Sectors {
    fn read(&mut self, lba: u32, count: u32, out: &mut [u8]) -> Result<(), String>;
}

/// Reads `[lba, lba + count)`, retrying failed chunks sector by sector.
fn read_retrying(
    source: &mut impl Sectors,
    lba: u32,
    count: u32,
    out: &mut [u8],
) -> Result<(), String> {
    if source.read(lba, count, out).is_ok() {
        return Ok(());
    }
    for offset in 0..count {
        let bytes = &mut out[offset as usize * SECTOR_BYTES..(offset as usize + 1) * SECTOR_BYTES];
        let mut result = Err(String::new());
        for _ in 0..4 {
            result = source.read(lba + offset, 1, bytes);
            if result.is_ok() {
                break;
            }
        }
        result.map_err(|error| format!("Cannot read sector {}: {error}", lba + offset))?;
    }
    Ok(())
}

/// AccurateRip checksums (v1 and v2) of one track.
pub struct ArCrc {
    position: u32,
    from: u32,
    to: u32,
    pub v1: u32,
    pub v2: u32,
}

impl ArCrc {
    /// The first and last track leave out five sectors at the disc's edges,
    /// which drives cannot all read.
    pub fn new(samples: u32, first: bool, last: bool) -> Self {
        let edge = 5 * SAMPLES_PER_SECTOR;
        Self {
            position: 0,
            from: if first { edge - 1 } else { 0 },
            to: if last {
                samples.saturating_sub(edge)
            } else {
                samples
            },
            v1: 0,
            v2: 0,
        }
    }

    /// Adds stereo 16-bit little-endian samples.
    pub fn update(&mut self, bytes: &[u8]) {
        for sample in bytes.as_chunks::<4>().0 {
            self.position += 1;
            if self.position >= self.from && self.position <= self.to {
                let value = u32::from_le_bytes([sample[0], sample[1], sample[2], sample[3]]);
                let product = u64::from(value) * u64::from(self.position);
                self.v1 = self.v1.wrapping_add(product as u32);
                self.v2 = self
                    .v2
                    .wrapping_add(product as u32)
                    .wrapping_add((product >> 32) as u32);
            }
        }
    }
}

pub struct Ripped {
    pub crc: ArCrc,
}

/// Reads one track, shifted by the drive's read offset in samples, into
/// `out` as 16-bit stereo PCM. Samples beyond the disc's edges are silence.
#[allow(clippy::too_many_arguments)]
pub fn rip_track(
    source: &mut impl Sectors,
    toc: &Toc,
    number: u8,
    offset: i32,
    first: bool,
    last: bool,
    out: &mut impl Write,
    cancel: &AtomicBool,
    mut progress: impl FnMut(f32),
) -> Result<Ripped, String> {
    let (start, end) = toc
        .range(number)
        .ok_or_else(|| format!("Track {number} is not an audio track"))?;
    let samples = (end - start) * SAMPLES_PER_SECTOR;
    let mut crc = ArCrc::new(samples, first, last);
    let leadout = i64::from(toc.audio_leadout());
    let first_sample = i64::from(start) * i64::from(SAMPLES_PER_SECTOR) + i64::from(offset);
    let samples_per_sector = i64::from(SAMPLES_PER_SECTOR);
    let mut buffer = vec![0u8; CHUNK as usize * SECTOR_BYTES];
    let mut done: i64 = 0;
    let total = i64::from(samples);
    while done < total {
        if cancel.load(Ordering::Relaxed) {
            return Err(crate::convert::CANCELLED.into());
        }
        let wanted = first_sample + done;
        let sector = wanted.div_euclid(samples_per_sector);
        let skip = wanted.rem_euclid(samples_per_sector) as usize * 4;
        let sectors = CHUNK as i64;
        // Silence where the range reaches before the disc or past its end.
        buffer.fill(0);
        let readable_from = sector.max(0);
        let readable_to = (sector + sectors).min(leadout);
        if readable_to > readable_from {
            let count = (readable_to - readable_from) as u32;
            let at = (readable_from - sector) as usize * SECTOR_BYTES;
            read_retrying(
                source,
                readable_from as u32,
                count,
                &mut buffer[at..at + count as usize * SECTOR_BYTES],
            )?;
        }
        let available = (buffer.len() - skip) / 4;
        let take = available.min((total - done) as usize);
        let bytes = &buffer[skip..skip + take * 4];
        crc.update(bytes);
        out.write_all(bytes)
            .map_err(|error| format!("Cannot write the temporary file: {error}"))?;
        done += take as i64;
        progress(done as f32 / total as f32);
    }
    Ok(Ripped { crc })
}

/// What AccurateRip says about one track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Matches; how many other rips agree.
    Accurate(u32),
    /// The disc is known but this track differs from every rip.
    Mismatch,
    NotInDatabase,
}

impl Verdict {
    pub fn label(self) -> String {
        match self {
            Verdict::Accurate(confidence) => format!("Accurate (confidence {confidence})"),
            Verdict::Mismatch => "Not accurate".into(),
            Verdict::NotInDatabase => "Not in AccurateRip".into(),
        }
    }
}

/// The checksums of every pressing in an AccurateRip answer: per pressing,
/// per track (confidence, checksum).
pub fn parse_accuraterip(bytes: &[u8]) -> Vec<Vec<(u32, u32)>> {
    let mut pressings = Vec::new();
    let mut rest = bytes;
    while rest.len() >= 13 {
        let count = usize::from(rest[0]);
        let size = 13 + count * 9;
        if count == 0 || rest.len() < size {
            break;
        }
        let tracks = rest[13..size]
            .as_chunks::<9>()
            .0
            .iter()
            .map(|entry| {
                (
                    u32::from(entry[0]),
                    u32::from_le_bytes([entry[1], entry[2], entry[3], entry[4]]),
                )
            })
            .collect();
        pressings.push(tracks);
        rest = &rest[size..];
    }
    pressings
}

/// Compares a ripped track (0-based among the audio tracks) to every pressing.
pub fn verify(pressings: &[Vec<(u32, u32)>], index: usize, crc: &ArCrc) -> Verdict {
    if pressings.is_empty() {
        return Verdict::NotInDatabase;
    }
    let confidence: u32 = pressings
        .iter()
        .filter_map(|tracks| tracks.get(index))
        .filter(|(_, sum)| *sum != 0 && (*sum == crc.v1 || *sum == crc.v2))
        .map(|(confidence, _)| *confidence)
        .sum();
    if confidence > 0 {
        Verdict::Accurate(confidence)
    } else {
        Verdict::Mismatch
    }
}

/// Fetches the AccurateRip results for the disc; `None` when it is unknown.
pub fn accuraterip(toc: &Toc) -> Result<Option<Vec<u8>>, String> {
    #[cfg(test)]
    if !crate::test_servers::live() {
        return Ok(crate::test_servers::web(&toc.accuraterip_url()).ok());
    }
    accuraterip_online(toc)
}

fn accuraterip_online(toc: &Toc) -> Result<Option<Vec<u8>>, String> {
    let agent = crate::artwork::https_agent_with_timeout(std::time::Duration::from_secs(15));
    match agent
        .get(&toc.accuraterip_url())
        .header("User-Agent", crate::musicbrainz::USER_AGENT)
        .call()
    {
        Err(ureq::Error::StatusCode(404)) => Ok(None),
        Err(error) => Err(format!("AccurateRip did not answer: {error}")),
        Ok(mut response) => response
            .body_mut()
            .with_config()
            .limit(1024 * 1024)
            .read_to_vec()
            .map(Some)
            .map_err(|error| format!("Could not read the AccurateRip answer: {error}")),
    }
}

/// A 44-byte header for 16-bit stereo 44.1 kHz PCM.
pub fn wav_header(samples: u32) -> Vec<u8> {
    let data = samples * 4;
    let mut header = Vec::with_capacity(44);
    header.extend_from_slice(b"RIFF");
    header.extend_from_slice(&(36 + data).to_le_bytes());
    header.extend_from_slice(b"WAVEfmt ");
    header.extend_from_slice(&16u32.to_le_bytes());
    header.extend_from_slice(&1u16.to_le_bytes());
    header.extend_from_slice(&2u16.to_le_bytes());
    header.extend_from_slice(&44_100u32.to_le_bytes());
    header.extend_from_slice(&(44_100u32 * 4).to_le_bytes());
    header.extend_from_slice(&4u16.to_le_bytes());
    header.extend_from_slice(&16u16.to_le_bytes());
    header.extend_from_slice(b"data");
    header.extend_from_slice(&data.to_le_bytes());
    header
}

fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];
    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&(data.len() as u64 * 8).to_be_bytes());
    for block in message.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for (index, word) in block.as_chunks::<4>().0.iter().enumerate() {
            w[index] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for index in 16..80 {
            w[index] = (w[index - 3] ^ w[index - 8] ^ w[index - 14] ^ w[index - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (index, word) in w.iter().enumerate() {
            let (f, k) = match index {
                0..=19 => ((b & c) | (!b & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let next = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(*word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = next;
        }
        for (state, value) in h.iter_mut().zip([a, b, c, d, e]) {
            *state = state.wrapping_add(value);
        }
    }
    let mut digest = [0u8; 20];
    for (index, value) in h.iter().enumerate() {
        digest[index * 4..index * 4 + 4].copy_from_slice(&value.to_be_bytes());
    }
    digest
}

fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for chunk in data.chunks(3) {
        let bytes = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let value = u32::from(bytes[0]) << 16 | u32::from(bytes[1]) << 8 | u32::from(bytes[2]);
        for index in 0..4 {
            if index <= chunk.len() {
                text.push(ALPHABET[(value >> (18 - 6 * index) & 63) as usize] as char);
            } else {
                text.push('=');
            }
        }
    }
    text
}

#[cfg(windows)]
#[cfg_attr(test, allow(dead_code))]
mod drive {
    use super::{SECTOR_BYTES, Sectors, Toc, parse_toc};
    use windows::{
        Win32::{
            Foundation::{CloseHandle, GENERIC_READ, HANDLE},
            Storage::FileSystem::{
                CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE,
                GetDriveTypeW, GetLogicalDrives, OPEN_EXISTING,
            },
            System::IO::DeviceIoControl,
        },
        core::PCWSTR,
    };

    const IOCTL_CDROM_READ_TOC: u32 = 0x0002_4000;
    const IOCTL_CDROM_RAW_READ: u32 = 0x0002_403E;
    const DRIVE_CDROM: u32 = 5;
    /// `TRACK_MODE_TYPE::CDDA`.
    const CDDA: u32 = 2;

    /// Letters of the CD and DVD drives.
    pub fn drives() -> Vec<char> {
        let mask = unsafe { GetLogicalDrives() };
        (0..26u8)
            .filter(|bit| mask & (1 << bit) != 0)
            .map(|bit| char::from(b'A' + bit))
            .filter(|letter| {
                let root: Vec<u16> = format!("{letter}:\\").encode_utf16().chain([0]).collect();
                unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) == DRIVE_CDROM }
            })
            .collect()
    }

    pub struct Drive(HANDLE);

    // The handle is used by one thread at a time.
    unsafe impl Send for Drive {}

    impl Drop for Drive {
        fn drop(&mut self) {
            let _ = unsafe { CloseHandle(self.0) };
        }
    }

    impl Drive {
        pub fn open(letter: char) -> Result<Self, String> {
            let path: Vec<u16> = format!("\\\\.\\{letter}:")
                .encode_utf16()
                .chain([0])
                .collect();
            let handle = unsafe {
                CreateFileW(
                    PCWSTR(path.as_ptr()),
                    GENERIC_READ.0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    None,
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL,
                    HANDLE::default(),
                )
            }
            .map_err(|error| format!("Cannot open drive {letter}: {error}"))?;
            Ok(Self(handle))
        }

        pub fn toc(&self) -> Result<Toc, String> {
            // CDROM_TOC: 4 header bytes and 100 entries of 8 bytes.
            let mut buffer = vec![0u8; 804];
            let mut returned = 0u32;
            unsafe {
                DeviceIoControl(
                    self.0,
                    IOCTL_CDROM_READ_TOC,
                    None,
                    0,
                    Some(buffer.as_mut_ptr().cast()),
                    buffer.len() as u32,
                    Some(&mut returned),
                    None,
                )
            }
            .map_err(|_| "No audio CD in the drive".to_owned())?;
            buffer.truncate(returned as usize);
            parse_toc(&buffer)
        }
    }

    impl Sectors for Drive {
        fn read(&mut self, lba: u32, count: u32, out: &mut [u8]) -> Result<(), String> {
            // RAW_READ_INFO: disk offset (in 2048-byte units), sector count, mode.
            let mut info = [0u8; 16];
            info[..8].copy_from_slice(&(i64::from(lba) * 2048).to_le_bytes());
            info[8..12].copy_from_slice(&count.to_le_bytes());
            info[12..].copy_from_slice(&CDDA.to_le_bytes());
            let wanted = count as usize * SECTOR_BYTES;
            // Drives want an aligned buffer.
            let mut aligned = vec![0u64; wanted.div_ceil(8)];
            let mut returned = 0u32;
            unsafe {
                DeviceIoControl(
                    self.0,
                    IOCTL_CDROM_RAW_READ,
                    Some(info.as_ptr().cast()),
                    info.len() as u32,
                    Some(aligned.as_mut_ptr().cast()),
                    wanted as u32,
                    Some(&mut returned),
                    None,
                )
            }
            .map_err(|error| error.message().to_string())?;
            if (returned as usize) < wanted {
                return Err("short read".into());
            }
            let bytes: &[u8] =
                unsafe { std::slice::from_raw_parts(aligned.as_ptr().cast(), wanted) };
            out[..wanted].copy_from_slice(bytes);
            Ok(())
        }
    }
}

#[cfg(all(windows, not(test)))]
pub use drive::{Drive, drives};
#[cfg(all(not(windows), not(test)))]
pub use linux_drive::{Drive, drives};

/// How a drive is named in the dialog: `D:` on Windows; on Linux the drive
/// "letter" is the number of `/dev/srN`.
pub fn drive_name(letter: char) -> String {
    if cfg!(windows) {
        format!("{letter}:")
    } else {
        format!("/dev/sr{letter}")
    }
}

/// Optical drives through the Linux CD-ROM ioctls (`linux/cdrom.h`).
#[cfg(not(windows))]
#[cfg_attr(test, allow(dead_code))]
mod linux_drive {
    use super::{SECTOR_BYTES, Sectors, Toc, parse_toc};
    use std::{
        fs::{File, OpenOptions},
        os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    };

    const CDROMREADTOCHDR: libc::c_ulong = 0x5305;
    const CDROMREADTOCENTRY: libc::c_ulong = 0x5306;
    const CDROMREADAUDIO: libc::c_ulong = 0x530E;
    const CDROM_LBA: u8 = 0x01;
    const CDROM_MSF: u8 = 0x02;
    const CDROM_LEADOUT: u8 = 0xAA;

    #[repr(C)]
    #[derive(Default)]
    struct TocHeader {
        first: u8,
        last: u8,
    }

    /// `struct cdrom_tocentry`; the address union (4-byte aligned) is read
    /// as MSF bytes.
    #[repr(C, align(4))]
    #[derive(Default)]
    struct TocEntry {
        track: u8,
        /// `cdte_adr:4` in the low and `cdte_ctrl:4` in the high nibble.
        adr_ctrl: u8,
        format: u8,
        _pad: u8,
        addr: [u8; 4],
        datamode: u8,
    }

    /// `struct cdrom_read_audio`.
    #[repr(C)]
    struct ReadAudio {
        lba: i32,
        addr_format: u8,
        frames: i32,
        buffer: *mut u8,
    }

    fn path(letter: char) -> String {
        format!("/dev/sr{letter}")
    }

    /// `/dev/sr0` to `/dev/sr9`, named by their digit.
    pub fn drives() -> Vec<char> {
        ('0'..='9')
            .filter(|digit| std::path::Path::new(&path(*digit)).exists())
            .collect()
    }

    pub struct Drive(File);

    impl Drive {
        pub fn open(letter: char) -> Result<Self, String> {
            OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(path(letter))
                .map(Self)
                .map_err(|error| {
                    let hint = if error.kind() == std::io::ErrorKind::PermissionDenied {
                        " Add your user to the group that owns the drive (often cdrom or optical) and sign in again."
                    } else {
                        ""
                    };
                    format!("Cannot open {}: {error}.{hint}", path(letter))
                })
        }

        fn ioctl<T>(&self, request: libc::c_ulong, value: &mut T) -> std::io::Result<()> {
            // SAFETY: `value` is the repr(C) struct the request expects, and
            // it outlives the call.
            let result =
                unsafe { libc::ioctl(self.0.as_raw_fd(), request as _, std::ptr::from_mut(value)) };
            if result < 0 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(())
            }
        }

        /// Builds a Windows `CDROM_TOC` from the Linux entries, so both
        /// systems share `parse_toc`.
        pub fn toc(&self) -> Result<Toc, String> {
            let mut header = TocHeader::default();
            self.ioctl(CDROMREADTOCHDR, &mut header)
                .map_err(|_| "No audio CD in the drive".to_owned())?;
            if header.first == 0 || header.last < header.first || header.last > 99 {
                return Err("The disc has no readable tracks".into());
            }
            let mut bytes = vec![0, 0, header.first, header.last];
            for track in (header.first..=header.last).chain([CDROM_LEADOUT]) {
                let mut entry = TocEntry {
                    track,
                    format: CDROM_MSF,
                    ..TocEntry::default()
                };
                self.ioctl(CDROMREADTOCENTRY, &mut entry)
                    .map_err(|error| format!("Cannot read the table of contents: {error}"))?;
                let [minute, second, frame, _] = entry.addr;
                bytes.extend([0, entry.adr_ctrl >> 4, track, 0, 0, minute, second, frame]);
            }
            parse_toc(&bytes)
        }
    }

    impl Sectors for Drive {
        fn read(&mut self, lba: u32, count: u32, out: &mut [u8]) -> Result<(), String> {
            let wanted = count as usize * SECTOR_BYTES;
            let buffer = out
                .get_mut(..wanted)
                .ok_or_else(|| "read buffer too small".to_owned())?;
            let mut request = ReadAudio {
                lba: i32::try_from(lba).map_err(|_| "sector out of range".to_owned())?,
                addr_format: CDROM_LBA,
                frames: i32::try_from(count).map_err(|_| "too many sectors".to_owned())?,
                buffer: buffer.as_mut_ptr(),
            };
            self.ioctl(CDROMREADAUDIO, &mut request)
                .map_err(|error| error.to_string())
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn structs_match_the_kernel_layout() {
            assert_eq!(std::mem::size_of::<TocHeader>(), 2);
            assert_eq!(std::mem::size_of::<TocEntry>(), 12);
            assert_eq!(std::mem::offset_of!(TocEntry, addr), 4);
            assert_eq!(std::mem::offset_of!(TocEntry, datamode), 8);
            assert_eq!(std::mem::size_of::<ReadAudio>(), 24);
            assert_eq!(std::mem::offset_of!(ReadAudio, frames), 8);
            assert_eq!(std::mem::offset_of!(ReadAudio, buffer), 16);
        }
    }
}
#[cfg(test)]
pub use test_drive::{Drive, drives};

/// A pretend drive for tests: drive T: holds the disc a test put in, and
/// every sample is a known function of its position. Test builds never open
/// a real drive.
#[cfg(test)]
pub mod test_drive {
    use super::{SECTOR_BYTES, Sectors, Toc};
    use std::sync::Mutex;

    pub static DISC: Mutex<Option<Toc>> = Mutex::new(None);

    /// The left and right sample at stereo frame `frame` of the disc.
    pub fn sample(frame: u64) -> (i16, i16) {
        let left = ((frame * 7) % 20_000) as i16 - 10_000;
        (left, left / 2)
    }

    pub fn drives() -> Vec<char> {
        if DISC.lock().unwrap().is_some() {
            vec!['T']
        } else {
            Vec::new()
        }
    }

    pub struct Drive(pub Toc);

    impl Drive {
        pub fn open(letter: char) -> Result<Self, String> {
            match (letter, DISC.lock().unwrap().clone()) {
                ('T', Some(toc)) => Ok(Self(toc)),
                _ => Err(format!("Cannot open drive {letter}: no disc")),
            }
        }

        pub fn toc(&self) -> Result<Toc, String> {
            Ok(self.0.clone())
        }
    }

    impl Sectors for Drive {
        fn read(&mut self, lba: u32, count: u32, out: &mut [u8]) -> Result<(), String> {
            let frames_per_sector = (SECTOR_BYTES / 4) as u64;
            let first = u64::from(lba) * frames_per_sector;
            for (index, frame) in out[..count as usize * SECTOR_BYTES]
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .enumerate()
            {
                let (left, right) = sample(first + index as u64);
                frame[..2].copy_from_slice(&left.to_le_bytes());
                frame[2..].copy_from_slice(&right.to_le_bytes());
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(number: u8, data: bool, lba: u32) -> [u8; 8] {
        let address = lba + PREGAP;
        [
            0,
            if data { 0x14 } else { 0x10 },
            number,
            0,
            0,
            (address / 75 / 60) as u8,
            (address / 75 % 60) as u8,
            (address % 75) as u8,
        ]
    }

    fn toc_bytes(entries: &[[u8; 8]], first: u8, last: u8) -> Vec<u8> {
        let mut bytes = vec![0, 0, first, last];
        for entry in entries {
            bytes.extend_from_slice(entry);
        }
        bytes
    }

    #[test]
    fn hashes_and_encodes_like_the_references() {
        let hex: String = sha1(b"abc").iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "a9993e364706816aba3e25717850c26c9cd0d89d");
        let long = vec![b'a'; 1000];
        let hex: String = sha1(&long).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "291e9a6c66994949b57ba5e650361e98fc36b1ba");
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
    }

    #[test]
    fn reads_a_toc_with_a_data_track() {
        let bytes = toc_bytes(
            &[
                entry(1, false, 0),
                entry(2, false, 15_000),
                entry(3, true, 40_000),
                entry(0xAA, false, 60_000),
            ],
            1,
            3,
        );
        let toc = parse_toc(&bytes).unwrap();
        assert_eq!(toc.tracks.len(), 3);
        assert!(!toc.tracks[2].audio);
        assert_eq!(toc.leadout, 60_000);
        assert_eq!(toc.audio_leadout(), 40_000 - SESSION_GAP);
        assert_eq!(toc.range(1), Some((0, 15_000)));
        assert_eq!(toc.range(2), Some((15_000, 40_000 - SESSION_GAP)));
        assert_eq!(toc.range(3), None);
        assert_eq!(toc.musicbrainz_toc(), "1 2 28750 150 15150");
        assert!(parse_toc(&[0, 0, 1, 1]).is_err());
    }

    #[test]
    fn computes_disc_ids() {
        let toc = ok_computer();
        assert_eq!(toc.musicbrainz_id(), "1zOfzhFgYPD05pEMZa8j5o.dR.g-");
        let (id1, id2, cddb) = toc.accuraterip_ids();
        assert_eq!(cddb & 0xFF, 12);
        assert_eq!(
            id1,
            OK_COMPUTER.iter().map(|s| s - PREGAP).sum::<u32>() + 242_041 - PREGAP
        );
        assert!(id2 > id1);
        assert!(toc.accuraterip_url().contains("dBAR-012-"));
    }

    /// Talks to accuraterip.com: `cargo test -- --ignored accuraterip`.
    #[test]
    #[ignore]
    fn accuraterip_knows_a_common_disc() {
        crate::test_servers::go_live();
        let answer = accuraterip(&ok_computer()).unwrap().expect("disc is known");
        let pressings = parse_accuraterip(&answer);
        assert!(!pressings.is_empty());
        assert!(pressings.iter().all(|tracks| tracks.len() == 12));
    }

    /// A CD of OK Computer as MusicBrainz lists it.
    const OK_COMPUTER: [u32; 12] = [
        150, 21_632, 50_476, 70_697, 90_709, 113_245, 133_019, 141_971, 159_413, 180_955, 198_196,
        217_701,
    ];

    fn ok_computer() -> Toc {
        let starts = OK_COMPUTER;
        Toc {
            tracks: starts
                .iter()
                .enumerate()
                .map(|(index, start)| TocTrack {
                    number: index as u8 + 1,
                    start: start - PREGAP,
                    audio: true,
                })
                .collect(),
            leadout: 242_041 - PREGAP,
        }
    }

    struct Fake;

    impl Sectors for Fake {
        fn read(&mut self, lba: u32, count: u32, out: &mut [u8]) -> Result<(), String> {
            // Every sample holds its absolute sample number.
            for index in 0..count as usize * SAMPLES_PER_SECTOR as usize {
                let sample = lba * SAMPLES_PER_SECTOR + index as u32;
                out[index * 4..index * 4 + 4].copy_from_slice(&sample.to_le_bytes());
            }
            Ok(())
        }
    }

    #[test]
    fn rips_with_read_offsets_and_silence_at_the_edges() {
        let toc = Toc {
            tracks: vec![
                TocTrack {
                    number: 1,
                    start: 0,
                    audio: true,
                },
                TocTrack {
                    number: 2,
                    start: 30,
                    audio: true,
                },
            ],
            leadout: 60,
        };
        let cancel = AtomicBool::new(false);
        let mut out = Vec::new();
        rip_track(
            &mut Fake,
            &toc,
            2,
            6,
            false,
            true,
            &mut out,
            &cancel,
            |_| {},
        )
        .unwrap();
        assert_eq!(out.len(), 30 * 588 * 4);
        let at =
            |index: usize| u32::from_le_bytes(out[index * 4..index * 4 + 4].try_into().unwrap());
        assert_eq!(at(0), 30 * 588 + 6);
        // The last six samples lie past the lead-out.
        assert_eq!(at(30 * 588 - 7), 60 * 588 - 1);
        assert_eq!(at(30 * 588 - 1), 0);
        let mut out = Vec::new();
        rip_track(
            &mut Fake,
            &toc,
            1,
            -3,
            true,
            false,
            &mut out,
            &cancel,
            |_| {},
        )
        .unwrap();
        let at =
            |index: usize| u32::from_le_bytes(out[index * 4..index * 4 + 4].try_into().unwrap());
        assert_eq!((at(0), at(2), at(3)), (0, 0, 0));
        assert_eq!(at(4), 1);
    }

    #[test]
    fn checksums_skip_the_edges_and_match_pressings() {
        let samples = 10 * SAMPLES_PER_SECTOR;
        let bytes: Vec<u8> = (0..samples).flat_map(|_| 1u32.to_le_bytes()).collect();
        let mut whole = ArCrc::new(samples, false, false);
        whole.update(&bytes);
        assert_eq!(whole.v1, (1..=samples).sum::<u32>());
        let mut edges = ArCrc::new(samples, true, true);
        edges.update(&bytes);
        let edge = 5 * SAMPLES_PER_SECTOR;
        assert_eq!(edges.v1, (edge - 1..=samples - edge).sum::<u32>());
        let mut answer = vec![1u8];
        answer.extend_from_slice(&[0; 12]);
        answer.push(7);
        answer.extend_from_slice(&whole.v1.to_le_bytes());
        answer.extend_from_slice(&[0; 4]);
        let pressings = parse_accuraterip(&answer);
        assert_eq!(verify(&pressings, 0, &whole), Verdict::Accurate(7));
        assert_eq!(verify(&pressings, 0, &edges), Verdict::Mismatch);
        assert_eq!(verify(&[], 0, &whole), Verdict::NotInDatabase);
    }
}
