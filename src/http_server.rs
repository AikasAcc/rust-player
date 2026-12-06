//! The small HTTP server under the remote control and the UPnP devices:
//! one request per connection, a cap on open connections, and answers only
//! to addresses this computer or, if allowed, the local network uses.

use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

const MAX_HEAD: usize = 16 * 1024;
const MAX_CONNECTIONS: usize = 16;

/// Whether a request from `ip` is answered.
pub fn allowed(ip: IpAddr, local_network: bool) -> bool {
    let ip = match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
        ip => ip,
    };
    if ip.is_loopback() {
        return true;
    }
    if !local_network {
        return false;
    }
    match ip {
        IpAddr::V4(v4) => v4.is_private() || v4.is_link_local(),
        // Unique local (fc00::/7) and link-local (fe80::/10) addresses.
        IpAddr::V6(v6) => {
            let first = v6.segments()[0];
            first & 0xfe00 == 0xfc00 || first & 0xffc0 == 0xfe80
        }
    }
}

/// This computer's address in the local network. Connecting a UDP socket
/// sends nothing; it only picks the interface a packet would leave from.
pub fn network_ip() -> Option<IpAddr> {
    let socket = std::net::UdpSocket::bind((std::net::Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket
        .connect((std::net::Ipv4Addr::new(192, 0, 2, 1), 9))
        .ok()?;
    let ip = socket.local_addr().ok()?.ip();
    (!ip.is_unspecified() && !ip.is_loopback()).then_some(ip)
}

pub struct Request {
    pub method: String,
    pub path: String,
    pub query: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// The address the client reached, for links back to this server.
    pub local: SocketAddr,
    pub peer: SocketAddr,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    pub fn cookie(&self, name: &str) -> Option<&str> {
        self.header("cookie")?.split(';').find_map(|pair| {
            let (key, value) = pair.trim().split_once('=')?;
            (key == name).then_some(value)
        })
    }

    pub fn query(&self, name: &str) -> Option<String> {
        url::form_urlencoded::parse(self.query.as_bytes())
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    }
}

fn read_request(stream: &mut TcpStream, max_body: usize) -> Option<Request> {
    let mut data = Vec::new();
    let mut buffer = [0; 2048];
    let head_end = loop {
        if let Some(end) = data.windows(4).position(|window| window == b"\r\n\r\n") {
            break end;
        }
        if data.len() > MAX_HEAD {
            return None;
        }
        let read = stream.read(&mut buffer).ok()?;
        if read == 0 {
            return None;
        }
        data.extend_from_slice(&buffer[..read]);
    };
    let head = std::str::from_utf8(&data[..head_end]).ok()?;
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, target) = (first.next()?.to_owned(), first.next()?);
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| {
            let (key, value) = line.split_once(':')?;
            Some((key.trim().to_owned(), value.trim().to_owned()))
        })
        .collect();
    let length: usize = headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
        .map_or(Some(0), |(_, value)| value.parse().ok())?;
    if length > max_body {
        return None;
    }
    let mut body = data[head_end + 4..].to_vec();
    while body.len() < length {
        let read = stream.read(&mut buffer).ok()?;
        if read == 0 {
            return None;
        }
        body.extend_from_slice(&buffer[..read]);
    }
    body.truncate(length);
    Some(Request {
        method,
        path: path.to_owned(),
        query: query.to_owned(),
        headers,
        body,
        local: stream.local_addr().ok()?,
        peer: stream.peer_addr().ok()?,
    })
}

pub struct Response {
    pub status: u16,
    pub content_type: &'static str,
    pub headers: Vec<String>,
    pub body: Vec<u8>,
    /// Sent after `body`: this many bytes of the file from its position.
    pub file: Option<(File, u64)>,
}

impl Response {
    pub fn new(status: u16, content_type: &'static str, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            content_type,
            headers: Vec::new(),
            body: body.into(),
            file: None,
        }
    }

    pub fn json(status: u16, value: &serde_json::Value) -> Self {
        Self::new(status, "application/json", value.to_string())
    }

    pub fn error(status: u16, message: &str) -> Self {
        Self::json(status, &serde_json::json!({ "error": message }))
    }

    pub fn header(mut self, header: impl Into<String>) -> Self {
        self.headers.push(header.into());
        self
    }

    /// A file, or the part a `Range: bytes=a-b` header asks for.
    pub fn file(mut file: File, content_type: &'static str, range: Option<&str>) -> Self {
        let Ok(size) = file.metadata().map(|metadata| metadata.len()) else {
            return Self::new(404, "text/plain", "Not found");
        };
        let mut response = Self::new(200, content_type, Vec::new()).header("Accept-Ranges: bytes");
        let (start, length) = match range.map(|range| byte_range(range, size)) {
            None => (0, size),
            Some(Some((start, end))) => {
                response.status = 206;
                response
                    .headers
                    .push(format!("Content-Range: bytes {start}-{end}/{size}"));
                (start, end - start + 1)
            }
            Some(None) => {
                return Self::new(416, "text/plain", "")
                    .header(format!("Content-Range: bytes */{size}"));
            }
        };
        if file.seek(SeekFrom::Start(start)).is_err() {
            return Self::new(404, "text/plain", "Not found");
        }
        response.file = Some((file, length));
        response
    }

    fn length(&self) -> u64 {
        self.body.len() as u64 + self.file.as_ref().map_or(0, |(_, length)| *length)
    }
}

