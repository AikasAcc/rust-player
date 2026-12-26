//! Explicit online searches. Keep the playing result set alive across new searches.
mod soundcloud;
#[cfg(windows)]
mod spotify;
use super::{Player, Result, TrackId, egui, stream, valid, words};
use rand::seq::SliceRandom;

use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Weak, mpsc},
    time::Duration,
};

pub(super) const PREFIX: &str = "https://music-service.invalid/catalog/";
pub(super) fn direct(url: &str) -> Option<String> {
    url.strip_prefix(PREFIX)?
        .strip_prefix("video/")
        .filter(|id| valid(id))
        .map(str::to_owned)
}
#[derive(Clone)]

struct Hit {
    artist_key: Option<String>,
    id: TrackId,
    path: PathBuf,
    cover: Option<PathBuf>,
    song: stream::MediaTrack,
}
impl Hit {
    fn playlist_path(&self) -> PathBuf {
        let mut path = self.path.clone();
        if let Some(url) = self
            .cover
            .as_deref()
            .and_then(|p| stream::url(p).strip_prefix(&format!("{PREFIX}image/")))
        {
            path.as_mut_os_string().push(format!("|{url}"));
        }
        path
    }
}
type Rows = Arc<Vec<Hit>>;

type Pending<T> = Option<(Arc<()>, mpsc::Receiver<Result<T>>)>;
#[derive(Default)]
pub(in crate::services) struct Discovery {
    #[cfg(windows)]
    sp_job: Option<spotify::Job>,
    #[cfg(windows)]
    sc_job: Option<soundcloud::catalog::Job>,
    spotify: bool,
    sp_artists: bool,
    sp_albums: bool,
    sp_record_parent: Option<(Section, Option<Section>)>,
    sp_play: bool,
    // Positions in the immutable search results, independent of display order.
    pub(super) shuffle_order: Vec<usize>,
    artist_id: Option<String>,
    portrait: Option<PathBuf>,
    portrait_request: Pending<Option<PathBuf>>,
    play_request: Pending<Vec<Hit>>,
    album_list: bool,

    song_grid: bool,
    size: usize,

    soundcloud: bool,
    sc_profile: Option<soundcloud::Profile>,
    external: Vec<soundcloud::External>,
    query: String,
    section: Section,
    before_artist: Option<Section>,
    next: Option<String>,
    seen_tokens: std::collections::HashSet<String>,
    seen_tracks: std::collections::HashSet<String>,
    paused: bool,
    empty_pages: u8,
    pending: Pending<Page>,
    open: bool,
    submitted: String,
    rows: Rows,
    playing: Rows,
    covers: Option<crate::thumbnails::Cache>,
    large_art: Option<crate::thumbnails::Cache>,
    message: String,
}
const GRID_GAP: f32 = 12.;
fn grid_layout(width: f32, size: usize) -> (usize, f32) {
    let min = [156., 114., 210.][size];
    let cols = ((width + GRID_GAP) / (min + GRID_GAP)).floor().max(1.) as usize;
    let edge = ((width + GRID_GAP) / cols as f32 - GRID_GAP).clamp(1., 280.);
    (cols, edge)
}

fn insert<'a>(rows: &'a mut Vec<Hit>, key: &str, song: stream::MediaTrack) -> Option<&'a mut Hit> {
    if song.title.trim().is_empty() || song.artist.trim().is_empty() || key.len() > 100 {
        return None;
    }
    if rows
        .iter()
        .any(|r| stream::url(&r.path).strip_prefix(PREFIX) == Some(key))
    {
        return None;
    }
    let path = stream::media_entry(&format!("{PREFIX}{key}"), &song);
    let cover = key.starts_with("video/").then(|| path.clone());
    rows.push(Hit {
        artist_key: None,
        id: TrackId(rand::random()),
        path,
        song,
        cover,
    });
    rows.last_mut()
}

// Anonymous requests to the YouTube Music web client. The response is not a
// stable API. Only accept song rows with an explicit playable identifier.
#[derive(Clone, Default)]
enum Section {
    #[default]
    Songs,
    Albums,
    Artist {
        key: String,
        name: String,
    },
    Record {
        key: String,
        title: String,
        artist: String,
        cover: Option<PathBuf>,
    },
}
struct Page {
    sc_profile: Option<soundcloud::Profile>,
    external: Vec<soundcloud::External>,
    artist_id: Option<String>,
    hits: Vec<Hit>,

    next: Option<String>,
}
fn artist_id(data: &Value, q: &str) -> Option<String> {
    let shelves=data.pointer("/contents/tabbedSearchResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents")?.as_array()?;
    let name = q.trim().to_lowercase();
    for shelf in shelves {
        for row in shelf["musicShelfRenderer"]["contents"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let r = &row["musicResponsiveListItemRenderer"];
            let cols = &r["flexColumns"];
            for idx in [1, 0] {
                for run in cols[idx]["musicResponsiveListItemFlexColumnRenderer"]["text"]["runs"]
                    .as_array()
                    .into_iter()
                    .flatten()
                {
                    if !run["text"]
                        .as_str()
                        .is_some_and(|s| s.trim().to_lowercase() == name)
                    {
                        continue;
                    }
                    for target in [run, r] {
                        if let Some(id) = target["navigationEndpoint"]["browseEndpoint"]["browseId"]
                            .as_str()
                            .filter(|s| s.starts_with("UC") && s.len() == 24)
                        {
                            return Some(id.into());
                        }
                    }
                }
            }
        }
    }
    None
}
fn add_releases(rows: &mut Vec<Hit>, items: &Value, artist: &str) {
    for item in items.as_array().into_iter().flatten() {
        let r = &item["musicTwoRowItemRenderer"];
        let Some(key) = r["navigationEndpoint"]["browseEndpoint"]["browseId"]
            .as_str()
            .filter(|s| s.starts_with("MPRE") && s.len() < 90)
        else {
            continue;
        };
        let title = r["title"]["runs"][0]["text"].as_str().unwrap_or_default();
        let info: String = r["subtitle"]["runs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s["text"].as_str())
            .collect();
        let song = stream::MediaTrack {
            title: title.into(),
            artist: artist.into(),
            album: info,
            ..Default::default()
        };
        if let Some(hit) = insert(rows, &format!("album/{key}"), song) {
            hit.cover = thumbnail_from(&r["thumbnailRenderer"]);
        }
    }
}
fn discography(q: &str, search: &Value, current: &Weak<()>) -> Result<Vec<Hit>> {
    let id = if let Some(id) = artist_id(search, q) {
        id
    } else {
        let artists = fetch(
            "search",
            serde_json::json!({"query":q,"params":"EgWKAQIgAWoKEAkQBRAKEAMQBA%3D%3D"}),
            None,
            current,
        )?;
        let Some(id) = artist_id(&artists, q) else {
            return Ok(vec![]);
        };
        id
    };
    let artist = fetch("browse", serde_json::json!({"browseId":id}), None, current)?;
    let mut rows = Vec::new();
    let sections=artist.pointer("/contents/singleColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents");
    for section in sections.and_then(Value::as_array).into_iter().flatten() {
        let rail = &section["musicCarouselShelfRenderer"];
        let head = &rail["header"]["musicCarouselShelfBasicHeaderRenderer"];
        let title = &head["title"]["runs"][0];
        if !matches!(
            title["text"].as_str(),
            Some("Albums" | "Singles & EPs" | "Singles" | "EPs")
        ) {
            continue;
        }
        let endpoint = &title["navigationEndpoint"]["browseEndpoint"];
        let endpoint = if endpoint.is_object() {
            endpoint
        } else {
            &head["moreContentButton"]["buttonRenderer"]["navigationEndpoint"]["browseEndpoint"]
        };
        if let Some(key) = endpoint["browseId"].as_str() {
            let mut body = serde_json::json!({"browseId":key});
            if let Some(params) = endpoint["params"].as_str() {
                body["params"] = params.into();
            }
            let mut cursor = None;
            let mut seen = std::collections::HashSet::new();
            while let Ok(data) = fetch("browse", body.clone(), cursor.as_deref(), current) {
                let grid = if cursor.is_some() {
                    &data["continuationContents"]["gridContinuation"]
                } else {
                    let Some(grid)=data.pointer("/contents/singleColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents").and_then(Value::as_array).and_then(|v|v.iter().find_map(|s|s.get("gridRenderer"))) else{break;};
                    grid
                };
                add_releases(&mut rows, &grid["items"], q);
                let Some(token) = grid["continuations"][0]["nextContinuationData"]["continuation"]
                    .as_str()
                    .filter(|s| !s.is_empty() && seen.insert(s.to_string()))
                else {
                    break;
                };
                cursor = Some(token.to_owned());
                std::thread::sleep(Duration::from_millis(300));
            }
        }
        add_releases(&mut rows, &rail["contents"], q);
    }
    Ok(rows)
}
fn official_match<'a>(row: &'a Value, title: &str, artist: &str) -> Option<&'a str> {
    let kind=row.pointer("/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint/watchEndpointMusicSupportedConfigs/watchEndpointMusicConfig/musicVideoType")?.as_str()?;
    let column = |i: usize| {
        row["flexColumns"][i]["musicResponsiveListItemFlexColumnRenderer"]["text"]["runs"][0]["text"].as_str()
    };
    if kind != "MUSIC_VIDEO_TYPE_OMV" || !column(1)?.trim().eq_ignore_ascii_case(artist.trim()) {
        return None;
    }
    let name = column(0)?.trim().to_lowercase();
    let title = title.trim().to_lowercase();
    if name != title
        && ![
            " (official music video)",
            " (official video)",
            " [official video]",
            " [official music video]",
        ]
        .iter()
        .any(|suffix| name.strip_suffix(suffix) == Some(title.as_str()))
    {
        return None;
    }
    row["playlistItemData"]["videoId"]
        .as_str()
        .filter(|id| valid(id))
}
pub(super) fn official_video(
    title: &str,
    artist: &str,
    current: &Weak<()>,
) -> Result<Option<String>> {
    let artist = artist.split(';').next().unwrap_or_default().trim();
    let data = fetch(
        "search",
        serde_json::json!({"query":format!("{artist} {title}"),"params":"EgWKAQIQAWoKEAkQBRAKEAMQBA%3D%3D"}),
        None,
        current,
    )?;
    let shelves=data.pointer("/contents/tabbedSearchResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents").and_then(Value::as_array);
    Ok(shelves
        .into_iter()
        .flatten()
        .filter_map(|s| s["musicShelfRenderer"]["contents"].as_array())
        .flatten()
        .find_map(|r| official_match(&r["musicResponsiveListItemRenderer"], title, artist))
        .map(str::to_owned))
}

