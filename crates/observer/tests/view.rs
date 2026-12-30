//! The live page and the activity log, with a simulated phone: who gets in, what shows, and that a batch doesn't notice.

mod common;
// not part of `common`, which other crates share
#[path = "common/page.rs"]
mod page;

use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::*;
use page::*;
use observer::Config;
use pipe::Service;
use proto::*;
use serde_json::{Value, json};
use view::{Limits, View};

const NOTE: &str = "Secret from Anna";

// who gets in

#[test]
fn only_the_page_the_user_opened_gets_in() {
    let s = site();
    assert!(!s.v.is_open(), "nothing listens before it is asked for");
    let b = Browser::open(&s.v);
    let (h, base) = (b.host.clone(), b.base.clone());
    let port = h.split(':').nth(1).unwrap().to_owned();
    let get = |host: &str, what: &str, more: &str| ask(&h, &format!("GET {base}{what} HTTP/1.1\r\nHost: {host}\r\n{more}\r\n")).0;
    let cookie = format!("Cookie: {}\r\n", b.cookie);
    for what in ["", "stream", "page.js", "page.css", "nothing"] {
        assert_eq!(get(&h, what, ""), 403, "no cookie: {what}");
        assert_eq!(get(&h, what, "Cookie: iphone_mcp_view=00000000000000000000000000000000\r\n"), 403, "{what}");
        // a name of somebody's website that leads to this PC
        for host in ["evil.example", &format!("evil.example:{port}"), "127.0.0.1", &format!("localhost:{port}"), &format!("127.0.0.1:{port}.evil.example")] {
            assert_eq!(get(host, what, &cookie), 403, "{host}: {what}");
        }
        assert_eq!(get(&h, what, &format!("{cookie}Host: evil.example\r\n")), 403, "two hosts");
        for from in ["Origin: http://evil.example\r\n", "Origin: null\r\n", "Sec-Fetch-Site: cross-site\r\n", "Sec-Fetch-Site: same-site\r\n"] {
            assert_eq!(get(&h, what, &format!("{cookie}{from}")), 403, "{from}: {what}");
        }
    }
    // the path is part of the secret
    assert_eq!(ask(&h, &format!("GET / HTTP/1.1\r\nHost: {h}\r\n{cookie}\r\n")).0, 403);
    assert_eq!(b.get("").0, 200);
    assert!(s.pressed.1.lock().unwrap().is_empty());
}

#[test]
fn a_key_works_once_and_not_for_ever() {
    let s = site_with(Limits { key: Duration::from_secs(6), ..hands_on() });
    let go = |a: &str, more: &str| {
        let (h, p) = a.strip_prefix("http://").unwrap().split_once('/').unwrap();
        ask(h, &format!("GET /{p} HTTP/1.1\r\nHost: {h}\r\n{more}\r\n")).0
    };
    let a = s.v.open().unwrap();
    let t = Instant::now();
    assert_eq!(go(&a, "Sec-Fetch-Site: cross-site\r\n"), 403);
    assert_eq!(go(&a, ""), 303, "after {:?}", t.elapsed());
    assert_eq!(go(&a, ""), 403, "used up");
    let b = s.v.open().unwrap();
    assert_eq!(a.split("open?").next(), b.split("open?").next(), "the same page");
    assert_eq!(go(&b[..b.len() - 1], ""), 403);
    assert_eq!(go(b.split('?').next().unwrap(), ""), 403);
    std::thread::sleep(Duration::from_millis(6200));
    assert_eq!(go(&b, ""), 403, "too late");
}

