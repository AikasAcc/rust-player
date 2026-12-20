use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, hash_map::Entry},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Listening {
    pub history: Vec<Play>,
    #[serde(default)]
    pub(crate) stats: crate::ui::stats::Stats,
    #[serde(deserialize_with = "read_songs")]
    pub songs: HashMap<PathBuf, Song>,
    pub artists: HashMap<String, Artist>,
    /// `song_identity` → the spelling stored in `songs`. Finding a song by
    /// comparing every saved path made loading quadratic: about 0.75 s for
    /// 1,500 songs, before the window could appear.
    #[serde(skip)]
    song_keys: HashMap<Box<str>, Box<Path>>,
}

/// JSON maps have no size hint. Collecting entries first lets the final map
/// reserve once instead of repeatedly hashing every path as it grows.
fn read_songs<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<HashMap<PathBuf, Song>, D::Error> {
    struct Songs;
    impl<'de> serde::de::Visitor<'de> for Songs {
        type Value = HashMap<PathBuf, Song>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a map of paths to listening statistics")
        }

        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut map: A,
        ) -> Result<Self::Value, A::Error> {
            let mut entries = Vec::<(PathBuf, Song)>::new();
            while let Some(entry) = map.next_entry()? {
                entries.push(entry);
            }
            Ok(entries.into_iter().collect())
        }
    }
    deserializer.deserialize_map(Songs)
}