fn fetch(
    endpoint: &str,
    mut body: Value,
    cursor: Option<&str>,
    current: &Weak<()>,
) -> Result<Value> {
    if current.upgrade().is_none() {
        return Err("Search cancelled.".into());
    }
    if body.get("context").is_none() {
        body["context"] = serde_json::json!({"client":{"clientName":"WEB_REMIX","clientVersion":"1.20260101.01.00","hl":"en"}});
    }
    let mut req = super::super::agent()
        .post(format!(
            "https://music.youtube.com/youtubei/v1/{endpoint}?prettyPrint=false"
        ))
        .header("Origin", "https://music.youtube.com");
    if let Some(token) = cursor {
        req = req
            .query("ctoken", token)
            .query("continuation", token)
            .query("type", "next");
    }
    let mut res = req
        .send_json(body)
        .map_err(|_| "Could not connect to YouTube Music.")?;
    if !res.status().is_success() {
        return Err(format!(
            "YouTube Music search failed (HTTP {}).",
            res.status().as_u16()
        ));
    }
    let data: Value = res
        .body_mut()
        .with_config()
        .limit(4 * 1024 * 1024)
        .read_json()
        .map_err(|_| "Unreadable YouTube Music response.")?;
    Ok(data)
}
// Only public playlist IDs go to this anonymous Music endpoint. Account
// tokens and private IDs stay with the authenticated Google Data API.
pub(in crate::services) fn music_playlist(id: &str) -> Option<std::collections::HashSet<String>> {
    let owner = Arc::new(());
    let current = Arc::downgrade(&owner);
    let mut ids = std::collections::HashSet::new();
    let mut body = serde_json::json!({"browseId":format!("VL{id}")});
    let mut seen = std::collections::HashSet::new();
    loop {
        let data = fetch("browse", body, None, &current).ok()?;
        let rows=if seen.is_empty(){
            data.pointer("/contents/twoColumnBrowseResultsRenderer/secondaryContents/sectionListRenderer/contents")?.as_array()?.iter().find_map(|r|r.pointer("/musicPlaylistShelfRenderer/contents"))?
        }else{
            data["onResponseReceivedActions"].as_array()?.iter().find_map(|r|r.pointer("/appendContinuationItemsAction/continuationItems"))?
        }.as_array()?;
        let mut next = None;
        for row in rows {
            if let Some(token) = row
                .pointer("/continuationItemRenderer/continuationEndpoint/continuationCommand/token")
                .and_then(Value::as_str)
            {
                next = Some(token);
            } else if let Some(id) = row
                .pointer("/musicResponsiveListItemRenderer/playlistItemData/videoId")
                .and_then(Value::as_str)
                .filter(|s| valid(s))
            {
                ids.insert(id.to_owned());
            } else if row.get("continuationItemRenderer").is_some() {
                return None;
            }
        }
        let Some(token) = next else { return Some(ids) };
        if seen.len() >= 100 || !seen.insert(token.to_owned()) {
            return None;
        }
        body = serde_json::json!({"continuation":token});
    }
}
#[test]
#[ignore = "live YouTube Music playlist"]
fn live_music_playlist() {
    let ids = music_playlist("PLMC9KNkIncKtPzgY-5rmhvj7fax8fdxoj").unwrap();
    println!("YouTube Music IDs: {}", ids.len());
    assert!(ids.len() > 100);
}
fn page(q: &str, section: &Section, cursor: Option<&str>, current: &Weak<()>) -> Result<Page> {
    let mut body = serde_json::json!({});
    if let Section::Artist { key, .. } = section {
        return Ok(Page {
            hits: artist_songs(key, current)?,
            external: vec![],
            sc_profile: None,
            next: None,
            artist_id: None,
        });
    }
    let endpoint = if let Section::Record { key, .. } = section {
        body["browseId"] = key.clone().into();
        "browse"
    } else {
        body["query"] = q.into();
        body["params"] = if matches!(section, Section::Albums) {
            "EgWKAQIYAWoKEAkQBRAKEAMQBA%3D%3D"
        } else {
            "EgWKAQIIAWoKEAkQBRAKEAMQBA%3D%3D"
        }
        .into();
        "search"
    };
    let data = fetch(endpoint, body, cursor, current)?;
    // Album title searches can succeed even when there is no matching artist.
    let mut rows = if matches!(section, Section::Albums) && cursor.is_none() {
        discography(q, &data, current).unwrap_or_default()
    } else {
        Vec::new()
    };
    let mut next = None;
    let shelves: Vec<_> = if cursor.is_some() {
        vec![&data["continuationContents"]["musicShelfContinuation"]]
    } else {
        data.pointer("/contents/tabbedSearchResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents")
.or_else(||data.pointer("/contents/twoColumnBrowseResultsRenderer/secondaryContents/sectionListRenderer/contents"))
.or_else(||data.pointer("/contents/singleColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents"))
.and_then(Value::as_array).ok_or("Unexpected YouTube Music search response.")?.iter().filter_map(|s|s.get("musicShelfRenderer")).collect()
    };
    for shelf in shelves {
        next = shelf["continuations"][0]["nextContinuationData"]["continuation"]
            .as_str()
            .filter(|s| !s.is_empty() && Some(*s) != cursor)
            .map(str::to_owned);
        for item in shelf["contents"].as_array().into_iter().flatten() {
            let r = &item["musicResponsiveListItemRenderer"];
            let cols = &r["flexColumns"];
            let text = |col: usize| {
                cols[col]["musicResponsiveListItemFlexColumnRenderer"]["text"]["runs"][0]["text"]
                    .as_str()
                    .unwrap_or_default()
            };
            match section {
                Section::Artist { .. } => unreachable!(),
                Section::Songs => add_song(&mut rows, r),
                Section::Albums => {
                    let Some(key) = r["navigationEndpoint"]["browseEndpoint"]["browseId"]
                        .as_str()
                        .filter(|s| s.starts_with("MPRE") && s.len() < 90)
                    else {
                        continue;
                    };
                    let runs =
                        &cols[1]["musicResponsiveListItemFlexColumnRenderer"]["text"]["runs"];
                    let info: Vec<_> = runs
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|v| v["text"].as_str())
                        .collect();
                    let artist = info.get(2).copied().unwrap_or(q);
                    let song = stream::MediaTrack {
                        title: text(0).into(),
                        artist: artist.into(),
                        album: info.concat(),
                        ..Default::default()
                    };
                    if let Some(hit) = insert(&mut rows, &format!("album/{key}"), song) {
                        hit.cover = thumbnail(r);
                    }
                }
                Section::Record {
                    title,
                    artist,
                    cover,
                    ..
                } => {
                    let Some(id) = r["playlistItemData"]["videoId"]
                        .as_str()
                        .filter(|s| valid(s))
                    else {
                        continue;
                    };
                    let artist = if text(1).is_empty() || text(1).ends_with("plays") {
                        artist.as_str()
                    } else {
                        text(1)
                    };
                    let length = r["fixedColumns"][0]["musicResponsiveListItemFixedColumnRenderer"]
                        ["text"]["runs"][0]["text"]
                        .as_str()
                        .and_then(duration);
                    let song = stream::MediaTrack {
                        title: text(0).into(),
                        artist: artist.into(),
                        album: title.clone(),
                        duration: length,
                        number: None,
                    };
                    if let Some(hit) = insert(&mut rows, &format!("video/{id}"), song) {
                        hit.artist_key = primary_artist(r).map(str::to_owned);
                        hit.cover = cover.clone();
                    }
                }
            }
        }
    }
    let artist_id = if cursor.is_none() && !matches!(section, Section::Record { .. }) {
        artist_id(&data, q)
    } else {
        None
    };
    Ok(Page {
        sc_profile: None,
        external: Vec::new(),
        hits: rows,
        next,
        artist_id,
    })
}
fn music(q: &str, current: &Weak<()>) -> Result<Rows> {
    Ok(Arc::new(page(q, &Section::Songs, None, current)?.hits))
}

pub(crate) fn music_lyrics(
    title: &str,
    artist: &str,
    length: Option<Duration>,
) -> Result<Option<String>> {
    let owner = Arc::new(());
    let current = Arc::downgrade(&owner);
    let rows = music(&format!("{artist} {title}"), &current)?;
    let Some(video) = rows
        .iter()
        .filter(|row| {
            row.song.title.trim().to_lowercase() == title.trim().to_lowercase()
                && row
                    .song
                    .artist
                    .split(';')
                    .any(|a| a.trim().to_lowercase() == artist.trim().to_lowercase())
                && length
                    .zip(row.song.duration)
                    .is_none_or(|(a, b)| a.abs_diff(b) <= Duration::from_secs(5))
        })
        .min_by_key(|r| {
            length
                .zip(r.song.duration)
                .map_or(Duration::MAX, |(a, b)| a.abs_diff(b))
        })
        .and_then(|r| direct(stream::url(&r.path)))
    else {
        return Ok(None);
    };
    lyrics_for_id(&video, &current, false)
}

pub(super) fn video_lyrics(video: &str) -> Result<Option<String>> {
    if !valid(video) {
        return Ok(None);
    }
    let owner = Arc::new(());
    lyrics_for_id(video, &Arc::downgrade(&owner), true)
}

fn lyrics_for_id(video: &str, current: &Weak<()>, timed: bool) -> Result<Option<String>> {
    let next = fetch("next", serde_json::json!({"videoId":video}), None, current)?;
    let Some(id)=next.pointer("/contents/singleColumnMusicWatchNextResultsRenderer/tabbedRenderer/watchNextTabbedResultsRenderer/tabs").and_then(Value::as_array).and_then(|tabs|tabs.iter().map(|t|&t["tabRenderer"]).find(|t|t["title"]=="Lyrics")).and_then(|tab|tab["endpoint"]["browseEndpoint"]["browseId"].as_str()) else{return Ok(None)};
    if timed {
        // The desktop description shelf usually contains only plain text.
        let request = serde_json::json!({"browseId":id,"context":{"client":{
            "clientName":"ANDROID_MUSIC","clientVersion":"8.30.54","androidSdkVersion":34,"hl":"en"
        }}});
        if let Ok(data)=fetch("browse",request,None,current)
            && let Some(lines)=data.pointer("/contents/elementRenderer/newElement/type/componentType/model/timedLyricsModel/lyricsData/timedLyricsData").and_then(Value::as_array)
            && let Some(text)=parse_cues(lines){
                return Ok(Some(text));
            }
    }
    let data = fetch("browse", serde_json::json!({"browseId":id}), None, current)?;
    Ok(data.pointer("/contents/sectionListRenderer/contents/0/musicDescriptionShelfRenderer/description/runs").and_then(Value::as_array).map(|runs|runs.iter().filter_map(|r|r["text"].as_str()).collect()))
}

fn parse_cues(rows: &[Value]) -> Option<String> {
    use std::fmt::Write;
    let mut plain = String::new();
    let mut timed = String::new();
    let mut complete = true;
    let mut previous_end = None;
    let mut previous_start = None;
    for row in rows {
        let line = row["lyricLine"]
            .as_str()
            .unwrap_or("")
            .replace(['\n', '\r'], " ");
        let line = line.trim();
        if !line.is_empty() {
            let _ = writeln!(plain, "{line}");
        }
        let timestamp = |key: &str| {
            let n = &row["cueRange"][key];
            n.as_u64()
                .or_else(|| n.as_str()?.parse().ok())
                .filter(|ms| *ms < 86_400_000)
        };
        let Some(start) = timestamp("startTimeMilliseconds") else {
            if !line.is_empty() {
                complete = false;
            }
            continue;
        };
        if previous_start.is_some_and(|last| last > start) {
            complete = false;
        }
        previous_start = Some(start);
        let mut push = |ms: u64, text: &str| {
            let _ = writeln!(
                timed,
                "[{:02}:{:02}.{:03}]{text}",
                ms / 60000,
                (ms / 1000) % 60,
                ms % 1000
            );
        };
        if let Some(end) = previous_end
            && end < start
        {
            push(end, "");
        }
        push(start, line);
        previous_end = timestamp("endTimeMilliseconds").filter(|end| *end > start);
    }
    if plain.is_empty() {
        return None;
    }
    if !complete || timed.is_empty() {
        return Some(plain);
    }
    if let Some(ms) = previous_end {
        let _ = writeln!(
            timed,
            "[{:02}:{:02}.{:03}]",
            ms / 60000,
            (ms / 1000) % 60,
            ms % 1000
        );
    }
    Some(timed)
}

fn duration(s: &str) -> Option<Duration> {
    let mut parts = s.split(':');
    let a = parts.next()?.parse::<u64>().ok()?;
    let b = parts.next()?.parse::<u64>().ok()?;
    if b >= 60 || a > 999 {
        return None;
    }
    let mut t = a * 60 + b;
    if let Some(sec) = parts.next() {
        let sec = sec.parse::<u64>().ok()?;
        if sec >= 60 || parts.next().is_some() {
            return None;
        }
        t = t * 60 + sec;
    }
    Some(Duration::from_secs(t))
}

pub(super) fn artwork_url(s: &str) -> bool {
    s.len() < 1500
        && [
            "https://i1.sndcdn.com/",
            "https://i.scdn.co/image/",
            "https://lh3.googleusercontent.com/",
            "https://yt3.googleusercontent.com/",
            "https://i.ytimg.com/",
        ]
        .iter()
        .any(|base| s.starts_with(base))
        && !s.contains(['#', '|', '\n', '\r'])
}

