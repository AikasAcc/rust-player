//! Pretend network services for tests, bound to 127.0.0.1 only, so tests
//! never reach the real network.

use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
};

/// One HTTP request as the pretend servers see it.
pub struct Request {
    pub method: String,
    pub authorization: String,
    pub path: String,
    pub range: Option<(usize, Option<usize>)>,
    pub body: String,
}

pub enum Answer {
    Xml(String),
    /// A file that supports range requests.
    File(Vec<u8>, &'static str),
    Missing,
}

/// Serves `answer` on a free local port until the test process ends and
/// returns `http://127.0.0.1:port`.
pub fn serve(answer: impl Fn(&Request, &str) -> Answer + Send + Sync + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("local port");
    let base = format!("http://{}", listener.local_addr().unwrap());
    let own = std::sync::Arc::new(base.clone());
    let answer = std::sync::Arc::new(answer);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { break };
            // One thread per connection: a player still holding the previous
            // stream must not block the next request.
            let (answer, own) = (answer.clone(), own.clone());
            std::thread::spawn(move || {
                if let Some(request) = read(&stream) {
                    respond(stream, &request, answer(&request, &own));
                }
            });
        }
    });
    base
}

fn read(mut stream: &TcpStream) -> Option<Request> {
    let mut head = Vec::new();
    let mut byte = [0];
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).ok()? != 1 {
            return None;
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let mut lines = head.lines();
    let mut first = lines.next()?.split_whitespace();
    let method = first.next()?.to_owned();
    let path = first.next()?.to_owned();
    let mut length = 0;
    let mut authorization = String::new();
    let mut range = None;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match name.trim().to_ascii_lowercase().as_str() {
            "authorization" => authorization = value.to_owned(),
            "content-length" => length = value.parse().unwrap_or(0),
            "range" => {
                range = value.strip_prefix("bytes=").and_then(|range| {
                    let (from, to) = range.split_once('-')?;
                    Some((from.parse().ok()?, to.parse().ok()))
                })
            }
            _ => {}
        }
    }
    let mut body = vec![0; length];
    stream.read_exact(&mut body).ok()?;
    Some(Request {
        authorization,
        method,
        path,
        range,
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

fn respond(mut stream: TcpStream, request: &Request, answer: Answer) {
    let _ = match answer {
        Answer::Xml(text) => write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/xml; charset=\"utf-8\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
            text.len()
        ),
        Answer::File(data, kind) => {
            let (from, to) = request.range.unwrap_or((0, None));
            let last = data.len().saturating_sub(1);
            let to = to.unwrap_or(last).min(last);
            let part = data.get(from..=to).unwrap_or_default();
            let _ = write!(
                stream,
                "HTTP/1.1 206 Partial Content\r\nContent-Type: {kind}\r\nContent-Range: bytes {from}-{to}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                data.len(),
                part.len()
            );
            stream.write_all(part)
        }
        Answer::Missing => {
            write!(
                stream,
                "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
        }
    };
}

/// A UPnP/DLNA media server with one folder "Albums" holding `tracks`
/// (title, WAV bytes). Returns its description URL.
pub fn media_server(name: &'static str, tracks: Vec<(&'static str, Vec<u8>)>) -> String {
    let base = serve(
        move |request, base| match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/description.xml") => Answer::Xml(format!(
                r#"<?xml version="1.0"?><root xmlns="urn:schemas-upnp-org:device-1-0"><device>
            <friendlyName>{name}</friendlyName><serviceList><service>
            <serviceType>urn:schemas-upnp-org:service:ContentDirectory:1</serviceType>
            <controlURL>/control</controlURL></service></serviceList></device></root>"#
            )),
            ("POST", "/control") => {
                let folder = request
                    .body
                    .split_once("<ObjectID>")
                    .and_then(|(_, rest)| rest.split_once("</ObjectID>"))
                    .map_or("", |(id, _)| id);
                let didl = if folder == "0" {
                    format!(
                        r#"<container id="albums" parentID="0" childCount="{}"><dc:title>Albums</dc:title><upnp:class>object.container</upnp:class></container>"#,
                        tracks.len()
                    )
                } else {
                    tracks
                    .iter()
                    .enumerate()
                    .map(|(index, (title, _))| {
                        format!(
                            r#"<item id="t{index}" parentID="albums"><dc:title>{title}</dc:title><upnp:artist>Test Band</upnp:artist><upnp:album>Test Album</upnp:album><upnp:originalTrackNumber>{}</upnp:originalTrackNumber><upnp:class>object.item.audioItem.musicTrack</upnp:class><res protocolInfo="http-get:*:audio/wav:*" duration="0:00:03.000">{base}/track{index}.wav</res></item>"#,
                            index + 1
                        )
                    })
                    .collect()
                };
                let count = if folder == "0" { 1 } else { tracks.len() };
                let result = format!(
                r#"<DIDL-Lite xmlns="urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:upnp="urn:schemas-upnp-org:metadata-1-0/upnp/">{didl}</DIDL-Lite>"#
            )
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
                Answer::Xml(format!(
                    r#"<?xml version="1.0"?><s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/"><s:Body><u:BrowseResponse xmlns:u="urn:schemas-upnp-org:service:ContentDirectory:1"><Result>{result}</Result><NumberReturned>{count}</NumberReturned><TotalMatches>{count}</TotalMatches></u:BrowseResponse></s:Body></s:Envelope>"#
                ))
            }
            ("GET", path) => path
                .strip_prefix("/track")
                .and_then(|rest| rest.strip_suffix(".wav"))
                .and_then(|index| index.parse::<usize>().ok())
                .and_then(|index| tracks.get(index))
                .map_or(Answer::Missing, |(_, data)| {
                    Answer::File(data.clone(), "audio/wav")
                }),
            _ => Answer::Missing,
        },
    );
    format!("{base}/description.xml")
}

