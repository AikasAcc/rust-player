//! Small, texture-free lighting passes. The palette always comes from the active theme.
use eframe::egui::{self, Color32 as Color, Rect, Stroke, Ui, vec2};
pub fn configure(ctx: &egui::Context, on: bool) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new("desk finish"), on));
}
pub fn enabled(ui: &Ui) -> bool {
    ui.ctx().data(|d| {
        d.get_temp::<bool>(egui::Id::new("desk finish"))
            .unwrap_or(false)
    })
}
fn tint(c: Color, alpha: u8) -> Color {
    Color::from_rgba_unmultiplied(c.r(), c.g(), c.b(), alpha)
}
pub fn set_liquid(ctx: &egui::Context, on: bool) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new("liquid finish"), on));
}
pub fn liquid(ui: &Ui) -> bool {
    enabled(ui)
        && ui.ctx().data(|d| {
            d.get_temp::<bool>(egui::Id::new("liquid finish"))
                .unwrap_or(false)
        })
}
/// Rounded horizontal strips keep the highlight inside the glass.
pub fn lens(ui: &Ui, r: Rect, radius: f32, accent: Color, amount: f32) {
    if !r.is_positive() || !ui.is_rect_visible(r) {
        return;
    }
    let radius = radius.min(r.height() * 0.5).min(r.width() * 0.5);
    let mut m = egui::Mesh::default();
    let stops = [
        0., 0.015, 0.045, 0.09, 0.16, 0.28, 0.39, 0.47, 0.49, 0.64, 0.82, 0.92, 0.97, 1.,
    ];
    // The sheen is piecewise linear. Sample its peak and cutoff directly.
    m.reserve_vertices(stops.len() * 4);
    m.reserve_triangles((stops.len() - 1) * 6);
    let highlight = accent.lerp_to_gamma(Color::WHITE, 0.70);
    let shadow = accent.lerp_to_gamma(Color::WHITE, 0.12);
    for (row, t) in stops.into_iter().enumerate() {
        let y = r.height() * t;
        let edge = (radius - y.min(r.height() - y)).max(0.);
        let dx = radius - (radius * radius - edge * edge).max(0.).sqrt();
        let peak = 0.18 + t * 0.24;
        let tone = if t < 0.49 { highlight } else { shadow };
        for (col, u) in [0., peak, peak + 1. / 1.8, 1.].into_iter().enumerate() {
            let x = dx + (r.width() - 2. * dx) * u;
            let sheen = (1. - (u - 0.18 - t * 0.24).abs() * 1.8).max(0.);
            let light = if t < 0.49 {
                (0.52 - t) * (0.4 + sheen) * 0.27
            } else {
                (t - 0.84).max(0.) * 0.32
            };

            m.colored_vertex(
                r.min + vec2(x, y),
                tint(tone, ((light + 0.07 * u) * amount * 255.) as u8),
            );
            if row > 0 && col > 0 {
                let i = (row * 4 + col) as u32;
                m.add_triangle(i - 5, i - 4, i);
                m.add_triangle(i - 5, i, i - 1);
            }
        }
    }
    ui.painter().add(m);
    rim(ui, r, radius, (88. * amount) as u8);
}
pub fn band(ui: &Ui, transport: bool) {
    if liquid(ui) {
        let max = ui.max_rect();
        let r = Rect::from_min_size(
            max.min - vec2(8., if transport { 5. } else { 1. }),
            vec2(max.width() + 16., if transport { 72. } else { 47. }),
        );
        lens(ui, r, 8., ui.visuals().selection.stroke.color, 0.42);
    }
    if enabled(ui) && transport {
        let r = ui.max_rect();
        ui.painter().hline(
            r.x_range(),
            r.top() - 6.,
            Stroke::new(1.0_f32, tint(ui.visuals().text_color(), 14)),
        );
    }
}
pub fn display(ui: &Ui) -> egui::FontFamily {
    let f = egui::FontFamily::Name("display".into());
    if ui.fonts(|fonts| {
        fonts.definitions().families.contains_key(&f)
            && !fonts.definitions().font_data.contains_key("custom_ui")
    }) {
        f
    } else {
        egui::FontFamily::Proportional
    }
}

