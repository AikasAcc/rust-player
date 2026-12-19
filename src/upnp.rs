//! UPnP/DLNA media servers as a controller: find them on the local network
//! (SSDP), list their folders (ContentDirectory Browse) and turn their
//! tracks into playlist entries. Rust Player opens no listening port: it
//! sends the search from a temporary socket and only reads the answers.

use crate::stream::MediaTrack;
use std::{
    collections::HashSet,
    net::{IpAddr, SocketAddr, UdpSocket},
    time::{Duration, Instant},
};

const SSDP: &str = "239.255.255.250:1900";
const MEDIA_SERVER: &str = "urn:schemas-upnp-org:device:MediaServer:1";
/// Entries listed from one folder at most.
const MAX_ENTRIES: usize = 5_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Server {
    pub name: String,
    /// The ContentDirectory control URL.
    pub control: String,
    pub service: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    Folder {
        id: String,
        title: String,
        children: Option<u32>,
    },
    Track {
        url: String,
        track: MediaTrack,
        variants: Vec<(String, String)>,
    },
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(10)))
        .build()
        .new_agent()
}

/// Asks the network for media servers for `wait`, then reads each one's
/// description. Servers that do not answer are left out.
pub fn discover(wait: Duration) -> Result<Vec<Server>, String> {
    // Test builds never send a search into the network; they find only the
    // pretend servers that a test registered.
    #[cfg(test)]
    let locations = {
        let _ = wait;
        TEST_LOCATIONS.lock().unwrap().clone()
    };
    #[cfg(not(test))]
    let locations = search(wait)?;
    Ok(servers_at(&locations))
}

#[cfg(test)]
pub static TEST_LOCATIONS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// The description URLs of the servers that answer within `wait`.
#[cfg_attr(test, allow(dead_code))]
fn search(wait: Duration) -> Result<Vec<String>, String> {
    let socket = UdpSocket::bind("0.0.0.0:0")
        .map_err(|error| format!("Cannot search the network: {error}"))?;
    socket
        .set_read_timeout(Some(Duration::from_millis(250)))
        .map_err(|error| error.to_string())?;
    let _ = socket.set_multicast_ttl_v4(2);
    let search = format!(
        "M-SEARCH * HTTP/1.1\r\nHOST: {SSDP}\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\nST: {MEDIA_SERVER}\r\n\r\n"
    );
    let mut locations = Vec::new();
    let mut seen = HashSet::new();
    let started = Instant::now();
    let mut sent = 0;
    let mut buffer = [0u8; 4096];
    while started.elapsed() < wait {
        // Send twice: SSDP runs over UDP and the first packet may get lost.
        if sent < 2 && started.elapsed() >= Duration::from_millis(sent * 600) {
            socket
                .send_to(search.as_bytes(), SSDP)
                .map_err(|error| format!("Cannot search the network: {error}"))?;
            sent += 1;
        }
        let Ok((read, from)) = socket.recv_from(&mut buffer) else {
            continue;
        };
        if let Some(location) = location(&String::from_utf8_lossy(&buffer[..read]), from)
            && seen.insert(location.clone())
        {
            locations.push(location);
        }
    }
    Ok(locations)
}

pub(crate) fn servers_at(locations: &[String]) -> Vec<Server> {
    let agent = agent();
    let mut servers: Vec<Server> = locations
        .iter()
        .filter_map(|location| {
            let text = agent
                .get(location)
                .call()
                .ok()?
                .body_mut()
                .with_config()
                .limit(1024 * 1024)
                .read_to_string()
                .ok()?;
            describe(&text, location)
        })
        .collect();
    servers.sort_by_key(|server| server.name.to_lowercase());
    servers.dedup_by(|a, b| a.control == b.control);
    servers
}

