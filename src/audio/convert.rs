use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, WindowFunction, calculate_cutoff,
};

use super::decoder::SourceFormat;

const BLOCK: usize = 512;
/// The largest sinc table step count used for exact rational resampling.
/// 44.1 kHz to 192 kHz needs 640; odd rate pairs above this fall back to
/// interpolating between 256 steps.
const MAX_EXACT_STEPS: u32 = 1024;
/// Table steps between two input samples when the ratio is not a small
/// fraction.
const INTERPOLATED_STEPS: usize = 256;

/// For `from` to `to`, every output sample lands on a multiple of
/// `1 / steps` input samples, with `steps = to / gcd(from, to)`. A sinc table
/// with exactly that many steps holds every needed filter value, so the
/// resampler can pick it directly instead of interpolating between four
/// table values: exact, and about four times less work per sample.
fn exact_steps(from: u32, to: u32) -> Option<usize> {
    if from == 0 || to == 0 {
        return None;
    }
    let (mut a, mut b) = (from, to);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    let steps = to / a;
    (steps <= MAX_EXACT_STEPS).then_some(steps as usize)
}

pub struct Converter {
    source_channels: usize,
    output_channels: usize,
    mix: Vec<Vec<f32>>,
    sinc: Option<SincFixedIn<f32>>,
    planes: Vec<Vec<f32>>,
    resampled: Vec<Vec<f32>>,
    delay: usize,
    input_frames: u64,
    output_frames: u64,
    ratio: f64,
    gain: f32,
}

impl Converter {
    pub fn new(
        source: &SourceFormat,
        rate: u32,
        channels: u16,
        quality: super::ResamplerQuality,
    ) -> Result<Self, String> {
        Self::with_exact(source, rate, channels, quality, true)
    }

    /// `exact` uses an exact sinc table for rational ratios (see
    /// `exact_steps`); tests turn it off to compare with interpolation.
    fn with_exact(
        source: &SourceFormat,
        rate: u32,
        channels: u16,
        quality: super::ResamplerQuality,
        exact: bool,
    ) -> Result<Self, String> {
        let source_channels = usize::from(source.channels);
        let output_channels = usize::from(channels);
        let ratio = f64::from(rate) / f64::from(source.rate);
        let mut sinc = None;
        let mut delay = 0;
        let mut resampled = Vec::new();
        if rate != source.rate {
            let window = WindowFunction::BlackmanHarris2;
            let sinc_len = quality.sinc_len();
            let (oversampling_factor, interpolation) =
                match exact_steps(source.rate, rate).filter(|_| exact) {
                    Some(steps) => (steps, rubato::SincInterpolationType::Nearest),
                    None => (INTERPOLATED_STEPS, quality.interpolation()),
                };
            let params = SincInterpolationParameters {
                sinc_len,
                f_cutoff: calculate_cutoff(sinc_len, window),
                oversampling_factor,
                interpolation,
                window,
            };
            let resampler = SincFixedIn::new(ratio, 1.0, params, BLOCK, output_channels)
                .map_err(|error| error.to_string())?;
            delay = resampler.output_delay();
            resampled = resampler.output_buffer_allocate(true);
            sinc = Some(resampler);
        }
        Ok(Self {
            source_channels,
            output_channels,
            mix: channel_mix(source, output_channels),
            sinc,
            planes: (0..output_channels)
                .map(|_| Vec::with_capacity(BLOCK))
                .collect(),
            resampled,
            delay,
            input_frames: 0,
            output_frames: 0,
            ratio,
            gain: 1.0,
        })
    }

