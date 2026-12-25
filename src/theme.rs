use eframe::egui::{self, Color32, Visuals};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Serialize, Deserialize)]
pub struct NamedTheme {
    pub name: String,
    pub theme: Theme,
    pub font: Option<PathBuf>,
    #[serde(default)]
    pub background: crate::background::Settings,
}

#[derive(Serialize, Deserialize)]
struct PaletteFile {
    format: String,
    version: u8,
    name: String,
    theme: Theme,
}
impl PaletteFile {
    fn parse(bytes: &[u8]) -> Result<Self, String> {
        let file: Self = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        if file.format != "rust-player-theme"
            || file.version != 1
            || file.name.trim().is_empty()
            || file.name.chars().count() > 48
            || file.name.chars().any(char::is_control)
        {
            return Err("Choose a Rust Player theme in version 1 format.".into());
        }
        let t = file.theme;
        if t.corner_radius > 20
            || !(85..=135).contains(&t.font_scale_percent)
            || !(45..=90).contains(&t.surface_strength_percent)
            || !(15..=75).contains(&t.accent_strength_percent)
        {
            return Err("Theme values are outside the editor's range.".into());
        }
        Ok(file)
    }
}
const GALLERY: [&[u8]; 3] = [
    include_bytes!("../theme-gallery/themes/ocean.rust-player-theme.json"),
    include_bytes!("../theme-gallery/themes/windows-xp.rust-player-theme.json"),
    include_bytes!("../theme-gallery/themes/studio.rust-player-theme.json"),
];

#[test]
fn gallery_palettes_are_portable() {
    for bytes in GALLERY {
        let mut p = PaletteFile::parse(bytes).unwrap();
        p.version = 2;
        assert!(PaletteFile::parse(&serde_json::to_vec(&p).unwrap()).is_err());
    }
}

impl crate::ThemeDraft {
    /// Hand saved-theme edits to the library once. This keeps them alive even
    /// when Settings is closed without pressing Apply.
    pub(super) fn take_saved_theme_changes(&mut self) -> Option<(Vec<NamedTheme>, Option<String>)> {
        if !self.saved_themes_changed {
            return None;
        }
        self.saved_themes_changed = false;
        let selected = self
            .selected
            .and_then(|index| self.themes.get(index))
            .map(|theme| theme.name.clone());
        Some((self.themes.clone(), selected))
    }

