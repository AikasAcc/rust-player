use eframe::egui::{self, Align2, Color32, Pos2, Rect, Stroke, vec2};

pub(crate) fn hover(ui: &egui::Ui, response: &egui::Response) -> f32 {
    let on = response.hovered() || response.has_focus();
    if ui.style().animation_time == 0. {
        return if on { 1. } else { 0. };
    }
    ui.ctx()
        .animate_bool_with_time(response.id.with("highlight"), on, ui.style().animation_time)
}

fn symbol(p: &egui::Painter, c: Pos2, label: &str, color: Color32) {
    let pen = Stroke::new(1.45_f32, color);
    let at = |x, y| c + vec2(x, y);
    let line = |x, y, u, v| {
        p.line_segment([at(x, y), at(u, v)], pen);
    };
    let circle = |x, y, r| {
        p.circle_stroke(at(x, y), r, pen);
    };
    let dot = |x, y| {
        p.circle_filled(at(x, y), 1.4, color);
    };
    let frame = |w, h| {
        p.rect_stroke(
            Rect::from_center_size(c, vec2(w, h)),
            2.,
            pen,
            egui::StrokeKind::Middle,
        );
    };
    match label {
        "Home" => {
            line(-7., -1., 0., -7.);
            line(0., -7., 7., -1.);
            line(-5., -2., -5., 6.);
            line(5., -2., 5., 6.);
            line(-5., 6., 5., 6.);
            line(0., 2., 0., 6.);
        }
        "Delete" | "Remove" => {
            line(-6., -4., 6., -4.);
            line(-2., -7., 2., -7.);
            line(-4., -2., -3., 6.);
            line(4., -2., 3., 6.);
            line(-3., 6., 3., 6.);
        }
        "Duplicate" => {
            frame(10., 10.);
            line(-7., 2., -7., -7.);
            line(-7., -7., 2., -7.);
        }
        "Rename" => {
            line(-6., 4., 4., -6.);
            line(-4., 6., 6., -4.);
            line(4., -6., 6., -4.);
            line(-6., 4., -6., 6.);
            line(-6., 6., -4., 6.);
        }
        "Export" => {
            line(0., -7., 0., 3.);
            line(-4., -1., 0., 3.);
            line(4., -1., 0., 3.);
            line(-6., 6., 6., 6.);
        }
        "Queue" => {
            for y in [-5., 0., 5.] {
                line(-7., y, 0., y);
            }
            line(2., 0., 8., 0.);
            line(5., -3., 5., 3.);
        }
        "Cover" => {
            frame(15., 13.);
            circle(-3., -2., 1.);
            line(-7., 5., 1., -2.);
            line(1., -2., 7., 4.);
        }
        "Folder" => {
            line(-7., -5., -2., -5.);
            line(-2., -5., 0., -3.);
            line(0., -3., 7., -3.);
            line(7., -3., 7., 5.);
            line(7., 5., -7., 5.);
            line(-7., 5., -7., -5.);
        }
        "Spotify" => {
            circle(0., 0., 8.);
            for (i, w) in [5., 4., 3.].into_iter().enumerate() {
                let y = i as f32 * 2.7 - 2.6;
                p.add(egui::epaint::QuadraticBezierShape::from_points_stroke(
                    [at(-w, y), at(0., y - 1.6), at(w, y + 1.)],
                    false,
                    Color32::TRANSPARENT,
                    pen,
                ));
            }
        }
        "Tracks" => {
            line(-3., 4., -3., -5.);
            line(-3., -5., 6., -7.);
            line(6., -7., 6., 2.);
            line(-3., -2., 6., -4.);
            circle(-5., 4., 2.);
            circle(4., 2., 2.);
        }
        "Albums" => {
            circle(0., 0., 7.);
            circle(0., 0., 1.7);
            line(2., -4.5, 4., -3.);
        }
        "Album list" => {
            for y in [-5., 0., 5.] {
                dot(-6., y);
                line(-2., y, 7., y);
            }
        }
        "Jellyfin" => {
            let ctx = p.ctx();
            let edge = (18. * ctx.pixels_per_point()).round().clamp(16., 128.) as u32;
            let key = egui::Id::new(("jellyfin-icon", edge));
            let texture = ctx
                .data(|d| d.get_temp::<egui::TextureHandle>(key))
                .or_else(|| {
                    let mut image = crate::thumbnails::decode_thumbnail(
                        include_bytes!("../../assets/jellyfin.png"),
                        edge,
                    )?;
                    // Cache only the silhouette. Tint at paint time, including live theme changes.
                    for pixel in &mut image.pixels {
                        *pixel = Color32::from_white_alpha(pixel.a());
                    }
                    let texture = ctx.load_texture("Jellyfin", image, egui::TextureOptions::LINEAR);
                    ctx.data_mut(|d| d.insert_temp(key, texture.clone()));
                    Some(texture)
                });
            if let Some(texture) = texture {
                p.image(
                    texture.id(),
                    Rect::from_center_size(c, vec2(18., 18.)),
                    Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                    ctx.global_style().visuals.selection.stroke.color,
                );
            }
        }
        "Favorites" => {
            let mut pts = vec![];
            for i in 0..=40 {
                let t = std::f32::consts::TAU * i as f32 / 40.;
                pts.push(at(
                    7. * t.sin().powi(3),
                    -0.44
                        * (13. * t.cos()
                            - 5. * (2. * t).cos()
                            - 2. * (3. * t).cos()
                            - (4. * t).cos())
                        - 1.,
                ));
            }
            p.add(egui::Shape::line(pts, pen));
        }
        "Activity" | "Audio" => {
            for (x, h) in [(-6., 2.), (-3., 5.), (0., 7.), (3., 3.), (6., 5.)] {
                line(x, -h, x, h);
            }
        }
        "Playback" => {
            circle(0., 0., 7.);
            p.add(egui::Shape::convex_polygon(
                vec![at(-2., -3.), at(3., 0.), at(-2., 3.)],
                color,
                Stroke::NONE,
            ));
        }
        "Appearance" => {
            circle(0., 0., 7.);
            line(0., -7., 0., 7.);
            for x in 1..=5 {
                let h = (36. - (x * x) as f32).sqrt();
                line(x as f32, -h, x as f32, h);
            }
        }
        "Columns" => {
            frame(15., 13.);
            line(-2., -6., -2., 6.);
            line(3., -6., 3., 6.);
        }
        "Hotkeys" => {
            frame(16., 11.);
            for x in [-5., -2., 1., 4.] {
                line(x, -2., x + 1., -2.);
            }
            line(-3., 2., 3., 2.);
        }
        "Converter" => {
            line(-7., -3., 6., -3.);
            line(3., -6., 6., -3.);
            line(3., 0., 6., -3.);
            line(-6., 3., 7., 3.);
            line(-6., 3., -3., 6.);
            line(-6., 3., -3., 0.);
        }
        "Integrations" => {
            circle(-5., 0., 2.);
            circle(5., -5., 2.);
            circle(5., 5., 2.);
            line(-3., -1., 3., -4.);
            line(-3., 1., 3., 4.);
        }
        "About" => {
            circle(0., 0., 7.);
            dot(0., -3.);
            line(0., 0., 0., 4.);
        }
        _ => {
            for (x, y) in [(-3., -4.), (3., 4.)] {
                line(-7., y, x - 2., y);
                circle(x, y, 2.);
                line(x + 2., y, 7., y);
            }
        }
    }
}

