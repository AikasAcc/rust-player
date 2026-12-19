use serde::Deserialize;
use std::time::Duration;

#[derive(Deserialize)]
struct Search {
    results: Vec<Match>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Match {
    track_name: Option<String>,
    artist_name: Option<String>,
    artist_id: Option<u64>,
    collection_name: Option<String>,
    artwork_url100: Option<String>,
    track_time_millis: Option<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Sources {
    pub apple: bool,
    pub deezer: bool,
}

#[derive(Deserialize)]
struct Albums {
    data: Vec<Album>,
}

#[derive(Deserialize)]
struct Album {
    title: String,
    artist: Artist,
    cover_big: Option<String>,
}

#[derive(Deserialize)]
struct Artist {
    name: String,
}

// Compare complete artist credits locally. The album artist is not added
// to the search query or substituted for the track artist in Discord.
fn same_release_artist(candidate: &str, lead: &str, album_artist: &str) -> bool {
    let candidate = normalize(candidate);
    !candidate.is_empty()
        && (candidate == lead
            || (!album_artist.trim().eq_ignore_ascii_case("various artists")
                && candidate == normalize(album_artist)))
}

// Only accept a single contributor as a match for a joint credit when
// the song, album and running time independently corroborate the result.
fn has_contributor(credit: &str, lead: &str) -> bool {
    !lead.is_empty()
        && credit
            .split(" & ")
            .flat_map(|part| part.split(", "))
            .any(|part| normalize(part) == lead)
}

fn matching_album(albums: Albums, artist: &str, album: &str, album_artist: &str) -> Option<String> {
    let artist = normalize(artist);
    let album = album_key(album);
    if artist.is_empty() || album.is_empty() {
        return None;
    }
    albums.data.into_iter().find_map(|item| {
        if !same_release_artist(&item.artist.name, &artist, album_artist)
            || album_key(&item.title) != album
        {
            return None;
        }
        let url = item.cover_big?;
        let uri: ureq::http::Uri = url.parse().ok()?;
        (url.starts_with("https://cdn-images.dzcdn.net/images/cover/")
            && uri.host() == Some("cdn-images.dzcdn.net")
            && uri
                .path()
                .strip_prefix("/images/cover/")?
                .split('/')
                .next()?
                .bytes()
                .any(|b| b != b'0')
            && crate::presence::public_artwork_url(&url))
        .then_some(url)
    })
}

fn deezer_album(
    artist: &str,
    album: &str,
    album_artist: &str,
) -> Result<Option<String>, &'static str> {
    if album.trim().is_empty() || artist.trim().is_empty() {
        return Ok(None);
    }
    let albums: Albums = https_agent_with_timeout(Duration::from_secs(3))
        .get("https://api.deezer.com/search/album")
        .query("q", format!("{artist} {album}"))
        .call()
        .map_err(|_| "Deezer album search unavailable.")?
        .body_mut()
        .with_config()
        .limit(512 * 1024)
        .read_json()
        .map_err(|_| "Deezer returned an unreadable album list.")?;
    Ok(matching_album(albums, artist, album, album_artist))
}

pub struct Artwork {
    pub status: &'static str,
    pub url: String,
    pub image: Option<Vec<u8>>,
}

/// Windows uses its own TLS (SChannel); other systems use rustls with the
/// system's root certificates.
#[cfg(windows)]
pub(crate) const TLS_PROVIDER: ureq::tls::TlsProvider = ureq::tls::TlsProvider::NativeTls;
#[cfg(not(windows))]
pub(crate) const TLS_PROVIDER: ureq::tls::TlsProvider = ureq::tls::TlsProvider::Rustls;

pub(crate) fn https_agent() -> ureq::Agent {
    https_agent_with_timeout(Duration::from_secs(8))
}

pub(crate) fn https_agent_with_timeout(timeout: Duration) -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig};

    // The headless UI tests must not reach the internet: in their sandbox
    // every request goes to a closed local port and fails at once.
    let offline = crate::credentials::sandboxed()
        .then(|| ureq::Proxy::new("http://127.0.0.1:9").ok())
        .flatten();
    ureq::Agent::config_builder()
        .https_only(true)
        .proxy(offline)
        .timeout_global(Some(timeout))
        .tls_config(
            TlsConfig::builder()
                .provider(crate::artwork::TLS_PROVIDER)
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .new_agent()
}