#[test]
fn a_button_needs_our_page_and_its_token() {
    let s = site();
    let b = Browser::open(&s.v);
    let origin = format!("Origin: http://{}\r\n", b.host);
    let token = format!("X-Token: {}\r\n", b.token);
    for what in ["pause", "drop"] {
        for head in [String::new(), origin.clone(), token.clone(), format!("Origin: http://evil.example\r\n{token}"), format!("Origin: null\r\n{token}"), format!("{origin}X-Token: {}\r\n", "0".repeat(32))] {
            assert_eq!(ask(&b.host, &format!("{}{head}\r\n", b.head("POST", what))).0, 403, "{what}: {head}");
        }
        assert_eq!(b.get(what).0, 404, "a link presses nothing");
        assert_eq!(ask(&b.host, &format!("{}{origin}{token}\r\n", b.head("OPTIONS", what))).0, 404);
    }
    assert!(s.pressed.1.lock().unwrap().is_empty());
    assert_eq!(b.post("pause"), 204);
    assert_eq!(*s.pressed.1.lock().unwrap(), ["pause"]);
}

#[test]
fn no_other_page_can_frame_or_read_it_and_it_loads_nothing_from_outside() {
    let s = site();
    let b = Browser::open(&s.v);
    let no = ask(&b.host, &format!("GET / HTTP/1.1\r\nHost: {}\r\n\r\n", b.host));
    for (code, head, body) in [b.get(""), b.get("page.js"), b.get("page.css"), b.get("nothing"), no] {
        for want in ["x-frame-options: deny", "frame-ancestors 'none'", "default-src 'none'", "cross-origin-resource-policy: same-origin", "cache-control: no-store", "x-content-type-options: nosniff", "referrer-policy: no-referrer"] {
            assert!(head.contains(want), "{code} {want}: {head}");
        }
        assert!(!head.contains("access-control") && !head.contains("unsafe"), "{head}");
        let text = String::from_utf8(body).unwrap();
        assert!(!text.contains("//cdn") && !text.contains("https:") && !text.contains("innerHTML"), "{text}");
    }
}

#[test]
fn it_ends_when_nobody_looks_and_can_be_opened_again() {
    let s = site_with(Limits { unseen: Duration::from_secs(5), ..hands_on() });
    let b = Browser::open(&s.v);
    let mut t = b.stream();
    t.run_for(Duration::from_secs(7));
    assert!(s.v.is_open() && !t.over && t.beats > 0, "somebody looks");
    drop(t);
    assert!(eventually(|| !s.v.is_open()));
    // the port closes a moment after the server says that it ends
    assert!(eventually(|| TcpStream::connect(&b.host).is_err()));
    let again = Browser::open(&s.v);
    assert!(again.base != b.base && again.cookie != b.cookie);
    let mut t = again.stream();
    t.until("a state", |t| !t.state.is_null());
    s.v.close();
    t.until("the last word", |t| t.state["state"] == "stopped");
}

// what shows

#[test]
fn it_shows_the_phone_and_what_is_done() {
    let (s, _b, mut t) = started();
    let (w, h, jpeg) = t.picture.clone().unwrap();
    assert!(h == 1000 && w < h && jpeg.starts_with(&[0xff, 0xd8]), "{w} x {h}");
    let n = t.pictures;
    s.r.good(json!([{ "do": "tap", "text": "General" }, { "do": "home" }]));
    t.until("its steps", |t| t.lines.iter().any(|a| a.action == "home"));
    t.until("new pictures", |t| t.pictures > n);
    let l = t.lines.iter().find(|a| a.action == "tap").unwrap();
    assert_eq!((l.client.as_str(), l.target.as_str(), l.result.as_str()), ("tester", "'General'", "done"));
    // a screen at rest sends nothing but a sign of life
    t.run_for(Duration::from_millis(1500));
    let (n, beats) = (t.pictures, t.beats);
    t.run_for(Duration::from_secs(3));
    assert!(t.pictures <= n + 1 && t.beats >= beats + 2, "{} pictures, {} beats", t.pictures - n, t.beats - beats);
}

fn capture(s: &Site) -> phone::VideoState {
    phone::Eyes::state(&s.r.sim)
}