pub(crate) fn item(ui: &mut egui::Ui, selected: bool, label: &str) -> egui::Response {
    item_with_icon(ui, selected, label, true)
}
pub(crate) fn item_with_icon(
    ui: &mut egui::Ui,
    selected: bool,
    label: &str,
    icon: bool,
) -> egui::Response {
    let height = ui
        .spacing()
        .interact_size
        .y
        .max(31.)
        .max(ui.text_style_height(&egui::TextStyle::Button) + 8.);
    let size = vec2(ui.available_width(), height);
    let (r, response) = ui.allocate_exact_size(size, egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            ui.is_enabled(),
            selected,
            label,
        )
    });
    let p = ui.painter_at(r);
    let v = ui.visuals();
    let accent = v.selection.stroke.color;
    let t = hover(ui, &response);
    let radius = v.widgets.inactive.corner_radius;
    if selected {
        p.rect_filled(r, radius, v.selection.bg_fill);
        let polished = super::polish::enabled(ui);
        if polished {
            super::polish::rim(ui, r, radius.nw as f32, 22);
        }
        let marker =
            Rect::from_center_size(r.left_center() + vec2(2., 0.), vec2(2., r.height() * 0.5));
        p.rect_filled(marker, 1., if polished { accent } else { v.text_color() });
    } else if t > 0. {
        p.rect_filled(
            r,
            radius,
            v.widgets.hovered.weak_bg_fill.gamma_multiply(0.65 * t),
        );
    }
    if response.has_focus() {
        p.rect_stroke(
            r,
            radius,
            Stroke::new(1.0_f32, accent),
            egui::StrokeKind::Inside,
        );
    }
    let ink = if selected {
        accent
    } else {
        v.weak_text_color().lerp_to_gamma(v.text_color(), t)
    };
    if icon {
        symbol(&p, r.left_center() + vec2(17., 0.), label, ink);
    }
    let font = egui::TextStyle::Button.resolve(ui.style());

    let bounds = Rect::from_min_max(r.min + vec2(34., 0.), r.max - vec2(4., 0.));
    let mut job = egui::text::LayoutJob::simple_singleline(label.to_owned(), font, v.text_color());
    job.wrap = egui::text::TextWrapping::truncate_at_width(bounds.width().max(1.));
    let text = p.layout_job(job);
    let pos = Align2::LEFT_CENTER
        .align_size_within_rect(text.size(), bounds)
        .min;
    let clipped = text.elided;
    p.galley(pos, text, v.text_color());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if clipped {
        response.on_hover_text(label)
    } else {
        response
    }
}