fn apple_lookup(
    agent: &ureq::Agent,
    title: &str,
    artist: &str,
    album: &str,
    album_artist: &str,
    duration: Option<Duration>,
) -> Result<Option<String>, &'static str> {
    let lead = lead_artist(artist);
    let term = format!("{lead} {}", base_title(title));
    let songs = query(agent, "search", "term", &term, "song", "25")?;
    let plain_artist = lead.replace('$', "s");
    let mut found = song_cover(songs, title, artist, album, album_artist, duration);
    if found.is_none() {
        // Some releases exist in the artist catalog but are absent from text search.
        let names = query(agent, "search", "term", &plain_artist, "musicArtist", "25")?;
        let key = normalize(lead);
        let id = names
            .into_iter()
            .filter(|item| same(item.artist_name.as_deref(), &key))
            .filter_map(|item| {
                Some((
                    !item.artist_name?.trim().eq_ignore_ascii_case(artist.trim()),
                    item.artist_id?,
                ))
            })
            .min_by_key(|(alias, _)| *alias)
            .map(|(_, id)| id.to_string());
        if let Some(id) = id {
            let catalog = query(agent, "lookup", "id", &id, "song", "200")?;
            found = song_cover(catalog, title, artist, album, album_artist, duration);
            if found.is_none() && !album.trim().is_empty() {
                let catalog = query(agent, "lookup", "id", &id, "album", "200")?;
                found = album_cover(catalog, lead, album, album_artist);
            }
        }
    }
    if found.is_none() && !album.trim().is_empty() {
        let term = format!("{plain_artist} {album}");
        let albums = query(agent, "search", "term", &term, "album", "25")?;
        found = album_cover(albums, lead, album, album_artist);
    }
    Ok(found)
}

// Keep only successful catalog URLs, never audio paths, local uploads or
// decoded images. A repeated track with local art needs no new HTTP request.
#[derive(PartialEq, Eq)]
struct Key {
    tags: [String; 4],
    duration: Option<Duration>,
    sources: Sources,
}
struct Hit {
    key: Key,
    url: String,
    status: &'static str,
    fetched: std::time::Instant,
}
#[derive(Default)]
struct CatalogCache(std::collections::VecDeque<Hit>);
impl CatalogCache {
    fn get(&self, key: &Key) -> Option<Artwork> {
        self.0
            .iter()
            .rev()
            .find(|h| h.key == *key && h.fetched.elapsed() < Duration::from_secs(1800))
            .map(|hit| Artwork {
                url: hit.url.clone(),
                status: hit.status,
                image: None,
            })
    }
    fn put(&mut self, key: Key, art: &Artwork) {
        if self.0.len() >= 64 {
            self.0.pop_front();
        }
        self.0.push_back(Hit {
            key,
            url: art.url.clone(),
            status: art.status,
            fetched: std::time::Instant::now(),
        });
    }
}
static CATALOG: std::sync::LazyLock<std::sync::Mutex<CatalogCache>> =
    std::sync::LazyLock::new(Default::default);