#[test]
fn it_starts_the_pictures_only_while_somebody_looks() {
    let s = site_with(Limits { linger: Duration::from_millis(500), ..hands_on() });
    let b = Browser::open(&s.v);
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(capture(&s), phone::VideoState::Stopped, "an open server is no viewer");
    let mut t = b.stream();
    t.until("a picture", |t| t.picture.is_some());
    assert_eq!((s.r.sim.inputs(), s.r.sim.nudges()), (0, 0));
    drop(t);
    assert!(eventually(|| capture(&s) == phone::VideoState::Stopped), "what it started it ends");
    // an agent that came meanwhile keeps its pictures
    let mut t = b.stream();
    t.until("a picture", |t| t.picture.is_some());
    s.r.good(json!([{ "do": "home" }]));
    t.run_for(Duration::from_secs(1));
    drop(t);
    assert!(eventually(|| s.v.viewers() == 0));
    std::thread::sleep(Duration::from_secs(3));
    assert_ne!(capture(&s), phone::VideoState::Stopped);
}

#[test]
fn it_starts_nothing_on_a_locked_paused_or_stopped_phone() {
    for what in ["locked", "unknown", "paused", "stopped"] {
        let s = site();
        match what {
            "locked" => s.r.sim.ui(|u| u.lock()),
            "unknown" => s.r.sim.ui(|u| u.says_locked = Some(None)),
            "paused" => s.r.obs.paused(true),
            _ => s.r.obs.stopping(),
        }
        let b = Browser::open(&s.v);
        let mut t = b.stream();
        t.run_for(Duration::from_secs(4));
        assert!(!t.state.is_null() && t.pictures == 0 && capture(&s) == phone::VideoState::Stopped, "{what}: {}", t.state);
    }
}

/// A source of its own, as the questions come from another part.
#[test]
fn a_question_shows_and_has_no_button() {
    struct Asks(Mutex<Vec<proto::approve::Question>>, Arc<view::Log>);
    impl view::Source for Asks {
        fn look(&self, _: u64, _: Duration) -> view::Look {
            view::Look { hidden: Some(view::Hidden::Off), questions: self.0.lock().unwrap().clone(), ..Default::default() }
        }
        fn activity(&self) -> Arc<view::Log> {
            self.1.clone()
        }
    }
    let r = rig();
    let q = json!({ "id": 7, "act": "send", "what": "Tap 'Send'", "to": "<img src=x>", "text": "See you", "phone": "Sim Phone", "client": "tester", "asked": 1, "until": 2 });
    let a = Arc::new(Asks(Mutex::new(vec![serde_json::from_value(q).unwrap()]), view::Log::open(None)));
    let v = View::new(a.clone(), Arc::new(Pressed(r.obs.clone(), Mutex::default(), AtomicBool::new(false))), hands_on());
    let b = Browser::open(&v);
    let mut t = b.stream();
    t.until("the question", |t| t.questions.len() == 1 && t.questions[0].text.as_deref() == Some("See you"));
    for what in ["answer", "approve", "yes", "stop", "resume"] {
        assert_eq!(b.post(what), 404, "{what}");
    }
    a.0.lock().unwrap().clear();
    t.until("it is over", |t| t.questions.is_empty());
    assert!(t.lines.is_empty());
}

