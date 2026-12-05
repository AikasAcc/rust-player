//! Formats Symphonia and the other built-in decoders cannot read, decoded by
//! an FFmpeg the user installed. FFmpeg writes raw samples to a pipe; seeking
//! starts it again at the new position. `ffprobe` next to it reports the
//! format, the duration and the tags.

use std::{
    io::{BufReader, Read},
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Command, Stdio},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use symphonia::core::conv::ConvertibleSample;

use super::decoder::{SampleKind, SourceFormat};

/// Extensions handed to FFmpeg when decoding through it is on.
pub const EXTENSIONS: &[&str] = &[
    "mpc", "mp+", "mpp", "tak", "tta", "wma", "ac3", "eac3", "dts", "ofr", "ofs", "shn", "spx",
    "ra", "amr", "au", "mlp", "thd",
];

static ENABLED: AtomicBool = AtomicBool::new(false);
static PROGRAM: RwLock<Option<PathBuf>> = RwLock::new(None);

/// Turns decoding through FFmpeg on with the program at `program`, or off.
/// Looking for the program touches the disk, so callers run this off the UI
/// thread.
pub fn configure(enabled: bool, program: Option<PathBuf>) {
    if let Ok(mut slot) = PROGRAM.write() {
        *slot = program;
    }
    ENABLED.store(enabled, Ordering::Relaxed);
}

/// Applies the setting: looks for FFmpeg on a worker (the converter's path,
/// else `PATH`) and turns decoding through it on once that is done.
pub fn apply(enabled: bool, converter: &crate::convert::Settings) {
    if !enabled {
        configure(false, None);
        return;
    }
    let converter = converter.clone();
    std::thread::spawn(move || {
        let tools = crate::convert::Tools::locate(&converter);
        let program = tools
            .get(crate::convert::Tool::Ffmpeg)
            .map(Path::to_path_buf);
        configure(true, program);
    });
}