/// The LOCATION of an SSDP answer, kept only when it points at the device
/// that answered, over plain HTTP.
fn location(answer: &str, from: SocketAddr) -> Option<String> {
    let mut lines = answer.lines();
    if !lines.next()?.contains("200") {
        return None;
    }
    let value = lines.find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case("location")
            .then(|| value.trim().to_owned())
    })?;
    let url = url::Url::parse(&value).ok()?;
    let host: IpAddr = url.host_str()?.trim_matches(['[', ']']).parse().ok()?;
    (url.scheme() == "http" && host == from.ip()).then_some(value)
}

/// The name and ContentDirectory of a device description.
fn describe(text: &str, location: &str) -> Option<Server> {
    let root = xml::parse(text).ok()?;
    let base = root
        .find("URLBase")
        .map(|element| element.text())
        .filter(|base| !base.trim().is_empty())
        .unwrap_or_else(|| location.to_owned());
    let base = url::Url::parse(base.trim()).ok()?;
    let device = root.find("device")?;
    let name = device
        .child("friendlyName")
        .map(|element| element.text().trim().to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| base.host_str().unwrap_or("Media server").to_owned());
    let service = root.all("service").into_iter().find(|service| {
        service
            .child("serviceType")
            .is_some_and(|kind| kind.text().contains(":service:ContentDirectory:"))
    })?;
    let control = base
        .join(service.child("controlURL")?.text().trim())
        .ok()
        .filter(|url| url.scheme() == "http" && url.host() == base.host())?;
    Some(Server {
        name,
        control: control.to_string(),
        service: service.child("serviceType")?.text().trim().to_owned(),
    })
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The folders and tracks in a folder; "0" is the top.
pub fn browse(server: &Server, id: &str) -> Result<Vec<Entry>, String> {
    let agent = agent();
    let mut entries = Vec::new();
    loop {
        let body = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
             <s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
             s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body>\
             <u:Browse xmlns:u=\"{service}\"><ObjectID>{id}</ObjectID>\
             <BrowseFlag>BrowseDirectChildren</BrowseFlag><Filter>*</Filter>\
             <StartingIndex>{start}</StartingIndex><RequestedCount>200</RequestedCount>\
             <SortCriteria></SortCriteria></u:Browse></s:Body></s:Envelope>",
            service = escape(&server.service),
            id = escape(id),
            start = entries.len(),
        );
        let answer = agent
            .post(&server.control)
            .header("Content-Type", "text/xml; charset=\"utf-8\"")
            .header("SOAPACTION", &format!("\"{}#Browse\"", server.service))
            .send(body.as_str())
            .map_err(|error| format!("The media server did not answer: {error}"))?
            .body_mut()
            .with_config()
            .limit(32 * 1024 * 1024)
            .read_to_string()
            .map_err(|error| format!("Could not read the media server's answer: {error}"))?;
        let (page, total) = read_browse(&answer)?;
        let empty = page.is_empty();
        entries.extend(page);
        if empty || entries.len() >= total.min(MAX_ENTRIES) {
            break;
        }
    }
    Ok(entries)
}

