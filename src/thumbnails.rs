use eframe::egui::{ColorImage, Context, TextureHandle, TextureId, TextureOptions};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::mpsc,
};

pub struct Cache {
    jobs: mpsc::SyncSender<(u64, PathBuf)>,
    results: mpsc::Receiver<(u64, PathBuf, Option<ColorImage>)>,
    generation: u64,
    pending: HashSet<PathBuf>,
    images: HashMap<PathBuf, Option<TextureHandle>>,
    order: VecDeque<PathBuf>,
}

impl Cache {
    pub fn new(ctx: &Context) -> Self {
        let (jobs, input) = mpsc::sync_channel::<(u64, PathBuf)>(32);
        let (output, results) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            for (generation, path) in input {
                let image = thumbnail(&path);
                if output.send((generation, path, image)).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
        Self {
            jobs,
            results,
            generation: 0,
            pending: Default::default(),
            images: Default::default(),
            order: Default::default(),
        }
    }

    /// Drop cached covers after tags or artwork changed on disk. In-flight jobs
    /// from the old generation are ignored so they cannot restore a stale image.
    pub fn invalidate_all(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.pending.clear();
        self.images.clear();
        self.order.clear();
    }

    pub fn get(&mut self, ctx: &Context, path: &Path) -> Option<TextureId> {
        while let Ok((generation, path, image)) = self.results.try_recv() {
            self.pending.remove(&path);
            if generation != self.generation {
                continue;
            }
            if self.order.len() >= 256
                && let Some(old) = self.order.pop_front()
            {
                self.images.remove(&old);
            }
            self.order.push_back(path.clone());
            self.images.insert(
                path,
                image.map(|img| ctx.load_texture("playlist cover", img, TextureOptions::LINEAR)),
            );
        }
        if let Some(img) = self.images.get(path) {
            return img.as_ref().map(TextureHandle::id);
        }
        if !self.pending.contains(path)
            && self
                .jobs
                .try_send((self.generation, path.to_owned()))
                .is_ok()
        {
            self.pending.insert(path.to_owned());
        }
        None
    }
}

pub(crate) fn thumbnail(path: &Path) -> Option<ColorImage> {
    let bytes = crate::library::Media::read(path).cover?;
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(96 * 1024 * 1024);
    reader.limits(limits);
    let image = square_thumbnail(reader.decode().ok()?, 48);
    Some(ColorImage::from_rgba_unmultiplied([48, 48], image.as_raw()))
}

/// Shrinks the centered square of the cover with `imageops::thumbnail`, which
/// averages pixel blocks. It reads the square through a view instead of
/// copying it, and keeps the decoded RGB buffer (JPEG covers decode to RGB).
/// For a 48 px row icon this looks the same as the former triangle-filter
/// resize and is much cheaper on large covers (docs/BENCHMARK-REPORT.md).
fn square_thumbnail(image: image::DynamicImage, edge: u32) -> image::RgbaImage {
    use image::GenericImageView;
    let side = image.width().min(image.height());
    let x = (image.width() - side) / 2;
    let y = (image.height() - side) / 2;
    if image.color().has_alpha() {
        let rgba = image.into_rgba8();
        image::imageops::thumbnail(&*rgba.view(x, y, side, side), edge, edge)
    } else {
        let rgb = image.into_rgb8();
        let small = image::imageops::thumbnail(&*rgb.view(x, y, side, side), edge, edge);
        image::DynamicImage::ImageRgb8(small).into_rgba8()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_are_center_cropped_to_a_square_thumbnail() {
        // Left third red, middle green, right third blue: a wide cover must
        // keep the middle, as the previous resize-to-fill did.
        let wide = image::RgbaImage::from_fn(300, 100, |x, _| match x / 100 {
            0 => image::Rgba([255, 0, 0, 255]),
            1 => image::Rgba([0, 255, 0, 255]),
            _ => image::Rgba([0, 0, 255, 255]),
        });
        let thumb = square_thumbnail(image::DynamicImage::ImageRgba8(wide), 48);
        assert_eq!(thumb.dimensions(), (48, 48));
        assert_eq!(thumb.get_pixel(24, 24).0, [0, 255, 0, 255]);
        let tall = image::RgbaImage::from_pixel(10, 400, image::Rgba([9, 9, 9, 255]));
        let thumb = square_thumbnail(image::DynamicImage::ImageRgba8(tall), 48);
        assert_eq!(thumb.dimensions(), (48, 48));
    }
}
