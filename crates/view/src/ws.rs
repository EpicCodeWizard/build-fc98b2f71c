//! As much of WebSocket (RFC 6455) as the control page needs: small whole messages from the page, none in pieces, and text back.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::http::Request;
use crate::lock;

/// Longer than a pasted text may be.
const MOST: usize = 16 << 10;

pub enum Got {
    Text(Vec<u8>),
    /// What the user did, or empty: they are there.
    Binary(Vec<u8>),
    /// Nothing whole yet.
    Nothing,
}

/// The connection ended, or the other side doesn't keep to the rules.
#[derive(Debug)]
pub struct Gone;

pub struct Socket {
    s: TcpStream,
    have: Vec<u8>,
    out: Out,
}

/// Its other direction, for another thread.
#[derive(Clone)]
pub struct Out(Arc<Mutex<TcpStream>>);

fn sha1(b: &[u8]) -> Option<[u8; 20]> {
    use windows::Win32::Security::Cryptography::{BCRYPT_SHA1_ALG_HANDLE, BCryptHash};
    let mut out = [0; 20];
    // SAFETY: reads and fills the slices it is given.
    unsafe { BCryptHash(BCRYPT_SHA1_ALG_HANDLE, None, b, &mut out) }.is_ok().then_some(out)
}

fn base64(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in b.chunks(3) {
        let n = c.iter().enumerate().fold(0u32, |n, (i, b)| n | (*b as u32) << (16 - 8 * i));
        (0..4).for_each(|i| s.push(if i <= c.len() { A[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' }));
    }
    s
}

fn answer_to(key: &str) -> Option<String> {
    Some(base64(&sha1(format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes())?))
}

pub fn wanted(r: &Request) -> bool {
    let has = |f: &str, w: &str| r.field(f).is_some_and(|v| v.split(',').any(|p| p.trim().eq_ignore_ascii_case(w)));
    r.method == "GET" && has("upgrade", "websocket") && has("connection", "upgrade") && r.field("sec-websocket-version") == Some("13")
}

/// Whoever may come in was decided before.
pub fn accept(mut s: TcpStream, r: &Request) -> Option<Socket> {
    let key = r.field("sec-websocket-key").filter(|k| k.len() == 24).and_then(answer_to)?;
    s.write_all(format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {key}\r\n\r\n").as_bytes()).ok()?;
    Socket::new(s)
}

impl Socket {
    fn new(s: TcpStream) -> Option<Socket> {
        let out = Out(Arc::new(Mutex::new(s.try_clone().ok()?)));
        Some(Socket { s, have: Vec::new(), out })
    }

    pub fn out(&self) -> Out {
        self.out.clone()
    }

    /// Waits up to `most`. Pings are answered here.
    pub fn next(&mut self, most: Duration) -> Result<Got, Gone> {
        let end = Instant::now() + most;
        loop {
            if let Some((op, body)) = self.whole()? {
                match op {
                    1 => return Ok(Got::Text(body)),
                    2 => return Ok(Got::Binary(body)),
                    8 => return Err(Gone),
                    9 => self.out.send(10, &body)?,
                    10 => {}
                    _ => return Err(Gone),
                }
                continue;
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(Got::Nothing);
            }
            self.s.set_read_timeout(Some(left.max(Duration::from_millis(1)))).map_err(|_| Gone)?;
            let mut b = [0; 4096];
            match self.s.read(&mut b) {
                Ok(0) => return Err(Gone),
                Ok(n) => self.have.extend_from_slice(&b[..n]),
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => return Ok(Got::Nothing),
                Err(_) => return Err(Gone),
            }
        }
    }

    fn whole(&mut self) -> Result<Option<(u8, Vec<u8>)>, Gone> {
        let h = &self.have;
        if h.len() < 2 {
            return Ok(None);
        }
        // whole, without extensions, and masked, as a browser sends it
        if h[0] & 0xf0 != 0x80 || h[1] & 0x80 == 0 {
            return Err(Gone);
        }
        let (n, at) = match h[1] & 0x7f {
            126 if h.len() < 4 => return Ok(None),
            126 => (u16::from_be_bytes([h[2], h[3]]) as usize, 4),
            127 => return Err(Gone),
            n => (n as usize, 2),
        };
        if n > MOST || h[0] & 8 != 0 && n > 125 {
            return Err(Gone);
        }
        if h.len() < at + 4 + n {
            return Ok(None);
        }
        let (op, key) = (h[0] & 15, [h[at], h[at + 1], h[at + 2], h[at + 3]]);
        let body = h[at + 4..at + 4 + n].iter().enumerate().map(|(i, b)| b ^ key[i % 4]).collect();
        self.have.drain(..at + 4 + n);
        Ok(Some((op, body)))
    }

}

impl Out {
    pub fn say(&self, v: &serde_json::Value) -> Result<(), Gone> {
        self.send(1, v.to_string().as_bytes())
    }

    /// The last word, and the end. Closed at once, Windows would throw the word away with whatever the page had sent that nobody
    /// read, and a page always has just sent something. So what still comes is read and dropped until the page closes, too.
    /// Only after the [`Socket`] is gone.
    pub fn end(&self, v: &serde_json::Value) {
        // it gets no longer than that, however much it sends
        let until = Instant::now() + Duration::from_secs(1);
        // 8: the end
        if self.say(v).and_then(|()| self.send(8, &[])).is_err() {
            return;
        }
        let mut s = lock(&self.0);
        let _ = s.shutdown(Shutdown::Write);
        let mut b = [0; 4096];
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() || s.set_read_timeout(Some(left.max(Duration::from_millis(1)))).is_err() || !matches!(s.read(&mut b), Ok(1..)) {
                return;
            }
        }
    }

    fn send(&self, op: u8, b: &[u8]) -> Result<(), Gone> {
        let mut f = vec![0x80 | op];
        match b.len() {
            n if n < 126 => f.push(n as u8),
            n => {
                f.push(126);
                f.extend_from_slice(&u16::try_from(n).map_err(|_| Gone)?.to_be_bytes());
            }
        }
        f.extend_from_slice(b);
        lock(&self.0).write_all(&f).map_err(|_| Gone)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_of_the_standard() {
        assert_eq!(answer_to("dGhlIHNhbXBsZSBub25jZQ==").as_deref(), Some("s3pPLMBiTxaQ9kYGzzhZRbK+xOo="));
        assert_eq!([&b""[..], b"f", b"fo", b"foo", b"foob"].map(base64), ["", "Zg==", "Zm8=", "Zm9v", "Zm9vYg=="]);
    }

    fn socket() -> (TcpStream, Socket) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let a = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        (a, Socket::new(l.accept().unwrap().0).unwrap())
    }

    fn frame(first: u8, b: &[u8]) -> Vec<u8> {
        let mut f = vec![first];
        if b.len() < 126 {
            f.push(0x80 | b.len() as u8);
        } else {
            f.push(0x80 | 126);
            f.extend((b.len() as u16).to_be_bytes());
        }
        f.extend([1, 2, 3, 4]);
        f.extend(b.iter().enumerate().map(|(i, b)| b ^ [1, 2, 3, 4][i % 4]));
        f
    }

    #[test]
    fn messages_come_whole_and_in_order_however_they_are_cut() {
        let (mut a, mut s) = socket();
        let long = vec![7; 3000];
        let all: Vec<u8> = [frame(0x81, b"hi"), frame(0x89, b"p"), frame(0x82, &long)].concat();
        let t = std::thread::spawn(move || {
            for c in all.chunks(700) {
                a.write_all(c).unwrap();
                std::thread::sleep(Duration::from_millis(5));
            }
            let mut pong = [0; 3];
            a.read_exact(&mut pong).unwrap();
            pong
        });
        let mut next = || loop {
            match s.next(Duration::from_secs(5)).unwrap() {
                Got::Nothing => {}
                Got::Text(b) | Got::Binary(b) => return b,
            }
        };
        assert_eq!((next(), next()), (b"hi".to_vec(), long));
        assert_eq!(t.join().unwrap(), [0x8a, 1, b'p']);
    }

    #[test]
    fn the_last_word_arrives_though_nobody_reads_the_page_any_more() {
        for _ in 0..20 {
            let (mut a, s) = socket();
            a.write_all(&frame(0x82, b"")).unwrap();
            let out = s.out();
            drop(s);
            let t = std::thread::spawn(move || out.end(&serde_json::json!("why")));
            std::thread::sleep(Duration::from_millis(5));
            // it goes on for a moment, as a page does
            a.write_all(&frame(0x82, b"")).unwrap();
            let mut got = Vec::new();
            a.read_to_end(&mut got).unwrap();
            assert_eq!(got, [&[0x81, 5][..], b"\"why\"", &[0x88, 0]].concat());
            drop(a);
            t.join().unwrap();
        }
    }

    #[test]
    fn what_no_browser_sends_ends_it() {
        let unmasked = vec![0x81, 1, b'a'];
        let long = [vec![0x82, 0xff], vec![0; 12]].concat();
        for bad in [unmasked, long, frame(0x01, b"a"), frame(0xc1, b"a"), frame(0x83, b"a"), frame(0x88, b""), frame(0x82, &vec![0; MOST + 1])] {
            let (mut a, mut s) = socket();
            a.write_all(&bad).unwrap();
            assert!(s.next(Duration::from_secs(5)).is_err(), "{:?}", &bad[..2]);
        }
    }
}
