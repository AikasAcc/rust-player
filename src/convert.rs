//! Converting tracks with external encoders: flac, LAME, opusenc or FFmpeg.
//!
//! Rust Player decodes the source itself and pipes raw PCM into the encoder,
//! so everything it can play can be converted, CUE tracks included. Tags and
//! covers are copied afterwards with lofty. Encoders are never downloaded:
//! they are found on `PATH` or set under Settings → Converter. Nothing is
//! ever overwritten, and an unfinished file is removed again.

use crate::{
    audio::{OutputOptions, decoder::SampleKind, decoder::Source},
    library::{TrackInfo, path_key},
    rename,
    title_format::Script,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    ffi::OsStr,
    fs,
    io::{self, BufWriter, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tool {
    Flac,
    Lame,
    Opusenc,
    Ffmpeg,
}

impl Tool {
    pub const ALL: [Tool; 4] = [Tool::Flac, Tool::Lame, Tool::Opusenc, Tool::Ffmpeg];

    pub fn exe(self) -> &'static str {
        match self {
            Tool::Flac => "flac.exe",
            Tool::Lame => "lame.exe",
            Tool::Opusenc => "opusenc.exe",
            Tool::Ffmpeg => "ffmpeg.exe",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Tool::Flac => "flac",
            Tool::Lame => "LAME",
            Tool::Opusenc => "opusenc",
            Tool::Ffmpeg => "FFmpeg",
        }
    }
}

pub struct Preset {
    pub id: &'static str,
    pub label: &'static str,
    pub extension: &'static str,
    /// The dedicated encoder and its quality arguments.
    pub dedicated: Option<(Tool, &'static [&'static str])>,
    /// FFmpeg codec arguments, used when the dedicated encoder is missing.
    pub ffmpeg: Option<&'static [&'static str]>,
    pub max_channels: u16,
}

pub const PRESETS: &[Preset] = &[
    Preset {
        id: "flac",
        label: "FLAC (lossless)",
        extension: "flac",
        dedicated: Some((Tool::Flac, &["-5"])),
        ffmpeg: Some(&["-c:a", "flac", "-compression_level", "5"]),
        max_channels: 8,
    },
    Preset {
        id: "flac-8",
        label: "FLAC (lossless, smallest)",
        extension: "flac",
        dedicated: Some((Tool::Flac, &["-8"])),
        ffmpeg: Some(&["-c:a", "flac", "-compression_level", "8"]),
        max_channels: 8,
    },
    Preset {
        id: "mp3-v0",
        label: "MP3 V0 (about 245 kbps)",
        extension: "mp3",
        dedicated: Some((Tool::Lame, &["-V", "0"])),
        ffmpeg: Some(&["-c:a", "libmp3lame", "-q:a", "0"]),
        max_channels: 2,
    },
    Preset {
        id: "mp3-v2",
        label: "MP3 V2 (about 190 kbps)",
        extension: "mp3",
        dedicated: Some((Tool::Lame, &["-V", "2"])),
        ffmpeg: Some(&["-c:a", "libmp3lame", "-q:a", "2"]),
        max_channels: 2,
    },
    Preset {
        id: "mp3-320",
        label: "MP3 320 kbps",
        extension: "mp3",
        dedicated: Some((Tool::Lame, &["-b", "320"])),
        ffmpeg: Some(&["-c:a", "libmp3lame", "-b:a", "320k"]),
        max_channels: 2,
    },
    Preset {
        id: "opus-96",
        label: "Opus 96 kbps",
        extension: "opus",
        dedicated: Some((Tool::Opusenc, &["--bitrate", "96"])),
        ffmpeg: Some(&["-c:a", "libopus", "-b:a", "96k"]),
        max_channels: 2,
    },
    Preset {
        id: "opus-128",
        label: "Opus 128 kbps",
        extension: "opus",
        dedicated: Some((Tool::Opusenc, &["--bitrate", "128"])),
        ffmpeg: Some(&["-c:a", "libopus", "-b:a", "128k"]),
        max_channels: 2,
    },
    Preset {
        id: "opus-160",
        label: "Opus 160 kbps",
        extension: "opus",
        dedicated: Some((Tool::Opusenc, &["--bitrate", "160"])),
        ffmpeg: Some(&["-c:a", "libopus", "-b:a", "160k"]),
        max_channels: 2,
    },
    Preset {
        id: "aac-256",
        label: "AAC 256 kbps (.m4a, FFmpeg)",
        extension: "m4a",
        dedicated: None,
        ffmpeg: Some(&["-c:a", "aac", "-b:a", "256k"]),
        max_channels: 8,
    },
    Preset {
        id: "wav",
        label: "WAV (no encoder needed)",
        extension: "wav",
        dedicated: None,
        ffmpeg: None,
        max_channels: 8,
    },
];