/// The FFmpeg in use, when decoding through it is on and it was found.
pub fn program() -> Option<PathBuf> {
    if !ENABLED.load(Ordering::Relaxed) {
        return None;
    }
    PROGRAM.read().ok()?.clone()
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub fn is_extension(extension: &str) -> bool {
    EXTENSIONS
        .iter()
        .any(|kind| extension.eq_ignore_ascii_case(kind))
}

/// True when this file goes to FFmpeg: decoding through it is on and the
/// extension is one the built-in decoders lack. Checks no file.
pub fn handles(path: &Path) -> bool {
    enabled()
        && path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(is_extension)
}

fn quiet(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// `ffprobe.exe` beside the FFmpeg program.
fn probe_program(ffmpeg: &Path) -> PathBuf {
    let name = if cfg!(windows) {
        "ffprobe.exe"
    } else {
        "ffprobe"
    };
    ffmpeg.with_file_name(name)
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Probe {
    pub codec: String,
    pub rate: u32,
    pub channels: u16,
    /// Integer bits, or `None` for floating point (lossy codecs).
    pub bits: Option<u16>,
    pub duration: Option<Duration>,
    pub tags: Vec<(String, String)>,
}

impl Probe {
    pub fn tag(&self, keys: &[&str]) -> Option<&str> {
        keys.iter().find_map(|key| {
            self.tags
                .iter()
                .find(|(name, value)| name.eq_ignore_ascii_case(key) && !value.trim().is_empty())
                .map(|(_, value)| value.trim())
        })
    }

    /// Track or disc numbers such as "3/12".
    pub fn number(&self, keys: &[&str]) -> Option<u32> {
        self.tag(keys)?
            .split('/')
            .next()?
            .trim()
            .parse()
            .ok()
            .filter(|&number| number > 0)
    }

    pub fn year(&self) -> Option<u16> {
        let date = self.tag(&["date", "year", "WM/Year"])?;
        date.get(..4)?.parse().ok().filter(|&year| year > 0)
    }
}

/// Reads ffprobe's JSON for the first audio stream.
pub(crate) fn parse_probe(json: &str) -> Result<Probe, String> {
    let value: serde_json::Value = serde_json::from_str(json)
        .map_err(|error| format!("Unreadable ffprobe answer: {error}"))?;
    let stream = value
        .get("streams")
        .and_then(|streams| streams.as_array())
        .and_then(|streams| streams.first())
        .ok_or("FFmpeg found no audio in this file")?;
    let text = |object: &serde_json::Value, key: &str| {
        object
            .get(key)
            .and_then(|value| value.as_str())
            .unwrap_or_default()
            .to_owned()
    };
    let number = |object: &serde_json::Value, key: &str| {
        object.get(key).and_then(|value| {
            value
                .as_u64()
                .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
        })
    };
    let rate = number(stream, "sample_rate").unwrap_or(0) as u32;
    let channels = number(stream, "channels").unwrap_or(0) as u16;
    if !(1..=768_000).contains(&rate) {
        return Err("Unsupported source sample rate".into());
    }
    if !(1..=32).contains(&channels) {
        return Err("Unsupported source channel count".into());
    }
    let format = text(stream, "sample_fmt");
    let bits = if format.starts_with('s') || format.starts_with('u') {
        let declared = number(stream, "bits_per_raw_sample")
            .filter(|&bits| bits > 0)
            .or_else(|| number(stream, "bits_per_sample").filter(|&bits| bits > 0));
        let width = format
            .trim_start_matches(['s', 'u'])
            .trim_end_matches('p')
            .parse::<u64>()
            .unwrap_or(32);
        Some(declared.unwrap_or(width).min(32) as u16)
    } else {
        None
    };
    let mut codec = text(stream, "codec_long_name");
    if codec.is_empty() {
        codec = text(stream, "codec_name");
    }
    let format_section = value.get("format");
    let duration = format_section
        .and_then(|format| format.get("duration"))
        .or_else(|| stream.get("duration"))
        .and_then(|value| value.as_str())
        .and_then(|text| text.parse::<f64>().ok())
        .filter(|seconds| seconds.is_finite() && *seconds > 0.0)
        .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok());
    let mut tags = Vec::new();
    for section in [format_section, Some(stream)].into_iter().flatten() {
        if let Some(map) = section.get("tags").and_then(|tags| tags.as_object()) {
            for (key, value) in map {
                if let Some(value) = value.as_str()
                    && !tags
                        .iter()
                        .any(|(name, _): &(String, String)| name.eq_ignore_ascii_case(key))
                {
                    tags.push((key.clone(), value.to_owned()));
                }
            }
        }
    }
    Ok(Probe {
        codec,
        rate,
        channels,
        bits,
        duration,
        tags,
    })
}

/// Asks ffprobe about `path`.
pub fn probe(path: &Path) -> Result<Probe, String> {
    let ffmpeg = program().ok_or("Decoding through FFmpeg is off or FFmpeg was not found")?;
    let ffprobe = probe_program(&ffmpeg);
    if !ffprobe.is_file() {
        return Err("ffprobe was not found next to FFmpeg".into());
    }
    let output = quiet(
        Command::new(&ffprobe)
            .args([
                "-v",
                "error",
                "-select_streams",
                "a:0",
                "-show_entries",
                "stream=codec_name,codec_long_name,sample_rate,channels,sample_fmt,\
                 bits_per_raw_sample,bits_per_sample,duration:stream_tags:format=duration:format_tags",
                "-of",
                "json",
            ])
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    )
    .output()
    .map_err(|error| format!("Cannot start ffprobe: {error}"))?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);
        let message = message.lines().last().unwrap_or("ffprobe failed").trim();
        return Err(format!("FFmpeg cannot read this file: {message}"));
    }
    parse_probe(&String::from_utf8_lossy(&output.stdout))
}

/// The probe of a file FFmpeg decodes, for the library's tag reader.
pub fn metadata(path: &Path) -> Option<Probe> {
    program()?;
    probe(path).ok()
}

const FRAMES_PER_READ: usize = 4096;

pub(super) struct FfmpegSource {
    path: PathBuf,
    program: PathBuf,
    probe: Probe,
    child: Child,
    stdout: BufReader<ChildStdout>,
    errors: Arc<Mutex<String>>,
    bytes: Vec<u8>,
}

