use super::{setup::FileBackend, *};
use std::{fs, io::Write, path::PathBuf};

#[test]
fn device_changes_before_ui_refresh_keep_only_the_latest_output() {
    let pending = PendingDevices::default();
    for name in ["Speakers", "USB DAC", "Headphones"] {
        pending.publish(shared::Devices {
            default: Some(name.into()),
            ..Default::default()
        });
    }
    assert_eq!(
        pending.take().and_then(|list| list.default).as_deref(),
        Some("Headphones")
    );
    assert!(pending.take().is_none());
}

#[test]
fn cue_segments_decode_and_seek_within_their_own_track() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let mut wav = fs::File::create(directory.path().join("disc.wav"))?;
    let rate = 48_000_u32;
    let samples: Vec<i16> = (0..1_280_i16).map(|value| value - 640).collect();
    let bytes = (samples.len() * 2) as u32;
    wav.write_all(b"RIFF")?;
    wav.write_all(&(bytes + 36).to_le_bytes())?;
    wav.write_all(b"WAVEfmt \x10\x00\x00\x00\x01\x00\x01\x00")?;
    wav.write_all(&rate.to_le_bytes())?;
    wav.write_all(&(rate * 2).to_le_bytes())?;
    wav.write_all(b"\x02\x00\x10\x00data")?;
    wav.write_all(&bytes.to_le_bytes())?;
    for sample in &samples {
        wav.write_all(&sample.to_le_bytes())?;
    }
    drop(wav);
    let sheet = directory.path().join("disc.cue");
    fs::write(
        &sheet,
        "FILE \"disc.wav\" WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00\nTRACK 02 AUDIO\nINDEX 01 00:00:01\n",
    )?;
    let parts = crate::cue::entries(&sheet)?;
    for (index, path) in parts.iter().enumerate() {
        let mut source = Source::open(path)?;
        let advertised = crate::library::TrackInfo::read(path).duration.unwrap();
        assert!(advertised.abs_diff(crate::cue::duration(1)) <= Duration::from_nanos(1));
        let mut buffer = None;
        let mut read = Vec::new();
        while let Some(packet) = source.next::<i16>(&mut buffer)? {
            read.extend_from_slice(&packet);
        }
        assert!(
            read == samples[index * 640..(index + 1) * 640],
            "CUE segment {index} differs or has the wrong length"
        );
        source.seek(Duration::from_millis(5))?;
        let next = source
            .next::<i16>(&mut buffer)?
            .ok_or("No PCM after seek")?;
        assert_eq!(next[0], samples[index * 640 + 240]);
    }
    Ok(())
}

#[test]
fn seek_discards_old_samples_before_rendering_the_new_position() -> Result<(), String> {
    let state = Arc::new(RenderState::new(Duration::ZERO, 1.0, false));
    let (mut producer, consumer) = RingBuffer::new(8);
    for value in [0.25, 0.25, 0.25, 0.25] {
        producer
            .push(f32::to_bits(value))
            .map_err(|error| error.to_string())?;
    }
    let mut render = shared::Renderer {
        previous_gain: None,
        consumer,
        state: Arc::clone(&state),
        channels: 2,
        dither: None,
        rng: 1,
    };
    state.drain.store(true, Release);
    let mut output = [1.0_f32; 2];
    render.fill(&mut output);
    assert_eq!(output, [0.0; 2]);
    assert_eq!(producer.slots(), 8);
    assert!(!state.drain.load(Acquire));
    producer
        .push(0.125_f32.to_bits())
        .map_err(|error| error.to_string())?;
    producer
        .push((-0.125_f32).to_bits())
        .map_err(|error| error.to_string())?;
    state.ready.store(true, Release);
    render.fill(&mut output);
    assert_eq!(output, [0.125, -0.125]);
    assert_eq!(state.frames.load(Relaxed), 1);
    Ok(())
}

struct Null {
    format: OutputFormat,
}

impl Backend for Null {
    type Stream = thread::JoinHandle<()>;