    pub fn push(&mut self, pcm: &[f32], output: &mut Vec<f32>) -> Result<(), String> {
        if self.sinc.is_none() && self.source_channels == self.output_channels {
            output.extend(pcm.iter().copied().map(|sample| finite(sample) * self.gain));
            return Ok(());
        }
        // The channel matrix is the identity here. Feed complete stereo
        // blocks directly, including any partial block from the previous call.
        if self.source_channels == 2 && self.output_channels == 2 {
            let mut frames = pcm.as_chunks::<2>().0;
            while !frames.is_empty() {
                let count = frames.len().min(BLOCK - self.planes[0].len());
                let (block, rest) = frames.split_at(count);
                for (channel, plane) in self.planes.iter_mut().enumerate() {
                    plane.extend(block.iter().map(|frame| finite(frame[channel]) * self.gain));
                }
                frames = rest;
                self.input_frames += count as u64;
                if self.planes[0].len() == BLOCK {
                    self.process_block(output)?;
                }
            }
            return Ok(());
        }
        for input in pcm.chunks_exact(self.source_channels) {
            self.input_frames += 1;
            for (index, weights) in self.mix.iter().enumerate() {
                let sample = weights
                    .iter()
                    .zip(input)
                    .map(|(gain, sample)| gain * finite(*sample) * self.gain)
                    .sum();
                if self.sinc.is_some() {
                    self.planes[index].push(sample);
                } else {
                    output.push(sample);
                }
            }
            if self.sinc.is_some() && self.planes[0].len() == BLOCK {
                self.process_block(output)?;
            }
        }
        Ok(())
    }

    pub fn set_gain(&mut self, gain: f32) {
        self.gain = gain;
    }

    pub fn finish(&mut self, output: &mut Vec<f32>) -> Result<(), String> {
        if self.sinc.is_none() {
            return Ok(());
        }
        // Pad the final sinc window, then keep exactly the rounded duration of the source.
        while self.output_frames < self.target_frames() {
            for plane in &mut self.planes {
                plane.resize(BLOCK, 0.0);
            }
            self.process_block(output)?;
        }
        Ok(())
    }

    pub(super) fn target_frames(&self) -> u64 {
        (self.input_frames as f64 * self.ratio).round() as u64
    }

    fn process_block(&mut self, output: &mut Vec<f32>) -> Result<(), String> {
        let target = self.target_frames();
        let sinc = self.sinc.as_mut().ok_or("Sinc resampler is unavailable")?;
        let (_, written) = sinc
            .process_into_buffer(&self.planes, &mut self.resampled, None)
            .map_err(|error| error.to_string())?;
        let start = self.delay.min(written);
        self.delay -= start;
        let frames = (target - self.output_frames).min((written - start) as u64) as usize;
        output.reserve(frames * self.output_channels);
        if let [left, right] = self.resampled.as_slice() {
            for frame in start..start + frames {
                output.extend_from_slice(&[finite(left[frame]), finite(right[frame])]);
            }
        } else {
            for frame in start..start + frames {
                output.extend(self.resampled.iter().map(|plane| finite(plane[frame])));
            }
        }
        self.output_frames += frames as u64;
        for plane in &mut self.planes {
            plane.clear();
        }
        Ok(())
    }
}

fn finite(sample: f32) -> f32 {
    if sample.is_finite() { sample } else { 0.0 }
}