#[test]
fn a_locked_phone_shows_nothing() {
    for (asked, words) in [(Some(Some(true)), "locked"), (Some(None), "unsure")] {
        let (s, b, mut t) = started();
        s.r.sim.ui(|u| {
            u.passcode = Some("904172".into());
            u.lock_note = Some(NOTE.into());
            u.lock();
            u.says_locked = asked;
        });
        t.until("it hides", |t| t.state["hidden"] == words || t.state["hidden"] == "black");
        let n = t.pictures;
        t.run_for(Duration::from_secs(3));
        assert!(t.picture.is_none() && t.pictures == n, "{asked:?}: a picture of a locked phone");
        // nor to somebody who comes later
        let mut late = b.stream();
        late.run_for(Duration::from_secs(2));
        assert_eq!(late.pictures, 0, "{asked:?}");
        let e = match s.r.call(batch(json!([{ "do": "tap", "text": NOTE }]), "image")) {
            Err(e) => e,
            Ok(a) => serde_json::from_value::<BatchResult>(a.body).unwrap().failed.unwrap().error,
        };
        assert!(matches!(e.code, Code::PhoneLocked | Code::LockUnknown), "{e:?}");
        t.until("the line", |t| t.lines.iter().any(|a| a.result.contains("lock")));
        assert!(!String::from_utf8_lossy(&t.all).contains("Anna"), "{:?}", t.lines);
        s.r.sim.ui(|u| {
            u.says_locked = None;
            u.unlock();
        });
        t.until("it is back", |t| t.picture.is_some());
    }
}

/// While it runs, every picture the page gets is compared with what the phone drew.
#[test]
fn nothing_of_spotlight_or_the_app_switcher_shows() {
    let (s, _b, mut t) = started();
    s.r.good(json!([{ "do": "spotlight" }, { "do": "wait", "ms": 600 }]));
    let done = AtomicBool::new(false);
    std::thread::scope(|sc| {
        let watch = sc.spawn(|| {
            let mut bad = 0;
            while !done.load(Relaxed) {
                t.more();
                // what was sent before it opened may still arrive
                if t.picture.is_some() && t.state["hidden"].is_null() && s.r.sim.ui(|u| matches!(u.place, testkit::Place::Spotlight | testkit::Place::Switcher)) {
                    bad += 1;
                } else {
                    bad = 0;
                }
                assert!(bad < 12, "a private screen is on the page: {}", t.state);
            }
        });
        for a in [json!([{ "do": "spotlight" }, { "do": "wait", "ms": 1500 }]), json!([{ "do": "app_switcher" }, { "do": "wait", "ms": 1500 }]), json!([{ "do": "open_app", "name": "Notes" }])] {
            let _ = s.r.batch_observe(a, "none");
        }
        done.store(true, Relaxed);
        watch.join().unwrap();
    });
    t.until("the app", |t| t.picture.is_some());
}

/// The page only looks: it hides these, and an agent's work doesn't end by it.
#[test]
fn what_the_user_opens_by_hand_is_hidden_until_it_is_gone() {
    let (s, _b, mut t) = started();
    // long enough that nothing counts as ours any more
    t.run_for(Duration::from_secs(4));
    for open in [(|u| u.spotlight()) as fn(&mut testkit::Ui), |u| u.switcher(), |u| u.go(testkit::Place::NotificationCenter)] {
        s.r.sim.ui(open);
        t.until("it hides", |t| t.state["hidden"] == "private");
        let n = t.pictures;
        t.run_for(Duration::from_secs(2));
        assert!(t.picture.is_none() && t.pictures == n, "a picture of what was opened by hand");
        s.r.sim.ui(|u| u.go(testkit::Place::App("Settings".into())));
        t.until("it is back", |t| t.picture.is_some());
    }
    assert!(s.r.good(json!([{ "do": "wait", "ms": 100 }])).ok);
}

/// Its clock goes out of sight when it is scrolled, and that is no sign that it was closed.
#[test]
fn notifications_that_are_scrolled_stay_hidden() {
    let (s, _b, mut t) = started();
    t.run_for(Duration::from_secs(4));
    s.r.sim.ui(|u| u.go(testkit::Place::NotificationCenter));
    t.until("it hides", |t| t.state["hidden"] == "private");
    s.r.sim.ui(|u| u.notes_up = 300.0);
    let n = t.pictures;
    t.run_for(Duration::from_secs(5));
    assert!(t.picture.is_none() && t.pictures == n, "a picture of the notifications");
    s.r.sim.ui(|u| u.go(testkit::Place::App("Settings".into())));
    t.until("it is back", |t| t.picture.is_some());
}

