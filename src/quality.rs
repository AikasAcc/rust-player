use crate::{Player, stream};
use eframe::egui;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum Quality {
    #[default]
    Original,
    K96,
    K128,
    K192,
    K320,
    #[serde(skip)]
    Variant(usize),
}
impl Quality {
    pub(crate) fn bitrate(self) -> Option<u32> {
        Some(match self {
            Self::K96 => 96000,
            Self::K128 => 128000,
            Self::K192 => 192000,
            Self::K320 => 320000,
            _ => return None,
        })
    }
}

// Keep the primary resource and metadata readable by earlier players.
pub(crate) fn entry(
    url: &str,
    track: &stream::MediaTrack,
    variants: &[(String, String)],
) -> PathBuf {
    let mut path = stream::media_entry(url, track);
    if !variants.is_empty() {
        let pairs = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(variants.iter().map(|(l, u)| (l, u)))
            .finish();
        path.as_mut_os_string().push(format!("|variants={pairs}"));
    }
    path
}
fn variants(path: &Path) -> url::form_urlencoded::Parse<'_> {
    let data = path
        .to_str()
        .and_then(|s| s.split_once('#'))
        .and_then(|(_, fragment)| fragment.split_once("|variants="))
        .map_or("", |(_, data)| data);
    url::form_urlencoded::parse(data.as_bytes())
}
pub(crate) fn alternate(path: &Path, index: usize) -> Result<PathBuf, String> {
    let (_, url) = variants(path).nth(index).ok_or("Stream unavailable")?;
    let track = stream::media(path).ok_or("Invalid media entry")?;
    let path = stream::media_entry(&url, &track);
    if !stream::is_stream(&path) || crate::jellyfin::is_entry(&path) {
        return Err("Invalid media URL".into());
    }
    Ok(path)
}

/// Average over the complete file, including tags and container overhead.
pub(crate) fn original(
    path: &Path,
    codec: Option<&str>,
    bytes: Option<u64>,
    duration: Option<std::time::Duration>,
) -> String {
    let extension = stream::url(path)
        .rsplit('/')
        .next()
        .and_then(|s| s.split('?').next())
        .and_then(|s| s.rsplit_once('.'))
        .map(|(_, ext)| ext)
        .filter(|s| {
            s.len() <= 8
                && !s.is_empty()
                && s.chars().all(|c| c.is_ascii_alphanumeric())
                && !s.eq_ignore_ascii_case("audio")
        });
    let codec = codec.filter(|s| !s.eq_ignore_ascii_case("unknown"));
    let format = match (extension, codec) {
        (Some(ext), Some(c))
            if c.to_ascii_lowercase().starts_with("pcm") || ext.eq_ignore_ascii_case("wav") =>
        {
            ext
        }
        (_, Some(c)) => c,
        (Some(ext), _) => ext,
        _ => "Unknown format",
    }
    .to_ascii_uppercase();
    let rate = bytes
        .zip(duration)
        .filter(|(n, d)| *n > 0 && !d.is_zero())
        .map(|(n, d)| (n as f64 * 8. / d.as_secs_f64() / 1000.).round() as u64);
    match rate {
        Some(n) if n > 0 => format!("{format} · ≈{n} kbps"),
        _ => format!("{format} · bitrate unavailable"),
    }
}
impl Player {
    pub(crate) fn stream_quality_menu(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        compact: bool,
    ) {
        let Some(p) = &self.playing else { return };
        let Some(path) = self.library.track_path(p.id) else {
            return;
        };
        let current = p.quality;
        let jelly = crate::jellyfin::is_entry(path);
        let label = match current {
            Quality::Original => if compact { "HQ" } else { "Original" }.to_owned(),
            Quality::Variant(i) => format!("Alt {}", i + 1),
            q => format!(
                "{}{}",
                q.bitrate().unwrap_or_default() / 1000,
                if compact { "" } else { " kbps" }
            ),
        };
        let name = if jelly { "Original" } else { "Server default" };
        let original = match &p.original_info {
            Some(details) => format!("{name} · {details}"),
            None => name.to_owned(),
        };
        let mut change = None;
        let button = ui
            .menu_button(format!("{label} ▾"), |ui| {
                ui.strong("Streaming quality");
                ui.separator();
                ui.add_enabled_ui(!self.opening(), |ui| {
                    let mut option = |q, text: &str| {
                        if ui.selectable_label(current == q, text).clicked() {
                            change = Some(q);
                            ui.close();
                        }
                    };
                    option(Quality::Original, &original);
                    if jelly {
                        for q in [Quality::K96, Quality::K128, Quality::K192, Quality::K320] {
                            option(q, &format!("MP3 · {} kbps", q.bitrate().unwrap() / 1000));
                        }
                    } else {
                        let mut choices = variants(path).take(12).enumerate().peekable();
                        if choices.peek().is_none() {
                            ui.weak("No other streams available.");
                        } else {
                            for (i, (name, _)) in choices {
                                option(Quality::Variant(i), &format!("Alt {} · {name}", i + 1));
                            }
                        }
                    }
                });
            })
            .response
            .on_hover_text(original);
        if !compact
            && current == Quality::Original
            && let Some(details) = &p.original_info
        {
            let color = ui.visuals().weak_text_color();
            let galley = ui.painter().layout_no_wrap(
                details.clone(),
                egui::TextStyle::Small.resolve(ui.style()),
                color,
            );
            let pos = button.rect.left_bottom() + egui::vec2(0., 2.);
            if pos.x + galley.size().x <= ui.max_rect().right()
                && pos.y + galley.size().y <= ui.max_rect().bottom()
            {
                ui.painter().galley(pos, galley, color);
            }
        }
        if let Some(q) = change {
            self.switch_quality(q, ctx);
        }
    }
}
