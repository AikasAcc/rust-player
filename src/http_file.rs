//! A file on a media server, read over HTTP with range requests so the
//! player can seek in it. Used for tracks from UPnP/DLNA servers; internet
//! radio keeps its own reader.

use std::{
    io::{self, Read, Seek, SeekFrom},
    sync::Mutex,
    time::Duration,
};

type Body = Box<dyn Read + Send + Sync>;

pub struct HttpFile {
    url: String,
    agent: ureq::Agent,
    authorization: Option<String>,
    length: u64,
    position: u64,
    /// The open response and the position it continues at.
    body: Mutex<Option<(Body, u64)>>,
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(8)))
        .timeout_recv_response(Some(Duration::from_secs(15)))
        .build()
        .new_agent()
}

/// The total size from `Content-Range: bytes 0-0/1234`.
fn total(range: &str) -> Option<u64> {
    range.rsplit_once('/')?.1.trim().parse().ok()
}

impl HttpFile {
    /// Asks for the first byte to learn the size; fails when the server
    /// does not support range requests.
    pub fn open(url: &str) -> Result<Self, String> {
        let resolved = crate::jellyfin::resolve(url)?;

        let (agent, url, authorization) = match resolved {
            Some((target, auth)) => (crate::jellyfin::stream_agent(), target, Some(auth)),
            None => (agent(), url.to_owned(), None),
        };
        let mut request = agent.get(&url);
        if let Some(auth) = &authorization {
            request = request.header("Authorization", auth);
        }
        let response = request
            .header("Range", "bytes=0-0")
            .header("User-Agent", crate::musicbrainz::USER_AGENT)
            .call()
            .map_err(|error| format!("The media server did not answer: {error}"))?;
        let length = response
            .headers()
            .get("content-range")
            .and_then(|value| value.to_str().ok())
            .and_then(total)
            .filter(|_| response.status().as_u16() == 206)
            .ok_or("The media server cannot send parts of this file")?;
        Ok(Self {
            url,
            authorization,
            agent,
            length,
            position: 0,
            body: Mutex::new(None),
        })
    }

    fn connect(&self, from: u64) -> io::Result<Body> {
        let mut request = self.agent.get(&self.url);
        if let Some(auth) = &self.authorization {
            request = request.header("Authorization", auth);
        }
        let response = request
            .header("Range", &format!("bytes={from}-"))
            .header("User-Agent", crate::musicbrainz::USER_AGENT)
            .call()
            .map_err(io::Error::other)?;
        if from > 0 && response.status().as_u16() != 206 {
            return Err(io::Error::other("The media server ignored the range"));
        }
        Ok(Box::new(response.into_body().into_reader()))
    }
}

impl Read for HttpFile {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.position >= self.length || out.is_empty() {
            return Ok(0);
        }
        let position = self.position;
        let mut slot = self
            .body
            .lock()
            .map_err(|_| io::Error::other("reader poisoned"))?;
        let mut attempts = 0;
        loop {
            if slot.as_ref().is_none_or(|(_, at)| *at != position) {
                *slot = Some((self.connect(position)?, position));
            }
            let (body, at) = slot.as_mut().expect("just connected");
            match body.read(out) {
                Ok(0) if attempts < 2 => {
                    // The connection ended early; ask again from here.
                    attempts += 1;
                    *slot = None;
                }
                Ok(read) => {
                    *at += read as u64;
                    self.position += read as u64;
                    return Ok(read);
                }
                Err(_) if attempts < 2 => {
                    attempts += 1;
                    *slot = None;
                }
                Err(error) => return Err(error),
            }
        }
    }
}

impl Seek for HttpFile {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let target = match to {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::End(offset) => self.length.checked_add_signed(offset),
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset),
        }
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek before the start"))?;
        self.position = target;
        Ok(target)
    }
}

impl symphonia::core::io::MediaSource for HttpFile {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.length)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;

    /// A tiny server that answers range requests for `data`.
    fn serve(data: Vec<u8>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut request = Vec::new();
                let mut byte = [0];
                while !request.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                    request.push(byte[0]);
                }
                let text = String::from_utf8_lossy(&request).to_lowercase();
                let range = text
                    .lines()
                    .find_map(|line| line.strip_prefix("range: bytes="))
                    .unwrap_or("0-")
                    .to_owned();
                let (from, to) = range.split_once('-').unwrap();
                let from: usize = from.parse().unwrap();
                let to: usize = to.parse().unwrap_or(data.len() - 1).min(data.len() - 1);
                let body = &data[from..=to];
                let _ = write!(
                    stream,
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {from}-{to}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    data.len(),
                    body.len()
                );
                let _ = stream.write_all(body);
            }
        });
        format!("http://{address}/track.flac")
    }

    #[test]
    fn reads_and_seeks_through_range_requests() {
        let data: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        let mut file = HttpFile::open(&serve(data.clone())).unwrap();
        assert_eq!(
            symphonia::core::io::MediaSource::byte_len(&file),
            Some(100_000)
        );
        let mut start = [0u8; 10];
        file.read_exact(&mut start).unwrap();
        assert_eq!(start, data[..10]);
        file.seek(SeekFrom::Start(90_000)).unwrap();
        let mut rest = Vec::new();
        file.read_to_end(&mut rest).unwrap();
        assert_eq!(rest, data[90_000..]);
        file.seek(SeekFrom::End(-5)).unwrap();
        let mut tail = Vec::new();
        file.read_to_end(&mut tail).unwrap();
        assert_eq!(tail, data[99_995..]);
        assert_eq!(total("bytes 0-0/1234"), Some(1234));
    }
}