    pub(super) fn saved_theme_settings(&mut self, ui: &mut eframe::egui::Ui) {
        use eframe::egui::{Button, ComboBox, TextEdit};
        let valid = self.selected.filter(|&index| index < self.themes.len());
        if valid != self.selected {
            self.saved_themes_changed = true;
        }
        self.selected = valid;
        let title = self.selected.map_or("Choose a saved theme", |index| {
            self.themes[index].name.as_str()
        });
        ComboBox::from_label("Saved themes")
            .selected_text(title)
            .show_ui(ui, |ui| {
                for (index, theme) in self.themes.iter().enumerate() {
                    if ui
                        .selectable_value(&mut self.selected, Some(index), &theme.name)
                        .clicked()
                    {
                        self.name.clone_from(&theme.name);
                        self.saved_themes_changed = true;
                        self.theme_error.clear();
                    }
                }
            });
        ui.add(
            TextEdit::singleline(&mut self.name)
                .hint_text("Theme name")
                .char_limit(48),
        );
        let name = self.name.trim().to_owned();
        let taken = self
            .themes
            .iter()
            .position(|theme| theme.name.to_lowercase() == name.to_lowercase());
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    !name.is_empty() && taken.is_none(),
                    Button::new("Save as new"),
                )
                .on_hover_text("Saved themes are kept even if you close Settings without Apply.")
                .clicked()
            {
                let theme = NamedTheme {
                    name: name.clone(),
                    theme: self.theme,
                    font: self.font.clone(),
                    background: self.background.clone(),
                };
                self.selected = Some(self.themes.len());
                self.themes.push(theme);
                self.saved_themes_changed = true;
                self.theme_error.clear();
            }
            if let Some(index) = self.selected {
                if ui.button("Load").clicked() {
                    let theme = &self.themes[index];
                    self.theme = theme.theme;
                    self.background = theme.background.clone();
                    match crate::fonts::load(theme.font.as_deref()) {
                        Ok(fonts) => {
                            ui.ctx().set_fonts(fonts);
                            self.font_error.clear();
                        }
                        Err(error) => {
                            ui.ctx().set_fonts(crate::fonts::defaults());
                            self.font_error = format!("Could not load font: {error}");
                        }
                    }
                    self.font = theme.font.clone();
                    self.copy_background = false;
                }
                if ui
                    .button("Update")
                    .on_hover_text(
                        "Save the current colors, font and background to the selected theme.",
                    )
                    .clicked()
                {
                    let saved = &mut self.themes[index];
                    saved.theme = self.theme;
                    saved.font.clone_from(&self.font);
                    saved.background.clone_from(&self.background);
                    self.saved_themes_changed = true;
                }
                if ui
                    .add_enabled(
                        !name.is_empty()
                            && (taken.is_none() || taken == Some(index))
                            && name != self.themes[index].name,
                        Button::new("Rename"),
                    )
                    .clicked()
                {
                    self.themes[index].name = name.clone();
                    self.saved_themes_changed = true;
                }
                if ui.button("Duplicate").clicked() {
                    let mut duplicate = self.themes[index].clone();
                    let base: String = duplicate.name.chars().take(34).collect();
                    duplicate.name = (1..)
                        .map(|number| format!("{base} copy {number}"))
                        .find(|name| {
                            self.themes
                                .iter()
                                .all(|theme| theme.name.to_lowercase() != name.to_lowercase())
                        })
                        .expect("an unused theme name");
                    self.name.clone_from(&duplicate.name);
                    self.selected = Some(self.themes.len());
                    self.themes.push(duplicate);
                    self.saved_themes_changed = true;
                }
                if ui
                    .button("Delete")
                    .on_hover_text("Remove this saved theme immediately.")
                    .clicked()
                {
                    self.themes.remove(index);
                    self.selected = None;
                    self.name.clear();
                    self.saved_themes_changed = true;
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.menu_button("Community gallery", |ui| {
                ui.set_min_width(210.);
                ui.weak("Featured palettes");
                for bytes in GALLERY {
                    if let Ok(p) = PaletteFile::parse(bytes) {
                        let [r, g, b] = p.theme.accent;
                        ui.horizontal(|ui| {
                            let (area, _) = ui
                                .allocate_exact_size(egui::Vec2::splat(18.), egui::Sense::hover());
                            ui.painter().circle_filled(
                                area.center(),
                                6.,
                                Color32::from_rgb(r, g, b),
                            );
                            if ui
                                .selectable_label(self.theme == p.theme, &p.name)
                                .clicked()
                            {
                                self.theme = p.theme;
                                self.name = p.name;
                                self.selected = None;
                                self.theme_error.clear();
                                ui.close();
                            }
                        });
                    }
                }
                ui.separator();
                ui.hyperlink_to(
                    "Browse & submit online",
                    "https://aikasacc.github.io/rust-player/",
                );
            });
            if ui.button("Import palette…").clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .add_filter("Rust Player theme", &["json"])
                    .pick_file()
            {
                let read = || -> Result<PaletteFile, String> {
                    use std::io::Read;
                    let mut data = Vec::new();
                    std::fs::File::open(path)
                        .and_then(|f| f.take(65537).read_to_end(&mut data))
                        .map_err(|e| e.to_string())?;
                    if data.len() > 65536 {
                        return Err("Theme exceeds 64 KiB.".into());
                    }
                    PaletteFile::parse(&data)
                };
                match read() {
                    Ok(file) => {
                        self.theme = file.theme;
                        self.selected = None;
                        self.name = file.name;
                        self.theme_error.clear();
                    }
                    Err(e) => self.theme_error = e,
                }
            }
            if ui
                .button("Export palette…")
                .on_hover_text(
                    "Exports colors and layout only. Fonts, images and file paths stay private.",
                )
                .clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .set_file_name("palette.rust-player-theme.json")
                    .save_file()
            {
                let palette = PaletteFile {
                    format: "rust-player-theme".into(),
                    version: 1,
                    name: if self.name.trim().is_empty() {
                        "My palette".into()
                    } else {
                        self.name.trim().to_owned()
                    },
                    theme: self.theme,
                };
                self.theme_error = serde_json::to_vec_pretty(&palette)
                    .map_err(|e| e.to_string())
                    .and_then(|bytes| std::fs::write(path, bytes).map_err(|e| e.to_string()))
                    .err()
                    .unwrap_or_default();
            }
        });
        if !self.theme_error.is_empty() {
            ui.weak(&self.theme_error);
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Density {
    Compact,
    #[default]
    Comfortable,
    Relaxed,
}

impl Density {
    pub const ALL: [Self; 3] = [Self::Compact, Self::Comfortable, Self::Relaxed];

    pub fn label(self) -> &'static str {
        match self {
            Self::Compact => "Compact",
            Self::Comfortable => "Comfortable",
            Self::Relaxed => "Relaxed",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Theme {
    pub background: [u8; 3],
    pub surface: [u8; 3],
    pub text: [u8; 3],
    pub accent: [u8; 3],
    pub density: Density,
    pub corner_radius: u8,
    pub font_scale_percent: u8,
    pub surface_strength_percent: u8,
    pub accent_strength_percent: u8,
    pub high_contrast: bool,
}

impl Theme {
    pub const LIBRARY_DESK: Self = Self {
        background: [23, 24, 22],
        surface: [30, 32, 27],
        text: [243, 244, 233],
        accent: [195, 221, 154],
        corner_radius: 7,
        accent_strength_percent: 15,
        ..Self::DEFAULT_STYLE
    };

    pub const STUDIO: Self = Self {
        background: [14, 18, 27],
        surface: [25, 31, 45],
        text: [236, 240, 247],
        accent: [92, 161, 255],
        ..Self::DEFAULT_STYLE
    };

    const XP: Self = Self {
        background: [255, 255, 255],
        surface: [228, 238, 253],
        text: [21, 48, 89],
        accent: [16, 85, 180],
        corner_radius: 8,
        accent_strength_percent: 21,
        ..Self::DEFAULT_STYLE
    };

    const OLD_XP: Self = Self {
        background: [210, 232, 255],
        surface: [126, 184, 237],
        text: [0, 42, 104],
        accent: [56, 151, 56],
        density: Density::Compact,
        corner_radius: 6,
        high_contrast: true,
        ..Self::DEFAULT_STYLE
    };

    pub fn upgrade_xp(&mut self) {
        if *self == Self::OLD_XP {
            *self = Self::XP;
        }
    }

    // Keep the decorative chrome when changing density, type size or accent.
    pub fn is_xp(self) -> bool {
        self.background == Self::XP.background && self.surface == Self::XP.surface
    }

    pub const PRESETS: [(&'static str, Self); 13] = [
        ("Library Desk", Self::LIBRARY_DESK),
        ("Studio", Self::STUDIO),
        (
            "Glacier",
            Self {
                background: [13, 17, 23],
                surface: [23, 29, 37],
                text: [238, 244, 249],
                accent: [120, 218, 206],
                corner_radius: 12,
                accent_strength_percent: 19,
                ..Self::DEFAULT_STYLE
            },
        ),
        (
            "Carbon",
            Self {
                background: [17, 17, 19],
                surface: [28, 28, 32],
                text: [244, 243, 247],
                accent: [191, 177, 255],
                corner_radius: 12,
                accent_strength_percent: 21,
                ..Self::DEFAULT_STYLE
            },
        ),
        (
            "Midnight",
            Self {
                background: [16, 19, 33],
                surface: [26, 30, 50],
                text: [232, 230, 250],
                accent: [157, 132, 248],
                ..Self::DEFAULT_STYLE
            },
        ),
        (
            "Graphite",
            Self {
                background: [25, 25, 28],
                surface: [38, 38, 42],
                text: [235, 233, 229],
                accent: [232, 165, 87],
                ..Self::DEFAULT_STYLE
            },
        ),
        (
            "Forest",
            Self {
                background: [19, 30, 26],
                surface: [30, 46, 38],
                text: [227, 241, 230],
                accent: [111, 192, 157],
                ..Self::DEFAULT_STYLE
            },
        ),
        (
            "Daylight",
            Self {
                background: [245, 247, 251],
                surface: [228, 234, 244],
                text: [29, 39, 56],
                accent: [47, 90, 168],
                ..Self::DEFAULT_STYLE
            },
        ),
        (
            "Ocean",
            Self {
                background: [10, 24, 35],
                surface: [19, 43, 58],
                text: [229, 244, 249],
                accent: [48, 190, 204],
                ..Self::DEFAULT_STYLE
            },
        ),
        (
            "Rosewood",
            Self {
                background: [35, 19, 29],
                surface: [55, 30, 44],
                text: [250, 236, 241],
                accent: [239, 112, 156],
                ..Self::DEFAULT_STYLE
            },
        ),
        (
            "Mono",
            Self {
                background: [20, 21, 23],
                surface: [33, 35, 38],
                text: [243, 243, 243],
                accent: [224, 224, 224],
                density: Density::Compact,
                corner_radius: 3,
                high_contrast: true,
                ..Self::DEFAULT_STYLE
            },
        ),
        ("Windows XP", Self::XP),
        (
            "Graphite",
            Self {
                background: [16, 16, 17],
                surface: [28, 28, 30],
                text: [243, 241, 237],
                accent: [255, 162, 94],
                corner_radius: 6,
                accent_strength_percent: 15,
                ..Self::DEFAULT_STYLE
            },
        ),
    ];

    const DEFAULT_STYLE: Self = Self {
        background: [0; 3],
        surface: [0; 3],
        text: [0; 3],
        accent: [0; 3],
        density: Density::Comfortable,
        corner_radius: 10,
        font_scale_percent: 100,
        surface_strength_percent: 72,
        accent_strength_percent: 32,
        high_contrast: false,
    };

    pub fn visuals(self) -> Visuals {
        let [r, g, b] = self.background.map(u32::from);
        let dark = 2126 * r + 7152 * g + 722 * b < 128 * 10_000;
        let mut visuals = if dark {
            Visuals::dark()
        } else {
            Visuals::light()
        };
        let background = color(self.background);
        let surface = color(self.surface);
        let text = color(self.text);
        let accent = color(self.accent);

        visuals.panel_fill = background;
        visuals.window_fill = surface;
        let surface_strength = f32::from(self.surface_strength_percent.clamp(45, 90)) / 100.0;
        let accent_strength = f32::from(self.accent_strength_percent.clamp(15, 75)) / 100.0;
        visuals.faint_bg_color = color(blend(self.background, self.surface, surface_strength));
        let extreme = if dark { [0; 3] } else { [255; 3] };
        visuals.extreme_bg_color = color(blend(self.background, extreme, 0.24));
        visuals.code_bg_color = surface;
        visuals.text_edit_bg_color = Some(color(blend(self.background, self.surface, 0.42)));
        visuals.override_text_color = Some(text);
        visuals.weak_text_color = Some(color(blend(self.text, self.background, 0.35)));
        visuals.hyperlink_color = accent;
        visuals.selection.bg_fill = color(blend(self.background, self.accent, accent_strength));
        visuals.selection.stroke.color = accent;
        let corner_radius = self.corner_radius.min(24);
        visuals.window_corner_radius = eframe::egui::CornerRadius::same(corner_radius);
        visuals.menu_corner_radius =
            eframe::egui::CornerRadius::same(corner_radius.saturating_sub(2));
        visuals.window_stroke.color = color(blend(
            self.surface,
            self.text,
            if self.high_contrast { 0.26 } else { 0.13 },
        ));
        visuals.window_stroke.width = 1.0;
        // Use the theme palette for dividers and icon states too.
        visuals.widgets.noninteractive.bg_stroke.color = color(blend(
            self.background,
            self.text,
            if self.high_contrast { 0.32 } else { 0.15 },
        ));
        visuals.widgets.inactive.fg_stroke.color = color(blend(
            self.text,
            self.surface,
            if self.high_contrast { 0. } else { 0.14 },
        ));
        visuals.widgets.hovered.fg_stroke.color = text;
        visuals.widgets.active.fg_stroke.color = text;
        visuals.widgets.active.bg_stroke.color = accent;
        visuals.widgets.noninteractive.bg_fill = background;
        visuals.widgets.noninteractive.fg_stroke.color = text;
        visuals.widgets.noninteractive.corner_radius =
            eframe::egui::CornerRadius::same(corner_radius.saturating_sub(3));
        visuals.widgets.inactive.bg_fill =
            color(blend(self.surface, self.background, 1.0 - surface_strength));
        visuals.widgets.inactive.weak_bg_fill = visuals.widgets.inactive.bg_fill;
        visuals.widgets.inactive.corner_radius =
            eframe::egui::CornerRadius::same(corner_radius.saturating_sub(3));
        visuals.widgets.inactive.bg_stroke.color = color(blend(
            self.surface,
            self.text,
            if self.high_contrast { 0.20 } else { 0.10 },
        ));
        visuals.widgets.hovered.bg_fill =
            color(blend(self.surface, self.accent, accent_strength * 0.55));
        visuals.widgets.hovered.weak_bg_fill = visuals.widgets.hovered.bg_fill;
        visuals.widgets.hovered.corner_radius =
            eframe::egui::CornerRadius::same(corner_radius.saturating_sub(3));
        visuals.widgets.hovered.bg_stroke.color = color(blend(
            self.surface,
            self.accent,
            if self.high_contrast { 0.72 } else { 0.50 },
        ));
        visuals.widgets.active.bg_fill = visuals.selection.bg_fill;
        visuals.widgets.active.weak_bg_fill = visuals.widgets.active.bg_fill;
        visuals.widgets.active.corner_radius =
            eframe::egui::CornerRadius::same(corner_radius.saturating_sub(3));
        visuals.widgets.open = visuals.widgets.hovered;
        visuals.widgets.open.fg_stroke.color = text;
        visuals.widgets.active.bg_stroke.color = accent;
        if self.is_xp() {
            visuals.window_stroke.color = color([151, 180, 218]);
            visuals.widgets.open.weak_bg_fill = color([197, 220, 251]);
            visuals.widgets.open.bg_fill = color([197, 220, 251]);
            visuals.widgets.open.fg_stroke.color = text;
            visuals.widgets.noninteractive.bg_stroke.color = color([200, 217, 240]);
            visuals.weak_text_color = Some(color(blend(self.text, self.surface, 0.26)));
            visuals.text_edit_bg_color = Some(Color32::WHITE);
            visuals.widgets.inactive.bg_fill = Color32::WHITE;
            visuals.widgets.inactive.weak_bg_fill = color([246, 250, 255]);
            visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0_f32, color([140, 169, 207]));
            visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0_f32, color([222, 147, 32]));
            visuals.widgets.hovered.weak_bg_fill = color([255, 241, 202]);
            visuals.widgets.hovered.bg_fill = color([255, 246, 222]);
            visuals.widgets.active.bg_stroke = egui::Stroke::new(1.0_f32, accent);
            visuals.widgets.inactive.fg_stroke.color = text;
            visuals.widgets.hovered.fg_stroke.color = text;
            visuals.widgets.active.fg_stroke.color = text;
        }
        visuals
    }

    pub fn album_colors(self) -> (Color32, Color32) {
        (
            color(blend(self.surface, self.accent, 0.045)),
            color(blend(self.text, self.accent, 0.18)),
        )
    }
}

/// Bounded sampling of already decoded pixels. No resizing, allocation or I/O.
pub(crate) fn sample_accent(image: &image::RgbaImage) -> Option<[u8; 3]> {
    let (w, h) = image.dimensions();
    let mut total = [0u32; 3];
    let mut weight = 0;
    for y in (0..h).step_by(h.div_ceil(24).max(1) as usize) {
        for x in (0..w).step_by(w.div_ceil(24).max(1) as usize) {
            let [r, g, b, a] = image.get_pixel(x, y).0;
            let chroma = r.max(g).max(b) - r.min(g).min(b);
            if a < 160 || chroma < 32 {
                continue;
            }
            for (sum, c) in total.iter_mut().zip([r, g, b]) {
                *sum += u32::from(c) * u32::from(chroma);
            }
            weight += u32::from(chroma);
        }
    }
    (weight > 0).then(|| total.map(|sum| (sum / weight) as u8))
}

fn contrast(a: [u8; 3], b: [u8; 3]) -> f32 {
    let l = |v: [u8; 3]| {
        let [r, g, b] = v.map(|c| {
            let v = f32::from(c) / 255.;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
    };
    let (a, b) = (l(a), l(b));
    a.max(b) / a.min(b)
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FadeDuration(pub u16);

impl Default for FadeDuration {
    fn default() -> Self {
        Self(850)
    }
}

impl FadeDuration {
    pub const MAX_MS: u16 = 5000;

    pub fn progress(self, seconds: f64) -> f32 {
        if self.0 == 0 {
            return 1.;
        }
        let t = (seconds * 1000. / f64::from(self.0.min(Self::MAX_MS))).clamp(0., 1.) as f32;
        t * t * (3. - 2. * t)
    }
}

#[derive(Clone, Copy)]
struct AccentFade {
    from: [u8; 3],
    to: [u8; 3],
    start: f64,
    missing: Option<f64>,
    duration: FadeDuration,
}
impl AccentFade {
    fn sample(&mut self, mut target: [u8; 3], missing: bool, now: f64) -> ([u8; 3], bool) {
        let hold = missing && now - *self.missing.get_or_insert(now) < 0.35;
        if !missing {
            self.missing = None;
        }
        if hold {
            target = self.to;
        }
        let progress = self.duration.progress(now - self.start);
        let shown = blend(self.from, self.to, progress);
        if target != self.to {
            self.from = shown;
            self.to = target;
            self.start = now;
        }
        (shown, shown != target)
    }
}

impl crate::Player {
    pub(crate) fn update_accent(&mut self, ctx: &egui::Context) {
        let mut theme = self.display_theme();
        self.playlist_art.theme_accent = theme.accent;
        let sample = if self.library.playlist_art.accent {
            let i = self.library.selected;
            self.playlist_art.accent(
                ctx,
                &self.library.playlists[i],
                self.views.get(&i),
                self.library.favorites == Some(i),
            )
        } else if self.library.artwork_accent && self.dialogs.services.embedded.row.is_some() {
            self.video_accent()
        } else if self.library.artwork_accent {
            self.playing
                .as_ref()
                .and_then(crate::Playing::cover)
                .and_then(|c| c.accent)
        } else {
            None
        };
        if let Some(sample) = sample
            && let Some(accent) = [
                sample,
                blend(sample, theme.text, 0.33),
                blend(sample, theme.text, 0.6),
            ]
            .into_iter()
            .find(|&c| contrast(c, theme.background) >= 3. && contrast(c, theme.surface) >= 3.)
        {
            theme.accent = accent;
        }
        if (self.library.artwork_accent || self.library.playlist_art.accent)
            && self.library.cover_fades_enabled()
            && self.library.accent_fade_ms.0 > 0
            && !theme.high_contrast
            && !theme.is_xp()
        {
            let now = ctx.input(|i| i.time);
            let (mixed, active, wake) = ctx.data_mut(|d| {
                let fade =
                    d.get_temp_mut_or_insert_with(egui::Id::new("cover palette"), || AccentFade {
                        from: theme.accent,
                        to: theme.accent,
                        start: now,
                        missing: None,
                        duration: self.library.accent_fade_ms,
                    });
                fade.duration = self.library.accent_fade_ms;
                let (mixed, active) = fade.sample(theme.accent, sample.is_none(), now);
                let wake = fade
                    .missing
                    .filter(|_| fade.to != theme.accent)
                    .map(|since| since + 0.35 - now)
                    .filter(|delay| *delay > 0.);
                (mixed, active, wake)
            });
            theme.accent = mixed;
            if active {
                ctx.request_repaint();
            } else if let Some(delay) = wake {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(delay));
            }
        } else {
            ctx.data_mut(|d| d.remove::<AccentFade>(egui::Id::new("cover palette")));
        }
        if !self.library.playlist_art.accent {
            self.playlist_art.theme_accent = theme.accent;
        }
        if ctx.global_style().visuals.selection.stroke.color != color(theme.accent) {
            ctx.set_visuals(theme.visuals());
        }
    }
    pub(crate) fn display_theme(&self) -> Theme {
        self.theme_draft
            .as_ref()
            .map_or(self.library.theme, |draft| draft.theme)
    }
}

/// Each pair of vertices forms a horizontal colour stop across the panel.
pub fn gradient(painter: &egui::Painter, rect: egui::Rect, stops: &[(f32, [u8; 3])]) {
    let mut mesh = egui::Mesh::default();
    for &(fraction, rgb) in stops {
        let y = rect.top() + rect.height() * fraction;
        let next = mesh.vertices.len() as u32;
        mesh.colored_vertex(egui::pos2(rect.left(), y), color(rgb));
        mesh.colored_vertex(egui::pos2(rect.right(), y), color(rgb));
        if next >= 2 {
            mesh.add_triangle(next - 2, next - 1, next);
            mesh.add_triangle(next, next - 1, next + 1);
        }
    }
    painter.add(mesh);
}

impl Default for Theme {
    fn default() -> Self {
        Self::LIBRARY_DESK
    }
}

fn color([r, g, b]: [u8; 3]) -> Color32 {
    Color32::from_rgb(r, g, b)
}

fn blend(base: [u8; 3], other: [u8; 3], amount: f32) -> [u8; 3] {
    std::array::from_fn(|channel| {
        let from = f32::from(base[channel]);
        (from + (f32::from(other[channel]) - from) * amount).round() as u8
    })
}

#[cfg(test)]
mod tests {
    use super::{NamedTheme, Theme};
    use crate::{ThemeDraft, background};

    #[test]
    fn missing_cover_holds_without_continuous_repaints() {
        let mut fade = super::AccentFade {
            from: [50; 3],
            to: [50; 3],
            start: 0.,
            missing: None,
            duration: Default::default(),
        };
        assert_eq!(fade.sample([100; 3], true, 1.), ([50; 3], false));
        assert_eq!(fade.sample([100; 3], true, 1.36), ([50; 3], true));
        assert_eq!(fade.sample([100; 3], true, 2.3), ([100; 3], false));
    }
    #[test]
    fn custom_accent_duration_controls_the_visible_color() {
        let mut fade = super::AccentFade {
            from: [0; 3],
            to: [200; 3],
            start: 0.,
            missing: None,
            duration: super::FadeDuration(3000),
        };
        assert_eq!(fade.sample([200; 3], false, 1.5), ([100; 3], true));
        assert_eq!(fade.sample([200; 3], false, 3.), ([200; 3], false));
        assert_eq!(super::FadeDuration(0).progress(0.), 1.);
        assert_eq!(super::FadeDuration(u16::MAX).progress(5.), 1.);
    }

    #[test]
    fn retargeting_starts_at_the_visible_color() {
        let mut fade = super::AccentFade {
            from: [0; 3],
            to: [200; 3],
            start: 0.,
            missing: None,
            duration: Default::default(),
        };
        assert_eq!(fade.sample([255; 3], true, 0.425).0, [100; 3]);
        assert_eq!(fade.sample([0; 3], false, 0.425).0, [100; 3]);
        assert_eq!(fade.sample([0; 3], false, 1.3), ([0; 3], false));
    }
    #[test]
    fn only_the_original_xp_preset_is_upgraded() {
        let mut original = Theme::OLD_XP;
        original.upgrade_xp();
        assert!(original == Theme::XP);
        let mut custom = Theme {
            font_scale_percent: 112,
            ..Theme::OLD_XP
        };
        custom.upgrade_xp();
        assert_eq!(custom.font_scale_percent, 112);
        assert!(custom.surface == Theme::OLD_XP.surface);
        for (name, preset) in Theme::PRESETS {
            assert_eq!(preset.is_xp(), name == "Windows XP");
        }
    }

    fn draft() -> ThemeDraft {
        ThemeDraft {
            branding: Default::default(),
            theme: Theme::default(),
            font: None,
            font_error: String::new(),
            background: background::Settings::default(),
            themes: Vec::new(),
            saved_themes_changed: false,
            selected: None,
            name: String::new(),
            theme_error: String::new(),
            copy_background: false,
        }
    }

    #[test]
    fn saved_theme_changes_reach_the_library_once() {
        let mut draft = draft();
        assert!(draft.take_saved_theme_changes().is_none());

        let theme = draft.theme;
        let background = draft.background.clone();
        draft.themes.push(NamedTheme {
            name: "Night show".into(),
            theme,
            font: None,
            background,
        });
        draft.selected = Some(0);
        draft.name = "Night show".into();
        draft.saved_themes_changed = true;

        let (themes, selected) = draft
            .take_saved_theme_changes()
            .expect("saved theme changes");
        assert_eq!(themes.len(), 1);
        assert_eq!(themes[0].name, "Night show");
        assert_eq!(selected.as_deref(), Some("Night show"));
        assert!(draft.take_saved_theme_changes().is_none());

        draft.themes.clear();
        draft.selected = None;
        draft.saved_themes_changed = true;
        let (themes, selected) = draft
            .take_saved_theme_changes()
            .expect("deleted theme changes");
        assert!(themes.is_empty());
        assert_eq!(selected, None);
    }
}
