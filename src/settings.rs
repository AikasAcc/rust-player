use crate::{Player, ThemeDraft};
use eframe::egui;

/// Ready-made group-header formats in Settings → Columns.
const GROUP_PRESETS: &[(&str, &str)] = &[
    (
        "Album artist · album",
        "$if2(%album artist%,'Unknown artist')[ · %album%]",
    ),
    (
        "Album artist · year · album",
        "$if2(%album artist%,'Unknown artist')[ · %date%][ · %album%]",
    ),
    ("Genre", "$if2(%genre%,'No genre')"),
    ("Year", "$if2(%date%,'No year')"),
    ("Folder", "%directory%"),
];

const BUG_REPORT_URL: &str = "https://github.com/AikasAcc/rust-player/issues/new/choose";

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Page {
    #[default]
    General,
    Audio,
    Playback,
    Appearance,
    Columns,
    Hotkeys,
    Converter,
    Integrations,
    About,
}

impl Player {
    pub(super) fn settings_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut page) = self.dialogs.settings_page else {
            return;
        };
        let mut open = true;
        let mut changed = false;
        egui::Window::new("Settings")
            .open(&mut open)
            .collapsible(false)
            .default_width(754.0)
            .default_height(530.)
            .show(ctx, |ui| {
                let height = (ctx.content_rect().height() - 112.0).clamp(180.0, 590.0);
                let wide = ui.available_width() >= 610.0
                    && height >= 9.0 * (ui.spacing().interact_size.y + 3.0) + 60.0;
                let pages = [
                    (Page::General, "General"),
                    (Page::Audio, "Audio"),
                    (Page::Playback, "Playback"),
                    (Page::Appearance, "Appearance"),
                    (Page::Columns, "Columns"),
                    (Page::Hotkeys, "Hotkeys"),
                    (Page::Converter, "Converter"),
                    (Page::Integrations, "Integrations"),
                    (Page::About, "About"),
                ];
                if !wide {
                    let current = pages.iter().find(|(id, _)| *id == page).unwrap().1;
                    egui::ComboBox::from_id_salt("settings navigation")
                        .width(ui.available_width())
                        .selected_text(current)
                        .show_ui(ui, |ui| {
                            for (section, label) in pages {
                                ui.selectable_value(&mut page, section, label);
                            }
                        });
                }
                ui.horizontal_top(|ui| {
                    if wide {
                        ui.allocate_ui_with_layout(
                            egui::vec2(156.0, height),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                ui.set_width(156.0);
                                ui.spacing_mut().item_spacing.y = 3.0;
                                for (section, label) in pages {
                                    if matches!(section, Page::Appearance | Page::Converter) {
                                        ui.add_space(6.0);
                                        ui.separator();
                                        ui.add_space(6.0);
                                    }
                                    if crate::navigation_item(ui, page == section, label).clicked()
                                    {
                                        page = section;
                                    }
                                }
                            },
                        );
                        ui.separator();
                    }
                    ui.vertical(|ui| {
                        ui.set_width(ui.available_width());
                        if wide {
                            let name = pages
                                .iter()
                                .find(|(section, _)| *section == page)
                                .map_or("", |(_, name)| *name);
                            ui.label(egui::RichText::new(name).size(22.).strong());
                            ui.add_space(3.);
                            ui.separator();
                        }
                        egui::ScrollArea::vertical()
                            .id_salt(("settings page", page as u8))
                            .auto_shrink([false, false])
                            .max_height((height - if wide { 50. } else { 44. }).max(120.))
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 9.;
                                changed |= self.settings_page(ui, page);
                            });
                    });
                });
            });
        if page != Page::Hotkeys || !open {
            self.hotkey_recording = None;
        }
        self.dialogs.settings_page = open.then_some(page);
        if !open && let Some(draft) = self.theme_draft.take() {
            self.restore_applied_theme(ctx, &draft);
        }
        if changed {
            self.save();
        }
    }

    fn settings_page(&mut self, ui: &mut egui::Ui, page: Page) -> bool {
        let ctx = &ui.ctx().clone();
        // Keep unchecked boxes and radio buttons visible on low-contrast surfaces.
        let border = ui.visuals().window_stroke.color;
        ui.visuals_mut().widgets.inactive.bg_stroke = egui::Stroke::new(1.0_f32, border);
        let mut changed = false;
        match page {
            Page::General => {
                changed |= ui
                    .checkbox(&mut self.library.media_keys, "Use keyboard media keys")
                    .changed();
                self.media_key_status(ui);
                ui.separator();
                if cfg!(windows) {
                    ui.heading("Open from Windows");
                    ui.weak("Register supported formats to open tracks from Explorer.");
                } else {
                    ui.heading("Open from the file manager");
                    ui.weak("Add Rust Player to the applications menu and make it the default for supported formats.");
                }
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Set as default audio player").clicked() {
                        self.file_assoc_status = match crate::file_assoc::register() {
                            Ok(()) => {
                                "Registered. Double-click an audio file to play it here.".into()
                            }
                            Err(error) => format!("Could not register: {error}"),
                        };
                    }
                    if ui.button("Remove association").clicked() {
                        self.file_assoc_status = match crate::file_assoc::unregister() {
                            Ok(()) => "Association removed.".into(),
                            Err(error) => format!("Could not remove: {error}"),
                        };
                    }
                    if ui.button("Check status").clicked() {
                        self.file_assoc_status = if crate::file_assoc::is_registered() {
                            "Rust Player is the current default for supported audio files.".into()
                        } else {
                            "Rust Player is not the current default for audio files.".into()
                        };
                    }
                });
                if !self.file_assoc_status.is_empty() {
                    ui.label(&self.file_assoc_status);
                }
                ui.separator();
                ui.heading("Updates");
                changed |= ui
                    .checkbox(
                        &mut self.library.check_for_updates,
                        "Check for updates when Rust Player starts",
                    )
                    .changed();
                changed |= ui
                    .add_enabled(
                        self.library.check_for_updates,
                        egui::Checkbox::new(
                            &mut self.library.automatic_updates,
                            "Automatically download and install updates on exit",
                        ),
                    )
                    .changed();
                ui.weak("Automatic updates require startup checks. Verified updates install when you close the player.");
                changed |= ui
                    .checkbox(
                        &mut self.library.show_update_button,
                        "Show update button in the header",
                    )
                    .changed();
                if self.library.show_update_button
                    && self.library.dismissed_update.is_some()
                    && ui.small_button("Restore dismissed update button").clicked()
                {
                    self.library.dismissed_update = None;
                    changed = true;
                }
                if ui
                    .add_enabled(
                        !matches!(
                            self.updater,
                            crate::update::State::Checking(_)
                                | crate::update::State::Downloading(_)
                                | crate::update::State::Ready(_)
                                | crate::update::State::Installing
                        ),
                        egui::Button::new("Check now"),
                    )
                    .clicked()
                {
                    self.updater.check(ctx, env!("CARGO_PKG_VERSION"));
                }
                match &self.updater {
                    crate::update::State::Idle => {
                        ui.weak("Checks GitHub for newer stable releases.");
                    }
                    crate::update::State::Checking(_) => {
                        ui.weak("Checking GitHub for updates…");
                    }
                    crate::update::State::UpToDate => {
                        ui.weak("Rust Player is up to date.");
                    }
                    crate::update::State::Available(release) => {
                        let release = release.clone();
                        ui.horizontal_wrapped(|ui| {
                            ui.label(format!("{} is available.", release.version));
                            if ui.button("Release notes").clicked() {
                                ctx.open_url(egui::OpenUrl::new_tab(&release.page_url));
                            }
                            if ui.button("Update and restart").clicked() {
                                self.update_now(ctx);
                            }
                        });
                    }
                    crate::update::State::Downloading(_) => {
                        ui.weak("Downloading and verifying the update…");
                        if self.update_controls.restart_requested
                            && ui.button("Cancel restart").clicked()
                        {
                            self.update_controls.restart_requested = false;
                        }
                    }
                    crate::update::State::Ready(_) => {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(if self.library.auto_install_enabled() {
                                "Verified update will install on exit."
                            } else {
                                "Verified update ready."
                            });
                            if ui.button("Install and restart").clicked() {
                                self.update_now(ctx);
                            }
                        });
                    }
                    crate::update::State::Installing => {
                        ui.weak("Installing the update; Rust Player will restart…");
                    }
                    crate::update::State::Failed(error) => {
                        ui.colored_label(ui.visuals().error_fg_color, error);
                    }
                }
            }
            Page::Audio => {
                self.audio_settings(ui);
            }
            Page::Playback => {
                changed |= self.gapless_settings(ui);
                changed |= self.format_settings(ui);
                changed |= ui
                    .checkbox(
                        &mut self.library.restore_last_track,
                        "Restore last track and position on startup",
                    )
                    .changed();
                changed |= ui
                    .checkbox(
                        &mut self.library.restart_track_on_previous,
                        "Restart the current track when pressing Previous after 3 seconds",
                    )
                    .changed();
            }
            Page::Appearance => {
                changed |= self.layout_settings(ui);
                ui.horizontal_wrapped(|ui| {
                    ui.label("Accent source");
                    let mut source = if self.library.playlist_art.accent {
                        2
                    } else {
                        usize::from(self.library.artwork_accent)
                    };
                    for (i, label) in ["Theme", "Album artwork", "Playlist cover"]
                        .into_iter()
                        .enumerate()
                    {
                        if ui.selectable_value(&mut source, i, label).changed() {
                            self.library.artwork_accent = i == 1;
                            self.library.playlist_art.accent = i == 2;
                            changed = true;
                        }
                    }
                });
                changed |= ui
                    .checkbox(
                        &mut self.library.playlist_art.header,
                        "Show playlist cover and duration in header",
                    )
                    .changed();
                ui.horizontal_wrapped(|ui| {
                    ui.label("Playlist covers");
                    for (size, label) in [(0, "Off"), (24, "Small"), (30, "Medium"), (42, "Large")]
                    {
                        changed |= ui
                            .selectable_value(&mut self.library.playlist_art.size, size, label)
                            .changed();
                    }
                });
                changed |= ui
                    .checkbox(
                        &mut self.library.mini_always_show,
                        "Mini player · Always show controls",
                    )
                    .changed();
                changed |= ui
                    .checkbox(&mut self.library.reduce_motion, "Reduce motion")
                    .changed();
                changed |= ui
                    .checkbox(
                        &mut self.library.track_artwork,
                        "Show album covers beside track titles",
                    )
                    .changed();
                changed |= ui
                    .checkbox(
                        &mut self.library.spectrum,
                        "Show a spectrum beside the volume",
                    )
                    .on_hover_text("Redraws about 30 times a second while music plays")
                    .changed();
                if self.library.spectrum {
                    use crate::visualize::Mode;
                    ui.horizontal_wrapped(|ui| {
                        changed |= ui
                            .add(
                                egui::Slider::new(&mut self.library.spectrum_width, 60..=220)
                                    .text("Width"),
                            )
                            .changed();
                        let mut rgb = self.library.spectrum_color.unwrap_or_else(|| {
                            ui.visuals().selection.stroke.color.to_array()[..3]
                                .try_into()
                                .unwrap()
                        });
                        if ui.color_edit_button_srgb(&mut rgb).changed() {
                            self.library.spectrum_color = Some(rgb);
                            changed = true;
                        }
                        if ui
                            .selectable_label(self.library.spectrum_color.is_none(), "Use accent")
                            .clicked()
                        {
                            self.library.spectrum_color = None;
                            changed = true;
                        }
                    });

                    ui.horizontal_wrapped(|ui| {
                        for (mode, label) in [
                            (Mode::Bars, "Bars"),
                            (Mode::Line, "Line"),
                            (Mode::Oscilloscope, "Oscilloscope"),
                        ] {
                            changed |= ui
                                .selectable_value(&mut self.library.spectrum_mode, mode, label)
                                .changed();
                        }
                        changed |= ui
                            .checkbox(&mut self.library.spectrum_fast, "60 FPS")
                            .changed();
                        if self.library.spectrum_mode != Mode::Oscilloscope {
                            changed |= ui
                                .checkbox(&mut self.library.spectrum_smooth, "Smooth decay")
                                .changed();
                        }
                    });
                }
                changed |= ui
                            .checkbox(&mut self.library.waveform_seekbar, "Show the waveform in the seekbar")
                            .on_hover_text("Each track is read once in the background; the result is kept for next time")
                            .changed();
                self.begin_theme_edit();
                self.theme_editor(ui);
            }
            Page::Columns => {
                changed |= self.column_settings(ui);
            }
            Page::Hotkeys => {
                changed |= self.hotkey_settings(ui);
                ui.add_space(12.0);
                changed |= self.window_shortcut_settings(ui);
            }
            Page::Converter => {
                if self.converter_settings(ui) {
                    changed = true;
                    // The decoder uses the converter's FFmpeg path.
                    crate::audio::ffmpeg::apply(
                        self.library.ffmpeg_decoding,
                        &self.library.converter,
                    );
                }
            }
            Page::Integrations => {
                self.online_lyrics_setting(ui);
                changed |= ui
                    .checkbox(
                        &mut self.library.auto_save_lyrics,
                        "Save lyrics found online next to the track",
                    )
                    .on_hover_text(
                        "Writes a .lrc (synced) or .txt file beside the audio file. \
                                 An existing lyrics file is never replaced.",
                    )
                    .changed();
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Discord").clicked() {
                        self.dialogs.discord_settings = true;
                    }
                    if ui.button("Plugins").clicked() {
                        self.dialogs.plugins_open = true;
                    }
                });
                ui.separator();
                self.tag_source_settings(ui);
                ui.separator();
                self.lastfm_settings(ui);
                ui.separator();
                changed |= self.remote_settings(ui);
                ui.separator();
                changed |= self.dlna_settings(ui);
            }
            Page::About => {
                ui.label(concat!("Rust Player ", env!("CARGO_PKG_VERSION")));
                self.diagnostic_settings(ui);
                ui.horizontal_wrapped(|ui| {
                    if ui.button("GitHub").clicked() {
                        ctx.open_url(egui::OpenUrl::new_tab(crate::PROJECT_URL));
                    }
                    if ui.button("Report a bug").clicked() {
                        ctx.open_url(egui::OpenUrl::new_tab(BUG_REPORT_URL));
                    }
                });
                ui.weak("Use Copy diagnostics to include audio format details in a bug report.");
            }
        }
        changed
    }

    fn layout_settings(&mut self, ui: &mut egui::Ui) -> bool {
        use crate::layout::{Edge, PRESETS, Panel, Side};
        let before = self.library.layout;
        let layout = &mut self.library.layout;
        ui.horizontal_wrapped(|ui| {
            ui.label("Layout");
            for (name, preset) in PRESETS {
                if ui.selectable_label(*layout == preset, name).clicked() {
                    *layout = preset;
                }
            }
        });
        egui::Grid::new("layout areas")
            .num_columns(4)
            .show(ui, |ui| {
                ui.label("Playlists");
                ui.radio_value(&mut layout.sidebar, Side::Left, "Left");
                ui.radio_value(&mut layout.sidebar, Side::Right, "Right");
                ui.end_row();
                ui.label("Queue and track");
                ui.radio_value(&mut layout.inspector, Panel::Left, "Left");
                ui.radio_value(&mut layout.inspector, Panel::Right, "Right");
                ui.radio_value(&mut layout.inspector, Panel::Hidden, "Hidden");
                ui.end_row();
                ui.label("Controls");
                ui.radio_value(&mut layout.controls, Edge::Top, "Top");
                ui.radio_value(&mut layout.controls, Edge::Bottom, "Bottom");
                ui.end_row();
            });
        let preset_changed = before != self.library.layout;
        if preset_changed && self.library.dock.is_some() {
            // The presets stay starting points for the free layout.
            self.set_free_layout(true);
        }
        let mut free = self.library.dock.is_some();
        let mut free_changed = false;
        ui.horizontal_wrapped(|ui| {
            free_changed = ui
                .checkbox(&mut free, "Free layout")
                .on_hover_text(
                    "Arrange the panels yourself: drag tabs into splits and stacks,                      and open several album lists with their own levels.",
                )
                .changed();
            if free {
                ui.toggle_value(&mut self.dock.editing, "Edit layout")
                    .on_hover_text("Move, add and close panels. Off keeps them in place.");
                if ui
                    .button("Reset layout")
                    .on_hover_text("Back to the Classic layout")
                    .clicked()
                {
                    self.library.layout = PRESETS[0].1;
                    self.set_free_layout(true);
                    free_changed = true;
                }
            }
        });
        if free_changed {
            self.set_free_layout(free);
        }
        ui.separator();
        preset_changed || free_changed
    }

    /// Title format for the title column and the custom playlist columns,
    /// each with a live preview on the first selected (or first) track.
    fn column_settings(&mut self, ui: &mut egui::Ui) -> bool {
        use crate::title_format::{Column, PRESETS, Script, Track};
        let list = self.library.selected;
        let sample = self.library.playlists.get(list).and_then(|playlist| {
            let index = self.track_selection.iter().min().copied().unwrap_or(0);
            let path = playlist.tracks.get(index)?;
            let info = self
                .views
                .get(&list)
                .and_then(|view| view.tracks.get(index));
            let favorite = self
                .library
                .track_id((list, index))
                .is_some_and(|id| self.library.is_favorite_id(id));
            Some((path.clone(), info.cloned(), favorite))
        });
        let preview = |ui: &mut egui::Ui, source: &str| match Script::parse(source) {
            Err(error) => {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            Ok(script) => {
                if let Some((path, info, favorite)) = &sample {
                    let favorite = *favorite;
                    let text = script.format(
                        &Track::new(info.as_ref(), path).with_context(&self.listening, favorite),
                    );
                    ui.weak(format!("Preview: {text}"));
                }
            }
        };
        let mut changed = false;
        ui.strong("Title column");
        changed |= ui
            .add(
                egui::TextEdit::singleline(&mut self.library.title_format)
                    .hint_text("Built-in: title with artist link")
                    .desired_width(f32::INFINITY),
            )
            .changed();
        if !self.library.title_format.trim().is_empty() {
            preview(ui, self.library.title_format.trim());
        }
        ui.add_space(6.0);
        ui.strong("Group headers");
        let mut regroup = false;
        ui.horizontal(|ui| {
            regroup |= ui
                .add(
                    egui::TextEdit::singleline(&mut self.library.group_format)
                        .hint_text("Built-in: album artist · album")
                        .desired_width(ui.available_width() - 80.0),
                )
                .changed();
            ui.menu_button("Presets", |ui| {
                for (label, format) in GROUP_PRESETS {
                    if ui.button(*label).on_hover_text(*format).clicked() {
                        self.library.group_format = (*format).into();
                        regroup = true;
                        ui.close();
                    }
                }
            });
        });
        if !self.library.group_format.trim().is_empty() {
            preview(ui, self.library.group_format.trim());
        }
        changed |= regroup;
        ui.add_space(6.0);
        ui.strong("Window title");
        changed |= ui
            .add(
                egui::TextEdit::singleline(&mut self.library.window_title_format)
                    .hint_text("Built-in: Rust Player")
                    .desired_width(f32::INFINITY),
            )
            .on_hover_text("Shown in the taskbar and Alt+Tab while a track is loaded")
            .changed();
        if !self.library.window_title_format.trim().is_empty() {
            preview(ui, self.library.window_title_format.trim());
        }
        ui.add_space(6.0);
        ui.strong("Extra columns");
        ui.weak(
            "Shown between title and time, left to right. In a narrow window the leftmost \
             ones hide first. Click a column header to sort by it; drag its left edge \
             to resize it.",
        );
        let mut action = None;
        let count = self.library.columns.len();
        for (index, column) in self.library.columns.iter_mut().enumerate() {
            ui.push_id(index, |ui| {
                ui.horizontal(|ui| {
                    changed |= ui
                        .add(egui::TextEdit::singleline(&mut column.name).desired_width(90.0))
                        .on_hover_text("Column header")
                        .changed();
                    changed |= ui
                        .add(egui::TextEdit::singleline(&mut column.format).desired_width(200.0))
                        .on_hover_text("Title-format expression")
                        .changed();
                });
                ui.horizontal(|ui| {
                    changed |= ui
                        .add(
                            egui::DragValue::new(&mut column.width)
                                .range(30.0..=600.0)
                                .suffix(" px"),
                        )
                        .changed();
                    changed |= ui
                        .checkbox(&mut column.align_right, "Right-aligned")
                        .changed();
                    if ui.add_enabled(index > 0, egui::Button::new("↑")).clicked() {
                        action = Some((index, -1));
                    }
                    if ui
                        .add_enabled(index + 1 < count, egui::Button::new("↓"))
                        .clicked()
                    {
                        action = Some((index, 1));
                    }
                    if ui.button("Remove").clicked() {
                        action = Some((index, 0));
                    }
                });
                preview(ui, &column.format);
                ui.separator();
            });
        }
        if let Some((index, step)) = action {
            match step {
                0 => {
                    self.library.columns.remove(index);
                }
                -1 => self.library.columns.swap(index, index - 1),
                _ => self.library.columns.swap(index, index + 1),
            }
            changed = true;
        }
        ui.menu_button("Add column", |ui| {
            for (name, format, width, align_right) in PRESETS {
                if ui.button(*name).on_hover_text(*format).clicked() {
                    self.library.columns.push(Column {
                        name: (*name).into(),
                        format: (*format).into(),
                        width: *width,
                        align_right: *align_right,
                    });
                    changed = true;
                    ui.close();
                }
            }
            ui.separator();
            if ui.button("Custom").clicked() {
                self.library.columns.push(Column {
                    name: "Custom".into(),
                    format: "[%artist% - ]%title%".into(),
                    ..Column::default()
                });
                changed = true;
                ui.close();
            }
        });
        ui.add_space(6.0);
        ui.collapsing("Format syntax", |ui| {
            ui.label(
                "%artist%  a field; prints ? when missing\n\
                 [ … ]  shown only if a field inside was found\n\
                 ' … '  literal text, for characters like % [ ] $ ( ) ,\n\
                 $if(cond,then[,else])  $if2(a,b)  $if3(a,b,…,else)\n\
                 $not(x)  $and(…)  $or(…)  $strcmp(a,b)  $stricmp(a,b)\n\
                 $ifequal(a,b,then,else)  $ifgreater(a,b,then,else)\n\
                 $upper(x)  $lower(x)  $caps(x)  $trim(x)  $len(x)\n\
                 $left(x,n)  $right(x,n)  $num(x,n)  $pad(x,n)  $pad_right(x,n)\n\
                 $replace(x,from,to,…)  $repeat(x,n)  $add  $sub  $mul  $div  $mod",
            );
            ui.weak(
                "Fields: title, artist, album artist, album, genre, date, tracknumber, \
                 discnumber, length, length_seconds, filename, filename_ext, ext, \
                 directory, path, play_count, first_played, last_played, added (UTC dates), \
                 rating, favorite",
            );
        });
        if regroup {
            self.rebuild_views();
        }
        changed
    }

    fn media_key_status(&self, ui: &mut egui::Ui) {
        if !self.library.media_keys {
            return;
        }
        match &self.media_keys {
            Ok(_) => {
                ui.weak("Windows handles Play/Pause, Previous, and Next.");
            }
            Err(error) if self.taskbar.is_some() => {
                ui.weak("Media keys are available while Rust Player has focus.")
                    .on_hover_text(error);
            }
            Err(error) => {
                ui.weak("Windows media keys are unavailable.")
                    .on_hover_text(error);
            }
        }
    }

    pub(super) fn online_lyrics_setting(&mut self, ui: &mut egui::Ui) {
        let changed = ui
            .checkbox(
                &mut self.library.online_lyrics,
                "Find missing lyrics online",
            )
            .on_hover_text(format!(
                "Send the title and artist to {} when local lyrics are missing.",
                crate::lyrics::SERVICES
            ))
            .changed();
        if changed {
            self.save();
            if self.library.online_lyrics
                && self
                    .playing
                    .as_ref()
                    .is_some_and(|p| p.media.lyrics.trim().is_empty())
            {
                self.lookup_lyrics(ui.ctx());
            }
        }
    }

    pub(super) fn open_theme_editor(&mut self) {
        self.dialogs.settings_page = Some(Page::Appearance);
    }

    fn begin_theme_edit(&mut self) {
        if self.theme_draft.is_some() {
            return;
        }
        let selected = self.library.saved_theme_index();
        let name = selected.map_or_else(String::new, |index| {
            self.library.named_themes[index].name.clone()
        });
        self.theme_draft = Some(ThemeDraft {
            theme: self.library.theme,
            font: self.library.font.clone(),
            font_error: String::new(),
            background: self.library.background.clone(),
            themes: self.library.named_themes.clone(),
            saved_themes_changed: false,
            selected,
            name,
            theme_error: String::new(),
            copy_background: false,
        });
    }
}