/// The first and last byte of `bytes=a-b`, `bytes=a-` or `bytes=-n` within
/// `size`; `None` if it does not fit.
pub fn byte_range(range: &str, size: u64) -> Option<(u64, u64)> {
    let spec = range
        .trim()
        .strip_prefix("bytes=")?
        .split(',')
        .next()?
        .trim();
    let (start, end) = spec.split_once('-')?;
    let (start, end) = match (start.trim(), end.trim()) {
        ("", suffix) => {
            let suffix: u64 = suffix.parse().ok()?;
            (size.checked_sub(suffix.min(size))?, size.checked_sub(1)?)
        }
        (start, "") => (start.parse().ok()?, size.checked_sub(1)?),
        (start, end) => (
            start.parse().ok()?,
            end.parse::<u64>().ok()?.min(size.checked_sub(1)?),
        ),
    };
    (start <= end && end < size).then_some((start, end))
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        206 => "Partial Content",
        303 => "See Other",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        412 => "Precondition Failed",
        416 => "Range Not Satisfiable",
        500 => "Internal Server Error",
        _ => "Service Unavailable",
    }
}

fn write_response(stream: &mut TcpStream, response: Response, head_only: bool) {
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n",
        response.status,
        reason(response.status),
        response.content_type,
        response.length()
    );
    for header in &response.headers {
        head.push_str(header);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    if stream.write_all(head.as_bytes()).is_err() || head_only {
        return;
    }
    let _ = stream.write_all(&response.body);
    if let Some((file, length)) = response.file {
        let _ = std::io::copy(&mut file.take(length), stream);
    }
    let _ = stream.flush();
}

/// Counts an open connection until it is dropped.
struct Active(Arc<AtomicUsize>);

impl Drop for Active {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

pub type Handler = dyn Fn(&Request) -> Response + Send + Sync;

/// Answers connections on `listener` until `stop` is set and one more
/// connection arrives. Bodies larger than `max_body` are refused.
pub fn serve(
    listener: TcpListener,
    local_network: bool,
    max_body: usize,
    stop: &AtomicBool,
    handler: Arc<Handler>,
) {
    let active = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming() {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        let Ok(mut stream) = stream else {
            continue;
        };
        let allowed = stream
            .peer_addr()
            .is_ok_and(|peer| allowed(peer.ip(), local_network));
        if !allowed || active.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
            if allowed {
                active.fetch_sub(1, Ordering::SeqCst);
            }
            let _ = stream.shutdown(Shutdown::Both);
            continue;
        }
        let guard = Active(active.clone());
        let handler = handler.clone();
        let _ = std::thread::Builder::new()
            .name("http request".into())
            .spawn(move || {
                let _guard = guard;
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                // Long enough for a slow player to take a large file.
                let _ = stream.set_write_timeout(Some(Duration::from_secs(60)));
                let (response, head_only) = match read_request(&mut stream, max_body) {
                    Some(request) => (handler(&request), request.method == "HEAD"),
                    None => (Response::error(400, "Bad request"), false),
                };
                write_response(&mut stream, response, head_only);
                let _ = stream.shutdown(Shutdown::Both);
            });
    }
}

/// Wakes a blocking `serve` so it sees its stop flag.
pub fn wake(port: u16) {
    let local = SocketAddr::new(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), port);
    let _ = TcpStream::connect_timeout(&local, Duration::from_millis(500));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_addresses_are_answered() {
        let ip = |text: &str| text.parse::<IpAddr>().unwrap();
        assert!(allowed(ip("127.0.0.1"), false));
        assert!(allowed(ip("::1"), false));
        assert!(!allowed(ip("192.168.1.20"), false));
        for local in [
            "192.168.1.20",
            "10.0.0.5",
            "172.16.3.4",
            "169.254.1.1",
            "fd12::1",
            "fe80::1",
            "::ffff:192.168.0.2",
        ] {
            assert!(allowed(ip(local), true), "{local}");
        }
        for public in ["8.8.8.8", "172.32.0.1", "2001:db8::1", "::ffff:8.8.8.8"] {
            assert!(!allowed(ip(public), true), "{public}");
        }
    }

    #[test]
    fn byte_ranges() {
        assert_eq!(byte_range("bytes=0-", 100), Some((0, 99)));
        assert_eq!(byte_range("bytes=10-19", 100), Some((10, 19)));
        assert_eq!(byte_range("bytes=90-500", 100), Some((90, 99)));
        assert_eq!(byte_range("bytes=-10", 100), Some((90, 99)));
        assert_eq!(byte_range("bytes=-500", 100), Some((0, 99)));
        assert_eq!(byte_range("bytes=100-", 100), None);
        assert_eq!(byte_range("bytes=20-10", 100), None);
        assert_eq!(byte_range("bytes=0-", 0), None);
        assert_eq!(byte_range("items=0-1", 100), None);
    }
}
