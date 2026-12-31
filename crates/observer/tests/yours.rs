//! The user takes the phone in their own hands on the live page: who can, what agents get meanwhile, and that nothing stays
//! pressed or known afterwards.

mod common;
// not part of `common`, which other crates share
#[path = "common/page.rs"]
mod page;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

use page::*;
use common::*;
use pipe::Service;
use proto::wire::Call;
use proto::*;
use serde_json::{Value, json};
use testkit::Place;
use view::{Limits, Source};

/// The socket of a control page.
struct Line {
    s: TcpStream,
    /// How the server ended it, in its own words.
    over: Option<String>,
    note: Option<String>,
    choose: Vec<String>,
    yours: bool,
    gone: bool,
    have: Vec<u8>,
    /// When something was last sent, and the longest time in which nothing was. A page is given up after a second of it.
    sent: Instant,
    longest: Duration,
}

/// Status of the answer, and the line if it is 101.
fn dial(b: &Browser, more: &str) -> (u16, Option<Line>) {
    let mut s = TcpStream::connect(&b.host).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let ask = format!("GET {}hands HTTP/1.1\r\nHost: {}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n{more}\r\n", b.base, b.host);
    s.write_all(ask.as_bytes()).unwrap();
    let mut h = Vec::new();
    while !h.ends_with(b"\r\n\r\n") {
        let mut one = [0];
        match s.read(&mut one) {
            Ok(1) => h.push(one[0]),
            _ => return (0, None),
        }
    }
    let code = split(&h).0;
    (code, (code == 101).then_some(Line { s, over: None, note: None, choose: Vec::new(), yours: false, gone: false, have: Vec::new(), sent: Instant::now(), longest: Duration::ZERO }))
}

fn from(b: &Browser) -> String {
    format!("Cookie: {}\r\nOrigin: http://{}\r\n", b.cookie, b.host)
}

impl Line {
    fn send(&mut self, op: u8, body: &[u8]) {
        let mut f = vec![0x80 | op, 0x80 | body.len() as u8, 0, 0, 0, 0];
        f.extend_from_slice(body);
        let _ = self.s.write_all(&f);
        self.longest = self.longest.max(self.sent.elapsed());
        self.sent = Instant::now();
    }

    /// Reads for so long, and says every 100 ms that somebody is there.
    fn run(&mut self, d: Duration) {
        let end = Instant::now() + d;
        while Instant::now() < end && !self.gone {
            self.send(2, &[]);
            self.hear(Duration::from_millis(100));
        }
    }

    fn hear(&mut self, d: Duration) {
        self.s.set_read_timeout(Some(d)).unwrap();
        let mut b = [0; 4096];
        match self.s.read(&mut b) {
            Ok(0) => self.gone = true,
            Ok(n) => self.have.extend_from_slice(&b[..n]),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(_) => self.gone = true,
        }
        while self.have.len() >= 2 {
            let (n, at) = match self.have[1] {
                126 if self.have.len() >= 4 => (u16::from_be_bytes([self.have[2], self.have[3]]) as usize, 4),
                n => (n as usize, 2),
            };
            if self.have.len() < at + n {
                break;
            }
            // the server's end of it: a browser answers that and closes
            if self.have[0] == 0x88 {
                self.gone = true;
                return;
            }
            let v: Value = serde_json::from_slice(&self.have[at..at + n]).unwrap();
            self.have.drain(..at + n);
            self.yours |= v["yours"] == true;
            self.choose.extend(v["choose"].as_array().into_iter().flatten().map(|n| n.as_str().unwrap().to_owned()));
            self.note = v["note"].as_str().map(Into::into).or(self.note.take());
            self.over = v["over"].as_str().map(Into::into).or(self.over.take());
        }
    }

    #[track_caller]
    fn until(&mut self, what: &str, f: impl Fn(&Line) -> bool) {
        let t = Instant::now();
        while !f(self) {
            // two very different faults: nothing came, or the server closed without a word
            assert!(!self.gone, "{what}: closed after {:?} without it. {:?} {}", t.elapsed(), self.over, self.yours);
            assert!(t.elapsed() < Duration::from_secs(30), "{what}: STILL OPEN after {:?}. {:?} {}", t.elapsed(), self.over, self.yours);
            self.run(Duration::from_millis(50));
        }
    }
}

/// A page that has the phone.
fn taken(s: &Site) -> (Browser, String, Line) {
    let (b, word) = Browser::control(&s.v);
    let (_, l) = dial(&b, &from(&b));
    let mut l = l.unwrap();
    l.send(1, word.as_bytes());
    l.until("the phone", |l| l.yours);
    (b, word, l)
}

/// Settings is in front, and an agent has just been there.
fn used() -> Site {
    let s = site();
    s.r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    s
}

