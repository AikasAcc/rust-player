use crate::*;

use crate::settings::AppearanceTab;

fn section(ui: &mut egui::Ui, title: &str, content: impl FnOnce(&mut egui::Ui)) {
    let fill = ui.visuals().window_fill;
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(4, 10))
        .fill(fill)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                egui::RichText::new(title)
                    .family(super::polish::display(ui))
                    .size(16.),
            );
            ui.add_space(2.);
            content(ui);
        });
}

fn presets(ui: &mut egui::Ui, theme: &mut theme::Theme) {
    let gap = ui.spacing().item_spacing.x;
    let width = ui.available_width();
    let font = egui::TextStyle::Button.resolve(ui.style());
    let columns = ((width / (font.size * 13.0)) as usize).clamp(1, 5);
    let tile = ((width - gap * (columns - 1) as f32) / columns as f32).floor();
    for row in theme::Theme::PRESETS.chunks(columns) {
        ui.horizontal(|ui| {
            for &(name, preset) in row {
                let active = *theme == preset;
                let (rect, response) =
                    ui.allocate_exact_size(egui::vec2(tile, font.size + 30.), egui::Sense::click());
                response.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::WidgetType::SelectableLabel,
                        true,
                        active,
                        name,
                    )
                });
                if response.clicked() {
                    *theme = preset;
                }
                let painter = ui.painter_at(rect);
                let color = |[r, g, b]: [u8; 3]| egui::Color32::from_rgb(r, g, b);
                let edge = if active {
                    egui::Stroke::new(2.0_f32, ui.visuals().selection.stroke.color)
                } else if response.hovered() || response.has_focus() {
                    ui.visuals().widgets.hovered.bg_stroke
                } else {
                    ui.visuals().window_stroke
                };
                let t = super::navigation::hover(ui, &response);
                let bg = color(preset.background);
                let accent = color(preset.accent);
                painter.rect(
                    rect,
                    9.,
                    bg.lerp_to_gamma(accent, t * 0.08),
                    edge,
                    egui::StrokeKind::Inside,
                );
                let left = rect.left_center();
                let sleeve =
                    egui::Rect::from_center_size(left + egui::vec2(21., 0.), egui::vec2(26., 24.));
                painter.rect_filled(sleeve, 5., color(preset.surface));
                let spindle = sleeve.center() + egui::vec2(2. + t * 2., 0.);
                painter.circle_filled(spindle, 8., accent);
                painter.circle_filled(spindle, 2.4, bg);
                painter.circle_filled(spindle, 0.8, accent);
                painter.vline(
                    sleeve.left() + 3.,
                    sleeve.y_range().shrink(4.),
                    egui::Stroke::new(1.0_f32, accent.gamma_multiply(0.55)),
                );
                painter.text(
                    left + egui::vec2(41., 0.),
                    egui::Align2::LEFT_CENTER,
                    name,
                    font.clone(),
                    color(preset.text),
                );
                if active {
                    painter.circle_filled(
                        rect.right_center() - egui::vec2(12., 0.),
                        3.,
                        color(preset.accent),
                    );
                }
            }
        });
    }
}

