//! Playlist artwork stays out of playback and indexing workers.
use crate::{Playlist, PlaylistView, TrackInfo, background, library::Media, theme, thumbnails};
use eframe::egui::{self, Color32, ColorImage, Context, TextureHandle};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::Duration,
};

#[derive(Default, Clone, Serialize, Deserialize, PartialEq, Eq, Debug)]
pub enum Choice {
    #[default]
    Auto,
    // Menu action, resolved to a file before saving the playlist.
    #[serde(skip)]
    Generate,
    // Keep the old on-disk value for profiles that already removed artwork.
    #[serde(rename = "Hidden")]
    Placeholder,
    File(PathBuf),
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub header: bool,
    pub size: u8,
    pub accent: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            header: true,
            size: 30,
            accent: false,
        }
    }
}
#[derive(Default, Clone)]
pub struct Summary {
    paths: Arc<[PathBuf]>,
    pub duration: Duration,
    pub known: usize,
}
impl Summary {
    pub fn build(tracks: &[TrackInfo], paths: &[PathBuf]) -> Self {
        let mut result = Self::default();
        let mut albums = HashSet::new();
        let mut candidates = Vec::new();
        for (i, t) in tracks.iter().enumerate() {
            if let Some(d) = t.duration {
                result.duration = result.duration.saturating_add(d);
                result.known += 1;
            }
            if candidates.len() < 12
                && !t.missing
                && let Some(path) = paths.get(i)
                && (t.album.is_empty() || albums.insert((&t.album_artist, &t.album)))
                && !crate::stream::is_stream(path)
            {
                candidates.push(path.clone());
            }
        }
        result.paths = candidates.into();
        result
    }
}
#[derive(Hash, PartialEq, Eq, Clone)]
enum Source {
    File(PathBuf),
    Albums(Arc<[PathBuf]>),
}
fn collage(tiles: &[ColorImage]) -> Option<ColorImage> {
    let first = tiles.first()?;
    if tiles.len() < 4 {
        return Some(first.clone());
    }
    let mut output = ColorImage::filled([128, 128], Color32::TRANSPARENT);
    for (i, tile) in tiles.iter().take(4).enumerate() {
        for y in 0..64 {
            for x in 0..64 {
                output[(i % 2 * 64 + x, i / 2 * 64 + y)] = tile[(x * 2, y * 2)];
            }
        }
    }
    Some(output)
}
fn load(source: &Source) -> Option<ColorImage> {
    match source {
        Source::File(p) => {
            use std::io::Read;
            let mut bytes = Vec::new();
            std::fs::File::open(p)
                .ok()?
                .take(32 * 1024 * 1024 + 1)
                .read_to_end(&mut bytes)
                .ok()?;
            if bytes.len() > 32 * 1024 * 1024 {
                return None;
            }
            thumbnails::decode_thumbnail(&bytes, 128)
        }
        Source::Albums(paths) => {
            let mut tiles = Vec::new();
            for path in paths.iter() {
                if let Some(bytes) = Media::read(path).cover
                    && let Some(tile) = thumbnails::decode_thumbnail(&bytes, 128)
                    && !tiles.contains(&tile)
                {
                    tiles.push(tile);
                    if tiles.len() == 4 {
                        break;
                    }
                }
            }
            collage(&tiles)
        }
    }
}
type Accent = [u8; 3];
type Loaded = Option<(ColorImage, Option<Accent>)>;
type Cached = Option<(TextureHandle, Option<Accent>)>;
struct Worker {
    generation: Arc<AtomicU64>,
    send: mpsc::SyncSender<(u64, Source)>,
    recv: mpsc::Receiver<(u64, Source, Loaded)>,
}
impl Worker {
    fn new(ctx: Context) -> Self {
        let (send, jobs) = mpsc::sync_channel(16);
        let (output, recv) = mpsc::channel();
        let generation = Arc::new(AtomicU64::new(0));
        let current = generation.clone();
        std::thread::spawn(move || {
            for (epoch, src) in jobs {
                if current.load(Ordering::Relaxed) != epoch {
                    ctx.request_repaint();
                    continue;
                }
                let loaded = load(&src).map(|img| {
                    let rgba = image::RgbaImage::from_fn(128, 128, |x, y| {
                        image::Rgba(img[(x as usize, y as usize)].to_srgba_unmultiplied())
                    });
                    (img, theme::sample_accent(&rgba))
                });
                if output.send((epoch, src, loaded)).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
        Self {
            generation,
            send,
            recv,
        }
    }
}
#[derive(Default)]
pub struct Cache {
    // Capture the source color before deriving a playlist accent to avoid feedback.
    pub theme_accent: Accent,
    worker: Option<Worker>,
    pending: HashSet<Source>,
    images: HashMap<Source, Cached>,
    order: VecDeque<Source>,

    pub drop_path: Option<PathBuf>,
    mosaics: HashMap<crate::TrackId, MosaicJob>,
}
impl Cache {
    pub fn clear(&mut self) {
        // Keep one worker even if edits arrive while a slow disk read is still in flight.
        if let Some(worker) = &self.worker {
            worker.generation.fetch_add(1, Ordering::Relaxed);
        }
        self.images.clear();
        self.pending.clear();
        self.order.clear();
    }
    pub fn accent(
        &mut self,
        ctx: &Context,
        p: &Playlist,
        view: Option<&PlaylistView>,
        fav: bool,
    ) -> Option<Accent> {
        if let Some(key) = source(p, view, fav) {
            match self.get(ctx, key) {
                Some(Some((_, color))) => return *color,
                None => return None,
                _ => {}
            }
        }
        Some(fallback(&p.name, fav, self.theme_accent))
    }
    fn get(&mut self, ctx: &Context, key: Source) -> Option<&Cached> {
        let w = self.worker.get_or_insert_with(|| Worker::new(ctx.clone()));
        let epoch = w.generation.load(Ordering::Relaxed);
        while let Ok((ticket, k, value)) = w.recv.try_recv() {
            if ticket != epoch {
                continue;
            }
            self.pending.remove(&k);
            if self.order.len() >= 128
                && let Some(old) = self.order.pop_front()
            {
                self.images.remove(&old);
            }
            self.order.push_back(k.clone());
            self.images.insert(
                k,
                value.map(|(img, a)| {
                    (
                        ctx.load_texture("playlist artwork", img, Default::default()),
                        a,
                    )
                }),
            );
        }
        if !self.images.contains_key(&key)
            && !self.pending.contains(&key)
            && w.send.try_send((epoch, key.clone())).is_ok()
        {
            self.pending.insert(key.clone());
        }
        self.images.get(&key)
    }
    pub fn paint(
        &mut self,
        ui: &egui::Ui,
        rect: egui::Rect,
        p: &Playlist,
        view: Option<&PlaylistView>,
        fav: bool,
    ) {
        if !ui.is_rect_visible(rect) {
            return;
        }

        let mut drawn = false;
        let mut failed = false;
        let src = source(p, view, fav);
        if let Some(src) = src
            && let Some(value) = self.get(ui.ctx(), src)
        {
            if let Some((tex, _)) = value {
                egui::Image::new(tex).corner_radius(5.).paint_at(ui, rect);

                drawn = true;
            } else {
                failed = matches!(p.cover, Choice::File(_));
            }
        }
        if !drawn {
            placeholder(
                &ui.painter_at(rect),
                rect,
                p,
                fav,
                failed,
                self.theme_accent,
            );
        }
    }
    pub fn dropped(&mut self, r: &egui::Response) -> Option<Choice> {
        if r.contains_pointer() {
            return self.drop_path.take().map(Choice::File);
        }
        None
    }
}
pub fn menu(ui: &mut egui::Ui) -> Option<Choice> {
    if crate::ui::navigation::action(ui, "Change cover…", "Cover").clicked() {
        ui.close();
        return rfd::FileDialog::new()
            .add_filter("Artwork", background::EXTENSIONS)
            .pick_file()
            .map(Choice::File);
    }
    if crate::ui::navigation::action(ui, "Remove cover", "Remove").clicked() {
        ui.close();
        return Some(Choice::Placeholder);
    }
    if crate::ui::navigation::action(ui, "Generate cover", "Cover")
        .on_hover_text("Shuffle 4 covers from this playlist into a 2 × 2 grid")
        .clicked()
    {
        ui.close();
        return Some(Choice::Generate);
    }
    None
}
const SIDE: usize = 2;
const TILE: usize = 512 / SIDE;
struct MosaicJob {
    result: mpsc::Receiver<Result<tempfile::NamedTempFile, String>>,
    _alive: Arc<()>,
}
fn mosaic(tiles: &[ColorImage]) -> Option<image::RgbaImage> {
    if tiles.is_empty() {
        return None;
    }
    let edge = (SIDE * TILE) as u32;
    Some(image::RgbaImage::from_fn(edge, edge, |x, y| {
        let (x, y) = (x as usize, y as usize);
        let row = y / TILE;
        // Offset repeated rows when the number of images divides the grid width.
        let shift = if tiles.len() < SIDE * SIDE && SIDE.is_multiple_of(tiles.len()) {
            row
        } else {
            0
        };
        let tile = &tiles[(row * SIDE + x / TILE + shift) % tiles.len()];
        image::Rgba(tile[(x % TILE, y % TILE)].to_srgba_unmultiplied())
    }))
}
fn generate(
    mut paths: Vec<PathBuf>,
    dir: PathBuf,
    alive: std::sync::Weak<()>,
) -> Result<tempfile::NamedTempFile, String> {
    use rand::seq::SliceRandom;
    paths.shuffle(&mut rand::rng());
    let mut decoder = thumbnails::ThumbnailDecoder::for_playlist(TILE as u32);
    let mut tiles = Vec::new();
    let mut seen = HashSet::new();
    for path in &paths {
        if alive.strong_count() == 0 {
            return Err("Cancelled".into());
        }
        if seen.insert(path)
            && let Some(tile) = decoder.read(path)
            && !tiles.contains(&tile)
        {
            tiles.push(tile);
            if tiles.len() == SIDE * SIDE {
                break;
            }
        }
    }
    let image = mosaic(&tiles).ok_or("No usable artwork found in this playlist.")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut file = tempfile::Builder::new()
        .prefix("mix-")
        .suffix(".png")
        .tempfile_in(dir)
        .map_err(|e| e.to_string())?;
    image
        .write_to(file.as_file_mut(), image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(file)
}
const GENERATING_COVER: &str = "Generating playlist cover…";

impl crate::Player {
    fn clear_finished_cover_notice(&mut self) {
        if self.playlist_art.mosaics.is_empty() && self.status == GENERATING_COVER {
            self.status.clear();
        }
    }

    pub(crate) fn finish_mosaics(&mut self, ctx: &Context) {
        if self.playlist_art.mosaics.is_empty() {
            return;
        }
        let mut finished = vec![];
        self.playlist_art.mosaics.retain(|id, job| {
            if self.library.locate(*id).is_none() {
                return false;
            }
            match job.result.try_recv() {
                Ok(result) => finished.push((*id, result)),
                Err(mpsc::TryRecvError::Disconnected) => {
                    finished.push((*id, Err("Cover generation failed.".into())))
                }
                Err(mpsc::TryRecvError::Empty) => return true,
            }
            false
        });
        if !self.playlist_art.mosaics.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        self.clear_finished_cover_notice();
        for (id, result) in finished {
            let Some((index, _)) = self.library.locate(id) else {
                continue;
            };
            match result.and_then(|file| file.keep().map_err(|e| e.to_string())) {
                Ok((_, path)) => self.change_art(index, Choice::File(path)),
                Err(e) => self.show_notice(e),
            }
        }
    }
    pub fn change_art(&mut self, index: usize, choice: Choice) {
        if index >= self.library.playlists.len() {
            return;
        };
        self.playlist_art.mosaics.retain(|id, _| {
            !self
                .library
                .locate(*id)
                .is_some_and(|(list, _)| list == index)
        });
        self.clear_finished_cover_notice();
        if choice == Choice::Generate {
            let p = &self.library.playlists[index];
            let Some(&id) = p.ids.first() else {
                self.show_notice("Add tracks before generating a cover.");
                return;
            };
            let paths = p.tracks.clone();
            let dir = self.library_path.with_file_name("playlist-covers");
            let (send, result) = mpsc::channel();
            let alive = Arc::new(());
            let token = Arc::downgrade(&alive);
            std::thread::spawn(move || {
                let _ = send.send(generate(paths, dir, token));
            });
            self.playlist_art.mosaics.insert(
                id,
                MosaicJob {
                    result,
                    _alive: alive,
                },
            );
            self.show_notice(GENERATING_COVER);
            return;
        }
        if let Some(p) = self.library.playlists.get_mut(index) {
            let refresh = p.cover == choice || matches!(choice, Choice::File(_));
            p.cover = choice;
            if refresh {
                self.playlist_art.clear();
            }
            self.save();
        }
    }
}
// Rasterize the two lobes and the tip as a single silhouette. Sampling
// coverage at device resolution avoids seams between overlapping primitives.
fn heart_mask(size: usize) -> ColorImage {
    let mut image = ColorImage::filled([size, size], Color32::TRANSPARENT);
    let scale = 2.0 / (size * 8) as f32;
    for y in 0..size {
        for x in 0..size.div_ceil(2) {
            let mut covered = 0u32;
            for dy in 0..8 {
                let v = (y * 8 + dy) as f32 * scale + scale * 0.5 - 1.;
                for dx in 0..8 {
                    let u = (1. - ((x * 8 + dx) as f32 + 0.5) * scale).abs();
                    let inside = if v < 0.07 {
                        (u - 0.39).powi(2) + (v + 0.32).powi(2) <= 0.3042
                    } else {
                        u + v <= 0.85
                    };
                    covered += u32::from(inside);
                }
            }
            let color = Color32::from_white_alpha(((covered * 255 + 32) / 64) as u8);
            image[(x, y)] = color;
            image[(size - 1 - x, y)] = color;
        }
    }
    image
}

pub(crate) fn favorite_button(selected: bool, side: f32) -> impl egui::Widget {
    move |ui: &mut egui::Ui| {
        let (rect, response) =
            ui.allocate_exact_size(egui::Vec2::splat(side + 8.), egui::Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::Button,
                ui.is_enabled(),
                selected,
                if selected {
                    "Remove from favorites"
                } else {
                    "Add to favorites"
                },
            )
        });
        if ui.is_rect_visible(rect) {
            let painter = ui.painter();
            let scale = painter.pixels_per_point();
            // Keep the full click target. Only shrink the transport and mini-player glyphs.
            let glyph = if side >= 16. { side - 2. } else { side };
            let pixels = (glyph * scale).round().clamp(10., 128.) as usize;
            let id = egui::Id::new(("track heart", pixels, selected));
            let mask = ui
                .ctx()
                .data_mut(|d| d.get_temp::<TextureHandle>(id))
                .unwrap_or_else(|| {
                    let mut image = heart_mask(pixels);
                    if !selected {
                        let inset = (pixels / 10).max(1);
                        let inner = heart_mask(pixels - 2 * inset);
                        for y in 0..inner.height() {
                            for x in 0..inner.width() {
                                let pos = (x + inset, y + inset);
                                image[pos] = Color32::from_white_alpha(
                                    image[pos].a().saturating_sub(inner[(x, y)].a()),
                                );
                            }
                        }
                    }
                    let mask =
                        ui.ctx()
                            .load_texture("track heart", image, egui::TextureOptions::LINEAR);
                    ui.ctx().data_mut(|d| d.insert_temp(id, mask.clone()));
                    mask
                });
            let size = egui::Vec2::splat(pixels as f32 / scale);
            let at = ((rect.center() - size * 0.5).to_vec2() * scale).round() / scale;
            let color = if selected {
                Color32::from_rgb(255, 96, 128)
            } else if response.hovered() {
                ui.visuals().strong_text_color()
            } else {
                ui.visuals().text_color()
            };
            painter.image(
                mask.id(),
                egui::Rect::from_min_size(at.to_pos2(), size),
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                color,
            );
        }
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    }
}
/// Draw at the actual tile size without instantiating a fallback font at each size.
fn placeholder(
    painter: &egui::Painter,
    r: egui::Rect,
    p: &Playlist,
    fav: bool,
    failed: bool,
    accent: Accent,
) {
    let [red, green, blue] = fallback(&p.name, fav, accent);
    let base = Color32::from_rgb(red, green, blue);
    let side = r.width();
    let radius = (side * 0.19).min(9.);
    if fav {
        painter.rect_filled(r, radius, base.lerp_to_gamma(Color32::BLACK, 0.12));
    } else {
        let mut mesh = egui::Mesh::default();
        let inner = r.shrink(radius);
        let stops = [
            inner.right_bottom(),
            inner.left_bottom(),
            inner.left_top(),
            inner.right_top(),
        ];
        let top = base.lerp_to_gamma(Color32::WHITE, 0.12);
        let bottom = base.lerp_to_gamma(Color32::BLACK, 0.36);
        for (corner, center) in stops.into_iter().enumerate() {
            for n in 0..=4 {
                let angle = (corner as f32 + n as f32 / 4.) * std::f32::consts::FRAC_PI_2;
                let point = center + egui::Vec2::angled(angle) * radius;
                let t = ((point.y - r.top()) * 0.8 + (point.x - r.left()) * 0.2) / side;
                mesh.colored_vertex(point, top.lerp_to_gamma(bottom, t));
            }
        }
        for i in 2..mesh.vertices.len() as u32 {
            mesh.add_triangle(0, i - 1, i);
        }
        painter.add(egui::Shape::mesh(mesh));
    }
    let at = |x, y| r.center() + egui::vec2(x, y) * side;
    let ink = Color32::WHITE;
    let stroke = egui::Stroke::new((side * 0.053).max(1.), ink);
    if failed {
        painter.line_segment([at(0., -0.21), at(0., 0.055)], stroke);
        painter.circle_filled(at(0., 0.18), side * 0.036, ink);
    } else if fav {
        let pixels = (side * painter.pixels_per_point() * 0.62)
            .round()
            .clamp(10., 128.) as usize;
        let id = egui::Id::new(("favorite mask", pixels));
        let mask = painter
            .ctx()
            .data_mut(|d| d.get_temp::<egui::TextureHandle>(id))
            .unwrap_or_else(|| {
                let handle = painter.ctx().load_texture(
                    "favorite",
                    heart_mask(pixels),
                    egui::TextureOptions::LINEAR,
                );
                painter
                    .ctx()
                    .data_mut(|d| d.insert_temp(id, handle.clone()));
                handle
            });
        let unit = painter.pixels_per_point();
        let size = egui::Vec2::splat(pixels as f32 / unit);
        let origin = ((r.center() - size * 0.5).to_vec2() * unit).round() / unit;
        painter.image(
            mask.id(),
            egui::Rect::from_min_size(origin.to_pos2(), size),
            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
            ink,
        );
    } else if p.smart_query.is_some() {
        for (x, y, k) in [(-0.05, 0.035, 0.22), (0.155, -0.16, 0.088)] {
            painter.add(egui::Shape::convex_polygon(
                vec![
                    at(x - k, y),
                    at(x, y + k * 0.34),
                    at(x + k, y),
                    at(x, y - k * 0.34),
                ],
                ink,
                egui::Stroke::NONE,
            ));
            painter.add(egui::Shape::convex_polygon(
                vec![
                    at(x, y - k),
                    at(x + k * 0.34, y),
                    at(x, y + k),
                    at(x - k * 0.34, y),
                ],
                ink,
                egui::Stroke::NONE,
            ));
        }
    } else {
        painter.add(egui::Shape::convex_polygon(
            vec![
                at(-0.125, -0.16),
                at(0.185, -0.225),
                at(0.185, -0.14),
                at(-0.125, -0.075),
            ],
            ink,
            egui::Stroke::NONE,
        ));
        for (x, y) in [(-0.1, 0.15), (0.16, 0.095)] {
            painter.line_segment([at(x, y - 0.31), at(x, y)], stroke);
            painter.circle_filled(at(x - 0.05, y), side * 0.078, ink);
        }
    }
}
fn source(p: &Playlist, view: Option<&PlaylistView>, fav: bool) -> Option<Source> {
    match &p.cover {
        Choice::File(path) => Some(Source::File(path.clone())),
        Choice::Auto if !fav && p.smart_query.is_none() => view
            .filter(|v| !v.art.paths.is_empty())
            .map(|v| Source::Albums(v.art.paths.clone())),
        _ => None,
    }
}
fn fallback(name: &str, fav: bool, [r, g, b]: Accent) -> Accent {
    // Spread adjacent names (Mix 1, Mix 2, …) across the palette. Reordering
    // or loading artwork in another playlist must not change this tile.
    let hash = name.bytes().fold(0x811c9dc5u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x01000193)
    });
    let mut hsv = egui::ecolor::HsvaGamma::from(Color32::from_rgb(r, g, b));
    let phase = (hash.wrapping_mul(0x9e3779b9) as f64 / 4294967296.0) as f32;
    if fav {
        hsv.v = 0.67;
        hsv.s = hsv.s.clamp(0.35, 0.8);
    } else {
        let offset = if phase < 0.5 { -1.0 } else { 1.0 } * (0.04 + (phase - 0.5).abs() * 0.51);
        hsv.h = (hsv.h + offset).rem_euclid(1.);
        hsv.s = (hsv.s * 0.64 + 0.22 + ((hash >> 8) % 4) as f32 * 0.05).clamp(0.32, 0.8);
        hsv.v = 0.44 + (hash % 5) as f32 * 0.06;
    }
    let color = Color32::from(hsv);
    [color.r(), color.g(), color.b()]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn small_hearts_have_symmetric_antialiased_edges() {
        for n in [12, 13, 16, 24, 40] {
            let mask = heart_mask(n);
            assert!(mask.pixels.iter().any(|c| (1..255).contains(&c.a())));
            assert_eq!(mask[(n / 2, n / 2)].a(), 255);
            for row in mask.pixels.chunks_exact(n) {
                assert!(row.iter().eq(row.iter().rev()));
            }
        }
    }
    #[test]
    fn fallback_colors_follow_theme_and_distinguish_neighboring_playlists() {
        let blue = [76, 136, 212];
        let rose = [212, 76, 136];
        let colors: HashSet<_> = (0..12)
            .map(|i| fallback(&format!("Mix {i}"), false, blue))
            .collect();
        assert_eq!(colors.len(), 12);
        assert_ne!(fallback("Mix", false, blue), fallback("Mix", false, rose));
        assert_ne!(
            fallback("Favorites", true, blue),
            fallback("Favorites", true, rose)
        );
        assert_eq!(
            fallback("Favorites", true, blue),
            fallback("Liked", true, blue)
        );
    }
    #[test]
    fn candidates_skip_duplicate_albums_and_missing_files() {
        let tracks: Vec<_> = ["one", "one", "two", "three"]
            .into_iter()
            .map(|album| TrackInfo {
                album: album.into(),
                missing: album == "two",
                duration: Some(Duration::from_secs(31)),
                ..Default::default()
            })
            .collect();
        let paths: Vec<_> = ["a.wav", "b.wav", "c.wav", "d.wav"]
            .into_iter()
            .map(PathBuf::from)
            .collect();
        let summary = Summary::build(&tracks, &paths);
        assert_eq!(summary.duration, Duration::from_secs(124));
        assert_eq!(&*summary.paths, &[paths[0].clone(), paths[3].clone()]);
    }
    #[test]
    fn loads_local_art_and_rejects_bad_files() {
        let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/icon.png");
        assert_eq!(load(&Source::File(p)).unwrap().size, [128, 128]);
        assert!(load(&Source::File("Cargo.toml".into())).is_none());
    }
    #[test]
    fn invalidation_reuses_the_worker_and_rejects_stale_results() {
        let ctx = Context::default();
        let (send, _jobs) = mpsc::sync_channel(2);
        let (output, recv) = mpsc::channel();
        let generation = Arc::new(AtomicU64::new(0));
        let mut cache = Cache {
            worker: Some(Worker {
                generation: generation.clone(),
                send,
                recv,
            }),
            ..Default::default()
        };
        let key = Source::File("changed.png".into());
        cache.clear();
        assert_eq!(generation.load(Ordering::Relaxed), 1);
        output.send((0, key.clone(), None)).unwrap();
        assert!(cache.get(&ctx, key.clone()).is_none());
        output.send((1, key.clone(), None)).unwrap();
        assert!(matches!(cache.get(&ctx, key), Some(None)));
    }
    #[test]
    fn mosaic_fills_four_squares_and_reuses_scarce_art() {
        let tiles: Vec<_> = (0..4)
            .map(|i| ColorImage::filled([256, 256], Color32::from_rgb(i, 20, 30)))
            .collect();
        let image = mosaic(&tiles).unwrap();
        assert_eq!(image.dimensions(), (512, 512));
        for y in 0..512 {
            for x in 0..512 {
                assert_eq!(image[(x, y)][0], (y / 256 * 2 + x / 256) as u8);
            }
        }
        let pair = mosaic(&tiles[..2]).unwrap();
        assert_ne!(pair[(0, 0)], pair[(0, 256)]);
        assert!(mosaic(&[]).is_none());
    }
    #[test]
    fn distinct_quadrants() {
        let tiles: Vec<_> = [Color32::RED, Color32::GREEN, Color32::BLUE, Color32::WHITE]
            .into_iter()
            .map(|c| ColorImage::filled([128, 128], c))
            .collect();
        let image = collage(&tiles).unwrap();
        for (i, t) in tiles.iter().enumerate() {
            assert_eq!(image[(i % 2 * 64, i / 2 * 64)], t[(0, 0)]);
        }
        assert_eq!(collage(&tiles[..2]).unwrap(), tiles[0]);
        assert!(collage(&[]).is_none());
    }
    #[test]
    fn removed_art_restores_the_theme_tile() {
        let p: Playlist =
            serde_json::from_str(r#"{"name":"Mix","tracks":[],"cover":"Hidden"}"#).unwrap();
        assert_eq!(p.cover, Choice::Placeholder);
        assert!(source(&p, None, false).is_none());
        let mut cache = Cache::default();
        assert_eq!(
            cache.accent(&Context::default(), &p, None, false),
            Some(fallback("Mix", false, cache.theme_accent))
        );
        assert_eq!(serde_json::to_string(&p.cover).unwrap(), r#""Hidden""#);
    }
    #[test]
    fn legacy_and_custom() {
        let mut p: Playlist = serde_json::from_str(r#"{"name":"old","tracks":[]}"#).unwrap();
        assert_eq!(p.cover, Choice::Auto);
        p.cover = Choice::File("test.png".into());
        assert_eq!(
            serde_json::from_slice::<Playlist>(&serde_json::to_vec(&p).unwrap())
                .unwrap()
                .cover,
            p.cover
        );
    }
}