    fn format(&self) -> &OutputFormat {
        &self.format
    }

    fn start(
        self,
        consumer: Consumer<u32>,
        state: Arc<RenderState>,
    ) -> Result<(Self::Stream, Option<u32>), String> {
        let channels = usize::from(self.format.channels);
        let handle = thread::spawn(move || {
            let mut renderer = shared::Renderer {
                previous_gain: None,
                consumer,
                state: Arc::clone(&state),
                channels,
                dither: None,
                rng: 1,
            };
            let mut packet = vec![0_f32; 128 * channels];
            while !state.closed.load(Acquire) {
                renderer.fill(&mut packet);
                thread::sleep(Duration::from_millis(1));
            }
        });
        Ok((handle, Some(128)))
    }
}

#[test]
fn decoder_ring_and_null_output_play_to_end() -> Result<(), Box<dyn std::error::Error>> {
    let mut wav = tempfile::Builder::new().suffix(".wav").tempfile()?;
    let rate = 48_000u32;
    let frames = rate / 4;
    let size = frames * 2;
    wav.write_all(b"RIFF")?;
    wav.write_all(&(size + 36).to_le_bytes())?;
    wav.write_all(b"WAVEfmt \x10\x00\x00\x00\x01\x00\x01\x00")?;
    wav.write_all(&rate.to_le_bytes())?;
    wav.write_all(&(rate * 2).to_le_bytes())?;
    wav.write_all(b"\x02\x00\x10\x00data")?;
    wav.write_all(&size.to_le_bytes())?;
    wav.write_all(&vec![0; size as usize])?;
    wav.as_file().sync_all()?;

    let source = Source::open(wav.path())?;
    assert_eq!(source.info.bits, Some(16));
    let state = Arc::new(RenderState::new(Duration::ZERO, 0.25, false));
    let timeout = Arc::clone(&state);
    thread::spawn(move || {
        thread::sleep(Duration::from_secs(3));
        timeout.closed.store(true, Release);
    });
    let backend = Null {
        format: OutputFormat {
            id: "null".into(),
            device: "Null".into(),
            rate: 44_100,
            channels: 2,
            sample: "f32".into(),
            buffer_frames: None,
            dither: false,
            mode: OutputMode::Shared,
            direct: None,
            software_gain: true,
            transition_fades: false,
            effects: Default::default(),
        },
    };
    pump(backend, source, Duration::ZERO, &state, &|_| {}, || {
        state.closed.store(true, Release);
    })?;
    assert!(state.ended.load(Acquire));
    assert_eq!(state.frames.load(Relaxed), 11_025);
    assert_eq!(state.underruns.load(Relaxed), 0);
    Ok(())
}

#[test]
fn compatible_tracks_write_the_continuous_reference_in_one_stream()
-> Result<(), Box<dyn std::error::Error>> {
    check_continuous_output(48_000)?;
    check_continuous_output(44_100)?;
    check_continuous_output(96_000)?;
    check_continuous_output(192_000)
}

