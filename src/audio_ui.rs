use crate::{
    Player,
    audio::{
        AsioSettings, AudioTrack, OutputMode, OutputRequest, ResamplerQuality,
        replaygain::Mode as GainMode,
    },
    volume_slider,
};
use eframe::egui;
use std::time::{Duration, Instant};

/// Settings that keep the decoded PCM unchanged all the way to the WASAPI
/// endpoint. Format conversion and resampling stay off; if the device cannot
/// accept the source format, playback fails instead of silently processing it.
fn bit_perfect_options() -> crate::audio::OutputOptions {
    crate::audio::OutputOptions {
        mode: OutputMode::Exclusive,
        convert_exclusive: false,
        fallback_shared: false,
        software_gain: false,
        transition_fades: false,
        replay_gain: crate::audio::replaygain::Settings::default(),
        verify_flac: false,
        reject_downmix: true,
        resampler: ResamplerQuality::Maximum,
        dop: false,
        effects_requested: false,
    }
}

impl Player {
    /// Keep a portable profile's Windows mode, but never send it to ALSA.
    pub(super) fn output_mode(&self) -> OutputMode {
        if cfg!(target_os = "linux") {
            OutputMode::Shared
        } else {
            self.library.audio_output.mode
        }
    }

    pub(super) fn output_request(&self) -> OutputRequest {
        OutputRequest {
            device: self.library.audio_device.clone(),
            asio: self.library.asio.clone(),
            options: crate::audio::OutputOptions {
                mode: self.output_mode(),
                effects_requested: self.library.audio_dsp.active(),
                ..self.library.audio_output
            },
            after: self.audio_release.clone(),
            dsp: self.library.audio_dsp.clone(),
        }
    }

    pub(super) fn software_volume_available(&self) -> bool {
        self.playing
            .as_ref()
            .and_then(|playing| playing.sink.output.as_ref())
            .map_or(
                self.output_mode() == OutputMode::Shared || self.library.audio_output.software_gain,
                |output| output.software_gain,
            )
    }

    pub(super) fn apply_bit_perfect_preset(&mut self, ctx: &egui::Context) {
        self.library.audio_output = bit_perfect_options();
        self.library.audio_dsp = Default::default();
        crate::audio::clap::rack().retain(&self.library.audio_dsp.plugins);
        self.status =
            "Bit-perfect preset applied. Use hardware volume; verify with a loopback capture."
                .into();
        self.save();
        self.reopen_audio(ctx, true);
    }

    pub(super) fn update_audio(&mut self, ctx: &egui::Context) {
        let changed = self
            .audio_devices
            .as_mut()
            .is_some_and(|monitor| monitor.refresh());
        let desired = self.audio_devices.as_ref().and_then(|monitor| {
            monitor
                .devices
                .selected(self.library.audio_device.as_deref())
        });
        let mut retry = false;
        let mut refresh_presence = false;
        if let Some(playing) = &mut self.playing {
            if let Some(error) = playing.sink.poll() {
                self.status = format!("Audio output: {error}");
                refresh_presence = playing.sink.failed;
            }
            retry = changed
                && desired.is_some_and(|id| {
                    playing.sink.failed
                        || playing.sink.output.as_ref().is_some_and(|output| {
                            output.mode != OutputMode::Asio && output.id != id
                        })
                });
            if playing.sink.output_lost() && desired.is_some() {
                if self
                    .audio_retry_after
                    .is_none_or(|until| Instant::now() >= until)
                {
                    retry = true;
                } else {
                    ctx.request_repaint_after(Duration::from_millis(500));
                }
            }
        }
        self.apply_gapless_transition(ctx);
        self.observe_lastfm();
        if retry {
            self.reopen_audio(ctx, true);
        } else if refresh_presence {
            self.sync_presence();
        }
        self.record_play();
    }

    pub(super) fn reopen_audio(&mut self, ctx: &egui::Context, paused: bool) {
        let request = self.output_request();
        let volume = self.effective_volume();
        self.observe_lastfm();
        let Some(playing) = &mut self.playing else {
            return;
        };
        self.audio_retry_after = Some(Instant::now() + Duration::from_secs(2));
        playing.sink.pause();
        let Some(path) = self
            .library
            .track_path(playing.id)
            .map(|path| path.to_path_buf())
        else {
            return;
        };
        let pos = playing.sink.get_pos();
        match crate::audio::PreparedSource::open_stream_quality(
            &path,
            request.options,
            playing.quality,
            pos,
        )
        .and_then(|source| AudioTrack::start(source, request, pos, volume, paused, ctx))
        {
            Ok(sink) => {
                self.audio_release = Some(sink.release_gate());
                playing.sink = sink;
                playing.lastfm.rebase(Duration::ZERO);
                self.status = if paused {
                    "Audio output changed. Playback paused.".into()
                } else {
                    String::new()
                };
            }
            Err(error) => self.status = format!("Could not reopen the audio output: {error}"),
        }
        // Reopening can emit the same text twice in a row; restart the fade so
        // the second event is visible for its full lifetime.
        self.status_timer.arm(&self.status);
        self.sync_presence();
    }