pub fn preset(id: &str) -> &'static Preset {
    PRESETS
        .iter()
        .find(|preset| preset.id == id)
        .unwrap_or(&PRESETS[0])
}

/// What happens to ReplayGain tags of the converted file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReplayGain {
    /// Copy the source's ReplayGain tags.
    #[default]
    Keep,
    /// Leave the converted file without ReplayGain tags.
    Remove,
    /// Measure the converted file and write new track gain tags.
    Scan,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Encoder paths; `None` looks for the program on `PATH`.
    pub flac: Option<PathBuf>,
    pub lame: Option<PathBuf>,
    pub opusenc: Option<PathBuf>,
    pub ffmpeg: Option<PathBuf>,
    pub preset: String,
    pub pattern: String,
    /// `None` puts converted files next to their source.
    pub destination: Option<PathBuf>,
    pub replay_gain: ReplayGain,
    /// Files converted at once; 0 picks a number from the CPU count.
    pub threads: usize,
}

impl Settings {
    pub fn path(&self, tool: Tool) -> Option<&Path> {
        match tool {
            Tool::Flac => self.flac.as_deref(),
            Tool::Lame => self.lame.as_deref(),
            Tool::Opusenc => self.opusenc.as_deref(),
            Tool::Ffmpeg => self.ffmpeg.as_deref(),
        }
    }

    pub fn path_mut(&mut self, tool: Tool) -> &mut Option<PathBuf> {
        match tool {
            Tool::Flac => &mut self.flac,
            Tool::Lame => &mut self.lame,
            Tool::Opusenc => &mut self.opusenc,
            Tool::Ffmpeg => &mut self.ffmpeg,
        }
    }

    pub fn workers(&self) -> usize {
        if self.threads > 0 {
            return self.threads.min(32);
        }
        std::thread::available_parallelism()
            .map_or(2, |count| count.get() / 2)
            .clamp(1, 8)
    }
}

/// Encoders found on disk. Built off the UI thread: it checks files.
#[derive(Clone, Debug, Default)]
pub struct Tools(HashMap<Tool, PathBuf>);

impl Tools {
    pub fn locate(settings: &Settings) -> Self {
        let search: Vec<PathBuf> = std::env::var_os("PATH")
            .map(|paths| std::env::split_paths(&paths).collect())
            .unwrap_or_default();
        let found = Tool::ALL
            .into_iter()
            .filter_map(|tool| {
                let path = match settings.path(tool) {
                    Some(path) => path.is_file().then(|| path.to_path_buf()),
                    None => search
                        .iter()
                        .map(|folder| folder.join(tool.exe()))
                        .find(|path| path.is_file()),
                };
                path.map(|path| (tool, path))
            })
            .collect();
        Self(found)
    }