fn add_song(rows: &mut Vec<Hit>, item: &Value) {
    let Some(video) = item["playlistItemData"]["videoId"]
        .as_str()
        .filter(|v| valid(v))
    else {
        return;
    };
    let cols = &item["flexColumns"];
    let title = cols[0]["musicResponsiveListItemFlexColumnRenderer"]["text"]["runs"][0]["text"]
        .as_str()
        .unwrap_or_default();
    let Some(parts) =
        cols[1]["musicResponsiveListItemFlexColumnRenderer"]["text"]["runs"].as_array()
    else {
        return;
    };
    let mut album = "";
    let mut artists = vec![];
    let mut length = None;
    for part in parts {
        let text = part["text"].as_str().unwrap_or_default();
        let page = &part["navigationEndpoint"]["browseEndpoint"]["browseEndpointContextSupportedConfigs"]
            ["browseEndpointContextMusicConfig"]["pageType"];
        match page.as_str() {
            Some("MUSIC_PAGE_TYPE_ARTIST") => artists.push(text),
            Some("MUSIC_PAGE_TYPE_ALBUM") => album = text,
            _ => {
                if let Some(t) = duration(text) {
                    length = Some(t)
                }
            }
        }
    }
    if artists.is_empty() {
        artists.push(
            parts
                .first()
                .and_then(|p| p["text"].as_str())
                .unwrap_or_default(),
        );
    }
    let song = stream::MediaTrack {
        title: title.into(),
        artist: artists.join("; "),
        album: album.into(),
        duration: length,
        number: None,
    };
    if let Some(hit) = insert(rows, &format!("video/{video}"), song) {
        hit.artist_key = primary_artist(item).map(str::to_owned);
        if let Some(cover) = thumbnail(item) {
            hit.cover = Some(cover);
        }
    }
}
fn thumbnail(item: &Value) -> Option<PathBuf> {
    thumbnail_from(&item["thumbnail"])
}
fn remote_destinations(
    service: super::Service,
    idx: usize,
    ui: &mut egui::Ui,
    account: &crate::services::Account,
    selection: &mut Option<(usize, super::Service, crate::services::List)>,
) -> usize {
    if account.token.is_empty() || account.lists.lists.is_empty() {
        return 0;
    }
    ui.strong(service.details().0);
    let mut count = 0;
    for list in &account.lists.lists {
        if list.id.is_empty() {
            continue;
        }
        count += 1;
        let row = ui
            .push_id(&list.id, |ui| {
                ui.add_enabled(account.job.is_none(), egui::Button::new(&list.name))
                    .on_hover_text(format!(
                        "Save directly to your {} account",
                        service.details().0
                    ))
            })
            .inner;
        if row.clicked() {
            *selection = Some((idx, service, list.clone()));
            ui.close();
        }
    }
    ui.separator();
    ui.strong("Local playlists");
    count
}

fn large_url(url: &str) -> String {
    sized_url(url, 768)
}
pub(super) fn sized_url(url: &str, edge: u32) -> String {
    if let Some(key) = url.strip_prefix("https://i.scdn.co/image/")
        && let Some(big) = crate::services::spotify::large_image(key)
    {
        return format!("https://i.scdn.co/image/{big}");
    }
    if url.starts_with("https://i.ytimg.com/") {
        return url.replace("/mqdefault.jpg", "/hqdefault.jpg");
    }
    if artwork_url(url)
        && let Some((base, size)) = url.rsplit_once('=')
        && (size.starts_with('w') || size.starts_with('s'))
        && size.as_bytes().get(1).is_some_and(u8::is_ascii_digit)
    {
        let current = size[1..]
            .split(|c: char| !c.is_ascii_digit())
            .next()
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or_default();
        if current < edge {
            return format!("{base}=w{edge}-h{edge}-l90-rj");
        }
    }
    url.to_owned()
}
fn thumbnail_from(source: &Value) -> Option<PathBuf> {
    let img = source["musicThumbnailRenderer"]["thumbnail"]["thumbnails"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| {
            Some((
                v["width"].as_u64()?,
                v["url"].as_str().filter(|s| artwork_url(s))?,
            ))
        })
        .min_by_key(|(w, _)| (*w < 384, w.abs_diff(384)))?;
    Some(PathBuf::from(format!("{PREFIX}image/{}", img.1)))
}

pub(super) fn match_song(title: &str, artist: &str, current: &Weak<()>) -> Result<String> {
    let artist = artist.split(';').next().unwrap_or(artist);
    let rows = music(&format!("{artist} {title}"), current)?;
    let title = words(title);
    let artist = words(artist);
    rows.iter()
        .find(|r| {
            words(&r.song.title) == title && r.song.artist.split(';').any(|a| words(a) == artist)
        })
        .and_then(|r| direct(stream::url(&r.path)))
        .ok_or_else(|| "No exact YouTube Music match. Try searching by song title.".into())
}
#[cfg(test)]
fn find(q: &str, current: &Weak<()>) -> Result<Rows> {
    if q.trim().is_empty() {
        return Err("Enter a song or artist.".into());
    }
    music(q, current)
}

fn primary_artist(row: &Value) -> Option<&str> {
    let runs = row
        .pointer("/flexColumns/1/musicResponsiveListItemFlexColumnRenderer/text/runs")?
        .as_array()?;
    runs.iter().find_map(|r| {
        r.pointer("/navigationEndpoint/browseEndpoint/browseId")?
            .as_str()
            .filter(|id| id.starts_with("UC"))
    })
}

fn artist_songs(id: &str, current: &Weak<()>) -> Result<Vec<Hit>> {
    let profile = fetch("browse", serde_json::json!({"browseId":id}), None, current)?;
    let shelves = "/contents/singleColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents";
    let shelf = profile
        .pointer(shelves)
        .and_then(Value::as_array)
        .and_then(|sections| sections.iter().find_map(|s| s.get("musicShelfRenderer")))
        .ok_or("Artist songs unavailable.")?;
    let mut rows = vec![];
    let mut collect = |s: &Value| {
        for item in s["contents"].as_array().into_iter().flatten() {
            let r = &item["musicResponsiveListItemRenderer"];
            if primary_artist(r) == Some(id) {
                add_song(&mut rows, r);
            }
        }
    };
    let endpoint = &shelf["title"]["runs"][0]["navigationEndpoint"]["browseEndpoint"];
    if let Some(key) = endpoint["browseId"]
        .as_str()
        .filter(|s| s.starts_with("VL"))
    {
        let mut body = serde_json::json!({"browseId":key});
        if let Some(params) = endpoint["params"].as_str() {
            body["params"] = params.into();
        }
        if let Ok(data) = fetch("browse", body, None, current) {
            let sections=data.pointer(shelves).or_else(||data.pointer("/contents/twoColumnBrowseResultsRenderer/secondaryContents/sectionListRenderer/contents"));
            for s in sections.and_then(Value::as_array).into_iter().flatten() {
                collect(&s["musicPlaylistShelfRenderer"]);
            }
        }
    }
    collect(shelf);
    Ok(rows)
}

impl Discovery {
    pub(super) fn random_track(&self) -> Option<TrackId> {
        use rand::seq::IndexedRandom;
        self.playing.choose(&mut rand::rng()).map(|r| r.id)
    }
    fn position(&self, id: TrackId) -> Option<usize> {
        let raw = self.playing.iter().position(|r| r.id == id)?;
        if self.shuffle_order.is_empty() {
            Some(raw)
        } else {
            self.shuffle_order.iter().position(|&i| i == raw)
        }
    }
    fn row_index(&self, pos: usize) -> Option<usize> {
        let raw = if self.shuffle_order.is_empty() {
            pos
        } else {
            *self.shuffle_order.get(pos)?
        };
        (raw < self.playing.len()).then_some(raw)
    }

    pub(super) fn cancel_play(&mut self) {
        self.play_request = None;
    }
    fn request_play(
        &mut self,
        ctx: &egui::Context,
        load: impl FnOnce(&Weak<()>) -> Result<Vec<Hit>> + Send + 'static,
    ) {
        let (tx, rx) = mpsc::channel();
        let owner = Arc::new(());
        let current = Arc::downgrade(&owner);
        self.play_request = Some((owner, rx));
        let wake = ctx.clone();
        std::thread::spawn(move || {
            let result = load(&current);
            if tx.send(result).is_ok() {
                wake.request_repaint();
            }
        });
    }
    pub(super) fn play_pending(&self) -> bool {
        self.play_request.is_some()
    }
    pub(super) fn take_play(&mut self) -> Option<Result<TrackId>> {
        let (_, rx) = self.play_request.as_ref()?;
        let result = match rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(_) => Err("Playback request interrupted.".into()),
            Ok(rows) => rows,
        };
        self.play_request = None;
        Some(result.and_then(|rows| {
            let id = rows.first().ok_or("No matching playable songs found.")?.id;
            self.playing = if self.spotify && self.rows.first().is_some_and(|r| r.id == id) {
                self.rows.clone()
            } else {
                Arc::new(rows)
            };
            self.shuffle_order.clear();
            Ok(id)
        }))
    }
    fn open_artist(&mut self, ctx: &egui::Context, key: String, name: String) {
        if matches!(&self.section,Section::Artist{key:id,..} if id==&key) {
            return;
        }
        self.sp_albums = false;
        self.before_artist = Some(self.section.clone());
        let section = Section::Artist {
            key: key.clone(),
            name,
        };
        if self.soundcloud && self.sc_profile.as_ref().is_some_and(|p| p.slug == key) {
            self.section = section;
            self.play_request = None;
            return;
        }
        let existing: Vec<_> = self
            .rows
            .iter()
            .filter(|r| r.artist_key.as_deref() == Some(&key))
            .cloned()
            .collect();
        if self.artist_id.as_ref() != Some(&key) {
            self.portrait = None;
            self.portrait_request = None;
        }
        self.load(ctx, section, false);
        if self.spotify {
            return;
        }
        // Keep verified rows visible while the rest of the profile loads.
        self.seen_tracks
            .extend(existing.iter().map(|r| stream::url(&r.path).to_owned()));
        self.rows = Arc::new(existing);
    }
    fn submit(&mut self, ctx: &egui::Context) {
        self.sp_artists = false;
        self.artist_id = None;
        self.portrait = None;
        self.portrait_request = None;
        self.submitted = self.query.trim().to_owned();

        self.load(ctx, Section::Songs, false);
    }
    fn load(&mut self, ctx: &egui::Context, section: Section, more: bool) {
        self.open = true;
        self.sp_record_parent = None;
        if !matches!(section, Section::Artist { .. }) {
            self.sp_albums = false;
            self.before_artist = None;
        }
        self.paused = false;
        if !more || self.rows.is_empty() {
            self.message.clear();
        }
        if !more {
            #[cfg(windows)]
            {
                self.sc_job = None;
            }
            self.sc_profile = None;
            self.external.clear();
            self.play_request = None;
            self.rows = Rows::default();

            self.next = None;
            self.seen_tokens.clear();
            self.seen_tracks.clear();
            self.empty_pages = 0;
        }
        #[cfg(windows)]
        {
            self.sp_job = None;
            self.sp_play = false;
            if self.spotify {
                self.pending = None;
                self.artist_id = None;
                self.portrait_request = None;
                self.portrait = None;
                self.sp_job = Some(spotify::Job::new(
                    &self.submitted,
                    &section,
                    self.sp_artists && matches!(section, Section::Albums),
                    self.sp_albums,
                ));
                self.section = section;
                return;
            }
        }
        let sc = self.soundcloud;
        let cursor = self.next.clone();
        self.section = section.clone();
        let q = self.submitted.clone();
        let (tx, rx) = mpsc::channel();
        let owner = Arc::new(());
        let current = Arc::downgrade(&owner);
        self.pending = Some((owner, rx));
        let wake = ctx.clone();
        std::thread::spawn(move || {
            if cursor.is_some() {
                std::thread::sleep(Duration::from_millis(300));
            }
            let result = if sc {
                if let Section::Artist { key, .. } = &section {
                    soundcloud::search(key, cursor.as_deref(), &current, true)
                } else {
                    soundcloud::page(&q, cursor.as_deref(), &current)
                }
            } else {
                page(&q, &section, cursor.as_deref(), &current)
            };

            let _ = tx.send(result);
            wake.request_repaint();
        });
    }
    fn append_page(&mut self, page: Page) {
        if let Some(profile) = page.sc_profile {
            self.sc_profile = Some(profile);
        }
        if page.artist_id.is_some() {
            self.artist_id = page.artist_id;
        }
        self.external.extend(
            page.external
                .into_iter()
                .filter(|row| self.seen_tracks.insert(row.source.clone())),
        );
        let follow = Arc::ptr_eq(&self.playing, &self.rows);

        let rows = Arc::make_mut(&mut self.rows);
        let before = rows.len();
        rows.extend(
            page.hits
                .into_iter()
                .filter(|r| self.seen_tracks.insert(stream::url(&r.path).to_owned())),
        );
        if follow {
            self.playing = self.rows.clone();
            if !self.shuffle_order.is_empty() {
                self.shuffle_order.extend(before..self.rows.len());
                self.shuffle_order[before..].shuffle(&mut rand::rng());
            }
        }
        self.empty_pages = if self.rows.len() == before {
            self.empty_pages.saturating_add(1)
        } else {
            0
        };
        self.next = page
            .next
            .filter(|token| self.seen_tokens.insert(token.clone()));
        if self.empty_pages >= 3 {
            self.paused = true;
        }
        if self.rows.is_empty() && self.external.is_empty() && self.next.is_none() {
            self.message = "No matches. Try Artist - Title.".into();
        }
    }
    fn poll(&mut self, ctx: &egui::Context) {
        if let Some((_, rx)) = &self.portrait_request {
            match rx.try_recv() {
                Ok(result) => {
                    self.portrait = result.ok().flatten();
                    self.portrait_request = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.portrait_request = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some((_, rx)) = &self.pending {
            let result = match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return,
                Ok(result) => result,
                Err(_) => Err("Search interrupted.".into()),
            };
            self.pending = None;
            match result {
                Ok(page) => {
                    if let Some(id) = &page.artist_id
                        && self.artist_id.as_ref() != Some(id)
                    {
                        let id = id.clone();
                        let name = self.submitted.clone();
                        let (tx, rx) = mpsc::channel();
                        let owner = Arc::new(());
                        let current = Arc::downgrade(&owner);
                        self.portrait_request = Some((owner, rx));
                        self.portrait = None;
                        let wake = ctx.clone();
                        std::thread::spawn(move || {
                            let result = artist_photo(&name, &id, &current);
                            if tx.send(result).is_ok() {
                                wake.request_repaint();
                            }
                        });
                    }
                    self.append_page(page);
                }
                Err(e) => {
                    self.paused = true;
                    self.message = e;
                }
            }
        }
        if self.open
            && !self.paused
            && self.next.is_some()
            && matches!(
                self.section,
                Section::Songs | Section::Albums | Section::Artist { .. }
            )
        {
            self.load(ctx, self.section.clone(), true);
        }
    }
}
fn artist_photo(name: &str, id: &str, current: &Weak<()>) -> Result<Option<PathBuf>> {
    let data = fetch(
        "search",
        serde_json::json!({"query":name,"params":"EgWKAQIgAWoKEAkQBRAKEAMQBA%3D%3D"}),
        None,
        current,
    )?;
    let shelves=data.pointer("/contents/tabbedSearchResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents").and_then(Value::as_array);
    Ok(shelves
        .into_iter()
        .flatten()
        .filter_map(|s| s["musicShelfRenderer"]["contents"].as_array())
        .flatten()
        .map(|r| &r["musicResponsiveListItemRenderer"])
        .find(|r| r["navigationEndpoint"]["browseEndpoint"]["browseId"] == id)
        .and_then(thumbnail))
}

enum ArtistAction {
    Open,
    Play,
}
fn artist_card(
    ui: &mut egui::Ui,
    name: &str,
    photo: Option<egui::TextureId>,
    focused: bool,
) -> Option<ArtistAction> {
    let width = ui.available_width().clamp(150., 452.);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 88.), egui::Sense::hover());
    let v = ui.visuals();
    let accent = v.selection.stroke.color;
    let ink = v.text_color();
    let muted = v.weak_text_color();
    let p = ui.painter();
    p.rect_filled(rect, 7., v.panel_fill.lerp_to_gamma(ink, 0.085));
    let center = rect.left_center() + egui::vec2(44., 0.);
    if let Some(tex) = photo {
        egui::Image::new((tex, egui::Vec2::splat(62.)))
            .corner_radius(31.)
            .paint_at(
                ui,
                egui::Rect::from_center_size(center, egui::Vec2::splat(62.)),
            );
    } else {
        p.circle_filled(center, 31., accent.gamma_multiply(0.28));
        p.text(
            center,
            egui::Align2::CENTER_CENTER,
            name.chars().next().unwrap_or('♪'),
            egui::FontId::proportional(26.),
            ink,
        );
    }
    let c = rect.right_center() - egui::vec2(36., 0.);
    let button = ui
        .interact(
            egui::Rect::from_center_size(c, egui::Vec2::splat(46.)),
            ui.id().with("artist-play"),
            egui::Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("Play artist");
    button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Play artist"));
    p.circle_filled(c, if button.hovered() { 22. } else { 20. }, accent);
    let contrast = if accent.intensity() > 0.57 {
        egui::Color32::BLACK
    } else {
        egui::Color32::WHITE
    };
    p.add(egui::Shape::convex_polygon(
        vec![
            c + egui::vec2(-4., -7.),
            c + egui::vec2(8., 0.),
            c + egui::vec2(-4., 7.),
        ],
        contrast,
        egui::Stroke::NONE,
    ));
    let text = egui::Rect::from_min_max(center + egui::vec2(45., -22.), c + egui::vec2(-29., 23.));
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(text)
            .layout(egui::Layout::top_down(egui::Align::Min)),
        |ui| {
            ui.spacing_mut().item_spacing.y = 2.;
            ui.add(egui::Label::new(egui::RichText::new(name).size(19.).strong()).truncate())
                .on_hover_text(name);
            ui.label(
                egui::RichText::new(if focused { "Artist · Songs" } else { "Artist" })
                    .color(muted)
                    .size(13.),
            );
        },
    );
    if button.clicked() {
        return Some(ArtistAction::Play);
    }
    if focused {
        return None;
    }
    let body = ui
        .interact(
            egui::Rect::from_min_max(rect.min, egui::pos2(button.rect.left(), rect.bottom())),
            ui.id().with("open-artist"),
            egui::Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("Show songs by this artist");
    body.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Open artist"));
    body.clicked().then_some(ArtistAction::Open)
}

