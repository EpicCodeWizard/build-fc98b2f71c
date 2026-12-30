//! A browser that opened the live page, as far as its server can tell.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pipe::Service;
use proto::*;
use serde_json::{Value, json};
use view::{Buttons, Limits, View};

use crate::common::{Rig, rig};

pub struct Pressed(pub Arc<observer::Observer>, pub Mutex<Vec<&'static str>>, pub AtomicBool);

impl Buttons for Pressed {
    fn pause(&self) -> std::result::Result<(), String> {
        self.1.lock().unwrap().push("pause");
        self.0.paused(true);
        Ok(())
    }
    fn drop_phone(&self) -> std::result::Result<(), String> {
        self.1.lock().unwrap().push("drop");
        self.2.store(true, Relaxed);
        self.0.stopping();
        Ok(())
    }
    fn pause_for_user(&self) -> std::result::Result<(), String> {
        self.1.lock().unwrap().push("take");
        let before = self.0.status().paused;
        self.0.paused(true);
        if !before {
            self.0.paused_for_user();
        }
        Ok(())
    }
    fn say(&self, text: &str) -> std::result::Result<u64, String> {
        self.1.lock().unwrap().push(Box::leak(format!("say {text}").into_boxed_str()));
        Ok(7)
    }
    fn said(&self, id: u64) -> Option<bool> {
        (id == 7).then_some(false)
    }
    fn is_off(&self) -> bool {
        self.2.load(Relaxed)
    }
}

pub struct Site {
    pub r: Rig,
    pub v: View,
    pub pressed: Arc<Pressed>,
}

pub fn site() -> Site {
    site_with(hands_on())
}

/// With somebody at the mouse, as far as Windows can tell.
pub fn hands_on() -> Limits {
    Limits { idle: || Some(Duration::ZERO), front: |_| true, ..Limits::default() }
}

pub fn site_with(l: Limits) -> Site {
    site_of(rig(), l)
}

pub fn site_of(r: Rig, l: Limits) -> Site {
    let pressed = Arc::new(Pressed(r.obs.clone(), Mutex::default(), AtomicBool::new(false)));
    let v = View::new(r.obs.clone(), pressed.clone(), l);
    Site { r, v, pressed }
}

/// Status, head and body. The body of a stream isn't waited for.
pub fn ask(host: &str, request: &str) -> (u16, String, Vec<u8>) {
    let mut s = TcpStream::connect(host).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    s.write_all(request.as_bytes()).unwrap();
    let mut b = Vec::new();
    let _ = s.read_to_end(&mut b);
    split(&b)
}

pub fn split(b: &[u8]) -> (u16, String, Vec<u8>) {
    let i = b.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or_else(|| panic!("no head: {:?}", String::from_utf8_lossy(b)));
    let head = String::from_utf8(b[..i].to_vec()).unwrap();
    (head.split(' ').nth(1).unwrap().parse().unwrap(), head.to_lowercase(), b[i + 4..].to_vec())
}

/// A browser that opened the page.
#[derive(Clone)]
pub struct Browser {
    pub host: String,
    /// `/<id>/`
    pub base: String,
    pub cookie: String,
    pub token: String,
}

#[allow(dead_code)] // each test file uses its own part
impl Browser {
    pub fn open(v: &View) -> Browser {
        let a = v.open().unwrap();
        let (host, path) = a.strip_prefix("http://").unwrap().split_once('/').unwrap();
        assert!(host.starts_with("127.0.0.1:"));
        let base = format!("/{}/", path.split_once('/').unwrap().0);
        let (code, head, _) = ask(host, &format!("GET /{path} HTTP/1.1\r\nHost: {host}\r\nSec-Fetch-Site: none\r\n\r\n"));
        assert_eq!(code, 303, "{head}");
        let set = head.lines().find_map(|l| l.strip_prefix("set-cookie: ")).unwrap().to_owned();
        assert!(set.contains("httponly") && set.contains("samesite=strict") && set.contains(&format!("path={base}")), "{set}");
        let mut b = Browser { host: host.into(), base, cookie: set.split(';').next().unwrap().into(), token: String::new() };
        let (code, _, page) = b.get("");
        assert_eq!(code, 200);
        let page = String::from_utf8(page).unwrap();
        b.token = page.split("name=\"token\" content=\"").nth(1).unwrap().split('"').next().unwrap().into();
        assert_eq!(b.token.len(), 32);
        b
    }

    pub fn head(&self, method: &str, what: &str) -> String {
        format!("{method} {}{what} HTTP/1.1\r\nHost: {}\r\nCookie: {}\r\nSec-Fetch-Site: same-origin\r\n", self.base, self.host, self.cookie)
    }

    pub fn get(&self, what: &str) -> (u16, String, Vec<u8>) {
        ask(&self.host, &format!("{}\r\n", self.head("GET", what)))
    }

    pub fn post(&self, what: &str) -> u16 {
        ask(&self.host, &format!("{}Origin: http://{}\r\nX-Token: {}\r\nContent-Length: 0\r\n\r\n", self.head("POST", what), self.host, self.token)).0
    }

    /// As the page of `view --control` is opened: with the word that is in it, once.
    pub fn control(v: &View) -> (Browser, String) {
        let a = v.open_control().unwrap();
        let (host, path) = a.strip_prefix("http://").unwrap().split_once('/').unwrap();
        let base = format!("/{}/", path.split_once('/').unwrap().0);
        let (code, head, _) = ask(host, &format!("GET /{path} HTTP/1.1\r\nHost: {host}\r\nSec-Fetch-Site: none\r\n\r\n"));
        assert!(code == 303 && head.contains(&format!("location: {base}control")), "{head}");
        let all: Vec<_> = head.lines().filter_map(|l| l.strip_prefix("set-cookie: ")).map(|c| c.split(';').next().unwrap().to_owned()).collect();
        assert_eq!(all.len(), 2, "{head}");
        let b = Browser { host: host.into(), base, cookie: all.join("; "), token: String::new() };
        let word = b.word();
        assert_eq!(word.len(), 32);
        (b, word)
    }

    /// What the control page has in it when it is fetched now.
    pub fn word(&self) -> String {
        let (code, _, page) = self.get("control");
        assert_eq!(code, 200);
        String::from_utf8(page).unwrap().split("name=\"control\" content=\"").nth(1).unwrap().split('"').next().unwrap().into()
    }

    pub fn stream(&self) -> Stream {
        self.stream_with("")
    }

    pub fn stream_with(&self, more: &str) -> Stream {
        let mut s = TcpStream::connect(&self.host).unwrap();
        s.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
        s.write_all(format!("{}{more}\r\n", self.head("GET", "stream")).as_bytes()).unwrap();
        let mut b = Vec::new();
        while !b.ends_with(b"\r\n\r\n") {
            let mut one = [0];
            if let Ok(1) = s.read(&mut one) {
                b.push(one[0]);
            }
        }
        Stream { code: split(&b).0, s, have: Vec::new(), state: Value::Null, picture: None, pictures: 0, lines: Vec::new(), beats: 0, questions: Vec::new(), over: false, end: None, all: Vec::new() }
    }
}

/// What a page knows after what it was sent so far.
pub struct Stream {
    pub code: u16,
    pub s: TcpStream,
    pub have: Vec<u8>,
    pub state: Value,
    pub picture: Option<(u32, u32, Vec<u8>)>,
    pub pictures: usize,
    pub lines: Vec<Activity>,
    pub beats: usize,
    pub questions: Vec<proto::approve::Question>,
    pub over: bool,
    /// How that looked from here, and when.
    pub end: Option<(String, std::time::SystemTime)>,
    /// Everything but the pictures.
    pub all: Vec<u8>,
}

impl Stream {
    pub fn more(&mut self) {
        let mut b = vec![0; 1 << 18];
        let r = self.s.read(&mut b);
        if !matches!(&r, Ok(1..)) && !r.as_ref().is_err_and(|e| matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut)) {
            self.end.get_or_insert_with(|| (format!("{r:?}"), std::time::SystemTime::now()));
        }
        match r {
            Ok(0) => self.over = true,
            Ok(n) => self.have.extend_from_slice(&b[..n]),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(_) => self.over = true,
        }
        while self.have.len() >= 5 {
            let n = u32::from_be_bytes(self.have[1..5].try_into().unwrap()) as usize;
            if self.have.len() < 5 + n {
                break;
            }
            let kind = self.have[0];
            let part: Vec<u8> = self.have.drain(..5 + n).skip(5).collect();
            self.take(kind, part);
        }
    }

    pub fn take(&mut self, kind: u8, part: Vec<u8>) {
        if kind != b'P' {
            self.all.extend_from_slice(&part);
        }
        match kind {
            b'B' => self.beats += 1,
            b'S' => {
                self.state = serde_json::from_slice(&part).unwrap();
                if self.state["picture"] == false {
                    self.picture = None;
                }
            }
            b'A' => self.lines.extend(serde_json::from_slice::<Vec<Activity>>(&part).unwrap()),
            b'Q' => self.questions = serde_json::from_slice(&part).unwrap(),
            b'P' => {
                let at = |i: usize| u32::from_be_bytes(part[i..i + 4].try_into().unwrap());
                self.picture = Some((at(0), at(4), part[8..].to_vec()));
                self.pictures += 1;
            }
            _ => panic!("{kind}"),
        }
    }

    #[track_caller]
    pub fn until(&mut self, what: &str, f: impl Fn(&Stream) -> bool) {
        let end = Instant::now() + Duration::from_secs(30);
        while !f(self) {
            assert!(Instant::now() < end && !(self.over && self.have.is_empty()), "{what}: {} {} pictures, {:?}", self.state, self.pictures, self.lines);
            self.more();
        }
    }

    pub fn run_for(&mut self, d: Duration) {
        let end = Instant::now() + d;
        while Instant::now() < end && !self.over {
            self.more();
        }
    }
}

pub fn started() -> (Site, Browser, Stream) {
    started_at(site())
}

pub fn started_at(s: Site) -> (Site, Browser, Stream) {
    started_in(s, "Settings")
}

pub fn started_in(s: Site, app: &str) -> (Site, Browser, Stream) {
    s.r.good(json!([{ "do": "open_app", "name": app }]));
    let b = Browser::open(&s.v);
    let mut t = b.stream();
    assert_eq!(t.code, 200);
    t.until("a picture", |t| t.picture.is_some());
    (s, b, t)
}