impl FfmpegSource {
    pub(super) fn open(
        path: &Path,
        gain: Option<f32>,
    ) -> Result<(Self, SourceFormat, Option<Duration>), String> {
        let program = program().ok_or("Decoding through FFmpeg is off or FFmpeg was not found")?;
        let probe = probe(path)?;
        let (child, stdout, errors) = start(&program, path, &probe, Duration::ZERO)?;
        let format = SourceFormat {
            codec: "FFmpeg",
            rate: probe.rate,
            channels: probe.channels,
            mask: if probe.channels >= 32 {
                u32::MAX
            } else {
                (1u32 << probe.channels) - 1
            },
            bits: probe.bits.map(u32::from),
            kind: probe.bits.map_or(SampleKind::Float32, SampleKind::Integer),
            gain,
        };
        let duration = probe.duration;
        Ok((
            Self {
                path: path.to_path_buf(),
                program,
                probe,
                child,
                stdout,
                errors,
                bytes: Vec::new(),
            },
            format,
            duration,
        ))
    }

    /// The codec FFmpeg reports, for the track properties.
    #[allow(dead_code)]
    pub(super) fn codec(&self) -> &str {
        &self.probe.codec
    }

    pub(super) fn seek(&mut self, position: Duration) -> Result<(), String> {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let (child, stdout, errors) = start(&self.program, &self.path, &self.probe, position)?;
        self.child = child;
        self.stdout = stdout;
        self.errors = errors;
        Ok(())
    }

    pub(super) fn next<T: ConvertibleSample>(&mut self) -> Result<Option<Vec<T>>, String> {
        let frame = 4 * usize::from(self.probe.channels);
        self.bytes.resize(FRAMES_PER_READ * frame, 0);
        let mut filled = 0;
        while filled < self.bytes.len() {
            match self.stdout.read(&mut self.bytes[filled..]) {
                Ok(0) => break,
                Ok(read) => filled += read,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) => return Err(format!("FFmpeg stopped: {error}")),
            }
        }
        let whole = filled - filled % frame;
        if whole == 0 {
            let status = self.child.wait().map_err(|error| error.to_string())?;
            if !status.success() {
                let errors = self
                    .errors
                    .lock()
                    .map(|text| text.clone())
                    .unwrap_or_default();
                let message = errors.lines().last().unwrap_or("").trim();
                return Err(if message.is_empty() {
                    "FFmpeg could not decode this file".to_owned()
                } else {
                    format!("FFmpeg could not decode this file: {message}")
                });
            }
            return Ok(None);
        }
        let integer = self.probe.bits.is_some();
        Ok(Some(
            self.bytes[..whole]
                .as_chunks::<4>()
                .0
                .iter()
                .map(|&bytes| {
                    if integer {
                        T::from_sample(i32::from_le_bytes(bytes))
                    } else {
                        T::from_sample(f32::from_le_bytes(bytes))
                    }
                })
                .collect(),
        ))
    }
}

impl Drop for FfmpegSource {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

type Started = (Child, BufReader<ChildStdout>, Arc<Mutex<String>>);

fn start(
    program: &Path,
    path: &Path,
    probe: &Probe,
    position: Duration,
) -> Result<Started, String> {
    let sample = if probe.bits.is_some() {
        "s32le"
    } else {
        "f32le"
    };
    let codec = if probe.bits.is_some() {
        "pcm_s32le"
    } else {
        "pcm_f32le"
    };
    let mut command = Command::new(program);
    command.args(["-v", "error", "-nostdin"]);
    if !position.is_zero() {
        command.args(["-ss", &format!("{:.6}", position.as_secs_f64())]);
    }
    command
        .arg("-i")
        .arg(path)
        .args([
            "-map", "0:a:0", "-vn", "-sn", "-dn", "-f", sample, "-acodec", codec,
        ])
        .args([
            "-ar",
            &probe.rate.to_string(),
            "-ac",
            &probe.channels.to_string(),
        ])
        .arg("-")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = quiet(&mut command)
        .spawn()
        .map_err(|error| format!("Cannot start FFmpeg: {error}"))?;
    let stdout = child.stdout.take().ok_or("FFmpeg gave no output pipe")?;
    let errors = Arc::new(Mutex::new(String::new()));
    if let Some(mut stderr) = child.stderr.take() {
        let errors = errors.clone();
        // Drained on its own thread so a chatty FFmpeg never blocks on a full pipe.
        std::thread::spawn(move || {
            let mut buffer = [0u8; 1024];
            while let Ok(read) = stderr.read(&mut buffer) {
                if read == 0 {
                    break;
                }
                if let Ok(mut text) = errors.lock()
                    && text.len() < 16 * 1024
                {
                    text.push_str(&String::from_utf8_lossy(&buffer[..read]));
                }
            }
        });
    }
    Ok((child, BufReader::with_capacity(64 * 1024, stdout), errors))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_probe() {
        let json = r#"{
            "streams": [{
                "codec_name": "musepack7",
                "codec_long_name": "Musepack SV7",
                "sample_fmt": "fltp",
                "sample_rate": "44100",
                "channels": 2,
                "bits_per_sample": 0,
                "tags": {"TITLE": "Ignored, format wins"}
            }],
            "format": {
                "duration": "183.506000",
                "tags": {"Title": "Song", "Artist": "Band", "Track": "3/12", "Year": "1999"}
            }
        }"#;
        let probe = parse_probe(json).unwrap();
        assert_eq!(probe.rate, 44100);
        assert_eq!(probe.channels, 2);
        assert_eq!(probe.bits, None);
        assert_eq!(probe.codec, "Musepack SV7");
        assert_eq!(probe.tag(&["title"]), Some("Song"));
        assert_eq!(probe.number(&["track"]), Some(3));
        assert_eq!(probe.year(), Some(1999));
        assert_eq!(probe.duration, Some(Duration::from_millis(183_506)));
    }