    pub(super) fn audio_settings(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if ui.button("Audio setup and PCM check").clicked() {
                self.setup.open(
                    self.library.audio_device.clone(),
                    self.output_mode(),
                );
            }
            if cfg!(windows) && ui
                .button("Apply bit-perfect preset")
                .on_hover_text("WASAPI Exclusive with no conversion, DSP, ReplayGain, fades, or software volume. Hardware verification still needs a digital loopback capture.")
                .clicked()
            {
                self.apply_bit_perfect_preset(ui.ctx());
            }
        });
        let mut selected = self.library.audio_device.clone();
        let mut options = self.library.audio_output;
        if let Some(monitor) = &self.audio_devices {
            let options = &monitor.devices;
            let active_label = options
                .output
                .iter()
                .find(|device| Some(device.id.as_str()) == selected.as_deref())
                .map(|device| device.label.as_str());
            let label = active_label.unwrap_or(if selected.is_some() {
                "Saved device unavailable"
            } else {
                crate::audio::DEFAULT_DEVICE
            });
            egui::ComboBox::from_label("Output device")
                .selected_text(label)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut selected, None, crate::audio::DEFAULT_DEVICE);
                    for device in &options.output {
                        ui.selectable_value(&mut selected, Some(device.id.clone()), &device.label)
                            .on_hover_text(&device.id);
                    }
                });
            if options.output.is_empty() {
                ui.weak("No output devices currently available.");
            }
        }
        let mut asio = self.library.asio.clone();
        if cfg!(target_os = "linux") {
            ui.label("Audio backend · ALSA");
            ui.weak("System default follows your Linux audio settings. Choose a device above to override it.");
        } else {
            egui::ComboBox::from_label("Output mode")
                .selected_text(mode_label(options.mode))
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut options.mode,
                        OutputMode::Shared,
                        mode_label(OutputMode::Shared),
                    );
                    ui.selectable_value(
                        &mut options.mode,
                        OutputMode::Exclusive,
                        mode_label(OutputMode::Exclusive),
                    );
                    if crate::audio::ASIO_BUILT || options.mode == OutputMode::Asio {
                        ui.selectable_value(
                            &mut options.mode,
                            OutputMode::Asio,
                            mode_label(OutputMode::Asio),
                        );
                    }
                });
            if options.mode == OutputMode::Asio {
                self.asio_settings(ui, &mut asio);
            }
            if matches!(options.mode, OutputMode::Exclusive | OutputMode::Asio) {
                let name = match options.mode {
                    OutputMode::Asio => "ASIO",
                    _ => "Exclusive",
                };
                ui.checkbox(&mut options.convert_exclusive, format!("Allow {name} format conversion"))
                .on_hover_text("Try a supported device format if the original rate, channels, or sample format cannot be opened.");
                ui.checkbox(
                    &mut options.fallback_shared,
                    format!("Fall back to WASAPI Shared on an {name} error"),
                );
                ui.checkbox(
                    &mut options.software_gain,
                    format!("Enable software volume in {name}"),
                );
            }
            if options.mode == OutputMode::Exclusive {
                ui.checkbox(
                    &mut options.transition_fades,
                    "Fade out on pause, seek, and stop",
                );
            }
            if matches!(options.mode, OutputMode::Exclusive | OutputMode::Asio) {
                ui.checkbox(&mut options.dop, "Send DSD as DoP (for DACs that support it)")
                .on_hover_text(
                    "Plays DSF and DFF files natively on a DAC that understands DSD over PCM. \
                     Only works without software volume, ReplayGain, effects, and fades. \
                     If the device cannot take it bit-perfectly, DSD is converted to PCM as before.",
                );
                let with_effects = crate::audio::OutputOptions {
                    effects_requested: self.library.audio_dsp.active(),
                    ..options
                };
                if options.dop && !with_effects.dop_possible() {
                    ui.weak("DoP is paused while volume, ReplayGain, effects, or fades are on.");
                }
            }
        }
        egui::ComboBox::from_label("ReplayGain")
            .selected_text(match options.replay_gain.mode {
                GainMode::Off => "Off",
                GainMode::Track => "Track",
                GainMode::Album => "Album",
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut options.replay_gain.mode, GainMode::Off, "Off");
                ui.selectable_value(&mut options.replay_gain.mode, GainMode::Track, "Track");
                ui.selectable_value(&mut options.replay_gain.mode, GainMode::Album, "Album");
            });
        if options.replay_gain.enabled() {
            ui.add(
                egui::Slider::new(&mut options.replay_gain.preamp_db, -24..=12)
                    .suffix(" dB")
                    .text("Preamp"),
            );
        }
        let mut downmix = !options.reject_downmix;
        ui.checkbox(
            &mut downmix,
            "Allow downmix when the output has fewer channels",
        );
        options.reject_downmix = !downmix;
        ui.horizontal(|ui| {
            ui.label("Resampler");
            egui::ComboBox::from_id_salt("resampler-quality")
                .selected_text(options.resampler.label())
                .show_ui(ui, |ui| {
                    for quality in [
                        ResamplerQuality::Fast,
                        ResamplerQuality::Balanced,
                        ResamplerQuality::High,
                        ResamplerQuality::Maximum,
                    ] {
                        ui.selectable_value(&mut options.resampler, quality, quality.label());
                    }
                });
        })
        .response
        .on_hover_text("Used only when the source rate differs from the output rate.");
        ui.checkbox(&mut options.verify_flac, "Verify FLAC MD5 during playback")
            .on_hover_text("Verification runs when playing a complete FLAC from the beginning.");
        let mut dsp = self.library.audio_dsp.clone();
        egui::CollapsingHeader::new("DSP").show(ui, |ui| self.dsp_chain(ui, &mut dsp));
        if selected != self.library.audio_device
            || options != self.library.audio_output
            || asio != self.library.asio
            || dsp != self.library.audio_dsp
        {
            self.library.audio_device = selected;
            self.library.audio_output = options;
            self.library.asio = asio;
            self.library.audio_dsp = dsp;
            crate::audio::clap::rack().retain(&self.library.audio_dsp.plugins);
            self.save();
            self.reopen_audio(ui.ctx(), true);
        }
        if ui
            .add_enabled_ui(self.software_volume_available(), |ui| {
                volume_slider(ui, &mut self.library.volume)
            })
            .inner
            .changed()
        {
            self.library.muted = false;
            self.volume_adjusted();
        }
        if !self.software_volume_available() {
            ui.weak("Use the volume control on your audio device.");
        }
        ui.separator();
        ui.heading("Signal path");
        let Some(playing) = &self.playing else {
            ui.weak("Load a track to inspect the signal path.");
            return;
        };
        let sink = &playing.sink;
        let source = &sink.source;
        let decoded = pcm_format(&source.kind.label(), source.rate, source.channels);
        let Some(output) = &sink.output else {
            ui.label(format!("Decoder: {} · {decoded}", source.codec));
            ui.weak(if sink.failed {
                self.status.as_str()
            } else {
                "Opening audio output…"
            });
            return;
        };

        let summary = if sink.failed || sink.output_lost() {
            self.status.as_str()
        } else if sink.bit_perfect_now() && source.codec == crate::audio::dsd::DOP {
            "Native DSD as DoP at the Windows driver input"
        } else if sink.bit_perfect_now() {
            "Bit-perfect PCM at the Windows driver input"
        } else if output.mode == OutputMode::Shared {
            if cfg!(target_os = "linux") {
                "PCM playback through ALSA"
            } else {
                "WASAPI Shared uses the Windows mixer"
            }
        } else if output.direct.is_none() && output.mode == OutputMode::Asio {
            "ASIO playback with PCM processing"
        } else if output.direct.is_none() {
            "Exclusive playback with PCM processing"
        } else if output.transition_fades {
            "Direct PCM with transition fades enabled"
        } else if sink.underruns() > 0 {
            "Direct PCM interrupted by an underrun"
        } else {
            "Direct PCM format negotiated"
        };
        ui.label(summary);

        let processing = if output.direct.is_some() {
            decoded.clone()
        } else {
            pcm_format("32-bit float PCM", source.rate, source.channels)
        };
        let mapped = pcm_format("32-bit float PCM", source.rate, output.channels);
        let processed = pcm_format("32-bit float PCM", output.rate, output.channels);
        let device_pcm = pcm_format(&output.sample, output.rate, output.channels);
        let bypass_format = if output.direct.is_some() {
            &decoded
        } else {
            &processed
        };
        let volume = self.effective_volume();
        let replay_gain = match source.gain {
            Some(gain) => format!("{:+.1} dB", 20.0 * gain.log10()),
            None if self.library.audio_output.replay_gain.enabled() => "Bypassed · no tag".into(),
            None => "Bypassed".into(),
        };
        let channel_conversion = match source.channels.cmp(&output.channels) {
            std::cmp::Ordering::Greater => "Downmix",
            std::cmp::Ordering::Less => "Upmix",
            std::cmp::Ordering::Equal => "Bypassed",
        };
        let software_volume = if !output.software_gain {
            "Bypassed".into()
        } else if volume == 1.0 {
            "Unity gain".into()
        } else {
            format!("{:.0}%", volume * 100.0)
        };
        let dither = if !output.dither {
            "Bypassed"
        } else if output.software_gain && volume == 0.0 {
            "Bypassed · muted"
        } else {
            "Active"
        };

        let mut rows = vec![
            ("Decoder", source.codec, decoded.as_str()),
            ("ReplayGain", replay_gain.as_str(), processing.as_str()),
            (
                "Channel mapping",
                channel_conversion,
                if source.channels == output.channels {
                    processing.as_str()
                } else {
                    mapped.as_str()
                },
            ),
            (
                "Sinc resampler",
                if source.rate != output.rate {
                    "Active"
                } else {
                    "Bypassed"
                },
                bypass_format.as_str(),
            ),
        ];
        let direct = output.direct.is_some();
        for stage in self.library.audio_dsp.chain() {
            let status = if direct {
                "Off · bit-perfect"
            } else {
                effect_status(output.effects.get(stage))
            };
            rows.push((stage.title(), status, bypass_format.as_str()));
        }
        rows.extend([
            (
                "Software volume",
                software_volume.as_str(),
                bypass_format.as_str(),
            ),
            ("TPDF dither", dither, device_pcm.as_str()),
            ("Driver API", mode_label(output.mode), device_pcm.as_str()),
            (
                "Output device",
                output.device.as_str(),
                match output.mode {
                    OutputMode::Asio => "ASIO driver",
                    _ if cfg!(target_os = "linux") => "ALSA device",
                    _ => "Windows endpoint",
                },
            ),
        ]);
        egui::Grid::new("audio_signal_path")
            .num_columns(3)
            .striped(true)
            .show(ui, |ui| {
                ui.strong("Stage");
                ui.strong("Status");
                ui.strong("PCM format");
                ui.end_row();
                for (stage, status, format) in rows {
                    ui.label(stage);
                    ui.label(status);
                    ui.label(format);
                    ui.end_row();
                }
            });

        ui.horizontal_wrapped(|ui| {
            if let Some(frames) = output.buffer_frames {
                ui.label(format!(
                    "Device buffer: {frames} frames ({:.1} ms)",
                    f64::from(frames) * 1_000.0 / f64::from(output.rate)
                ));
            }
            ui.label(format!("Underruns: {}", sink.underruns()));
        });
        if sink.priority_denied() {
            ui.weak("Real-time thread priority was denied.");
        }
        if output.mode != OutputMode::Asio
            && self
                .library
                .audio_device
                .as_ref()
                .is_some_and(|id| id != &output.id)
        {
            ui.weak(crate::audio::DEFAULT_DEVICE_NOTE);
        }
    }
}

