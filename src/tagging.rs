use std::path::Path;

use lofty::{
    config::WriteOptions,
    file::{AudioFile, TaggedFileExt},
    picture::{Picture, PictureType},
    tag::{ItemKey, ItemValue, Tag, TagItem},
};

/// Fields that can hold several values. Rust Player shows and edits them
/// joined with `; ` and writes each value as its own tag item, which is
/// how Vorbis comments, APE and ID3v2.4 store several artists or genres.
pub const MULTI_VALUE: [ItemKey; 3] = [ItemKey::TrackArtist, ItemKey::AlbumArtist, ItemKey::Genre];

/// Separator between values in one text field.
pub const SEPARATOR: &str = "; ";

/// The values of a `;`-separated field, trimmed, without empty ones.
pub fn split_values(text: &str) -> impl Iterator<Item = &str> {
    text.split(';')
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

/// All values of `key`, joined with `; `.
pub fn joined(tag: &Tag, key: ItemKey) -> String {
    let mut values: Vec<&str> = Vec::new();
    for value in tag.get_strings(key) {
        for part in split_values(value) {
            if !values.contains(&part) {
                values.push(part);
            }
        }
    }
    values.join(SEPARATOR)
}

/// Replaces `key` with `value`; an empty value removes it. Multi-value
/// fields are split at `;` into separate items.
pub fn set_value(tag: &mut Tag, key: ItemKey, value: &str) {
    let value = value.trim();
    tag.remove_key(key);
    if MULTI_VALUE.contains(&key) {
        for part in split_values(value) {
            tag.push(TagItem::new(key, ItemValue::Text(part.to_owned())));
        }
    } else if !value.is_empty() {
        tag.insert_text(key, value.to_owned());
    }
}

/// Stars 1 to 5 from a POPM frame or a RATING field. Plain numbers 1 to 5
/// are stars (foobar2000), larger ones are on a 0 to 100 scale (MusicBee).
pub fn rating(tag: &Tag) -> Option<u8> {
    tag.get_strings(ItemKey::Popularimeter).find_map(|value| {
        // Lofty hands POPM frames over as `email|stars|play count`.
        let stars = match value.split('|').nth(1) {
            Some(stars) => stars.trim().parse::<u8>().ok()?,
            None => match value.trim().parse::<f32>().ok()? {
                raw if raw <= 0.0 => return None,
                raw if raw <= 5.0 => raw.round() as u8,
                raw => (raw.min(100.0) / 20.0).ceil() as u8,
            },
        };
        (1..=5).contains(&stars).then_some(stars)
    })
}

/// Writes 1 to 5 stars into the file's tag, or removes the rating for 0:
/// POPM like Windows Media Player in ID3v2 (MP3, WAV, AIFF), RATING on a 0
/// to 100 scale in Vorbis comments (FLAC, Ogg, Opus) and the like elsewhere.
pub fn write_rating(path: &Path, stars: u8) -> Result<(), String> {
    use lofty::tag::{
        TagType,
        items::popularimeter::{Popularimeter, StarRating},
    };
    let mut file = open_for_writing(path)?;
    let tag = file
        .primary_tag_mut()
        .ok_or_else(|| "The file has no writable tag".to_string())?;
    tag.remove_key(ItemKey::Popularimeter);
    let star = match stars {
        1 => Some(StarRating::One),
        2 => Some(StarRating::Two),
        3 => Some(StarRating::Three),
        4 => Some(StarRating::Four),
        5 => Some(StarRating::Five),
        _ => None,
    };
    if let Some(star) = star {
        let value = if tag.tag_type() == TagType::Id3v2 {
            Popularimeter::windows_media_player(star, 0).to_string()
        } else {
            // Written as is: RATING=80 for four stars (MusicBee's scale).
            (star as u8 * 20).to_string()
        };
        tag.insert_text(ItemKey::Popularimeter, value);
    }
    file.save_to_path(path, WriteOptions::default())
        .map_err(|error| error.to_string())
}

fn open_for_writing(path: &Path) -> Result<lofty::file::TaggedFile, String> {
    if crate::archive::is_member(path) {
        return Err("Files inside an archive are read-only".into());
    }
    if crate::cue::reference(path).is_some() {
        return Err("Edit the source audio file instead of a CUE track".into());
    }
    let mut file = lofty::read_from_path(path).map_err(|error| error.to_string())?;
    if file.primary_tag().is_none() {
        let tag_type = file.primary_tag_type();
        file.insert_tag(Tag::new(tag_type));
    }
    Ok(file)
}

/// Writes several fields at once (used by the MusicBrainz lookup). Empty
/// values remove the field.
pub fn write_fields(path: &Path, fields: &[(ItemKey, String)]) -> Result<(), String> {
    let mut file = open_for_writing(path)?;
    let tag = file
        .primary_tag_mut()
        .ok_or_else(|| "The file has no writable tag".to_string())?;
    for (key, value) in fields {
        set_value(tag, *key, value);
    }
    file.save_to_path(path, WriteOptions::default())
        .map_err(|error| error.to_string())
}

/// Embeds `image` as the front cover, replacing an existing front cover.
pub fn embed_cover(path: &Path, image: &[u8]) -> Result<(), String> {
    let mut picture = Picture::from_reader(&mut &image[..])
        .map_err(|error| format!("Not a supported image: {error}"))?;
    picture.set_pic_type(PictureType::CoverFront);
    let mut file = open_for_writing(path)?;
    let tag = file
        .primary_tag_mut()
        .ok_or_else(|| "The file has no writable tag".to_string())?;
    tag.remove_picture_type(PictureType::CoverFront);
    tag.push_picture(picture);
    file.save_to_path(path, WriteOptions::default())
        .map_err(|error| error.to_string())
}

/// The embedded front cover (or the first picture) and its file extension.
pub fn embedded_cover(path: &Path) -> Option<(Vec<u8>, &'static str)> {
    let audio = crate::cue::resolve(path)
        .ok()
        .flatten()
        .map_or_else(|| path.to_path_buf(), |track| track.audio);
    let audio = crate::archive::local(&audio).ok()?;
    let file = lofty::read_from_path(audio).ok()?;
    let pictures = file.tags().iter().flat_map(|tag| tag.pictures());
    let picture = pictures
        .clone()
        .find(|picture| picture.pic_type() == PictureType::CoverFront)
        .or_else(|| pictures.clone().next())?;
    let extension = match picture.mime_type() {
        Some(lofty::picture::MimeType::Png) => "png",
        Some(lofty::picture::MimeType::Gif) => "gif",
        Some(lofty::picture::MimeType::Bmp) => "bmp",
        _ => "jpg",
    };
    Some((picture.data().to_vec(), extension))
}

/// Saves the embedded cover as `cover.<ext>` next to the track. An existing
/// file is never replaced; returns the written path.
pub fn extract_cover(path: &Path) -> Result<std::path::PathBuf, String> {
    if crate::archive::is_member(path) {
        return Err("Files inside an archive are read-only".into());
    }
    let (data, extension) = embedded_cover(path).ok_or("The file has no embedded cover")?;
    let audio = crate::cue::resolve(path)
        .ok()
        .flatten()
        .map_or_else(|| path.to_path_buf(), |track| track.audio);
    let folder = audio.parent().ok_or("The file has no folder")?;
    let target = folder.join(format!("cover.{extension}"));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target)
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::AlreadyExists => format!("{} already exists", target.display()),
            _ => error.to_string(),
        })?;
    std::io::Write::write_all(&mut file, &data).map_err(|error| error.to_string())?;
    Ok(target)
}

