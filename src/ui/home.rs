use crate::*;
use egui::{Align2, FontId, Rect, Sense, Ui, pos2, vec2};

fn heading(ui: &mut Ui, label: &str, size: f32) {
    ui.add(
        egui::Label::new(
            RichText::new(label)
                .family(super::polish::display(ui))
                .size(size)
                .extra_letter_spacing(-0.5),
        )
        .truncate(),
    );
}
fn caption(ui: &Ui, r: Rect, name: &str, sub: &str) {
    let h = ui.text_style_height(&egui::TextStyle::Body).max(16.);
    for (line, text) in [name, sub].into_iter().enumerate() {
        let font = if line == 0 {
            FontId::new(h * 0.86, super::polish::display(ui))
        } else {
            FontId::proportional(h * 0.76)
        };
        let color = if line == 0 {
            ui.visuals().text_color()
        } else {
            ui.visuals().weak_text_color()
        };
        let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(r.width().max(1.));
        let g = ui.painter().layout_job(job);
        ui.painter().galley(
            pos2(
                r.left(),
                r.center().y + (line as f32 - 0.5) * (h + 2.) - g.size().y * 0.5,
            ),
            g,
            color,
        );
    }
}
fn play_icon(ui: &Ui, c: egui::Pos2, t: f32) {
    let v = ui.visuals();
    if super::polish::liquid(ui) {
        if t > 0.01 {
            super::polish::disc(ui, c, 11. + t, v.selection.stroke.color, t);
        }
    } else {
        ui.painter().circle_filled(c, 13. + t, v.text_color());
    }
    ui.painter().add(egui::Shape::convex_polygon(
        vec![c + vec2(-3., -5.), c + vec2(5., 0.), c + vec2(-3., 5.)],
        if super::polish::liquid(ui) && t < 0.5 {
            v.weak_text_color()
        } else {
            v.panel_fill
        },
        egui::Stroke::NONE,
    ));
}
impl Player {
    pub(super) fn home_view(&mut self, ui: &mut Ui) {
        super::navigation::transition(ui, "home");
        let ctx = ui.ctx().clone();
        let list = self.library.selected;
        let current = self.transport_id();
        let playing = self.taskbar_buttons().playing;
        let picks = self
            .home_recent
            .get_or_insert_with(|| Picks::new(&self.library, &self.listening));
        let recent = &picks.recent;
        let covers = self
            .album_grid
            .covers
            .get_or_insert_with(|| thumbnails::Cache::with_size(&ctx, 288, 64));
        let mut queue = None;
        let mut open = None;
        let mut play = None;
        let mut song = None;
        egui::ScrollArea::vertical()
            .id_salt("library home")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let margin = if ui.available_width() > 480. { 16. } else { 4. };
                egui::Frame::new().inner_margin(margin).show(ui, |ui| {
                    let width = ui.available_width().max(1.);
                    let cols = (((width + 8.) / 224.) as usize).clamp(1, 4);
                    let width_count = self.library.playlists.len();
                    // Avoid a lone orphan in the last row when a balanced grid fits.
                    let cols = if cols > 2
                        && width_count > cols
                        && width_count % cols == 1
                        && width_count.div_ceil(cols - 1) == width_count.div_ceil(cols)
                    {
                        cols - 1
                    } else {
                        cols
                    };
                    let mut featured = false;
                    if width >= 430.
                        && ui.text_style_height(&egui::TextStyle::Body) <= 21.
                        && !picks.rotation.is_empty()
                    {
                        let n = page(ui, "rotation", picks.rotation.len(), 1);
                        let id = picks.rotation[n];
                        if let Some(path) = self.library.track_path(id)
                            && let Some(stats) = self.listening.song(path)
                        {
                            let tex = covers.get(&ctx, path);
                            let hue = covers.accent(path);
                            let action = ui
                                .scope(|ui| {
                                    let progress = slide_progress(ui, id);
                                    ui.multiply_opacity(0.65 + 0.35 * progress);
                                    spotlight(ui, stats, tex, hue, current == Some(id) && playing)
                                })
                                .inner;
                            match action {
                                Some(Choice::Play) => song = Some(id),
                                Some(Choice::Queue) => queue = Some(id),
                                _ => {}
                            }
                            ui.add_space(16.);
                            featured = true;
                        }
                    }
                    heading(
                        ui,
                        if featured {
                            "Playlists"
                        } else {
                            "Your library"
                        },
                        if featured { 20. } else { 29. },
                    );
                    ui.add_space(6.);
                    let gap = 8.;
                    let w = ((width + gap) / cols as f32 - gap).max(1.);
                    let height = (ui.text_style_height(&egui::TextStyle::Body) * 2. + 17.).max(54.);
                    let expand_id = ui.id().with("all playlists");
                    let expanded = ui.data(|d| d.get_temp::<bool>(expand_id).unwrap_or(false));
                    let count = self.library.playlists.len();
                    let total = if expanded { count } else { count.min(cols * 3) };
                    for first in (0..total).step_by(cols) {
                        let (row, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
                        if !ui.is_rect_visible(row) {
                            continue;
                        }
                        for i in first..(first + cols).min(total) {
                            let p = &self.library.playlists[i];
                            let r = Rect::from_min_size(
                                row.min + vec2((i - first) as f32 * (w + gap), 0.),
                                vec2(w, height),
                            );
                            let c = r.right_center() - vec2(23., 0.);
                            let button = !p.tracks.is_empty() && w > 168.;
                            let body = if button {
                                r.with_max_x(r.right() - 45.)
                            } else {
                                r
                            };
                            let response = ui
                                .interact(body, ui.id().with(("home list", i)), Sense::click())
                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                            response.widget_info(|| {
                                egui::WidgetInfo::labeled(
                                    egui::WidgetType::Button,
                                    ui.is_enabled(),
                                    format!("Open playlist {}", p.name),
                                )
                            });
                            let mut t = super::navigation::hover(ui, &response);
                            if button {
                                let hit = ui
                                    .interact(
                                        r.with_min_x(body.right()),
                                        ui.id().with(("home play", i)),
                                        Sense::click(),
                                    )
                                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                                hit.widget_info(|| {
                                    egui::WidgetInfo::labeled(
                                        egui::WidgetType::Button,
                                        ui.is_enabled(),
                                        format!("Start playlist {}", p.name),
                                    )
                                });
                                t = t.max(super::navigation::hover(ui, &hit));
                                if hit.clicked() {
                                    play = Some(i);
                                }
                            }
                            let v = ui.visuals();
                            let fill = v
                                .panel_fill
                                .lerp_to_gamma(v.text_color(), 0.065 + t * 0.052);
                            let glass = super::polish::liquid(ui);
                            let art = if glass {
                                ui.painter()
                                    .rect_filled(r, 8., v.panel_fill.gamma_multiply(0.72));
                                super::polish::lens(
                                    ui,
                                    r,
                                    8.,
                                    v.selection.stroke.color,
                                    0.30 + 0.60 * t,
                                );
                                Rect::from_min_size(
                                    r.min + vec2(6., 6.),
                                    egui::Vec2::splat(height - 12.),
                                )
                            } else {
                                ui.painter().rect_filled(r, 6., fill);
                                Rect::from_min_size(r.min, vec2(height, height))
                            };
                            self.playlist_art.paint(
                                ui,
                                art,
                                p,
                                self.views.get(&i),
                                self.library.favorites == Some(i),
                            );
                            caption(
                                ui,
                                Rect::from_min_max(
                                    r.min + vec2(height + 11., 0.),
                                    r.max - vec2(if button { 45. } else { 5. }, 0.),
                                ),
                                &p.name,
                                &format!("{} tracks", p.tracks.len()),
                            );
                            if button {
                                play_icon(ui, c, t);
                            }
                            response.clone().on_hover_text(&p.name);
                            if response.clicked() {
                                open = Some(i);
                            }
                        }
                    }
                    if count > cols * 3
                        && ui
                            .small_button(if expanded {
                                "Show fewer"
                            } else {
                                "Show all playlists"
                            })
                            .clicked()
                    {
                        ui.data_mut(|d| d.insert_temp(expand_id, !expanded));
                    }
                    let columns = (((width + 14.) / 145.) as usize).clamp(1, 8);
                    let size = ((width + 14.) / columns as f32 - 14.).max(1.);
                    if !recent.is_empty() {
                        ui.add_space(20.);
                        let first = if width > 255. {
                            page(ui, "recent", recent.len(), columns)
                        } else {
                            0
                        };
                        heading(ui, "Recently played", 20.);
                        ui.add_space(7.);
                        let (row, _) =
                            ui.allocate_exact_size(vec2(width, size + height), Sense::hover());
                        if ui.is_rect_visible(row) {
                            for (i, &id) in recent.iter().skip(first).take(columns).enumerate() {
                                let Some(path) = self.library.track_path(id) else {
                                    continue;
                                };
                                let Some(stats) = self.listening.song(path) else {
                                    continue;
                                };
                                let tile = Rect::from_min_size(
                                    row.min + vec2((size + 14.) * i as f32, 0.),
                                    vec2(size, size + height),
                                );
                                let res = ui
                                    .interact(tile, ui.id().with(("recent", id)), Sense::click())
                                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                                res.widget_info(|| {
                                    egui::WidgetInfo::labeled(
                                        egui::WidgetType::Button,
                                        ui.is_enabled(),
                                        format!("Replay {}", stats.title),
                                    )
                                });
                                artwork(
                                    ui,
                                    tile.with_max_y(tile.top() + size),
                                    covers.get(&ctx, path),
                                    super::navigation::hover(ui, &res),
                                    &stats.title,
                                );
                                caption(
                                    ui,
                                    tile.with_min_y(tile.top() + size),
                                    &stats.title,
                                    &stats.artist,
                                );
                                if queue_menu(&res, &stats.title, &stats.artist) {
                                    queue = Some(id);
                                }
                                if res.clicked() {
                                    song = Some(id);
                                }
                            }
                        }
                    }
                    ui.add_space(20.);
                    let p = &self.library.playlists[list];
                    heading(ui, &p.name, 20.);
                    ui.add_space(8.);
                    let cols = (((width + 14.) / 145.) as usize).clamp(1, 8);
                    let side = ((width + 14.) / cols as f32 - 14.).max(1.);
                    if p.tracks.is_empty() {
                        ui.weak("Drop music here or choose a playlist above.");
                    }
                    let view = self
                        .views
                        .get(&list)
                        .filter(|v| v.tracks.len() == p.tracks.len());
                    for first in (0..p.tracks.len().min(cols * 2)).step_by(cols) {
                        let (row, _) =
                            ui.allocate_exact_size(vec2(width, side + height + 6.), Sense::hover());
                        if !ui.is_rect_visible(row) {
                            continue;
                        }
                        for k in first..(first + cols).min(p.tracks.len()) {
                            let idx = view.and_then(|v| v.order.get(k)).copied().unwrap_or(k);
                            let Some(path) = p.tracks.get(idx) else {
                                continue;
                            };
                            let meta = view.and_then(|v| v.tracks.get(idx));
                            let r = Rect::from_min_size(
                                row.min + vec2((side + 14.) * (k - first) as f32, 0.),
                                vec2(side, side + height),
                            );
                            let art = r.with_max_y(r.top() + side);
                            let res = ui
                                .interact(
                                    r,
                                    ui.id().with(("home track", list, idx)),
                                    Sense::click(),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                            let t = super::navigation::hover(ui, &res);
                            artwork(
                                ui,
                                art,
                                covers.get(&ctx, path),
                                t,
                                meta.map_or("", |m| m.title.as_str()),
                            );
                            let fallback =
                                path.file_stem().and_then(|s| s.to_str()).unwrap_or("Track");
                            caption(
                                ui,
                                r.with_min_y(art.bottom()),
                                meta.map(|m| m.title.as_str())
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or(fallback),
                                meta.map_or("", |m| m.artist.as_str()),
                            );
                            res.widget_info(|| {
                                egui::WidgetInfo::labeled(
                                    egui::WidgetType::Button,
                                    ui.is_enabled(),
                                    format!("Play {}", meta.map_or(fallback, |m| m.title.as_str())),
                                )
                            });
                            if queue_menu(
                                &res,
                                meta.map_or(fallback, |m| m.title.as_str()),
                                meta.map_or("", |m| m.artist.as_str()),
                            ) {
                                queue = self.library.track_id((list, idx));
                            }
                            if res.clicked() {
                                song = self.library.track_id((list, idx));
                            }
                        }
                    }
                });
            });
        if let Some((l, k)) = queue.and_then(|id| self.library.locate(id)) {
            self.enqueue_tracks(l, &[k]);
        }
        if let Some(i) = open {
            self.home_open = false;
            self.library.selected = i;
            self.track_search.clear();
            self.save_view();
        } else if let Some(i) = play {
            self.start_playlist(i, &ctx);
        } else if let Some(id) = song {
            if Some(id) == current {
                self.run_transport_command(crate::taskbar::Command::PlayPause, &ctx);
            } else {
                self.start(id, &ctx);
            }
        }
    }
}

