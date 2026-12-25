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

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum AppearanceTab {
    #[default]
    Themes,
    Style,
    Header,
    Wallpaper,
    Layout,
    Display,
}

// Search destinations are stable even when the controls are hidden or scrolled off screen.
fn destinations(query: &str) -> impl Iterator<Item = (Page, AppearanceTab, &'static str)> + '_ {
    use AppearanceTab::*;
    let q = query.to_lowercase();
    [
      (Page::General,Themes,"General · Search, startup & updates","default spotify soundcloud youtube update language media keys files backup import export allgemein"),
      (Page::Audio,Themes,"Audio · Output & processing","device sound wasapi equalizer dsp replaygain volume buffer"),
      (Page::Playback,Themes,"Playback · Crossfade, loudness & resume","gapless repeat match loudness automatically lautstärke spotify level ads mute restore restart position wiedergabe formats"),
      (Page::Appearance,Themes,"Appearance · Themes","presets design theme"),
      (Page::Appearance,Style,"Appearance · Colors & type","colours font text size density farbe schrift"),
      (Page::Appearance,Header,"Appearance · Header & icon","title logo branding name symbol"),
      (Page::Appearance,Wallpaper,"Appearance · Wallpaper","image background blur hintergrund"),
      (Page::Appearance,Layout,"Appearance · Layout & compact mode","sidebar queue panels window corners rounding dock compact mode kompakt"),
      (Page::Appearance,Display,"Appearance · Player","transitions duration fade übergang übergangsdauer dauer farbe background hintergrund subtle and lighting liquid satin gloss glass glossy polish finish surfaces album accent source covers playlist visuals spectrum waveform animation reduce motion fps queue akzent player online artwork spotify color"),
      (Page::Columns,Themes,"Columns · Titles & groups","format headers alt tab spalten"),
      (Page::Hotkeys,Themes,"Hotkeys · Keyboard shortcuts","keys tastatur"),
      (Page::Converter,Themes,"Converter · Formats","convert export codec"),
      (Page::Integrations,Themes,"Integrations · Music services","spotify youtube music discord last.fm lastfm lyrics"),
      (Page::About,Themes,"About · Version & support","github help issue bug"),
    ].into_iter().filter(move |(_,_,title,terms)|{
        let text=format!("{} {terms}",title.to_lowercase());
        q.split_whitespace().all(|word|text.contains(word))
    }).map(|(page,tab,label,_)|(page,tab,label))
}

impl AppearanceTab {
    fn bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.;
            for (tab, name) in [
                (Self::Themes, "Themes"),
                (Self::Style, "Colors & type"),
                (Self::Header, "Header & icon"),
                (Self::Wallpaper, "Wallpaper"),
                (Self::Layout, "Layout"),
                (Self::Display, "Player"),
            ] {
                let selected = *self == tab;
                let response = ui.add(egui::Button::selectable(selected, name).frame(false));
                let t = ui
                    .ctx()
                    .animate_bool(response.id.with("underline"), selected);
                if t > 0.0 {
                    let rect = response.rect.shrink2(egui::vec2(4., 0.));
                    let radius = rect.width() * 0.5 * t;
                    ui.painter().hline(
                        rect.center().x - radius..=rect.center().x + radius,
                        rect.bottom(),
                        egui::Stroke::new(2.0_f32, ui.visuals().selection.stroke.color),
                    );
                }
                if response.clicked() {
                    *self = tab;
                }
            }
        });
    }
}
/// Keep labels, rails and editable values on the same baseline.
pub(crate) fn adjustment(ui: &mut egui::Ui, name: &str, slider: egui::Slider<'_>) {
    let width = ui.available_width();
    let column = ui.text_style_height(&egui::TextStyle::Body) * 8.4;
    ui.horizontal_wrapped(|ui| {
        let label = ui
            .allocate_ui_with_layout(
                egui::vec2(column, ui.spacing().interact_size.y),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.set_width(column);
                    ui.label(name)
                },
            )
            .inner;
        let space = if width < column + 165. {
            width
        } else {
            width - column - ui.spacing().item_spacing.x
        };
        ui.spacing_mut().slider_width = (space - 85.).clamp(70., 350.);
        ui.spacing_mut().interact_size.y = 18.;
        let accent = ui.visuals().selection.stroke.color;
        ui.visuals_mut().selection.bg_fill = accent;
        ui.visuals_mut().widgets.inactive.fg_stroke = egui::Stroke::new(2.0_f32, accent);
        ui.add(slider).labelled_by(label.id);
    });
}