impl Player {
    /// The ASIO driver, channels and buffer size. Drivers are listed on a
    /// thread of their own, because each one is loaded to read it.
    fn asio_settings(&mut self, ui: &mut egui::Ui, asio: &mut AsioSettings) {
        if !crate::audio::ASIO_BUILT {
            ui.weak("This build has no ASIO support, so WASAPI Shared plays instead. The README explains how to build with ASIO.");
            return;
        }
        if self.asio_drivers.list.is_none() {
            self.asio_drivers.refresh(ui.ctx());
        }
        let loading = self.asio_drivers.poll();
        let mut drivers = match &self.asio_drivers.list {
            Some(Ok(list)) => list.clone(),
            _ => Vec::new(),
        };
        // An open ASIO stream keeps its driver loaded, and ASIO then cannot
        // load the others to list them. The open one is still offered.
        let active = self
            .playing
            .as_ref()
            .and_then(|playing| playing.sink.output.as_ref())
            .filter(|output| output.mode == OutputMode::Asio)
            .map(|output| output.device.clone());
        if let Some(name) = &active
            && !drivers.iter().any(|driver| &driver.name == name)
        {
            drivers.insert(
                0,
                crate::audio::AsioDriver {
                    name: name.clone(),
                    channels: 0,
                    rates: Vec::new(),
                    buffer: None,
                    sample: String::new(),
                },
            );
        }
        ui.horizontal(|ui| {
            egui::ComboBox::from_label("ASIO driver")
                .selected_text(asio.driver.as_deref().unwrap_or("First installed"))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut asio.driver, None, "First installed");
                    for driver in &drivers {
                        ui.selectable_value(
                            &mut asio.driver,
                            Some(driver.name.clone()),
                            &driver.name,
                        );
                    }
                });
            if ui
                .add_enabled(!loading, egui::Button::new("Refresh"))
                .clicked()
            {
                self.asio_drivers.refresh(ui.ctx());
            }
        });
        match &self.asio_drivers.list {
            _ if loading => {
                ui.weak("Looking for ASIO drivers…");
            }
            Some(Err(error)) => {
                ui.weak(format!("Could not list the ASIO drivers: {error}"));
            }
            Some(Ok(list)) if active.is_some() && list.len() < 2 => {
                ui.weak("While a track is open through ASIO, other drivers cannot be listed. Stop playback and press Refresh to see them.");
            }
            Some(Ok(list)) if list.is_empty() => {
                ui.weak("No ASIO driver with outputs was found.");
            }
            _ => {}
        }
        let current = match &asio.driver {
            Some(name) => drivers.iter().find(|driver| &driver.name == name),
            None => drivers.first(),
        };
        let max_channels = current
            .map(|driver| driver.channels)
            .filter(|&channels| channels > 0)
            .unwrap_or(8);
        egui::ComboBox::from_label("Output channels")
            .selected_text(
                asio.channels
                    .map_or("Follow the track".into(), |n| n.to_string()),
            )
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut asio.channels, None, "Follow the track");
                for channels in 1..=max_channels {
                    ui.selectable_value(&mut asio.channels, Some(channels), channels.to_string());
                }
            });
        let (min, max) = current
            .and_then(|driver| driver.buffer)
            .unwrap_or((32, 8192));
        egui::ComboBox::from_label("Buffer size")
            .selected_text(
                asio.buffer
                    .map_or("Driver default".into(), |n| format!("{n} frames")),
            )
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut asio.buffer, None, "Driver default");
                for frames in (5..=14).map(|shift| 1_u32 << shift) {
                    if (min..=max).contains(&frames) {
                        ui.selectable_value(
                            &mut asio.buffer,
                            Some(frames),
                            format!("{frames} frames"),
                        );
                    }
                }
            })
            .response
            .on_hover_text("Smaller buffers react faster but can drop out on a busy system.");
        if let Some(driver) = current.filter(|driver| driver.channels > 0) {
            let rates: Vec<String> = driver
                .rates
                .iter()
                .map(|rate| format!("{}", f64::from(*rate) / 1000.0))
                .collect();
            ui.weak(format!(
                "{} outputs · {} · {} kHz",
                driver.channels,
                driver.sample,
                rates.join(", ")
            ));
        }
    }
}

fn pcm_format(sample: &str, rate: u32, channels: u16) -> String {
    format!("{rate} Hz · {channels} ch · {sample}")
}

fn effect_status(active: bool) -> &'static str {
    if active { "Active" } else { "Bypassed" }
}

fn mode_label(mode: OutputMode) -> &'static str {
    match mode {
        OutputMode::Shared if cfg!(target_os = "linux") => "ALSA",
        OutputMode::Shared => "WASAPI Shared",
        OutputMode::Exclusive => "WASAPI Exclusive",
        OutputMode::Asio if crate::audio::ASIO_BUILT => "ASIO",
        OutputMode::Asio => "ASIO (not in this build)",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bit_perfect_preset_bypasses_every_pcm_stage() {
        let options = bit_perfect_options();
        assert_eq!(options.mode, OutputMode::Exclusive);
        assert!(!options.convert_exclusive);
        assert!(!options.fallback_shared);
        assert!(!options.software_gain);
        assert!(!options.transition_fades);
        assert!(!options.replay_gain.enabled());
        assert!(options.reject_downmix);
        assert!(!options.effects_requested);
        assert_eq!(options.resampler, ResamplerQuality::Maximum);
        assert!(!crate::audio::dsp::Settings::default().active());
    }
}
