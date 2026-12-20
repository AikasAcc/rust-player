use super::{Result, Service, agent, error};
use Service::*;
use serde_json::{Value as V, json};

#[derive(Clone, Default)]
pub(super) struct List {
    pub id: String,
    pub name: String,
    pub cover: Option<String>,
    pub public: bool,
    pub music_ids: Option<std::sync::Arc<std::collections::HashSet<String>>>,
}
#[derive(Clone)]
pub(super) struct Track {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub entry: String,
    pub album: String,
    pub millis: Option<u64>,
}
#[derive(Default)]
pub(super) struct Page {
    pub lists: Vec<List>,
    pub non_music: std::collections::HashSet<String>,
    pub songs: Vec<Track>,
    pub more: Option<String>,
}
#[derive(Clone)]
pub(super) enum Edit {
    Add(String),
    Remove(Track),
    Like(String, bool),
}
pub(super) struct Client {
    pub service: Service,
    pub token: String,
}
fn valid(s: &str) -> bool {
    !s.is_empty()
        && s.len() < 256
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-:".contains(&b))
}
fn id(v: &V) -> String {
    v.as_str()
        .map(str::to_owned)
        .or_else(|| v.as_u64().map(|n| n.to_string()))
        .unwrap_or_default()
}
fn text(v: &V) -> String {
    v.as_str().unwrap_or_default().to_owned()
}
impl Service {
    fn base(self) -> &'static str {
        match self {
            Spotify => "https://api.spotify.com/v1/",
            SoundCloud => "https://api.soundcloud.com/",
            YouTube => "https://www.googleapis.com/youtube/v3/",
        }
    }
    fn endpoint(self, list: Option<&List>) -> String {
        let key = list.map(|l| l.id.as_str());
        match (self, key) {
            (Spotify, None) => "me/playlists?limit=50".into(),
            (Spotify, Some("")) => "me/tracks?limit=50".into(),
            (Spotify, Some(i)) => format!("playlists/{i}/items?limit=50"),
            (SoundCloud, None) => {
                "me/playlists?show_tracks=false&linked_partitioning=true&limit=50".into()
            }
            (SoundCloud, Some("")) => "me/likes/tracks?linked_partitioning=true&limit=50".into(),
            (SoundCloud, Some(i)) => format!("playlists/{i}?show_tracks=true"),
            (YouTube, None) => "playlists?part=snippet,status&mine=true&maxResults=50".into(),
            (YouTube, Some("")) => "videos?part=snippet&myRating=like&maxResults=50".into(),
            (YouTube, Some(i)) => {
                format!("playlistItems?part=snippet&playlistId={i}&maxResults=50")
            }
        }
    }
    fn song(self, row: &V) -> Track {
        match self {
            Spotify => {
                let t = row.get("item").or_else(|| row.get("track")).unwrap_or(row);
                let key = id(&t["id"]);
                let artist = t["artists"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|a| text(&a["name"]))
                    .collect::<Vec<_>>()
                    .join(", ");
                Track {
                    album: text(&t["album"]["name"]),
                    millis: t["duration_ms"].as_u64(),
                    id: if t["type"] == "track" {
                        key
                    } else {
                        String::new()
                    },
                    title: text(&t["name"]),
                    artist,
                    entry: super::spotify::image(&t["album"]["images"]).unwrap_or_default(),
                }
            }
            SoundCloud => {
                let t = row.get("track").unwrap_or(row);
                Track {
                    album: text(&t["publisher_metadata"]["album_title"]),
                    millis: t["duration"].as_u64(),
                    id: id(&t["id"]),
                    title: text(&t["title"]),
                    artist: text(&t["user"]["username"]),
                    entry: String::new(),
                }
            }
            YouTube => {
                let t = &row["snippet"];
                let key = id(t["resourceId"].get("videoId").unwrap_or(&row["id"]));
                Track {
                    album: String::new(),
                    millis: None,
                    id: key,
                    title: text(&t["title"]),
                    artist: text(
                        t.get("videoOwnerChannelTitle")
                            .unwrap_or(&t["channelTitle"]),
                    ),
                    entry: id(&row["id"]),
                }
            }
        }
    }
    fn parse(self, list: Option<&List>, data: &V) -> Result<Page> {
        let mut page = Page::default();
        let rows = data
            .get("items")
            .or_else(|| data.get("collection"))
            .or_else(|| data.get("tracks"))
            .unwrap_or(data)
            .as_array()
            .ok_or("Could not read the playlist response.")?;
        for row in rows {
            if list.is_none() {
                let key = id(&row["id"]);
                if valid(&key) {
                    page.lists.push(List {
                        public: self == YouTube && row["status"]["privacyStatus"] == "public",
                        music_ids: None,
                        id: key,
                        cover: if self == Spotify {
                            super::spotify::image(&row["images"])
                        } else {
                            None
                        },
                        name: text(match self {
                            Spotify => &row["name"],
                            YouTube => &row["snippet"]["title"],
                            SoundCloud => &row["title"],
                        }),
                    });
                }
            } else {
                if self != YouTube
                    || list.is_some_and(|l| !l.id.is_empty())
                    || row["snippet"]["categoryId"] == "10"
                {
                    page.songs.push(self.song(row));
                }
            }
        }
        page.more = match self {
            YouTube => data["nextPageToken"].as_str().map(|token| {
                format!(
                    "{}&pageToken={}",
                    self.endpoint(list),
                    url::form_urlencoded::byte_serialize(token.as_bytes()).collect::<String>()
                )
            }),
            _ => data["next"]
                .as_str()
                .or_else(|| data["next_href"].as_str())
                .and_then(|u| u.strip_prefix(self.base()))
                .map(str::to_owned),
        };
        Ok(page)
    }
}
impl Client {
    fn call(&self, method: &str, path: &str, body: V) -> Result<V> {
        let url = format!("{}{path}", self.service.base());
        let auth = format!(
            "{} {}",
            if self.service == SoundCloud {
                "OAuth"
            } else {
                "Bearer"
            },
            self.token
        );
        let agent = agent();
        let mut response = match method {
            "GET" => agent.get(url).header("Authorization", auth).call(),
            "POST" => {
                let req = agent.post(url).header("Authorization", auth);
                if body.is_null() {
                    req.send_empty()
                } else {
                    req.send_json(body)
                }
            }
            "PUT" => {
                let req = agent.put(url).header("Authorization", auth);
                if body.is_null() {
                    req.send_empty()
                } else {
                    req.send_json(body)
                }
            }
            "DELETE" => {
                let req = agent.delete(url).header("Authorization", auth);
                if body.is_null() {
                    req.call()
                } else {
                    req.force_send_body().send_json(body)
                }
            }
            _ => return Err("Unknown action".into()),
        }
        .map_err(error)?;
        let operation = match (method, path.split('?').next().unwrap_or_default()) {
            ("GET", "me/playlists") => "playlists",
            ("GET", "me/tracks") => "liked tracks",
            ("GET", _) => "playlist items",
            (_, "me/library") => "library edit",
            _ => "playlist edit",
        };
        super::check_response(self.service, operation, &mut response)?;
        if method != "GET" {
            return Ok(V::Null);
        }
        response
            .body_mut()
            .with_config()
            .limit(16 * 1024 * 1024)
            .read_json()
            .map_err(|_| "Unexpected service response.".into())
    }
    fn filter_music(&self, list: &List, page: &mut Page) -> Result<()> {
        if let Some(ids) = &list.music_ids {
            page.songs.retain(|t| ids.contains(&t.id));
            return Ok(());
        }
        let ids = page
            .songs
            .iter()
            .map(|t| t.id.as_str())
            .filter(|s| valid(s))
            .collect::<Vec<_>>()
            .join(",");
        if ids.is_empty() {
            page.songs.clear();
            return Ok(());
        }
        let data = self.call(
            "GET",
            &format!("videos?part=snippet&id={ids}&fields=items(id,snippet/categoryId)"),
            V::Null,
        )?;
        let rows = data["items"]
            .as_array()
            .ok_or("Missing video categories.")?;
        let music: std::collections::HashSet<_> = rows
            .iter()
            .filter(|v| v["snippet"]["categoryId"] == "10")
            .filter_map(|v| v["id"].as_str())
            .collect();
        page.songs.retain(|t| music.contains(t.id.as_str()));
        Ok(())
    }
    fn contains_music(&self, list: &mut List) -> Result<bool> {
        if list.public
            && let Some(ids) = super::youtube::music_playlist(&list.id)
        {
            let found = !ids.is_empty();
            list.music_ids = Some(std::sync::Arc::new(ids));
            return Ok(found);
        }
        let mut cursor = None;
        let mut seen = std::collections::HashSet::new();
        loop {
            let page = self.load(Some(list), cursor)?;
            if !page.songs.is_empty() {
                return Ok(true);
            }
            let Some(token) = page.more else {
                return Ok(false);
            };
            if !seen.insert(token.clone()) || seen.len() >= 2000 {
                return Err("Playlist pagination incomplete.".into());
            }
            cursor = Some(token);
        }
    }
    pub(super) fn catalog(&self) -> Result<Page> {
        let mut page = Page::default();
        let mut cursor = None;
        let mut seen = std::collections::HashSet::new();
        let mut ids = std::collections::HashSet::new();
        loop {
            let next = self.load(None, cursor)?;
            for mut list in next.lists.into_iter().filter(|l| ids.insert(l.id.clone())) {
                if self.service == YouTube && !self.contains_music(&mut list)? {
                    page.non_music.insert(list.id);
                } else {
                    page.lists.push(list)
                }
            }
            let Some(token) = next.more else {
                return Ok(page);
            };
            if !seen.insert(token.clone()) || seen.len() >= 2000 {
                return Err("Playlist pagination incomplete. Try refreshing.".into());
            }
            cursor = Some(token);
        }
    }
    pub fn load(&self, list: Option<&List>, next: Option<String>) -> Result<Page> {
        let path = next.unwrap_or_else(|| self.service.endpoint(list));
        let data = self.call("GET", &path, V::Null)?;
        let mut page = self.service.parse(list, &data)?;
        if self.service == YouTube
            && let Some(list) = list
            && !list.id.is_empty()
        {
            self.filter_music(list, &mut page)?;
        }
        Ok(page)
    }
    pub fn edit(&self, list: &List, action: Edit, previous: &[String]) -> Result<()> {
        let target = &list.id;
        let key = match &action {
            Edit::Add(k) | Edit::Like(k, _) => k,
            Edit::Remove(song) => &song.id,
        };
        if !valid(key) || (!target.is_empty() && !valid(target)) {
            return Err("Invalid track or playlist.".into());
        }
        if let Edit::Like(_, like) = action {
            match self.service {
                Spotify => self.call(
                    if like { "PUT" } else { "DELETE" },
                    &format!("me/library?uris=spotify%3Atrack%3A{key}"),
                    V::Null,
                )?,
                SoundCloud => self.call(
                    if like { "POST" } else { "DELETE" },
                    &format!("likes/tracks/{key}"),
                    V::Null,
                )?,
                YouTube => self.call(
                    "POST",
                    &format!(
                        "videos/rate?id={key}&rating={}",
                        if like { "like" } else { "none" }
                    ),
                    V::Null,
                )?,
            };
            return Ok(());
        }
        if target.is_empty() {
            return Err("Choose a playlist.".into());
        }
        let add = matches!(action, Edit::Add(_));
        match self.service {
            Spotify => {
                let uri = format!("spotify:track:{key}");
                let (method, data) = if add {
                    ("POST", json!({"uris":[uri]}))
                } else {
                    ("DELETE", json!({"items":[{"uri":uri}]}))
                };
                self.call(method, &format!("playlists/{target}/items"), data)?;
            }
            YouTube => {
                if let Edit::Remove(song) = &action {
                    if !valid(&song.entry) {
                        return Err("Invalid playlist item.".into());
                    }
                    self.call(
                        "DELETE",
                        &format!("playlistItems?id={}", song.entry),
                        V::Null,
                    )?;
                } else {
                    self.call("POST","playlistItems?part=snippet",json!({"snippet":{"playlistId":target,"resourceId":{"kind":"youtube#video","videoId":key}}}))?;
                }
            }
            SoundCloud => {
                let data = self.call("GET", &self.service.endpoint(Some(list)), V::Null)?;
                let tracks = soundcloud_update(&data, previous, key, add)?;
                self.call(
                    "PUT",
                    &format!("playlists/{target}"),
                    json!({"playlist":{"tracks":tracks}}),
                )?;
            }
        }
        Ok(())
    }
}
fn soundcloud_update(data: &V, previous: &[String], key: &str, add: bool) -> Result<Vec<V>> {
    let rows = data["tracks"]
        .as_array()
        .ok_or("Incomplete SoundCloud playlist.")?;
    let mut ids = rows.iter().map(|t| id(&t["id"])).collect::<Vec<_>>();
    if data["track_count"].as_u64() != Some(ids.len() as u64)
        || ids != previous
        || ids.iter().any(|s| !valid(s))
    {
        return Err("Playlist changed or incomplete. Refresh before editing.".into());
    }
    if add {
        ids.push(key.to_owned());
    } else {
        ids.retain(|i| i != key);
    }
    ids.iter()
        .map(|s| {
            s.parse::<u64>()
                .map(|n| json!({"id":n}))
                .map_err(|_| "Expected a numeric SoundCloud ID.".into())
        })
        .collect()
}

