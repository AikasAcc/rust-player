use eframe::egui::{FontData, FontDefinitions, FontFamily};
use skrifa::MetadataProvider;
use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

const MAX_FONT_BYTES: u64 = 24 * 1024 * 1024;
const BRAND_FONT: &str = "Guifx v2 Transports";

/// Windows fonts used as fallbacks for glyphs the bundled epaint fonts do not
/// cover. The first two are small and handle symbols plus Cyrillic, Greek and
/// Arabic; the others add Chinese/Japanese and Indic scripts.
#[cfg(windows)]
const SYSTEM_FALLBACKS: &[&str] = &[
    "seguisym.ttf", // ♫ ♥ ▶ ★ ❯ and other symbols
    "segoeui.ttf",  // Cyrillic, Greek, Arabic, Hebrew
    "msyh.ttc",     // Chinese and Japanese
    "Nirmala.ttc",  // Devanagari and other Indic scripts
];

fn read_font(path: &Path) -> io::Result<Vec<u8>> {
    let file = File::open(path)?;
    let len = file.metadata()?.len();
    if len > MAX_FONT_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Font file exceeds 24 MB",
        ));
    }
    // Leave room for the EOF probe without doubling the buffer capacity.
    let mut bytes = Vec::with_capacity(len as usize + 1);
    file.take(MAX_FONT_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FONT_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Font file exceeds 24 MB",
        ));
    }
    Ok(bytes)
}

#[cfg(windows)]
enum SystemFont {
    Mapped(memmap2::Mmap),
    Owned(Vec<u8>),
}

#[cfg(windows)]
impl std::ops::Deref for SystemFont {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match self {
            Self::Mapped(bytes) => bytes,
            Self::Owned(bytes) => bytes,
        }
    }
}

#[cfg(windows)]
fn system_font(path: &Path) -> io::Result<SystemFont> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};

    // Keep infrequently used glyph tables on disk. A replacement by rename
    // is fine, but a mapping must never share the file with a writer.
    let file = File::options()
        .read(true)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_DELETE).0)
        .open(path);
    if let Ok(file) = file {
        let len = file.metadata()?.len();
        if (1..=MAX_FONT_BYTES).contains(&len) {
            // SAFETY: Only fixed system fonts use this path. Windows denies
            // concurrent writes/truncation, and memmap2 retains a duplicate
            // of the read handle for the entire lifetime of the mapping.
            if let Ok(map) = unsafe { memmap2::Mmap::map(&file) } {
                return Ok(SystemFont::Mapped(map));
            }
        }
    }
    // A font installer or another writer can prevent a read-only mapping.
    read_font(path).map(SystemFont::Owned)
}

/// Load the system fallback fonts once. Missing fonts are simply skipped: the
/// bundled epaint fonts still cover the Latin UI, only exotic scripts would
/// show replacement boxes on a system without these fonts.
#[cfg(windows)]
fn system_fallbacks() -> &'static [(String, SystemFont)] {
    // FontData::from_owned causes epaint to clone each font into a FontVec.
    // These fixed system fonts live for the process lifetime, so each font
    // renderer can borrow the same bytes. Custom fonts remain replaceable.
    static FONTS: OnceLock<Vec<(String, SystemFont)>> = OnceLock::new();
    FONTS.get_or_init(|| {
        let directory = std::env::var_os("WINDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
            .join("Fonts");
        SYSTEM_FALLBACKS
            .iter()
            .filter_map(|file| {
                let bytes = system_font(&directory.join(file)).ok()?;
                skrifa::FontRef::from_index(&bytes, 0).ok()?;
                Some((format!("system_{file}"), bytes))
            })
            .collect()
    })
}

fn brand_font() -> Option<&'static Arc<FontData>> {
    static FONT: OnceLock<Arc<FontData>> = OnceLock::new();
    if let Some(font) = FONT.get() {
        return Some(font);
    }
    let found = [
        ("LOCALAPPDATA", "Microsoft/Windows/Fonts"),
        ("WINDIR", "Fonts"),
    ]
    .into_iter()
    .find_map(|(variable, directory)| {
        let path = PathBuf::from(std::env::var_os(variable)?)
            .join(directory)
            .join("Guifx v2 Transports.ttf");
        let bytes = read_font(&path).ok()?;
        skrifa::FontRef::from_index(&bytes, 0)
            .ok()?
            .charmap()
            .map('>')?;
        Some(Arc::new(FontData::from_owned(bytes)))
    });
    if let Some(font) = found {
        let _ = FONT.set(font);
    }
    // A missing font is not cached: installing it later can take effect without
    // a restart. A found font is cached so discovery is not repeated per frame.
    FONT.get()
}