impl Player {
    pub(crate) fn theme_editor(&mut self, ui: &mut egui::Ui, tab: AppearanceTab) {
        let ctx = ui.ctx().clone();
        let Some(mut draft) = self.theme_draft.take() else {
            return;
        };
        let previous = draft.theme;
        let (apply, cancel) = ui
            .horizontal_wrapped(|ui| {
                let accent = ui.visuals().selection.stroke.color;
                let apply = ui
                    .add(
                        egui::Button::new(egui::RichText::new("Apply").color(
                            if accent.intensity() > 0.55 {
                                egui::Color32::BLACK
                            } else {
                                egui::Color32::WHITE
                            },
                        ))
                        .fill(accent)
                        .stroke(egui::Stroke::NONE),
                    )
                    .clicked();
                let cancel = ui.button("Cancel").clicked();

                (apply, cancel)
            })
            .inner;
        if tab == AppearanceTab::Themes {
            section(ui, "Theme presets", |ui| presets(ui, &mut draft.theme));
            section(ui, "Your themes", |ui| draft.saved_theme_settings(ui));
        }
        if let Some((themes, selected)) = draft.take_saved_theme_changes() {
            self.library.named_themes = themes;
            self.library.selected_theme = selected;
            self.save();
        }
        if tab == AppearanceTab::Style {
            section(ui, "Palette", |ui| {
                egui::Grid::new("theme colors")
                    .spacing([20.0, 8.0])
                    .show(ui, |ui| {
                        for (label, color) in [
                            ("Background", &mut draft.theme.background),
                            ("Panels and buttons", &mut draft.theme.surface),
                            ("Text", &mut draft.theme.text),
                            ("Accent", &mut draft.theme.accent),
                        ] {
                            ui.label(label);
                            ui.color_edit_button_srgb(color);
                            ui.end_row();
                        }
                    });
            });
            section(ui, "Spacing & contrast", |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Density");
                    for density in theme::Density::ALL {
                        ui.selectable_value(&mut draft.theme.density, density, density.label());
                    }
                });
                crate::settings::adjustment(
                    ui,
                    "Control corners",
                    egui::Slider::new(&mut draft.theme.corner_radius, 0..=20),
                );
                crate::settings::adjustment(
                    ui,
                    "Panel contrast",
                    egui::Slider::new(&mut draft.theme.surface_strength_percent, 45..=90)
                        .suffix("%"),
                );
                crate::settings::adjustment(
                    ui,
                    "Highlight strength",
                    egui::Slider::new(&mut draft.theme.accent_strength_percent, 15..=75)
                        .suffix("%"),
                );
                ui.checkbox(&mut draft.theme.high_contrast, "Increase border contrast")
                    .on_hover_text("Makes panel and button boundaries more visible.");
            });
            section(ui, "Typography", |ui| {
                crate::settings::adjustment(
                    ui,
                    "Text size",
                    egui::Slider::new(&mut draft.theme.font_scale_percent, 85..=135).suffix("%"),
                );
                let font = draft
                    .font
                    .as_ref()
                    .and_then(|path| path.file_name())
                    .map(|name| name.to_string_lossy())
                    .unwrap_or_else(|| "Default font".into());
                ui.label(format!("Font: {font}"));
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Choose font…").clicked()
                        && let Some(path) = rfd::FileDialog::new()
                            .add_filter("Fonts", &["ttf", "otf"])
                            .pick_file()
                    {
                        match fonts::load(Some(&path)) {
                            Ok(fonts) => {
                                ctx.set_fonts(fonts);
                                draft.font = Some(path);
                                draft.font_error.clear();
                            }
                            Err(error) => {
                                draft.font_error = format!("Could not load font: {error}")
                            }
                        }
                    }
                    if ui.button("Use default font").clicked() {
                        ctx.set_fonts(fonts::defaults());
                        draft.font = None;
                        draft.font_error.clear();
                    }
                });
                if !draft.font_error.is_empty() {
                    ui.label(&draft.font_error);
                }
            });
        } else if tab == AppearanceTab::Wallpaper {
            section(ui, "Playlist background", |ui| {
                if ui.link("Adjust cover transitions in Player").clicked() {
                    self.dialogs.appearance_tab = AppearanceTab::Display;
                }
                draft
                    .background
                    .settings(ui, &mut draft.copy_background, self.background.status());
            });
        }
        if apply {
            if draft.copy_background
                && draft.background.uses_file()
                && let Some(path) = &draft.background.path
            {
                match background::copy_to_profile(path, &self.library_path) {
                    Ok(copied) => {
                        for profile in &mut draft.themes {
                            if profile.background.path.as_ref() == Some(path) {
                                profile.background.path = Some(copied.clone());
                            }
                        }
                        draft.background.path = Some(copied);
                    }
                    Err(error) => {
                        draft.theme_error = format!("Could not copy the background: {error}");
                        self.theme_draft = Some(draft);
                        return;
                    }
                }
            }
            let selected_theme = draft
                .selected
                .and_then(|index| draft.themes.get(index))
                .map(|theme| theme.name.clone());
            self.library.theme = draft.theme;
            self.library.font = draft.font.clone();
            self.library.background = draft.background.clone();
            self.library.named_themes = std::mem::take(&mut draft.themes);
            self.library.selected_theme = selected_theme;
            self.save();
        }
        if apply {
            apply_ui_chrome(&ctx, self.library.theme);
            ctx.request_repaint();
        } else if cancel {
            self.restore_applied_theme(&ctx, &draft);
        } else {
            if draft.theme != previous {
                apply_ui_chrome(&ctx, draft.theme);
                ctx.request_repaint();
            }
            self.theme_draft = Some(draft);
        }
    }

    pub(crate) fn restore_applied_theme(&self, ctx: &egui::Context, draft: &ThemeDraft) {
        if draft.font != self.library.font {
            ctx.set_fonts(
                fonts::load(self.library.font.as_deref()).unwrap_or_else(|_| fonts::defaults()),
            );
        }
        apply_ui_chrome(ctx, self.library.theme);
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn previews_fit_compact_and_wide_settings() {
        let ctx = egui::Context::default();
        for width in [260., 500., 920.] {
            for (_, mut theme) in theme::Theme::PRESETS {
                let initial = theme;
                apply_ui_chrome(&ctx, theme);
                let _ = ctx.run_ui(egui::RawInput::default(), |root| {
                    egui::CentralPanel::default().show_inside(root, |ui| {
                        let area = egui::Rect::from_min_size(
                            ui.available_rect_before_wrap().min,
                            egui::vec2(width, 800.),
                        );
                        let mut editor = ui.new_child(egui::UiBuilder::new().max_rect(area));
                        presets(&mut editor, &mut theme);
                        assert!(
                            editor.min_rect().right() <= area.right() + 1.,
                            "requested {area:?}, used {:?}",
                            editor.min_rect()
                        );
                    });
                });
                assert!(theme == initial);
            }
        }
    }
}