impl Player {
    pub(crate) fn youtube_fallback(&self, id: TrackId) -> Option<&Path> {
        let (list, index) = self.library.locate(id)?;
        let playlist = self.library.playlists.get(list)?;
        let remote = playlist
            .service
            .as_ref()?
            .youtube_fallbacks
            .get(playlist.tracks.get(index)?)?;
        direct(stream::url(remote)).map(|_| remote.as_path())
    }
    pub(crate) fn discovery_favorite_path(&self, id: TrackId) -> Option<PathBuf> {
        let services = &self.dialogs.services;
        if services.embedded.row == Some(id)
            && let Some(path) = &services.embedded.detached_path
        {
            return Some(path.clone());
        }
        services
            .youtube
            .discover
            .playing
            .iter()
            .find(|r| r.id == id)
            .map(Hit::playlist_path)
    }
    pub(crate) fn video_path(&self, id: TrackId) -> Option<&Path> {
        let host = &self.dialogs.services.embedded;
        if host.row == Some(id)
            && let Some(path) = host
                .detached_path
                .as_deref()
                .or_else(|| self.youtube_fallback(id))
        {
            return Some(path);
        }
        self.library
            .track_path(id)
            .or_else(|| self.play_queue.search_path(id))
            .or_else(|| {
                self.dialogs
                    .services
                    .youtube
                    .discover
                    .playing
                    .iter()
                    .find(|r| r.id == id)
                    .map(|r| r.path.as_path())
            })
    }
    pub(crate) fn plan_discovery(&mut self, id: TrackId) {
        let d = &mut self.dialogs.services.youtube.discover;
        d.shuffle_order.clear();
        if self.library.shuffle
            && let Some(index) = d.playing.iter().position(|r| r.id == id)
        {
            d.shuffle_order.extend(0..d.playing.len());
            d.shuffle_order.swap(0, index);
            d.shuffle_order[1..].shuffle(&mut rand::rng());
        }
    }
    pub(crate) fn discovery_neighbor(&self, id: TrackId, delta: isize) -> Option<TrackId> {
        let d = &self.dialogs.services.youtube.discover;
        let pos = d.position(id)?;
        Some(d.playing[d.row_index(pos.checked_add_signed(delta)?)?].id)
    }
    pub(crate) fn search_open(&self) -> bool {
        self.dialogs.services.youtube.discover.open
    }
    pub(crate) fn close_discovery(&mut self) {
        self.home_open = false;
        let d = &mut self.dialogs.services.youtube.discover;
        d.open = false;
        d.pending = None;
    }
    pub(crate) fn online_box(&mut self, ui: &mut egui::Ui, focus: bool) -> egui::Rect {
        let d = &mut self.dialogs.services.youtube.discover;
        let (rect, changed, submit) = Self::search_strip(ui, &mut d.query, true, focus);
        if changed && d.query.is_empty() {
            d.open = false;
            d.pending = None;
        }
        if submit && !d.query.trim().is_empty() {
            self.lyrics_expanded = false;
            self.dialogs.services.web_open = false;
            let scoped = d.query.trim().split_once(':').and_then(|(prefix, text)| {
                let source = match prefix.to_ascii_lowercase().as_str() {
                    "sc" | "soundcloud" => (true, false),
                    "yt" | "ytm" => (false, false),
                    "sp" | "spotify" if cfg!(windows) => (false, true),
                    _ => return None,
                };
                (!text.trim().is_empty()).then(|| (source, text.trim().to_owned()))
            });
            let previous = (d.soundcloud, d.spotify);
            if let Some((source, q)) = scoped {
                (d.soundcloud, d.spotify) = source;
                d.query = q;
            } else if !d.open || (!d.spotify && d.query.trim() != d.submitted) {
                d.spotify = cfg!(windows) && self.library.default_spotify_search;
                d.soundcloud = !d.spotify && self.library.default_soundcloud_search;
            }
            d.sp_artists = false;
            if previous == (d.soundcloud, d.spotify)
                && d.query.trim() == d.submitted
                && !d.rows.is_empty()
                && matches!(d.section, Section::Songs)
            {
                d.open = true;
            } else {
                d.submit(ui.ctx());
            }
        }
        rect
    }
    pub(crate) fn discovery_panel(&mut self, root: &mut egui::Ui, ctx: &egui::Context) {
        let d = &mut self.dialogs.services.youtube.discover;
        if !d.open {
            return;
        }
        d.poll(ctx);
        let mut play = None;
        let mut play_album = false;
        let mut add = None;
        let mut enqueue = None;
        let accounts = &mut self.dialogs.services.accounts;
        let mut remote_add = None;
        #[cfg(windows)]
        let mut save_web = None;
        let mut artist = None;
        let mut open = true;
        let focused = matches!(d.section, Section::Artist { .. });
        egui::CentralPanel::default()
            .frame(egui::Frame::central_panel(&ctx.global_style()).inner_margin(16))
            .show_inside(root, |ui| {crate::ui::navigation::transition(ui,("discover",&d.query,std::mem::discriminant(&d.section)));
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .button("‹ Back")
                        .on_hover_text(if focused{"Return to search results"}else{"Return to library · Esc"})
                        .clicked()
                    {
                        open = false;
                    }
                    for (sc,sp,label) in [(false,false,"YouTube Music"),(true,false,"SoundCloud"),(false,true,"Spotify")]{
                        if sp && !cfg!(windows){continue;}
                        let active=(d.soundcloud,d.spotify)==(sc,sp);
                        if ui.selectable_label(active,label).clicked() && !active{
                            d.soundcloud=sc;d.spotify=sp;d.sp_artists=false;d.artist_id=None;
                            d.portrait_request=None;d.portrait=None;
                            d.load(ctx,Section::Songs,false);
                        }
                    }
                    if d.spotify && focused {
                        ui.separator();
                        for (albums,label) in [(false,"Songs"),(true,"Albums")] {
                            if ui.selectable_label(d.sp_albums==albums,label).clicked() && d.sp_albums!=albums {
                                d.sp_albums=albums;
                                d.load(ctx,d.section.clone(),false);
                            }
                        }
                    } else if !d.soundcloud && !focused {
                        ui.separator();
                        if ui.selectable_label(matches!(d.section,Section::Songs),"Songs").clicked(){
                            d.sp_artists=false;d.load(ctx,Section::Songs,false);
                        }
                        if d.spotify && ui.selectable_label(d.sp_artists,"Artists").clicked(){
                            d.sp_artists=true;d.load(ctx,Section::Albums,false);
                        }
                        if ui.selectable_label(!d.sp_artists&&!matches!(d.section,Section::Songs),"Albums").clicked(){
                            d.sp_artists=false;d.load(ctx,Section::Albums,false);
                        }
                    }
                    if !d.rows.is_empty() || !d.external.is_empty() {
                        ui.weak((d.rows.len() + d.external.len()).to_string());
                    }
                    if !d.rows.is_empty()
                        && d.pending.is_some()
                        && matches!(d.section, Section::Songs | Section::Albums | Section::Artist{..})
                    {
                        ui.spinner();
                        if ui.small_button("Pause loading").clicked() {
                            d.pending = None;
                            d.paused = true;
                        }
                    } else if d.next.is_some()
                        && d.pending.is_none()
                        && ui
                            .button(if d.paused { "Resume loading" } else { "More" })
                            .clicked()
                    {
                        d.message.clear();
                        d.load(ctx, d.section.clone(), true);
                    }
                });
                ui.add_space(6.);
                ui.horizontal(|ui| {
                    if let Some(profile) = &d.sc_profile {
                        let photo = profile.avatar.as_deref().and_then(|path| {
                            d.covers
                                .get_or_insert_with(|| {
                                    crate::thumbnails::Cache::with_workers(ctx, 384, 48, 4)
                                })
                                .get(ctx, path)
                        });
                        match artist_card(ui,&profile.name,photo,focused){
                            Some(ArtistAction::Play) if !d.rows.is_empty()=>play=Some(0),
                            Some(ArtistAction::Open)=>artist=Some((profile.slug.clone(),profile.name.clone())),
                            _=>{}
                        }
                    } else if !matches!(d.section, Section::Record { .. })
                        && let Some((id,name))=match &d.section{
                            Section::Artist{key,name}=>Some((key.clone(),name.clone())),
                            _=>d.artist_id.clone().map(|id|(id,d.submitted.clone())),
                        }
                    {
                        let photo = d.portrait.as_deref().and_then(|path| {
                            d.covers
                                .get_or_insert_with(|| {
                                    crate::thumbnails::Cache::with_workers(ctx, 384, 48, 4)
                                })
                                .get(ctx, path)
                        });
                        match artist_card(ui,&name,photo,focused){
                            Some(ArtistAction::Open)=>artist=Some((id,name)),
                            Some(ArtistAction::Play) if focused && d.spotify && d.sp_albums=>{
                                d.sp_albums=false;
                                d.load(ctx,d.section.clone(),false);
                                d.sp_play=true;
                            }
                            Some(ArtistAction::Play) if focused && !d.rows.is_empty()=>play=Some(0),
                            Some(ArtistAction::Play) if d.spotify=>{artist=Some((id,name));play_album=true;},
                            Some(ArtistAction::Play) if !d.soundcloud=>d.request_play(ctx,move|current|artist_songs(&id,current)),
                            _=>{}
                        }
                    } else {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(match &d.section {
                                    Section::Record { title, .. } => title,
                                    _ => &d.submitted,
                                })
                                .size(26.)
                                .strong(),
                            )
                            .truncate(),
                        );
                    }
                    if d.play_request.is_some() {
                        ui.spinner();
                    }
                });
                ui.add_space(10.);
                if !d.external.is_empty() {
                    egui::ScrollArea::vertical()
                        .id_salt("soundcloud-links")
                        .max_height(72.)
                        .show(ui, |ui| {
                            for row in &d.external {
                                ui.horizontal(|ui| {
                                    ui.weak("SoundCloud only");
                                    ui.add(
                                        egui::Hyperlink::from_label_and_url(&row.title, &row.url)
                                            .open_in_new_tab(true),
                                    )
                                    .on_hover_text("Embedding is restricted. Open on SoundCloud.");
                                });
                            }
                        });
                }
                #[cfg(windows)]
                if d.sp_job.is_some() && d.rows.is_empty(){ui.spinner();ui.weak("Searching Spotify…");return;}
                if d.pending.is_some() && d.rows.is_empty() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(if d.soundcloud {
                            "Searching SoundCloud…"
                        } else {
                            "Searching YouTube Music…"
                        });
                    });
                    if d.rows.is_empty() {
                        return;
                    }
                }
                if !d.message.is_empty() {
                    ui.label(&d.message);
                }
                if d.rows.is_empty() {
                    return;
                }
                let covers = d
                    .covers
                    .get_or_insert_with(|| crate::thumbnails::Cache::with_workers(ctx, 384, 48, 4));
                let albums = d.sp_albums || matches!(d.section, Section::Albums);
                let grid = if albums {
                    &mut d.album_list
                } else {
                    &mut d.song_grid
                };
                let mut show_grid = if albums { !*grid } else { *grid };
                ui.horizontal_wrapped(|ui| {
                    ui.selectable_value(&mut show_grid, false, "List");
                    ui.selectable_value(&mut show_grid, true, "Grid");
                    if show_grid {
                        ui.separator();
                        for (i, label) in [(1, "Small"), (0, "Medium"), (2, "Large")] {
                            ui.selectable_value(&mut d.size, i, label);
                        }
                    }
                });
                *grid = if albums { !show_grid } else { show_grid };
                ui.separator();
                let width = (ui.available_width() - 12.).max(1.);
                let (cols, edge) = if show_grid {
                    grid_layout(width, d.size)
                } else {
                    (1, 32.)
                };
                let line = ui.text_style_height(&egui::TextStyle::Body).max(15.);
                let height = if show_grid {
                    edge + line * 2. + 15.
                } else {
                    (line * 2. + 6.).max(38.)
                };
                egui::ScrollArea::vertical()
                    .id_salt((
                        &d.submitted,
                        d.rows.first().map(|r| r.id),
                        show_grid,
                        d.size,
                        cols,
                    ))
                    .auto_shrink([false, false])
                    .show_rows(ui, height, d.rows.len().div_ceil(cols), |ui, range| {
                        for row_index in range {
                            // Reserve the entire row once. Child widgets cannot move the next tile.
                            let (strip, _) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), height),
                                egui::Sense::hover(),
                            );
                            for idx in row_index * cols..((row_index + 1) * cols).min(d.rows.len())
                            {
                                let r = &d.rows[idx];
                                let row = if show_grid {
                                    egui::Rect::from_min_size(
                                        strip.min
                                            + egui::vec2(
                                                (idx % cols) as f32 * (edge + GRID_GAP),
                                                0.,
                                            ),
                                        egui::vec2(edge, height),
                                    )
                                } else {
                                    strip
                                };
                                let mut card = ui.new_child(
                                    egui::UiBuilder::new()
                                        .id_salt(("result", r.id))
                                        .max_rect(row)
                                        .layout(egui::Layout::top_down(egui::Align::Min)),
                                );
                                card.set_clip_rect(row.intersect(ui.clip_rect()));
                                let ui = &mut card;
                                if !ui.is_rect_visible(row) {
                                    continue;
                                }
                                let source = stream::url(&r.path);
                                let selected = self.dialogs.services.embedded.row == Some(r.id);
                                let cover = if show_grid {
                                    egui::Rect::from_min_size(row.min, egui::Vec2::splat(edge))
                                } else {
                                    egui::Rect::from_center_size(
                                        row.left_center() + egui::vec2(20., 0.),
                                        egui::Vec2::splat(edge),
                                    )
                                };
                                if !show_grid && (selected || ui.rect_contains_pointer(row)) {
                                    ui.painter().rect_filled(
                                        row,
                                        5,
                                        if selected {
                                            ui.visuals().selection.bg_fill
                                        } else {
                                            ui.visuals().widgets.hovered.weak_bg_fill
                                        },
                                    );
                                }
                                ui.painter().rect_filled(cover, 6, ui.visuals().window_fill);
                                if let Some(tex) =
                                    r.cover.as_ref().and_then(|path| covers.get(ctx, path))
                                {
                                    egui::Image::new((tex, cover.size()))
                                        .corner_radius(6)
                                        .paint_at(ui, cover);
                                } else {
                                    ui.painter().text(
                                        cover.center(),
                                        egui::Align2::CENTER_CENTER,
                                        "♪",
                                        egui::FontId::proportional(17.),
                                        ui.visuals().weak_text_color(),
                                    );
                                }
                                let art = ui
                                    .interact(
                                        cover,
                                        ui.id().with(("art", r.id)),
                                        egui::Sense::click(),
                                    )
                                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                                if show_grid && albums {
                                    let hover = crate::ui::navigation::hover(ui, &art);
                                    ui.painter().rect_filled(
                                        cover,
                                        6,
                                        egui::Color32::from_black_alpha((36. * hover) as u8),
                                    );
                                    let badge = crate::ui::grid::play_badge(
                                        ui.painter(),
                                        cover,
                                        hover,
                                        ui.visuals().selection.stroke.color,
                                    );
                                    play_album |= art.clicked()
                                        && art
                                            .interact_pointer_pos()
                                            .is_some_and(|p| badge.contains(p));
                                } else if art.hovered() {
                                    ui.painter().rect_filled(
                                        cover,
                                        6,
                                        egui::Color32::from_black_alpha(112),
                                    );
                                    ui.painter().text(
                                        cover.center(),
                                        egui::Align2::CENTER_CENTER,
                                        if albums { "›" } else { "▶" },
                                        egui::FontId::proportional(18.),
                                        egui::Color32::WHITE,
                                    );
                                }
                                if art.clicked() {
                                    play = Some(idx);
                                }
                                let mut destinations = |ui: &mut egui::Ui| {
                                    ui.set_min_width(170.);
                                    if ui.button("Add to Play Queue").clicked() {
                                        enqueue = Some(idx);
                                        ui.close();
                                    }
                                    ui.separator();
                                    ui.strong("Add to playlist");
                                    egui::ScrollArea::vertical().max_height(250.).show(ui, |ui| {
                                        let mut count = 0;
                                        if direct(source).is_some() {
                                            count += remote_destinations(super::Service::YouTube,idx,ui,&accounts[super::Service::YouTube as usize],&mut remote_add);
                                        } else if crate::services::native::spotify_track(&r.path).is_some() {
                                            let sp = &accounts[super::Service::Spotify as usize];
                                            count += remote_destinations(super::Service::Spotify,idx,ui,sp,&mut remote_add);
                                            if sp.token.is_empty() || sp.lists.lists.is_empty() {
                                                #[cfg(windows)]
                                                if ui.button("Save in Spotify…").on_hover_text("Choose the playlist in Spotify Web Player").clicked() {
                                                    save_web=crate::services::native::spotify_track(&r.path);
                                                    ui.close();
                                                }
                                                ui.separator();
                                                ui.strong("Local playlists");
                                            }
                                        }
                                        for (i,p) in self.library.playlists.iter().enumerate() {
                                            if p.smart_query.is_some() || p.album_list || p.service.is_some()
                                                || p.watch_folder.is_some() || Some(i) == self.library.jellyfin
                                                || Some(i) == self.library.favorites {
                                                continue;
                                            }
                                            count += 1;
                                            let saved = p.tracks.iter().any(|t| stream::url(t) == source);
                                            let label = if saved { format!("Already in {}",p.name) }
                                                else { format!("Add to {}",p.name) };
                                            if ui.add_enabled(!saved, egui::Button::new(label)).clicked() {
                                                add = Some((idx,i));
                                                ui.close();
                                            }
                                        }
                                        if count == 0 { ui.label("Create a regular playlist first."); }
                                    });
                                };
                                if !albums { art.context_menu(&mut destinations); }
                                let mut right = row.right();
                                if !albums {
                                    let add_width = if show_grid { 26. } else { 56. };
                                    right -= add_width;
                                    let menu = egui::Rect::from_min_size(
                                        egui::pos2(
                                            right,
                                            if show_grid {
                                                cover.bottom() + 4.
                                            } else {
                                                row.center().y - 14.
                                            },
                                        ),
                                        egui::vec2(add_width, 28.),
                                    );
                                    ui.scope_builder(
                                        egui::UiBuilder::new()
                                            .id_salt(("add", r.id))
                                            .max_rect(menu)
                                            .layout(egui::Layout::left_to_right(
                                                egui::Align::Center,
                                            )),
                                        |ui| {
                                            ui.menu_button(if show_grid { "+" } else { "+ Add" }, &mut destinations).response.on_hover_text("Add to queue or playlist");
                                        },
                                    );
                                    if !show_grid && row.width() > 285. {
                                        right -= 48.;
                                        ui.painter().text(
                                            egui::pos2(right + 39., row.center().y),
                                            egui::Align2::RIGHT_CENTER,
                                            r.song.duration.map(crate::time).unwrap_or_default(),
                                            egui::FontId::proportional(12.),
                                            ui.visuals().weak_text_color(),
                                        );
                                    }
                                }
                                let wide = !show_grid && row.width() > 480. && !albums;
                                if wide {
                                    let w = row.width() * 0.32;
                                    right -= w;
                                    let region = egui::Rect::from_min_size(
                                        egui::pos2(right, row.top()),
                                        egui::vec2(w - 6., height),
                                    );
                                    ui.scope_builder(
                                        egui::UiBuilder::new().max_rect(region).layout(
                                            egui::Layout::left_to_right(egui::Align::Center),
                                        ),
                                        |ui| {
                                            ui.add(
                                                egui::Label::new(
                                                    egui::RichText::new(&r.song.album).weak(),
                                                )
                                                .truncate(),
                                            )
                                            .on_hover_text(&r.song.album);
                                        },
                                    );
                                }
                                let x = if show_grid {
                                    row.left()
                                } else {
                                    cover.right() + 8.
                                };
                                let y = if show_grid {
                                    cover.bottom() + 5.
                                } else {
                                    row.center().y - line - 1.
                                };
                                let region = egui::Rect::from_min_size(
                                    egui::pos2(x, y),
                                    egui::vec2((right - x - 3.).max(1.), line * 2. + 5.),
                                );
                                ui.scope_builder(
                                    egui::UiBuilder::new()
                                        .id_salt(("text", r.id))
                                        .max_rect(region)
                                        .layout(egui::Layout::top_down(egui::Align::Min)),
                                    |ui| {
                                        ui.spacing_mut().item_spacing.y = 1.;
                                        let title_response = ui
                                            .add(
                                                egui::Label::new(
                                                    egui::RichText::new(&r.song.title).strong(),
                                                )
                                                .truncate()
                                                .sense(egui::Sense::click()),
                                            )
                                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                                            .on_hover_text(&r.song.title);
                                        if !albums { title_response.context_menu(&mut destinations); }
                                        if title_response.clicked() {
                                            play = Some(idx);
                                        }
                                        let detail = if albums && show_grid {
                                            let year = r
                                                .song
                                                .album
                                                .split('•')
                                                .next_back()
                                                .map(str::trim)
                                                .filter(|s| {
                                                    s.len() == 4
                                                        && s.bytes().all(|b| b.is_ascii_digit())
                                                });
                                            year.map_or_else(
                                                || r.song.artist.clone(),
                                                |year| format!("{year} · {}", r.song.artist),
                                            )
                                        } else if albums {
                                            r.song.album.clone()
                                        } else if show_grid || wide || r.song.album.is_empty() {
                                            r.song.artist.clone()
                                        } else {
                                            format!("{} · {}", r.song.artist, r.song.album)
                                        };
                                        if ui
                                            .add(
                                                egui::Label::new(
                                                    egui::RichText::new(&detail).small().weak(),
                                                )
                                                .truncate()
                                                .sense(egui::Sense::click()),
                                            )
                                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                                            .on_hover_text(&detail)
                                            .clicked()
                                        {
                                            if albums {
                                                play = Some(idx);
                                            } else {
                                                if let Some(key)=r.artist_key.clone(){
                                                    let name=r.song.artist.split(';').next().unwrap_or_default().trim().to_owned();
                                                    artist=Some((key,name));
                                                }else{d.message="No artist profile available for this track.".into();}
                                            }
                                        }
                                    },
                                );
                            }
                        }
                    });
            });
        #[cfg(windows)]
        if let Some(id) = save_web {
            self.dialogs.services.spotify_player.browse_for_save(&id);
            return;
        }
        if let Some((key, name)) = artist {
            d.open_artist(ctx, key, name);
            d.sp_play = d.spotify && play_album;
            return;
        }
        if !open && let Some((profile, previous)) = d.sp_record_parent.take() {
            d.sp_albums = true;
            d.before_artist = previous;
            d.load(ctx, profile, false);
            return;
        }
        if !open && let Some(previous) = d.before_artist.take() {
            d.load(ctx, previous, false);
            return;
        }
        if !open && matches!(d.section, Section::Record { .. }) {
            d.load(ctx, Section::Albums, false);
            return;
        }
        if !open {
            d.open = false;
            d.pending = None;
        }
        if let Some(idx) = play {
            let Some(r) = d.rows.get(idx) else { return };
            if let Some(key) = stream::url(&r.path).strip_prefix(&format!("{PREFIX}album/")) {
                if d.spotify && d.sp_artists && !d.sp_albums {
                    d.open_artist(ctx, key.into(), r.song.title.clone());
                    d.sp_play = play_album;
                    return;
                }
                let section = Section::Record {
                    key: key.into(),
                    title: r.song.title.clone(),
                    artist: r.song.artist.clone(),
                    cover: r.cover.clone(),
                };
                if d.spotify {
                    let parent = d
                        .sp_albums
                        .then(|| (d.section.clone(), d.before_artist.clone()));
                    d.load(ctx, section, false);
                    d.sp_record_parent = parent;
                    d.sp_play = play_album;
                } else if play_album {
                    d.request_play(ctx, move |current| {
                        page("", &section, None, current).map(|p| p.hits)
                    });
                } else {
                    d.load(ctx, section, false);
                }
                return;
            }
            d.playing = d.rows.clone();
            d.shuffle_order.clear();

            let id = d.playing[idx].id;
            self.start(id, ctx);
        } else if let Some((idx, service, list)) = remote_add {
            let r = &d.rows[idx];
            let key = match service {
                super::Service::Spotify => crate::services::native::spotify_track(&r.path),
                super::Service::YouTube => direct(stream::url(&r.path)),
                _ => None,
            };
            let Some(video) = key else { return };
            let path = r.playlist_path();
            let account = &mut accounts[service as usize];
            let client = account.api(service);
            account.run(ctx, move || {
                let result = client
                    .edit(&list, crate::services::Edit::Add(video), &[])
                    .map(|_| (list, path));
                Ok(crate::services::Reply::VideoAdded(result))
            });
        } else if let Some(idx) = enqueue {
            let r = &d.rows[idx];
            self.play_queue
                .push_search(r.playlist_path(), r.song.title.clone());
            self.save_queue();
            self.show_notice("Added to Play Queue");
        } else if let Some((idx, list)) = add {
            let r = &d.rows[idx];
            let path = r.playlist_path();
            d.message = format!("Added to {}", self.library.playlists[list].name);
            self.append_to_playlist(list, vec![path], ctx);
        }
    }
    pub(super) fn youtube_queue(&mut self, ui: &mut egui::Ui, id: TrackId) -> Option<TrackId> {
        #[cfg(windows)]
        let id = self.spotify_queue_row().unwrap_or(id);
        let id = self.queue_origin(id).unwrap_or(id);
        if !self.play_queue.is_empty() {
            if self.discovery_neighbor(id, 1).is_none() {
                self.queue_panel(ui);
                return None;
            }
            let height =
                (ui.available_height() * 0.45).min((self.play_queue.len() + 1) as f32 * 55.);
            ui.scope_builder(
                egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(
                    ui.cursor().min,
                    egui::vec2(ui.available_width(), height),
                )),
                |ui| self.queue_panel(ui),
            );
        }
        let library_order = self.order_id() == Some(id);
        let d = &mut self.dialogs.services.youtube.discover;
        let start = if library_order {
            self.cursor + 1
        } else {
            d.position(id)? + 1
        };
        let count = if library_order {
            self.order.len() - start
        } else {
            d.playing.len() - start
        };
        if count == 0 {
            ui.weak("End of queue");
            return None;
        }
        ui.weak(format!("Up next  ·  {count}"));
        let mut selected = None;
        let height = (ui.text_style_height(&egui::TextStyle::Body) * 2. + 8.).max(40.);
        egui::ScrollArea::vertical()
            .id_salt(("video-queue", id))
            .show_rows(ui, height, count, |ui, range| {
                for n in range {
                    let (target, path, title, artist, duration) = if library_order {
                        let target = self.order[start + n];
                        let Some((list, i)) = self.library.locate(target) else {
                            continue;
                        };
                        let path = &self.library.playlists[list].tracks[i];
                        let meta = self.views.get(&list).and_then(|v| v.tracks.get(i));
                        let song = stream::media(path);
                        let (title, artist, duration) = if let Some(song) = song {
                            (song.title, song.artist, song.duration)
                        } else if let Some(m) = meta {
                            (m.title.clone(), m.artist.clone(), m.duration)
                        } else {
                            (crate::library::file_title(path), String::new(), None)
                        };
                        (target, Some(path.as_path()), title, artist, duration)
                    } else {
                        let Some(idx) = d.row_index(start + n) else {
                            continue;
                        };
                        let r = &d.playing[idx];
                        (
                            r.id,
                            r.cover.as_deref(),
                            r.song.title.clone(),
                            r.song.artist.clone(),
                            r.song.duration,
                        )
                    };
                    let (rect, resp) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), height),
                        egui::Sense::click(),
                    );
                    resp.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &title)
                    });
                    if resp.hovered() {
                        ui.painter()
                            .rect_filled(rect, 5., ui.visuals().widgets.hovered.bg_fill);
                    }
                    if resp
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(&title)
                        .clicked()
                    {
                        selected = Some(target);
                    }
                    let mut text = rect.shrink(4.);
                    if self.library.queue_artwork {
                        let art = egui::Rect::from_center_size(
                            text.left_center() + egui::vec2(16., 0.),
                            egui::Vec2::splat(32.),
                        );
                        ui.painter()
                            .rect_filled(art, 4., ui.visuals().faint_bg_color);
                        if let Some(path) = path
                            && let Some(tex) = d
                                .covers
                                .get_or_insert_with(|| {
                                    crate::thumbnails::Cache::with_workers(ui.ctx(), 384, 48, 4)
                                })
                                .get(ui.ctx(), path)
                        {
                            egui::Image::new((tex, art.size()))
                                .corner_radius(4.)
                                .paint_at(ui, art);
                        }
                        text.min.x += 40.;
                    }
                    let muted = ui.visuals().weak_text_color();
                    if let Some(time) = duration {
                        crate::playlist_text(ui, text, &crate::time(time), egui::Align::Max, muted);
                        text.max.x -= 48.;
                    }
                    let mut top = text;
                    top.max.y = text.center().y;
                    text.min.y = top.max.y;
                    crate::playlist_text(
                        ui,
                        top,
                        &title,
                        egui::Align::Min,
                        ui.visuals().text_color(),
                    );
                    crate::playlist_text(ui, text, &artist, egui::Align::Min, muted);
                }
            });
        selected
    }
    pub(crate) fn video_art(&self, id: TrackId) -> Option<String> {
        #[cfg(windows)]
        if self.dialogs.services.embedded.row == Some(id)
            && self.dialogs.services.embedded.spotify
            && let Some(s) = self.dialogs.services.spotify_player.now()
            && let Some(key) = s.image.strip_prefix("https://i.scdn.co/image/")
            && key.len() == 40
            && key.bytes().all(|c| c.is_ascii_hexdigit())
        {
            return Some(sized_url(&s.image, 640));
        }
        let path = self.video_path(id)?;
        if let Some((_, key)) = stream::url(path).split_once("?art=")
            && key.len() == 40
            && key.bytes().all(|c| c.is_ascii_hexdigit())
        {
            return Some(sized_url(&format!("https://i.scdn.co/image/{key}"), 640));
        }
        if let Some(url) = crate::services::saved_art(path).filter(|s| artwork_url(s)) {
            return Some(sized_url(url, 384));
        }
        if let Some(url) = self
            .dialogs
            .services
            .youtube
            .discover
            .playing
            .iter()
            .find(|r| r.id == id)
            .and_then(|r| r.cover.as_deref())
            .and_then(|p| stream::url(p).strip_prefix(&format!("{PREFIX}image/")))
        {
            return Some(sized_url(url, 384));
        }
        self.dialogs
            .services
            .embedded
            .video_id()
            .map(|v| format!("https://i.ytimg.com/vi/{v}/hqdefault.jpg"))
    }
    pub(crate) fn video_large_art(&mut self, ctx: &egui::Context) -> Option<egui::TextureId> {
        let url = self.video_art(self.dialogs.services.embedded.row?)?;
        let large = large_url(&url);
        self.dialogs
            .services
            .youtube
            .discover
            .large_art
            .get_or_insert_with(|| crate::thumbnails::Cache::with_workers(ctx, 768, 4, 1))
            .get(ctx, Path::new(&format!("{PREFIX}image/{large}")))
            .or_else(|| self.video_thumb(ctx))
    }
    pub(crate) fn video_accent(&self) -> Option<[u8; 3]> {
        let url = self.video_art(self.dialogs.services.embedded.row?)?;
        self.dialogs
            .services
            .youtube
            .discover
            .covers
            .as_ref()?
            .accent(Path::new(&format!("{PREFIX}image/{url}")))
    }
    pub(crate) fn video_thumb(&mut self, ctx: &egui::Context) -> Option<egui::TextureId> {
        let url = self.video_art(self.dialogs.services.embedded.row?)?;
        self.dialogs
            .services
            .youtube
            .discover
            .covers
            .get_or_insert_with(|| crate::thumbnails::Cache::with_workers(ctx, 384, 48, 4))
            .get(ctx, Path::new(&format!("{PREFIX}image/{url}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_cues_respect_intro_gaps_and_milliseconds() {
        let rows = serde_json::json!([
            {"lyricLine":"","cueRange":{"startTimeMilliseconds":"0","endTimeMilliseconds":"81028"}},
            {"lyricLine":"First","cueRange":{"startTimeMilliseconds":"81028","endTimeMilliseconds":"83150"}},
            {"lyricLine":"Second","cueRange":{"startTimeMilliseconds":90220,"endTimeMilliseconds":92990}}
        ]);
        let parsed = crate::library::timed_lyrics(&parse_cues(rows.as_array().unwrap()).unwrap());
        assert_eq!(parsed.len(), 5);
        assert_eq!(parsed[1], (Duration::from_millis(81028), "First".into()));
        assert!(parsed[2].1.is_empty());
        assert_eq!(parsed[3].0, Duration::from_millis(90220));
        let plain = serde_json::json!([{"lyricLine":"One"},{"lyricLine":"Two"}]);
        assert_eq!(parse_cues(plain.as_array().unwrap()).unwrap(), "One\nTwo\n");
    }
    #[test]
    #[ignore = "Live YouTube Music metadata"]
    fn live_video_cues() {
        let text = video_lyrics("YQHsXMglC9A").unwrap().unwrap();
        assert!(!text.trim().is_empty());
        eprintln!(
            "Received {} rows and {} timestamps",
            text.lines().count(),
            crate::library::timed_lyrics(&text).len()
        );
    }
    #[test]
    fn selects_high_density_thumbnail_without_downgrading() {
        let data = serde_json::json!({"musicThumbnailRenderer":{"thumbnail":{"thumbnails":[
            {"width":224,"url":"https://lh3.googleusercontent.com/a=w224"},
            {"width":512,"url":"https://lh3.googleusercontent.com/a=w512"}]}}});
        assert!(
            thumbnail_from(&data)
                .unwrap()
                .to_str()
                .unwrap()
                .ends_with("w512")
        );
        let original = "https://lh3.googleusercontent.com/a=w1024-h1024";
        assert_eq!(large_url(original), original);
    }
    #[test]
    fn mini_art_can_use_a_larger_google_image() {
        assert_eq!(
            large_url("https://lh3.googleusercontent.com/a=w120-h120-l90-rj"),
            "https://lh3.googleusercontent.com/a=w768-h768-l90-rj"
        );
        assert_eq!(
            large_url("https://i.ytimg.com/vi/abcdefghijk/mqdefault.jpg"),
            "https://i.ytimg.com/vi/abcdefghijk/hqdefault.jpg"
        );
    }
    #[test]
    fn official_video_requires_matching_credits_and_type() {
        let column = |text: &str| serde_json::json!({"musicResponsiveListItemFlexColumnRenderer":{"text":{"runs":[{"text":text}]}}});
        let mut row = serde_json::json!({"playlistItemData":{"videoId":"yKNxeF4KMsY"},"flexColumns":[column("Yellow (Official Video)"),column("Coldplay")]});
        let check = |row: &Value, title, artist| official_match(row, title, artist).is_some();
        for (kind, accepted) in [
            ("MUSIC_VIDEO_TYPE_UGC", false),
            ("MUSIC_VIDEO_TYPE_OMV", true),
        ] {
            row["overlay"]["musicItemThumbnailOverlayRenderer"]["content"]["musicPlayButtonRenderer"]
                ["playNavigationEndpoint"]["watchEndpoint"]["watchEndpointMusicSupportedConfigs"]
                ["watchEndpointMusicConfig"]["musicVideoType"] = kind.into();
            assert_eq!(check(&row, "Yellow", "Coldplay"), accepted);
            assert!(!check(&row, "Yellow", "Cover band"));
            assert!(!check(&row, "Yellow Live", "Coldplay"));
        }
    }
    #[test]
    #[ignore = "Live YouTube Music"]
    fn live_official_video() {
        let owner = Arc::new(());
        let id = official_video("Yellow", "Coldplay", &Arc::downgrade(&owner)).unwrap();
        assert_eq!(id.as_deref(), Some("yKNxeF4KMsY"));
    }
    #[test]
    fn search_favorites_survive_reload_and_toggle_without_a_library_id() {
        let mut t = crate::ui_tests::TestPlayer::with_library(|_| {});
        let ctx = t.harness.ctx.clone();
        let p = t.player();
        let mut rows = vec![];
        let hit = insert(
            &mut rows,
            "video/Abcdefghijk",
            stream::MediaTrack {
                title: "Song".into(),
                artist: "Test".into(),
                ..Default::default()
            },
        )
        .unwrap();
        hit.cover = Some(PathBuf::from(format!(
            "{PREFIX}image/https://i.ytimg.com/vi/Abcdefghijk/mqdefault.jpg"
        )));
        let id = hit.id;
        p.dialogs.services.youtube.discover.playing = Arc::new(rows);
        p.start(id, &ctx);
        t.settle();
        t.click("Add to favorites");
        let p = t.player();
        assert!(p.current_is_favorite());
        let fav = p.library.favorites.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("library.json");
        p.library.save(&file).unwrap();
        let saved = crate::library::Library::load(&file).unwrap();
        assert!(saved.is_favorite(p.video_path(id).unwrap()));
        assert!(!saved.is_favorite(Path::new(&format!("{PREFIX}video/abcdefghijk"))));
        assert!(
            saved.playlists[fav].tracks[0]
                .to_str()
                .unwrap()
                .ends_with("mqdefault.jpg")
        );
        t.click("Remove from favorites");
        let p = t.player();
        assert!(p.library.playlists[fav].tracks.is_empty());
        assert!(!p.current_is_favorite());
        p.toggle_favorite();
        let copy = p.library.track_id((fav, 0)).unwrap();
        p.start(copy, &ctx);
        p.toggle_favorite();
        assert!(!p.current_is_favorite());
        assert!(p.video_path(copy).is_some());
        p.toggle_favorite();
        assert!(p.current_is_favorite());
        assert_eq!(p.library.playlists[fav].tracks.len(), 1);
    }
    #[test]
    fn video_shuffle_keeps_history_and_all_results() {
        let mut t = crate::ui_tests::TestPlayer::with_library(|_| {});
        let ctx = t.harness.ctx.clone();
        let p = t.player();
        let mut rows = vec![];
        for n in 0..8 {
            insert(
                &mut rows,
                &format!("video/{n:011}"),
                stream::MediaTrack {
                    title: format!("Song {n}"),
                    artist: "Test".into(),
                    ..Default::default()
                },
            );
        }
        let first = rows[7].id;
        p.dialogs.services.youtube.discover.playing = Arc::new(rows);
        p.start(first, &ctx);
        p.toggle_shuffle();
        assert_eq!(p.transport_id(), Some(first));
        let mut seen = std::collections::HashSet::from([first]);
        let mut current = first;
        for _ in 1..8 {
            let next = p.adjacent_embed_track(current, 1).unwrap();
            assert!(seen.insert(next));
            p.run_transport_command(crate::taskbar::Command::Next, &ctx);
            assert_eq!(p.transport_id(), Some(next));
            assert_eq!(p.adjacent_embed_track(next, -1), Some(current));
            current = next;
        }
        assert_eq!(p.adjacent_embed_track(current, 1), None);
        p.toggle_shuffle();
        assert_eq!(p.adjacent_embed_track(first, 1), None);
    }
    #[test]
    fn default_search_persists_and_is_youtube_for_existing_libraries() {
        let mut t = crate::ui_tests::TestPlayer::new();
        let p = t.player();
        assert!(!p.library.default_soundcloud_search);
        p.dialogs.settings_page = Some(crate::settings::Page::General);
        t.settle();
        assert!(t.has("Default search"));
        t.click("SoundCloud");
        let p = t.player();
        assert!(p.library.default_soundcloud_search);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("library.json");
        p.library.save(&file).unwrap();
        assert!(
            crate::library::Library::load(&file)
                .unwrap()
                .default_soundcloud_search
        );
    }
    #[test]
    fn soundcloud_discovery_transport_and_favorite() {
        let mut t = crate::ui_tests::TestPlayer::with_library(|_| {});
        let ctx = t.harness.ctx.clone();
        let p = t.player();
        let rows: Vec<_> = [123, 456]
            .into_iter()
            .map(|n| {
                let song = stream::MediaTrack {
                    title: format!("Track {n}"),
                    artist: "Test".into(),
                    ..Default::default()
                };
                Hit {
                    artist_key: None,
                    id: TrackId(rand::random()),
                    path: stream::media_entry(
                        &format!("https://music-service.invalid/soundcloud/track/{n}"),
                        &song,
                    ),
                    cover: Some(PathBuf::from(format!(
                        "{PREFIX}image/https://i1.sndcdn.com/artworks-X-t500x500.jpg"
                    ))),
                    song,
                }
            })
            .collect();
        let first = rows[0].id;
        let next = rows[1].id;
        p.dialogs.services.youtube.discover.playing = Arc::new(rows);
        p.start(first, &ctx);
        assert!(p.dialogs.services.embedded.is_sc());
        assert_eq!(p.transport_id(), Some(first));
        t.settle();
        t.click("Add to favorites");
        let p = t.player();
        assert!(p.current_is_favorite());
        assert!(p.library.is_favorite(p.video_path(first).unwrap()));
        p.run_transport_command(crate::taskbar::Command::Next, &ctx);
        assert_eq!(p.transport_id(), Some(next));
        p.run_transport_command(crate::taskbar::Command::Previous, &ctx);
        assert_eq!(p.transport_id(), Some(first));
        p.toggle_favorite();
        assert!(!p.current_is_favorite());
    }
    #[test]
    fn search_add_menu_queues_without_saving_or_starting() {
        let mut t = crate::ui_tests::TestPlayer::with_library(|_| {});
        let d = &mut t.player().dialogs.services.youtube.discover;
        d.open = true;
        d.submitted = "Example".into();
        let mut rows = vec![];
        insert(
            &mut rows,
            "video/abcdefghijk",
            stream::MediaTrack {
                title: "Example".into(),
                artist: "Test".into(),
                ..Default::default()
            },
        );
        let path = rows[0].playlist_path();
        d.rows = Arc::new(rows);
        t.settle();
        t.click("+ Add");
        t.click("Add to Play Queue");
        t.click("‹ Back");
        let p = t.player();
        assert!(p.transport_id().is_none());
        assert!(p.library.playlists[0].tracks.is_empty());
        assert_eq!(p.play_queue.len(), 1);
        assert_eq!(
            p.video_path(p.play_queue.next().unwrap().1),
            Some(path.as_path())
        );
    }

    #[test]
    fn search_queue_resumes_discovery_after_duplicate_requests() {
        let mut t = crate::ui_tests::TestPlayer::with_library(|_| {});
        let ctx = t.harness.ctx.clone();
        let p = t.player();
        let mut rows = vec![];
        for key in ["video/abcdefghijk", "video/12345678901"] {
            insert(
                &mut rows,
                key,
                stream::MediaTrack {
                    title: key.into(),
                    artist: "Test".into(),
                    ..Default::default()
                },
            );
        }
        let first = rows[0].id;
        let next = rows[1].id;
        p.dialogs.services.youtube.discover.playing = Arc::new(rows);
        p.start(first, &ctx);
        let path = stream::media_entry(
            "https://music-service.invalid/soundcloud/track/4321",
            &stream::MediaTrack {
                title: "Outside".into(),
                artist: "Test".into(),
                ..Default::default()
            },
        );
        for _ in 0..2 {
            p.play_queue.push_search(path.clone(), "Outside".into());
        }
        let mut last = first;
        for left in [1, 0] {
            p.run_transport_command(crate::taskbar::Command::Next, &ctx);
            let id = p.transport_id().unwrap();
            assert_ne!(id, last);
            assert_eq!(p.video_path(id), Some(path.as_path()));
            assert_eq!(p.play_queue.len(), left);
            last = id;
        }
        p.run_transport_command(crate::taskbar::Command::Next, &ctx);
        assert_eq!(p.transport_id(), Some(next));
        assert!(p.library.playlists[0].tracks.is_empty());
    }

    #[test]
    fn search_queue_survives_reload_and_resumes_playlist() {
        let mut t = crate::ui_tests::TestPlayer::with_library(|lib| lib.shuffle = true);
        let ctx = t.harness.ctx.clone();
        let p = t.player();
        let mut rows = vec![];
        for key in [
            "video/abcdefghijk",
            "video/12345678901",
            "video/xyz12345678",
        ] {
            insert(
                &mut rows,
                key,
                stream::MediaTrack {
                    title: key.into(),
                    artist: "Test".into(),
                    ..Default::default()
                },
            );
        }
        let hit = rows.pop().unwrap();
        p.append_to_playlist(0, rows.iter().map(Hit::playlist_path).collect(), &ctx);
        let first = p.library.track_id((0, 0)).unwrap();
        let second = p.library.track_id((0, 1)).unwrap();
        p.plan(first);
        p.play_queue
            .push_search(hit.playlist_path(), hit.song.title.clone());
        p.play_queue
            .push_search(PathBuf::from(r"\\server\bad"), "Bad".into());
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("queue.json");
        std::fs::write(&file, serde_json::to_vec(&p.play_queue).unwrap()).unwrap();
        p.play_queue = crate::play_queue::PlayQueue::load(&file).unwrap();
        p.play_queue.retain(|_| false);
        assert_eq!(p.play_queue.len(), 1);
        let queued = p.play_queue.next().unwrap().1;
        p.step(1, &ctx);
        t.wait_for("queued video", |p| p.transport_id() == Some(queued));
        let p = t.player();
        assert_eq!(p.video_path(queued), Some(hit.path.as_path()));
        assert!(p.play_queue.is_empty());
        assert_eq!(p.adjacent_embed_track(queued, 1), Some(second));
        assert_eq!(p.library.playlists[0].tracks.len(), 2);
    }

    #[test]
    fn discovery_play_and_save() {
        let mut t = crate::ui_tests::TestPlayer::with_library(|_| {});
        let ctx = t.harness.ctx.clone();
        let p = t.player();
        let mut rows = vec![];
        for key in ["video/abcdefghijk", "video/12345678901"] {
            insert(
                &mut rows,
                key,
                stream::MediaTrack {
                    title: key.into(),
                    artist: "Test".into(),
                    ..Default::default()
                },
            );
        }
        let id = rows[0].id;
        let next = rows[1].id;
        let path = rows[0].path.clone();
        p.dialogs.services.youtube.discover.playing = Arc::new(rows);
        p.start(id, &ctx);
        assert_eq!(p.dialogs.services.embedded.row, Some(id));
        assert_eq!(p.discovery_neighbor(id, 1), Some(next));
        assert!(p.library.playlists[0].tracks.is_empty());
        p.append_to_playlist(0, vec![path], &ctx);
        let saved = p.library.track_id((0, 0)).unwrap();
        p.start(saved, &ctx);
        assert_eq!(p.dialogs.services.embedded.row, Some(saved));
    }
    #[test]
    fn grid_cards_fit_and_keep_the_same_gap() {
        for size in 0..3 {
            for w in 100..2000 {
                let width = w as f32;
                let (n, edge) = grid_layout(width, size);
                let end = (n - 1) as f32 * (edge + GRID_GAP) + edge;
                assert!(end <= width + 0.01);
                if edge < 280. {
                    assert!((end - width).abs() < 0.01);
                }
            }
        }
    }
    #[test]
    fn album_play_starts_first_track_once_after_loading() {
        let mut t = crate::ui_tests::TestPlayer::with_library(|_| {});
        let d = &mut t.player().dialogs.services.youtube.discover;
        d.open = true;
        d.section = Section::Albums;
        d.submitted = "Test".into();
        let mut albums = vec![];
        insert(
            &mut albums,
            "album/record",
            stream::MediaTrack {
                title: "Album".into(),
                artist: "Test".into(),
                ..Default::default()
            },
        );
        d.rows = Arc::new(albums);
        let (tx, rx) = mpsc::channel();
        d.play_request = Some((Arc::new(()), rx));
        t.settle();
        assert!(t.player().dialogs.services.embedded.row.is_none());
        let mut hits = vec![];
        for key in ["video/abcdefghijk", "video/12345678901"] {
            insert(
                &mut hits,
                key,
                stream::MediaTrack {
                    title: key.into(),
                    artist: "Test".into(),
                    ..Default::default()
                },
            );
        }
        let first = hits[0].id;
        let second = hits[1].id;
        tx.send(Ok(hits)).unwrap();
        t.settle();
        assert_eq!(t.player().dialogs.services.embedded.row, Some(first));
        assert_eq!(t.player().discovery_neighbor(first, 1), Some(second));
        let d = &t.player().dialogs.services.youtube.discover;
        assert!(d.play_request.is_none());
        assert!(matches!(d.section, Section::Albums));
        assert_eq!(d.rows[0].song.title, "Album");
    }
    #[test]

    fn results_replace_playlist_and_back_restores_filter() {
        let mut t = crate::ui_tests::TestPlayer::with_library(|_| {});
        let p = t.player();
        p.track_search = "local".into();
        let d = &mut p.dialogs.services.youtube.discover;
        d.open = true;
        d.submitted = "Example".into();
        let mut rows = Vec::new();
        insert(
            &mut rows,
            "video/abcdefghijk",
            stream::MediaTrack {
                title: "Sample song".into(),
                artist: "Sample artist".into(),
                album: "Test album".into(),
                ..Default::default()
            },
        );
        assert!(rows[0].cover.is_some());
        d.rows = Arc::new(rows);

        t.settle();
        assert!(t.has("Sample song"));
        t.click("Grid");
        assert!(t.has("Small"));
        assert!(t.has("Sample song"));
        t.click("List");
        assert!(t.has("Sample song"));
        t.click("‹ Back");
        assert!(!t.player().search_open());
        assert_eq!(t.player().track_search, "local");
    }
    #[test]
    fn automatic_pages_keep_order_and_stop_on_duplicate_cursors() {
        let mut d = Discovery::default();
        let make = |keys: &[&str], next: &str| {
            let mut hits = vec![];
            for key in keys {
                insert(
                    &mut hits,
                    key,
                    stream::MediaTrack {
                        title: "Song".into(),
                        artist: "Artist".into(),
                        ..Default::default()
                    },
                );
            }
            Page {
                sc_profile: None,
                external: Vec::new(),
                artist_id: None,
                hits,

                next: Some(next.into()),
            }
        };
        d.append_page(make(&["a", "b"], "one"));
        d.playing = d.rows.clone();
        d.append_page(make(&["b", "c"], "two"));
        d.append_page(make(&["d"], "one"));
        assert!(d.next.is_none());
        assert!(Arc::ptr_eq(&d.playing, &d.rows));
        assert_eq!(
            d.rows
                .iter()
                .map(|r| stream::url(&r.path).strip_prefix(PREFIX).unwrap())
                .collect::<Vec<_>>(),
            ["a", "b", "c", "d"]
        );
    }
    #[test]
    #[ignore = "Live YouTube Music automatic pagination"]
    fn auto_pages_live() {
        let ctx = egui::Context::default();
        let mut d = Discovery {
            query: "$uicideboy$".into(),
            ..Default::default()
        };
        d.submit(&ctx);
        let start = std::time::Instant::now();
        while d.pending.is_some() && start.elapsed() < Duration::from_secs(30) && d.rows.len() < 100
        {
            std::thread::sleep(Duration::from_millis(30));
            d.poll(&ctx);
        }
        eprintln!("Automatic results: {}", d.rows.len());
        assert!(d.rows.len() > 20, "{}", d.message);
    }
    #[test]
    fn artist_card_filters_by_channel_without_starting_playback() {
        let mut t = crate::ui_tests::TestPlayer::new();
        let d = &mut t.player().dialogs.services.youtube.discover;
        d.open = true;
        d.submitted = "Insomnia".into();
        d.artist_id = Some("UCselected".into());
        let mut rows = vec![];
        for (video, title, name, key) in [
            ("abcdefghijk", "Real upload", "Insomnia", "UCselected"),
            ("12345678901", "Insomnia", "Other", "UCother"),
            ("00000000000", "Same name", "Insomnia", "UCnamesake"),
        ] {
            insert(
                &mut rows,
                &format!("video/{video}"),
                stream::MediaTrack {
                    title: title.into(),
                    artist: name.into(),
                    ..Default::default()
                },
            )
            .unwrap()
            .artist_key = Some(key.into());
        }
        let selected = rows[0].id;
        d.rows = Arc::new(rows);
        t.settle();
        t.click("Open artist");
        let p = t.player();
        assert_eq!(p.transport_id(), None);
        let d = &p.dialogs.services.youtube.discover;
        assert!(matches!(d.section, Section::Artist { .. }));
        assert_eq!(d.rows.len(), 1);
        assert_eq!(d.rows[0].id, selected);
        t.click("Play artist");
        assert_eq!(t.player().transport_id(), Some(selected));
        t.click("‹ Back");
        assert!(matches!(
            t.player().dialogs.services.youtube.discover.section,
            Section::Songs
        ));
    }
    #[test]
    fn artist_play_requires_first_credit() {
        let artist =
            |id: &str| serde_json::json!({"navigationEndpoint":{"browseEndpoint":{"browseId":id}}});
        let row = serde_json::json!({"flexColumns":[{},{"musicResponsiveListItemFlexColumnRenderer":{"text":{"runs":[artist("UCmain"),{"text":" & "},artist("UCguest")]}}}]});
        assert_eq!(primary_artist(&row), Some("UCmain"));
        assert_eq!(primary_artist(&Value::Null), None);
    }
    #[test]
    #[ignore = "Live YouTube Music"]
    fn live_artist_queue() {
        let owner = Arc::new(());
        let w = Arc::downgrade(&owner);
        let q = "$uicideboy$";
        let first = page(q, &Section::Songs, None, &w).unwrap();
        let id = first.artist_id.unwrap();
        let rows = page(
            q,
            &Section::Artist {
                key: id.clone(),
                name: q.into(),
            },
            None,
            &w,
        )
        .unwrap()
        .hits;
        assert!(
            rows.iter()
                .all(|row| row.artist_key.as_deref() == Some(&id))
        );
        assert!(artist_photo(q, &id, &w).unwrap().is_some());
        eprintln!("Artist queue: {} tracks", rows.len());

        assert!(rows.len() > 10);
        assert!(rows.iter().all(|r| {
            r.song
                .artist
                .split(';')
                .next()
                .unwrap()
                .trim()
                .eq_ignore_ascii_case(q)
        }));
    }
    #[test]
    #[ignore = "Live YouTube Music"]
    fn live_albums_and_pages() {
        let owner = Arc::new(());
        let w = Arc::downgrade(&owner);
        let q = "$uicideboy$";
        let first = page(q, &Section::Songs, None, &w).unwrap();
        let more = page(q, &Section::Songs, Some(first.next.as_deref().unwrap()), &w).unwrap();
        assert!(
            more.hits
                .iter()
                .any(|r| first.hits.iter().all(|h| h.path != r.path))
        );
        let albums = page(q, &Section::Albums, None, &w).unwrap();
        eprintln!("Unique releases: {}", albums.hits.len());
        assert!(albums.hits.len() > 19);
        assert_eq!(
            albums
                .hits
                .iter()
                .map(|r| stream::url(&r.path))
                .collect::<std::collections::HashSet<_>>()
                .len(),
            albums.hits.len()
        );
        assert!(
            albums
                .hits
                .iter()
                .any(|r| r.song.title.to_lowercase().contains("die in new orleans"))
        );
        let a = &albums.hits[0];

        let record = Section::Record {
            key: stream::url(&a.path).rsplit('/').next().unwrap().into(),
            title: a.song.title.clone(),
            artist: a.song.artist.clone(),
            cover: a.cover.clone(),
        };
        assert!(!page(q, &record, None, &w).unwrap().hits.is_empty());
    }
    #[test]
    #[ignore = "Live YouTube Music"]
    fn discover_live() {
        let owner = Arc::new(());
        let rows = find("Coldplay", &Arc::downgrade(&owner)).unwrap();
        assert!(rows.iter().any(|r| direct(stream::url(&r.path)).is_some()));
        let cover = rows.iter().find_map(|r| r.cover.as_ref()).unwrap();
        assert!(stream::url(cover).contains("/image/"));
        let bytes = crate::services::art_bytes(cover).expect("live artwork");

        assert!(crate::thumbnails::decode_thumbnail(&bytes, 96).is_some());
        let rows = find("Coldplay Yellow", &Arc::downgrade(&owner)).unwrap();

        assert!(
            rows.iter()
                .any(|r| words(&r.song.title) == "yellow" && words(&r.song.artist) == "coldplay")
        );
    }
}