pub fn defaults() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    if let Some(font) = brand_font() {
        fonts.font_data.insert(BRAND_FONT.into(), font.clone());
        fonts
            .families
            .insert(FontFamily::Name(BRAND_FONT.into()), vec![BRAND_FONT.into()]);
    }
    for (name, bytes) in [
        (
            "inter",
            include_bytes!("../assets/Inter-Regular.ttf").as_slice(),
        ),
        (
            "display",
            include_bytes!("../assets/Inter-SemiBold.ttf").as_slice(),
        ),
    ] {
        fonts
            .font_data
            .insert(name.into(), Arc::new(FontData::from_static(bytes)));
    }
    fonts
        .families
        .get_mut(&FontFamily::Proportional)
        .unwrap()
        .insert(0, "inter".into());
    let mut faces = fonts.families[&FontFamily::Proportional].clone();
    faces.insert(0, "display".into());
    fonts
        .families
        .insert(FontFamily::Name("display".into()), faces);
    // Keep platform glyph fallbacks for symbols and other scripts.
    #[cfg(windows)]
    for (name, bytes) in system_fallbacks() {
        fonts
            .font_data
            .insert(name.clone(), Arc::new(FontData::from_static(bytes)));
        for family in [
            FontFamily::Proportional,
            FontFamily::Monospace,
            FontFamily::Name("display".into()),
        ] {
            fonts.families.entry(family).or_default().push(name.clone());
        }
    }
    fonts
}

pub fn brand_family(ctx: &eframe::egui::Context) -> Option<FontFamily> {
    // Use only an already registered face. Never probe the disk while painting.
    let family = FontFamily::Name(BRAND_FONT.into());
    ctx.fonts(|fonts| fonts.definitions().families.contains_key(&family))
        .then_some(family)
}

pub fn load(path: Option<&Path>) -> io::Result<FontDefinitions> {
    let mut fonts = defaults();
    if let Some(path) = path {
        add_custom(&mut fonts, path)?;
    }
    Ok(fonts)
}

pub(crate) fn add_custom(fonts: &mut FontDefinitions, path: &Path) -> io::Result<()> {
    let bytes = read_font(path)?;
    skrifa::FontRef::from_index(&bytes, 0)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Unreadable TTF or OTF font"))?;
    let name = "custom_ui".to_owned();
    fonts
        .font_data
        .insert(name.clone(), FontData::from_owned(bytes).into());
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, name);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_fonts_select_vector_logo() {
        let ctx = eframe::egui::Context::default();
        let _ = ctx.run_ui(Default::default(), |ui| {
            assert!(brand_family(ui.ctx()).is_none())
        });
    }

    #[test]
    fn defaults_define_both_text_families() {
        let fonts = defaults();
        assert!(fonts.families.contains_key(&FontFamily::Proportional));
        assert!(fonts.families.contains_key(&FontFamily::Monospace));
    }

    #[test]
    #[cfg(windows)]
    fn system_fonts_borrow_the_same_bytes_after_a_theme_change() {
        let first = defaults();
        let second = defaults();
        for (name, bytes) in system_fallbacks() {
            for defs in [&first, &second] {
                let font = &defs.font_data[name].font;
                assert!(matches!(font, std::borrow::Cow::Borrowed(_)));
                assert_eq!(font.as_ptr(), bytes.as_ptr());
            }
        }
    }

    #[test]
    #[cfg(windows)]
    fn mapped_font_excludes_writers_and_busy_font_uses_a_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.ttf");
        std::fs::write(&path, b"example").unwrap();
        let font = system_font(&path).unwrap();
        assert!(matches!(font, SystemFont::Mapped(_)));
        assert_eq!(&*font, b"example");
        assert!(File::options().write(true).open(&path).is_err());
        drop(font);
        let writer = File::options().write(true).open(&path).unwrap();
        let snapshot = system_font(&path).unwrap();
        assert!(matches!(snapshot, SystemFont::Owned(_)));
        writer.set_len(0).unwrap();
        assert_eq!(&*snapshot, b"example");
    }

    #[test]
    fn oversized_font_is_rejected_before_loading() {
        let source = tempfile::NamedTempFile::new().unwrap();
        source.as_file().set_len(MAX_FONT_BYTES + 1).unwrap();
        assert_eq!(
            read_font(source.path()).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    #[cfg(windows)]
    fn fallback_fonts_cover_japanese_genre_values() {
        // The screenshot that prompted this fallback showed six tofu boxes for
        // "ヒップホップ". Keep the coverage guard so a Windows update cannot
        // silently regress it.
        const SAMPLE: &str = "ヒップホップ";
        let fonts = defaults();
        let proportional = &fonts.families[&FontFamily::Proportional];
        let covered = proportional.iter().any(|name| {
            let data = &fonts.font_data[name];
            skrifa::FontRef::from_index(data.font.as_ref(), data.index)
                .is_ok_and(|face| SAMPLE.chars().all(|c| face.charmap().map(c).is_some()))
        });
        assert!(covered, "no proportional font covers {SAMPLE:?}");
    }
}