fn check_continuous_output(output_rate: u32) -> Result<(), Box<dyn std::error::Error>> {
    use pcm::{Encoding, PCM16};
    let temp = tempfile::tempdir()?;
    let rate = 48_000_u32;
    let reference: Vec<u8> = (0..24_000)
        .flat_map(|frame| {
            let sample =
                (f64::sin(f64::from(frame) * 997.0 * std::f64::consts::TAU / f64::from(rate))
                    * 14_000.0)
                    .round() as i16;
            sample.to_le_bytes()
        })
        .collect();
    let split = 12_137 * 2;
    for (name, data) in [
        ("first.wav", &reference[..split]),
        ("second.wav", &reference[split..]),
    ] {
        let mut file = fs::File::create(temp.path().join(name))?;
        let length = data.len() as u32;
        file.write_all(b"RIFF")?;
        file.write_all(&(length + 36).to_le_bytes())?;
        file.write_all(b"WAVEfmt \x10\x00\x00\x00\x01\x00\x01\x00")?;
        file.write_all(&rate.to_le_bytes())?;
        file.write_all(&(rate * 2).to_le_bytes())?;
        file.write_all(b"\x02\x00\x10\x00data")?;
        file.write_all(&length.to_le_bytes())?;
        file.write_all(data)?;
    }
    let source = Source::open(&temp.path().join("first.wav"))?;
    let (encoding, direct, reference) = if output_rate == rate {
        (PCM16, Some(source.info.kind), reference)
    } else {
        let samples: Vec<_> = reference
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&bytes| f32::from(i16::from_le_bytes(bytes)) / 32768.0)
            .collect();
        let mut reference_converter =
            Converter::new(&source.info, output_rate, 1, super::ResamplerQuality::High)?;
        let mut converted = Vec::new();
        reference_converter.push(&samples, &mut converted)?;
        reference_converter.finish(&mut converted)?;
        (
            Encoding::Float32,
            None,
            converted
                .iter()
                .flat_map(|sample| sample.to_le_bytes())
                .collect(),
        )
    };
    let next = Next {
        path: temp.path().join("second.wav"),
        target: super::NextTarget::Playlist(1),
        generation: 0,
        crossfade: None,
    };
    let state = Arc::new(RenderState::new(Duration::ZERO, 1.0, false));
    *state.next.lock().map_err(|_| "Could not set test queue")? = Some(next.clone());
    state.next_epoch.store(1, Release);
    let path = temp.path().join("joined.pcm");
    let backend = FileBackend {
        encoding,
        path: path.clone(),
        format: OutputFormat {
            id: "file".into(),
            device: "File".into(),
            rate: output_rate,
            channels: 1,
            sample: encoding.label().into(),
            buffer_frames: None,
            dither: false,
            mode: OutputMode::Exclusive,
            direct,
            software_gain: false,
            transition_fades: false,
            effects: Default::default(),
        },
    };
    let transitions = std::cell::Cell::new(0);
    let streams = std::cell::Cell::new(0);
    pump(
        backend,
        source,
        Duration::ZERO,
        &state,
        &|event| match event {
            Event::Transition(event) => {
                assert_eq!(event.next, next);
                transitions.set(transitions.get() + 1);
            }
            Event::Opened(_) => streams.set(streams.get() + 1),
            _ => {}
        },
        || state.closed.store(true, Release),
    )?;
    assert_eq!(streams.get(), 1);
    assert_eq!(transitions.get(), 1);
    let boundary = (12_137.0 * f64::from(output_rate) / f64::from(rate)).round() as u64;
    assert_eq!(state.track_start.load(Relaxed), boundary);
    assert!(
        fs::read(path)? == reference,
        "PCM differs at output rate {output_rate}"
    );
    Ok(())
}

