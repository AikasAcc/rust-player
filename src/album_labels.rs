//! Shared album labels for the grid, playlist headings and album tree.
//! Never change the tags used for search, track rows, or playback.
use crate::{library::TrackInfo, tagging, title_format::Fields};
use std::collections::HashMap;

fn credit(t: &TrackInfo) -> &str {
    match t.album_artist.trim() {
        "" => t.artist.trim(),
        artist => artist,
    }
}

pub fn lead(artist: &str) -> &str {
    tagging::split_values(artist).next().unwrap_or_default()
}

fn key(t: &TrackInfo) -> (&str, &str) {
    (t.album.trim(), lead(credit(t)))
}

struct Label {
    artist: String,
    year: Option<u16>,
    conflicting_years: bool,
}

pub struct Labels<'a>(HashMap<(&'a str, &'a str), Label>);

impl<'a> Labels<'a> {
    pub fn new(tracks: impl Iterator<Item = &'a TrackInfo> + Clone, dates: bool) -> Self {
        // Only albums with multiple credits or a date need reconciliation.
        let mut labels = HashMap::new();
        for t in tracks.clone() {
            if (credit(t).contains(';') || (dates && t.year.is_some()))
                && !t.album.trim().is_empty()
            {
                labels.entry(key(t)).or_insert_with(|| Label {
                    artist: credit(t).to_owned(),
                    year: t.year,
                    conflicting_years: false,
                });
            }
        }
        if !labels.is_empty() {
            for t in tracks {
                let Some(label) = labels.get_mut(&key(t)) else {
                    continue;
                };
                // Keep shared partners, dropping only the varying suffix.
                if label.artist.contains(';') && label.artist != credit(t) {
                    label.artist = tagging::split_values(&label.artist)
                        .zip(tagging::split_values(credit(t)))
                        .take_while(|(a, b)| a == b)
                        .map(|(name, _)| name)
                        .collect::<Vec<_>>()
                        .join(tagging::SEPARATOR);
                }
                if let Some(year) = t.year {
                    label.conflicting_years |= label.year.is_some_and(|y| y != year);
                    label.year = Some(year);
                }
            }
        }
        Self(labels)
    }

    pub fn artist<'b>(&'b self, t: &'b TrackInfo) -> &'b str {
        if self.0.is_empty() {
            return credit(t);
        }
        self.0.get(&key(t)).map_or_else(|| credit(t), |l| &l.artist)
    }

    pub fn fields<'b>(
        &'b self,
        track: &'b TrackInfo,
        original: &'b dyn Fields,
        dates: bool,
    ) -> impl Fields + 'b {
        let year = if dates {
            match self.0.get(&key(track)) {
                Some(l) if l.conflicting_years => None,
                Some(l) => l.year,
                None => track.year,
            }
        } else {
            track.year
        };
        GroupFields {
            original,
            artist: self.artist(track),
            album: track.album.trim(),
            year,
        }
    }
}

struct GroupFields<'a> {
    original: &'a dyn Fields,
    artist: &'a str,
    album: &'a str,
    year: Option<u16>,
}

impl Fields for GroupFields<'_> {
    fn field(&self, name: &str) -> Option<String> {
        match name.strip_prefix('_').unwrap_or(name) {
            "album artist" | "albumartist" => Some(self.artist.to_owned()),
            "album" => Some(self.album.to_owned()),
            "date" | "year" => Some(self.year.map(|year| year.to_string()).unwrap_or_default()),
            _ => self.original.field(name),
        }
    }
}
