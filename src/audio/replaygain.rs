use std::path::Path;

use lofty::{
    config::ParseOptions,
    file::{AudioFile, FileType, TaggedFileExt},
    ogg::OpusFile,
    tag::ItemKey,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub enum Mode {
    #[default]
    Off,
    Track,
    Album,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct Settings {
    pub mode: Mode,
    pub preamp_db: i8,
}

impl Settings {
    pub fn enabled(self) -> bool {
        self.mode != Mode::Off
    }

    pub fn factor(self, path: &Path) -> Option<f32> {
        if !self.enabled() {
            return None;
        }
        let file = lofty::read_from_path(path).ok()?;
        let tags = || file.primary_tag().into_iter().chain(file.tags());
        let find = |key| tags().find_map(|tag| tag.get_string(key).and_then(number));
        let mut track_gain = find(ItemKey::ReplayGainTrackGain);
        let track_peak = find(ItemKey::ReplayGainTrackPeak);
        let mut album_gain = find(ItemKey::ReplayGainAlbumGain);
        let album_peak = find(ItemKey::ReplayGainAlbumPeak);
        if track_gain.is_none() && album_gain.is_none() && file.file_type() == FileType::Opus {
            (track_gain, album_gain) = r128_gains(path);
        }
        let (gain, peak) = if self.mode == Mode::Album && album_gain.is_some() {
            (album_gain, album_peak)
        } else {
            (track_gain, track_peak)
        };
        Some(linear(gain?, self.preamp_db, peak))
    }
}

/// Opus files carry EBU R128 gains (RFC 7845) instead of ReplayGain tags:
/// Q7.8 fixed-point dB relative to -23 LUFS. Lofty drops these unknown keys
/// from its generic tag, so read the Vorbis comments directly.
fn r128_gains(path: &Path) -> (Option<f32>, Option<f32>) {
    let Ok(mut file) = std::fs::File::open(path) else {
        return (None, None);
    };
    let Ok(opus) = OpusFile::read_from(&mut file, ParseOptions::new().read_properties(false))
    else {
        return (None, None);
    };
    let comments = opus.vorbis_comments();
    let gain = |key| comments.get(key).and_then(r128_to_replaygain);
    (gain("R128_TRACK_GAIN"), gain("R128_ALBUM_GAIN"))
}

/// ReplayGain 2.0 targets -18 LUFS, 5 dB louder than R128's -23 LUFS.
fn r128_to_replaygain(value: &str) -> Option<f32> {
    let q78 = value.trim().parse::<i16>().ok()?;
    Some(f32::from(q78) / 256.0 + 5.0)
}

fn number(value: &str) -> Option<f32> {
    let value = value.trim();
    let numeric = if value
        .as_bytes()
        .get(value.len().saturating_sub(2)..)
        .is_some_and(|suffix| suffix.eq_ignore_ascii_case(b"db"))
    {
        value.get(..value.len() - 2)?.trim_end()
    } else {
        value
    };
    numeric
        .parse::<f32>()
        .ok()
        .filter(|value| value.is_finite())
}

fn linear(gain_db: f32, preamp_db: i8, peak: Option<f32>) -> f32 {
    let db = (gain_db + f32::from(preamp_db.clamp(-24, 12))).clamp(-60.0, 30.0);
    let peak = peak
        .filter(|&peak| peak > 0.0 && peak.is_finite())
        .unwrap_or(1.0);
    10_f32.powf(db / 20.0).min(1.0 / peak)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn applies_decibels_and_prevents_peak_clipping() {
        assert_eq!(number(" -6.0 DB "), Some(-6.0));
        assert_eq!(number("NaN"), None);
        assert!((linear(-6.0, 0, Some(0.9)) - 0.501_187).abs() < 0.000_001);
        assert!((linear(6.0, 3, Some(0.8)) - 1.25).abs() < 0.000_001);
        assert_eq!(linear(12.0, 0, None), 1.0);
    }

    #[test]
    fn converts_opus_r128_gains_to_replaygain() {
        assert_eq!(r128_to_replaygain("0"), Some(5.0));
        assert_eq!(r128_to_replaygain(" -2560 "), Some(-5.0));
        assert_eq!(r128_to_replaygain("40000"), None);
    }

    #[test]
    fn reads_r128_track_gain_from_opus_files() {
        use lofty::{config::WriteOptions, tag::Accessor as _};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tagged.opus");
        std::fs::write(&path, include_bytes!("testdata/sine-1s.opus")).unwrap();
        let mut file = std::fs::File::open(&path).unwrap();
        let mut opus = OpusFile::read_from(&mut file, ParseOptions::new()).unwrap();
        drop(file);
        let comments = opus.vorbis_comments_mut();
        comments.set_title("Sine".into());
        comments.insert("R128_TRACK_GAIN".into(), "-2816".into());
        opus.save_to_path(&path, WriteOptions::default()).unwrap();
        let settings = Settings {
            mode: Mode::Album,
            preamp_db: 0,
        };
        // -2816 / 256 = -11 dB relative to -23 LUFS, which is -6 dB of ReplayGain.
        let factor = settings.factor(&path).unwrap();
        assert!((factor - 0.501_187).abs() < 0.000_01, "{factor}");
    }
}