#[test]
fn file_backend_preserves_pcm_bytes_at_multiple_depths_and_rates()
-> Result<(), Box<dyn std::error::Error>> {
    use pcm::{Encoding, PCM16, PCM24, PCM24_IN_32, PCM32};
    let temporary = tempfile::tempdir()?;
    let directory = std::env::var_os("RUST_PLAYER_PCM_CHECK_DIR")
        .map_or_else(|| temporary.path().to_owned(), PathBuf::from);
    fs::create_dir_all(&directory)?;
    let exact_values: [i32; 8] = [
        i32::MIN,
        i32::MAX,
        -1,
        0,
        1,
        0x1234_5678,
        -0x1234_5678,
        0x0000_0081,
    ];
    for rate in [44_100_u32, 48_000, 96_000, 192_000] {
        for (bits, encoding) in [
            (16_u16, PCM16),
            (24, PCM24),
            (24, PCM24_IN_32),
            (32, PCM32),
            (32, Encoding::Float32),
        ] {
            let is_float = encoding == Encoding::Float32;
            let width = usize::from(bits / 8);
            let samples: Vec<_> = if is_float {
                [
                    1.5_f32,
                    -1.0,
                    -0.0,
                    0.0,
                    0.125,
                    0.25,
                    -0.875,
                    f32::MIN_POSITIVE,
                ]
                .iter()
                .flat_map(|value| value.to_le_bytes())
                .collect()
            } else {
                exact_values
                    .iter()
                    .flat_map(|value| (value >> (32 - bits)).to_le_bytes().into_iter().take(width))
                    .collect()
            };
            let expected = if encoding == PCM24_IN_32 {
                samples
                    .chunks_exact(width)
                    .flat_map(|chunk| [0, chunk[0], chunk[1], chunk[2]])
                    .collect()
            } else {
                samples.clone()
            };
            let stem = format!(
                "{rate}-{bits}-{}",
                if is_float {
                    "float"
                } else if encoding == PCM24_IN_32 {
                    "padded"
                } else {
                    "packed"
                }
            );
            let input = directory.join(format!("{stem}.wav"));
            let output = directory.join(format!("{stem}.pcm"));
            let mut wav = fs::File::create(&input)?;
            let bytes = samples.len() as u32;
            let block = 2 * width as u16;
            let tag = if is_float { 3_u16 } else { 1_u16 };
            wav.write_all(b"RIFF")?;
            wav.write_all(&(bytes + 36).to_le_bytes())?;
            wav.write_all(b"WAVEfmt \x10\x00\x00\x00")?;
            wav.write_all(&tag.to_le_bytes())?;
            wav.write_all(&2_u16.to_le_bytes())?;
            wav.write_all(&rate.to_le_bytes())?;
            wav.write_all(&(rate * u32::from(block)).to_le_bytes())?;
            wav.write_all(&block.to_le_bytes())?;
            wav.write_all(&bits.to_le_bytes())?;
            wav.write_all(b"data")?;
            wav.write_all(&bytes.to_le_bytes())?;
            wav.write_all(&samples)?;
            drop(wav);

            let source = Source::open(&input)?;
            let kind = if is_float {
                SampleKind::Float32
            } else {
                SampleKind::Integer(bits)
            };
            assert_eq!(source.info.kind, kind, "{stem}");
            let backend = FileBackend {
                format: OutputFormat {
                    id: "file".into(),
                    device: "File".into(),
                    rate,
                    channels: 2,
                    sample: encoding.label().into(),
                    buffer_frames: None,
                    dither: false,
                    mode: OutputMode::Exclusive,
                    direct: Some(kind),
                    software_gain: false,
                    transition_fades: false,
                    effects: Default::default(),
                },
                encoding,
                path: output.clone(),
            };
            let state = Arc::new(RenderState::new(Duration::ZERO, 0.0, false));
            let deadline = Instant::now() + Duration::from_secs(2);
            pump(backend, source, Duration::ZERO, &state, &|_| {}, || {
                state.closed.store(true, Release);
            })?;
            assert!(Instant::now() < deadline, "{stem}");
            assert_eq!(state.frames.load(Relaxed), 4, "{stem}");
            assert_eq!(fs::read(output)?, expected, "{stem}");
        }
    }
    Ok(())
}