    pub fn get(&self, tool: Tool) -> Option<&Path> {
        self.0.get(&tool).map(PathBuf::as_path)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Encoder {
    /// Rust Player writes the file itself (WAV).
    Builtin,
    Tool(Tool, PathBuf),
}

impl Encoder {
    pub fn label(&self) -> String {
        match self {
            Encoder::Builtin => "built in".to_owned(),
            Encoder::Tool(tool, path) => format!("{} ({})", tool.label(), path.display()),
        }
    }
}

/// The encoder a preset uses: its own tool first, FFmpeg otherwise.
pub fn encoder(preset: &Preset, tools: &Tools) -> Result<Encoder, String> {
    if preset.dedicated.is_none() && preset.ffmpeg.is_none() {
        return Ok(Encoder::Builtin);
    }
    if let Some((tool, _)) = preset.dedicated
        && let Some(path) = tools.get(tool)
    {
        return Ok(Encoder::Tool(tool, path.to_path_buf()));
    }
    if preset.ffmpeg.is_some()
        && let Some(path) = tools.get(Tool::Ffmpeg)
    {
        return Ok(Encoder::Tool(Tool::Ffmpeg, path.to_path_buf()));
    }
    Err(match preset.dedicated {
        Some((tool, _)) => format!(
            "{} needs {} or {}. Set its path under Settings → Converter.",
            preset.label,
            tool.exe(),
            Tool::Ffmpeg.exe()
        ),
        None => format!(
            "{} needs {}. Set its path under Settings → Converter.",
            preset.label,
            Tool::Ffmpeg.exe()
        ),
    })
}

/// Raw PCM as it goes into the encoder: signed little-endian integers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pcm {
    pub rate: u32,
    pub channels: u16,
    pub bits: u16,
}

/// The command line that reads raw PCM from stdin and writes `output`.
pub fn command(tool: Tool, exe: &Path, preset: &Preset, pcm: Pcm, output: &Path) -> Command {
    let mut command = Command::new(exe);
    let quality: &[&str] = match (tool, preset.dedicated) {
        (Tool::Ffmpeg, _) => preset.ffmpeg.unwrap_or(&[]),
        (_, Some((dedicated, args))) if dedicated == tool => args,
        _ => &[],
    };
    let (rate, channels, bits) = (pcm.rate, pcm.channels, pcm.bits);
    match tool {
        Tool::Flac => {
            command
                .args(["--silent", "--force-raw-format", "--endian=little"])
                .args(["--sign=signed"])
                .arg(format!("--channels={channels}"))
                .arg(format!("--bps={bits}"))
                .arg(format!("--sample-rate={rate}"))
                .args(quality)
                .arg("-o")
                .arg(output)
                .arg("-");
        }
        Tool::Lame => {
            let khz = format!("{}", f64::from(rate) / 1000.0);
            command
                .args(["--quiet", "-r", "-s", &khz, "--bitwidth", &bits.to_string()])
                .args(["--signed", "--little-endian", "-m"])
                .arg(if channels == 1 { "m" } else { "j" })
                .args(quality)
                .arg("-")
                .arg(output);
        }
        Tool::Opusenc => {
            command
                .args(["--quiet", "--raw", "--raw-bits", &bits.to_string()])
                .args(["--raw-rate", &rate.to_string()])
                .args(["--raw-chan", &channels.to_string()])
                .args(quality)
                .arg("-")
                .arg(output);
        }
        Tool::Ffmpeg => {
            let format = if bits == 16 { "s16le" } else { "s24le" };
            command
                .args(["-hide_banner", "-loglevel", "error", "-f", format])
                .args(["-ar", &rate.to_string(), "-ac", &channels.to_string()])
                .args(["-i", "-", "-vn", "-map_metadata", "-1"])
                .args(quality)
                .arg("-y")
                .arg(output);
        }
    }
    command
}

#[derive(Clone)]
pub struct Job {
    pub source: PathBuf,
    pub info: Option<TrackInfo>,
    pub target: PathBuf,
    /// Why the track is left out; `None` converts it.
    pub skip: Option<String>,
}

/// The target of every track and the reason a track is left out.
pub fn plan(
    pattern: &str,
    destination: Option<&Path>,
    preset: &Preset,
    tracks: &[(PathBuf, Option<TrackInfo>)],
    exists: &dyn Fn(&Path) -> bool,
) -> Result<Vec<Job>, String> {
    let pattern = if pattern.trim().is_empty() {
        rename::DEFAULT_PATTERN
    } else {
        pattern
    };
    let script = Script::parse(pattern)?;
    let options = rename::Options {
        pattern: pattern.to_owned(),
        destination: destination.map(Path::to_path_buf),
    };
    let extension = OsStr::new(preset.extension);
    let mut jobs: Vec<Job> = tracks
        .iter()
        .map(|(source, info)| {
            // A CUE track's folder is the sheet; keep the audio's folder.
            let base = crate::cue::reference(source).map_or(source.as_path(), |(sheet, _)| sheet);
            let target = rename::target_with_extension(
                &script,
                &options,
                base,
                info.as_ref(),
                Some(extension),
            );
            let skip = if target.as_os_str().len() > 259 {
                Some("Path is longer than 259 characters".to_owned())
            } else if path_key(&target) == path_key(source) {
                Some("Same file as the source".to_owned())
            } else if exists(&target) {
                Some("A file with this name already exists".to_owned())
            } else {
                None
            };
            Job {
                source: source.clone(),
                info: info.clone(),
                target,
                skip,
            }
        })
        .collect();
    let mut targets: HashMap<String, Vec<usize>> = HashMap::new();
    for (index, job) in jobs.iter().enumerate() {
        if job.skip.is_none() {
            targets
                .entry(path_key(&job.target))
                .or_default()
                .push(index);
        }
    }
    for indices in targets.values().filter(|indices| indices.len() > 1) {
        for &index in indices {
            jobs[index].skip = Some("Another track gets the same name".to_owned());
        }
    }
    Ok(jobs)
}

#[derive(Debug)]
pub enum Event {
    Started(usize),
    Progress(usize, f32),
    Finished(usize, Result<(), String>),
    /// All workers stopped.
    Done,
}

pub struct Run {
    pub events: mpsc::Receiver<Event>,
    cancel: Arc<AtomicBool>,
}

impl Run {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

pub struct Batch {
    /// (index in the dialog, source, tags, target)
    pub jobs: Vec<(usize, PathBuf, Option<TrackInfo>, PathBuf)>,
    pub encoder: Encoder,
    pub preset: &'static Preset,
    pub replay_gain: ReplayGain,
    pub workers: usize,
}

/// Starts the worker threads. `repaint` wakes the UI after each event.
pub fn start(batch: Batch, repaint: impl Fn() + Send + Sync + 'static) -> Run {
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let workers = batch.workers.clamp(1, batch.jobs.len().max(1));
    let batch = Arc::new(batch);
    let next = Arc::new(AtomicUsize::new(0));
    let running = Arc::new(AtomicUsize::new(workers));
    let repaint = Arc::new(repaint);
    for _ in 0..workers {
        let (batch, next, running, cancel, tx, repaint) = (
            batch.clone(),
            next.clone(),
            running.clone(),
            cancel.clone(),
            tx.clone(),
            repaint.clone(),
        );
        std::thread::spawn(move || {
            loop {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let slot = next.fetch_add(1, Ordering::Relaxed);
                let Some((index, source, info, target)) = batch.jobs.get(slot) else {
                    break;
                };
                let index = *index;
                let _ = tx.send(Event::Started(index));
                repaint();
                let mut last = Instant::now();
                let progress = |fraction: f32| {
                    if last.elapsed() >= Duration::from_millis(150) {
                        last = Instant::now();
                        let _ = tx.send(Event::Progress(index, fraction));
                        repaint();
                    }
                };
                let result = convert_one(source, info.as_ref(), target, &batch, &cancel, progress);
                let _ = tx.send(Event::Finished(index, result));
                repaint();
            }
            if running.fetch_sub(1, Ordering::AcqRel) == 1 {
                let _ = tx.send(Event::Done);
                repaint();
            }
        });
    }
    Run { events: rx, cancel }
}

pub const CANCELLED: &str = "Cancelled";

/// The unfinished file, renamed to `target` once everything worked.
fn temp_path(target: &Path) -> PathBuf {
    let stem = target.file_stem().unwrap_or_default().to_string_lossy();
    let extension = target.extension().unwrap_or_default().to_string_lossy();
    target.with_file_name(format!("{stem}.converting.{extension}"))
}

fn convert_one(
    source_path: &Path,
    info: Option<&TrackInfo>,
    target: &Path,
    batch: &Batch,
    cancel: &AtomicBool,
    mut progress: impl FnMut(f32),
) -> Result<(), String> {
    if crate::stream::is_stream(source_path) {
        return Err(crate::stream::NO_END.into());
    }
    let mut source = Source::open_with_options(source_path, OutputOptions::default())?;
    let channels = source.info.channels;
    if channels > batch.preset.max_channels {
        return Err(format!(
            "{} holds at most {} channels; this track has {channels}",
            batch.preset.label, batch.preset.max_channels
        ));
    }
    let bits = match source.info.kind {
        SampleKind::Integer(bits) if bits <= 16 => 16,
        _ => 24,
    };
    let pcm = Pcm {
        rate: source.info.rate,
        channels,
        bits,
    };
    let total = source
        .duration
        .map(|duration| duration.as_secs_f64() * f64::from(pcm.rate))
        .filter(|frames| *frames > 0.0);
    let mut report = |frames: u64| {
        if let Some(total) = total {
            progress((frames as f64 / total).min(1.0) as f32);
        }
    };
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("Cannot create folder: {error}"))?;
    }
    let temp = temp_path(target);
    let _ = fs::remove_file(&temp);
    let result = (|| {
        match &batch.encoder {
            Encoder::Builtin => {
                let mask = source.info.mask;
                write_wav(&mut source, pcm, mask, &temp, cancel, &mut report)?
            }
            Encoder::Tool(tool, exe) => encode(
                &mut source,
                *tool,
                exe,
                batch.preset,
                pcm,
                &temp,
                cancel,
                &mut report,
            )?,
        }
        copy_tags(source_path, info, &temp, batch.replay_gain)?;
        if batch.replay_gain == ReplayGain::Scan {
            crate::gain::scan_and_write(&temp)?;
        }
        if target.exists() {
            return Err("A file with this name appeared meanwhile".to_owned());
        }
        fs::rename(&temp, target).map_err(|error| error.to_string())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

enum Feed {
    Cancelled,
    Decode(String),
    Write(io::Error),
}

/// Decodes the whole source into `out` as raw PCM; returns the frame count.
fn feed(
    source: &mut Source,
    pcm: Pcm,
    out: &mut impl Write,
    cancel: &AtomicBool,
    report: &mut impl FnMut(u64),
) -> Result<u64, Feed> {
    let channels = u64::from(pcm.channels.max(1));
    let mut scratch = None;
    let mut bytes = Vec::new();
    let mut frames = 0u64;
    while let Some(samples) = source.next::<i32>(&mut scratch).map_err(Feed::Decode)? {
        if cancel.load(Ordering::Relaxed) {
            return Err(Feed::Cancelled);
        }
        bytes.clear();
        if pcm.bits == 16 {
            for &sample in samples.iter() {
                bytes.extend_from_slice(&((sample >> 16) as i16).to_le_bytes());
            }
        } else {
            for &sample in samples.iter() {
                bytes.extend_from_slice(&(sample >> 8).to_le_bytes()[..3]);
            }
        }
        out.write_all(&bytes).map_err(Feed::Write)?;
        frames += samples.len() as u64 / channels;
        report(frames);
    }
    Ok(frames)
}

#[allow(clippy::too_many_arguments)]
fn encode(
    source: &mut Source,
    tool: Tool,
    exe: &Path,
    preset: &Preset,
    pcm: Pcm,
    output: &Path,
    cancel: &AtomicBool,
    report: &mut impl FnMut(u64),
) -> Result<(), String> {
    let mut command = command(tool, exe, preset, pcm, output);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("Cannot start {}: {error}", tool.exe()))?;
    let stderr = child.stderr.take();
    let log = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(mut stderr) = stderr {
            let _ = stderr.read_to_string(&mut text);
        }
        text
    });
    let fed = match child.stdin.take() {
        Some(stdin) => {
            let mut stdin = io::BufWriter::with_capacity(1 << 16, stdin);
            let fed = feed(source, pcm, &mut stdin, cancel, report);
            match fed {
                Ok(_) => stdin.flush().map_err(Feed::Write),
                Err(error) => Err(error),
            }
        }
        None => Err(Feed::Decode("No pipe to the encoder".into())),
    };
    if matches!(fed, Err(Feed::Cancelled | Feed::Decode(_))) {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|error| error.to_string())?;
    let log = log.join().unwrap_or_default();
    let tail = log
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .unwrap_or("")
        .to_owned();
    match fed {
        Err(Feed::Cancelled) => return Err(CANCELLED.to_owned()),
        Err(Feed::Decode(error)) => return Err(error),
        Err(Feed::Write(error)) if tail.is_empty() => {
            return Err(format!("{} stopped: {error}", tool.label()));
        }
        _ => {}
    }
    if !status.success() || matches!(fed, Err(Feed::Write(_))) {
        return Err(if tail.is_empty() {
            format!("{} failed ({status})", tool.label())
        } else {
            format!("{}: {tail}", tool.label())
        });
    }
    Ok(())
}