fn artwork(ui: &Ui, art: Rect, texture: Option<egui::TextureId>, t: f32, title: &str) {
    let art = art.expand(t * 2.);
    if let Some(texture) = texture {
        egui::Image::new((texture, art.size()))
            .corner_radius(6.)
            .paint_at(ui, art);
    } else {
        super::polish::print_cover(ui.painter(), art, title);
    }
    if t > 0.01 {
        play_icon(ui, art.right_bottom() - vec2(23., 18. + 5. * t), t);
    }
}

pub(crate) struct Picks {
    recent: Vec<TrackId>,
    rotation: Vec<TrackId>,
}
impl Picks {
    fn new(library: &Library, listening: &listening::Listening) -> Self {
        use std::{cmp::Reverse, collections::BinaryHeap};
        type Rank = (u64, u64, u64);
        fn insert(heap: &mut BinaryHeap<Reverse<Rank>>, rank: Rank) {
            if heap.len() < 16 {
                heap.push(Reverse(rank));
            } else if let Some(mut worst) = heap.peek_mut()
                && rank > worst.0
            {
                *worst = Reverse(rank);
            }
        }
        let mut recent = BinaryHeap::with_capacity(16);
        let mut rotation = BinaryHeap::with_capacity(16);
        for (path, song) in &listening.songs {
            if song.last == 0 {
                continue;
            }
            if recent.len() == 16
                && recent
                    .peek()
                    .is_some_and(|&Reverse((t, _, _))| t > song.last)
                && rotation
                    .peek()
                    .is_some_and(|&Reverse((p, _, _))| p > song.plays)
            {
                continue;
            }
            if let Some(id) = library.source_id(path) {
                insert(&mut recent, (song.last, song.plays, id.0));
                insert(&mut rotation, (song.plays, song.last, id.0));
            }
        }
        let ids = |heap: BinaryHeap<Reverse<Rank>>| {
            heap.into_sorted_vec()
                .into_iter()
                .map(|Reverse((_, _, id))| TrackId(id))
                .collect()
        };
        Self {
            recent: ids(recent),
            rotation: ids(rotation),
        }
    }
}

