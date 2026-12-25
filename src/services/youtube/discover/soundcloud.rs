//! Public search, profile pages and RSS metadata. Playback stays with the SoundCloud widget.
use super::{
    Duration, Hit, PREFIX, Page, PathBuf, Result, TrackId, Value, Weak, artwork_url, stream,
};

#[cfg(windows)]
pub(super) mod catalog;
pub(super) struct External {
    pub source: String,
    pub title: String,
    pub url: String,
}
pub(super) struct Profile {
    pub slug: String,
    id: Option<u64>,
    count: Option<u64>,
    #[cfg(windows)]
    known: Option<std::collections::HashSet<String>>,
    pub name: String,
    pub avatar: Option<PathBuf>,
}

fn handle(q: &str) -> Option<String> {
    let s = q.trim().trim_end_matches('/');
    let s = s
        .strip_prefix("https://soundcloud.com/")
        .unwrap_or(s)
        .trim_start_matches('@');
    (!s.is_empty()
        && s.len() <= 100
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c)))
    .then(|| s.to_ascii_lowercase())
}

fn profile(html: &str, slug: &str) -> Option<(Profile, Vec<String>)> {
    let user = metadata(html, "user")?;
    if !user["permalink"].as_str()?.eq_ignore_ascii_case(slug) {
        return None;
    }
    let name = user["username"].as_str()?.to_owned();
    let avatar = user["avatar_url"]
        .as_str()
        .filter(|s| artwork_url(s))
        .map(|url| {
            PathBuf::from(format!(
                "{PREFIX}image/{}",
                url.replace("-large.", "-t200x200.")
            ))
        });
    let paths = links(html, Some(slug));
    Some((
        Profile {
            slug: slug.into(),
            id: user["id"].as_u64(),
            #[cfg(windows)]
            known: None,
            count: user["track_count"].as_u64(),
            name,
            avatar,
        },
        paths,
    ))
}

fn links(html: &str, profile: Option<&str>) -> Vec<String> {
    let mut paths = Vec::new();
    let marker = if profile.is_some() {
        r#"itemprop="url" href="/"#
    } else {
        r#"<h2><a href="/"#
    };
    for link in html.split(marker).skip(1) {
        let Some((path, _)) = link.split_once('"') else {
            continue;
        };
        let Some((user, slug)) = path.split_once('/') else {
            continue;
        };
        if profile.is_none_or(|s| s.eq_ignore_ascii_case(user))
            && user != "search"
            && [user, slug].iter().all(|s| {
                !s.is_empty()
                    && s.len() <= 256
                    && s.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
            })
            && !paths.iter().any(|p| p == path)
        {
            paths.push(path.to_owned());
            if paths.len() >= 100 {
                break;
            }
        }
    }
    paths
}

fn metadata(html: &str, kind: &str) -> Option<Value> {
    let json = html
        .split_once("window.__sc_hydration")?
        .1
        .trim_start()
        .strip_prefix('=')?;
    let data = serde_json::Deserializer::from_str(json)
        .into_iter::<Vec<Value>>()
        .next()?
        .ok()?;
    data.into_iter()
        .find(|row| row["hydratable"] == kind)
        .map(|mut row| row["data"].take())
}
fn track(song: &Value) -> Option<Hit> {
    let id = song["id"].as_u64().filter(|n| *n > 0)?;
    if song["streamable"] == false
        || song["policy"] == "BLOCK"
        || song["embeddable_by"].as_str().is_some_and(|s| s != "all")
    {
        return None;
    }
    let title = song["title"].as_str()?.trim();
    let artist = song["user"]["username"].as_str()?.trim();
    if title.is_empty() || artist.is_empty() || title.len() > 2048 || artist.len() > 1024 {
        return None;
    }
    let song_info = stream::MediaTrack {
        title: title.into(),
        artist: artist.into(),
        duration: song["duration"]
            .as_u64()
            .filter(|n| *n > 0)
            .map(Duration::from_millis),
        album: song["publisher_metadata"]["album_title"]
            .as_str()
            .unwrap_or_default()
            .into(),
        ..Default::default()
    };
    let cover = song["artwork_url"]
        .as_str()
        .or_else(|| song["user"]["avatar_url"].as_str())
        .filter(|s| artwork_url(s))
        .map(|url| {
            PathBuf::from(format!(
                "{PREFIX}image/{}",
                url.replace("-large.", "-t500x500.")
            ))
        });
    Some(Hit {
        artist_key: song["user"]["permalink"].as_str().and_then(handle),
        id: TrackId(rand::random()),
        path: stream::media_entry(
            &format!("https://music-service.invalid/soundcloud/track/{id}"),
            &song_info,
        ),
        cover,
        song: song_info,
    })
}