#[test]
fn music_lists_preserve_entries_and_ignore_tutorials() {
    let data = json!({"items":[{"id":"one","snippet":{"resourceId":{"videoId":"music"}}},{"id":"two","snippet":{"resourceId":{"videoId":"tutorial"}}},{"id":"three","snippet":{"resourceId":{"videoId":"music"}}}]});
    let list = List {
        music_ids: Some(std::sync::Arc::new(
            ["music".to_string()].into_iter().collect(),
        )),
        id: "abc".into(),
        ..Default::default()
    };
    let mut page = YouTube.parse(Some(&list), &data).unwrap();
    Client {
        service: YouTube,
        token: String::new(),
    }
    .filter_music(&list, &mut page)
    .unwrap();
    assert_eq!(
        page.songs
            .iter()
            .map(|t| t.entry.as_str())
            .collect::<Vec<_>>(),
        ["one", "three"]
    );
    let likes = json!({"items":[{"id":"a","snippet":{"categoryId":"10"}},{"id":"b","snippet":{"categoryId":"20"}}]});
    assert_eq!(
        YouTube
            .parse(Some(&List::default()), &likes)
            .unwrap()
            .songs
            .len(),
        1
    );
    let catalog = YouTube
        .parse(
            None,
            &json!({"items":[{"id":"a"},{"id":"b","status":{"privacyStatus":"public"}}]}),
        )
        .unwrap();
    assert!(!catalog.lists[0].public && catalog.lists[1].public);
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paged_and_nested() {
        let list = List::default();
        let p=Spotify.parse(Some(&list),&json!({"items":[{"item":{"id":"a","type":"track","name":"Song"}}],"next":"https://evil.invalid/foo"})).unwrap();
        assert!(p.more.is_none());
        assert_eq!(p.songs[0].id, "a");
        let t = YouTube.song(&json!({"id":"row","snippet":{"resourceId":{"videoId":"video"}}}));
        assert_eq!(t.entry, "row");
        assert_eq!(t.id, "video");
    }
    #[test]
    fn no_partial_playlist_writes() {
        let data = json!({"track_count":2,"tracks":[{"id":1},{"id":2}]});
        assert!(soundcloud_update(&data, &["1".into()], "2", false).is_err());
        assert_eq!(
            soundcloud_update(&data, &["1".into(), "2".into()], "1", false).unwrap(),
            vec![json!({"id":2})]
        );
    }
}