/// Keeps the line alive on a thread while something else is tried.
fn during<R>(l: &mut Line, f: impl FnOnce() -> R) -> R {
    let done = AtomicBool::new(false);
    std::thread::scope(|s| {
        s.spawn(|| while !done.load(Relaxed) && !l.gone { l.run(Duration::from_millis(100)) });
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
        done.store(true, Relaxed);
        r.unwrap_or_else(|e| std::panic::resume_unwind(e))
    })
}

fn free(s: &Site) -> bool {
    eventually(|| s.r.obs.look(0, Duration::ZERO).state != view::State::Yours)
}

// rule 2 and 3: who gets control

#[test]
fn the_ordinary_page_can_only_look() {
    let s = used();
    let b = Browser::open(&s.v);
    assert_eq!(b.word(), "", "no control page without its cookie");
    // it has a cookie and a token of its own, and neither is enough
    for more in ["".into(), from(&b), format!("{}X-Token: {}\r\n", from(&b), b.token)] {
        assert_ne!(dial(&b, &more).0, 101, "{more}");
    }
    assert!(!s.r.obs.status().paused && s.pressed.1.lock().unwrap().is_empty());
}

#[test]
fn control_is_for_the_first_page_and_only_from_there() {
    let s = used();
    let (b, word) = Browser::control(&s.v);
    let cookie = format!("Cookie: {}\r\n", b.cookie);
    for more in [cookie.clone(), format!("{cookie}Origin: http://evil.example\r\n"), format!("{cookie}Origin: null\r\n"), format!("Origin: http://{}\r\n", b.host), format!("{}Host: evil.example\r\n", from(&b)), format!("{}Sec-Fetch-Site: cross-site\r\n", from(&b))] {
        assert_ne!(dial(&b, &more).0, 101, "{more}");
    }
    // the word is asked for before anything happens
    let mut l = dial(&b, &from(&b)).1.unwrap();
    l.send(1, &[b'0'; 32]);
    l.run(Duration::from_millis(500));
    assert!(l.gone && !l.yours && !s.r.obs.status().paused);
    let mut l = dial(&b, &from(&b)).1.unwrap();
    l.send(1, word.as_bytes());
    l.until("the phone", |l| l.yours);
    // a second one doesn't take it away
    let mut m = dial(&b, &from(&b)).1.unwrap();
    m.send(1, word.as_bytes());
    m.until("a no", |m| m.over.is_some());
    assert!(!m.yours && !l.gone);
    drop((l, m));
    assert!(free(&s));
    // loaded again it is a page like the others, and the old word is void
    assert_eq!(b.word(), "");
    let mut l = dial(&b, &from(&b)).1.unwrap();
    l.send(1, word.as_bytes());
    l.run(Duration::from_millis(500));
    assert!(l.gone && !l.yours);
}

#[test]
fn a_key_for_control_is_gone_after_a_moment_and_after_one_use() {
    let s = site_with(Limits { control_key: Duration::from_secs(5), ..hands_on() });
    let go = |a: &str| {
        let (h, p) = a.strip_prefix("http://").unwrap().split_once('/').unwrap();
        ask(h, &format!("GET /{p} HTTP/1.1\r\nHost: {h}\r\n\r\n")).0
    };
    let (t, a) = (Instant::now(), s.v.open_control().unwrap());
    assert_eq!((go(&a), go(&a)), (303, 403), "after {:?}", t.elapsed());
    let a = s.v.open_control().unwrap();
    std::thread::sleep(Duration::from_millis(5200));
    assert_eq!(go(&a), 403);
}

// rule 1: what agents get

#[test]
fn while_the_user_has_the_phone_no_agent_gets_anything_of_it() {
    let s = used();
    let (_b, _, mut l) = taken(&s);
    assert!(s.r.obs.status().paused, "the AI is paused first");
    let n = s.r.sim.inputs();
    during(&mut l, || {
        let calls = [
            batch(json!([{ "do": "home" }]), "image"),
            Call::Screen(Default::default()),
            Call::Diagnose { phone: None },
            Call::Setup(serde_json::from_value(json!({ "action": "status" })).unwrap()),
            Call::Notifications { phone: None, cmd: serde_json::from_value(json!({ "action": "list" })).unwrap() },
            Call::Logs { phone: None, cmd: serde_json::from_value(json!({ "action": "system", "seconds": 1 })).unwrap() },
            Call::Files { phone: None, cmd: serde_json::from_value(json!({ "action": "list", "path": "/" })).unwrap() },
            Call::Apps { phone: None, cmd: serde_json::from_value(json!({ "action": "list" })).unwrap() },
            Call::Record { phone: None, cmd: serde_json::from_value(json!({ "action": "status" })).unwrap() },
            Call::Device { phone: None, cmd: serde_json::from_value(json!({ "action": "info" })).unwrap() },
        ];
        for c in calls {
            let what = format!("{c:?}");
            let e = s.r.call(c).map(|a| panic!("{what}: {}", a.body)).unwrap_err();
            assert!(e.code == Code::ControlPaused && e.detail.contains("own hands"), "{what}: {e:?}");
        }
        // nor does the page that anybody could have opened
        let mut t = Browser::open(&s.v).stream();
        t.until("a state", |t| t.state["state"] == "yours");
        t.run_for(Duration::from_secs(1));
        assert_eq!(t.pictures, 0);
    });
    assert_eq!(s.r.sim.inputs(), n);
}