#[derive(Default)]
struct Item {
    guid: String,
    title: String,
    link: String,
    image: String,
    duration: String,
}
fn source(id: u64) -> String {
    format!("https://music-service.invalid/soundcloud/track/{id}")
}
impl Item {
    fn hit(self, slug: &str, artist: &Profile) -> Option<(String, Hit)> {
        let id = self
            .guid
            .trim()
            .strip_prefix("tag:soundcloud,2010:tracks/")?
            .parse::<u64>()
            .ok()?;
        let path = self.link.trim().strip_prefix("https://soundcloud.com/")?;
        let (user, key) = path.split_once('/')?;
        if !user.eq_ignore_ascii_case(slug)
            || key.is_empty()
            || !key
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
            || id == 0
            || self.title.trim().is_empty()
            || self.title.len() > 2048
        {
            return None;
        }
        let song = stream::MediaTrack {
            title: self.title.trim().into(),
            artist: artist.name.clone(),
            duration: super::duration(self.duration.trim()),
            ..Default::default()
        };
        let cover = if artwork_url(&self.image) {
            Some(PathBuf::from(format!(
                "{PREFIX}image/{}",
                self.image.replace("-t3000x3000.", "-t500x500.")
            )))
        } else {
            artist.avatar.clone()
        };
        Some((
            path.to_owned(),
            Hit {
                artist_key: Some(slug.into()),
                id: TrackId(rand::random()),
                path: stream::media_entry(&source(id), &song),
                cover,
                song,
            },
        ))
    }
}
// Read display tags only. Never follow enclosure or description URLs.
fn feed(body: &str, slug: &str, artist: &Profile) -> Vec<(String, Hit)> {
    use xml::reader::XmlEvent;
    let mut rows = Vec::new();
    let mut item = None;
    let mut field = String::new();
    let mut ids = std::collections::HashSet::new();
    for event in xml::reader::EventReader::from_str(body) {
        match event {
            Ok(XmlEvent::StartElement {
                name, attributes, ..
            }) => {
                field = name.local_name;
                if field == "item" {
                    item = Some(Item::default());
                }
                if field == "image"
                    && let Some(i) = &mut item
                    && let Some(attr) = attributes.iter().find(|a| a.name.local_name == "href")
                {
                    i.image = attr.value.clone();
                }
            }
            Ok(XmlEvent::Characters(text) | XmlEvent::CData(text)) => {
                if let Some(i) = &mut item {
                    match field.as_str() {
                        "title" => i.title.push_str(&text),
                        "guid" => i.guid.push_str(&text),
                        "link" => i.link.push_str(&text),
                        "duration" => i.duration.push_str(&text),
                        _ => {}
                    }
                }
            }
            Ok(XmlEvent::EndElement { name }) => {
                field.clear();
                if name.local_name == "item"
                    && let Some(pair) = item.take().and_then(|i| i.hit(slug, artist))
                    && ids.insert(stream::url(&pair.1.path).to_owned())
                {
                    rows.push(pair);
                }
            }
            Err(_) => break,
            _ => {}
        }
    }
    rows
}

fn uploads(slug: &str, artist: &mut Profile, mut paths: Vec<String>) -> (Vec<Hit>, Vec<String>) {
    let rss = artist
        .id
        .and_then(|id| {
            fetch(&format!(
                "https://feeds.soundcloud.com/users/soundcloud:users:{id}/sounds.rss"
            ))
            .ok()
        })
        .map(|body| feed(&body, slug, artist))
        .unwrap_or_default();
    let (mut seen, hits): (std::collections::HashSet<_>, Vec<_>) = rss.into_iter().unzip();
    paths.retain(|p| seen.insert(p.clone()));
    if artist.count.is_none_or(|n| n > seen.len() as u64)
        && let Ok(html) = fetch(&format!("https://soundcloud.com/{slug}/popular-tracks"))
    {
        paths.extend(
            links(&html, Some(slug))
                .into_iter()
                .filter(|p| seen.insert(p.clone())),
        );
    }
    #[cfg(windows)]
    if artist.count.is_some_and(|count| count > seen.len() as u64) {
        artist.known = Some(seen);
    }
    (hits, paths)
}

