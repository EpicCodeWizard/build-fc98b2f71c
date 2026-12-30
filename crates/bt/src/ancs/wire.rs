//! ANCS bytes: Control Point commands, Notification Source events and Data Source responses.

pub const TITLE_MAX: u16 = 255;
pub const SUBTITLE_MAX: u16 = 255;
pub const MESSAGE_MAX: u16 = 4096;
/// Longer than any answer to the limits above: garbage.
const RESPONSE_MAX: usize = 32 << 10;

pub const APP_ID: u8 = 0;
pub const TITLE: u8 = 1;
pub const SUBTITLE: u8 = 2;
pub const MESSAGE: u8 = 3;
pub const DATE: u8 = 5;
pub const POSITIVE_LABEL: u8 = 6;
pub const NEGATIVE_LABEL: u8 = 7;
/// Attribute of an app, not of a notification.
pub const DISPLAY_NAME: u8 = 0;

/// How much of a notification the phone is asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Depth {
    /// Which app it is from.
    #[default]
    App,
    /// Its date and what its buttons are called.
    Labels,
    Text,
}

impl Depth {
    /// Message size (4) is left out: nothing uses it.
    pub fn attributes(self) -> &'static [u8] {
        match self {
            Depth::App => &[APP_ID],
            Depth::Labels => &[APP_ID, DATE, POSITIVE_LABEL, NEGATIVE_LABEL],
            Depth::Text => &[APP_ID, TITLE, SUBTITLE, MESSAGE, DATE, POSITIVE_LABEL, NEGATIVE_LABEL],
        }
    }
}

pub fn get_notification(uid: u32, depth: Depth) -> Vec<u8> {
    let mut c = vec![0];
    c.extend(uid.to_le_bytes());
    for &id in depth.attributes() {
        c.push(id);
        let max = match id {
            TITLE => TITLE_MAX,
            SUBTITLE => SUBTITLE_MAX,
            MESSAGE => MESSAGE_MAX,
            _ => continue,
        };
        c.extend(max.to_le_bytes());
    }
    c
}

pub fn get_app(app_id: &str) -> Vec<u8> {
    let mut c = vec![1];
    c.extend(app_id.bytes());
    c.extend([0, DISPLAY_NAME]);
    c
}

pub fn perform(uid: u32, positive: bool) -> Vec<u8> {
    let mut c = vec![2];
    c.extend(uid.to_le_bytes());
    c.push(!positive as u8);
    c
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    /// 0 added, 1 modified, 2 removed.
    pub kind: u8,
    pub flags: u8,
    pub category: u8,
    pub uid: u32,
}

impl Event {
    pub const PRE_EXISTING: u8 = 4;
    pub const POSITIVE: u8 = 8;
    pub const NEGATIVE: u8 = 16;
    pub const INCOMING_CALL: u8 = 1;

    pub fn parse(b: &[u8]) -> Option<Event> {
        let b: &[u8; 8] = b.get(..8)?.try_into().ok()?;
        Some(Event { kind: b[0], flags: b[1], category: b[2], uid: u32::from_le_bytes([b[4], b[5], b[6], b[7]]) })
    }

    pub fn removed(&self) -> bool {
        self.kind == 2
    }
}