/// The five fields the properties dialog can edit.
#[derive(Clone, Copy, Debug, Default)]
pub struct Edit<'a> {
    pub title: &'a str,
    pub artist: &'a str,
    pub album: &'a str,
    pub album_artist: &'a str,
    pub track: &'a str,
}

/// Fields for a batch edit. `None` keeps the existing value, `Some("")` clears
/// it, and any other value is written. Unlike [`Edit`], the batch writer also
/// supports genre and year, which are the most useful mass-tagging fields.
#[derive(Clone, Copy, Debug, Default)]
pub struct BatchEdit<'a> {
    pub title: Option<&'a str>,
    pub artist: Option<&'a str>,
    pub album: Option<&'a str>,
    pub album_artist: Option<&'a str>,
    pub genre: Option<&'a str>,
    pub year: Option<&'a str>,
}

/// Write only the selected fields into the original file. CUE entries are
/// virtual tracks and must be edited through their source audio file.
pub fn write_batch(path: &Path, edit: BatchEdit<'_>) -> Result<(), String> {
    if crate::archive::is_member(path) {
        return Err("Files inside an archive are read-only".into());
    }
    if crate::cue::reference(path).is_some() {
        return Err("Edit the source audio file instead of a CUE track".into());
    }
    if let Some(year) = edit.year
        && !year.trim().is_empty()
        && !year.trim().parse::<u16>().is_ok_and(|year| year > 0)
    {
        return Err("Year must be a positive number".into());
    }
    let mut file = lofty::read_from_path(path).map_err(|error| error.to_string())?;
    if file.primary_tag().is_none() {
        let tag_type = file.primary_tag_type();
        file.insert_tag(Tag::new(tag_type));
    }
    let tag = file
        .primary_tag_mut()
        .ok_or_else(|| "The file has no writable tag".to_string())?;
    let mut apply = |key: ItemKey, value: Option<&str>| {
        if let Some(value) = value {
            set_value(tag, key, value);
        }
    };
    apply(ItemKey::TrackTitle, edit.title);
    apply(ItemKey::TrackArtist, edit.artist);
    apply(ItemKey::AlbumTitle, edit.album);
    apply(ItemKey::AlbumArtist, edit.album_artist);
    apply(ItemKey::Genre, edit.genre);
    // ID3v2.4 stores dates in TDRC; `TrackInfo::read` also prefers this key.
    apply(ItemKey::RecordingDate, edit.year);
    file.save_to_path(path, WriteOptions::default())
        .map_err(|error| error.to_string())
}