/// A film in an app on its side: something that moves all the time is shown. Then the user pulls down Notification Center, just
/// after the phone said "turned". Lying on its side in the picture it would pass for more of the film.
#[test]
fn notifications_over_a_film_on_its_side_never_show() {
    use testkit::Place;
    let (s, _b, mut t) = started();
    s.r.sim.ui(|u| u.says_turned = 3);
    let over = AtomicBool::new(false);
    let grey = |p: &(u32, u32, Vec<u8>)| {
        let px = capture::jpeg::decode(&p.2, capture::color::Rgb::Rgb).unwrap().0;
        px.chunks_exact(3).filter(|c| c.iter().zip([70, 74, 88]).all(|(a, b)| a.abs_diff(b) < 10)).count() * 3 > px.len() / 2
    };
    std::thread::scope(|sc| {
        sc.spawn(|| {
            while !over.load(Relaxed) {
                s.r.sim.ui(|u| u.dark = !u.dark);
                std::thread::sleep(Duration::from_millis(60));
            }
        });
        t.run_for(Duration::from_secs(7));
        let n = t.pictures;
        t.run_for(Duration::from_secs(1));
        let film = t.pictures - n;
        s.r.sim.ui(|u| u.once_asked = [Some((|u| { u.says_turned = 0; u.go(Place::NotificationCenter) }) as fn(&mut testkit::Ui))].into());
        let (end, mut seen, mut last) = (Instant::now() + Duration::from_secs(3), 0, t.pictures);
        while Instant::now() < end {
            t.more();
            if t.pictures > last {
                last = t.pictures;
                seen += t.picture.as_ref().is_some_and(grey) as u32;
            }
        }
        over.store(true, Relaxed);
        assert!(film >= 3, "the film never showed: {film} pictures in a second");
        assert!(s.r.sim.ui(|u| matches!(u.place, Place::NotificationCenter)), "it never opened");
        assert_eq!((seen, t.state["hidden"].as_str()), (0, Some("private")), "Notification Center on the page");
    });
}

/// Known once the phone's log names the app, up to 2 s after it came to the front.
#[test]
fn a_blocked_app_in_front_is_hidden() {
    let file = std::env::temp_dir().join(format!("iphone-mcp-view-{}", std::process::id())).join("apps.json");
    let phone = testkit::Config { model: testkit::Model::PLUS, ..Default::default() };
    let r = rig_with(phone, Config { blocked: observer::blocked::Blocked::at(file), ..quick() });
    let (s, _b, mut t) = started_in(site_of(r, hands_on()), "Notes");
    s.r.sim.ui(|u| u.go(testkit::Place::App("Bank".into())));
    t.until("it hides", |t| t.state["hidden"] == "private");
    let n = t.pictures;
    t.run_for(Duration::from_secs(2));
    assert!(t.picture.is_none() && t.pictures == n);
    assert!(!String::from_utf8_lossy(&t.all).to_lowercase().contains("bank"));
}

/// Nobody has looked at the phone but the page: no agent has the log opened that names the app in front.
#[test]
fn a_blocked_app_is_hidden_without_any_agent() {
    let file = std::env::temp_dir().join(format!("iphone-mcp-view-alone-{}", std::process::id())).join("apps.json");
    let phone = testkit::Config { model: testkit::Model::PLUS, ..Default::default() };
    let s = site_of(rig_with(phone, Config { blocked: observer::blocked::Blocked::at(file), ..quick() }), hands_on());
    // one that isn't on the list
    s.r.sim.ui(|u| {
        u.stack = vec!["Notes"];
        u.go(testkit::Place::App("Notes".into()));
    });
    let mut t = Browser::open(&s.v).stream();
    t.until("a picture", |t| t.picture.is_some());
    s.r.sim.ui(|u| u.go(testkit::Place::App("Bank".into())));
    t.until("it hides", |t| t.state["hidden"] == "private");
    let n = t.pictures;
    t.run_for(Duration::from_secs(2));
    assert!(t.picture.is_none() && t.pictures == n);
}