pub fn disc(ui: &Ui, c: egui::Pos2, r: f32, accent: Color, hover: f32) {
    let p = ui.painter();
    p.circle_filled(c + vec2(0., 1.), r + 1.5, Color::from_black_alpha(65));
    p.circle_stroke(
        c,
        r + 1.5,
        Stroke::new(1.0_f32, Color::from_white_alpha((14. + hover * 30.) as u8)),
    );
    p.circle_filled(c, r, accent);
    let mut m = egui::Mesh::default();
    m.colored_vertex(c, Color::TRANSPARENT);
    for i in 0..=48 {
        let v = egui::Vec2::angled(std::f32::consts::TAU * i as f32 / 48.);
        let a = if v.y < 0. {
            Color::from_white_alpha((-v.y * 60.) as u8)
        } else {
            Color::from_black_alpha((v.y * 38.) as u8)
        };
        m.colored_vertex(c + v * (r - 0.4), a);
        if i > 0 {
            m.add_triangle(0, i, i + 1);
        }
    }
    p.add(m);
    p.circle_stroke(
        c,
        r - 0.5,
        Stroke::new(1.0_f32, Color::from_white_alpha(60)),
    );
}
pub fn rim(ui: &Ui, r: Rect, radius: f32, alpha: u8) {
    let p = ui.painter();
    p.rect_stroke(
        r,
        radius,
        Stroke::new(1.0_f32, Color::from_white_alpha(alpha / 2)),
        egui::StrokeKind::Inside,
    );
    if r.width() > radius * 2. {
        p.hline(
            r.left() + radius..=r.right() - radius,
            r.top() + 0.5,
            Stroke::new(1.0_f32, Color::from_white_alpha(alpha)),
        );
    }
}
pub fn switch(ui: &mut Ui, labels: [&str; 2], second: bool) -> Option<bool> {
    let gap = 3.;
    let h = ui
        .spacing()
        .interact_size
        .y
        .max(ui.text_style_height(&egui::TextStyle::Button) + 10.)
        + 4.;
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), egui::Sense::hover());
    let inner = r.shrink(gap);
    let w = inner.width() / 2.;
    let v = ui.visuals();
    let text = v.text_color();
    let muted = v.weak_text_color();
    let p = ui.painter();
    let id = ui.next_auto_id();
    let duration = ui.style().animation_time;
    let t = if duration == 0. {
        u8::from(second) as f32
    } else {
        ui.ctx()
            .animate_bool_with_time(id.with("slider"), second, duration)
    };
    p.rect_filled(r, 10., v.extreme_bg_color);
    let pill = Rect::from_min_size(inner.min + vec2(w * t, 0.), vec2(w, inner.height()));
    p.rect_filled(
        pill,
        7.,
        v.window_fill.lerp_to_gamma(v.selection.stroke.color, 0.17),
    );
    rim(ui, pill, 7., 26);
    let mut clicked = None;
    for (i, label) in labels.into_iter().enumerate() {
        let cell = Rect::from_min_size(inner.min + vec2(w * i as f32, 0.), pill.size());
        let chosen = second == (i == 1);
        let ink = if chosen || ui.rect_contains_pointer(cell) {
            text
        } else {
            muted
        };
        let res = ui
            .place(
                cell,
                egui::Button::selectable(chosen, egui::RichText::new(label).color(ink))
                    .fill(Color::TRANSPARENT)
                    .stroke(Stroke::NONE)
                    .corner_radius(7.)
                    .min_size(cell.size())
                    .truncate(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if res.has_focus() {
            ui.painter().rect_stroke(
                cell,
                7.,
                Stroke::new(1.0_f32, ui.visuals().selection.stroke.color),
                egui::StrokeKind::Inside,
            );
        }
        if res.clicked() {
            clicked = Some(i == 1);
        }
    }
    clicked
}

// A static cut vinyl with a short reveal on hover. No continuous animation.
pub fn playlist_play(ui: &mut Ui, current: bool, playing: bool) -> bool {
    let label = match (current, playing) {
        (true, true) => "Pause playlist",
        (true, false) => "Resume playlist",
        _ => "Play playlist",
    };
    let (r, res) = ui.allocate_exact_size(vec2(106., 33.), egui::Sense::click());
    res.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    let res = res
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label);
    let t = super::navigation::hover(ui, &res);
    let bg = ui.visuals().text_color();
    let ink = ui.visuals().panel_fill;
    let r = r.expand(if res.is_pointer_button_down_on() {
        -1.
    } else {
        t
    });
    ui.painter().rect_filled(
        r,
        18.,
        bg.lerp_to_gamma(ui.visuals().selection.stroke.color, t * 0.4),
    );
    let c = r.left_center() + vec2(23., 0.);
    if current && playing {
        for x in [-2.5, 2.5] {
            ui.painter().rect_filled(
                Rect::from_center_size(c + vec2(x, 0.), vec2(2.6, 11.)),
                1.,
                ink,
            );
        }
    } else {
        ui.painter().add(egui::Shape::convex_polygon(
            vec![c + vec2(-3.5, -6.), c + vec2(6., 0.), c + vec2(-3.5, 6.)],
            ink,
            Stroke::NONE,
        ));
    }
    ui.painter().text(
        r.center() + vec2(9., 0.),
        egui::Align2::CENTER_CENTER,
        label.split_whitespace().next().unwrap_or("Play"),
        egui::FontId::new(13., display(ui)),
        ink,
    );
    res.clicked()
}