/// A 16-bit stereo sine WAV of `seconds` at 44.1 kHz.
pub fn wav(seconds: f32) -> Vec<u8> {
    let rate = 44_100_u32;
    let frames = (rate as f32 * seconds) as u32;
    let bytes = frames * 4;
    let mut data = Vec::with_capacity(bytes as usize + 44);
    data.extend_from_slice(b"RIFF");
    data.extend_from_slice(&(bytes + 36).to_le_bytes());
    data.extend_from_slice(b"WAVEfmt \x10\x00\x00\x00\x01\x00\x02\x00");
    data.extend_from_slice(&rate.to_le_bytes());
    data.extend_from_slice(&(rate * 4).to_le_bytes());
    data.extend_from_slice(b"\x04\x00\x10\x00data");
    data.extend_from_slice(&bytes.to_le_bytes());
    for frame in 0..frames {
        let value =
            ((frame as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin() * 8_000.0) as i16;
        data.extend_from_slice(&value.to_le_bytes());
        data.extend_from_slice(&value.to_le_bytes());
    }
    data
}

/// Answers for internet services, by URL start. Tests register what a
/// service would say; anything else fails, so no test reaches the internet.
static WEB: std::sync::Mutex<Vec<(String, Vec<u8>)>> = std::sync::Mutex::new(Vec::new());

pub fn answer_web(url_start: &str, body: impl Into<Vec<u8>>) {
    WEB.lock()
        .unwrap()
        .push((url_start.to_owned(), body.into()));
}

thread_local! {
    static LIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Lets the calling test thread reach the real services. Only for tests
/// marked `#[ignore]` that are run by hand.
pub fn go_live() {
    LIVE.with(|live| live.set(true));
}

/// Whether the calling test thread may reach the real services.
pub fn live() -> bool {
    LIVE.with(std::cell::Cell::get)
}

pub fn web(url: &str) -> Result<Vec<u8>, String> {
    WEB.lock()
        .unwrap()
        .iter()
        .rev()
        .find(|(start, _)| url.starts_with(start.as_str()))
        .map(|(_, body)| body.clone())
        .ok_or_else(|| format!("The internet is off in tests: {url}"))
}