fn channel_mix(source: &SourceFormat, output_channels: usize) -> Vec<Vec<f32>> {
    let input_channels = usize::from(source.channels);
    let mut weights = vec![vec![0.0; input_channels]; output_channels];
    if input_channels == output_channels || (input_channels == 2 && output_channels > 2) {
        for (i, output) in weights.iter_mut().enumerate().take(input_channels) {
            output[i] = 1.0;
        }
    } else if input_channels == 1 {
        for output in weights.iter_mut().take(2) {
            output[0] = 1.0;
        }
    } else {
        let positions = (0..32).filter(|bit| source.mask & (1 << bit) != 0);
        for (index, position) in positions.enumerate() {
            let surround = std::f32::consts::FRAC_1_SQRT_2;
            let (left, right) = match position {
                0 => (1.0, 0.0),
                1 => (0.0, 1.0),
                4 | 6 | 9 | 12 | 15 => (surround, 0.0),
                5 | 7 | 10 | 14 | 17 => (0.0, surround),
                3 => (0.0, 0.0), // LFE is only used with a matching channel layout.
                _ => (surround, surround),
            };
            if output_channels == 1 {
                weights[0][index] = 0.5 * (left + right);
            } else {
                weights[0][index] = left;
                weights[1][index] = right;
            }
        }
        for output in &mut weights {
            let scale = output.iter().sum::<f32>().max(1.0);
            for gain in output {
                *gain /= scale;
            }
        }
    }
    weights
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stereo_matches_independent_channels_across_packet_boundaries() -> Result<(), String> {
        let source = SourceFormat {
            codec: "pcm",
            rate: 44_100,
            channels: 2,
            mask: 3,
            bits: Some(24),
            kind: super::super::decoder::SampleKind::Integer(24),
            gain: None,
        };
        let quality = super::super::ResamplerQuality::High;
        let mut stereo = Converter::new(&source, 48_000, 2, quality)?;
        let mono = SourceFormat {
            channels: 1,
            mask: 4,
            ..source
        };
        let mut input: Vec<_> = (0..4098).map(|i| (i as f32 * 0.1).sin()).collect();
        input[98] = f32::NAN;
        input[331] = f32::INFINITY;
        let mut output = Vec::new();
        stereo.set_gain(0.7);
        for packet in input.chunks(246) {
            stereo.push(packet, &mut output)?;
        }
        stereo.finish(&mut output)?;
        for channel in 0..2 {
            let mut reference = Converter::new(&mono, 48_000, 1, quality)?;
            reference.set_gain(0.7);
            let samples: Vec<_> = input.iter().skip(channel).step_by(2).copied().collect();
            let mut expected = Vec::new();
            reference.push(&samples, &mut expected)?;
            reference.finish(&mut expected)?;
            assert!(output.iter().skip(channel).step_by(2).eq(&expected));
        }
        Ok(())
    }

    #[test]
    #[ignore = "Offline stereo throughput measurement"]
    fn stereo_throughput() -> Result<(), String> {
        use std::{hint::black_box, time::Instant};
        for (rate, target) in [(44_100, 48_000), (96_000, 48_000), (48_000, 192_000)] {
            let source = SourceFormat {
                codec: "pcm",
                rate,
                channels: 2,
                mask: 3,
                bits: Some(24),
                kind: super::super::decoder::SampleKind::Integer(24),
                gain: None,
            };
            let input: Vec<_> = (0..rate * 2).map(|i| (i as f32 * 0.13).sin()).collect();
            let mut output = Vec::with_capacity(target as usize * 2);
            let mut converter =
                Converter::new(&source, target, 2, super::super::ResamplerQuality::High)?;
            let start = Instant::now();
            let mut frames = 0;
            for _ in 0..60 {
                output.clear();
                converter.push(black_box(&input), &mut output)?;
                frames += black_box(&output).len() / 2;
            }
            output.clear();
            converter.finish(&mut output)?;
            assert_eq!(frames + output.len() / 2, target as usize * 60);
            println!("{rate} -> {target}: {} us", start.elapsed().as_micros());
        }
        Ok(())
    }

    #[test]
    fn every_quality_profile_resamples_a_sine() -> Result<(), String> {
        let source = SourceFormat {
            codec: "pcm",
            rate: 48_000,
            channels: 1,
            mask: 4,
            bits: Some(24),
            kind: super::super::decoder::SampleKind::Integer(24),
            gain: None,
        };
        for quality in [
            super::super::ResamplerQuality::Fast,
            super::super::ResamplerQuality::Balanced,
            super::super::ResamplerQuality::High,
            super::super::ResamplerQuality::Maximum,
        ] {
            let mut converter = Converter::new(&source, 44_100, 1, quality)?;
            let input: Vec<f32> = (0..4_800)
                .map(|frame| (frame as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin())
                .collect();
            let mut pcm = Vec::new();
            converter.push(&input, &mut pcm)?;
            converter.finish(&mut pcm)?;
            assert!(!pcm.is_empty(), "{quality:?} produced no output");
            assert!(pcm.iter().all(|sample| sample.is_finite()));
            let peak = pcm
                .iter()
                .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
            assert!((0.8..=1.2).contains(&peak), "{quality:?} peak {peak}");
        }
        Ok(())
    }

    #[test]
    fn common_rate_pairs_get_an_exact_table() {
        assert_eq!(exact_steps(48_000, 96_000), Some(2));
        assert_eq!(exact_steps(44_100, 48_000), Some(160));
        assert_eq!(exact_steps(48_000, 44_100), Some(147));
        assert_eq!(exact_steps(44_100, 96_000), Some(320));
        assert_eq!(exact_steps(44_100, 192_000), Some(640));
        assert_eq!(exact_steps(8_000, 44_100), Some(441));
        // A rate that shares almost nothing with the output interpolates.
        assert_eq!(exact_steps(44_101, 48_000), None);
        assert_eq!(exact_steps(0, 48_000), None);
    }

    /// Largest distance between `pcm` and the best-fitting 1 kHz sine at
    /// `rate`, away from the filter's edges. Fitting the phase makes the
    /// filter delay irrelevant.
    fn sine_error(pcm: &[f32], rate: u32) -> f64 {
        let omega = 1_000.0 * std::f64::consts::TAU / f64::from(rate);
        let middle = rate as usize / 20..pcm.len() - rate as usize / 20;
        let (mut ss, mut sc, mut cc, mut ys, mut yc) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for index in middle.clone() {
            let (sin, cos) = (index as f64 * omega).sin_cos();
            let y = f64::from(pcm[index]);
            (ss, sc, cc, ys, yc) = (
                ss + sin * sin,
                sc + sin * cos,
                cc + cos * cos,
                ys + y * sin,
                yc + y * cos,
            );
        }
        let det = ss * cc - sc * sc;
        let (a, b) = ((ys * cc - yc * sc) / det, (yc * ss - ys * sc) / det);
        middle
            .map(|index| {
                let (sin, cos) = (index as f64 * omega).sin_cos();
                (f64::from(pcm[index]) - a * sin - b * cos).abs()
            })
            .fold(0.0, f64::max)
    }

    /// The exact table is as accurate as the interpolated one it replaces,
    /// for up- and downsampling, with the same number of samples.
    #[test]
    fn the_exact_table_matches_interpolation() -> Result<(), String> {
        for (from, to) in [(44_100, 96_000), (48_000, 96_000), (96_000, 44_100)] {
            let source = SourceFormat {
                codec: "pcm",
                rate: from,
                channels: 1,
                mask: 4,
                bits: Some(24),
                kind: super::super::decoder::SampleKind::Integer(24),
                gain: None,
            };
            let input: Vec<f32> = (0..from as usize / 2)
                .map(|frame| {
                    (frame as f64 * 1_000.0 * std::f64::consts::TAU / f64::from(from)).sin() as f32
                })
                .collect();
            let resample = |exact: bool| -> Result<Vec<f32>, String> {
                let mut converter = Converter::with_exact(
                    &source,
                    to,
                    1,
                    super::super::ResamplerQuality::High,
                    exact,
                )?;
                let mut pcm = Vec::new();
                converter.push(&input, &mut pcm)?;
                converter.finish(&mut pcm)?;
                Ok(pcm)
            };
            let (exact, interpolated) = (resample(true)?, resample(false)?);
            assert_eq!(exact.len(), interpolated.len(), "{from} -> {to}");
            // Both differ from an ideal sine only at the float precision
            // (about -120 dB). They may differ from each other by a constant
            // shift of under half a table step, which a phase fit absorbs.
            let (exact_error, interpolated_error) =
                (sine_error(&exact, to), sine_error(&interpolated, to));
            assert!(
                exact_error < 2e-6 && interpolated_error < 2e-6,
                "{from} -> {to}: error exact {exact_error:e}, interpolated {interpolated_error:e}"
            );
        }
        Ok(())
    }

    #[test]
    fn sinc_flush_keeps_duration_for_short_and_long_files() -> Result<(), String> {
        let source = SourceFormat {
            codec: "pcm",
            rate: 44_100,
            channels: 1,
            mask: 4,
            bits: Some(24),
            kind: super::super::decoder::SampleKind::Integer(24),
            gain: None,
        };
        for rate in [8_000, 48_000, 192_000] {
            for frames in [1, 39, 512, 2_017] {
                let mut sinc =
                    Converter::new(&source, rate, 2, super::super::ResamplerQuality::High)?;
                let mut pcm = Vec::new();
                sinc.push(&vec![0.0; frames], &mut pcm)?;
                sinc.finish(&mut pcm)?;
                let expected = 2 * (frames as f64 * f64::from(rate) / 44_100.0).round() as usize;
                assert_eq!(pcm.len(), expected);
                assert!(pcm.iter().all(|sample| *sample == 0.0));
            }
        }
        Ok(())
    }
}