fn fetch(url: &str) -> Result<String> {
    static HTTP: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    let mut res = HTTP
        .get_or_init(|| crate::artwork::https_agent_with_timeout(Duration::from_secs(7)))
        .get(url)
        .call()
        .map_err(|_| "SoundCloud unavailable. Try again later.")?;
    res.body_mut()
        .with_config()
        .limit(2 * 1024 * 1024)
        .read_to_string()
        .map_err(|_| "Could not read SoundCloud response.".into())
}

pub(super) fn page(query: &str, cursor: Option<&str>, owner: &Weak<()>) -> Result<Page> {
    search(query, cursor, owner, false)
}
pub(super) fn search(
    query: &str,
    cursor: Option<&str>,
    owner: &Weak<()>,
    artist_only: bool,
) -> Result<Page> {
    let mut sc_profile = None;
    let mut hits = Vec::new();
    let mut external = Vec::new();
    let paths = if let Some(rest) = cursor {
        rest.lines().map(str::to_owned).collect()
    } else if let Some(slug) = handle(query)
        && let Ok(body) = fetch(&format!("https://soundcloud.com/{slug}/tracks"))
        && let Some((mut artist, paths)) = profile(&body, &slug)
        && !paths.is_empty()
    {
        let (rss, remaining) = uploads(&slug, &mut artist, paths);
        hits = rss;
        sc_profile = Some(artist);
        remaining
    } else if artist_only {
        return Err("No public tracks available for this SoundCloud profile.".into());
    } else {
        let mut url = url::Url::parse("https://soundcloud.com/search/sounds").unwrap();
        url.query_pairs_mut().append_pair("q", query);
        let body = fetch(url.as_str())?;
        let paths = links(&body, None);
        if paths.is_empty() && !body.contains("Search for Tracks") {
            return Err("SoundCloud search page unavailable.".into());
        }
        paths
    };
    let (batch, rest) = paths.split_at(paths.len().min(4));
    let extra = std::thread::scope(|scope| {
        let workers: Vec<_> = batch
            .iter()
            .map(|path| {
                scope.spawn(move || {
                    owner.upgrade()?;
                    let html = fetch(&format!("https://soundcloud.com/{path}")).ok()?;
                    Some((path, metadata(&html, "sound")?))
                })
            })
            .collect();
        workers
            .into_iter()
            .filter_map(|t| t.join().ok().flatten())
            .collect::<Vec<_>>()
    });
    let mut known: std::collections::HashSet<_> = hits
        .iter()
        .map(|h| stream::url(&h.path).to_owned())
        .collect();
    for (path, song) in extra {
        let Some(id) = song["id"].as_u64().filter(|n| *n > 0) else {
            continue;
        };
        if artist_only
            && !song["user"]["permalink"]
                .as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case(query))
        {
            continue;
        }
        if !known.insert(source(id)) {
            continue;
        }
        if let Some(hit) = track(&song) {
            hits.push(hit)
        } else if song["embeddable_by"].as_str().is_some_and(|s| s != "all")
            && let Some(title) = song["title"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 2048)
        {
            external.push(External {
                source: source(id),
                title: title.into(),
                url: format!("https://soundcloud.com/{path}"),
            });
        }
    }
    if hits.is_empty()
        && external.is_empty()
        && !batch.is_empty()
        && rest.is_empty()
        && cursor.is_none()
    {
        return Err("No playable SoundCloud results.".into());
    }
    Ok(Page {
        external,
        sc_profile,
        artist_id: None,
        hits,
        next: (!rest.is_empty()).then(|| rest.join("\n")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profile_uses_handle_not_display_name() {
        let html = r#"<a itemprop="url" href="/aikasacc/remix"><a itemprop="url" href="/other/test">window.__sc_hydration = [{"hydratable":"user","data":{"permalink":"aikasacc","username":"aika"}}];"#;
        for q in [
            "aikasacc",
            "AikasAcc",
            "@AikasAcc",
            "https://soundcloud.com/aikasacc/",
        ] {
            let (artist, paths) = profile(html, &handle(q).unwrap()).unwrap();
            assert_eq!(artist.name, "aika");
            assert_eq!(paths, ["aikasacc/remix"]);
        }
        assert!(handle("x/y").is_none());
    }
    #[test]
    #[ignore = "public SoundCloud profile"]
    fn live_aikasacc() {
        let owner = std::sync::Arc::new(());
        for q in ["aikasacc", "AikasAcc"] {
            let p = search(q, None, &std::sync::Arc::downgrade(&owner), true).unwrap();
            assert!(
                p.hits
                    .iter()
                    .all(|h| h.artist_key.as_deref() == Some("aikasacc"))
            );
            assert_eq!(p.sc_profile.unwrap().name, "aika");
            let ids: std::collections::HashSet<_> = p
                .hits
                .iter()
                .map(|h| stream::url(&h.path))
                .chain(p.external.iter().map(|h| h.source.as_str()))
                .collect();
            println!(
                "{q}: {} widget tracks, {} external, {} unique",
                p.hits.len(),
                p.external.len(),
                ids.len()
            );
            let saved = p
                .hits
                .iter()
                .find(|h| h.cover.is_some())
                .unwrap()
                .playlist_path();
            let bytes =
                crate::services::art_bytes(&saved).expect("artwork for saved SoundCloud track");
            assert!(image::load_from_memory(&bytes).is_ok());
            println!("Saved cover: {} bytes", bytes.len());
            assert!(ids.len() >= 49);
            assert_eq!(ids.len(), p.hits.len() + p.external.len());
        }
    }
    #[test]
    fn feed_deduplicates_and_scopes_tracks() {
        let artist = Profile {
            slug: "test".into(),
            id: Some(1),
            count: None,
            #[cfg(windows)]
            known: None,
            name: "Test".into(),
            avatar: None,
        };
        let item = r#"<item><title>A &amp; B</title><link>https://soundcloud.com/test/song</link><guid>tag:soundcloud,2010:tracks/23</guid><duration>00:02:21</duration></item>"#;
        let xml = format!(
            "<rss>{item}{item}{}</rss>",
            item.replace("test/song", "other/song")
                .replace("/23", "/24")
        );
        let hits = feed(&xml, "test", &artist);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].1.song.title, "A & B");
        assert_eq!(hits[0].1.song.duration, Some(Duration::from_secs(141)));
    }
    #[test]
    fn only_unique_public_paths() {
        let body = r#"<h2><a href="/abc/track"><h2><a href="/abc/track"><h2><a href="/../x"><h2><a href="/foo/sets/test"><h2><a href="//bad.test/x">"#;
        assert_eq!(links(body, None), ["abc/track"]);
    }
    #[test]
    fn playable_identity_and_cover_survive_save() {
        let body = r#"window.__sc_hydration = [{"hydratable":"sound","data":{"title":"Night","duration":4567,"user":{"username":"Test"},"id":777,"artwork_url":"https://i1.sndcdn.com/artworks-X-large.jpg","streamable":true}}];"#;
        let track = |html: &str| super::track(&metadata(html, "sound")?);
        let path = track(body).unwrap().playlist_path();
        assert_eq!(
            crate::services::widget_track(&path).as_deref(),
            Some("sc777")
        );
        assert_eq!(
            stream::media(&path).unwrap().duration,
            Some(Duration::from_millis(4567))
        );
        assert_eq!(
            crate::services::saved_art(&path),
            Some("https://i1.sndcdn.com/artworks-X-t500x500.jpg")
        );
        let mut song = stream::media(&path).unwrap();
        song.number = Some(7);
        let old = stream::media_entry(stream::url(&path), &song);
        assert!(crate::services::saved_art(&old).is_none());
        assert!(track(&body.replace("true", "false")).is_none());
        assert!(
            track(&body.replace("i1.sndcdn.com", "untrusted.test"))
                .unwrap()
                .cover
                .is_none()
        );
    }
    #[test]
    #[ignore = "public SoundCloud search"]
    fn live_soundcloud() {
        let owner = std::sync::Arc::new(());
        let p = page("Xavier Wulf", None, &std::sync::Arc::downgrade(&owner)).unwrap();
        assert!(!p.hits.is_empty());
        println!(
            "{} playable hits in batch, first: {}",
            p.hits.len(),
            p.hits[0].song.title
        );
        assert!(p.hits.iter().any(|hit| hit.cover.is_some()));
    }
}