/// It looked before the user came, and its answer would leave after.
#[test]
fn a_call_that_runs_when_the_user_comes_keeps_what_it_found() {
    let s = used();
    std::thread::scope(|sc| {
        let logs = sc.spawn(|| s.r.call(Call::Logs { phone: None, cmd: serde_json::from_value(json!({ "action": "system", "seconds": 30, "max_lines": 2000 })).unwrap() }));
        let work = sc.spawn(|| s.r.call(batch(json!((0..50).map(|_| json!({ "do": "wait", "ms": 1000 })).collect::<Vec<_>>()), "image")));
        std::thread::sleep(Duration::from_millis(1500));
        // or it would prove nothing: what ended before the user came may be told
        assert!(!logs.is_finished() && !work.is_finished());
        let t = Instant::now();
        let (_b, _, _l) = taken(&s);
        for r in [logs.join().unwrap(), work.join().unwrap()] {
            assert_eq!(r.map(|a| panic!("{}", a.body)).unwrap_err().code, Code::ControlPaused);
        }
        assert!(t.elapsed() < Duration::from_secs(15), "{:?}", t.elapsed());
    });
}

#[test]
fn the_ai_goes_on_only_by_the_users_word_and_hears_who_paused_it() {
    let s = used();
    let (_b, _, mut l) = taken(&s);
    l.send(1, b"back");
    assert!(free(&s));
    // given back, and still paused: the agent hears why, and what the user types
    let e = s.r.call(batch(json!([{ "do": "home" }]), "image")).unwrap_err();
    assert!(e.code == Code::ControlPaused && e.detail.contains("own hands") && e.user_action.unwrap().contains("iphone-mcp resume"), "{}", e.detail);
    s.r.obs.paused(false);
    s.r.good(json!([{ "do": "home" }]));
    // an ordinary pause has the ordinary words
    s.r.obs.paused(true);
    assert!(!s.r.call(batch(json!([{ "do": "home" }]), "image")).unwrap_err().detail.contains("own hands"));
}

#[test]
fn resume_and_drop_end_the_users_control_at_once() {
    for what in ["resume", "drop"] {
        let s = used();
        let (b, _, mut l) = taken(&s);
        if what == "resume" {
            s.r.obs.paused(false);
        } else {
            let (_, _, page) = b.get("");
            let page = String::from_utf8(page).unwrap();
            let b = Browser { token: page.split("name=\"token\" content=\"").nth(1).unwrap().split('"').next().unwrap().into(), ..b.clone() };
            assert_eq!(b.post("drop"), 204);
        }
        let t = Instant::now();
        l.until("the end", |l| l.over.is_some());
        assert!(t.elapsed() < Duration::from_secs(1), "{what}: {:?}", t.elapsed());
        assert!(free(&s) && !s.r.sim.held());
    }
}

/// The user leaves Spotlight or the app switcher open and gives the phone back.
#[test]
fn nothing_that_was_known_about_the_screen_holds_afterwards() {
    for left in [Place::Spotlight, Place::Switcher] {
        let s = used();
        assert!(s.r.screen(json!({ "force": true })).is_ok());
        let (_b, _, mut l) = taken(&s);
        during(&mut l, || {
            s.r.sim.ui(|u| u.go(left.clone()));
            std::thread::sleep(Duration::from_secs(1));
        });
        l.send(1, b"back");
        assert!(free(&s));
        s.r.obs.paused(false);
        let seen = s.r.screen(json!({ "force": true }));
        assert!(seen.as_ref().is_err_and(|e| e.code == Code::ProtectedScreen), "{left:?}: {:?}", seen.map(|x| x.1.images.len()));
        let mut t = Browser::open(&s.v).stream();
        t.run_for(Duration::from_secs(2));
        assert_eq!(t.pictures, 0, "{left:?}");
        // proven again, as after a start
        s.r.good(json!([{ "do": "open_app", "name": "Settings" }]));
        assert!(s.r.screen(json!({ "force": true })).is_ok(), "{left:?}");
    }
}

#[test]
fn a_recording_ends_before_the_users_part() {
    let s = used();
    let to = std::env::temp_dir().join(format!("iphone-mcp-yours-{}.mp4", pipe::win::random_token()));
    let rec = |v: Value| s.r.call(Call::Record { phone: None, cmd: serde_json::from_value(v).unwrap() });
    rec(json!({ "action": "start", "to": to })).unwrap();
    assert!(phone::Eyes::recording(&s.r.sim).is_some());
    let (_b, _, _l) = taken(&s);
    assert!(phone::Eyes::recording(&s.r.sim).is_none(), "it still ran when the user got the phone");
}

// rule 4 and 5: it ends by itself