fn slide_progress(ui: &Ui, current: TrackId) -> f32 {
    if ui.style().animation_time <= 0. {
        return 1.;
    }
    let now = ui.input(|i| i.time);
    let id = ui.id().with("featured fade");
    let at = ui.data_mut(|d| {
        let state = d.get_temp_mut_or_insert_with(id, || (current, now - 1.));
        if state.0 != current {
            *state = (current, now);
        }
        state.1
    });
    let t = ((now - at) / 0.18).clamp(0., 1.) as f32;
    if t < 1. {
        ui.ctx().request_repaint();
    }
    1. - (1. - t).powi(3)
}

fn queue_menu(res: &egui::Response, title: &str, artist: &str) -> bool {
    let mut add = false;
    res.clone().on_hover_ui(|ui| {
        ui.label(title);
        if !artist.is_empty() {
            ui.weak(artist);
        }
    });
    res.context_menu(|ui| {
        super::navigation::menu(ui);
        if ui.button("Add to Play Queue").clicked() {
            add = true;
            ui.close();
        }
    });
    add
}

// Navigation arrows share the heading row, with no automatic carousel movement.
fn page(ui: &mut Ui, key: &str, count: usize, stride: usize) -> usize {
    let pages = count.div_ceil(stride);
    if pages <= 1 {
        if key == "rotation" {
            heading(ui, "In rotation", 20.);
            ui.add_space(7.);
        }
        return 0;
    }
    let id = ui.id().with(("shelf", key));
    let mut pos = ui.data(|d| d.get_temp::<usize>(id).unwrap_or(0)) % pages;
    let top = ui.cursor().min;
    let right = top.x + ui.available_width();
    for (n, sign) in [(0, -1.), (1, 1.)] {
        let c = pos2(right - 45. + n as f32 * 31., top.y + 13.);
        let r = Rect::from_center_size(c, vec2(28., 26.));
        let label = match (key, n) {
            ("rotation", 0) => "Previous pick",
            ("rotation", _) => "Next pick",
            (_, 0) => "Previous recent tracks",
            _ => "Next recent tracks",
        };
        let hit = ui
            .interact(r, id.with(n), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(label);
        hit.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
        let t = super::navigation::hover(ui, &hit);
        let v = ui.visuals();
        ui.painter().circle_filled(
            c,
            12.,
            v.panel_fill.lerp_to_gamma(v.text_color(), 0.07 + t * 0.10),
        );
        ui.painter().add(egui::Shape::line(
            vec![
                c + vec2(-1.5 * sign, -4.),
                c + vec2(2.5 * sign, 0.),
                c + vec2(-1.5 * sign, 4.),
            ],
            egui::Stroke::new(1.6_f32, v.text_color()),
        ));
        if hit.clicked() {
            pos = (pos + if n == 0 { pages - 1 } else { 1 }) % pages;
            ui.data_mut(|d| d.insert_temp(id, pos));
        }
    }
    if key == "rotation" {
        ui.add_space(1.);
        heading(ui, "In rotation", 20.);
        ui.add_space(7.);
    }
    stride * pos
}

enum Choice {
    Play,
    Queue,
}
fn spotlight(
    ui: &mut Ui,
    song: &listening::Song,
    texture: Option<egui::TextureId>,
    hue: Option<[u8; 3]>,
    playing: bool,
) -> Option<Choice> {
    let w = ui.available_width();
    let height = (w * 0.29).clamp(170., 224.);
    let (r, _) = ui.allocate_exact_size(vec2(w, height), Sense::hover());
    if !ui.is_rect_visible(r) {
        return None;
    }
    let v = ui.visuals();
    let ink = v.text_color();
    let accent = hue
        .map(|[r, g, b]| egui::Color32::from_rgb(r, g, b))
        .unwrap_or(v.selection.stroke.color);
    let bg = v
        .panel_fill
        .lerp_to_gamma(accent, if v.dark_mode { 0.19 } else { 0.12 });
    let p = ui.painter_at(r);
    let liquid = super::polish::liquid(ui);
    p.rect_filled(r, 10., if liquid { bg.gamma_multiply(0.89) } else { bg });
    let side = if liquid { height - 38. } else { height - 24. };
    let sleeve = if liquid && w > 570. { side * 0.41 } else { 0. };
    if liquid {
        super::polish::lens(ui, r, 10., accent, 1.);
    }
    let square = Rect::from_center_size(
        if liquid {
            r.left_center() + vec2(19. + side * 0.5, 0.)
        } else {
            r.right_center() - vec2(side * 0.5 + 12., 0.)
        },
        egui::Vec2::splat(side),
    );
    if liquid {
        if sleeve > 0. {
            let center = square.center() + vec2(sleeve, 0.);
            let radius = side * 0.485;
            p.circle_filled(center, radius, egui::Color32::from_gray(15));
            for i in 0..22 {
                let k = i as f32 / 22.;
                p.circle_stroke(
                    center,
                    radius * (0.39 + 0.6 * k),
                    (
                        0.7,
                        egui::Color32::from_white_alpha(if i % 4 == 0 { 34 } else { 17 }),
                    ),
                );
            }
            for i in -12i32..=12 {
                let ray = egui::Vec2::angled(-0.49 + i as f32 * 0.021);
                p.line_segment(
                    [center + ray * radius * 0.42, center + ray * radius * 0.99],
                    (
                        1.6,
                        egui::Color32::from_white_alpha((13 - i.abs()) as u8 * 3),
                    ),
                );
            }
            p.circle_filled(center, radius * 0.37, accent);
        }
        p.rect_filled(
            square.translate(vec2(3., 4.)).expand(2.),
            6.,
            egui::Color32::from_black_alpha(85),
        );
    }
    if let Some(tex) = texture {
        egui::Image::new((tex, square.size()))
            .corner_radius(6.)
            .paint_at(ui, square);
    } else {
        super::polish::print_cover(ui.painter(), square, &song.title);
    }
    if liquid {
        super::polish::rim(ui, square, 6., 92);
    }
    let x = if liquid {
        square.right() + sleeve + 22.
    } else {
        r.left() + if w > 540. { 24. } else { 16. }
    };
    let width = if liquid {
        r.right() - x - 14.
    } else {
        square.left() - x - 14.
    };
    let line = |text: &str, font: FontId, y: f32, color: egui::Color32| {
        let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(width);
        let g = p.layout_job(job);
        let rect = Rect::from_min_size(pos2(x, r.top() + y - g.size().y * 0.5), g.size());
        let truncated = g.elided;
        p.galley(rect.min, g, color);
        if truncated {
            ui.interact(rect, ui.id().with(("details", y.to_bits())), Sense::hover())
                .on_hover_text(text);
        }
    };
    let family = super::polish::display(ui);
    let muted = ink.lerp_to_gamma(bg, 0.22);
    line(
        &format!(
            "{} {}",
            song.plays,
            if song.plays == 1 { "PLAY" } else { "PLAYS" }
        ),
        FontId::new(11., family.clone()),
        height * 0.16,
        muted,
    );
    line(
        &song.title,
        FontId::new((width * 0.096).clamp(23., 40.), family.clone()),
        height * 0.36,
        ink,
    );
    line(
        &song.artist,
        FontId::proportional(15.),
        height * 0.55,
        muted,
    );
    let mut action = None;
    for (n, label) in [(0, if playing { "Pause" } else { "Play" }), (1, "Queue")] {
        let primary = n == 0;
        let size = if primary { 94. } else { 96. };
        let b = Rect::from_center_size(
            pos2(x + size * 0.5 + n as f32 * 103., r.bottom() - height * 0.20),
            vec2(size, 33.),
        );
        let hit = ui
            .interact(b, ui.id().with(("rotation action", n)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        hit.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                true,
                format!("{label} featured track"),
            )
        });
        let t = super::navigation::hover(ui, &hit);
        let fg = if primary { v.panel_fill } else { ink };
        p.rect_filled(
            b.expand(t),
            if liquid { 8. } else { 18. },
            if primary {
                ink
            } else {
                bg.lerp_to_gamma(ink, 0.10 + 0.07 * t)
            },
        );
        if liquid {
            super::polish::lens(ui, b.expand(t), 8., accent, 0.8 + t * 0.18);
        }
        let c = b.left_center() + vec2(21., 0.);
        if !primary {
            let pen = egui::Stroke::new(1.6_f32, fg);
            p.hline(c.x - 5.0..=c.x + 5., c.y, pen);
            p.vline(c.x, c.y - 5.0..=c.y + 5., pen);
        } else if playing {
            for d in [-2.5, 2.5] {
                p.rect_filled(
                    Rect::from_center_size(c + vec2(d, 0.), vec2(2.5, 11.)),
                    0.5,
                    fg,
                );
            }
        } else {
            p.add(egui::Shape::convex_polygon(
                vec![c + vec2(-3., -5.), c + vec2(5., 0.), c + vec2(-3., 5.)],
                fg,
                egui::Stroke::NONE,
            ));
        }
        p.text(
            b.center() + vec2(8., 0.),
            Align2::CENTER_CENTER,
            label,
            FontId::new(13., family.clone()),
            fg,
        );
        if hit.clicked() {
            action = Some(if primary { Choice::Play } else { Choice::Queue });
        }
    }
    action
}
