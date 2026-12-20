//! Service playlists become ordinary library lists. Never send a web page to an audio decoder.
use super::{
    Result, Service,
    api::{Client, List, Track},
};
use crate::{
    library::{Library, Sort, TrackInfo},
    metadata_cache::Indexed,
    stream::{self, MediaTrack},
};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::Duration,
};

const PREFIX: &str = "https://music-service.invalid/";
pub(crate) fn unavailable(path: &Path) -> bool {
    path.to_str().is_some_and(|s| s.starts_with(PREFIX))
}
pub(super) struct Snapshot {
    pub source_id: String,
    pub source_ids: Vec<Option<String>>,
    pub name: String,
    pub songs: Vec<MediaTrack>,
}
fn spotify_id(raw: &str) -> Option<String> {
    Service::Spotify.key(raw).filter(|id| id.len() == 22)
}
pub(crate) fn spotify_track(path: &Path) -> Option<String> {
    let url = stream::url(path);
    let id = url
        .strip_prefix("https://music-service.invalid/spotify/track/")
        .or_else(|| url.strip_prefix("https://music-service.invalid/spotify/web/"))?
        .split('?')
        .next()?;
    if id.len() != 22 {
        return None;
    }
    spotify_id(id)
}

pub(crate) fn widget_track(path: &Path) -> Option<String> {
    if let Some(raw) =
        stream::url(path).strip_prefix("https://music-service.invalid/soundcloud/track/")
    {
        return raw
            .parse::<u64>()
            .ok()
            .filter(|n| *n != 0)
            .map(|id| format!("sc{id}"));
    }
    None
}
impl Client {
    pub(super) fn snapshot(&self, list: List) -> Result<Snapshot> {
        let mut next = None;
        let mut seen = HashSet::new();
        let mut songs = Vec::new();
        let mut source_ids = vec![];
        loop {
            let page = self.load(Some(&list), next)?;
            if self.service == Service::Spotify {
                source_ids.extend(page.songs.iter().map(|t| {
                    spotify_id(&t.id).map(|id| {
                        if t.entry.is_empty() {
                            id
                        } else {
                            format!("{id}?art={}", t.entry)
                        }
                    })
                }));
            } else if self.service == Service::SoundCloud {
                source_ids.extend(page.songs.iter().map(|t| Service::SoundCloud.key(&t.id)));
            } else if self.service == Service::YouTube {
                source_ids.extend(page.songs.iter().map(|t| Service::YouTube.key(&t.id)));
            }
            songs.extend(page.songs.into_iter().map(Track::metadata));
            next = page.more;
            let Some(cursor) = &next else { break };
            if !seen.insert(cursor.clone()) || seen.len() >= 2000 {
                return Err("Playlist pagination incomplete. Nothing imported.".into());
            }
        }
        Ok(Snapshot {
            source_id: if self.service == Service::Spotify && list.id.is_empty() {
                "spotify:liked".into()
            } else {
                list.id
            },
            source_ids,
            name: list.name,
            songs,
        })
    }
}
impl Track {
    fn metadata(self) -> MediaTrack {
        MediaTrack {
            title: if self.title.is_empty() {
                format!("Unavailable track {}", self.id)
            } else {
                self.title
            },
            artist: self.artist,
            album: self.album,
            duration: self.millis.map(Duration::from_millis),
            number: None,
        }
    }
}
fn normalize(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}
fn key(title: &str, artist: &str) -> (String, String) {
    let artist = artist.strip_suffix(" - Topic").unwrap_or(artist);
    (normalize(title), normalize(artist).replace("; ", ", "))
}
fn csv_songs(data: &[u8], source_ids: &mut Vec<Option<String>>) -> Result<Vec<MediaTrack>> {
    let first = data.split(|b| *b == b'\n').next().unwrap_or_default();
    let delim = (*b",;\t")
        .into_iter()
        .max_by_key(|sep| first.iter().filter(|c| *c == sep).count())
        .unwrap();
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(delim)
        .trim(csv::Trim::All)
        .from_reader(data);
    let cols = reader
        .headers()
        .map_err(|_| "Invalid CSV header.")?
        .iter()
        .map(|s| normalize(s).replace('_', " "))
        .collect::<Vec<_>>();
    let find = |names: &[&str]| {
        names
            .iter()
            .find_map(|name| cols.iter().position(|c| c == name))
    };
    let title = find(&[
        "track name",
        "title",
        "track",
        "song",
        "video title",
        "track title",
        "name",
    ])
    .ok_or("CSV needs a Title or Track Name column. IDs alone do not include song information.")?;
    let artist = find(&[
        "artist name(s)",
        "artist",
        "artists",
        "artist name",
        "channel title",
        "channel",
        "uploader",
        "username",
    ]);
    let album = find(&["album name", "album"]);
    let uri = find(&[
        "track uri",
        "spotify uri",
        "spotify track uri",
        "track url",
        "spotify url",
        "track id",
        "uri",
    ]);
    let ms = find(&["duration (ms)", "duration ms", "durationms"]);
    let mut tracks = Vec::new();
    for row in reader.records() {
        let row = row.map_err(|e| format!("Invalid CSV row: {e}"))?;
        let field = |i: Option<usize>| i.and_then(|n| row.get(n)).unwrap_or_default().to_owned();
        let title = field(Some(title));
        if title.is_empty() {
            continue;
        }
        source_ids.push(spotify_id(&field(uri)));
        tracks.push(MediaTrack {
            title,
            artist: field(artist),
            album: field(album),
            duration: field(ms).parse().ok().map(Duration::from_millis),
            number: None,
        });
    }
    Ok(tracks)
}
fn json_lists(data: &[u8], name: &str) -> Result<Vec<Snapshot>> {
    let root: Value = serde_json::from_slice(data).map_err(|_| "Invalid JSON export.")?;
    let lists = root["playlists"]
        .as_array()
        .map_or_else(|| std::slice::from_ref(&root), Vec::as_slice);
    let mut result = Vec::new();
    for list in lists {
        let Some(rows) = list
            .get("items")
            .or_else(|| list.get("tracks"))
            .unwrap_or(list)
            .as_array()
        else {
            continue;
        };
        let mut songs = Vec::new();
        let mut source_ids = vec![];
        for row in rows {
            let t = row.get("track").filter(|v| v.is_object()).unwrap_or(row);
            let meta = t.get("snippet").unwrap_or(t);
            let text = |keys: &[&str]| {
                keys.iter()
                    .find_map(|k| meta.get(k)?.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_owned()
            };
            let title = text(&[
                "master_metadata_track_name",
                "trackName",
                "track",
                "title",
                "name",
            ]);
            if title.is_empty() {
                continue;
            }
            let mut artist = text(&[
                "master_metadata_album_artist_name",
                "artistName",
                "artist",
                "videoOwnerChannelTitle",
                "channelTitle",
            ]);
            if artist.is_empty() {
                artist = t["user"]["username"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
            }
            if let Some(artists) = t["artists"].as_array() {
                artist = artists
                    .iter()
                    .filter_map(|a| a.as_str().or_else(|| a["name"].as_str()))
                    .collect::<Vec<_>>()
                    .join(", ");
            }
            let album = t["album"]["name"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    text(&["master_metadata_album_album_name", "albumName", "album"])
                });
            source_ids.push(spotify_id(&text(&[
                "trackUri",
                "spotify_track_uri",
                "uri",
                "trackURI",
                "trackUrl",
                "id",
            ])));
            songs.push(MediaTrack {
                title,
                artist,
                album,
                duration: t["duration_ms"].as_u64().map(Duration::from_millis),
                number: None,
            });
        }
        if !songs.is_empty()
            || (rows.is_empty() && root["playlists"].is_array() && list["name"].is_string())
        {
            result.push(Snapshot {
                source_ids,
                source_id: String::new(),
                name: list["name"].as_str().unwrap_or(name).into(),
                songs,
            });
        }
    }
    Ok(result)
}
fn spotify_archive(path: &Path) -> Result<Vec<Snapshot>> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(file).map_err(|_| "Cannot read the Spotify ZIP.")?;
    let mut remaining = 64 * 1024 * 1024u64;
    let mut lists = vec![];
    if zip.len() > 10000 {
        return Err("Too many files in the archive.".into());
    }
    for i in 0..zip.len() {
        let entry = zip.by_index(i).map_err(|_| "Cannot open ZIP entry.")?;
        let filename = entry
            .name()
            .map_err(|_| "Invalid ZIP file name.")?
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let library = filename == "yourlibrary.json";
        if !library && (!filename.starts_with("playlist") || !filename.ends_with(".json")) {
            continue;
        }
        let mut bytes = vec![];
        entry
            .take(remaining + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "Could not read playlists.")?;
        remaining = remaining
            .checked_sub(bytes.len() as u64)
            .ok_or("Playlist data exceeds 64 MB.")?;
        let data = bytes.strip_prefix(&[239, 187, 191]).unwrap_or(&bytes);
        if library {
            let root: Value =
                serde_json::from_slice(data).map_err(|_| "Invalid YourLibrary.json.")?;
            if root["tracks"].as_array().is_some_and(|t| !t.is_empty()) {
                lists.extend(json_lists(data, "Liked Songs")?);
            }
        } else {
            lists.extend(json_lists(data, "Spotify playlist")?);
        }
    }
    if lists.is_empty() {
        return Err("No Playlist JSON files with tracks in this archive.".into());
    }
    Ok(lists)
}
pub(super) fn exported(path: &Path) -> Result<Vec<Snapshot>> {
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
    {
        return spotify_archive(path);
    }
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Imported tracks");
    if path.metadata().map_err(|e| e.to_string())?.len() > 64 * 1024 * 1024 {
        return Err("Export exceeds 64 MB.".into());
    }
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    let data = data.strip_prefix(&[239, 187, 191]).unwrap_or(&data);
    if path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("json"))
    {
        return json_lists(data, name);
    }
    let mut source_ids = vec![];
    let songs = csv_songs(data, &mut source_ids)?;
    Ok(vec![Snapshot {
        source_id: String::new(),
        name: name.into(),
        songs,
        source_ids,
    }])
}
type MatchIndex = HashMap<(String, String), Vec<(PathBuf, TrackInfo)>>;
fn resolve(index: &MatchIndex, song: &MediaTrack) -> Option<PathBuf> {
    if song.artist.trim().is_empty() {
        return None;
    }
    let candidates = index.get(&key(&song.title, &song.artist))?;
    let mut best = None;
    let mut highest = 0;
    for (path, info) in candidates {
        let mut score = 1;
        if let Some((a, b)) = song.duration.zip(info.duration) {
            if a.abs_diff(b) > Duration::from_secs(3) {
                continue;
            }
            score += 2;
        }
        if !song.album.is_empty() && normalize(&song.album) == normalize(&info.album) {
            score += 4;
        }
        if !stream::is_stream(path) {
            score += 8;
        }
        if score > highest {
            highest = score;
            best = Some(path);
        } else if score == highest {
            best = None;
        }
    }
    best.cloned()
}
pub(super) struct Import {
    pub(super) lists: Vec<(String, Vec<PathBuf>, super::Link)>,
    pub(super) matched: usize,
    pub(super) total: usize,
}
pub(super) fn prepare(
    service: Service,
    lists: Vec<Snapshot>,
    paths: Vec<PathBuf>,
    rx: std::sync::mpsc::Receiver<Indexed>,
) -> Result<Import> {
    let infos = match rx.recv().map_err(|_| "Library index unavailable.")? {
        Indexed::Tracks(v) => v,
        Indexed::Ready(_, v) => v.tracks,
    };
    let mut index = MatchIndex::new();
    for (path, info) in paths.into_iter().zip(infos) {
        if service == Service::YouTube && stream::is_stream(&path) {
            continue;
        }
        if !info.missing && !info.artist.is_empty() {
            index
                .entry(key(&info.title, &info.artist))
                .or_default()
                .push((path, info));
        }
    }
    let mut import = Import {
        lists: vec![],
        matched: 0,
        total: 0,
    };
    for list in lists {
        if list.songs.is_empty() && list.source_id.is_empty() && service != Service::Spotify {
            continue;
        }
        let mut tracks = Vec::new();
        let mut youtube_fallbacks = std::collections::BTreeMap::new();
        let mut ids = list.source_ids.into_iter();

        for song in list.songs {
            let id = ids.next().flatten();
            import.total += 1;
            let video = id
                .as_ref()
                .filter(|v| {
                    service == Service::YouTube
                        && v.len() == 11
                        && v.bytes()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
                })
                .map(|v| format!("{PREFIX}catalog/video/{v}"));
            if let Some(path) = resolve(&index, &song) {
                if let Some(url) = video {
                    youtube_fallbacks.insert(path.clone(), stream::media_entry(&url, &song));
                }
                import.matched += 1;
                tracks.push(path);
            } else {
                let url = match (service, id) {
                    (Service::YouTube, _) => {
                        video.unwrap_or_else(|| format!("{PREFIX}2/{}", rand::random::<u64>()))
                    }
                    (Service::Spotify, Some(id)) => format!("{PREFIX}spotify/track/{id}"),

                    (Service::SoundCloud, Some(id)) if id.parse::<u64>().is_ok() => {
                        format!("{PREFIX}soundcloud/track/{id}")
                    }
                    _ => format!("{PREFIX}{}/{}", service as usize, rand::random::<u64>()),
                };
                tracks.push(stream::media_entry(&url, &song));
            }
        }
        import.lists.push((
            format!("{} · {}", service.details().0, list.name),
            tracks,
            super::Link {
                youtube_fallbacks,
                service,

                fingerprint: None,
                cover: None,
                id: list.source_id,
                hidden: false,
            },
        ));
    }
    if import.lists.is_empty() {
        return Err("No titled songs in this export or playlist.".into());
    }
    Ok(import)
}
fn same_playlist(a: &[PathBuf], b: &[PathBuf]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(left, right)| {
            left == right
                || (unavailable(left)
                    && unavailable(right)
                    && spotify_track(left).is_none()
                    && spotify_track(right).is_none()
                    && left
                        .to_str()
                        .and_then(|s| s.split_once('#'))
                        .is_some_and(|(_, data)| {
                            right
                                .to_str()
                                .and_then(|s| s.split_once('#'))
                                .is_some_and(|(_, other)| data == other)
                        }))
        })
}
fn fingerprint(paths: &[PathBuf]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut state = std::collections::hash_map::DefaultHasher::new();
    paths.hash(&mut state);
    state.finish()
}
fn replace_synced(list: &mut crate::library::Playlist, tracks: Vec<PathBuf>) {
    let mut available = HashMap::<_, Vec<_>>::new();
    for (path, id) in list.tracks.iter().zip(&list.ids).rev() {
        available.entry(path).or_default().push(*id);
    }
    list.ids = tracks
        .iter()
        .map(|path| {
            available
                .get_mut(path)
                .and_then(Vec::pop)
                .unwrap_or_else(|| crate::library::TrackId(rand::random()))
        })
        .collect();
    list.tracks = tracks;
}
pub(super) fn audio_match(
    paths: Vec<PathBuf>,
    indexed: Indexed,
    song: &MediaTrack,
) -> Option<PathBuf> {
    let tracks = match indexed {
        Indexed::Tracks(v) => v,
        Indexed::Ready(_, view) => view.tracks,
    };
    let wanted = key(&song.title, &song.artist);
    if wanted.0.is_empty() || wanted.1.is_empty() {
        return None;
    }
    let candidates = paths
        .into_iter()
        .zip(tracks)
        .filter(|(path, info)| {
            !info.missing
                && key(&info.title, &info.artist) == wanted
                && (crate::jellyfin::is_entry(path) || (!stream::is_stream(path) && path.is_file()))
        })
        .collect();
    resolve(&MatchIndex::from([(wanted, candidates)]), song)
}