impl crate::Player {
    /// Settings → Playback: formats beyond the built-in decoders.
    fn format_settings(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        ui.add_space(8.0);
        ui.strong("Formats");
        if ui
            .checkbox(
                &mut self.library.ffmpeg_decoding,
                "Decode other formats with FFmpeg (Musepack, TAK, TTA, WMA, AC-3, …)",
            )
            .on_hover_text(
                "Uses the FFmpeg set under Settings → Converter, or the one on PATH. \
                 Rust Player downloads nothing.",
            )
            .changed()
        {
            crate::audio::ffmpeg::apply(self.library.ffmpeg_decoding, &self.library.converter);
            changed = true;
        }
        if self.library.ffmpeg_decoding {
            match crate::audio::ffmpeg::program() {
                Some(program) => {
                    ui.weak(format!("Using {}", program.display()));
                }
                None if crate::audio::ffmpeg::enabled() => {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        "FFmpeg was not found. Set its path under Settings → Converter or add it to PATH.",
                    );
                }
                None => {
                    ui.weak("Looking for FFmpeg…");
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(250));
                }
            }
        }
        if ui
            .checkbox(
                &mut self.library.archives,
                "Play music inside ZIP and 7z archives",
            )
            .on_hover_text(
                "Adding an archive adds the music inside it. A track is extracted to a \
                 temporary folder before it plays; files inside archives are read-only.",
            )
            .changed()
        {
            crate::archive::set_enabled(self.library.archives);
            changed = true;
        }
        changed |= ui
            .checkbox(
                &mut self.library.rating_tags,
                "Also write ratings into the files' tags",
            )
            .on_hover_text(
                "Ratings are always kept in Rust Player. With this on they are also \
                 written into the file: POPM like Windows Media Player for MP3, a RATING \
                 field from 0 to 100 for FLAC and Ogg. Ratings already in tags are read \
                 either way.",
            )
            .changed();
        changed
    }
}
