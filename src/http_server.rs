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

/// This computer's address in the home network: the address other devices
/// there can reach. Prefers a private address on an adapter with a gateway,
/// so VPN and tunnel adapters (Tailscale, network accelerators that route
/// everything through 198.18.0.1, Hyper-V switches) are not shown. The
/// answer is kept for a few seconds because the settings ask every frame.
pub fn network_ip() -> Option<IpAddr> {
    use std::sync::Mutex;
    use std::time::Instant;
    static CACHE: Mutex<Option<(Instant, Option<IpAddr>)>> = Mutex::new(None);
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((when, ip)) = *cache
        && when.elapsed() < Duration::from_secs(5)
    {
        return ip;
    }
    let ip = choose_network_ip(&adapters(), routed_ip());
    *cache = Some((Instant::now(), ip));
    ip
}

/// The address a packet to the internet would leave from. Connecting a UDP
/// socket sends nothing; it only picks the interface.
fn routed_ip() -> Option<IpAddr> {
    let socket = std::net::UdpSocket::bind((std::net::Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket
        .connect((std::net::Ipv4Addr::new(192, 0, 2, 1), 9))
        .ok()?;
    let ip = socket.local_addr().ok()?.ip();
    (!ip.is_unspecified() && !ip.is_loopback()).then_some(ip)
}

/// One IPv4 address of a network adapter.
#[derive(Clone, Debug, PartialEq)]
struct AdapterAddress {
    ip: std::net::Ipv4Addr,
    /// The adapter has a default gateway: it leads to a real network.
    gateway: bool,
    /// A tunnel or virtual adapter (VPN, accelerator).
    tunnel: bool,
    metric: u32,
}

/// Picks the address other devices in the home network can reach, or the
/// routed address when no adapter looks like a home network.
fn choose_network_ip(adapters: &[AdapterAddress], routed: Option<IpAddr>) -> Option<IpAddr> {
    adapters
        .iter()
        .filter(|address| address.ip.is_private())
        .min_by_key(|address| {
            (
                !address.gateway,
                address.tunnel,
                routed != Some(IpAddr::V4(address.ip)),
                address.metric,
            )
        })
        .map(|address| IpAddr::V4(address.ip))
        .or(routed)
}

/// The IPv4 addresses of the adapters that are up.
#[cfg(windows)]
fn adapters() -> Vec<AdapterAddress> {
    use windows::Win32::{
        Foundation::{ERROR_BUFFER_OVERFLOW, NO_ERROR},
        NetworkManagement::{
            IpHelper::{
                GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
                GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses, IF_TYPE_PROP_VIRTUAL,
                IF_TYPE_SOFTWARE_LOOPBACK, IF_TYPE_TUNNEL, IP_ADAPTER_ADDRESSES_LH,
            },
            Ndis::IfOperStatusUp,
        },
        Networking::WinSock::{AF_INET, SOCKADDR_IN},
    };
    let flags = GAA_FLAG_INCLUDE_GATEWAYS
        | GAA_FLAG_SKIP_ANYCAST
        | GAA_FLAG_SKIP_MULTICAST
        | GAA_FLAG_SKIP_DNS_SERVER;
    // u64 keeps the buffer aligned for the structures written into it.
    let mut buffer: Vec<u64> = vec![0; 2048];
    let mut result = NO_ERROR.0;
    for _ in 0..3 {
        let mut size = (buffer.len() * 8) as u32;
        // SAFETY: the buffer is `size` bytes long and suitably aligned.
        result = unsafe {
            GetAdaptersAddresses(
                u32::from(AF_INET.0),
                flags,
                None,
                Some(buffer.as_mut_ptr().cast()),
                &mut size,
            )
        };
        if result != ERROR_BUFFER_OVERFLOW.0 {
            break;
        }
        buffer = vec![0; (size as usize).div_ceil(8)];
    }
    if result != NO_ERROR.0 {
        return Vec::new();
    }
    let mut found = Vec::new();
    let mut adapter = buffer.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
    // SAFETY: GetAdaptersAddresses filled the buffer with a linked list of
    // adapters and their addresses that lives as long as the buffer.
    unsafe {
        while let Some(current) = adapter.as_ref() {
            adapter = current.Next;
            if current.OperStatus != IfOperStatusUp || current.IfType == IF_TYPE_SOFTWARE_LOOPBACK {
                continue;
            }
            let tunnel = matches!(current.IfType, IF_TYPE_TUNNEL | IF_TYPE_PROP_VIRTUAL);
            let gateway = !current.FirstGatewayAddress.is_null();
            let mut unicast = current.FirstUnicastAddress;
            while let Some(address) = unicast.as_ref() {
                unicast = address.Next;
                let socket = address.Address.lpSockaddr;
                if socket.is_null() || (*socket).sa_family != AF_INET {
                    continue;
                }
                let socket = &*socket.cast::<SOCKADDR_IN>();
                found.push(AdapterAddress {
                    ip: std::net::Ipv4Addr::from(u32::from_be(socket.sin_addr.S_un.S_addr)),
                    gateway,
                    tunnel,
                    metric: current.Ipv4Metric,
                });
            }
        }
    }
    found
}

#[cfg(not(windows))]
fn adapters() -> Vec<AdapterAddress> {
    Vec::new()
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

    fn adapter(ip: &str, gateway: bool, tunnel: bool, metric: u32) -> AdapterAddress {
        AdapterAddress {
            ip: ip.parse().unwrap(),
            gateway,
            tunnel,
            metric,
        }
    }

    #[test]
    fn the_home_network_address_is_shown_instead_of_a_tunnel() {
        let ip = |text: &str| Some(text.parse::<IpAddr>().unwrap());
        // A network accelerator routes everything through 198.18.0.1; the
        // phone can only reach the Ethernet or Wi-Fi address.
        let adapters = [
            adapter("172.22.16.1", false, false, 15),
            adapter("192.168.9.232", true, false, 25),
            adapter("198.18.0.1", false, true, 1),
            adapter("192.168.9.128", true, false, 35),
            adapter("169.254.83.107", false, true, 5),
        ];
        assert_eq!(
            choose_network_ip(&adapters, ip("198.18.0.1")),
            ip("192.168.9.232")
        );
        // With two home-network adapters, the one the system routes through.
        assert_eq!(
            choose_network_ip(&adapters, ip("192.168.9.128")),
            ip("192.168.9.128")
        );
        // A private address of a VPN loses to the same kind without one.
        let vpn = [
            adapter("10.8.0.2", true, true, 1),
            adapter("192.168.1.20", true, false, 50),
        ];
        assert_eq!(choose_network_ip(&vpn, ip("10.8.0.2")), ip("192.168.1.20"));
        // Nothing that looks like a home network: keep the routed address.
        assert_eq!(
            choose_network_ip(&[adapter("100.70.1.2", true, true, 1)], ip("100.70.1.2")),
            ip("100.70.1.2")
        );
        assert_eq!(choose_network_ip(&[], None), None);
    }

    #[test]
    fn network_ip_is_never_a_tunnel_address_when_a_home_network_exists() {
        let found = adapters();
        let home = found
            .iter()
            .any(|a| a.gateway && !a.tunnel && a.ip.is_private());
        if let (true, Some(IpAddr::V4(ip))) = (home, network_ip()) {
            assert!(ip.is_private(), "{ip}");
        }
    }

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