/// Half open it looks like nothing known, and must not pass for a harmless screen that explains the rest.
#[test]
fn spotlight_that_slides_in_slowly_never_shows() {
    for slow in [0.0, 0.4, 1.5] {
        let (s, _b, mut t) = started();
        t.run_for(Duration::from_secs(4));
        s.r.sim.ui(|u| {
            u.spotlight_slow = slow;
            u.spotlight();
        });
        // what was on its way when it opened
        t.run_for(Duration::from_millis(400));
        let n = t.pictures;
        t.run_for(Duration::from_secs(4));
        assert!(t.pictures == n && t.picture.is_none() && t.state["hidden"] == "private", "{slow}: {} more, {}", t.pictures - n, t.state);
        s.r.sim.ui(|u| u.go(testkit::Place::App("Settings".into())));
        t.until("it is back", |t| t.picture.is_some());
    }
}

/// Another app that the user opens themselves shows once it stands still.
#[test]
fn another_app_opened_by_hand_shows_after_a_moment() {
    let (s, _b, mut t) = started();
    t.run_for(Duration::from_secs(4));
    s.r.sim.ui(|u| u.go(testkit::Place::App("Notes".into())));
    t.run_for(Duration::from_millis(600));
    let from = Instant::now();
    t.until("it shows", |t| t.picture.is_some() && t.state["hidden"].is_null());
    assert!(from.elapsed() < Duration::from_secs(5), "{:?}", from.elapsed());
}

/// The phone tells at once that its display or its lock changed; asking it can take long.
#[test]
fn a_lock_takes_the_old_picture_away_at_once() {
    let (s, _b, mut t) = started();
    t.run_for(Duration::from_secs(1));
    let from = Instant::now();
    s.r.sim.ui(|u| u.lock());
    t.until("it hides", |t| t.picture.is_none());
    assert!(from.elapsed() < Duration::from_millis(900), "{:?}", from.elapsed());
}

#[test]
fn a_picture_that_stopped_coming_is_taken_away() {
    let (s, _b, mut t) = started();
    s.r.sim.fault(testkit::Fault::VideoLost);
    t.until("it says so", |t| t.state["hidden"] == "lost");
    assert!(t.picture.is_none());
}

#[test]
fn landscape_keeps_its_shape() {
    let (s, _b, mut t) = started();
    s.r.sim.ui(|u| u.rotation = 1);
    t.until("wide", |t| t.picture.as_ref().is_some_and(|p| p.0 == 1000 && p.1 < 1000));
}

// the log

#[test]
fn typed_text_and_codes_are_in_neither_log_nor_page() {
    let dir = std::env::temp_dir().join(format!("iphone-mcp-view-{}", pipe::win::random_token()));
    let file = dir.join("activity.jsonl");
    let r = rig_with(testkit::Config::default(), Config { activity: Some(file.clone()), ..quick() });
    let words = ["Rosebud under the sledge", "hunter2 forever", "Wild strawberries"];
    r.good(json!([
        { "do": "open_app", "name": "Notes" },
        { "do": "tap", "text": "Tap to write" },
        { "do": "type", "text": words[0] },
        { "do": "type", "text": words[1], "sensitive": true },
        { "do": "assert", "text": "Rosebud", "optional": true },
    ]));
    let _ = r.batch(json!([{ "do": "tap", "text": words[0], "timeout_ms": 300 }]));
    let _ = r.batch(json!([{ "do": "type", "text": words[2], "into": { "text": "Nowhere" }, "timeout_ms": 300 }]));
    let _ = r.batch(json!([{ "do": "tap", "text": "Code 482913", "timeout_ms": 300 }]));
    let v = View::new(r.obs.clone(), Arc::new(Pressed(r.obs.clone(), Mutex::default(), AtomicBool::new(false))), hands_on());
    let mut t = Browser::open(&v).stream();
    t.until("all lines", |t| t.lines.len() >= 8);
    assert!(eventually(|| view::activity::read(&file, 0).len() >= 8));
    let text = std::fs::read_to_string(&file).unwrap() + &String::from_utf8_lossy(&t.all);
    for w in ["Rosebud", "sledge", "hunter2", "strawberr", "482913", "4829"] {
        assert!(!text.contains(w), "{w}: {text}");
    }
    assert!(text.contains("24 characters") && text.contains("a secret") && text.contains("17 characters into 'Nowhere'"), "{text}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_log_that_cannot_be_written_fails_no_action() {
    let dir = std::env::temp_dir().join(format!("iphone-mcp-view-{}", pipe::win::random_token()));
    std::fs::create_dir_all(dir.join("activity.jsonl")).unwrap();
    let r = rig_with(testkit::Config::default(), Config { activity: Some(dir.join("activity.jsonl")), ..quick() });
    r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "tap", "text": "General" }]));
    let _ = std::fs::remove_dir_all(dir);
}