pub fn category_name(c: u8) -> &'static str {
    const NAMES: [&str; 12] = [
        "other", "incoming_call", "missed_call", "voicemail", "social", "schedule", "email", "news", "health_and_fitness",
        "business_and_finance", "location", "entertainment",
    ];
    NAMES.get(c as usize).unwrap_or(&"other")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Response {
    Notification { uid: u32, attrs: Attrs },
    App { app_id: String, attrs: Attrs },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Attrs(Vec<(u8, String)>);

impl Attrs {
    pub fn get(&self, id: u8) -> &str {
        self.0.iter().find(|(i, _)| *i == id).map_or("", |(_, v)| v)
    }
}

/// Bytes that are no answer to a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Malformed;

/// Collects the fragments that answer the one command in flight. The answer has no length, and a
/// fragment can end between two attributes: it is complete once every attribute asked for is there.
///
/// The late answer to a command that was given up is told apart by its first bytes, which repeat the command's.
#[derive(Default)]
pub struct Reassembler {
    buf: Vec<u8>,
    head: Vec<u8>,
    want: &'static [u8],
}

impl Reassembler {
    pub fn notification(&mut self, uid: u32, depth: Depth) {
        let mut head = vec![0];
        head.extend(uid.to_le_bytes());
        self.begin(head, depth.attributes());
    }

    pub fn app(&mut self, app_id: &str) {
        let mut head = vec![1];
        head.extend(app_id.bytes());
        head.push(0);
        self.begin(head, &[DISPLAY_NAME]);
    }

    fn begin(&mut self, head: Vec<u8>, want: &'static [u8]) {
        self.buf.clear();
        (self.head, self.want) = (head, want);
    }

    /// How much of the answer is there.
    pub fn got(&self) -> usize {
        self.buf.len()
    }

    /// `Err`: too long to be an answer; the buffer is empty again.
    pub fn push(&mut self, fragment: &[u8]) -> Result<Option<Response>, Malformed> {
        let n = self.head.len().min(self.buf.len() + fragment.len());
        let ours = self.buf.iter().chain(fragment).take(n).eq(&self.head[..n]);
        if !ours || fragment.is_empty() {
            return Ok(None);
        }
        self.buf.extend_from_slice(fragment);
        let r = parse(&self.buf, self.want);
        if self.buf.len() > RESPONSE_MAX && matches!(r, Ok(None)) {
            self.buf.clear();
            return Err(Malformed);
        }
        if !matches!(r, Ok(None)) {
            self.buf.clear();
        }
        r
    }
}

fn parse(b: &[u8], want: &[u8]) -> Result<Option<Response>, Malformed> {
    let Some((&command, rest)) = b.split_first() else { return Ok(None) };
    match command {
        0 => {
            let Some((uid, rest)) = rest.split_first_chunk::<4>() else { return Ok(None) };
            Ok(attrs(rest, want).map(|attrs| Response::Notification { uid: u32::from_le_bytes(*uid), attrs }))
        }
        1 => {
            let Some(nul) = rest.iter().position(|b| *b == 0) else { return Ok(None) };
            let app_id = String::from_utf8_lossy(&rest[..nul]).into_owned();
            Ok(attrs(&rest[nul + 1..], want).map(|attrs| Response::App { app_id, attrs }))
        }
        _ => Err(Malformed),
    }
}

/// None while attributes are missing.
fn attrs(mut b: &[u8], want: &[u8]) -> Option<Attrs> {
    let mut out: Vec<(u8, &[u8])> = Vec::with_capacity(want.len());
    while !want.iter().all(|w| out.iter().any(|(id, _)| id == w)) {
        let (&[id, lo, hi], rest) = b.split_first_chunk::<3>()?;
        let len = u16::from_le_bytes([lo, hi]) as usize;
        out.push((id, rest.get(..len)?));
        b = &rest[len..];
    }
    Some(Attrs(out.into_iter().map(|(id, v)| (id, String::from_utf8_lossy(v).into_owned())).collect()))
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn notification(uid: u32, depth: Depth, app: &str, title: &str, message: &str) -> Vec<u8> {
        let mut b = vec![0];
        b.extend(uid.to_le_bytes());
        for &id in depth.attributes() {
            let v = match id {
                APP_ID => app,
                TITLE => title,
                MESSAGE => message,
                DATE => "20261227T140501",
                POSITIVE_LABEL => "Reply",
                _ => "",
            };
            b.push(id);
            b.extend((v.len() as u16).to_le_bytes());
            b.extend(v.bytes());
        }
        b
    }

    pub fn app(id: &str, name: &str) -> Vec<u8> {
        let mut b = vec![1];
        b.extend(id.bytes());
        b.extend([0, 0]);
        b.extend((name.len() as u16).to_le_bytes());
        b.extend(name.bytes());
        b
    }

    #[test]
    fn commands() {
        assert_eq!(get_notification(42, Depth::App), [0, 42, 0, 0, 0, 0]);
        assert_eq!(get_notification(42, Depth::Labels), [0, 42, 0, 0, 0, 0, 5, 6, 7]);
        assert_eq!(get_notification(42, Depth::Text), [0, 42, 0, 0, 0, 0, 1, 255, 0, 2, 255, 0, 3, 0, 16, 5, 6, 7]);
        assert_eq!(get_app("a.b"), *b"\x01a.b\0\0");
        assert_eq!(perform(57, true), [2, 57, 0, 0, 0, 0]);
        assert_eq!(perform(57, false)[5], 1);
    }

    #[test]
    fn events() {
        let e = Event::parse(&[1, 0x0C, 4, 3, 0x2A, 1, 0, 0]).unwrap();
        assert_eq!((e.kind, e.category, e.uid), (1, 4, 298));
        assert!(e.flags & Event::PRE_EXISTING != 0 && !e.removed());
        assert!(Event::parse(&[0; 7]).is_none());
        assert_eq!(category_name(1), "incoming_call");
        assert_eq!(category_name(200), "other");
    }

    #[test]
    fn any_split_gives_the_same_answer() {
        let full = notification(42, Depth::Text, "com.x", "Hi", "how are you");
        for cut in 1..full.len() {
            let mut r = Reassembler::default();
            r.notification(42, Depth::Text);
            assert_eq!(r.push(&full[..cut]), Ok(None), "cut {cut}");
            let Ok(Some(Response::Notification { uid: 42, attrs })) = r.push(&full[cut..]) else { panic!("cut {cut}") };
            assert_eq!((attrs.get(TITLE), attrs.get(MESSAGE), attrs.get(99)), ("Hi", "how are you", ""));
        }
        let mut r = Reassembler::default();
        r.app("com.x");
        assert!(matches!(r.push(&app("com.x", "X")), Ok(Some(Response::App { app_id, attrs })) if app_id == "com.x" && attrs.get(DISPLAY_NAME) == "X"));
    }

    #[test]
    fn a_late_answer_is_not_put_before_the_right_one() {
        let mut r = Reassembler::default();
        r.notification(7, Depth::Text);
        let late = notification(6, Depth::Text, "com.x", "Late", "and long");
        assert_eq!(r.push(&late[..20]), Ok(None));
        assert_eq!(r.push(&late[20..]), Ok(None));
        assert_eq!(r.push(&app("com.x", "X")), Ok(None));
        let right = notification(7, Depth::Text, "com.x", "Right", "");
        assert!(matches!(r.push(&right), Ok(Some(Response::Notification { uid: 7, .. }))));
    }

    #[test]
    fn garbage_never_panics_or_grows() {
        let mut x = 0x2545_F491_4F6C_DD1Du64;
        let mut rnd = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        };
        let mut r = Reassembler::default();
        for i in 0..20_000 {
            if i % 50 == 0 {
                if i % 100 == 0 { r.notification(9, Depth::Text) } else { r.app("a") }
            }
            let mut f: Vec<u8> = (0..rnd() as usize).map(|_| rnd()).collect();
            // most start as an answer would, so that the rest is looked at
            if r.buf.is_empty() && rnd() % 4 > 0 {
                f.splice(0..0, r.head.clone());
            }
            let _ = r.push(&f);
            let _ = Event::parse(&f);
            assert!(r.buf.len() <= RESPONSE_MAX);
        }
    }
}