/// Write tags into the original file. Empty text fields remove an existing
/// value; the track number must stay a positive integer. CUE entries are
/// virtual tracks, so their source audio file must be edited instead.
pub fn write(path: &Path, edit: Edit<'_>) -> Result<(), String> {
    if crate::archive::is_member(path) {
        return Err("Files inside an archive are read-only".into());
    }
    if crate::cue::reference(path).is_some() {
        return Err("Edit the source audio file instead of a CUE track".into());
    }
    if !edit
        .track
        .trim()
        .parse::<u32>()
        .is_ok_and(|number| number > 0)
    {
        return Err("Track must be a positive number".into());
    }
    let mut file = lofty::read_from_path(path).map_err(|error| error.to_string())?;
    if file.primary_tag().is_none() {
        let tag_type = file.primary_tag_type();
        file.insert_tag(Tag::new(tag_type));
    }
    let tag = file
        .primary_tag_mut()
        .ok_or_else(|| "The file has no writable tag".to_string())?;
    let mut set = |key: ItemKey, value: &str| set_value(tag, key, value);
    set(ItemKey::TrackTitle, edit.title);
    set(ItemKey::TrackArtist, edit.artist);
    set(ItemKey::AlbumTitle, edit.album);
    set(ItemKey::AlbumArtist, edit.album_artist);
    set(ItemKey::TrackNumber, edit.track);
    file.save_to_path(path, WriteOptions::default())
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use lofty::tag::Accessor;

    #[test]
    fn ratings_are_read_from_popm_and_both_rating_scales() {
        use lofty::tag::TagType;
        let read = |value: &str| {
            let mut tag = Tag::new(TagType::VorbisComments);
            tag.insert_text(ItemKey::Popularimeter, value.into());
            rating(&tag)
        };
        assert_eq!(read("4"), Some(4));
        assert_eq!(read("80"), Some(4));
        assert_eq!(read("100"), Some(5));
        assert_eq!(read("Windows Media Player 9 Series|3|7"), Some(3));
        assert_eq!(read("0"), None);
        assert_eq!(read("lots"), None);
    }

    #[test]
    fn ratings_are_written_into_and_removed_from_the_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("song.wav");
        crate::audio::setup::tone(&path, 48_000).unwrap();
        write_rating(&path, 4).unwrap();
        assert_eq!(crate::library::TrackInfo::read(&path).rating, Some(4));
        write_rating(&path, 1).unwrap();
        assert_eq!(crate::library::TrackInfo::read(&path).rating, Some(1));
        write_rating(&path, 0).unwrap();
        assert_eq!(crate::library::TrackInfo::read(&path).rating, None);

        // FLAC gets a RATING field on the 0 to 100 scale. An empty stream
        // (only STREAMINFO) is enough for the tag.
        let flac = directory.path().join("song.flac");
        let info: u64 = (44_100 << 44) | (1 << 41) | (15 << 36);
        let mut bytes = b"fLaC".to_vec();
        bytes.extend_from_slice(&[0x80, 0, 0, 34]);
        bytes.extend_from_slice(&[0x10, 0x00, 0x10, 0x00, 0, 0, 0, 0, 0, 0]);
        bytes.extend_from_slice(&info.to_be_bytes());
        bytes.extend_from_slice(&[0; 16]);
        std::fs::write(&flac, bytes).unwrap();
        write_rating(&flac, 4).unwrap();
        let written = std::fs::read(&flac).unwrap();
        assert!(written.windows(9).any(|part| part == b"RATING=80"));
        assert_eq!(crate::library::TrackInfo::read(&flac).rating, Some(4));
    }

    #[test]
    fn writes_and_removes_tags_without_moving_the_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("song.wav");
        crate::audio::setup::tone(&path, 48_000).unwrap();
        write(
            &path,
            Edit {
                title: "New title",
                artist: "New artist",
                album: "New album",
                album_artist: "New album artist",
                track: "7",
            },
        )
        .unwrap();

        let file = lofty::read_from_path(&path).unwrap();
        let tag = file.primary_tag().unwrap();
        assert_eq!(tag.title().unwrap(), "New title");
        assert_eq!(tag.artist().unwrap(), "New artist");
        assert_eq!(tag.album().unwrap(), "New album");
        assert_eq!(
            tag.get_string(ItemKey::AlbumArtist),
            Some("New album artist")
        );
        assert_eq!(tag.track(), Some(7));

        write(&path, Edit::default()).unwrap_err();
        write(
            &path,
            Edit {
                track: "7",
                ..Edit::default()
            },
        )
        .unwrap();
        let file = lofty::read_from_path(&path).unwrap();
        let tag = file.primary_tag().unwrap();
        assert!(tag.title().is_none());
        assert!(tag.artist().is_none());
    }

    #[test]
    fn several_artists_and_genres_round_trip() {
        let directory = tempfile::tempdir().unwrap();
        let wav = directory.path().join("song.wav");
        crate::audio::setup::tone(&wav, 48_000).unwrap();
        let opus = directory.path().join("song.opus");
        std::fs::copy("src/audio/testdata/sine-1s.opus", &opus).unwrap();
        for path in [&wav, &opus] {
            write_batch(
                path,
                BatchEdit {
                    artist: Some("First ; Second"),
                    genre: Some("Rock;Jazz"),
                    ..BatchEdit::default()
                },
            )
            .unwrap();
            let file = lofty::read_from_path(path).unwrap();
            let tag = file.primary_tag().unwrap();
            assert_eq!(
                joined(tag, ItemKey::TrackArtist),
                "First; Second",
                "{path:?}"
            );
            assert_eq!(joined(tag, ItemKey::Genre), "Rock; Jazz", "{path:?}");
            let info = crate::library::TrackInfo::read(path);
            assert_eq!(info.artist, "First; Second", "{path:?}");
            assert_eq!(info.genre, "Rock; Jazz", "{path:?}");
        }
    }

    #[test]
    fn embeds_and_extracts_a_cover_without_overwriting() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("song.opus");
        std::fs::copy("src/audio/testdata/sine-1s.opus", &path).unwrap();
        // Smallest valid PNG: 1x1 pixel.
        let png: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        embed_cover(&path, png).unwrap();
        embed_cover(&path, png).unwrap();
        let (data, extension) = embedded_cover(&path).unwrap();
        assert_eq!(extension, "png");
        assert_eq!(data, png);
        let file = lofty::read_from_path(&path).unwrap();
        assert_eq!(file.primary_tag().unwrap().picture_count(), 1);
        let saved = extract_cover(&path).unwrap();
        assert_eq!(std::fs::read(&saved).unwrap(), png);
        assert!(extract_cover(&path).unwrap_err().contains("already exists"));
        assert!(embed_cover(&path, b"not an image").is_err());
    }

    #[test]
    fn refuses_zero_and_negative_track_numbers() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("song.wav");
        crate::audio::setup::tone(&path, 48_000).unwrap();
        for invalid in ["0", "-1", "abc", ""] {
            let error = write(
                &path,
                Edit {
                    track: invalid,
                    ..Edit::default()
                },
            )
            .unwrap_err();
            assert!(error.contains("positive"), "accepted track {invalid:?}");
        }
    }

    #[test]
    fn batch_edit_only_touches_selected_fields() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("song.wav");
        crate::audio::setup::tone(&path, 48_000).unwrap();
        write(
            &path,
            Edit {
                title: "Original",
                artist: "Keep me",
                album: "Original album",
                album_artist: "Keep me",
                track: "3",
            },
        )
        .unwrap();

        write_batch(
            &path,
            BatchEdit {
                album: Some("New album"),
                genre: Some("Jazz"),
                year: Some("1959"),
                ..BatchEdit::default()
            },
        )
        .unwrap();
        let file = lofty::read_from_path(&path).unwrap();
        let tag = file.primary_tag().unwrap();
        assert_eq!(tag.title().unwrap(), "Original");
        assert_eq!(tag.artist().unwrap(), "Keep me");
        assert_eq!(tag.album().unwrap(), "New album");
        assert_eq!(tag.get_string(ItemKey::Genre), Some("Jazz"));
        assert_eq!(tag.date().map(|date| date.year), Some(1959));

        write_batch(
            &path,
            BatchEdit {
                genre: Some(""),
                ..BatchEdit::default()
            },
        )
        .unwrap();
        let file = lofty::read_from_path(&path).unwrap();
        assert!(
            file.primary_tag()
                .unwrap()
                .get_string(ItemKey::Genre)
                .is_none()
        );
    }

    #[test]
    fn batch_edit_validates_year_and_cue_tracks() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("song.wav");
        crate::audio::setup::tone(&path, 48_000).unwrap();
        for invalid in ["0", "abcd", "-1"] {
            let error = write_batch(
                &path,
                BatchEdit {
                    year: Some(invalid),
                    ..BatchEdit::default()
                },
            )
            .unwrap_err();
            assert!(error.contains("Year must be"), "accepted year {invalid:?}");
        }
        let error = write_batch(
            Path::new("Album/album.cue/1"),
            BatchEdit {
                genre: Some("Jazz"),
                ..BatchEdit::default()
            },
        )
        .unwrap_err();
        assert!(error.contains("source audio"));
    }

    #[test]
    fn refuses_to_edit_a_virtual_cue_track() {
        let error = write(
            Path::new("Album/album.cue/1"),
            Edit {
                track: "1",
                ..Edit::default()
            },
        )
        .unwrap_err();
        assert!(error.contains("source audio"));
    }
}