pub(super) fn audio_paths(library: &Library) -> Vec<PathBuf> {
    let mut unique = HashSet::new();
    library
        .playlists
        .iter()
        .flat_map(|p| &p.tracks)
        .filter(|p| (!stream::is_stream(p) || crate::jellyfin::is_entry(p)) && unique.insert(*p))
        .cloned()
        .collect()
}
impl crate::Player {
    pub(crate) fn poll_music_services(&mut self, ctx: &eframe::egui::Context) {
        for provider in [Service::YouTube, Service::Spotify] {
            let account = &mut self.dialogs.services.accounts[provider as usize];
            if let Some((id, path)) = account.confirmed_video.take()
                && let Some((index, list)) =
                    self.library
                        .playlists
                        .iter_mut()
                        .enumerate()
                        .find(|(_, p)| {
                            p.service.as_ref().is_some_and(|s| {
                                s.service == provider && s.id == id && !id.is_empty()
                            })
                        })
                && let Some(link) = &mut list.service
            {
                if link.fingerprint == Some(fingerprint(&list.tracks)) {
                    list.tracks.push(path);
                    link.fingerprint = Some(fingerprint(&list.tracks));
                    self.library.rebuild_locations();
                    self.views.remove(&index);
                    self.indexing.remove(&index);
                    self.library_generation += 1;
                    self.request_index(index, ctx);
                    self.save();
                } else {
                    account.notice = Some(format!(
                        "Saved to {}. Local changes kept.",
                        provider.details().0
                    ));
                }
            }
            if let Some(message) = self.dialogs.services.accounts[provider as usize]
                .notice
                .take()
            {
                self.show_notice(message);
            }
        }
        let services = &mut self.dialogs.services;
        let mut revealed = false;
        for (i, s) in [Service::Spotify, Service::SoundCloud, Service::YouTube]
            .into_iter()
            .enumerate()
        {
            let a = &mut services.accounts[i];
            if std::mem::take(&mut a.reveal) {
                self.library.service_collapsed[i] = false;
                revealed = true;
            }
            if let Some(lists) = a.pending.take() {
                let paths = audio_paths(&self.library);
                let rx = self.indexer.request(paths.clone(), ctx);
                a.run(ctx, move || {
                    prepare(s, lists, paths, rx).map(super::Reply::Imported)
                });
            }
        }
        if let Some(import) = services.accounts.iter_mut().find_map(|a| a.ready.take()) {
            services.open = false;
            services.web_open = false;
            let mut selected = None;
            let mut existing = HashSet::new();
            let mut changed_lists = vec![];
            let mut protected = false;
            for (name, tracks, mut link) in import.lists {
                if matches!(link.service, Service::Spotify | Service::YouTube)
                    && !link.id.is_empty()
                {
                    if link.service == Service::Spotify {
                        let account = &mut services.accounts[Service::Spotify as usize];
                        account.spotify.fetched.insert(link.id.clone());
                        link.cover = account
                            .lists
                            .lists
                            .iter()
                            .find(|l| l.id == link.id)
                            .and_then(|l| l.cover.clone())
                            .or(link.cover);
                    }
                    link.fingerprint = Some(fingerprint(&tracks));

                    if let Some((index, list)) =
                        self.library
                            .playlists
                            .iter_mut()
                            .enumerate()
                            .find(|(_, p)| {
                                p.service
                                    .as_ref()
                                    .is_some_and(|s| s.service == link.service && s.id == link.id)
                            })
                    {
                        selected = Some(index);
                        let old = list.service.as_ref().unwrap();
                        link.hidden = old.hidden;
                        if list.tracks != tracks {
                            if old.fingerprint != Some(fingerprint(&list.tracks)) {
                                protected = true;

                                continue;
                            }
                            replace_synced(list, tracks);
                            changed_lists.push(index);
                        }
                        list.service = Some(link);
                        continue;
                    }
                }
                if link.service == Service::SoundCloud
                    && !link.id.is_empty()
                    && let Some(index) = self.library.playlists.iter().position(|p| {
                        p.service
                            .as_ref()
                            .is_some_and(|s| s.service == link.service && s.id == link.id)
                            && p.tracks == tracks
                    })
                {
                    self.library.service_collapsed[link.service as usize] = false;
                    if let Some(s) = self.library.playlists[index].service.as_mut() {
                        s.hidden = false;
                    }
                    selected = Some(index);
                    continue;
                }
                if link.service == Service::Spotify
                    && link.id.is_empty()
                    && let Some(index) =
                        self.library
                            .playlists
                            .iter()
                            .enumerate()
                            .find_map(|(i, l)| {
                                (l.name == name
                                    && !existing.contains(&i)
                                    && l.service.as_ref().is_some_and(|v| {
                                        v.service == Service::Spotify && v.id.is_empty()
                                    })
                                    && same_playlist(&l.tracks, &tracks))
                                .then_some(i)
                            })
                {
                    existing.insert(index);
                    selected = Some(index);
                    continue;
                }
                self.library.service_collapsed[link.service as usize] = false;
                let mut list = Library::default().playlists.remove(0);
                list.name = self.library.unique_playlist_name(&name);
                list.sort = Sort::Added;
                list.tracks = tracks;
                list.service = Some(link);
                selected = Some(self.library.playlists.len());
                existing.insert(self.library.playlists.len());
                self.library.playlists.push(list);
            }
            let saved = if changed_lists.is_empty() {
                None
            } else {
                self.previously_saved()
            };
            self.library.rebuild_locations();
            if !changed_lists.is_empty() {
                for index in changed_lists {
                    self.indexing.remove(&index);
                    self.views.remove(&index);
                }
                self.refresh_playback_ids(saved);
            }
            let Some(list) = selected else { return };
            self.close_discovery();
            self.clear_track_selection();

            self.track_search.clear();
            self.album_list.open = false;
            self.album_grid.enabled = false;
            self.lyrics_expanded = false;
            self.library.selected = list;
            self.request_index(list, ctx);
            self.save();
            if protected {
                self.show_notice("Local edits kept. Duplicate this playlist before deleting and reimporting the original.");
                return;
            }
            if self.library.playlists[list]
                .tracks
                .first()
                .is_some_and(|p| super::web_track(p))
            {
                self.status = format!("{} Spotify tracks", import.total);
                return;
            }
            self.status = format!(
                "{} of {} matched locally or on Jellyfin",
                import.matched, import.total
            );
        } else if revealed {
            self.save_view();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn read_exports_in_order() {
        let rows=csv_songs(b"Track Name,Artist Name(s),Album Name,Duration (ms)\n\"Song, One\",A,Record,3000\nNext,B,Record,4000",&mut vec![]).unwrap();
        assert_eq!(rows[0].title, "Song, One");
        assert_eq!(rows[1].duration, Some(Duration::from_secs(4)));
        let data=br#"{"playlists":[{"name":"First","items":[{"track":{"trackName":"One","artistName":"A","albumName":"LP"}}]},{"name":"Second","items":[{"track":{"trackName":"Two","artistName":"B"}}]}]}"#;
        let lists = json_lists(data, "test").unwrap();
        assert_eq!(lists.len(), 2);
        assert_eq!(lists[0].songs[0].artist, "A");
        assert_eq!(lists[1].name, "Second");
    }
    #[test]
    fn spotify_history_export_keeps_track_metadata() {
        let data=br#"[{"master_metadata_track_name":"One","master_metadata_album_artist_name":"A","master_metadata_album_album_name":"LP","ms_played":700}]"#;
        let lists = json_lists(data, "Recent").unwrap();
        let song = &lists[0].songs[0];
        assert_eq!(
            (&*song.title, &*song.artist, &*song.album),
            ("One", "A", "LP")
        );
        assert!(song.duration.is_none());
    }
    #[test]
    fn matching_service_lists_keep_source_ids_distinct() {
        let a = vec![PathBuf::from("https://music-service.invalid/0/1#upnp|Mix")];
        let b = vec![PathBuf::from("https://music-service.invalid/0/2#upnp|Mix")];
        let c = vec![PathBuf::from(
            "https://music-service.invalid/spotify/track/4cOdK2wGLETKBW3PvgPWqT#upnp|Mix",
        )];
        assert!(same_playlist(&a, &b));
        assert!(!same_playlist(&a, &c));
    }
    #[test]
    fn spotify_export_includes_empty_playlists() {
        let lists=json_lists(br#"{"playlists":[{"name":"Empty","items":[]},{"name":"Two","items":[{"track":{"trackName":"Song"}}]}]}"#,"test").unwrap();
        assert_eq!(lists.len(), 2);
        assert_eq!(lists[0].name, "Empty");
    }
    #[test]
    fn spotify_export_preserves_track_targets() {
        let mut ids = vec![];
        csv_songs(b"Title,Track URI\nOne,spotify:track:4cOdK2wGLETKBW3PvgPWqT\nOther,https://example.org/track/4cOdK2wGLETKBW3PvgPWqT",&mut ids).unwrap();
        assert_eq!(ids, vec![Some("4cOdK2wGLETKBW3PvgPWqT".into()), None]);
        let lists=json_lists(br#"{"playlists":[{"name":"mix","items":[{"track":{"trackName":"One","trackUri":"spotify:track:4cOdK2wGLETKBW3PvgPWqT"}}]}]}"#,"test").unwrap();
        assert_eq!(lists[0].source_ids[0], ids[0]);
    }
    #[test]
    fn spotify_zip_reads_playlists_and_liked_songs_only() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("account.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        for name in [
            "Spotify Account Data/Playlist1.json",
            "Playlist2.json",
            "Userdata.json",
        ] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(br#"{"playlists":[{"name":"test","items":[{"track":{"trackName":"One","trackUri":"spotify:track:4cOdK2wGLETKBW3PvgPWqT"}}]}]}"#).unwrap();
        }
        zip.start_file(
            "Spotify Account Data/YourLibrary.json",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.write_all(br#"{"tracks":[{"track":"Liked","artist":"Band","uri":"spotify:track:4cOdK2wGLETKBW3PvgPWqT"}]}"#).unwrap();
        zip.finish().unwrap();
        let lists = exported(&path).unwrap();
        assert_eq!(lists.len(), 3);
        assert_eq!(lists[2].name, "Liked Songs");
        assert_eq!(lists[2].songs[0].title, "Liked");
        assert!(lists.iter().all(|l| l.source_ids[0].is_some()));
    }
    #[test]
    fn youtube_import_prefers_local_and_retains_remote_id() {
        let (tx, rx) = std::sync::mpsc::channel();
        let track = TrackInfo {
            artist: "Band".into(),
            title: "Local".into(),
            ..Default::default()
        };
        assert!(tx.send(Indexed::Tracks(vec![track])).is_ok());
        let songs = csv_songs(
            b"title,artist\nLocal,Band - Topic\nRemote,Band",
            &mut vec![],
        )
        .unwrap();
        let lists = vec![Snapshot {
            source_id: "playlist".into(),
            name: "YT".into(),
            source_ids: vec![Some("abcdefghijk".into()), Some("12345678901".into())],
            songs,
        }];
        let result = prepare(Service::YouTube, lists, vec!["local.flac".into()], rx).unwrap();
        let paths = &result.lists[0].1;
        assert_eq!(paths[0], PathBuf::from("local.flac"));
        let link = &result.lists[0].2;
        assert_eq!(
            stream::url(&link.youtube_fallbacks[&paths[0]]),
            "https://music-service.invalid/catalog/video/abcdefghijk"
        );
        assert_eq!(
            stream::url(&paths[1]),
            "https://music-service.invalid/catalog/video/12345678901"
        );
        {
            let _audio = crate::ui_tests::audio_lock();
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("local.wav");
            let mut link = link.clone();
            let fallback = link.youtube_fallbacks.remove(&paths[0]).unwrap();
            link.youtube_fallbacks.insert(file.clone(), fallback);
            let mut test = crate::ui_tests::TestPlayer::with_library(|l| {
                l.playlists[0].service = Some(link);
                l.playlists[0].tracks = vec![file.clone()];
                l.rebuild_locations();
            });
            let ctx = test.harness.ctx.clone();
            let id = test.player().library.track_id((0, 0)).unwrap();
            test.player().start(id, &ctx);
            test.wait_for("YouTube fallback", |p| {
                p.dialogs.services.embedded.row == Some(id)
            });
            test.player().stop();
            std::fs::write(&file, crate::test_servers::wav(5.)).unwrap();
            test.player().start(id, &ctx);
            test.wait_for("restored local file", |p| {
                p.playing.as_ref().is_some_and(|p| p.id == id)
            });
            assert!(test.player().dialogs.services.embedded.row.is_none());
        }
    }
    #[test]
    fn audio_only_prefers_local_then_jellyfin_and_rejects_video() {
        let song = MediaTrack {
            title: "Night".into(),
            artist: "A".into(),
            ..Default::default()
        };
        let local = tempfile::NamedTempFile::new().unwrap();
        let file = local.path().to_path_buf();
        let server = stream::media_entry("https://jellyfin.invalid/mock/user/1.flac", &song);
        let remote = stream::media_entry("https://music-service.invalid/2/123", &song);
        let pick = |paths: Vec<PathBuf>| {
            let tracks = paths
                .iter()
                .map(|_| TrackInfo {
                    title: "Night".into(),
                    artist: "A".into(),
                    ..Default::default()
                })
                .collect();
            audio_match(paths, Indexed::Tracks(tracks), &song)
        };
        assert_eq!(pick(vec![server.clone(), file.clone()]), Some(file));
        assert_eq!(pick(vec![remote.clone(), server.clone()]), Some(server));
        assert_eq!(pick(vec![remote]), None);
    }
    #[test]
    fn matching_is_conservative() {
        let mut idx = MatchIndex::new();
        let key = key("Example", "Band");
        let song = MediaTrack {
            title: "EXAMPLE".into(),
            artist: "Band - Topic".into(),
            ..Default::default()
        };
        idx.insert(key.clone(), vec![("one.flac".into(), TrackInfo::default())]);
        assert_eq!(resolve(&idx, &song), Some("one.flac".into()));
        idx.get_mut(&key)
            .unwrap()
            .push(("two.flac".into(), TrackInfo::default()));
        assert!(resolve(&idx, &song).is_none());
    }
    #[test]
    fn imports_to_native_sidebar_and_matches_jellyfin() {
        let mut test = crate::ui_tests::TestPlayer::new();
        let path = stream::media_entry(
            "https://jellyfin.invalid/mock/user/1.flac",
            &MediaTrack {
                title: "Night".into(),
                artist: "A".into(),
                ..Default::default()
            },
        );
        let p = test.player();
        p.library.playlists[0].tracks.push(path.clone());
        p.library.rebuild_locations();
        p.dialogs.services.accounts[0].pending = Some(vec![Snapshot {
            source_id: String::new(),
            name: "Mix".into(),
            source_ids: vec![None, Some("4cOdK2wGLETKBW3PvgPWqT".into()), None],
            songs: csv_songs(b"title,artist\nNight,A\nDawn,B\nNight,A", &mut vec![]).unwrap(),
        }]);
        test.wait_for("service list", |p| p.library.playlists.len() == 2);
        let p = test.player();
        let l = &p.library.playlists[p.library.selected];
        assert_eq!(l.name, "Spotify · Mix");
        assert_eq!(l.service.as_ref().unwrap().service, Service::Spotify);
        assert_eq!(l.tracks[0], path);
        assert!(unavailable(&l.tracks[1]));
        assert_eq!(
            spotify_track(&l.tracks[1]).as_deref(),
            Some("4cOdK2wGLETKBW3PvgPWqT")
        );
        assert_eq!(stream::info(&l.tracks[1]).title, "Dawn");
        assert_eq!(l.tracks[2], path);
        assert_ne!(l.ids[0], l.ids[2]);
        let id = l.ids[1];
        let old = l.tracks[1].clone();
        let ctx = test.harness.ctx.clone();
        let p = test.player();
        assert_eq!(
            p.apply_relinks(vec![(id, old, PathBuf::from("dawn.flac"))], &ctx),
            1
        );
        assert_eq!(p.library.track_path(id), Some(Path::new("dawn.flac")));
    }

    #[test]
    fn confirmed_add_updates_only_unmodified_snapshots() {
        for provider in [Service::YouTube, Service::Spotify] {
            let mut t = crate::ui_tests::TestPlayer::new();
            let ctx = t.harness.ctx.clone();
            let p = t.player();
            let playlist = &mut p.library.playlists[0];
            playlist.service = Some(super::super::Link {
                service: provider,
                id: "PL1".into(),
                fingerprint: Some(fingerprint(&playlist.tracks)),
                hidden: false,
                cover: None,
                youtube_fallbacks: Default::default(),
            });
            let before = playlist.tracks.len();
            let confirm = |p: &mut crate::Player| {
                p.dialogs.services.accounts[provider as usize].confirmed_video =
                    Some(("PL1".into(), "new.mp3".into()));
                p.poll_music_services(&ctx);
            };
            confirm(p);
            assert_eq!(p.library.playlists[0].tracks.len(), before + 1);
            p.library.playlists[0].tracks.push("local.mp3".into());
            confirm(p);
            assert_eq!(p.library.playlists[0].tracks.len(), before + 2);
        }
    }
    #[test]
    fn sync_keeps_duplicate_ids_and_detects_local_edits() {
        let mut p = Library::default().playlists.remove(0);
        p.tracks = vec!["a".into(), "a".into(), "b".into()];
        p.ids = vec![
            crate::library::TrackId(1),
            crate::library::TrackId(2),
            crate::library::TrackId(3),
        ];
        let old = fingerprint(&p.tracks);
        replace_synced(&mut p, vec!["a".into(), "b".into(), "a".into()]);
        assert_eq!(p.ids.iter().map(|id| id.0).collect::<Vec<_>>(), [1, 3, 2]);
        assert_ne!(old, fingerprint(&p.tracks));
    }
    #[test]
    fn spotify_free_does_not_open_a_player_or_change_the_current_track() {
        let path = stream::media_entry(
            "https://music-service.invalid/spotify/track/4cOdK2wGLETKBW3PvgPWqT",
            &MediaTrack {
                title: "Unmatched".into(),
                ..Default::default()
            },
        );
        assert!(widget_track(&path).is_none());
        let mut t = crate::ui_tests::TestPlayer::with_library(|l| {
            l.playlists[0].tracks.push(path);
            l.rebuild_locations();
        });
        let ctx = t.harness.ctx.clone();
        let p = t.player();
        p.start_playlist(0, &ctx);
        assert!(p.transport_id().is_none());
        assert!(!p.dialogs.services.web_open);
    }
    #[test]
    #[ignore = "manual performance measurement"]
    fn measure_spotify_import() {
        for count in [1000, 10000, 50000, 100000] {
            let body=format!(r#"{{"tracks":[{}]}}"#,vec![r#"{"track":"Test","artist":"Band","uri":"spotify:track:4cOdK2wGLETKBW3PvgPWqT"}"#;count].join(","));
            let start = std::time::Instant::now();
            let lists = json_lists(body.as_bytes(), "Liked Songs").unwrap();
            assert_eq!(lists[0].songs.len(), count);
            println!("Spotify JSON {count}: {:?}", start.elapsed());
        }
    }
}