pub struct Rankings {
    pub songs: Vec<PathBuf>,
    pub artists: Vec<String>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Play {
    pub title: String,
    pub artist: String,
    pub time: u64,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Song {
    pub title: String,
    pub artist: String,
    pub plays: u64,
    /// Unix seconds of the first and latest play start; 0 when unknown.
    pub first: u64,
    pub last: u64,
    /// Unix seconds when the track was added to the library; 0 when unknown
    /// (tracks added before Rust Player recorded this).
    pub added: u64,
    /// Stars 1 to 5 given in Rust Player. `Some(0)` means the rating was
    /// cleared here, so a rating in the file's tag no longer counts; `None`
    /// leaves the tag's rating in charge.
    pub rating: Option<u8>,
}

/// The rating that counts: the one given in Rust Player, else the file's tag.
pub fn effective_rating(saved: Option<u8>, tag: Option<u8>) -> Option<u8> {
    saved.or(tag).filter(|stars| (1..=5).contains(stars))
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Artist {
    pub name: String,
    pub plays: u64,
}

impl Listening {
    pub fn rankings(&self) -> Rankings {
        // Songs that were only added or rated have no plays to rank.
        let mut songs: Vec<_> = self
            .songs
            .iter()
            .filter(|(_, song)| song.plays > 0)
            .collect();
        songs.sort_unstable_by(|(path_a, a), (path_b, b)| {
            b.plays
                .cmp(&a.plays)
                .then_with(|| a.title.cmp(&b.title))
                .then_with(|| a.artist.cmp(&b.artist))
                .then_with(|| path_a.cmp(path_b))
        });
        let mut artists: Vec<_> = self.artists.iter().collect();
        artists.sort_unstable_by(|(key_a, a), (key_b, b)| {
            b.plays
                .cmp(&a.plays)
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| key_a.cmp(key_b))
        });
        Rankings {
            songs: songs.into_iter().map(|(path, _)| path.clone()).collect(),
            artists: artists.into_iter().map(|(key, _)| key.clone()).collect(),
        }
    }

    pub fn load(path: &Path) -> std::io::Result<Self> {
        match std::fs::read(path) {
            Ok(bytes) => {
                let mut loaded: Self = serde_json::from_slice(&bytes)?;
                loaded.merge_duplicate_songs();
                loaded.backfill_play_times();
                Ok(loaded)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    /// Merges spellings of one file saved by older versions and builds the
    /// lookup index. Each key is made once and the songs stay where they are;
    /// only the rare spellings of one file are sorted, so the surviving
    /// spelling stays deterministic. Sorting and moving every song took about
    /// 0.65 s of the start-up with 250,000 songs.
    fn merge_duplicate_songs(&mut self) {
        let mut keys: HashMap<Box<str>, Box<Path>> = HashMap::with_capacity(self.songs.len());
        let mut clashes: HashMap<Box<str>, Vec<PathBuf>> = HashMap::new();
        for path in self.songs.keys() {
            match keys.entry(crate::library::song_identity(path).into_boxed_str()) {
                Entry::Vacant(entry) => {
                    entry.insert(path.as_path().into());
                }
                Entry::Occupied(entry) => clashes
                    .entry(entry.key().clone())
                    .or_default()
                    .push(path.clone()),
            }
        }
        for (key, mut paths) in clashes {
            if let Some(first) = keys.get(&key) {
                paths.push(first.to_path_buf());
            }
            paths.sort_unstable();
            let mut group = paths.into_iter().filter_map(|path| {
                let song = self.songs.remove(&path)?;
                Some((path, song))
            });
            let Some((survivor, mut existing)) = group.next() else {
                continue;
            };
            for (_, song) in group {
                existing.plays = existing.plays.saturating_add(song.plays);
                existing.merge_times(&song);
                if existing.title.trim().is_empty() {
                    existing.title = song.title;
                }
                if existing.artist.trim().is_empty() {
                    existing.artist = song.artist;
                }
            }
            self.songs.insert(survivor.clone(), existing);
            keys.insert(key, survivor.into_boxed_path());
        }
        self.song_keys = keys;
    }

    /// Songs saved before play times were recorded get them from the
    /// history, matched by title and artist. The history keeps only the
    /// latest 1,000 plays, so older first plays stay approximate.
    fn backfill_play_times(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let mut times: HashMap<(&str, &str), (u64, u64)> = HashMap::new();
        for play in &self.history {
            let entry = times
                .entry((play.title.as_str(), play.artist.as_str()))
                .or_insert((play.time, play.time));
            entry.0 = entry.0.min(play.time);
            entry.1 = entry.1.max(play.time);
        }
        for song in self.songs.values_mut() {
            if song.last == 0
                && song.plays > 0
                && let Some(&(first, last)) =
                    times.get(&(song.title.as_str(), song.artist.as_str()))
            {
                song.first = first;
                song.last = last;
            }
        }
    }

    /// Play count and times of the track at `path`, for queries.
    pub fn stats(&self, path: &Path) -> crate::search::Stats {
        self.song(path)
            .map_or_else(Default::default, |song| crate::search::Stats {
                plays: song.plays,
                first: song.first,
                last: song.last,
                added: song.added,
                rating: song.rating,
            })
    }

    /// Rates the track at `path` with 1 to 5 stars; 0 clears the rating.
    pub fn set_rating(&mut self, path: &Path, stars: u8) {
        let key = self.song_key(path);
        self.songs.entry(key).or_default().rating = Some(stars.min(5));
    }

    /// Notes `time` as the date added for tracks that have none yet.
    /// Returns true when any track was new.
    pub fn mark_added<'a>(&mut self, paths: impl IntoIterator<Item = &'a Path>, time: u64) -> bool {
        let mut changed = false;
        for path in paths {
            let key = self.song_key(path);
            let song = self.songs.entry(key).or_default();
            if song.added == 0 {
                song.added = time;
                changed = true;
            }
        }
        changed
    }

    /// Statistics of the song at `path`, whatever spelling was saved.
    pub fn song(&self, path: &Path) -> Option<&Song> {
        // Each file has one entry in `songs`, so an exact match is that file;
        // it skips building the key, which made rating sorts and queries
        // over a large library slow.
        if let Some(song) = self.songs.get(path) {
            return Some(song);
        }
        let saved = self
            .song_keys
            .get(crate::library::song_identity(path).as_str())?;
        self.songs.get(saved.as_ref())
    }

    /// Moves a song's statistics to its new path after a rename. Plays merge
    /// if the new path already has statistics of its own.
    pub fn rename_song(&mut self, old: &Path, new: &Path) -> bool {
        let Some(saved) = self
            .song_keys
            .remove(crate::library::song_identity(old).as_str())
        else {
            return false;
        };
        let Some(song) = self.songs.remove(saved.as_ref()) else {
            return false;
        };
        let key = self.song_key(new);
        match self.songs.get_mut(&key) {
            Some(existing) => {
                existing.plays += song.plays;
                existing.merge_times(&song);
            }
            None => {
                self.songs.insert(key, song);
            }
        }
        true
    }

    /// The saved spelling of `path`, or `path` itself for a new song.
    fn song_key(&mut self, path: &Path) -> PathBuf {
        self.song_keys
            .entry(crate::library::song_identity(path).into_boxed_str())
            .or_insert_with(|| path.into())
            .to_path_buf()
    }

    /// Kept for persistence tests; production writes go through `save_worker`.
    #[cfg(test)]
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        crate::library::save_json(self, path)
    }

    pub fn record(&mut self, path: PathBuf, title: &str, artist: &str) {
        self.history.push(Play {
            title: title.into(),
            artist: artist.into(),
            time: now(),
        });
        if self.history.len() > 1000 {
            self.history.drain(..self.history.len() - 1000);
        }
        let key = self.song_key(&path);
        let time = now();
        let song = self.songs.entry(key).or_insert_with(|| Song {
            title: title.into(),
            artist: artist.into(),
            first: time,
            ..Song::default()
        });
        song.title = title.into();
        song.artist = artist.into();
        song.plays += 1;
        if song.first == 0 {
            song.first = time;
        }
        song.last = time;
        if !artist.trim().is_empty() {
            let artist = self
                .artists
                .entry(artist.trim().to_lowercase())
                .or_insert_with(|| Artist {
                    name: artist.trim().into(),
                    plays: 0,
                });
            artist.plays += 1;
        }
    }
}

impl Song {
    /// Keeps the earliest first play and date added, the latest last play,
    /// and a rating if only `other` has one.
    fn merge_times(&mut self, other: &Song) {
        let earliest = |a: u64, b: u64| match (a, b) {
            (0, time) | (time, 0) => time,
            (a, b) => a.min(b),
        };
        self.first = earliest(self.first, other.first);
        self.added = earliest(self.added, other.added);
        self.last = self.last.max(other.last);
        if self.rating.is_none() {
            self.rating = other.rating;
        }
    }
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn age(secs: u64) -> String {
    match secs {
        0..60 => "Just now".into(),
        60..3600 => format!("{} min ago", secs / 60),
        3600..86400 => format!("{} h ago", secs / 3600),
        _ => format!("{} d ago", secs / 86400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn plays_record_first_and_last_time_and_old_songs_are_backfilled() -> std::io::Result<()> {
        let mut listening = Listening::default();
        listening.record(PathBuf::from("a.flac"), "A", "X");
        let song = listening
            .song(Path::new("A.FLAC"))
            .or(listening.song(Path::new("a.flac")));
        let song = song.expect("recorded song");
        assert_eq!(song.plays, 1);
        assert!(song.first > 0 && song.first == song.last);

        // A file written before play times existed: songs without times,
        // history with two plays of the same title and artist.
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("listening.json");
        fs::write(
            &path,
            r#"{"history":[{"title":"B","artist":"Y","time":100},{"title":"B","artist":"Y","time":300}],
                "songs":{"b.flac":{"title":"B","artist":"Y","plays":2}}}"#,
        )?;
        let loaded = Listening::load(&path)?;
        let song = loaded.song(Path::new("b.flac")).expect("loaded song");
        assert_eq!((song.first, song.last), (100, 300));
        Ok(())
    }

    #[test]
    fn load_returns_default_for_missing_file() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("listening.json");
        let loaded = Listening::load(&path)?;
        assert!(loaded.history.is_empty());
        assert!(loaded.songs.is_empty());
        assert!(loaded.artists.is_empty());
        Ok(())
    }

    #[test]
    fn load_reports_invalid_json_for_backup_handling() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("listening.json");
        fs::write(&path, b"{not json")?;
        assert!(Listening::load(&path).is_err());
        Ok(())
    }

    #[test]
    fn load_applies_defaults_to_partial_json() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("listening.json");
        fs::write(&path, b"{}")?;
        let loaded = Listening::load(&path)?;
        assert!(loaded.history.is_empty());
        assert!(loaded.songs.is_empty());
        assert!(loaded.artists.is_empty());
        Ok(())
    }

    #[test]
    fn load_applies_defaults_to_partial_nested_entries() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("listening.json");
        fs::write(
            &path,
            br#"{"history":[{"title":"T"}],"songs":{"x.flac":{"title":"T"}},"artists":{"a":{}}}"#,
        )?;
        let loaded = Listening::load(&path)?;
        assert_eq!(loaded.history[0].artist, "");
        assert_eq!(loaded.history[0].time, 0);
        assert_eq!(loaded.songs[&PathBuf::from("x.flac")].plays, 0);
        assert_eq!(loaded.artists["a"].name, "");
        Ok(())
    }

    #[test]
    fn the_same_spelling_counts_as_one_song() {
        let mut data = Listening::default();
        let path = PathBuf::from("Music/Song.flac");
        data.record(path.clone(), "Song", "Artist");
        data.record(path.clone(), "Song", "Artist");
        assert_eq!(data.songs.len(), 1);
        assert_eq!(data.songs[&path].plays, 2);
    }

    #[cfg(windows)]
    #[test]
    fn different_windows_spellings_of_one_file_count_as_one_song() {
        let mut data = Listening::default();
        data.record(PathBuf::from(r"C:\Music\Song.flac"), "Song", "Artist");
        data.record(PathBuf::from("c:/music/song.flac"), "Song", "Artist");
        assert_eq!(data.songs.len(), 1);
        assert_eq!(data.songs.values().next().unwrap().plays, 2);
    }

    #[cfg(windows)]
    #[test]
    fn load_merges_old_duplicate_spellings() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("listening.json");
        fs::write(
            &path,
            br#"{"songs":{"C:\\Music\\Song.flac":{"title":"Song","plays":2},"c:/music/song.flac":{"title":"Song","plays":3}}}"#,
        )?;
        let loaded = Listening::load(&path)?;
        assert_eq!(loaded.songs.len(), 1);
        assert_eq!(loaded.songs.values().next().unwrap().plays, 5);
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn a_play_after_loading_counts_on_the_saved_spelling() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("listening.json");
        fs::write(
            &path,
            br#"{"songs":{"C:\\Music\\Song.flac":{"title":"Song","plays":2}}}"#,
        )?;
        let mut loaded = Listening::load(&path)?;
        loaded.record(PathBuf::from("c:/music/SONG.flac"), "Song", "Artist");
        assert_eq!(loaded.songs.len(), 1);
        assert_eq!(loaded.songs[&PathBuf::from(r"C:\Music\Song.flac")].plays, 3);
        Ok(())
    }

