//! The messages between the player and a plugin host process: a tag byte,
//! a little-endian length and the payload.

use std::io::{self, Read, Write};

/// The largest message either side accepts. Plugin states and audio blocks
/// stay far below it.
const MAX_MESSAGE: usize = 64 << 20;

// Player → host.
pub const OPEN: u8 = 1;
pub const ACTIVATE: u8 = 2;
pub const PROCESS: u8 = 3;
pub const RESET: u8 = 4;
pub const EDIT: u8 = 5;

// Host → player.
pub const OPENED: u8 = 10;
pub const ACTIVATED: u8 = 11;
pub const AUDIO: u8 = 12;
pub const ERROR: u8 = 13;
/// The plugin's saved state, sent whenever it changed.
pub const STATE: u8 = 14;
pub const EDITOR_CLOSED: u8 = 15;
/// A problem that answers no request, such as an editor that would not open.
pub const NOTICE: u8 = 16;

pub fn send(out: &mut impl Write, tag: u8, payload: &[u8]) -> io::Result<()> {
    let length = u32::try_from(payload.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "message too large"))?;
    let mut head = [0; 5];
    head[0] = tag;
    head[1..].copy_from_slice(&length.to_le_bytes());
    out.write_all(&head)?;
    out.write_all(payload)?;
    out.flush()
}

pub fn receive(input: &mut impl Read) -> io::Result<(u8, Vec<u8>)> {
    let mut head = [0; 5];
    input.read_exact(&mut head)?;
    let length = u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if length > MAX_MESSAGE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "message too large",
        ));
    }
    let mut payload = vec![0; length];
    input.read_exact(&mut payload)?;
    Ok((head[0], payload))
}

#[derive(Default)]
pub struct Writer(pub Vec<u8>);

impl Writer {
    pub fn u32(mut self, value: u32) -> Self {
        self.0.extend_from_slice(&value.to_le_bytes());
        self
    }

    pub fn bytes(self, value: &[u8]) -> Self {
        let mut this = self.u32(value.len() as u32);
        this.0.extend_from_slice(value);
        this
    }

    pub fn str(self, value: &str) -> Self {
        self.bytes(value.as_bytes())
    }

    pub fn samples(mut self, value: &[f32]) -> Self {
        self.0.reserve(value.len() * 4);
        for sample in value {
            self.0.extend_from_slice(&sample.to_le_bytes());
        }
        self
    }
}

pub struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    pub fn u32(&mut self) -> Option<u32> {
        let (head, rest) = self.0.split_first_chunk::<4>()?;
        self.0 = rest;
        Some(u32::from_le_bytes(*head))
    }

    pub fn bytes(&mut self) -> Option<&'a [u8]> {
        let length = self.u32()? as usize;
        if length > self.0.len() {
            return None;
        }
        let (value, rest) = self.0.split_at(length);
        self.0 = rest;
        Some(value)
    }

    pub fn str(&mut self) -> Option<String> {
        String::from_utf8(self.bytes()?.to_vec()).ok()
    }

    /// The rest of the payload as samples.
    pub fn samples(self, into: &mut [f32]) -> bool {
        if self.0.len() != into.len() * 4 {
            return false;
        }
        let (words, _) = self.0.as_chunks::<4>();
        for (sample, bytes) in into.iter_mut().zip(words) {
            *sample = f32::from_le_bytes(*bytes);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_survive_the_pipe() {
        let mut pipe = Vec::new();
        let payload = Writer::default()
            .str("plugin.clap")
            .bytes(&[1, 2, 3])
            .u32(48_000)
            .samples(&[0.5, -1.0])
            .0;
        send(&mut pipe, OPEN, &payload).unwrap();
        let (tag, payload) = receive(&mut pipe.as_slice()).unwrap();
        assert_eq!(tag, OPEN);
        let mut reader = Reader(&payload);
        assert_eq!(reader.str().as_deref(), Some("plugin.clap"));
        assert_eq!(reader.bytes(), Some(&[1, 2, 3][..]));
        assert_eq!(reader.u32(), Some(48_000));
        let mut samples = [0.0; 2];
        assert!(reader.samples(&mut samples));
        assert_eq!(samples, [0.5, -1.0]);
    }

    #[test]
    fn short_or_oversized_messages_are_refused() {
        assert!(Reader(&[5, 0, 0, 0, 1]).bytes().is_none());
        let mut pipe = vec![PROCESS];
        pipe.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(receive(&mut pipe.as_slice()).is_err());
    }
}