pub fn lookup(
    title: &str,
    artist: &str,
    album: &str,
    album_artist: &str,
    duration: Option<Duration>,
    download_image: bool,
    sources: Sources,
) -> Result<Option<Artwork>, &'static str> {
    let key = (!download_image
        && title.len() + artist.len() + album.len() + album_artist.len() <= 1024)
        .then(|| Key {
            tags: [title, artist, album, album_artist].map(str::to_owned),
            duration,
            sources,
        });
    if let Some(hit) = key.as_ref().and_then(|k| CATALOG.lock().ok()?.get(k)) {
        return Ok(Some(hit));
    }
    let agent = https_agent();
    let deezer = if sources.deezer {
        deezer_album(lead_artist(artist), album, album_artist)
    } else {
        Ok(None)
    };
    let (url, status) = match deezer {
        Ok(Some(url)) => (url, "Found Deezer album artwork."),
        result => {
            if sources.apple
                && let Some(url) =
                    apple_lookup(&agent, title, artist, album, album_artist, duration)?
            {
                (url, "Found Apple Music artwork.")
            } else {
                result?;
                return Ok(None);
            }
        }
    };
    let image = if download_image {
        agent.get(&url).call().ok().and_then(|mut response| {
            response
                .body_mut()
                .with_config()
                .limit(2 * 1024 * 1024)
                .read_to_vec()
                .ok()
        })
    } else {
        None
    };
    let art = Artwork { url, image, status };
    if let Some(key) = key
        && let Ok(mut cache) = CATALOG.lock()
    {
        cache.put(key, &art);
    }
    Ok(Some(art))
}

fn query(
    agent: &ureq::Agent,
    endpoint: &str,
    key: &str,
    value: &str,
    entity: &str,
    limit: &str,
) -> Result<Vec<Match>, &'static str> {
    let search: Search = agent
        .get(format!("https://itunes.apple.com/{endpoint}"))
        .query(key, value)
        .query("entity", entity)
        .query("limit", limit)
        .call()
        .map_err(|_| "Apple Music artwork lookup could not connect.")?
        .body_mut()
        .with_config()
        .limit(1024 * 1024)
        .read_json()
        .map_err(|_| "Apple Music returned an unreadable artwork list.")?;
    Ok(search.results)
}

fn album_cover(items: Vec<Match>, artist: &str, album: &str, album_artist: &str) -> Option<String> {
    let artist = normalize(artist);
    let album = album_key(album);
    items
        .into_iter()
        .filter(|item| {
            item.artist_name
                .as_deref()
                .is_some_and(|name| same_release_artist(name, &artist, album_artist))
                && item
                    .collection_name
                    .as_deref()
                    .is_some_and(|name| album_key(name) == album)
        })
        .find_map(|item| image_url(item.artwork_url100.as_deref()?))
}

fn base_title(title: &str) -> &str {
    let lower = title.to_ascii_lowercase();
    for separator in [" (feat. ", " (ft. ", " (featuring ", " [feat. ", " [ft. "] {
        if let Some((head, rest)) = lower.rsplit_once(separator)
            && rest.ends_with(if separator.contains('(') { ')' } else { ']' })
            && !rest[..rest.len() - 1].contains([')', ']'])
        {
            return title[..head.len()].trim();
        }
    }
    title.trim()
}

fn lead_artist(artist: &str) -> &str {
    artist.split(';').next().unwrap_or(artist).trim()
}

fn song_cover(
    items: Vec<Match>,
    title: &str,
    artist: &str,
    album: &str,
    album_artist: &str,
    duration: Option<Duration>,
) -> Option<String> {
    let base = normalize(base_title(title));
    let lead = normalize(lead_artist(artist));
    let title = normalize(title);
    let artist = normalize(artist);
    let album = album_key(album);
    items
        .into_iter()
        .filter_map(|item| {
            let exact = same(item.track_name.as_deref(), &title)
                && same(item.artist_name.as_deref(), &artist);
            if !exact
                && (base.is_empty() || normalize(base_title(item.track_name.as_deref()?)) != base)
            {
                return None;
            }
            let url = image_url(item.artwork_url100.as_deref()?)?;
            let album_match = !album.is_empty()
                && item
                    .collection_name
                    .as_deref()
                    .is_some_and(|name| album_key(name) == album);
            let distance = duration
                .zip(item.track_time_millis)
                .map(|(duration, millis)| duration.abs_diff(Duration::from_millis(millis)));
            let credit = item.artist_name.as_deref()?;
            if !exact
                && normalize(credit) != lead
                && !(album_match
                    && (same_release_artist(credit, &lead, album_artist)
                        || (distance.is_some_and(|delta| delta <= Duration::from_secs(3))
                            && has_contributor(credit, &lead))))
            {
                return None;
            }
            // Keep the exact song/artist match when a local tag names a different release.
            if !exact && !album_match && distance.is_none() {
                return None;
            }
            if (!album_match || !exact)
                && distance.is_some_and(|delta| delta > Duration::from_secs(12))
            {
                return None;
            }
            Some((
                (!album_match, !exact, distance.unwrap_or(Duration::MAX)),
                url,
            ))
        })
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, url)| url)
}