    #[test]
    fn many_distinct_songs_load_without_merging() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("listening.json");
        let mut data = Listening::default();
        for index in 0..5_000 {
            data.record(PathBuf::from(format!("track-{index}.flac")), "T", "A");
        }
        data.save(&path)?;
        let loaded = Listening::load(&path)?;
        assert_eq!(loaded.songs.len(), 5_000);
        assert_eq!(loaded.song_keys.len(), 5_000);
        Ok(())
    }

    #[test]
    fn save_and_load_round_trip_keeps_history_limit() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("nested").join("listening.json");
        let mut data = Listening::default();
        for index in 0..1001 {
            data.record(
                PathBuf::from(format!("track-{index}.flac")),
                &format!("Title {index}"),
                "Artist",
            );
        }
        assert_eq!(data.history.len(), 1000);
        assert_eq!(data.songs.len(), 1001);

        data.save(&path)?;
        let loaded = Listening::load(&path)?;

        assert_eq!(loaded.history.len(), 1000);
        assert_eq!(loaded.songs.len(), 1001);
        assert_eq!(loaded.artists.len(), 1);
        let rankings = loaded.rankings();
        assert_eq!(rankings.songs.len(), 1001);
        assert_eq!(rankings.artists, ["artist"]);
        Ok(())
    }

    // Windows path rules: drive letters, backslashes, case-insensitive names.
    #[cfg(windows)]
    #[test]
    fn ratings_and_dates_added_are_kept_and_follow_renames() -> std::io::Result<()> {
        let mut data = Listening::default();
        let a = PathBuf::from("Music/a.flac");
        assert!(data.mark_added([a.as_path()], 100));
        assert!(!data.mark_added([Path::new("MUSIC/A.FLAC")], 200));
        data.set_rating(&a, 4);
        assert_eq!(data.stats(&a).added, 100);
        assert_eq!(data.stats(&a).rating, Some(4));
        // A song that was only added or rated is not among the most played.
        assert!(data.rankings().songs.is_empty());
        data.record(a.clone(), "A", "X");
        assert_eq!(data.rankings().songs.len(), 1);

        let b = PathBuf::from("Music/b.flac");
        data.mark_added([b.as_path()], 50);
        assert!(data.rename_song(&a, &b));
        let stats = data.stats(&b);
        assert_eq!((stats.plays, stats.added, stats.rating), (1, 50, Some(4)));

        let temp = tempfile::tempdir()?;
        let path = temp.path().join("listening.json");
        data.set_rating(&b, 0);
        data.save(&path)?;
        let loaded = Listening::load(&path)?;
        assert_eq!(loaded.stats(&b).rating, Some(0));
        assert_eq!(loaded.stats(&b).added, 50);
        Ok(())
    }
}