    #[test]
    fn integer_formats_keep_their_bits() {
        let json = r#"{"streams":[{"sample_fmt":"s32","sample_rate":"96000","channels":2,
            "bits_per_raw_sample":"24"}],"format":{}}"#;
        assert_eq!(parse_probe(json).unwrap().bits, Some(24));
        let json = r#"{"streams":[{"sample_fmt":"s16p","sample_rate":"44100","channels":1}],
            "format":{}}"#;
        assert_eq!(parse_probe(json).unwrap().bits, Some(16));
    }

    #[test]
    fn a_file_without_audio_is_an_error() {
        assert!(parse_probe(r#"{"streams":[],"format":{}}"#).is_err());
    }

    #[test]
    fn handles_only_listed_extensions_when_on() {
        configure(false, None);
        assert!(!handles(Path::new("a.mpc")));
        assert!(is_extension("MPC"));
        assert!(!is_extension("flac"));
    }
}

/// Needs FFmpeg and ffprobe on PATH: `cargo test -- --ignored ffmpeg_decodes`.
#[cfg(test)]
mod decoding_tests {
    use super::*;
    use crate::audio::decoder::Source;

    #[test]
    #[ignore]
    fn ffmpeg_decodes_and_seeks() -> Result<(), String> {
        let tools = crate::convert::Tools::locate(&crate::convert::Settings::default());
        let ffmpeg = tools
            .get(crate::convert::Tool::Ffmpeg)
            .ok_or("FFmpeg is not on PATH")?
            .to_path_buf();
        let folder = tempfile::tempdir().map_err(|error| error.to_string())?;
        for (name, codec) in [("tone.tta", "tta"), ("tone.wma", "wmav2")] {
            let file = folder.path().join(name);
            let status = Command::new(&ffmpeg)
                .args(["-v", "error", "-f", "lavfi", "-i"])
                .arg("sine=frequency=440:sample_rate=44100:duration=3")
                .args(["-ac", "2", "-c:a", codec, "-metadata", "title=Tone"])
                .arg(&file)
                .status()
                .map_err(|error| error.to_string())?;
            assert!(status.success(), "FFmpeg could not write {name}");
            configure(true, Some(ffmpeg.clone()));
            let probe = probe(&file)?;
            assert_eq!(probe.tag(&["title"]), Some("Tone"));
            let mut source = Source::open(&file)?;
            assert_eq!(source.info.rate, 44100);
            assert_eq!(source.info.channels, 2);
            let duration = source.duration.ok_or("no duration")?;
            assert!(
                (duration.as_secs_f64() - 3.0).abs() < 0.1,
                "{name}: {duration:?}"
            );
            let mut scratch = None;
            let mut frames = 0;
            while let Some(samples) = source.next::<f32>(&mut scratch)? {
                frames += samples.len() / 2;
            }
            assert!(
                (frames as i64 - 3 * 44100).abs() < 4096,
                "{name}: {frames} frames"
            );
            source.seek(Duration::from_secs(2))?;
            let mut after = 0;
            while let Some(samples) = source.next::<f32>(&mut scratch)? {
                after += samples.len() / 2;
            }
            assert!(
                (after as i64 - 44100).abs() < 4096,
                "{name}: {after} frames after seek"
            );
        }
        Ok(())
    }
}
