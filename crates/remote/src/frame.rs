//! The messages of the relay's protocol, version 1: one type byte, an 8-byte number, the content.

/// Largest message in either direction.
pub const MESSAGE: usize = 72 << 10;
const HEAD: usize = 9;

/// From the relay.
#[derive(Debug, PartialEq, Eq)]
pub enum In<'a> {
    Open(Vec<(&'a str, &'a str)>),
    Body(&'a [u8]),
    End,
    Cancel,
    Credit(u32),
    Hello(Hello),
    Done(u8),
}

/// What the relay said it takes, held to what this PC would ever send or keep.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hello {
    pub protocol: u32,
    pub window: usize,
    pub piece: usize,
    pub request: usize,
    pub answer: usize,
    pub calls: usize,
    pub seconds: u64,
}

impl Default for Hello {
    fn default() -> Hello {
        Hello { protocol: 0, window: 256 << 10, piece: 64 << 10, request: 1 << 20, answer: 4 << 20, calls: 8, seconds: 245 }
    }
}

/// `name: value` lines. None: something doesn't fit the form.
fn lines(b: &[u8]) -> Option<Vec<(&str, &str)>> {
    let s = std::str::from_utf8(b).ok()?;
    if s.is_empty() {
        return Some(Vec::new());
    }
    s.strip_suffix('\n')?
        .split('\n')
        .map(|l| l.split_once(": ").filter(|(n, v)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') && v.bytes().all(|b| (0x20..0x7f).contains(&b))))
        .collect()
}

fn hello(b: &[u8]) -> Option<Hello> {
    let (most, mut h) = (Hello::default(), Hello::default());
    for (n, v) in lines(b)? {
        let Ok(v) = v.parse::<u64>() else { continue };
        let at = |low: usize, high: usize| (v.min(high as u64) as usize).max(low);
        match n {
            "protocol" => h.protocol = u32::try_from(v).ok()?,
            "window" => h.window = at(1 << 10, 4 << 20),
            "piece-max" => h.piece = at(1 << 10, most.piece),
            "request-max" => h.request = at(1 << 10, most.request),
            "answer-max" => h.answer = at(1 << 10, most.answer),
            "calls" => h.calls = at(1, most.calls),
            "call-seconds" => h.seconds = v.clamp(10, most.seconds),
            _ => {}
        }
    }
    Some(h)
}

/// Ok(None): a type this version doesn't know, to be ignored. Err: not a message at all.
pub fn read(m: &[u8]) -> Result<Option<(u64, In<'_>)>, &'static str> {
    if m.len() < HEAD || m.len() > MESSAGE {
        return Err("a message of the wrong size");
    }
    let (kind, b) = (m[0], &m[HEAD..]);
    let id = u64::from_be_bytes(m[1..HEAD].try_into().map_err(|_| "a message of the wrong size")?);
    let bad = Err("a message that doesn't fit the protocol");
    let what = match kind {
        0x01 => lines(b).map(In::Open),
        0x02 => (!b.is_empty()).then_some(In::Body(b)),
        0x03 => b.is_empty().then_some(In::End),
        0x04 => b.is_empty().then_some(In::Cancel),
        0x05 => b.try_into().ok().map(|b| In::Credit(u32::from_be_bytes(b))),
        0x06 => hello(b).map(In::Hello),
        0x07 => (b.len() == 1).then(|| In::Done(b[0])),
        _ => return Ok(None),
    };
    what.map_or(bad, |w| Ok(Some((id, w))))
}

fn message(kind: u8, id: u64, content: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(HEAD + content.len());
    v.push(kind);
    v.extend(id.to_be_bytes());
    v.extend(content);
    v
}

/// `json`: a body of `application/json` follows.
pub fn head(id: u64, status: u16, json: bool) -> Vec<u8> {
    let mut c = status.to_be_bytes().to_vec();
    if json {
        c.extend(b"content-type: application/json\n");
    }
    message(0x11, id, &c)
}

pub fn body(id: u64, piece: &[u8]) -> Vec<u8> {
    message(0x12, id, piece)
}

pub fn end(id: u64) -> Vec<u8> {
    message(0x13, id, &[])
}

pub fn fail(id: u64) -> Vec<u8> {
    message(0x14, id, &[])
}

pub fn client_key(id: u64, hash: &crate::keys::Hash) -> Vec<u8> {
    message(0x21, id, hash)
}

/// Removes this PC's name for good.
pub fn give_up(id: u64) -> Vec<u8> {
    message(0x23, id, &[])
}

/// What a piece of an answer takes off the credit.
pub fn cost(piece: usize) -> usize {
    piece.max(1 << 10)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_relay_sends() {
        assert_eq!(read(&message(1, 7, b"accept: a, b\nmcp-method: tools/call\n")), Ok(Some((7, In::Open(vec![("accept", "a, b"), ("mcp-method", "tools/call")])))));
        assert_eq!(read(&message(2, 7, b"{}")), Ok(Some((7, In::Body(b"{}")))));
        assert_eq!(read(&message(3, u64::MAX, b"")), Ok(Some((u64::MAX, In::End))));
        assert_eq!(read(&message(5, 1, &[0, 1, 0, 0])), Ok(Some((1, In::Credit(65536)))));
        assert_eq!(read(&message(7, 1, &[2])), Ok(Some((1, In::Done(2)))));
        assert_eq!(read(&message(0x55, 1, b"new")), Ok(None), "for later versions");
    }

    #[test]
    fn a_hello_is_held_to_our_own_limits() {
        let Ok(Some((0, In::Hello(h)))) = read(&message(6, 0, b"protocol: 1\nwindow: 262144\ncalls: 9999\nrequest-max: 99999999999\npiece-max: 0\nmotd: hi there\nanswer-max: 2048\n")) else { panic!() };
        assert_eq!(h, Hello { protocol: 1, calls: 8, request: 1 << 20, piece: 1024, answer: 2048, ..Hello::default() });
    }

    #[test]
    fn nonsense_is_an_error_and_never_a_panic() {
        for m in [&b""[..], &[1; 8], &message(2, 1, b""), &message(3, 1, b"x"), &message(5, 1, b"abc"), &message(7, 1, b""), &message(1, 1, b"no colon\n"), &message(1, 1, b"a: b"), &message(1, 1, b"A: b\n"), &message(1, 1, b"a: \xff\n"), &message(1, 1, b"a: b\r\n"), &message(2, 1, &[0; MESSAGE])] {
            assert!(read(m).is_err(), "{:?}", &m[..m.len().min(20)]);
        }
        // every type with every short content
        let mut x = 9u64;
        for i in 0..200_000u64 {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let b = x.to_le_bytes();
            let _ = read(&message((i % 9) as u8, x, &b[..(i % 8) as usize]));
        }
    }

    #[test]
    fn what_it_sends() {
        assert_eq!(head(2, 200, true), [&[0x11, 0, 0, 0, 0, 0, 0, 0, 2, 0, 200][..], b"content-type: application/json\n"].concat());
        assert_eq!(head(2, 401, false).len(), 11);
        assert_eq!(client_key(1, &[5; 32]).len(), 41);
        assert_eq!((cost(1), cost(4000)), (1024, 4000));
    }
}
