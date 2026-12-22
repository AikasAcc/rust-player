use base64::{Engine, engine::general_purpose::STANDARD};
use eframe::egui;
use image::{RgbaImage, imageops::FilterType};
use std::io::Cursor;

const COLORS: &[(&str, [u8; 3])] = &[
    ("Blue", [65, 101, 245]),
    ("Violet", [135, 85, 235]),
    ("Pink", [219, 66, 149]),
    ("Red", [222, 54, 65]),
    ("Orange", [234, 107, 28]),
    ("Green", [29, 162, 89]),
    ("Teal", [12, 151, 156]),
    ("Sky", [31, 153, 222]),
    ("Graphite", [58, 62, 71]),
    ("Black", [18, 19, 22]),
];

pub fn name(text: &str) -> &str {
    match text.trim() {
        "" => "Rust Player",
        value => value,
    }
}

pub fn song_title(title: &str, artist: &str) -> String {
    match (title.trim(), artist.trim()) {
        ("", _) => "Rust Player".into(),
        (title, "" | "Unknown artist") => title.into(),
        (title, artist) => format!("{title} — {artist}"),
    }
}

fn decode(bytes: &[u8]) -> Option<RgbaImage> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(96 << 20);
    reader.limits(limits);
    let src = reader.decode().ok()?;
    let scaled = src.resize(256, 256, FilterType::Lanczos3).into_rgba8();
    let mut square = RgbaImage::new(256, 256);
    image::imageops::replace(
        &mut square,
        &scaled,
        ((256 - scaled.width()) / 2).into(),
        ((256 - scaled.height()) / 2).into(),
    );
    Some(square)
}

fn original() -> &'static RgbaImage {
    static ICON: std::sync::OnceLock<RgbaImage> = std::sync::OnceLock::new();
    ICON.get_or_init(|| decode(include_bytes!("../assets/icon.ico")).expect("bundled player icon"))
}