fn image_url(raw: &str) -> Option<String> {
    let url = raw.replacen("http://", "https://", 1);
    let uri: ureq::http::Uri = url.parse().ok()?;
    if uri.scheme_str() != Some("https")
        || !uri
            .host()
            .is_some_and(|host| host.ends_with(".mzstatic.com"))
    {
        return None;
    }
    let resized = match url.strip_suffix("/100x100bb.jpg") {
        Some(prefix) => format!("{prefix}/600x600bb.jpg"),
        None => url,
    };
    crate::presence::public_artwork_url(&resized).then_some(resized)
}

#[test]
fn unusable_image_does_not_block_fallback() {
    assert!(image_url("https://is1.mzstatic.com/art.jpg#fragment").is_none());
    assert!(image_url(&format!("https://is1.mzstatic.com/{}", "x".repeat(300))).is_none());
}

fn same(value: Option<&str>, key: &str) -> bool {
    !key.is_empty() && value.is_some_and(|value| normalize(value) == key)
}

fn album_key(value: &str) -> String {
    let value = value.trim().to_lowercase();
    normalize(
        value
            .strip_suffix(" - ep")
            .or_else(|| value.strip_suffix(" - single"))
            .unwrap_or(&value),
    )
}

fn normalize(value: &str) -> String {
    value
        .chars()
        .flat_map(char::to_lowercase)
        .map(|character| if character == '$' { 's' } else { character })
        .filter(|character| character.is_alphanumeric())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_cache_respects_provider_and_expiry() {
        let mut cache = CatalogCache::default();
        let key = |deezer| Key {
            tags: Default::default(),
            duration: None,
            sources: Sources {
                apple: true,
                deezer,
            },
        };
        cache.put(
            key(false),
            &Artwork {
                url: "https://example.com/image.jpg".into(),
                status: "found",
                image: Some(vec![0]),
            },
        );
        assert!(cache.get(&key(false)).unwrap().image.is_none());
        assert!(cache.get(&key(true)).is_none());
        cache.0[0].fetched -= Duration::from_secs(1801);
        assert!(cache.get(&key(false)).is_none());
    }

    #[test]
    fn album_match_checks_artist_release_and_host() {
        let find = |name: &str, release: &str, host: &str| {
            let albums = Albums {
                data: vec![Album {
                    title: release.into(),
                    artist: Artist { name: name.into() },
                    cover_big: Some(format!("https://{host}/images/cover/test.jpg")),
                }],
            };
            matching_album(albums, "Juicy J", "Dem Goats", "")
        };
        let host = "cdn-images.dzcdn.net";
        assert!(find("JUICY J", "Dem Goats", host).is_some());
        assert!(find("Other", "Dem Goats", host).is_none());
        assert!(find("Juicy J", "Dem Goats Deluxe", host).is_none());
        assert!(find("Juicy J", "Dem Goats", "cdn-images.dzcdn.net.invalid").is_none());
    }

    #[test]
    #[ignore = "explicit public catalog integration test, run alone"]
    fn live_deezer_album() {
        let art = lookup(
            "Eye For A Eye",
            "Juicy J",
            "Dem Goats",
            "",
            None,
            true,
            Sources {
                apple: false,
                deezer: true,
            },
        )
        .unwrap()
        .unwrap();
        assert!(
            art.image
                .as_deref()
                .is_some_and(|bytes| image::load_from_memory(bytes).is_ok())
        );
    }

    #[test]
    fn joint_releases_match_album_credits_without_accepting_unrelated_songs() {
        let results = || {
            serde_json::from_str::<Search>(r#"{"results":[{"artistName":"$uicideboy$ & Germ","trackName":"Sorry for the Delay","collectionName":"DIRTIESTNASTIEST$UICIDE","artworkUrl100":"https://is1-ssl.mzstatic.com/image/100x100bb.jpg","trackTimeMillis":172400}]}"#).unwrap().results
        };
        let album = "DIRTIESTNASTIEST$UICIDE";
        let artists = "$uicideboy$; Germ";
        let find = |artist, release, credits, elapsed| {
            song_cover(
                results(),
                "Sorry for the Delay",
                artist,
                release,
                credits,
                elapsed,
            )
        };
        let duration = Some(Duration::from_secs(172));
        assert!(find("$uicideboy$", album, artists, None).is_some());
        assert!(find("$uicideboy$", album, "", duration).is_some());
        assert!(find("Germ", album, "", duration).is_some());
        assert!(find("Germ", album, "", None).is_none());
        assert!(find("$uicideboy$", "Other", artists, duration).is_none());
        assert!(find("Germ", album, "", Some(Duration::from_secs(150))).is_none());
        assert!(find("Ger", album, "", duration).is_none());
        assert!(album_cover(results(), "$uicideboy$", album, artists).is_some());
        assert!(album_cover(results(), "Other", album, "").is_none());
    }

    #[test]
    #[ignore = "explicit public catalog integration test, run alone"]
    fn live_apple_joint_release() {
        let art = lookup(
            "Sorry for the Delay",
            "$uicideboy$",
            "DIRTIESTNASTIEST$UICIDE",
            "$uicideboy$; Germ",
            Some(Duration::from_secs(172)),
            true,
            Sources {
                apple: true,
                deezer: false,
            },
        )
        .unwrap()
        .unwrap();
        assert!(crate::presence::public_artwork_url(&art.url));
        assert!(art.image.as_deref().and_then(crate::cover_image).is_some());
    }

    #[test]
    fn guest_credits_need_corroborating_metadata() {
        let find = |name, seconds: Option<u64>| {
            let items = serde_json::from_str::<Search>(r#"{"results":[{"trackName":"Winter (feat. Guest)","artistName":"Xavier Wulf","trackTimeMillis":103000,"artworkUrl100":"https://is1.mzstatic.com/example/100x100bb.jpg"}]}"#).unwrap().results;
            song_cover(
                items,
                name,
                "Xavier Wulf; Guest",
                "",
                "",
                seconds.map(Duration::from_secs),
            )
        };
        assert_eq!(
            find("Winter", Some(103)).as_deref(),
            Some("https://is1.mzstatic.com/example/600x600bb.jpg")
        );
        assert!(find("Winter", None).is_none());
        assert!(find("Winter", Some(145)).is_none());
        assert!(find("Winter (Remix)", Some(103)).is_none());
    }

    #[test]
    fn exact_song_and_artist_can_supply_artwork_when_release_tags_differ() {
        let results = || {
            serde_json::from_str::<Search>(r#"{"results":[{"trackName":"Styrofoam","artistName":"Suicideboys","collectionName":"The Coast of Ashes Saga - EP","trackTimeMillis":82000,"artworkUrl100":"https://is1-ssl.mzstatic.com/image/cover.jpg"}]}"#).unwrap().results
        };
        let duration = Some(Duration::from_secs(82));
        assert_eq!(
            song_cover(
                results(),
                "Styrofoam",
                "$uicideboy$",
                "Local album",
                "",
                duration
            )
            .as_deref(),
            Some("https://is1-ssl.mzstatic.com/image/cover.jpg")
        );
        assert!(
            song_cover(
                results(),
                "Styrofoam",
                "Another artist",
                "Local album",
                "",
                duration
            )
            .is_none()
        );
        assert!(
            song_cover(
                results(),
                "Styrofoam",
                "$uicideboy$",
                "Local album",
                "",
                Some(Duration::from_secs(150))
            )
            .is_none()
        );
    }
}
