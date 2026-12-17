use crate::*;
use std::collections::HashMap;

#[derive(Default)]
pub(crate) struct Grid {
    pub enabled: bool,
    pub covers: Option<thumbnails::Cache>,
    cache: Option<Albums>,
    selected: Option<usize>,
    size: usize,
}

struct Albums {
    list: usize,
    query: String,
    groups: Vec<Group>,
}
struct Group {
    name: String,
    artist: String,
    indices: Vec<usize>,
}
pub(crate) enum Action {
    Play(Vec<usize>),
    Queue(Vec<usize>, bool),
    Add(Vec<usize>, usize),
}

fn group(info: &[TrackInfo], rows: &[PlaylistRow], paths: &[PathBuf]) -> Vec<Group> {
    let mut keys = HashMap::new();
    let mut groups = Vec::new();
    for row in rows {
        let PlaylistRow::Track(i) = *row else {
            continue;
        };
        let (Some(t), Some(p)) = (info.get(i), paths.get(i)) else {
            continue;
        };
        let artist = if t.album_artist.is_empty() {
            &t.artist
        } else {
            &t.album_artist
        };
        let unknown = t.album.trim().is_empty();
        let key = (
            artist.as_str(),
            t.album.as_str(),
            if unknown { p.parent() } else { None },
        );
        let index = *keys.entry(key).or_insert_with(|| {
            groups.push(Group {
                name: if unknown {
                    p.parent().and_then(|d| d.file_name()).map_or_else(
                        || "Unknown album".into(),
                        |s| s.to_string_lossy().into_owned(),
                    )
                } else {
                    t.album.clone()
                },
                artist: if artist.is_empty() {
                    "Unknown artist".into()
                } else {
                    artist.clone()
                },
                indices: vec![],
            });
            groups.len() - 1
        });
        groups[index].indices.push(i);
    }
    for g in &mut groups {
        g.indices.sort_by_key(|&i| {
            (
                info[i].disc.unwrap_or(1),
                info[i].number.unwrap_or(u32::MAX),
            )
        });
    }
    groups
}