pub(crate) fn menu(ui: &mut egui::Ui) {
    ui.set_width(232.);
    ui.visuals_mut().widgets.hovered.corner_radius = egui::CornerRadius::same(6);
    ui.spacing_mut().button_padding = vec2(10., 5.);
    ui.spacing_mut().item_spacing.y = 3.;
    ui.spacing_mut().interact_size.y = ui.spacing().interact_size.y.max(26.);
    let fill = ui.visuals().selection.bg_fill;
    ui.visuals_mut().widgets.hovered.weak_bg_fill = fill;
}

pub(crate) fn action(ui: &mut egui::Ui, label: &str, glyph: &str) -> egui::Response {
    let response = item_with_icon(ui, false, label, false);
    let ink = if matches!(glyph, "Delete" | "Remove") {
        ui.visuals().error_fg_color
    } else if response.hovered() {
        ui.visuals().selection.stroke.color
    } else {
        ui.visuals().weak_text_color()
    };
    symbol(
        ui.painter(),
        response.rect.left_center() + vec2(16., 0.),
        glyph,
        ink,
    );
    response
}

pub(crate) fn transition(ui: &mut egui::Ui, key: impl std::hash::Hash) {
    if ui.style().animation_time <= 0. {
        return;
    }
    let id = egui::Id::new("main view transition");
    let page = egui::Id::new(key);
    let now = ui.input(|i| i.time);
    let start = ui.ctx().data_mut(|data| {
        let state = data.get_temp_mut_or_insert_with(id, || (page, now - 1.));
        if state.0 != page {
            *state = (page, now);
        }
        state.1
    });
    let t = ((now - start) / 0.16).clamp(0., 1.) as f32;
    if t < 1. {
        ui.multiply_opacity(1. - 0.38 * (1. - t).powi(3));
        ui.ctx().request_repaint();
    }
}