/// Writes a WAV file; WAVE_FORMAT_EXTENSIBLE for more than two channels or
/// more than 16 bits, as the format asks for.
fn write_wav(
    source: &mut Source,
    pcm: Pcm,
    mask: u32,
    output: &Path,
    cancel: &AtomicBool,
    report: &mut impl FnMut(u64),
) -> Result<(), String> {
    let file = fs::File::create(output).map_err(|error| error.to_string())?;
    let mut out = BufWriter::with_capacity(1 << 16, file);
    let extensible = pcm.channels > 2 || pcm.bits > 16;
    let header = wav_header(pcm, mask, extensible, 0);
    out.write_all(&header).map_err(|error| error.to_string())?;
    let frames = match feed(source, pcm, &mut out, cancel, report) {
        Ok(frames) => frames,
        Err(Feed::Cancelled) => return Err(CANCELLED.to_owned()),
        Err(Feed::Decode(error)) => return Err(error),
        Err(Feed::Write(error)) => return Err(error.to_string()),
    };
    let data = frames * u64::from(pcm.channels) * u64::from(pcm.bits / 8);
    let data = u32::try_from(data).map_err(|_| "WAV files cannot be larger than 4 GB")?;
    let mut file = out.into_inner().map_err(|error| error.to_string())?;
    file.seek(SeekFrom::Start(0))
        .and_then(|_| file.write_all(&wav_header(pcm, mask, extensible, data)))
        .map_err(|error| error.to_string())?;
    if data % 2 == 1 {
        file.seek(SeekFrom::End(0))
            .and_then(|_| file.write_all(&[0]))
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn wav_header(pcm: Pcm, mask: u32, extensible: bool, data: u32) -> Vec<u8> {
    let block = pcm.channels * (pcm.bits / 8);
    let format_size: u32 = if extensible { 40 } else { 16 };
    let riff = 4 + (8 + format_size) + 8 + data + data % 2;
    let mut header = Vec::with_capacity(68);
    header.extend_from_slice(b"RIFF");
    header.extend_from_slice(&riff.to_le_bytes());
    header.extend_from_slice(b"WAVEfmt ");
    header.extend_from_slice(&format_size.to_le_bytes());
    header.extend_from_slice(&(if extensible { 0xFFFE_u16 } else { 1 }).to_le_bytes());
    header.extend_from_slice(&pcm.channels.to_le_bytes());
    header.extend_from_slice(&pcm.rate.to_le_bytes());
    header.extend_from_slice(&(pcm.rate * u32::from(block)).to_le_bytes());
    header.extend_from_slice(&block.to_le_bytes());
    header.extend_from_slice(&pcm.bits.to_le_bytes());
    if extensible {
        header.extend_from_slice(&22u16.to_le_bytes());
        header.extend_from_slice(&pcm.bits.to_le_bytes());
        header.extend_from_slice(&mask.to_le_bytes());
        // KSDATAFORMAT_SUBTYPE_PCM
        header.extend_from_slice(&[
            0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38,
            0x9B, 0x71,
        ]);
    }
    header.extend_from_slice(b"data");
    header.extend_from_slice(&data.to_le_bytes());
    header
}

const REPLAY_GAIN_KEYS: [lofty::tag::ItemKey; 4] = [
    lofty::tag::ItemKey::ReplayGainTrackGain,
    lofty::tag::ItemKey::ReplayGainTrackPeak,
    lofty::tag::ItemKey::ReplayGainAlbumGain,
    lofty::tag::ItemKey::ReplayGainAlbumPeak,
];

/// Copies tags and covers of the source (or the cached tags of a CUE track)
/// into the converted file, replacing whatever the encoder wrote.
fn copy_tags(
    source: &Path,
    info: Option<&TrackInfo>,
    target: &Path,
    replay_gain: ReplayGain,
) -> Result<(), String> {
    use lofty::{
        config::WriteOptions,
        file::{AudioFile, TaggedFileExt},
        tag::{Tag, TagExt},
    };
    let mut file = lofty::read_from_path(target).map_err(|error| error.to_string())?;
    let tag_type = file.primary_tag_type();
    let mut tag = source_tag(source, info).unwrap_or_else(|| Tag::new(tag_type));
    tag.re_map(tag_type);
    if replay_gain != ReplayGain::Keep {
        for key in REPLAY_GAIN_KEYS {
            tag.remove_key(key);
        }
    }
    let existing: Vec<_> = file.tags().iter().map(|tag| tag.tag_type()).collect();
    for tag_type in existing {
        file.remove(tag_type);
    }
    if tag.is_empty() && tag.picture_count() == 0 {
        return Ok(());
    }
    file.insert_tag(tag);
    file.save_to_path(target, WriteOptions::default())
        .map_err(|error| format!("Cannot write tags: {error}"))
}

fn source_tag(source: &Path, info: Option<&TrackInfo>) -> Option<lofty::tag::Tag> {
    use lofty::file::TaggedFileExt;
    if crate::cue::reference(source).is_none()
        && let Ok(local) = crate::archive::local(source)
        && let Ok(file) = lofty::read_from_path(local)
        && let Some(tag) = file.primary_tag().or_else(|| file.first_tag())
    {
        return Some(tag.clone());
    }
    info.map(tag_from_info)
}

fn tag_from_info(info: &TrackInfo) -> lofty::tag::Tag {
    use lofty::tag::{ItemKey, Tag, TagType};
    let mut tag = Tag::new(TagType::VorbisComments);
    let mut set = |key, value: &str| {
        if !value.trim().is_empty() {
            tag.insert_text(key, value.to_owned());
        }
    };
    set(ItemKey::TrackTitle, &info.title);
    set(ItemKey::TrackArtist, &info.artist);
    set(ItemKey::AlbumTitle, &info.album);
    set(ItemKey::AlbumArtist, &info.album_artist);
    set(ItemKey::Genre, &info.genre);
    if let Some(year) = info.year {
        set(ItemKey::RecordingDate, &year.to_string());
    }
    if let Some(number) = info.number {
        set(ItemKey::TrackNumber, &number.to_string());
    }
    if let Some(disc) = info.disc {
        set(ItemKey::DiscNumber, &disc.to_string());
    }
    tag
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg_attr(not(windows), allow(dead_code))]
    fn info(title: &str, number: u32) -> TrackInfo {
        TrackInfo {
            title: title.into(),
            artist: "Artist".into(),
            album_artist: "Artist".into(),
            album: "Album".into(),
            year: Some(2020),
            number: Some(number),
            ..Default::default()
        }
    }

    // Windows path rules: drive letters, backslashes, case-insensitive names.
    #[cfg(windows)]
    #[test]
    fn plans_targets_with_the_new_extension_and_flags_conflicts() {
        let tracks = vec![
            (PathBuf::from(r"C:\In\a.flac"), Some(info("One", 1))),
            (PathBuf::from(r"C:\In\b.flac"), Some(info("Two", 2))),
            (PathBuf::from(r"C:\In\c.flac"), Some(info("Two", 2))),
        ];
        let exists = |path: &Path| path.ends_with(r"Artist\2020 - Album\02 Two.mp3");
        let jobs = plan(
            "",
            Some(Path::new(r"D:\Out")),
            preset("mp3-v0"),
            &tracks[..2],
            &exists,
        )
        .unwrap();
        assert_eq!(
            jobs[0].target,
            PathBuf::from(r"D:\Out\Artist\2020 - Album\01 One.mp3")
        );
        assert!(jobs[0].skip.is_none());
        assert!(jobs[1].skip.as_deref().unwrap().contains("already exists"));

        let jobs = plan(
            "",
            Some(Path::new(r"D:\Out")),
            preset("mp3-v0"),
            &tracks,
            &|_| false,
        )
        .unwrap();
        assert!(jobs[0].skip.is_none());
        assert!(jobs[1].skip.as_deref().unwrap().contains("same name"));
        assert!(jobs[2].skip.is_some());
    }

    // Windows path rules: drive letters, backslashes, case-insensitive names.
    #[cfg(windows)]
    #[test]
    fn same_name_next_to_the_source() {
        let tracks = vec![(PathBuf::from(r"C:\In\song.flac"), Some(info("x", 1)))];
        let jobs = plan("%filename%", None, preset("opus-128"), &tracks, &|_| false).unwrap();
        assert_eq!(jobs[0].target, PathBuf::from(r"C:\In\song.opus"));
        let jobs = plan("%filename%", None, preset("flac"), &tracks, &|_| false).unwrap();
        assert_eq!(jobs[0].skip.as_deref(), Some("Same file as the source"));
    }

    #[test]
    fn builds_raw_pcm_command_lines() {
        let pcm = Pcm {
            rate: 44_100,
            channels: 2,
            bits: 24,
        };
        let args = |tool, preset_id| {
            command(
                tool,
                Path::new("enc.exe"),
                preset(preset_id),
                pcm,
                Path::new("out"),
            )
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(" ")
        };
        let flac = args(Tool::Flac, "flac-8");
        assert!(flac.contains("--bps=24") && flac.contains("--sample-rate=44100"));
        assert!(flac.contains("-8") && flac.ends_with("-o out -"));
        let lame = args(Tool::Lame, "mp3-v0");
        assert!(lame.contains("-r -s 44.1 --bitwidth 24") && lame.ends_with("-V 0 - out"));
        let opus = args(Tool::Opusenc, "opus-160");
        assert!(opus.contains("--raw-rate 44100") && opus.contains("--bitrate 160"));
        let ffmpeg = args(Tool::Ffmpeg, "opus-160");
        assert!(ffmpeg.contains("-f s24le -ar 44100 -ac 2 -i -"));
        assert!(ffmpeg.contains("-c:a libopus -b:a 160k"));
    }

    #[test]
    fn picks_the_dedicated_encoder_then_ffmpeg() {
        let mut tools = Tools::default();
        assert!(encoder(preset("flac"), &tools).is_err());
        assert_eq!(encoder(preset("wav"), &tools), Ok(Encoder::Builtin));
        tools.0.insert(Tool::Ffmpeg, PathBuf::from("ffmpeg.exe"));
        assert!(matches!(
            encoder(preset("flac"), &tools),
            Ok(Encoder::Tool(Tool::Ffmpeg, _))
        ));
        tools.0.insert(Tool::Flac, PathBuf::from("flac.exe"));
        assert!(matches!(
            encoder(preset("flac"), &tools),
            Ok(Encoder::Tool(Tool::Flac, _))
        ));
    }

    #[test]
    fn converts_to_wav_with_tags_and_progress() {
        use lofty::{
            file::TaggedFileExt,
            tag::{Accessor, ItemKey},
        };
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("tone.wav");
        crate::audio::setup::tone(&source, 48_000).unwrap();
        crate::tagging::write(
            &source,
            crate::tagging::Edit {
                title: "Tone",
                track: "1",
                ..Default::default()
            },
        )
        .unwrap();
        crate::gain::scan_and_write(&source).unwrap();
        let target = directory.path().join("out").join("tone copy.wav");
        let batch = Batch {
            jobs: vec![(0, source.clone(), None, target.clone())],
            encoder: Encoder::Builtin,
            preset: preset("wav"),
            replay_gain: ReplayGain::Remove,
            workers: 2,
        };
        let run = start(batch, || {});
        let mut finished = None;
        for event in run.events.iter() {
            match event {
                Event::Finished(0, result) => finished = Some(result),
                Event::Done => break,
                _ => {}
            }
        }
        assert_eq!(finished, Some(Ok(())));
        let mut decoded = Source::open(&target).unwrap();
        assert_eq!(decoded.info.rate, 48_000);
        let mut scratch = None;
        let mut frames = 0;
        while let Some(samples) = decoded.next::<f32>(&mut scratch).unwrap() {
            frames += samples.len();
        }
        assert!(frames > 0);
        let file = lofty::read_from_path(&target).unwrap();
        let tag = file.primary_tag().unwrap();
        assert_eq!(tag.title().as_deref(), Some("Tone"));
        assert!(tag.get_string(ItemKey::ReplayGainTrackGain).is_none());
        assert!(
            !directory
                .path()
                .join("out")
                .join("tone copy.converting.wav")
                .exists()
        );
    }

    #[test]
    fn converts_several_files_in_parallel() {
        let directory = tempfile::tempdir().unwrap();
        let mut jobs = Vec::new();
        for index in 0..5 {
            let source = directory.path().join(format!("tone{index}.wav"));
            crate::audio::setup::tone(&source, 44_100).unwrap();
            let target = directory
                .path()
                .join("out")
                .join(format!("copy{index}.wav"));
            jobs.push((index, source, None, target));
        }
        let targets: Vec<PathBuf> = jobs.iter().map(|job| job.3.clone()).collect();
        let run = start(
            Batch {
                jobs,
                encoder: Encoder::Builtin,
                preset: preset("wav"),
                replay_gain: ReplayGain::Keep,
                workers: 3,
            },
            || {},
        );
        let mut finished = Vec::new();
        for event in run.events.iter() {
            match event {
                Event::Finished(index, result) => {
                    assert_eq!(result, Ok(()));
                    finished.push(index);
                }
                Event::Done => break,
                _ => {}
            }
        }
        finished.sort_unstable();
        assert_eq!(finished, [0, 1, 2, 3, 4]);
        assert!(targets.iter().all(|target| Source::open(target).is_ok()));
    }

    #[test]
    fn cancelling_removes_the_unfinished_file() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("tone.wav");
        crate::audio::setup::tone(&source, 48_000).unwrap();
        let target = directory.path().join("copy.wav");
        let batch = Batch {
            jobs: vec![(0, source, None, target.clone())],
            encoder: Encoder::Builtin,
            preset: preset("wav"),
            replay_gain: ReplayGain::Keep,
            workers: 1,
        };
        let run = start(batch, || {});
        run.cancel();
        for event in run.events.iter() {
            if let Event::Done = event {
                break;
            }
        }
        assert!(!directory.path().join("copy.converting.wav").exists());
    }

    /// Needs FFmpeg on PATH: `cargo test -- --ignored ffmpeg`. Converts a
    /// tagged FLAC with a cover into every format and checks tags and cover.
    #[test]
    #[ignore]
    fn ffmpeg_converts_with_tags_and_cover() {
        use lofty::{
            file::TaggedFileExt,
            tag::{Accessor, ItemKey},
        };
        let tools = Tools::locate(&Settings::default());
        let ffmpeg = tools
            .get(Tool::Ffmpeg)
            .expect("FFmpeg on PATH")
            .to_path_buf();
        let directory = tempfile::tempdir().unwrap();
        let cover = directory.path().join("cover.png");
        let source = directory.path().join("tone.flac");
        let run_ffmpeg = |args: &[&str]| {
            let status = Command::new(&ffmpeg)
                .args(["-hide_banner", "-loglevel", "error"])
                .args(args)
                .status()
                .unwrap();
            assert!(status.success());
        };
        run_ffmpeg(&[
            "-f",
            "lavfi",
            "-i",
            "color=c=red:s=64x64:d=1",
            "-frames:v",
            "1",
            cover.to_str().unwrap(),
        ]);
        run_ffmpeg(&[
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=3",
            "-i",
            cover.to_str().unwrap(),
            "-map",
            "0:a",
            "-map",
            "1:v",
            "-c:a",
            "flac",
            "-c:v",
            "png",
            "-disposition:v",
            "attached_pic",
            "-metadata",
            "title=Tone",
            "-metadata",
            "artist=Someone",
            "-metadata",
            "REPLAYGAIN_TRACK_GAIN=-3.00 dB",
            source.to_str().unwrap(),
        ]);
        for id in ["flac", "mp3-v2", "opus-128", "aac-256", "wav"] {
            let preset = preset(id);
            let target = directory
                .path()
                .join("out")
                .join(format!("tone.{}", preset.extension));
            let encoder = encoder(preset, &tools).unwrap();
            let run = start(
                Batch {
                    jobs: vec![(0, source.clone(), None, target.clone())],
                    encoder,
                    preset,
                    replay_gain: ReplayGain::Keep,
                    workers: 1,
                },
                || {},
            );
            for event in run.events.iter() {
                match event {
                    Event::Finished(_, result) => assert_eq!(result, Ok(()), "{id}"),
                    Event::Done => break,
                    _ => {}
                }
            }
            assert!(Source::open(&target).is_ok(), "{id} does not play");
            let file = lofty::read_from_path(&target).unwrap();
            let tag = file.primary_tag().unwrap_or_else(|| panic!("{id}: no tag"));
            assert_eq!(tag.title().as_deref(), Some("Tone"), "{id}");
            assert_eq!(tag.artist().as_deref(), Some("Someone"), "{id}");
            assert!(
                tag.get_string(ItemKey::ReplayGainTrackGain).is_some(),
                "{id}: ReplayGain lost"
            );
            if id != "wav" {
                assert_eq!(tag.picture_count(), 1, "{id}: cover lost");
            }
        }
    }
}