#[test]
fn file_backend_preserves_wavpack_pcm_bytes() -> Result<(), Box<dyn std::error::Error>> {
    use pcm::PCM16;

    let directory = tempfile::tempdir()?;
    let input = directory.path().join("wavpack.wv");
    let output = directory.path().join("wavpack.pcm");
    let rate = 48_000_u32;
    let values = [257_i32, -257, 32_767, -32_768, 1_000, -1_000, 1_234, -1_234];
    let mut samples = values.to_vec();
    let mut writer = ::wavpack::WavpackWriter::create(&input)?
        .add_bits_per_sample(16)
        .add_bytes_per_sample(2)
        .add_num_channels(2)
        .add_sample_rate(rate as i32)
        .add_channel_mask(3)
        .build()?;
    writer.pack_samples(&mut samples)?;
    writer.close()?;

    let source = Source::open(&input)?;
    let kind = SampleKind::Integer(16);
    assert_eq!(source.info.kind, kind);
    assert_eq!(source.info.rate, rate);
    assert_eq!(source.info.channels, 2);
    let backend = FileBackend {
        format: OutputFormat {
            id: "file".into(),
            device: "File".into(),
            rate,
            channels: 2,
            sample: PCM16.label().into(),
            buffer_frames: None,
            dither: false,
            mode: OutputMode::Exclusive,
            direct: Some(kind),
            software_gain: false,
            transition_fades: false,
            effects: Default::default(),
        },
        encoding: PCM16,
        path: output.clone(),
    };
    let state = Arc::new(RenderState::new(Duration::ZERO, 0.0, false));
    let deadline = Instant::now() + Duration::from_secs(2);
    pump(backend, source, Duration::ZERO, &state, &|_| {}, || {
        state.closed.store(true, Release);
    })?;
    assert!(Instant::now() < deadline);
    assert_eq!(state.frames.load(Relaxed), 4);
    let expected: Vec<u8> = values
        .iter()
        .flat_map(|sample| (*sample as i16).to_le_bytes())
        .collect();
    assert_eq!(fs::read(output)?, expected);
    Ok(())
}

#[test]
fn extra_codecs_are_compiled_in() {
    use symphonia::core::codecs::{
        CODEC_TYPE_ADPCM_IMA_WAV, CODEC_TYPE_ADPCM_MS, CODEC_TYPE_MP1, CODEC_TYPE_MP2,
        CodecParameters,
    };

    let registry = super::opus::codecs();
    for codec in [CODEC_TYPE_MP1, CODEC_TYPE_MP2] {
        let mut params = CodecParameters::new();
        params.codec = codec;
        params.sample_rate = Some(48_000);
        assert!(
            registry.make(&params, &Default::default()).is_ok(),
            "decoder for {codec:?} must be compiled in"
        );
    }
    for codec in [CODEC_TYPE_ADPCM_MS, CODEC_TYPE_ADPCM_IMA_WAV] {
        let mut params = CodecParameters::new();
        params.codec = codec;
        params.sample_rate = Some(48_000);
        params.channels = Some(
            symphonia::core::audio::Channels::FRONT_LEFT
                | symphonia::core::audio::Channels::FRONT_RIGHT,
        );
        params.frames_per_block = Some(256);
        params.max_frames_per_packet = Some(256);
        assert!(
            registry.make(&params, &Default::default()).is_ok(),
            "decoder for {codec:?} must be compiled in"
        );
    }
}

#[test]
fn spectrum_ring_reads_match_individual_samples_across_wraps_and_gaps() {
    for size in 0..=17 {
        let tap = Tap {
            samples: (1..=size).map(|i| i as f32).collect(),
            end: 39,
        };
        for until in 0..60_u64 {
            for n in [0, 1, 2, 8, 24, 64] {
                let mut out = vec![f32::NAN; n];
                tap.window(until, &mut out);
                for (i, &got) in out.iter().enumerate() {
                    let expected = until
                        .checked_sub((n - i) as u64)
                        .filter(|t| (39 - size..39).contains(t))
                        .map_or(0., |t| (1 + t % size) as f32);
                    assert_eq!(got, expected);
                }
            }
        }
    }
}

#[test]
fn spectrum_tap_returns_the_frames_just_before_the_play_position() {
    let mut tap = Tap::default();
    // Stereo float frames whose mono mix equals the frame number.
    let frames: Vec<u32> = (0..100_u32)
        .flat_map(|frame| [frame as f32 + 1.0, frame as f32 - 1.0])
        .map(f32::to_bits)
        .collect();
    tap.write(0, &frames, 2, None, 64);
    let mut window = [0.0; 4];
    tap.window(100, &mut window);
    assert_eq!(window, [96.0, 97.0, 98.0, 99.0]);
    // Played frames that already left the tap, or were never written, are silent.
    tap.window(30, &mut window);
    assert_eq!(window, [0.0; 4]);
    tap.window(2, &mut window);
    assert_eq!(window, [0.0, 0.0, 0.0, 0.0]);

    // A jump (seek) starts over instead of mixing old and new audio.
    let integer: Vec<u32> = [1 << 30, 1 << 30].iter().map(|&s: &i32| s as u32).collect();
    tap.write(0, &integer, 2, Some(decoder::SampleKind::Integer(24)), 64);
    tap.window(1, &mut window);
    assert_eq!(window, [0.0, 0.0, 0.0, 0.5]);
}