// the buttons

fn long() -> Value {
    json!((0..50).map(|_| json!({ "do": "wait", "ms": 1000 })).collect::<Vec<_>>())
}

#[test]
fn drop_and_pause_end_a_batch_at_once() {
    for (what, state, line) in [("drop", "dropped", "stop"), ("pause", "paused", "pause")] {
        let (s, b, mut t) = started();
        std::thread::scope(|sc| {
            let run = sc.spawn(|| (s.r.batch(long()), Instant::now()));
            t.until("it works", |t| t.state["state"] == "working");
            let pressed = Instant::now();
            assert_eq!(b.post(what), 204);
            let ((r, a), ended) = run.join().unwrap();
            assert!(ended - pressed < Duration::from_millis(1500), "{what}: {:?}", ended - pressed);
            assert!(matches!(r.failed.unwrap().error.code, Code::Cancelled | Code::ControlPaused), "{what}");
            assert!(what == "pause" || a.images.is_empty(), "{what}");
        });
        t.until("it says so", |t| t.state["state"] == state);
        assert!(what == "pause" || t.picture.is_none());
        assert!(!s.r.sim.held());
        assert!(eventually(|| view::Source::activity(&*s.r.obs).since(0).0.iter().any(|a| a.client == "you" && a.action == line)));
        if what == "drop" {
            let n = s.r.sim.inputs();
            assert_eq!(s.r.call(batch(json!([{ "do": "home" }]), "image")).unwrap_err().code, Code::ObserverUnavailable);
            assert_eq!(s.r.sim.inputs(), n);
        }
    }
}

// load

#[test]
fn ten_viewers_and_one_that_reads_slowly() {
    let (s, b, t) = started();
    let mut all = vec![t];
    let mut refused = 0;
    for _ in 0..9 {
        let t = b.stream();
        if t.code == 200 { all.push(t) } else { refused += 1 }
    }
    assert_eq!((all.len(), refused), (4, 6));
    // the first one reads nothing any more
    let mut slow = all.remove(0);
    let stop = AtomicBool::new(false);
    std::thread::scope(|sc| {
        let watch: Vec<_> = all.iter_mut().map(|t| sc.spawn(|| while !stop.load(Relaxed) { t.more() })).collect();
        let before: Vec<_> = (0..6).map(|i| s.r.good(json!([{ "do": "scroll", "direction": if i % 2 == 0 { "down" } else { "up" } }]))).collect();
        assert_eq!(before.len(), 6);
        stop.store(true, Relaxed);
        watch.into_iter().for_each(|w| w.join().unwrap());
    });
    assert!(all.iter().all(|t| t.pictures > 5 && !t.over), "{:?}", all.iter().map(|t| t.pictures).collect::<Vec<_>>());
    // it gets fewer pictures, and then the newest
    slow.run_for(Duration::from_secs(2));
    let last = all[0].picture.clone();
    all[0].run_for(Duration::from_secs(1));
    assert!(slow.over || all[0].picture == slow.picture || last == slow.picture);
    // whoever leaves makes room
    drop(slow);
    drop(all.pop());
    assert!(eventually(|| s.v.viewers() <= 2));
    assert_eq!(b.stream().code, 200);
}

