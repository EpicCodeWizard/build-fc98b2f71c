//! As much of HTTP/1.1 as one page needs: a request without a body, and one answer per connection. Everything else is refused.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

const MOST: usize = 16 << 10;
const FIELDS: usize = 64;

#[derive(Debug, Default, PartialEq)]
pub struct Request {
    pub method: String,
    /// Without the query.
    pub path: String,
    pub query: String,
    /// Names in lower case.
    fields: Vec<(String, String)>,
}

impl Request {
    /// None: missing, or there more than once.
    pub fn field(&self, name: &str) -> Option<&str> {
        let mut all = self.fields.iter().filter(|f| f.0 == name);
        let one = all.next()?;
        all.next().is_none().then_some(one.1.as_str())
    }

    pub fn has(&self, name: &str) -> bool {
        self.fields.iter().any(|f| f.0 == name)
    }

    pub fn cookie(&self, name: &str) -> Option<&str> {
        self.fields.iter().filter(|f| f.0 == "cookie").flat_map(|f| f.1.split(';')).find_map(|c| c.trim().strip_prefix(name)?.strip_prefix('='))
    }
}

/// Text that a page has put into a field with `encodeURIComponent`, as none of our requests has a body.
pub fn plain(coded: &str) -> Option<String> {
    let mut out = Vec::with_capacity(coded.len());
    let mut b = coded.bytes();
    while let Some(c) = b.next() {
        out.push(if c == b'%' {
            let mut digit = || (b.next()? as char).to_digit(16);
            (digit()? * 16 + digit()?) as u8
        } else {
            c
        });
    }
    String::from_utf8(out).ok()
}

/// None: not one of ours.
pub fn parse(head: &[u8]) -> Option<Request> {
    let mut lines = std::str::from_utf8(head).ok()?.strip_suffix("\r\n\r\n")?.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, target, version) = (first.next()?, first.next()?, first.next()?);
    let plain = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_graphic());
    if first.next().is_some() || version != "HTTP/1.1" || !target.starts_with('/') || !plain(target) || !method.bytes().all(|b| b.is_ascii_uppercase()) {
        return None;
    }
    let mut fields = Vec::new();
    for l in lines {
        let (n, v) = l.split_once(':')?;
        if fields.len() == FIELDS || !plain(n) || v.contains(|c: char| c.is_control() && c != '\t') {
            return None;
        }
        fields.push((n.to_ascii_lowercase(), v.trim().to_owned()));
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let r = Request { method: method.into(), path: path.into(), query: query.into(), fields };
    // none of our requests has a body
    let body = r.has("transfer-encoding") || r.has("content-length") && r.field("content-length") != Some("0");
    (!body).then_some(r)
}

/// Whoever sends it slowly has `most` for all of it.
pub fn read(s: &mut TcpStream, most: Duration) -> Option<Request> {
    let end = Instant::now() + most;
    let (mut head, mut b) = (Vec::new(), [0; 2048]);
    loop {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() || head.len() > MOST {
            return None;
        }
        s.set_read_timeout(Some(left)).ok()?;
        match s.read(&mut b).ok()? {
            0 => return None,
            n => head.extend_from_slice(&b[..n]),
        }
        if let Some(i) = head.windows(4).position(|w| w == b"\r\n\r\n") {
            return parse(&head[..i + 4]);
        }
    }
}

/// On every answer. Nothing may be loaded from anywhere else, no other page may frame, read or embed this one, and no text
/// can become a script.
const ALWAYS: &str = "Connection: close\r\n\
Cache-Control: no-store\r\n\
Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'; require-trusted-types-for 'script'; trusted-types 'none'\r\n\
X-Frame-Options: DENY\r\n\
X-Content-Type-Options: nosniff\r\n\
Referrer-Policy: no-referrer\r\n\
Cross-Origin-Opener-Policy: same-origin\r\n\
Cross-Origin-Resource-Policy: same-origin\r\n";

/// `length` None: until the connection closes.
pub fn head(s: &mut TcpStream, status: &str, kind: &str, length: Option<usize>, more: &str) -> std::io::Result<()> {
    let length = length.map(|n| format!("Content-Length: {n}\r\n")).unwrap_or_default();
    s.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\n{length}{ALWAYS}{more}\r\n").as_bytes())
}

pub fn answer(s: &mut TcpStream, status: &str, kind: &str, body: &[u8], more: &str) -> std::io::Result<()> {
    head(s, status, kind, Some(body.len()), more)?;
    s.write_all(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_from_a_field() {
        assert_eq!(plain("Not%20that%20one%2C%20%C3%BC%25").as_deref(), Some("Not that one, \u{fc}%"));
        for bad in ["%", "%4", "%zz", "%ff", "%C3"] {
            assert_eq!(plain(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_request() {
        let r = parse(b"GET /a/open?k=1 HTTP/1.1\r\nHost: 127.0.0.1:5\r\nCookie: x=1; key=ab=\r\ncookie: other=2\r\n\r\n").unwrap();
        assert_eq!((r.method.as_str(), r.path.as_str(), r.query.as_str()), ("GET", "/a/open", "k=1"));
        assert_eq!((r.field("host"), r.cookie("key"), r.cookie("other"), r.cookie("ke")), (Some("127.0.0.1:5"), Some("ab="), Some("2"), None));
        assert_eq!(parse(b"GET / HTTP/1.1\r\nHost: a\r\nhost: b\r\n\r\n").unwrap().field("host"), None, "twice is none");
    }

    #[test]
    fn what_is_refused() {
        for bad in [
            "GET / HTTP/1.0\r\n\r\n",
            "GET http://127.0.0.1/ HTTP/1.1\r\n\r\n",
            "GET /a b HTTP/1.1\r\n\r\n",
            "get / HTTP/1.1\r\n\r\n",
            "GET / HTTP/1.1\r\nHost : a\r\n\r\n",
            "GET / HTTP/1.1\r\n folded\r\n\r\n",
            "GET / HTTP/1.1\r\nA: b\nC: d\r\n\r\n",
            "POST / HTTP/1.1\r\nContent-Length: 3\r\n\r\n",
            "POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n",
            "POST / HTTP/1.1\r\nContent-Length: 0\r\nContent-Length: 5\r\n\r\n",
            "GET /\u{e4} HTTP/1.1\r\n\r\n",
            "\r\n\r\n",
            "",
        ] {
            assert_eq!(parse(bad.as_bytes()), None, "{bad:?}");
        }
        let many = format!("GET / HTTP/1.1\r\n{}\r\n", "a: b\r\n".repeat(FIELDS + 1));
        assert_eq!(parse(many.as_bytes()), None);
        assert_eq!(parse(b"GET / HTTP/1.1\r\nA: \xff\r\n\r\n"), None);
    }
}