#[test]
fn crossfade_overlaps_the_end_of_one_track_with_the_next() -> Result<(), Box<dyn std::error::Error>>
{
    use pcm::Encoding;
    let temp = tempfile::tempdir()?;
    let rate = 48_000_u32;
    // Two constant "tracks" make every mixed sample predictable.
    for (name, value) in [("first.wav", 16_384_i16), ("second.wav", -8_192)] {
        let data: Vec<u8> = (0..24_000).flat_map(|_| value.to_le_bytes()).collect();
        let mut file = fs::File::create(temp.path().join(name))?;
        let length = data.len() as u32;
        file.write_all(b"RIFF")?;
        file.write_all(&(length + 36).to_le_bytes())?;
        file.write_all(b"WAVEfmt \x10\x00\x00\x00\x01\x00\x01\x00")?;
        file.write_all(&rate.to_le_bytes())?;
        file.write_all(&(rate * 2).to_le_bytes())?;
        file.write_all(b"\x02\x00\x10\x00data")?;
        file.write_all(&length.to_le_bytes())?;
        file.write_all(&data)?;
    }
    let fade_frames = 4_800_usize;
    let next = Next {
        path: temp.path().join("second.wav"),
        target: super::NextTarget::Playlist(1),
        generation: 0,
        crossfade: Some(Duration::from_millis(100)),
    };
    let state = Arc::new(RenderState::new(Duration::ZERO, 1.0, false));
    *state.next.lock().map_err(|_| "Could not set test queue")? = Some(next.clone());
    state.next_epoch.store(1, Release);
    let path = temp.path().join("mixed.pcm");
    let backend = FileBackend {
        encoding: Encoding::Float32,
        path: path.clone(),
        format: OutputFormat {
            id: "file".into(),
            device: "File".into(),
            rate,
            channels: 1,
            sample: Encoding::Float32.label().into(),
            buffer_frames: None,
            dither: false,
            mode: OutputMode::Shared,
            direct: None,
            software_gain: false,
            transition_fades: false,
            effects: Default::default(),
        },
    };
    let transitions = std::cell::Cell::new(0);
    pump(
        backend,
        Source::open(&temp.path().join("first.wav"))?,
        Duration::ZERO,
        &state,
        &|event| {
            if let Event::Transition(event) = event {
                assert_eq!(event.next, next);
                transitions.set(transitions.get() + 1);
            }
        },
        || state.closed.store(true, Release),
    )?;
    assert_eq!(transitions.get(), 1);
    // The next track starts where the fade starts.
    let boundary = 24_000 - fade_frames;
    assert_eq!(state.track_start.load(Relaxed), boundary as u64);
    let samples: Vec<f32> = fs::read(path)?
        .as_chunks::<4>()
        .0
        .iter()
        .map(|bytes| f32::from_le_bytes(*bytes))
        .collect();
    assert_eq!(samples.len(), 48_000 - fade_frames);
    let near = |index: usize, expected: f32| {
        assert!(
            (samples[index] - expected).abs() < 2e-3,
            "sample {index}: {} instead of {expected}",
            samples[index]
        );
    };
    near(0, 0.5);
    near(boundary - 1, 0.5);
    // Halfway through, both tracks play at cos(45°) = sin(45°).
    let half = std::f32::consts::FRAC_1_SQRT_2;
    near(boundary + fade_frames / 2, 0.5 * half - 0.25 * half);
    near(boundary + fade_frames + 10, -0.25);
    near(samples.len() - 1, -0.25);
    Ok(())
}