// Geometric sleeves are painted locally only while a cover is absent.
pub(crate) fn print_cover(painter: &egui::Painter, art: Rect, title: &str) {
    use egui::Color32 as C;
    let hash = title
        .bytes()
        .fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32));
    let (a, b) = match hash % 6 {
        0 => ([38, 40, 52], [235, 190, 126]),
        1 => ([20, 55, 67], [164, 214, 190]),
        2 => ([55, 30, 38], [251, 120, 87]),
        3 => ([44, 39, 65], [198, 180, 252]),
        4 => ([26, 41, 69], [124, 189, 244]),
        _ => ([78, 60, 44], [242, 224, 182]),
    };
    let [base, ink] = [a, b].map(|[r, g, b]| C::from_rgb(r, g, b));
    let p = painter.with_clip_rect(art.intersect(painter.clip_rect()));
    let s = art.width();
    p.rect_filled(art, (s * 0.12).min(6.), base);
    let at = |x, y| art.min + vec2(x * s, y * s);
    let shift = ((hash >> 10) % 23) as f32 / 23.;
    match (hash / 7) % 3 {
        0 => {
            for i in 0..10 {
                let f = i as f32 / 10.;
                p.circle_filled(
                    at(0.42 + f * 0.21, 0.42 + f * (0.25 - shift * 0.28)),
                    s * (0.39 - f * 0.22),
                    ink.lerp_to_gamma(base, f),
                );
            }
        }
        1 => {
            for i in 0..12 {
                let f = i as f32 / 12.;
                let y = 0.25 + (f * 4. + shift * 5.).sin() * 0.13;
                let x = 0.1 + f * 0.81;
                p.rect_filled(
                    Rect::from_min_max(at(x, y), at(x + 0.052, y + 0.49)),
                    1.,
                    ink.lerp_to_gamma(base, 0.7 * f),
                );
            }
        }
        _ => {
            p.circle_filled(at(0.5, 0.48), s * 0.35, ink);
            for i in 0..10 {
                let f = i as f32 / 10.;
                let y = 0.37 + shift * 0.12 + f * 0.39;
                p.rect_filled(
                    Rect::from_min_max(at(0.1, y), at(0.9, y + 0.004 + f * 0.032)),
                    0.,
                    base,
                );
            }
        }
    }
}
