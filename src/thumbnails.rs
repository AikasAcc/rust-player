use eframe::egui::{ColorImage, Context, TextureHandle, TextureId, TextureOptions};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
};

pub struct Cache {
    jobs: mpsc::SyncSender<(u64, PathBuf)>,
    results: mpsc::Receiver<(u64, PathBuf, Option<ColorImage>)>,
    generation: Arc<AtomicU64>,
    capacity: usize,
    pending: HashSet<PathBuf>,
    images: HashMap<PathBuf, Option<TextureHandle>>,
    order: VecDeque<PathBuf>,
    accents: HashMap<PathBuf, [u8; 3]>,
}

impl Cache {
    pub fn new(ctx: &Context) -> Self {
        Self::with_size(ctx, 48, 256)
    }

    pub(crate) fn with_size(ctx: &Context, edge: u32, capacity: usize) -> Self {
        Self::with_workers(ctx, edge, capacity, 1)
    }
    pub(crate) fn with_workers(ctx: &Context, edge: u32, capacity: usize, workers: usize) -> Self {
        let (jobs, input) = mpsc::sync_channel::<(u64, PathBuf)>(32);
        let input = Arc::new(std::sync::Mutex::new(input));
        let (output, results) = mpsc::channel();
        let generation = Arc::new(AtomicU64::new(0));
        for _ in 0..workers {
            let input = input.clone();
            let output = output.clone();
            let ctx = ctx.clone();
            let current = generation.clone();
            std::thread::spawn(move || {
                let mut decoder = ThumbnailDecoder {
                    edge: Some(edge),
                    last: None,
                };
                loop {
                    let Ok(receiver) = input.lock() else { break };
                    let (generation, path) = if decoder.last.is_some() {
                        match receiver.recv_timeout(std::time::Duration::from_secs(8)) {
                            Ok(job) => job,
                            Err(mpsc::RecvTimeoutError::Timeout) => {
                                decoder.last = None;
                                continue;
                            }
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        }
                    } else {
                        let Ok(job) = receiver.recv() else { break };

                        job
                    };
                    drop(receiver);
                    if generation != current.load(Ordering::Relaxed) {
                        continue;
                    }

                    let image = decoder.read(&path);
                    if output.send((generation, path, image)).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            });
        }
        Self {
            capacity,
            jobs,
            results,
            generation,
            pending: Default::default(),
            images: Default::default(),
            order: Default::default(),
            accents: Default::default(),
        }
    }

    /// Drop cached covers after tags or artwork changed on disk. In-flight jobs
    /// from the old generation are ignored so they cannot restore a stale image.
    pub fn invalidate_all(&mut self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
        self.pending.clear();
        self.images.clear();
        self.order.clear();
        self.accents.clear();
    }

    pub(crate) fn accent(&self, path: &Path) -> Option<[u8; 3]> {
        self.accents.get(path).copied()
    }
    pub fn get(&mut self, ctx: &Context, path: &Path) -> Option<TextureId> {
        while let Ok((generation, path, image)) = self.results.try_recv() {
            if generation != self.generation.load(Ordering::Relaxed) {
                continue;
            }
            self.pending.remove(&path);
            if self.order.len() >= self.capacity
                && let Some(old) = self.order.pop_front()
            {
                self.images.remove(&old);
                self.accents.remove(&old);
            }
            if let Some(img) = image.as_ref()
                && img.width() >= 128
                && img.height() >= 128
            {
                let mut sample = image::RgbaImage::new(16, 16);
                for (x, y, pixel) in sample.enumerate_pixels_mut() {
                    *pixel = image::Rgba(
                        img[(
                            (x as usize * 2 + 1) * img.width() / 32,
                            (y as usize * 2 + 1) * img.height() / 32,
                        )]
                            .to_array(),
                    );
                }
                if let Some(rgb) = crate::theme::sample_accent(&sample) {
                    self.accents.insert(path.clone(), rgb);
                }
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
                .try_send((self.generation.load(Ordering::Relaxed), path.to_owned()))
                .is_ok()
        {
            self.pending.insert(path.to_owned());
        }
        None
    }
}

/// Adjacent tracks often contain identical compressed art. Compare the bytes
/// so two different covers in the same folder can never share the wrong image.
#[derive(Default)]
pub(crate) struct ThumbnailDecoder {
    edge: Option<u32>,
    last: Option<(Vec<u8>, ColorImage)>,
}

impl ThumbnailDecoder {
    pub(crate) fn for_playlist(edge: u32) -> Self {
        Self {
            edge: Some(edge),
            last: None,
        }
    }
    pub(crate) fn read(&mut self, path: &Path) -> Option<ColorImage> {
        if crate::services::unavailable(path) {
            return self.decode(crate::services::art_bytes(path)?);
        }
        self.decode(
            crate::library::Media::read(path)
                .cover
                .or_else(|| crate::jellyfin::cover(path, self.edge.unwrap_or(48).max(128)))?,
        )
    }

    fn decode(&mut self, bytes: Vec<u8>) -> Option<ColorImage> {
        if let Some((previous, image)) = &self.last
            && *previous == bytes
        {
            return Some(image.clone());
        }
        let image = decode_thumbnail(&bytes, self.edge.unwrap_or(48))?;
        self.last = (bytes.capacity() <= 4 * 1024 * 1024).then(|| (bytes, image.clone()));
        Some(image)
    }
}

pub(crate) fn decode_thumbnail(bytes: &[u8], edge: u32) -> Option<ColorImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(96 * 1024 * 1024);
    reader.limits(limits);
    let image = square_thumbnail(reader.decode().ok()?, edge);
    Some(ColorImage::from_rgba_unmultiplied(
        [edge as usize, edge as usize],
        image.as_raw(),
    ))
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
    fn consecutive_covers_are_matched_by_content() {
        let png = |value| {
            let mut data = std::io::Cursor::new(Vec::new());
            image::RgbImage::from_pixel(50, 50, image::Rgb([value, 0, 0]))
                .write_to(&mut data, image::ImageFormat::Png)
                .unwrap();
            data.into_inner()
        };
        let mut decoder = ThumbnailDecoder::default();
        let red = decoder.decode(png(255)).unwrap();
        assert_eq!(decoder.decode(png(255)).unwrap().pixels, red.pixels);
        assert!(decoder.decode(vec![0; 5]).is_none());
        assert_ne!(decoder.decode(png(0)).unwrap().pixels, red.pixels);
    }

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