/// Connections that never say anything take no place for long.
#[test]
fn silent_connections_are_ended() {
    let s = site_with(Limits { patience: Duration::from_millis(700), ..hands_on() });
    let b = Browser::open(&s.v);
    let silent: Vec<_> = (0..40).map(|_| TcpStream::connect(&b.host).unwrap()).collect();
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(b.get("").0, 200);
    drop(silent);
}

/// Not a check, a measurement: `--ignored --nocapture`.
#[test]
#[ignore]
fn what_a_viewer_costs() {
    let s = site();
    s.r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    let round = || {
        let (t, c) = (Instant::now(), cpu());
        for _ in 0..2 {
            s.r.good(json!([{ "do": "scroll", "direction": "down" }, { "do": "scroll", "direction": "up" }, { "do": "wait", "ms": 200 }, { "do": "scroll", "direction": "down" }, { "do": "scroll", "direction": "up" }]));
        }
        (t.elapsed(), cpu() - c)
    };
    round();
    for pass in 0..3 {
        let alone = round();
        let b = Browser::open(&s.v);
        let mut t = b.stream();
        let stop = AtomicBool::new(false);
        let (with, idle) = std::thread::scope(|sc| {
            let w = sc.spawn(|| {
                while !stop.load(Relaxed) {
                    t.more();
                }
                t.pictures
            });
            let r = round();
            let (at, c) = (Instant::now(), cpu());
            std::thread::sleep(Duration::from_secs(5));
            let idle = (cpu() - c).as_secs_f64() / at.elapsed().as_secs_f64();
            stop.store(true, Relaxed);
            println!("pass {pass}: {} pictures", w.join().unwrap());
            (r, idle)
        });
        println!("pass {pass}: alone {alone:.1?}, with a viewer {with:.1?} (time, CPU of this process with the simulated phone); a screen at rest with a viewer {:.1}% of one processor", idle * 100.0);
        drop((b, t));
        assert!(eventually(|| s.v.viewers() == 0));
    }
}

/// To look at with a browser of one's own: writes addresses to the file VIEW_ADDRESS and works for a minute. `--ignored`.
#[test]
#[ignore]
fn a_page_to_look_at() {
    let to = std::env::var("VIEW_ADDRESS").expect("VIEW_ADDRESS names a file");
    let s = site();
    s.r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    let all: Vec<_> = (0..4).map(|_| s.v.open().unwrap()).collect();
    std::fs::write(to, all.join("\n")).unwrap();
    let end = Instant::now() + Duration::from_secs(60);
    let mut n = 0;
    while Instant::now() < end && s.pressed.1.lock().unwrap().is_empty() {
        n += 1;
        let _ = s.r.batch(json!([{ "do": "scroll", "direction": if n % 2 == 1 { "down" } else { "up" } }, { "do": "wait", "ms": 700 }]));
        if n == 8 {
            s.r.sim.ui(|u| u.lock());
            std::thread::sleep(Duration::from_secs(8));
            s.r.sim.ui(|u| u.unlock());
        }
    }
    // the page after Drop
    std::thread::sleep(Duration::from_secs(5));
}

/// CPU time of this process.
fn cpu() -> Duration {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let mut t = [FILETIME::default(); 4];
    let [a, b, k, u] = &mut t;
    // SAFETY: four valid out pointers and the pseudo handle.
    unsafe { GetProcessTimes(GetCurrentProcess(), a, b, k, u) }.unwrap();
    let ns = |f: &FILETIME| ((f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64) * 100;
    Duration::from_nanos(ns(&t[2]) + ns(&t[3]))
}