impl Player {
    pub(super) fn settings_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut page) = self.dialogs.settings_page else {
            return;
        };
        let mut open = true;
        let mut changed = false;
        let window = egui::Window::new("Settings");
        #[cfg(windows)]
        let window = if let Some(video) = self.dialogs.services.embedded.video_rect {
            let mut safe = ctx.content_rect().shrink(6.);
            safe.max.x = video.left() - 8.;
            window
                .constrain_to(safe)
                .max_width((safe.width() - 30.).max(220.))
        } else {
            window
        };
        window
            .open(&mut open)
            .collapsible(false)
            .default_width(798.0)
            .default_height(530.)
            .show(ctx, |ui| {
                let height = (ctx.content_rect().height() - 112.0).clamp(180.0, 610.0);
                ui.spacing_mut().slider_rail_height = 4.;
                ui.visuals_mut().handle_shape = egui::style::HandleShape::Circle;
                ui.visuals_mut().slider_trailing_fill = true;
                let track = ui
                    .visuals()
                    .panel_fill
                    .lerp_to_gamma(ui.visuals().text_color(), 0.20);
                ui.visuals_mut().widgets.inactive.bg_fill = track;
                let wide = ui.available_width() >= 610.0
                    && height >= 9.0 * (ui.spacing().interact_size.y.max(31.) + 3.0) + 70.0;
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
                ui.horizontal(|ui| {
                    let width = (ui.available_width() - 62.).max(95.);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.dialogs.settings_query)
                            .hint_text("Search settings")
                            .desired_width(width)
                            .margin(egui::Margin::symmetric(10, 6)),
                    );
                    if !self.dialogs.settings_query.is_empty() && ui.button("Clear").clicked() {
                        self.dialogs.settings_query.clear();
                    }
                });
                ui.separator();
                let height = height - 42.;
                if !self.dialogs.settings_query.trim().is_empty() {
                    let query = self.dialogs.settings_query.clone();
                    egui::ScrollArea::vertical()
                        .id_salt("setting matches")
                        .max_height(height)
                        .show(ui, |ui| {
                            let mut found = false;
                            for (dest, tab, label) in destinations(&query) {
                                found = true;
                                if ui
                                    .add_sized(
                                        [ui.available_width(), 34.],
                                        egui::Button::new(label).frame(false),
                                    )
                                    .clicked()
                                {
                                    page = dest;
                                    self.dialogs.appearance_tab = tab;
                                    self.dialogs.settings_query.clear();
                                }
                            }
                            if !found {
                                ui.weak("No matching settings. Try a shorter search.");
                            }
                        });
                    return;
                }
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
                        ui.spacing_mut().slider_width =
                            (ui.available_width() * 0.49).clamp(80., 290.);
                        let start = ui.cursor().top();
                        if wide {
                            let name = pages
                                .iter()
                                .find(|(section, _)| *section == page)
                                .map_or("", |(_, name)| *name);
                            ui.label(egui::RichText::new(name).size(22.).strong());
                            ui.add_space(5.);
                        }
                        if page == Page::Appearance {
                            self.dialogs.appearance_tab.bar(ui);
                            ui.add_space(5.);
                        }
                        egui::ScrollArea::vertical()
                            .id_salt((
                                "settings page",
                                page as u8,
                                (page == Page::Appearance)
                                    .then_some(self.dialogs.appearance_tab as u8),
                            ))
                            .auto_shrink([false, false])
                            .max_height(
                                (height
                                    - (ui.cursor().top() - start)
                                    - if wide { 0. } else { 40. })
                                .max(90.),
                            )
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
        if !open {
            self.dialogs.settings_query.clear();
        }
        self.dialogs.settings_page = open.then_some(page);
        if (!open
            || page != Page::Appearance
            || self.dialogs.appearance_tab != AppearanceTab::Header)
            && let Some(draft) = &self.theme_draft
            && self.library.header_name != draft.branding.title.trim()
        {
            self.library.header_name = draft.branding.title.trim().to_owned();
            changed = true;
        }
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
                ui.horizontal_wrapped(|ui| {
                    ui.label("Default search");
                    let mut source = if cfg!(windows) && self.library.default_spotify_search {
                        2
                    } else {
                        usize::from(self.library.default_soundcloud_search)
                    };
                    let old = source;
                    ui.selectable_value(&mut source, 0, "YouTube Music");
                    ui.selectable_value(&mut source, 1, "SoundCloud");
                    #[cfg(windows)]
                    ui.selectable_value(&mut source, 2, "Spotify");
                    if source != old {
                        self.library.default_spotify_search = source == 2;
                        self.library.default_soundcloud_search = source == 1;
                        changed = true;
                    }
                });
                ui.separator();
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
                self.profile_ui(ui);
                ui.separator();
                ui.heading("Updates");
                changed |= ui
                    .checkbox(
                        &mut self.library.check_for_updates,
                        "Check for updates when Rust Player starts",
                    )
                    .changed();
                if crate::paths::appimage().is_some() {
                    ui.weak("Replace the AppImage manually after downloading a new version. Your library stays in the data folder.");
                } else {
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
                }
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
                            if crate::paths::appimage().is_none()
                                && ui.button("Update and restart").clicked()
                            {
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
            Page::Appearance => match self.dialogs.appearance_tab {
                AppearanceTab::Header => {
                    self.begin_theme_edit();
                    ui.strong("Header & icon");
                    ui.weak("Changes are saved automatically. The name only appears in the top-left corner.");
                    let draft = &mut self.theme_draft.as_mut().unwrap().branding;
                    let (text_done, icon_clicked) = draft.ui(ui);
                    if text_done && self.library.header_name != draft.title.trim() {
                        self.library.header_name = draft.title.trim().to_owned();
                        changed = true;
                    }
                    if icon_clicked {
                        self.library.app_icon.clone_from(&draft.icon);
                        self.apply_brand_icon(ctx, true);
                        changed = true;
                    }
                }
                AppearanceTab::Layout => {
                    #[cfg(windows)]
                    {
                        use crate::window_chrome::Corners;
                        let choices = [Corners::Square, Corners::Small, Corners::Round];
                        let mut level = choices
                            .iter()
                            .position(|v| *v == self.library.window_corners)
                            .unwrap_or(2);
                        adjustment(
                            ui,
                            "Window corners",
                            egui::Slider::new(&mut level, 0..=2)
                                .custom_formatter(|value, _| {
                                    match value as usize {
                                        0 => "Square",
                                        1 => "Small",
                                        _ => "Round",
                                    }
                                    .into()
                                })
                                .update_while_editing(false),
                        );
                        if self.library.window_corners != choices[level] {
                            self.library.window_corners = choices[level];
                            changed = true;
                        }
                        if self
                            .window_chrome
                            .as_ref()
                            .is_none_or(|chrome| chrome.corners_unavailable)
                        {
                            ui.weak("Native window rounding requires Windows 11 with desktop composition.");
                        } else {
                            ui.weak("Applies to the outer window. Maximized windows stay square.");
                        }
                        ui.separator();
                    }
                    changed |= self.layout_settings(ui);
                }
                AppearanceTab::Display => {
                    ui.strong("Finish");
                    let mut gloss = !self.library.flat_surfaces;
                    if ui
                        .checkbox(&mut gloss, "Subtle gloss and accent lighting")
                        .changed()
                    {
                        self.library.flat_surfaces = !gloss;
                        changed = true;
                    }
                    if gloss {
                        ui.horizontal(|ui| {
                            changed |= ui
                                .selectable_value(&mut self.library.satin_only, false, "Liquid")
                                .changed();
                            changed |= ui
                                .selectable_value(&mut self.library.satin_only, true, "Satin")
                                .changed();
                        });
                    }
                    if self.display_theme().is_xp() || self.display_theme().high_contrast {
                        ui.weak("This theme uses its own surface style.");
                    }
                    ui.separator();
                    ui.strong("Cover transitions");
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
                        .checkbox(&mut self.library.reduce_motion, "Reduce motion")
                        .changed();
                    if self.library.reduce_motion {
                        changed |= ui
                            .checkbox(
                                &mut self.library.allow_reduced_cover_fades,
                                "Allow cover transitions with reduced motion",
                            )
                            .changed();
                    }
                    let enabled = self.library.cover_fades_enabled();
                    ui.add_enabled_ui(enabled, |ui| {
                        for (label, duration) in [
                            ("Accent fade", &mut self.library.accent_fade_ms),
                            ("Background fade", &mut self.library.background_fade_ms),
                        ] {
                            changed |= ui
                                .add(
                                    egui::Slider::new(
                                        &mut duration.0,
                                        0..=crate::theme::FadeDuration::MAX_MS,
                                    )
                                    .step_by(50.)
                                    .suffix(" ms")
                                    .text(label),
                                )
                                .changed();
                        }
                    });
                    if !enabled {
                        ui.weak("Cover transitions are off. Allow them above or turn off Reduce motion.");
                    } else if self.display_theme().is_xp() || self.display_theme().high_contrast {
                        ui.weak("This theme turns off accent transitions.");
                    } else {
                        ui.weak("0 ms switches instantly. For the background, choose Current song cover in Wallpaper.");
                    }
                    ui.separator();
                    ui.strong("Album covers");
                    changed |= ui
                        .checkbox(
                            &mut self.library.track_artwork,
                            "Show album covers beside track titles",
                        )
                        .changed();
                    changed |= ui
                        .checkbox(
                            &mut self.library.queue_artwork,
                            "Show album covers in the queue",
                        )
                        .changed();
                    changed |= ui
                        .checkbox(
                            &mut self.library.playlist_art.header,
                            "Show playlist cover and duration in header",
                        )
                        .changed();
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Playlist covers");
                        for (size, label) in
                            [(0, "Off"), (24, "Small"), (30, "Medium"), (42, "Large")]
                        {
                            changed |= ui
                                .selectable_value(&mut self.library.playlist_art.size, size, label)
                                .changed();
                        }
                    });
                    ui.separator();
                    ui.strong("Online artwork");
                    let apple_changed=ui.checkbox(&mut self.library.online_artwork,"Find missing covers on Apple Music").on_hover_text("Sends track metadata to Apple Music during playback. Also supplies Discord artwork.").changed();
                    let deezer_changed=ui.checkbox(&mut self.library.deezer_artwork,"Look up album covers via Deezer").on_hover_text("Send artist and album to Deezer before trying Apple Music. Also supplies Discord artwork.").changed();
                    if apple_changed || deezer_changed {
                        self.refresh_artwork(ui.ctx());
                        self.sync_presence();
                        changed = true;
                    }

                    ui.separator();
                    ui.strong("Playback controls");
                    changed |= ui
                        .checkbox(
                            &mut self.library.mini_always_show,
                            "Mini player · Always show controls",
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
                                .selectable_label(
                                    self.library.spectrum_color.is_none(),
                                    "Use accent",
                                )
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
                                (Mode::Mirror, "Mirror"),
                                (Mode::Dots, "Dots"),
                            ] {
                                changed |= ui
                                    .selectable_value(&mut self.library.spectrum_mode, mode, label)
                                    .changed();
                            }
                            changed |= ui
                                .checkbox(&mut self.library.spectrum_limit_30, "Limit to 30 FPS")
                                .on_hover_text(
                                    "Off follows the animation clock. Enable to save power.",
                                )
                                .changed();
                            #[cfg(windows)]
                            ui.weak(format!(
                                "Animation target · {} Hz (fastest display)",
                                self.frame_clock.target()
                            ));
                            if self.library.spectrum_mode != Mode::Oscilloscope {
                                changed |= ui
                                    .checkbox(&mut self.library.spectrum_smooth, "Smooth decay")
                                    .changed();
                            }
                        });
                    }
                    changed |= ui
                            .checkbox(&mut self.library.waveform_seekbar, "Show the waveform in the seekbar")
                            .on_hover_text("Local tracks are scanned in the background. YouTube waveforms build as you listen and are kept for next time.")
                            .changed();
                }
                tab => {
                    self.begin_theme_edit();
                    self.theme_editor(ui, tab);
                }
            },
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
                {
                    ui.strong("YouTube Music");
                    if ui
                        .checkbox(
                            &mut self.library.youtube_audio_only,
                            "Audio only · local files or Jellyfin",
                        )
                        .changed()
                    {
                        changed = true;
                        if self.library.youtube_audio_only && self.dialogs.services.embedded.video()
                        {
                            let id = self.dialogs.services.embedded.row;
                            if let Some(id) = id {
                                self.request_video(id, ui.ctx());
                            }
                        } else {
                            self.cancel_video_request();
                        }
                    }
                    if self.library.youtube_audio_only {
                        ui.weak("Video is off. Start the matching audio track from the beginning. If no unique match exists, playback stops.");
                    } else {
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Prefer");
                            for (value, label) in
                                [(false, "Songs"), (true, "Official music videos")]
                            {
                                changed |= ui
                                    .selectable_value(
                                        &mut self.library.prefer_music_videos,
                                        value,
                                        label,
                                    )
                                    .changed();
                            }
                        });
                        ui.weak("Applies to the next track. Local matches and manually selected videos take priority. Videos may differ from the album version.");
                    }
                    ui.separator();
                }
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
        let mut compact_changed = false;
        ui.horizontal_wrapped(|ui| {
            ui.label("Compact mode");
            for (i, label) in [(0, "Off"), (1, "Auto"), (2, "Always")] {
                compact_changed |= ui
                    .selectable_value(&mut self.library.compact_panels, i, label)
                    .changed();
            }
        });
        ui.weak("Auto collapses the side panels below 940 px. Use Library or Queue in the header to reopen them. Only applies to fixed layouts.");
        if compact_changed {
            self.dialogs.compact_panel = 0;
        }
        ui.separator();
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
        compact_changed || preset_changed || free_changed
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
        ui.strong("Window title (Alt+Tab)");
        changed |= ui
            .add(
                egui::TextEdit::singleline(&mut self.library.window_title_format)
                    .hint_text("Built-in: Song — Artist")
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
        self.dialogs.appearance_tab = AppearanceTab::Themes;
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
            branding: crate::branding::Draft {
                title: self.library.header_name.clone(),
                icon: self.library.app_icon.clone(),
                ..Default::default()
            },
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