#[test]
fn crossfade_mix_keeps_channels_apart_and_appends_the_rest() {
    // Stereo: left fades 1 → 0, right stays silent; the head is 2 frames longer.
    let tail = [1.0, 0.0, 1.0, 0.0];
    let head = [0.0, 1.0, 0.0, 1.0, 0.25, 0.5, 0.75, 1.0];
    let mixed = gapless::crossfade(&tail, &head, 2);
    assert_eq!(mixed.len(), head.len());
    assert!(mixed[0] > mixed[2], "left channel fades out");
    assert!(mixed[1] < mixed[3], "right channel fades in");
    assert_eq!(&mixed[4..], &head[4..]);
    // A head shorter than the tail fades into silence.
    assert_eq!(gapless::crossfade(&tail, &[], 2).len(), tail.len());
}

#[test]
fn asio_settings_load_in_every_build() {
    let options: OutputOptions = serde_json::from_str(r#"{"mode":"Asio"}"#).unwrap();
    assert_eq!(options.mode, OutputMode::Asio);
    let asio: AsioSettings = serde_json::from_str(r#"{"driver":"Card","buffer":256}"#).unwrap();
    assert_eq!(
        asio,
        AsioSettings {
            driver: Some("Card".into()),
            channels: None,
            buffer: Some(256),
        }
    );
    let old: AsioSettings = serde_json::from_str("{}").unwrap();
    assert_eq!(old, AsioSettings::default());
}

#[cfg(windows)]
#[test]
#[ignore = "Streams one second of silence in shared mode. Only queries exclusive capabilities."]
fn probe_output_formats() -> Result<(), String> {
    let filter = std::env::var("RUST_PLAYER_DEVICE")
        .unwrap_or_default()
        .to_lowercase();
    let devices = shared::devices()?;
    let device = devices
        .output
        .iter()
        .find(|d| {
            if filter.is_empty() {
                Some(&d.id) == devices.default.as_ref()
            } else {
                d.label.to_lowercase().contains(&filter)
            }
        })
        .ok_or("Output device not found")?;
    let check = setup::DeviceCheck::run(Some(&device.id))?;
    println!(
        "{} shared {} exclusive {:?}",
        device.label, check.shared_format, check.exclusive
    );
    if let Some(error) = check.probe_warning {
        return Err(error);
    }
    let backend = shared::Shared::open(Some(&device.id))?;
    let rate = backend.format().rate;
    let channels = backend.format().channels;
    assert_eq!(rate, check.shared_rate);
    let samples = rate as usize * channels as usize;
    let state = Arc::new(RenderState::new(Duration::ZERO, 0., false));
    let (mut producer, consumer) = RingBuffer::new(samples);
    for _ in 0..samples {
        producer.push(0).map_err(|e| e.to_string())?;
    }
    state.eof.store(true, Release);
    state.ready.store(true, Release);
    let (stream, buffer) = backend.start(consumer, state.clone())?;
    let start = std::time::Instant::now();
    while !state.drained.load(Acquire) && start.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(stream);
    println!(
        "Shared frames {}, buffer {buffer:?}, underruns {}",
        state.frames.load(Acquire),
        state.underruns.load(Relaxed)
    );
    assert!(!state.output_lost.load(Relaxed));
    assert_eq!(state.frames.load(Acquire), u64::from(rate));
    assert_eq!(state.underruns.load(Relaxed), 0);
    Ok(())
}

#[test]
fn shared_gain_changes_are_ramped_per_stereo_frame() {
    let state = Arc::new(RenderState::new(Duration::ZERO, 0., false));
    state.ready.store(true, Release);
    let (mut writer, consumer) = RingBuffer::new(8);
    for _ in 0..8 {
        writer.push(0.5_f32.to_bits()).unwrap();
    }
    let mut render = shared::Renderer {
        consumer,
        state,
        channels: 2,
        dither: None,
        rng: 1,
        previous_gain: Some(1.),
    };
    let mut out = [0f32; 8];
    render.fill(&mut out);
    assert_eq!(out, [0.375, 0.375, 0.25, 0.25, 0.125, 0.125, 0., 0.]);
}