impl Grid {
    pub fn invalidate(&mut self) {
        self.cache = None;
        self.selected = None;
    }
    pub fn draw(
        &mut self,
        ui: &mut egui::Ui,
        lib: &Library,
        view: &PlaylistView,
        search: Option<&SearchResults>,
    ) -> Option<Action> {
        let thumbs = self
            .covers
            .get_or_insert_with(|| thumbnails::Cache::with_size(ui.ctx(), 224, 96));
        let list = lib.selected;
        let query = search.map_or("", |s| s.query.as_str());
        let paths = &lib.playlists[list].tracks;
        if self
            .cache
            .as_ref()
            .is_none_or(|c| c.list != list || c.query != query)
        {
            self.selected = None;
            self.cache = Some(Albums {
                list,
                query: query.to_owned(),
                groups: group(&view.tracks, search.map_or(&view.rows, |s| &s.rows), paths),
            });
        }
        let groups = &self.cache.as_ref()?.groups;
        let mut action = None;
        if let Some(g) = self.selected.and_then(|i| groups.get(i)) {
            ui.horizontal(|ui| {
                if ui.button("‹ Albums").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape))
                {
                    self.selected = None;
                }
                if ui.button("Play album").clicked() {
                    action = Some(Action::Play(g.indices.clone()));
                }
            });
            ui.add(egui::Label::new(RichText::new(&g.name).heading()).truncate())
                .on_hover_text(&g.name);
            ui.add(egui::Label::new(RichText::new(&g.artist).weak()).truncate())
                .on_hover_text(&g.artist);
            let height = ui.spacing().interact_size.y.max(31.);
            egui::ScrollArea::vertical()
                .id_salt(("album tracks", list, self.selected))
                .show_rows(ui, height, g.indices.len(), |ui, range| {
                    for n in range {
                        let i = g.indices[n];
                        let (Some(track), Some(path)) = (view.tracks.get(i), paths.get(i)) else {
                            continue;
                        };
                        let title = if track.title.is_empty() {
                            file_title(path)
                        } else {
                            track.title.clone()
                        };
                        let label =
                            format!("{:02}    {}", track.number.unwrap_or(n as u32 + 1), title);
                        let response = ui.add_sized(
                            [ui.available_width(), height],
                            egui::Button::new((label, egui::Atom::grow()))
                                .truncate()
                                .frame(false),
                        );
                        if response.double_clicked() {
                            action = Some(Action::Play(g.indices[n..].to_vec()));
                        }
                        response.context_menu(|ui| menu(ui, lib, &[i], &mut action));
                    }
                });
            return action;
        }
        ui.horizontal_wrapped(|ui| {
            ui.weak(format!("{} albums", groups.len()));
            for (i, name) in [(1, "Small"), (0, "Medium"), (2, "Large")] {
                ui.selectable_value(&mut self.size, i, name);
            }
        });
        let gap = ui.spacing().item_spacing.x;
        let width = (ui.available_width() - 12.).max(1.);
        let cols = ((width + gap) / ([156., 114., 210.][self.size] + gap))
            .floor()
            .max(1.) as usize;
        let edge = ((width + gap) / cols as f32 - gap).floor().clamp(1., 280.);
        let height = edge + ui.text_style_height(&egui::TextStyle::Body) * 2. + 17.;
        egui::ScrollArea::vertical()
            .id_salt(("albums", list))
            .show_rows(ui, height, groups.len().div_ceil(cols), |ui, range| {
                for row in range {
                    ui.horizontal(|ui| {
                        for (n, g) in groups.iter().enumerate().skip(row * cols).take(cols) {
                            let (rect, r) = ui.allocate_exact_size(
                                egui::vec2(edge, height),
                                egui::Sense::click(),
                            );
                            // show_rows includes a guard row. Keep its geometry but
                            // reserve decoding and painter work for visible cards.
                            if !ui.is_rect_visible(rect) {
                                continue;
                            }
                            let cover =
                                egui::Rect::from_min_size(rect.min, egui::Vec2::splat(edge));
                            let painter = ui.painter_at(rect);
                            let v = ui.visuals();
                            painter.rect_filled(cover, 7., v.window_fill);
                            if let Some(texture) = paths
                                .get(g.indices[0])
                                .and_then(|path| thumbs.get(ui.ctx(), path))
                            {
                                egui::Image::new((texture, cover.size()))
                                    .corner_radius(7.)
                                    .paint_at(ui, cover);
                            } else {
                                record_sleeve(&painter, cover, g, v);
                            }
                            let hover = super::navigation::hover(ui, &r);
                            if hover > 0. {
                                painter.rect_filled(
                                    cover,
                                    7.,
                                    egui::Color32::from_black_alpha((36. * hover) as u8),
                                );
                                painter.rect_stroke(
                                    cover,
                                    7.,
                                    egui::Stroke::new(
                                        1.5_f32,
                                        v.selection.stroke.color.gamma_multiply(hover),
                                    ),
                                    egui::StrokeKind::Inside,
                                );
                            }
                            let mut text = egui::Rect::from_min_max(
                                cover.left_bottom() + egui::vec2(0., 5.),
                                rect.max,
                            );
                            text.set_height((height - edge - 6.) / 2.);
                            playlist_text(ui, text, &g.name, egui::Align::Min, v.text_color());
                            playlist_text(
                                ui,
                                text.translate(egui::vec2(0., text.height())),
                                &g.artist,
                                egui::Align::Min,
                                v.weak_text_color(),
                            );
                            let play = egui::Rect::from_center_size(
                                cover.right_bottom() - egui::vec2(23., 23.),
                                egui::Vec2::splat(32.),
                            );
                            if hover > 0. {
                                let center = play.center() + egui::vec2(0., (1. - hover) * 6.);
                                let accent = v.selection.stroke.color;
                                let ink = if accent.intensity() > 0.57 {
                                    egui::Color32::BLACK
                                } else {
                                    egui::Color32::WHITE
                                };
                                painter.circle_filled(
                                    center,
                                    14. + 2. * hover,
                                    accent.gamma_multiply(hover),
                                );
                                painter.add(egui::Shape::convex_polygon(
                                    vec![
                                        center + egui::vec2(-4., -6.),
                                        center + egui::vec2(6., 0.),
                                        center + egui::vec2(-4., 6.),
                                    ],
                                    ink.gamma_multiply(hover),
                                    egui::Stroke::NONE,
                                ));
                            }
                            r.widget_info(|| {
                                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &g.name)
                            });
                            if r.clicked() {
                                if r.interact_pointer_pos().is_some_and(|p| play.contains(p)) {
                                    action = Some(Action::Play(g.indices.clone()));
                                } else {
                                    self.selected = Some(n);
                                }
                            }
                            r.on_hover_text(format!("{} · {}", g.name, g.artist))
                                .context_menu(|ui| menu(ui, lib, &g.indices, &mut action));
                        }
                    });
                }
            });
        action
    }
}
/// A deterministic record sleeve distinguishes albums without embedded covers.
fn record_sleeve(p: &egui::Painter, r: egui::Rect, g: &Group, v: &egui::Visuals) {
    let hash = g
        .name
        .bytes()
        .chain(g.artist.bytes())
        .fold(2166136261_u32, |h, b| {
            (h ^ u32::from(b)).wrapping_mul(16777619)
        });
    let hue = (hash % 360) as f32 / 360.;
    let label = egui::Color32::from(egui::ecolor::Hsva::new(hue, 0.44, 0.96, 1.));
    let edge = r.width();
    let center = r.center();
    p.rect_filled(r, 7., v.window_fill.lerp_to_gamma(label, 0.32));
    let black = egui::Color32::from_rgb(25, 26, 29);
    p.circle_filled(center, edge * 0.397, black);
    for groove in [0.195, 0.226, 0.264, 0.29, 0.341, 0.36, 0.38] {
        p.circle_stroke(
            center,
            edge * groove,
            egui::Stroke::new(1.0_f32, egui::Color32::from_white_alpha(21)),
        );
    }
    p.circle_filled(center, edge * 0.146, label);
    p.circle_filled(center, edge * 0.023, black);
}
fn menu(ui: &mut egui::Ui, lib: &Library, indices: &[usize], action: &mut Option<Action>) {
    super::navigation::menu(ui);
    if ui.button("Play").clicked() {
        *action = Some(Action::Play(indices.to_vec()));
        ui.close();
    }
    for (name, next) in [("Play next", true), ("Add to queue", false)] {
        if ui.button(name).clicked() {
            *action = Some(Action::Queue(indices.to_vec(), next));
            ui.close();
        }
    }
    ui.menu_button("Add to playlist", |ui| {
        for (i, p) in lib.playlists.iter().enumerate() {
            if p.smart_query.is_none()
                && !p.album_list
                && Some(i) != lib.favorites
                && p.watch_folder.is_none()
                && ui.button(&p.name).clicked()
            {
                *action = Some(Action::Add(indices.to_vec(), i));
                ui.close();
            }
        }
    });
}
#[test]
fn separate_artists_and_sort_discs() {
    let mut tracks = vec![TrackInfo::default(); 3];
    for t in &mut tracks {
        t.album = "Blue".into();
        t.album_artist = "Band".into();
    }
    tracks[0].disc = Some(2);
    tracks[1].album_artist = "Other".into();
    let groups = group(
        &tracks,
        &[
            PlaylistRow::Track(0),
            PlaylistRow::Track(1),
            PlaylistRow::Track(2),
            PlaylistRow::Track(7),
        ],
        &vec![PathBuf::new(); 3],
    );
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].indices, [2, 0]);
}