/// The entries of one Browse answer and how many there are in all.
fn read_browse(answer: &str) -> Result<(Vec<Entry>, usize), String> {
    let envelope = xml::parse(answer).map_err(|_| "The media server sent no valid answer")?;
    let result = envelope
        .find("Result")
        .ok_or("The media server sent no folder contents")?
        .text();
    let total = envelope
        .find("TotalMatches")
        .and_then(|element| element.text().trim().parse().ok())
        .unwrap_or(0);
    if result.trim().is_empty() {
        return Ok((Vec::new(), total));
    }
    let didl = xml::parse(&result).map_err(|_| "The media server sent invalid folder contents")?;
    let mut entries = Vec::new();
    for node in &didl.children {
        let xml::Node::Element(element) = node else {
            continue;
        };
        let title = element
            .child("title")
            .map(|title| title.text().trim().to_owned())
            .unwrap_or_default();
        match element.name.as_str() {
            "container" => entries.push(Entry::Folder {
                id: element.attr("id").unwrap_or_default().to_owned(),
                title,
                children: element
                    .attr("childCount")
                    .and_then(|count| count.parse().ok()),
            }),
            "item" => {
                let class = element
                    .child("class")
                    .map(|class| class.text())
                    .unwrap_or_default();
                let resources = element.all("res");
                let resource = resources
                    .iter()
                    .find(|res| {
                        res.attr("protocolInfo")
                            .is_some_and(|info| info.contains("audio/"))
                    })
                    .or_else(|| resources.first());
                let Some(resource) = resource else { continue };
                let audio = class.starts_with("object.item.audioItem")
                    || resource
                        .attr("protocolInfo")
                        .is_some_and(|info| info.contains("audio/"));
                let url = resource.text().trim().to_owned();
                if !audio || !(url.starts_with("http://") || url.starts_with("https://")) {
                    continue;
                }
                let artist = element
                    .child("artist")
                    .or_else(|| element.child("creator"))
                    .map(|artist| artist.text().trim().to_owned())
                    .unwrap_or_default();
                entries.push(Entry::Track {
                    variants: resources
                        .iter()
                        .filter_map(|r| {
                            let alt = r.text().trim().to_owned();
                            if alt == url
                                || !(alt.starts_with("https://") || alt.starts_with("http://"))
                                || alt.contains('#')
                            {
                                return None;
                            }
                            let mime = r
                                .attr("protocolInfo")?
                                .split("audio/")
                                .nth(1)?
                                .split(':')
                                .next()?;
                            let format = if mime == "mpeg" {
                                "MP3".into()
                            } else {
                                mime.to_ascii_uppercase()
                            };
                            let label = r
                                .attr("bitrate")
                                .and_then(|n| n.parse::<u64>().ok())
                                .map_or_else(
                                    || format.clone(),
                                    |bytes| format!("{format} {} kbps", bytes / 125),
                                );
                            Some((label, alt))
                        })
                        .take(12)
                        .collect(),
                    url,
                    track: MediaTrack {
                        title,
                        artist,
                        album: element
                            .child("album")
                            .map(|album| album.text().trim().to_owned())
                            .unwrap_or_default(),
                        duration: resource.attr("duration").and_then(duration),
                        number: element
                            .child("originalTrackNumber")
                            .and_then(|number| number.text().trim().parse().ok()),
                    },
                });
            }
            _ => {}
        }
    }
    Ok((entries, total))
}

/// "H:MM:SS.fff" as UPnP writes durations.
pub(crate) fn duration(text: &str) -> Option<Duration> {
    let mut parts = text.trim().split(':');
    let hours: f64 = parts.next()?.parse().ok()?;
    let minutes: f64 = parts.next()?.parse().ok()?;
    let seconds: f64 = parts.next()?.parse().ok()?;
    let total = hours * 3600.0 + minutes * 60.0 + seconds;
    (total.is_finite() && total >= 0.0).then(|| Duration::from_secs_f64(total))
}

/// The tags in the DIDL-Lite metadata a control point sends with a track;
/// empty when there is none or it cannot be read.
pub(crate) fn didl_track(metadata: &str) -> MediaTrack {
    let Ok(didl) = xml::parse(metadata) else {
        return MediaTrack::default();
    };
    let Some(item) = didl.find("item") else {
        return MediaTrack::default();
    };
    let text = |name: &str| {
        item.child(name)
            .map(|element| element.text().trim().to_owned())
            .unwrap_or_default()
    };
    let artist = text("artist");
    MediaTrack {
        title: text("title"),
        artist: if artist.is_empty() {
            text("creator")
        } else {
            artist
        },
        album: text("album"),
        duration: item
            .all("res")
            .iter()
            .find_map(|res| res.attr("duration").and_then(duration)),
        number: text("originalTrackNumber").parse().ok(),
    }
}