// The window is created while the library is still loading. Keep a small,
// disposable copy of just the icon choice for the very first Windows frame.
fn cached_choice(folder: &std::path::Path) -> Option<String> {
    let path = folder.join("startup-icon.txt");
    if std::fs::metadata(&path).ok()?.len() > 500_004 {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

fn cache_choice(folder: &std::path::Path, choice: &str) -> std::io::Result<()> {
    use std::io::Write;
    if cached_choice(folder).as_deref().unwrap_or_default() != choice {
        let mut file = tempfile::NamedTempFile::new_in(folder)?;
        file.write_all(choice.as_bytes())?;
        file.persist(folder.join("startup-icon.txt"))?;
    }
    Ok(())
}

pub fn startup_icon(folder: &std::path::Path) -> egui::IconData {
    let choice = cached_choice(folder).unwrap_or_default();
    egui::IconData {
        width: 256,
        height: 256,
        rgba: render(&choice).into_raw(),
    }
}

fn render(choice: &str) -> RgbaImage {
    if let Some(data) = choice.strip_prefix("png:")
        && data.len() < 500_000
        && let Ok(bytes) = STANDARD.decode(data)
        && let Some(icon) = decode(&bytes)
    {
        return icon;
    }
    let mut icon = original().clone();
    if let Some((_, rgb)) = COLORS.iter().skip(1).find(|(n, _)| *n == choice) {
        for p in icon.pixels_mut() {
            // Recover the white mark's coverage from the original blue background.
            let white = u32::from(p[0].saturating_sub(COLORS[0].1[0]));
            for (dest, color) in p.0[..3].iter_mut().zip(rgb) {
                *dest = ((u32::from(*color) * (190 - white) + 255 * white + 95) / 190) as u8;
            }
        }
    }
    icon
}

fn custom(bytes: &[u8]) -> Option<String> {
    let icon = decode(bytes)?;
    let mut png = Cursor::new(Vec::new());
    icon.write_to(&mut png, image::ImageFormat::Png).ok()?;
    Some(format!("png:{}", STANDARD.encode(png.into_inner())))
}

#[derive(Default)]
pub struct Draft {
    pub title: String,
    pub icon: String,
    pub error: bool,
    pub pin_error: bool,
    pub previews: Vec<egui::TextureHandle>,
    pub custom_preview: Option<egui::TextureHandle>,
}

fn preview(ui: &egui::Ui, choice: &str) -> egui::TextureHandle {
    let icon = image::imageops::resize(&render(choice), 64, 64, FilterType::Lanczos3);
    ui.ctx().load_texture(
        "app icon",
        egui::ColorImage::from_rgba_unmultiplied([64, 64], icon.as_raw()),
        egui::TextureOptions::LINEAR,
    )
}

impl Draft {
    pub fn ui(&mut self, ui: &mut egui::Ui) -> (bool, bool) {
        let mut text_done = false;
        let mut icon_clicked = false;
        ui.horizontal_wrapped(|ui| {
            let label = ui.label("Top-left text");
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.title)
                    .hint_text("Rust Player")
                    .desired_width(180.)
                    .char_limit(96),
            );
            text_done = response.labelled_by(label.id).lost_focus();
            if ui.button("Reset text").clicked() {
                text_done = true;
                self.title.clear();
            }
        });
        if self.previews.is_empty() {
            self.previews = COLORS.iter().map(|(label, _)| preview(ui, label)).collect();
        }
        let is_custom = self.icon.starts_with("png:");
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.;
            for ((label, _), texture) in COLORS.iter().zip(&self.previews) {
                let selected = self.icon == *label
                    || (*label == "Blue"
                        && !is_custom
                        && !COLORS.iter().any(|(n, _)| self.icon == *n));
                let img = egui::Image::new((texture.id(), egui::vec2(23., 23.)));
                if ui
                    .add(egui::Button::image(img).selected(selected))
                    .on_hover_text(*label)
                    .clicked()
                {
                    icon_clicked = true;
                    self.icon = label.to_string();
                    self.error = false;
                    self.custom_preview = None;
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            if self.icon.starts_with("png:") {
                let texture = self
                    .custom_preview
                    .get_or_insert_with(|| preview(ui, &self.icon));
                ui.image((texture.id(), egui::vec2(26., 26.)));
                ui.label("Custom");
            } else {
                ui.label(
                    COLORS
                        .iter()
                        .find(|(n, _)| self.icon == *n)
                        .unwrap_or(&COLORS[0])
                        .0,
                );
            }
            if ui.button("Choose icon…").clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .add_filter("Icons", &["png", "ico", "jpg", "jpeg", "webp"])
                    .pick_file()
            {
                let choice = std::fs::metadata(&path)
                    .ok()
                    .filter(|m| m.len() <= 16 << 20)
                    .and_then(|_| std::fs::read(path).ok())
                    .and_then(|bytes| custom(&bytes));
                self.error = choice.is_none();
                if let Some(value) = choice {
                    icon_clicked = true;
                    self.icon = value;
                    self.custom_preview = None;
                }
            }
            ui.weak("PNG, ICO, JPG or WebP");
        });
        if self.error {
            ui.label("Cannot read icon. Choose an image up to 4096 × 4096 and 16 MB.");
        }
        if self.pin_error {
            ui.label("Windows could not refresh the pinned icon. Click the icon again to retry.");
        }
        (text_done, icon_clicked)
    }
}

impl crate::Player {
    pub fn apply_brand_icon(&mut self, ctx: &egui::Context, force: bool) {
        if let Some(folder) = self.library_path.parent() {
            let _ = cache_choice(folder, &self.library.app_icon);
        }
        #[cfg(not(windows))]
        let _ = force;
        #[cfg(windows)]
        if self.taskbar.is_some() && (force || !self.library.app_icon.is_empty()) {
            // Publish the shell resource before WM_SETICON prompts Explorer to redraw.
            let failed = update_pin(&self.library.app_icon, &self.library_path, force).is_none();
            if let Some(draft) = &mut self.theme_draft {
                draft.branding.pin_error = failed;
            }
        }
        let icon = render(&self.library.app_icon);
        #[cfg(windows)]
        if let Some(bar) = &mut self.taskbar
            && bar.apply_icon(icon.clone())
        {
            return;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Icon(Some(std::sync::Arc::new(
            egui::IconData {
                width: 256,
                height: 256,
                rgba: icon.into_raw(),
            },
        ))));
    }
}

#[cfg(windows)]
fn write_icon(choice: &str, dest: &std::path::Path) -> Option<()> {
    use image::codecs::ico::{IcoEncoder, IcoFrame};
    let icon = render(choice);
    let mut frames = Vec::new();
    for size in [16, 20, 24, 32, 40, 48, 64, 96, 128, 256] {
        let rgba = image::imageops::resize(&icon, size, size, FilterType::Lanczos3);
        frames.push(IcoFrame::as_png(&rgba, size, size, image::ExtendedColorType::Rgba8).ok()?);
    }
    let mut tmp = tempfile::NamedTempFile::new_in(dest.parent()?).ok()?;
    IcoEncoder::new(tmp.as_file_mut())
        .encode_images(&frames)
        .ok()?;
    tmp.persist(dest).ok()?;
    Some(())
}