#[test]
fn grid_ten_thousand_albums() {
    use egui_kittest::{Harness, kittest::Queryable};
    let mut lib = Library::default();
    let dir = tempfile::tempdir().unwrap();
    lib.playlists[0].tracks = (0..10000)
        .map(|i| dir.path().join(format!("{i}.wav")))
        .collect();
    let view = PlaylistView::build(
        (0..10000)
            .map(|i| TrackInfo {
                album: format!("Sleeve {i:04}"),
                artist: "Test artist".into(),
                ..Default::default()
            })
            .collect(),
        Sort::Album,
        false,
    );
    let mut grid = Grid::default();
    let start = Instant::now();
    let mut harness = Harness::builder().with_size([960., 600.]).build_ui_state(
        |ui, position: &mut Option<f32>| {
            let id = ui.make_persistent_id(egui::Id::new(("albums", 0usize)));
            let mut state = egui::scroll_area::State::load(ui.ctx(), id).unwrap_or_default();
            if let Some(y) = position.take() {
                state.offset.y = y;
            }
            state.store(ui.ctx(), id);
            grid.draw(ui, &lib, &view, None);
        },
        None,
    );
    harness.run_steps(3);
    assert!(harness.query_by_label("Sleeve 0000").is_some());
    let first = start.elapsed();
    let mut times = vec![];
    for position in [35000., 92000., 10000., 155000., 1_000_000., 0.]
        .into_iter()
        .cycle()
        .take(60)
    {
        *harness.state_mut() = Some(position);
        let now = Instant::now();
        harness.step();
        if position == 1_000_000. {
            harness.step();
        }
        times.push(now.elapsed().as_micros());
        let visible = harness.query_all_by_label_contains("Sleeve ").count();
        assert!(
            (1..=40).contains(&visible),
            "visible={visible} at {position}"
        );
        if position == 0. {
            assert!(harness.query_by_label("Sleeve 0000").is_some());
        }
        if position == 1_000_000. {
            assert!(harness.query_by_label("Sleeve 9999").is_some());
        }
    }
    times.sort_unstable();
    println!(
        "Grid setup {first:?}, 60 jumps in us: median {} p95 {} max {}",
        times[30], times[56], times[59]
    );
}