/// A small XML reader: enough for device descriptions, SOAP answers and
/// DIDL-Lite. Names are kept without their namespace prefix.
pub(crate) mod xml {
    #[derive(Debug, Default)]
    pub struct Element {
        pub name: String,
        pub attrs: Vec<(String, String)>,
        pub children: Vec<Node>,
    }

    #[derive(Debug)]
    pub enum Node {
        Element(Element),
        Text(String),
    }

    impl Element {
        pub fn attr(&self, name: &str) -> Option<&str> {
            self.attrs
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.as_str())
        }

        pub fn elements(&self) -> impl Iterator<Item = &Element> {
            self.children.iter().filter_map(|node| match node {
                Node::Element(element) => Some(element),
                Node::Text(_) => None,
            })
        }

        pub fn child(&self, name: &str) -> Option<&Element> {
            self.elements().find(|element| element.name == name)
        }

        /// The first element with this name at any depth.
        pub fn find(&self, name: &str) -> Option<&Element> {
            self.elements().find_map(|element| {
                (element.name == name)
                    .then_some(element)
                    .or_else(|| element.find(name))
            })
        }

        /// Every element with this name at any depth.
        pub fn all(&self, name: &str) -> Vec<&Element> {
            let mut found = Vec::new();
            for element in self.elements() {
                if element.name == name {
                    found.push(element);
                }
                found.extend(element.all(name));
            }
            found
        }

