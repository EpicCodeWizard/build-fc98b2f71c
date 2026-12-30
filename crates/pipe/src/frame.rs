//! Length-prefixed JSON on a [`Pipe`].

use std::sync::Arc;
use std::time::Duration;

use proto::wire::MAX_MESSAGE;
use serde::{Serialize, de::DeserializeOwned};

use crate::win::{Event, IoError, Pipe};

const KEEP: usize = 64 << 10;

pub struct Reader {
    pipe: Arc<Pipe>,
    ev: Event,
    buf: Vec<u8>,
    start: usize,
    end: usize,
    max: u32,
}

/// The first whole message in `b`: its body and the bytes used. None: more bytes are needed.
fn split(b: &[u8], max: u32) -> Result<Option<(std::ops::Range<usize>, usize)>, IoError> {
    let Some(head) = b.first_chunk::<4>() else { return Ok(None) };
    let len = u32::from_le_bytes(*head);
    if len == 0 || len > max {
        return Err(IoError::Os(format!("a {len}-byte message")));
    }
    let all = 4 + len as usize;
    Ok((b.len() >= all).then_some((4..all, all)))
}

impl Reader {
    pub fn new(pipe: Arc<Pipe>) -> Result<Reader, String> {
        Ok(Reader { pipe, ev: Event::new()?, buf: vec![0; KEEP], start: 0, end: 0, max: MAX_MESSAGE })
    }

    /// Refuses messages longer than `max` bytes.
    pub fn limit(mut self, max: u32) -> Reader {
        self.max = max;
        self
    }

    /// The next message. `timeout` counts from each piece that arrives.
    pub fn next<T: DeserializeOwned>(&mut self, timeout: Option<Duration>) -> Result<T, IoError> {
        loop {
            if let Some((body, used)) = split(&self.buf[self.start..self.end], self.max)? {
                let body = self.start + body.start..self.start + body.end;
                let r = serde_json::from_slice(&self.buf[body]).map_err(|e| IoError::Os(format!("an unreadable message: {e}")));
                self.start += used;
                if self.start == self.end {
                    (self.start, self.end) = (0, 0);
                    if self.buf.len() > KEEP {
                        self.buf = vec![0; KEEP];
                    }
                }
                return r;
            }
            if self.start > 0 {
                self.buf.copy_within(self.start..self.end, 0);
                (self.start, self.end) = (0, self.end - self.start);
            }
            if self.end == self.buf.len() {
                // grows with what really arrived, not with what the header claims
                self.buf.resize(self.buf.len() * 2, 0);
            }
            self.end += self.pipe.read(&self.ev, &mut self.buf[self.end..], timeout)?;
        }
    }
}

pub struct Writer {
    pipe: Arc<Pipe>,
    ev: Event,
    buf: Vec<u8>,
}

/// A peer that stops reading for this long is gone.
const STUCK: Duration = Duration::from_secs(10);

impl Writer {
    pub fn new(pipe: Arc<Pipe>) -> Result<Writer, String> {
        Ok(Writer { pipe, ev: Event::new()?, buf: Vec::with_capacity(4096) })
    }

    /// `Os` without a byte sent when the message is too large; any other error ends the pipe.
    pub fn send(&mut self, m: &impl Serialize) -> Result<(), IoError> {
        self.buf.clear();
        self.buf.extend_from_slice(&[0; 4]);
        serde_json::to_writer(&mut self.buf, m).map_err(|e| IoError::Os(e.to_string()))?;
        let len = self.buf.len() - 4;
        if len > MAX_MESSAGE as usize {
            self.buf = Vec::new();
            return Err(IoError::Os("the message is too large".into()));
        }
        self.buf[..4].copy_from_slice(&(len as u32).to_le_bytes());
        let r = self.pipe.write_all(&self.ev, &self.buf, Some(STUCK));
        if self.buf.capacity() > KEEP * 4 {
            self.buf = Vec::new();
        }
        if r.is_err() {
            // half a message may be out: nothing after it would make sense
            self.pipe.close();
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_handles_partial_joined_and_bad_input() {
        let mut two = vec![2, 0, 0, 0, b'{', b'}', 3, 0, 0, 0, b'"', b'a', b'"'];
        assert_eq!(split(&two, 99).unwrap(), Some((4..6, 6)));
        assert_eq!(split(&two[6..], 99).unwrap(), Some((4..7, 7)));
        for n in 0..6 {
            assert_eq!(split(&two[..n], 99).unwrap(), None);
        }
        two[3] = 0xff;
        assert!(split(&two, 99).is_err());
        assert!(split(&[9, 0, 0, 0], 8).is_err());
        assert!(split(&[0, 0, 0, 0], 99).is_err());
    }
}