#[test]
fn it_ends_when_nothing_is_heard_when_the_page_is_gone_and_when_the_phone_locks() {
    let s = used();
    let (_b, _, mut l) = taken(&s);
    let t = Instant::now();
    while l.over.is_none() && !l.gone && t.elapsed() < Duration::from_secs(10) {
        l.hear(Duration::from_millis(50));
    }
    assert!(l.over.as_deref().unwrap().contains("Nothing was heard") && t.elapsed() < Duration::from_millis(1800), "{:?} {:?}", t.elapsed(), l.over);
    assert!(free(&s));

    let (_b, _, l) = taken(&s);
    let t = Instant::now();
    drop(l);
    assert!(free(&s) && t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());

    let (b, word, mut l) = taken(&s);
    let mut p = b.stream_with(&format!("X-Control: {word}\r\n"));
    during(&mut l, || p.until("their picture", |p| p.picture.is_some()));
    s.r.sim.ui(|u| {
        u.passcode = Some("904172".into());
        u.lock_note = Some("Secret from Anna".into());
        u.lock();
    });
    let t = Instant::now();
    // first that it ends, whatever the page is told
    during(&mut l, || assert!(free(&s) && t.elapsed() < Duration::from_secs(1), "the user's control went on for {:?} on a locked phone", t.elapsed()));
    l.until("the end", |l| l.over.is_some());
    assert!(l.over.unwrap().contains("locked") && t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
    p.run_for(Duration::from_secs(1));
    assert!(p.picture.is_none());
    // and it doesn't begin on a locked phone
    let (b, word) = Browser::control(&s.v);
    let mut l = dial(&b, &from(&b)).1.unwrap();
    l.send(1, word.as_bytes());
    l.until("a no", |l| l.over.is_some());
    assert!(!l.yours);
}

/// A blocked app, Spotlight and the switcher are hidden from agents. None of them may end the user's own control.
#[test]
fn what_the_user_opens_does_not_end_their_own_control() {
    let file = std::env::temp_dir().join(format!("iphone-mcp-yours-{}", std::process::id())).join("apps.json");
    let phone = testkit::Config { model: testkit::Model::PLUS, ..Default::default() };
    let s = site_of(rig_with(phone, observer::Config { blocked: observer::blocked::Blocked::at(file), ..quick() }), hands_on());
    // one that isn't on the list
    s.r.good(json!([{ "do": "open_app", "name": "Notes" }]));
    let (b, word, mut l) = taken(&s);
    let mut p = ready(&mut l, &b, &word);
    for place in [Place::Spotlight, Place::App("Mail".into()), Place::Switcher, Place::App("Notes".into()), Place::NotificationCenter, Place::Home] {
        let n = p.pictures;
        s.r.sim.ui(|u| u.go(place.clone()));
        l.run(Duration::from_secs(3));
        during(&mut l, || p.until("it", |p| p.pictures > n && p.picture.is_some()));
        assert!(!l.gone && l.over.is_none(), "{place:?}: {:?}, silent for up to {:?}", l.over, l.longest);
        // and it still takes what they do
        l.press(1, false, (0.5, 0.4));
        l.run(Duration::from_millis(200));
        assert!(s.r.sim.held(), "{place:?}");
        l.press(0, false, (0.5, 0.4));
        l.run(Duration::from_millis(400));
        s.r.sim.ui(|u| u.go(place.clone()));
    }
}

/// It is their phone: Spotlight and the app switcher can't be used unseen.
#[test]
fn the_user_sees_what_agents_do_not() {
    let s = used();
    let (b, word, mut l) = taken(&s);
    let mut p = b.stream_with(&format!("X-Control: {word}\r\n"));
    // the same browser without the word of the page
    let mut q = b.stream();
    during(&mut l, || {
        p.until("a picture", |p| p.picture.is_some());
        for place in [Place::Spotlight, Place::Switcher] {
            let n = p.pictures;
            s.r.sim.ui(|u| u.go(place.clone()));
            p.until("it", |p| p.pictures > n);
            assert!(p.state["hidden"].is_null(), "{place:?}: {}", p.state);
        }
        q.run_for(Duration::from_millis(500));
        assert_eq!(q.pictures, 0);
    });
}

// rule 6 and 7

#[test]
fn the_log_says_from_when_to_when_and_the_phone_is_awake_only_meanwhile() {
    let r = rig_with(testkit::Config { model: testkit::Model::PLUS, ..Default::default() }, observer::Config { nudge: Duration::from_millis(500), ..quick() });
    let s = site_of(r, hands_on());
    s.r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    let (_b, _, mut l) = taken(&s);
    let n = s.r.sim.nudges();
    l.run(Duration::from_secs(2));
    assert!(s.r.sim.nudges() > n);
    l.send(1, b"back");
    assert!(free(&s));
    let n = s.r.sim.nudges();
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(s.r.sim.nudges(), n);
    let log = s.r.obs.activity().since(0).0;
    let mine: Vec<_> = log.iter().filter(|a| a.client == "you").map(|a| (a.action.as_str(), a.target.as_str(), a.result.as_str())).collect();
    assert_eq!(mine, [("pause", "", "done"), ("take control", "", "done"), ("control the iPhone", "", "given back")]);
    assert!((1500..10_000).contains(&log.iter().find(|a| a.result == "given back").unwrap().ms));
}

// the mouse

fn put(v: f64) -> [u8; 2] {
    ((v * 65535.0).round() as u16).to_le_bytes()
}

impl Line {
    fn to(&mut self, (x, y): (f64, f64)) {
        self.send(2, &[&[1][..], &put(x), &put(y)].concat());
    }

    fn press(&mut self, down: u8, wide: bool, (x, y): (f64, f64)) {
        self.send(2, &[&[2, down, wide as u8][..], &put(x), &put(y)].concat());
    }

    fn wheel(&mut self, (x, y): (f64, f64), dy: f32) {
        self.send(2, &[&[3][..], &put(x), &put(y), &0f32.to_le_bytes(), &dy.to_le_bytes()].concat());
    }
}

/// Where that text is, as a fraction of the picture. While agents may still ask.
fn place(s: &Site, text: &str) -> (f64, f64) {
    let v = s.r.screen(json!({ "force": true })).unwrap().0;
    let [x, y] = s.r.at(text);
    (x as f64 / v.width as f64, y as f64 / v.height as f64)
}

/// And the user has their first picture: without one no press means a place.
fn ready(l: &mut Line, b: &Browser, word: &str) -> Stream {
    let mut p = b.stream_with(&format!("X-Control: {word}\r\n"));
    during(l, || p.until("their picture", |p| p.picture.is_some()));
    // the first press waits for the pointer to settle
    l.run(Duration::from_millis(600));
    p
}

/// The phone can take a first click twice, and at a wrong place, if the pointer has not moved before.
#[test]
fn the_pointer_moves_and_rests_before_the_first_press() {
    let s = used();
    let general = place(&s, "General");
    let n = s.r.sim.inputs();
    let (b, word, mut l) = taken(&s);
    let t = Instant::now();
    assert!(s.r.sim.inputs() >= n + 2 && !s.r.sim.held(), "it moved, and pressed nothing");
    let mut p = b.stream_with(&format!("X-Control: {word}\r\n"));
    during(&mut l, || p.until("their picture", |p| p.picture.is_some()));
    l.press(1, false, general);
    while !s.r.sim.held() && t.elapsed() < Duration::from_secs(10) {
        l.run(Duration::from_millis(10));
    }
    assert!(s.r.sim.held());
    l.press(0, false, general);
    l.run(Duration::from_secs(1));
    assert_eq!(s.r.stack(), ["Settings", "General"], "one click, not two");
    // a new connection is as new to the phone
    s.r.pc.connections.fetch_add(1, Relaxed);
    let n = s.r.sim.inputs();
    let t = Instant::now();
    l.press(1, false, (0.5, 0.5));
    while !s.r.sim.held() && t.elapsed() < Duration::from_secs(10) {
        l.run(Duration::from_millis(10));
    }
    assert!(t.elapsed() >= Duration::from_millis(450) && s.r.sim.inputs() >= n + 3, "{:?}", t.elapsed());
}

/// Without an AI nobody has chosen one. Nothing is paused before the user has.
#[test]
fn with_two_phones_the_user_chooses_by_name() {
    let sims: Vec<_> = [("SIM-A", "Kitchen"), ("SIM-B", "Desk")].map(|(u, n)| testkit::Sim::new(testkit::Config { udid: u.into(), name: n.into(), ..Default::default() })).into();
    let pc = pc(sims.clone());
    let obs = std::sync::Arc::new(observer::Observer::new(pc.clone(), quick()));
    let s = site_of(Rig { pc, sim: sims[0].clone(), obs, me: client(1, "tester"), user: User::default() }, hands_on());
    let (b, word) = Browser::control(&s.v);
    let mut l = dial(&b, &from(&b)).1.unwrap();
    l.send(1, word.as_bytes());
    l.until("the question", |l| !l.choose.is_empty());
    assert_eq!(l.choose, ["Desk", "Kitchen"]);
    l.run(Duration::from_millis(1500));
    assert!(!s.r.obs.status().paused && !l.yours && !l.gone);
    l.send(1, b"phone 1");
    l.until("the phone", |l| l.yours);
    let _p = ready(&mut l, &b, &word);
    let n = sims.iter().map(|s| s.inputs()).collect::<Vec<_>>();
    l.press(1, false, (0.5, 0.5));
    l.run(Duration::from_millis(500));
    assert!(sims[0].held() && !sims[1].held() && sims[1].inputs() == n[1], "the other one was touched");
    // one that nobody offered
    drop(l);
    assert!(free(&s));
    let mut l = dial(&b, &from(&b)).1.unwrap();
    l.send(1, word.as_bytes());
    l.until("the question", |l| !l.choose.is_empty());
    // a page may fall silent for longer than it could with a phone in its hands
    std::thread::sleep(Duration::from_millis(1500));
    l.run(Duration::from_millis(300));
    assert!(!l.gone && l.over.is_none(), "{:?}", l.over);
    l.send(1, b"phone 7");
    l.run(Duration::from_millis(500));
    assert!(l.gone && !l.yours);
}

#[test]
fn a_click_the_wheel_and_a_drag_do_what_they_do_on_the_phone() {
    let s = used();
    let general = place(&s, "General");
    let (b, word, mut l) = taken(&s);
    let _p = ready(&mut l, &b, &word);
    let offset = || s.r.sim.ui(|u| u.offset());
    let tall = s.r.sim.ui(|u| u.size().1) as f64;
    // many small turns, faster than the radio: the way is their sum
    for _ in 0..40 {
        l.wheel((0.5, 0.6), 0.01);
    }
    l.run(Duration::from_secs(2));
    assert!((offset() - 0.4 * tall).abs() < 3.0, "{} of {}", offset(), 0.4 * tall);
    l.wheel((0.5, 0.6), -1.0);
    l.run(Duration::from_secs(2));
    assert_eq!(offset(), 0.0);
    // a drag in many moves ends where the last one was
    l.press(1, false, (0.5, 0.8));
    for i in 0..=300 {
        l.to((0.5, 0.8 - 0.4 * i as f64 / 300.0));
    }
    l.run(Duration::from_millis(600));
    assert!(s.r.sim.held());
    let dragged = offset();
    assert!((dragged - 0.4 * tall).abs() < 15.0, "{dragged} of {}", 0.4 * tall);
    l.press(0, false, (0.5, 0.4));
    l.run(Duration::from_secs(2));
    assert!(!s.r.sim.held());
    l.wheel((0.5, 0.6), -5.0);
    l.run(Duration::from_secs(2));
    // and a click
    assert_eq!(s.r.stack(), ["Settings"]);
    l.to(general);
    l.press(1, false, general);
    l.press(0, false, general);
    l.run(Duration::from_secs(1));
    assert_eq!(s.r.stack(), ["Settings", "General"]);
    l.press(2, false, general);
    l.press(0, false, general);
    l.run(Duration::from_millis(500));
    assert!(s.r.sim.calls().iter().any(|c| c == "right button"));
}

/// The browser is killed, falls silent, or says that it lost the window, each in the middle of a drag.
#[test]
fn nothing_stays_pressed_when_the_page_goes() {
    for how in ["killed", "silent", "blur", "back", "drop", "resume", "locked"] {
        let s = used();
        // on a PC so busy that this test stands still for a second, it is let go of too early, and rightly
        let mut l = (0..4)
            .find_map(|_| {
                let (b, word, mut l) = taken(&s);
                let _p = ready(&mut l, &b, &word);
                l.press(1, false, (0.5, 0.7));
                (0..20).for_each(|i| l.to((0.5, 0.7 - 0.01 * i as f64)));
                let t = Instant::now();
                while !l.gone && t.elapsed() < Duration::from_secs(5) {
                    l.run(Duration::from_millis(100));
                    if t.elapsed() > Duration::from_millis(300) && s.r.sim.held() {
                        return Some(l);
                    }
                }
                assert!(l.gone, "{how}: the finger never came down");
                None
            })
            .unwrap_or_else(|| panic!("{how}: cut off four times"));
        let t = Instant::now();
        match how {
            "killed" => l.s.shutdown(std::net::Shutdown::Both).unwrap(),
            "blur" => l.send(2, &[4]),
            "back" => l.send(1, b"back"),
            "drop" => s.r.obs.stopping(),
            "resume" => s.r.obs.paused(false),
            "locked" => s.r.sim.ui(|u| u.says_locked = Some(Some(true))),
            _ => {}
        }
        while s.r.sim.held() && t.elapsed() < Duration::from_secs(5) {
            if how == "locked" {
                l.run(Duration::from_millis(20));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(t.elapsed() < Duration::from_millis(if how == "silent" { 1400 } else { 700 }), "{how}: {:?}", t.elapsed());
    }
}

/// The page is there and says that nothing changed, but it shows nothing: a phone goes on deleting while Backspace is down.
#[test]
fn nothing_stays_pressed_when_the_picture_goes() {
    let s = used();
    let (b, word, mut l) = taken(&s);
    let mut p = ready(&mut l, &b, &word);
    l.press(1, false, (0.5, 0.7));
    l.keys(0, 42);
    during(&mut l, || assert!(eventually(|| s.r.sim.held() && s.r.sim.key_held())));
    // a bank hides its screen: that is black here
    let show = |app: &'static str| {
        s.r.sim.ui(|u| {
            u.stack = vec![app];
            u.go(Place::App(app.into()));
        });
    };
    show("Bank");
    during(&mut l, || p.until("nothing to see", |p| p.picture.is_none()));
    let t = Instant::now();
    during(&mut l, || assert!(eventually(|| !s.r.sim.held() && !s.r.sim.key_held())));
    assert!(t.elapsed() < Duration::from_millis(700) && l.over.is_none(), "{:?} {:?}", t.elapsed(), l.over);
    // and what the page says of it later presses nothing again
    l.press(0, false, (0.5, 0.7));
    l.keys(0, 0);
    show("Settings");
    during(&mut l, || p.until("the picture again", |p| p.picture.is_some()));
    l.run(Duration::from_millis(300));
    assert!(!s.r.sim.held() && !s.r.sim.key_held());
}

/// A finger may rest for long, as long as somebody is there.
#[test]
fn a_long_press_lasts_as_long_as_the_user_wants() {
    let s = used();
    let (b, word, mut l) = taken(&s);
    let _p = ready(&mut l, &b, &word);
    l.press(1, false, (0.5, 0.7));
    l.run(Duration::from_secs(12));
    assert!(s.r.sim.held());
    l.press(0, false, (0.5, 0.7));
    l.run(Duration::from_millis(300));
    assert!(!s.r.sim.held());
}

/// An agent that works the page from inside of the browser: Windows sees no hand on the mouse, or the user is somewhere else.
#[test]
fn nothing_is_taken_or_pressed_unless_the_user_is_at_this_browser() {
    static AWAY: AtomicBool = AtomicBool::new(false);
    static ELSEWHERE: AtomicBool = AtomicBool::new(false);
    let idle = || Some(Duration::from_secs(if AWAY.load(Relaxed) { 3 } else { 0 }));
    let s = site_with(Limits { idle, front: |_| !ELSEWHERE.load(Relaxed), ..Limits::default() });
    s.r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    let general = place(&s, "General");
    for (not_there, says) in [(&AWAY, "Windows saw"), (&ELSEWHERE, "not the window in front")] {
        let (b, word) = Browser::control(&s.v);
        not_there.store(true, Relaxed);
        let mut l = dial(&b, &from(&b)).1.unwrap();
        l.send(1, word.as_bytes());
        l.until("a no", |l| l.over.is_some());
        assert!(l.over.as_deref().unwrap().contains(says) && !l.yours && !s.r.obs.status().paused, "{:?}", l.over);
        not_there.store(false, Relaxed);
        let (b, word, mut l) = taken(&s);
        let _p = ready(&mut l, &b, &word);
        not_there.store(true, Relaxed);
        l.press(1, false, general);
        l.press(0, false, general);
        l.wheel(general, 0.5);
        l.run(Duration::from_secs(1));
        assert_eq!((s.r.stack().len(), s.r.sim.ui(|u| u.offset()), s.r.sim.held()), (1, 0.0, false), "{says}");
        assert!(l.over.is_none() && l.note.as_deref().unwrap().contains(says), "{:?} {:?}", l.over, l.note);
        not_there.store(false, Relaxed);
        l.send(1, b"back");
        during(&mut l, || assert!(free(&s)));
        s.r.obs.paused(false);
        s.r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    }
}

/// The phone turned while the finger was on its way: the place was meant for another picture.
#[test]
fn a_press_on_a_picture_that_turned_is_left_out() {
    let s = used();
    let (b, word, mut l) = taken(&s);
    let mut p = ready(&mut l, &b, &word);
    s.r.sim.ui(|u| u.rotation = 1);
    during(&mut l, || p.until("it lies", |p| p.picture.as_ref().is_some_and(|p| p.0 > p.1)));
    l.press(1, false, (0.3, 0.5));
    l.run(Duration::from_millis(300));
    assert!(!s.r.sim.held());
    l.press(0, true, (0.3, 0.5));
    l.press(1, true, (0.3, 0.5));
    l.run(Duration::from_millis(300));
    assert!(s.r.sim.held());
}

/// The cable's picture stays upright, and the user sees it wide. The far part is out of reach until Bluetooth connects again: the
/// press that needs it goes nowhere, the user is told, and the next one lands.
#[test]
fn a_press_in_the_far_part_of_a_turned_app_connects_again_and_is_left_out() {
    for q in [3, 1] {
        let s = used();
        let (b, word, mut l) = taken(&s);
        let mut p = ready(&mut l, &b, &word);
        s.r.sim.ui(|u| u.says_turned = q);
        during(&mut l, || p.until("it is wide", |p| p.picture.as_ref().is_some_and(|p| p.0 > p.1)));
        let (n, moved) = (s.r.sim.ui(|u| u.touches), s.r.sim.inputs());
        l.press(1, true, (0.8, 0.5));
        l.press(0, true, (0.8, 0.5));
        // the pointer moves again once the phone is back
        during(&mut l, || assert!(eventually(|| s.r.pc.renewed() == 1 && s.r.sim.inputs() >= moved + 2), "{q}: not back"));
        l.run(Duration::from_millis(600));
        assert_eq!((s.r.sim.ui(|u| u.touches), s.r.pc.renewed(), l.gone), (n, 1, false), "{q}");
        l.press(1, true, (0.8, 0.5));
        during(&mut l, || assert!(eventually(|| s.r.sim.held()), "{q}: not pressed"));
        l.press(0, true, (0.8, 0.5));
        during(&mut l, || assert!(eventually(|| s.r.sim.ui(|u| u.touches) == n + 1), "{q}: nothing landed"));
        let (at, (w, h)) = s.r.sim.ui(|u| (*u.landed.last().unwrap(), u.size()));
        assert!((at.0 - w * 0.8).abs() < 3.0 && (at.1 - h * 0.5).abs() < 3.0 && s.r.pc.renewed() == 1, "{q}: {at:?}");
    }
}

// the keyboard

impl Line {
    fn keys(&mut self, mods: u8, key: u8) {
        self.send(2, &[5, mods, key]);
    }

    fn text(&mut self, t: &str) {
        for c in t.as_bytes().chunks(100) {
            self.send(2, &[&[6][..], c].concat());
        }
    }
}

/// Notes is in front with its field active, as the user left it.
fn writing() -> (Site, Stream, Line) {
    let s = site();
    s.r.good(json!([{ "do": "open_app", "name": "Notes" }, { "do": "tap", "text": "Tap to write" }]));
    let (b, word, mut l) = taken(&s);
    let p = ready(&mut l, &b, &word);
    (s, p, l)
}

/// This stands in the note at last. A busy PC takes its time.
#[track_caller]
fn wrote(s: &Site, l: &mut Line, want: &str) {
    let end = Instant::now() + Duration::from_secs(20);
    while s.r.sim.ui(|u| u.note.clone()) != want && Instant::now() < end {
        l.run(Duration::from_millis(100));
    }
    // and nothing after it
    l.run(Duration::from_millis(300));
    assert_eq!(s.r.sim.ui(|u| u.note.clone()), want);
}

#[test]
fn keys_shortcuts_and_text_arrive_in_order_and_whole() {
    let (s, _p, mut l) = writing();
    // h, then i before h is up, then Shift and 1
    for (m, k) in [(0, 11), (0, 12), (0, 0), (2, 0), (2, 30), (2, 0), (0, 0)] {
        l.keys(m, k);
    }
    l.text(" and a longer text, faster than the radio takes it");
    l.keys(0, 42);
    l.keys(0, 0);
    wrote(&s, &mut l, "hi! and a longer text, faster than the radio takes i");
    // Command and A, then Backspace
    for (m, k) in [(8, 0), (8, 4), (8, 0), (0, 0), (0, 42), (0, 0)] {
        l.keys(m, k);
    }
    wrote(&s, &mut l, "");
    // what the phone's keyboard has no key for is told, and ends nothing
    l.text("\u{4f60}");
    l.run(Duration::from_millis(500));
    assert!(l.over.is_none() && l.note.as_deref().unwrap().contains("Not typed"), "{:?}", l.note);
    l.text("ok");
    l.run(Duration::from_millis(500));
    assert_eq!(s.r.sim.ui(|u| u.note.clone()), "ok");
    // and none of it is in the log
    let log = format!("{:?}", s.r.obs.activity().since(0).0);
    assert!(!log.contains("longer") && !log.contains("ok\""), "{log}");
}

/// No agent has tried it on this phone: the user looks for themselves.
#[test]
fn an_umlaut_is_typed_where_the_phone_listens_for_characters() {
    let (s, _p, mut l) = writing();
    s.r.sim.take_characters(phone::Characters::Taken);
    l.text("Gr\u{fc}\u{df}e\nan alle");
    wrote(&s, &mut l, "Gr\u{fc}\u{df}e\nan alle");
    assert!(l.over.is_none() && l.note.as_deref().unwrap().contains("another way"), "{:?}", l.note);
}

#[test]
fn the_buttons_do_what_the_browser_keeps_for_itself() {
    let (s, _p, mut l) = writing();
    for (n, place) in [(1, Place::Switcher), (0, Place::Home), (2, Place::Spotlight)] {
        l.send(2, &[7, n]);
        l.run(Duration::from_secs(2));
        assert_eq!(s.r.sim.ui(|u| u.place.clone()), place);
    }
}

/// Locked in the middle of a word: not a letter more, or it would count as a try at the passcode.
#[test]
fn nothing_is_typed_on_a_locked_phone() {
    let (s, _p, mut l) = writing();
    l.text("abc");
    l.run(Duration::from_millis(500));
    s.r.sim.ui(|u| {
        u.passcode = Some("904172".into());
        u.lock();
        u.elsewhere.clear();
    });
    for _ in 0..40 {
        l.text("1");
        l.run(Duration::from_millis(50));
    }
    assert!(l.over.as_deref().is_some_and(|o| o.contains("locked")) || l.gone, "{:?}", l.over);
    let late = s.r.sim.ui(|u| (u.code_tries, u.elsewhere.clone()));
    assert!(late.0 == 0 && late.1.len() <= 4, "{late:?}");
}