        pub fn text(&self) -> String {
            self.children
                .iter()
                .map(|node| match node {
                    Node::Text(text) => text.clone(),
                    Node::Element(element) => element.text(),
                })
                .collect()
        }
    }

    fn local(name: &str) -> String {
        name.rsplit(':').next().unwrap_or(name).to_owned()
    }

    pub fn unescape(text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(at) = rest.find('&') {
            out.push_str(&rest[..at]);
            rest = &rest[at..];
            let Some(end) = rest.find(';').filter(|end| *end <= 10) else {
                out.push('&');
                rest = &rest[1..];
                continue;
            };
            let entity = &rest[1..end];
            let decoded = match entity {
                "lt" => Some('<'),
                "gt" => Some('>'),
                "amp" => Some('&'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ => entity
                    .strip_prefix("#x")
                    .or_else(|| entity.strip_prefix("#X"))
                    .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                    .or_else(|| entity.strip_prefix('#').and_then(|dec| dec.parse().ok()))
                    .and_then(char::from_u32),
            };
            match decoded {
                Some(c) => {
                    out.push(c);
                    rest = &rest[end + 1..];
                }
                None => {
                    out.push('&');
                    rest = &rest[1..];
                }
            }
        }
        out.push_str(rest);
        out
    }

    fn attributes(text: &str) -> Vec<(String, String)> {
        let mut attrs = Vec::new();
        let mut rest = text;
        while let Some(equals) = rest.find('=') {
            let name = rest[..equals].trim();
            let after = rest[equals + 1..].trim_start();
            let Some(quote) = after.chars().next().filter(|c| *c == '"' || *c == '\'') else {
                break;
            };
            let Some(end) = after[1..].find(quote) else {
                break;
            };
            attrs.push((local(name), unescape(&after[1..1 + end])));
            rest = &after[end + 2..];
        }
        attrs
    }

    pub fn parse(text: &str) -> Result<Element, ()> {
        let mut stack = vec![Element::default()];
        let mut rest = text;
        while !rest.is_empty() {
            let Some(open) = rest.find('<') else {
                push_text(&mut stack, &unescape(rest));
                break;
            };
            if open > 0 {
                push_text(&mut stack, &unescape(&rest[..open]));
            }
            rest = &rest[open..];
            if let Some(after) = rest.strip_prefix("<![CDATA[") {
                let end = after.find("]]>").ok_or(())?;
                push_text(&mut stack, &after[..end]);
                rest = &after[end + 3..];
            } else if let Some(after) = rest.strip_prefix("<!--") {
                rest = &after[after.find("-->").ok_or(())? + 3..];
            } else if rest.starts_with("<?") || rest.starts_with("<!") {
                rest = &rest[rest.find('>').ok_or(())? + 1..];
            } else if let Some(after) = rest.strip_prefix("</") {
                let end = after.find('>').ok_or(())?;
                let element = stack.pop().ok_or(())?;
                let parent = stack.last_mut().ok_or(())?;
                parent.children.push(Node::Element(element));
                rest = &after[end + 1..];
            } else {
                let end = tag_end(rest).ok_or(())?;
                let inner = &rest[1..end];
                let (inner, closed) = match inner.strip_suffix('/') {
                    Some(inner) => (inner, true),
                    None => (inner, false),
                };
                let (name, attrs) = inner
                    .split_once(char::is_whitespace)
                    .map_or((inner, ""), |(name, attrs)| (name, attrs));
                let element = Element {
                    name: local(name),
                    attrs: attributes(attrs),
                    children: Vec::new(),
                };
                if closed {
                    stack
                        .last_mut()
                        .ok_or(())?
                        .children
                        .push(Node::Element(element));
                } else {
                    if stack.len() > 64 {
                        return Err(());
                    }
                    stack.push(element);
                }
                rest = &rest[end + 1..];
            }
        }
        if stack.len() != 1 {
            return Err(());
        }
        let document = stack.pop().ok_or(())?;
        document
            .children
            .into_iter()
            .find_map(|node| match node {
                Node::Element(element) => Some(element),
                Node::Text(_) => None,
            })
            .ok_or(())
    }

    /// The `>` that ends a tag, skipping any inside quoted attribute values.
    fn tag_end(text: &str) -> Option<usize> {
        let mut quote = None;
        for (index, c) in text.char_indices() {
            match (quote, c) {
                (None, '"' | '\'') => quote = Some(c),
                (Some(open), _) if c == open => quote = None,
                (None, '>') => return Some(index),
                _ => {}
            }
        }
        None
    }

    fn push_text(stack: &mut [Element], text: &str) {
        if let Some(top) = stack.last_mut()
            && !text.is_empty()
        {
            top.children.push(Node::Text(text.to_owned()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DESCRIPTION: &str = r#"<?xml version="1.0"?>
        <root xmlns="urn:schemas-upnp-org:device-1-0">
          <device><friendlyName>NAS &amp; Music</friendlyName>
            <serviceList>
              <service><serviceType>urn:schemas-upnp-org:service:ConnectionManager:1</serviceType>
                <controlURL>/cm</controlURL></service>
              <service><serviceType>urn:schemas-upnp-org:service:ContentDirectory:1</serviceType>
                <controlURL>/ctl/ContentDir</controlURL></service>
            </serviceList></device></root>"#;

    #[test]
    fn reads_a_device_description() {
        let server = describe(DESCRIPTION, "http://192.168.1.5:8200/rootDesc.xml").unwrap();
        assert_eq!(server.name, "NAS & Music");
        assert_eq!(server.control, "http://192.168.1.5:8200/ctl/ContentDir");
        assert_eq!(
            server.service,
            "urn:schemas-upnp-org:service:ContentDirectory:1"
        );
        // A control URL on another host is refused.
        let elsewhere = DESCRIPTION.replace("/ctl/ContentDir", "http://10.0.0.9/x");
        assert!(describe(&elsewhere, "http://192.168.1.5:8200/rootDesc.xml").is_none());
    }

    #[test]
    fn keeps_only_locations_of_the_answering_device() {
        let answer = "HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age=1800\r\nLocation: http://192.168.1.5:8200/rootDesc.xml\r\n\r\n";
        let from: SocketAddr = "192.168.1.5:1900".parse().unwrap();
        assert_eq!(
            location(answer, from).as_deref(),
            Some("http://192.168.1.5:8200/rootDesc.xml")
        );
        let other: SocketAddr = "192.168.1.6:1900".parse().unwrap();
        assert_eq!(location(answer, other), None);
    }

    #[test]
    fn reads_folders_and_tracks_from_a_browse_answer() {
        let didl = r#"<DIDL-Lite xmlns="urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:upnp="urn:schemas-upnp-org:metadata-1-0/upnp/">
            <container id="64$1" parentID="64" childCount="12"><dc:title>Albums</dc:title><upnp:class>object.container</upnp:class></container>
            <item id="64$1$0" parentID="64$1"><dc:title>Song &lt;1&gt;</dc:title><upnp:artist>Band</upnp:artist>
              <upnp:album>Album</upnp:album><upnp:originalTrackNumber>4</upnp:originalTrackNumber>
              <upnp:class>object.item.audioItem.musicTrack</upnp:class>
              <res protocolInfo="http-get:*:audio/x-flac:*" duration="0:03:25.500">http://192.168.1.5:8200/MediaItems/22.flac</res><res protocolInfo="http-get:*:audio/mpeg:*" bitrate="16000">http://192.168.1.5:8200/22.mp3?rate=128&amp;x=y</res></item>
            <item id="v"><dc:title>Clip</dc:title><upnp:class>object.item.videoItem</upnp:class>
              <res protocolInfo="http-get:*:video/mp4:*">http://192.168.1.5:8200/MediaItems/9.mp4</res></item>
            </DIDL-Lite>"#;
        let escaped = didl
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let answer = format!(
            "<?xml version=\"1.0\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\"><s:Body>\
             <u:BrowseResponse xmlns:u=\"urn:schemas-upnp-org:service:ContentDirectory:1\">\
             <Result>{escaped}</Result><NumberReturned>3</NumberReturned><TotalMatches>3</TotalMatches>\
             </u:BrowseResponse></s:Body></s:Envelope>"
        );
        let (entries, total) = read_browse(&answer).unwrap();
        let Entry::Track {
            url,
            track,
            variants,
        } = &entries[1]
        else {
            panic!()
        };
        assert_eq!(variants[0].0, "MP3 128 kbps");
        let saved = crate::quality::entry(url, track, variants);
        let alternate = crate::quality::alternate(&saved, 0).unwrap();
        assert_eq!(
            crate::stream::url(&alternate),
            "http://192.168.1.5:8200/22.mp3?rate=128&x=y"
        );
        assert_eq!(
            crate::stream::media(&saved),
            crate::stream::media(&alternate)
        );
        assert_eq!(total, 3);
        assert_eq!(entries.len(), 2);
        assert_eq!(
            entries[0],
            Entry::Folder {
                id: "64$1".into(),
                title: "Albums".into(),
                children: Some(12)
            }
        );
        let Entry::Track { url, track, .. } = &entries[1] else {
            panic!("a track")
        };
        assert_eq!(url, "http://192.168.1.5:8200/MediaItems/22.flac");
        assert_eq!(track.title, "Song <1>");
        assert_eq!(track.artist, "Band");
        assert_eq!(track.number, Some(4));
        assert_eq!(track.duration, Some(Duration::from_millis(205_500)));
    }

    /// A media server on loopback: description, Browse and one WAV file
    /// that answers range requests.
    fn fake_server(wav: Vec<u8>) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let song = format!("{base}/song.wav");
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut head = Vec::new();
                let mut byte = [0];
                while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                    head.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&head).to_string();
                let length: usize = head
                    .lines()
                    .find_map(|line| {
                        line.to_lowercase()
                            .strip_prefix("content-length:")
                            .map(|v| v.trim().parse().unwrap_or(0))
                    })
                    .unwrap_or(0);
                let mut body = vec![0; length];
                let _ = stream.read_exact(&mut body);
                let path = head.split_whitespace().nth(1).unwrap_or("/").to_owned();
                let (status, extra, content) = match path.as_str() {
                    "/desc.xml" => ("200 OK", String::new(), DESCRIPTION.as_bytes().to_vec()),
                    "/ctl/ContentDir" => {
                        let didl = format!(
                            r#"<DIDL-Lite><item id="1"><dc:title>Tone</dc:title><upnp:class>object.item.audioItem.musicTrack</upnp:class><res protocolInfo="http-get:*:audio/wav:*" duration="0:00:02.000">{song}</res></item></DIDL-Lite>"#
                        );
                        let escaped = didl
                            .replace('&', "&amp;")
                            .replace('<', "&lt;")
                            .replace('>', "&gt;");
                        let answer = format!(
                            "<s:Envelope><s:Body><u:BrowseResponse><Result>{escaped}</Result><NumberReturned>1</NumberReturned><TotalMatches>1</TotalMatches></u:BrowseResponse></s:Body></s:Envelope>"
                        );
                        ("200 OK", String::new(), answer.into_bytes())
                    }
                    _ => {
                        let range = head
                            .lines()
                            .find_map(|line| {
                                line.to_lowercase()
                                    .strip_prefix("range: bytes=")
                                    .map(str::to_owned)
                            })
                            .unwrap_or_else(|| "0-".into());
                        let (from, to) = range.split_once('-').unwrap();
                        let from: usize = from.parse().unwrap();
                        let to = to.parse().unwrap_or(wav.len() - 1).min(wav.len() - 1);
                        (
                            "206 Partial Content",
                            format!("Content-Range: bytes {from}-{to}/{}\r\n", wav.len()),
                            wav[from..=to].to_vec(),
                        )
                    }
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n",
                    content.len()
                );
                let _ = stream.write_all(&content);
            }
        });
        base
    }

    #[test]
    fn browses_and_plays_a_track_from_a_media_server() {
        // Two seconds of 16-bit stereo at 44.1 kHz, rising sample values.
        let frames = 88_200u32;
        let mut wav = crate::cd::wav_header(frames);
        for frame in 0..frames {
            let value = (frame % 30_000) as i16;
            wav.extend_from_slice(&value.to_le_bytes());
            wav.extend_from_slice(&value.to_le_bytes());
        }
        let base = fake_server(wav);
        let text = agent()
            .get(&format!("{base}/desc.xml"))
            .call()
            .unwrap()
            .body_mut()
            .read_to_string()
            .unwrap();
        let mut server = describe(&text, &format!("{base}/desc.xml")).unwrap();
        server.control = format!("{base}/ctl/ContentDir");
        let entries = browse(&server, "0").unwrap();
        let Some(Entry::Track { url, track, .. }) = entries.first() else {
            panic!("one track")
        };
        let entry = crate::stream::media_entry(url, track);
        assert_eq!(crate::stream::info(&entry).title, "Tone");
        let mut source = crate::audio::decoder::Source::open(&entry).unwrap();
        assert!(!source.live);
        assert_eq!(source.duration, Some(Duration::from_secs(2)));
        source.seek(Duration::from_secs(1)).unwrap();
        let mut scratch = None;
        let samples = source.next::<i32>(&mut scratch).unwrap().unwrap();
        // One second in: frame 44 100, so the first sample is 44 100 % 30 000.
        assert_eq!(samples[0] >> 16, 14_100);
    }

    #[test]
    fn parses_xml_details() {
        let root = xml::parse("<a x='1 > 2'><!-- c --><b/><![CDATA[<raw>]]>&#x41;&#66;&bogus;</a>")
            .unwrap();
        assert_eq!(root.attr("x"), Some("1 > 2"));
        assert!(root.child("b").is_some());
        assert_eq!(root.text(), "<raw>AB&bogus;");
        assert!(xml::parse("<a><b></a>").is_err());
        assert_eq!(duration("1:00:01"), Some(Duration::from_secs(3601)));
    }
}