// Explorer caches icons by path and index. Never reuse a path for a different image.
#[cfg(windows)]
fn icon_path(library: &std::path::Path, choice: &str) -> std::path::PathBuf {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hash = DefaultHasher::new();
    render(choice).as_raw().hash(&mut hash);
    library.with_file_name(format!("player-icon-{:016x}.ico", hash.finish()))
}

#[cfg(windows)]
fn managed(path: &std::path::Path, library: &std::path::Path) -> bool {
    path.parent()
        .zip(library.parent())
        .is_some_and(|(a, b)| same_path(a, b))
        && path.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
            matches!(n, "player-a.ico" | "player-b.ico")
                || n.strip_prefix("player-icon-")
                    .and_then(|n| n.strip_suffix(".ico"))
                    .is_some_and(|v| v.len() == 16 && v.bytes().all(|b| b.is_ascii_hexdigit()))
        })
}

// Shell links can expand an 8.3 path (RUNNER~1) to its long form.
// Compare existing local paths without asking Shell to resolve moved targets.
#[cfg(windows)]
fn same_path(left: &std::path::Path, right: &std::path::Path) -> bool {
    if left == right {
        return true;
    }
    match (left.canonicalize(), right.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

// Do not touch shortcuts for other builds, or
// resolve missing targets (which could display a Windows dialog).
#[cfg(windows)]
pub fn update_pin(choice: &str, library: &std::path::Path, force: bool) -> Option<()> {
    let exe = std::env::current_exe().ok()?;
    let exe = exe.to_string_lossy();
    let exe = exe.trim_start_matches(r"\\?\");
    let dir = std::path::PathBuf::from(std::env::var_os("APPDATA")?)
        .join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar");
    if !dir.exists() {
        return Some(());
    }
    refresh_links(&dir, exe, choice, library, force)
}

#[cfg(windows)]
fn refresh_links(
    dir: &std::path::Path,
    exe: &str,
    choice: &str,
    library: &std::path::Path,
    force: bool,
) -> Option<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        Win32::{
            System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ},
            UI::Shell::{
                IShellLinkW, SHCNE_UPDATEITEM, SHCNF_FLUSHNOWAIT, SHCNF_PATHW, SHChangeNotify,
                ShellLink,
            },
        },
        core::{Interface, PCWSTR},
    };
    for file in std::fs::read_dir(dir).ok()?.flatten() {
        let path = file.path();
        if path
            .extension()
            .is_none_or(|e| !e.eq_ignore_ascii_case("lnk"))
            || !file.file_type().ok()?.is_file()
        {
            continue;
        }
        let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: COM is initialized on the GUI thread. All strings are
        // NUL-terminated and the buffers live through each synchronous call.
        unsafe {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
            let persist: IPersistFile = link.cast().ok()?;
            let mut target = vec![0u16; 32768];
            if persist.Load(PCWSTR(wide.as_ptr()), STGM_READ).is_err()
                || link.GetPath(&mut target, std::ptr::null_mut(), 0).is_err()
            {
                continue;
            }
            let n = target.iter().position(|&i| i == 0)?;
            let target = String::from_utf16_lossy(&target[..n]);
            let target = std::path::Path::new(target.trim_start_matches(r"\\?\"));
            let executable = std::path::Path::new(exe);
            if !target.is_absolute()
                || !matches!(target.components().next(),Some(std::path::Component::Prefix(prefix)) if matches!(prefix.kind(), std::path::Prefix::Disk(_)))
                || !same_path(target, executable)
            {
                continue;
            }
            let mut old = vec![0u16; 32768];
            let mut index = 0;
            link.GetIconLocation(&mut old, &mut index).ok()?;
            let old = String::from_utf16_lossy(&old[..old.iter().position(|&i| i == 0)?]);
            let old = std::path::Path::new(&old);
            if !force
                && !old.as_os_str().is_empty()
                && !old.to_string_lossy().eq_ignore_ascii_case(exe)
                && !managed(old, library)
            {
                continue;
            }
            let dest = icon_path(library, choice);
            let valid = std::fs::read(&dest)
                .ok()
                .and_then(|bytes| decode(&bytes))
                .is_some_and(|img| img == render(choice));
            if valid && !force && same_path(old, &dest) && index == 0 {
                continue;
            }
            if !valid {
                write_icon(choice, &dest)?;
            }
            let ico: Vec<_> = dest.as_os_str().encode_wide().chain([0]).collect();
            link.SetIconLocation(PCWSTR(ico.as_ptr()), 0).ok()?;
            persist.Save(PCWSTR(wide.as_ptr()), true).ok()?;
            for resource in [&ico, &wide] {
                SHChangeNotify(
                    SHCNE_UPDATEITEM,
                    SHCNF_PATHW | SHCNF_FLUSHNOWAIT,
                    Some(resource.as_ptr().cast()),
                    None,
                );
            }
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn first_frame_uses_last_choice() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        assert_eq!(startup_icon(folder).rgba, render("Blue").into_raw());
        for choice in ["Pink", "Graphite", "Blue", ""] {
            cache_choice(folder, choice).unwrap();
            assert_eq!(startup_icon(folder).rgba, render(choice).into_raw());
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_pins_follow_changes_without_reusing_stale_paths() {
        use windows::{
            Win32::{
                System::Com::{
                    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance,
                    CoInitializeEx, CoUninitialize, IPersistFile, STGM_READ,
                },
                UI::Shell::{IShellLinkW, ShellLink},
            },
            core::{Interface, PCWSTR},
        };
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        let lib = folder.join("library.json");
        let exe = folder.join("Rust Player.exe");
        std::fs::write(&exe, []).unwrap();
        let exe = exe.to_str().unwrap();
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<_>>();
        let link_path = wide(folder.join("Rust Player.lnk").to_str().unwrap());
        let mut png = Cursor::new(Vec::new());
        RgbaImage::from_pixel(32, 32, image::Rgba([45, 88, 189, 255]))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let custom = custom(png.get_ref()).unwrap();
        // SAFETY: all COM objects are confined to this thread and dropped before uninitializing.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).unwrap();
            let make = || -> IShellLinkW {
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap()
            };
            {
                let link = make();
                link.SetPath(PCWSTR(wide(exe).as_ptr())).unwrap();
                link.cast::<IPersistFile>()
                    .unwrap()
                    .Save(PCWSTR(link_path.as_ptr()), true)
                    .unwrap();
            }
            let mut paths = std::collections::HashSet::new();
            for choice in ["Blue", "Pink", "Graphite", &custom, "Pink"] {
                refresh_links(folder, exe, choice, &lib, true).unwrap();
                refresh_links(folder, exe, choice, &lib, false).unwrap();
                refresh_links(folder, "different.exe", "Orange", &lib, true).unwrap();
                let link = make();
                link.cast::<IPersistFile>()
                    .unwrap()
                    .Load(PCWSTR(link_path.as_ptr()), STGM_READ)
                    .unwrap();
                let mut buf = [0u16; 1024];
                let mut index = -1;
                link.GetIconLocation(&mut buf, &mut index).unwrap();
                let actual =
                    String::from_utf16_lossy(&buf[..buf.iter().position(|v| *v == 0).unwrap()]);
                assert_eq!(index, 0);
                assert!(
                    same_path(std::path::Path::new(&actual), &icon_path(&lib, choice)),
                    "unexpected shortcut icon {actual:?}"
                );
                assert_eq!(
                    decode(&std::fs::read(&actual).unwrap()).unwrap(),
                    render(choice)
                );
                paths.insert(actual);
            }
            assert_eq!(paths.len(), 4);
            CoUninitialize();
        }
    }

    #[test]
    fn original_and_presets_keep_shape() {
        assert_eq!(name("   "), "Rust Player");
        assert_eq!(name("  Aika 🎵 "), "Aika 🎵");
        let blue = render("Blue");
        assert_eq!(blue, render("Original"));
        for (label, _) in &COLORS[1..] {
            let other = render(label);
            assert_ne!(other, blue);
            assert!(
                other
                    .pixels()
                    .zip(blue.pixels())
                    .all(|(a, b)| a[3] == b[3] && (b[0] != 255 || a == b))
            );
        }
    }
    #[test]
    #[cfg(windows)]
    fn pin_icon_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("player.ico");
        write_icon("Red", &path).unwrap();
        let file = std::fs::read(&path).unwrap();
        assert_eq!(file[4], 10);
        assert_eq!(decode(&file).unwrap(), render("Red"));
    }
    #[test]
    fn custom_icon_is_portable_and_invalid_data_falls_back() {
        let encoded = custom(include_bytes!("../assets/icon.ico")).unwrap();
        assert_eq!(
            render(&encoded),
            decode(include_bytes!("../assets/icon.ico")).unwrap()
        );
        assert_eq!(render("png:invalid"), render("Blue"));
        assert!(custom(b"bad").is_none());
    }
}
