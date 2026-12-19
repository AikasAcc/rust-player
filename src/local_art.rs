//! Optional, temporary public URLs for Discord. Only accepts decoded cover pixels.
use std::{
    collections::VecDeque,
    sync::Mutex,
    time::{Duration, Instant},
};

const UPLOAD: &str = "https://litterbox.catbox.moe/resources/internals/api.php";
const HOST: &str = "https://litter.catbox.moe/";
const TTL: Duration = Duration::from_secs(50 * 60);

struct Entry {
    jpeg: Vec<u8>,
    url: String,
    created: Instant,
}
fn trim_cache(entries: &mut VecDeque<Entry>) {
    let mut size: usize = entries.iter().map(|e| e.jpeg.capacity()).sum();
    while size > 2 * 1024 * 1024 {
        let Some(old) = entries.pop_front() else {
            break;
        };
        size -= old.jpeg.capacity();
    }
}
#[test]
fn recent_images_respect_byte_budget() {
    let mut items = (0..3)
        .map(|i| Entry {
            jpeg: vec![0; 1024 * 1024],
            url: i.to_string(),
            created: Instant::now(),
        })
        .collect();
    trim_cache(&mut items);
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].url, "1");
}
static RECENT: Mutex<VecDeque<Entry>> = Mutex::new(VecDeque::new());

pub(crate) fn jpeg(pixels: &image::RgbaImage) -> Result<Vec<u8>, &'static str> {
    // Re-encode the player's bounded thumbnail, never the source file or EXIF.
    let rgb = image::DynamicImage::ImageRgba8(pixels.clone()).into_rgb8();
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 87)
        .encode_image(&rgb)
        .map_err(|_| "Could not prepare local artwork.")?;
    Ok(bytes)
}

fn multipart(bytes: &[u8], boundary: &str) -> Vec<u8> {
    let mut body=format!("--{boundary}\r\nContent-Disposition: form-data; name=\"reqtype\"\r\n\r\nfileupload\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"time\"\r\n\r\n1h\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"fileToUpload\"; filename=\"cover.jpg\"\r\nContent-Type: image/jpeg\r\n\r\n").into_bytes();
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

fn valid_link(link: &str) -> bool {
    link.strip_prefix(HOST)
        .and_then(|v| v.strip_suffix(".jpg"))
        .is_some_and(|id| {
            (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric())
        })
}

pub fn share(pixels: &image::RgbaImage) -> Result<Option<crate::artwork::Artwork>, &'static str> {
    if crate::credentials::sandboxed() {
        return Err("Cover uploads disabled in tests.");
    }
    let bytes = jpeg(pixels)?;
    let url = if let Some(cached) = RECENT.lock().ok().and_then(|mut entries| {
        entries.retain(|e| e.created.elapsed() < TTL);
        entries
            .iter()
            .find(|e| e.jpeg == bytes)
            .map(|e| e.url.clone())
    }) {
        cached
    } else {
        let boundary = format!("rustplayer{:032x}", rand::random::<u128>());
        let agent = ureq::Agent::config_builder()
            .https_only(true)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(10)))
            .tls_config(crate::artwork::https_agent().config().tls_config().clone())
            .build()
            .new_agent();
        let mut response = agent
            .post(UPLOAD)
            .header(
                "Content-Type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .send(multipart(&bytes, &boundary).as_slice())
            .map_err(|_| "Temporary cover upload failed. Try Refresh presence.")?;
        let url = response
            .body_mut()
            .with_config()
            .limit(512)
            .read_to_string()
            .map_err(|_| "Invalid temporary cover response.")?
            .trim()
            .to_owned();
        if !response.status().is_success() || !valid_link(&url) {
            return Err("Litterbox did not return a valid cover link.");
        }
        if let Ok(mut entries) = RECENT.lock() {
            if entries.len() >= 12 {
                entries.pop_front();
            }
            entries.push_back(Entry {
                jpeg: bytes,
                url: url.clone(),
                created: Instant::now(),
            });
            trim_cache(&mut entries);
        }
        url
    };
    Ok(Some(crate::artwork::Artwork {
        url,
        image: None,
        status: "Sharing a temporary local cover via Litterbox.",
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_temporary_image_links_are_accepted() {
        assert!(valid_link("https://litter.catbox.moe/abc123.jpg"));
        for bad in [
            "https://litter.catbox.moe.evil/ab.jpg",
            "https://litter.catbox.moe/../ab.jpg",
            "https://litter.catbox.moe/a.jpg?x",
            "http://litter.catbox.moe/ab.jpg",
            "upload failed",
        ] {
            assert!(!valid_link(bad));
        }
    }
    #[test]
    fn upload_contains_only_one_hour_thumbnail() {
        let pixels = image::RgbaImage::from_pixel(32, 32, image::Rgba([90, 120, 40, 255]));
        let data = jpeg(&pixels).unwrap();
        assert_eq!(image::load_from_memory(&data).unwrap().width(), 32);
        let body = multipart(&data, "test");
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("name=\"time\"\r\n\r\n1h\r\n"));
        assert!(text.contains("filename=\"cover.jpg\""));
        assert_eq!(text.matches("Content-Disposition:").count(), 3);
        assert!(body.ends_with(b"\r\n--test--\r\n"));
    }
    #[test]
    fn folder_cover_is_available_without_opt_in_but_upload_is_off() {
        let lib: crate::library::Library = serde_json::from_str("{}").unwrap();
        assert!(!lib.discord_local_upload);
        let dir = tempfile::tempdir().unwrap();
        let song = dir.path().join("song.mp3");
        std::fs::write(&song, b"").unwrap();
        image::RgbaImage::new(32, 32)
            .save(dir.path().join("front.png"))
            .unwrap();
        let cover = crate::library::Media::read(&song).cover.unwrap();
        assert!(crate::cover_image(&cover).is_some());
    }
}
