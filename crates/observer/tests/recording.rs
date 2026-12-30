//! Recordings made while an agent works, read back picture by picture. The simulated phone's screen goes through the real
//! recorder, at 1/8 size. Spotlight and the app switcher have a black square that no other screen has.

mod common;
#[path = "common/filmed.rs"]
mod filmed;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use common::*;
use filmed::{Filmed, film};
use observer::{Config, Observer};
use pipe::{Answer, Service};
use proto::wire::Call;
use proto::*;
use serde_json::{Value, json};
use testkit::{Place, Sim};

struct Set {
    r: Rig,
    dir: film::TempDir,
}

/// Home and other apps are allowed meanwhile, as they are for nobody yet.
fn set(name: &str) -> Set {
    set_with(name, true)
}

fn set_with(name: &str, past_home: bool) -> Set {
    set_late(name, past_home, Duration::ZERO, Duration::ZERO)
}

fn set_late(name: &str, past_home: bool, lag: Duration, closes: Duration) -> Set {
    set_as(name, lag, closes, Config { record_past_home: past_home, ..quick() })
}

fn set_as(name: &str, lag: Duration, closes: Duration, cfg: Config) -> Set {
    let sim = Sim::new(Default::default());
    sim.ui(|u| (u.marked, u.home_searches) = (true, true));
    let pc = pc(vec![sim.clone()]);
    // before the observer sees the phone: it asks once, and the simulated phone's own recorder writes no file
    *pc.camera.lock().unwrap() = Some(Filmed::eyes(&sim, lag, closes));
    let obs = Arc::new(Observer::new(pc.clone(), cfg));
    let user = User::default();
    user.sits_at(&obs, |_| Some(true));
    let r = Rig { pc, sim, obs, me: client(1, "tester"), user };
    Set { r, dir: film::TempDir::new(name) }
}

impl Set {
    fn file(&self) -> PathBuf {
        self.dir.0.join("a.mp4")
    }
    fn start(&self, more: Value) -> Result<Answer> {
        let mut v = json!({ "action": "start", "to": self.file().display().to_string() });
        v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        self.r.call(Call::Record { phone: None, cmd: serde_json::from_value(v).unwrap() })
    }
    fn stop(&self) -> Answer {
        self.r.call(Call::Record { phone: None, cmd: RecordCmd::Stop }).unwrap()
    }
    /// In Settings, records while `actions` run one call each, and then a moment longer.
    fn during(&self, actions: &[Value]) -> (Answer, Vec<film::Shown>) {
        self.r.good(json!([{ "do": "open_app", "name": "Settings" }]));
        self.start(json!({})).unwrap();
        std::thread::sleep(Duration::from_millis(900));
        for a in actions {
            self.r.good(json!([a]));
        }
        std::thread::sleep(Duration::from_millis(900));
        let a = self.stop();
        (a, film::video(&self.file()))
    }
}

/// The black square, in pixels of the video. It is 5 points from the edge, and 40 points large.
fn is_private(p: &film::Shown) -> bool {
    let at = |x: f32, y: f32| p.luma[(y * 926.0 * 3.0 / 8.0) as usize * p.width + (x * 3.0 / 8.0) as usize];
    // in the middle of it, clear of its soft edges
    [(400.0, 0.3 + 0.015), (408.0, 0.3 + 0.022), (414.0, 0.3 + 0.03)].iter().all(|&(x, y)| at(x, y) < 40)
}

/// The sky of the Home Screen, or the white of an app.
fn ends_on(v: &[film::Shown], place: &str) {
    let l = v.last().unwrap();
    let p = l.luma[200 * l.width + 2];
    let home = p.abs_diff(133) < 12;
    assert_eq!(home, place == "home", "{place}: {p}");
}

fn check(name: &str, actions: &[Value], last: &str) {
    let s = set(name);
    let (a, v) = s.during(actions);
    let all = || v.iter().map(|p| format!("{:.3}-{:.3}{}", p.from, p.to, if is_private(p) { " PRIVATE" } else { "" })).collect::<Vec<_>>();
    assert!(!v.iter().any(is_private), "{name}: private pictures: {:?}, {}, now in {:?}", all(), a.body, s.r.sim.ui(|u| u.place.clone()));
    assert!(a.body["hidden"].as_array().is_some_and(|h| !h.is_empty()), "{name}: {}", a.body);
    ends_on(&v, last);
}

/// Without this the others would prove nothing: a recording that nobody told holds the square.
#[test]
fn the_square_is_seen_where_nothing_is_hidden() {
    let s = set("square");
    s.r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    s.start(json!({})).unwrap();
    std::thread::sleep(Duration::from_millis(700));
    // as when the user opens it
    s.r.sim.ui(|u| u.spotlight());
    std::thread::sleep(Duration::from_millis(900));
    s.stop();
    let v = film::video(&s.file());
    assert!(v.iter().any(is_private) && !is_private(&v[0]));
}

#[test]
fn home_and_opening_apps_go_on_during_a_recording() {
    check("home", &[json!({ "do": "home" })], "home");
    check("open", &[json!({ "do": "open_app", "name": "Notes" })], "app");
    check("url", &[json!({ "do": "open_url", "url": "example.com" })], "app");
}

/// Pictures that take their time, as on a busy PC. What proves that Spotlight is gone has got to the recorder by then.
#[test]
fn a_recorder_that_lags_behind_shows_no_spotlight() {
    let s = set_late("lag", true, Duration::from_millis(150), Duration::ZERO);
    let (_, v) = s.during(&[json!({ "do": "open_app", "name": "Notes" })]);
    assert!(!v.iter().any(is_private), "{} of {}", v.iter().filter(|p| is_private(p)).count(), v.len());
    ends_on(&v, "app");
}

#[test]
fn home_that_leads_back_to_spotlight_is_not_seen_doing_so() {
    let s = set("back");
    s.r.sim.ui(|u| u.home_to_spotlight = true);
    let (_, v) = s.during(&[json!({ "do": "home" }), json!({ "do": "open_app", "name": "Notes" }), json!({ "do": "home" })]);
    assert!(!v.iter().any(is_private));
    ends_on(&v, "home");
}

#[test]
fn a_slow_or_deaf_spotlight_is_not_seen_either() {
    for (name, slow, deaf) in [("slow", 1.0, 0), ("deaf", 0.0, 1)] {
        let s = set(name);
        s.r.good(json!([{ "do": "open_app", "name": "Settings" }]));
        s.r.sim.ui(|u| (u.spotlight_slow, u.deaf) = (slow, deaf));
        s.start(json!({})).unwrap();
        s.r.good(json!([{ "do": "open_app", "name": "Notes" }]));
        std::thread::sleep(Duration::from_millis(900));
        s.stop();
        let v = film::video(&s.file());
        assert!(!v.iter().any(is_private), "{name}");
        ends_on(&v, "app");
    }
}

#[test]
fn spotlight_on_purpose() {
    check("spotlight", &[json!({ "do": "spotlight" }), json!({ "do": "home" })], "home");
}

/// The switch lets Home and other apps through, and nothing of the system.
#[test]
fn some_things_stay_refused_whatever_is_allowed() {
    for past_home in [true, false] {
        let s = set_with("refusals", past_home);
        s.r.good(json!([{ "do": "home" }, { "do": "open_app", "name": "Settings" }]));
        s.start(json!({})).unwrap();
        let mut all = vec![
            json!({ "do": "app_switcher" }),
            json!({ "do": "system_menu", "item": "app_switcher" }),
            json!({ "do": "system_menu", "item": "notification_center" }),
            json!({ "do": "system_menu", "item": "control_center" }),
            json!({ "do": "key", "keys": "globe+h" }),
            json!({ "do": "type", "text": "4111 1111", "sensitive": true }),
        ];
        if !past_home {
            all.extend([json!({ "do": "home" }), json!({ "do": "open_app", "name": "Notes" }), json!({ "do": "open_url", "url": "example.com" }), json!({ "do": "spotlight" }), json!({ "do": "key", "keys": "cmd+space" })]);
        }
        let n = s.r.sim.inputs() - s.r.sim.nudges();
        for a in all {
            let (b, _) = s.r.batch(json!([a]));
            let e = b.failed.unwrap_or_else(|| panic!("{a} went through")).error;
            assert!(e.code == Code::NotPermitted && e.detail.contains("ecording"), "{a}: {e:?}");
        }
        assert_eq!(s.r.sim.inputs() - s.r.sim.nudges(), n, "something was sent");
        assert!(s.r.obs.status().busy, "the recording goes on");
        s.stop();
    }
}

#[test]
fn keys_and_fingers_that_open_spotlight() {
    check("key", &[json!({ "do": "home" }), json!({ "do": "key", "keys": "cmd+space" }), json!({ "do": "home" })], "home");
    check("keyhome", &[json!({ "do": "key", "keys": "cmd+h" }), json!({ "do": "home" })], "home");
    check("button", &[json!({ "do": "home" }), json!({ "do": "tap", "text": "Search" }), json!({ "do": "open_app", "name": "Notes" })], "app");
    check("pull", &[json!({ "do": "home" }), json!({ "do": "swipe", "direction": "down" }), json!({ "do": "home" })], "home");
}

/// Ends the running step with Spotlight up, and leaves it up for a while. The end of a step proves nothing.
fn stays_still(name: &str, end: impl FnOnce(&Set)) {
    let s = set(name);
    s.r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    s.start(json!({})).unwrap();
    std::thread::sleep(Duration::from_millis(900));
    end(&s);
    assert_eq!(s.r.sim.ui(|u| u.place.clone()), Place::Spotlight, "{name}: the case is not the one to test");
    let status = || s.r.call(Call::Record { phone: None, cmd: RecordCmd::Status }).unwrap().body;
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(status()["stands_still"], true, "{name}");
    s.r.sim.heal();
    s.r.good(json!([{ "do": "home" }]));
    assert_eq!(status()["stands_still"], false, "{name}");
    std::thread::sleep(Duration::from_millis(900));
    s.stop();
    let v = film::video(&s.file());
    assert!(!v.iter().any(is_private), "{name}");
    ends_on(&v, "home");
}

fn wait_for_spotlight(s: &Set) -> bool {
    s.r.sim.ui(|u| u.place == Place::Spotlight)
}

#[test]
fn a_step_that_was_cancelled_in_spotlight_does_not_let_it_go_on() {
    stays_still("cancel", |s| {
        let a = s.r.call_as(&s.r.me, batch(json!([{ "do": "open_app", "name": "Notes" }]), "none"), &|| wait_for_spotlight(s)).unwrap();
        assert!(a.body["ok"] == false, "{}", a.body);
    });
}

#[test]
fn a_step_that_failed_in_spotlight_does_not_let_it_go_on() {
    stays_still("fail", |s| {
        std::thread::scope(|t| {
            t.spawn(|| {
                while !wait_for_spotlight(s) {
                    std::thread::sleep(Duration::from_millis(2));
                }
                s.r.sim.fault(testkit::Fault::BluetoothLost);
            });
            let (b, a) = s.r.batch(json!([{ "do": "open_app", "name": "Notes" }]));
            assert!(!b.ok && a.images.is_empty(), "{b:?}");
        });
    });
}

/// The rest works as without a recording, and nothing stands still for it.
#[test]
fn other_steps_go_on() {
    let s = set("steps");
    s.r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    let a = s.start(json!({})).unwrap();
    assert!(a.body["note"].as_str().unwrap().contains("600 s"), "{}", a.body);
    let b = s.r.good(json!([{ "do": "tap", "text": "General" }, { "do": "wait_for", "text": "About" }]));
    assert!(!b.notes.iter().any(|n| n.contains("stands still")), "{b:?}");
    s.stop();
}

#[test]
fn a_step_that_was_refused_before_anything_went_out_stops_nothing() {
    let s = set("refused");
    s.r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    s.start(json!({})).unwrap();
    s.r.good(json!([{ "do": "home" }]));
    // it would be no app, and so maybe the way to Spotlight
    let (b, _) = s.r.batch(json!([{ "do": "tap", "text": "Not there", "timeout_ms": 200 }]));
    assert!(b.failed.is_some_and(|f| !f.sent) && !b.notes.iter().any(|n| n.contains("stands still")));
    s.stop();
}

/// An icon of the Home Screen is no reason to stop.
#[test]
fn an_app_opened_by_its_icon_is_recorded_at_once() {
    let s = set("icon");
    s.r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    s.start(json!({})).unwrap();
    s.r.good(json!([{ "do": "home" }]));
    let b = s.r.good(json!([{ "do": "tap", "text": "Notes" }, { "do": "wait_for", "stable": true }]));
    assert_eq!(s.r.stack(), ["Notes"]);
    assert!(!b.notes.iter().any(|n| n.contains("stands still")), "{b:?}");
    std::thread::sleep(Duration::from_millis(900));
    s.stop();
    ends_on(&film::video(&s.file()), "app");
}

#[test]
fn the_agent_hears_that_it_stands_still() {
    let s = set("told");
    s.r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    s.start(json!({})).unwrap();
    let (b, a) = s.r.batch(json!([{ "do": "spotlight" }]));
    // of Spotlight itself nothing is given before something was typed, recording or not
    assert!(b.ok && a.images.is_empty() && b.notes.iter().any(|n| n.contains("stands still")), "{b:?}");
    let status = || s.r.call(Call::Record { phone: None, cmd: RecordCmd::Status }).unwrap().body;
    assert_eq!(status()["stands_still"], true);
    s.r.good(json!([{ "do": "home" }]));
    assert_eq!(status()["stands_still"], false);
    s.stop();
    // it can't begin there
    s.r.good(json!([{ "do": "spotlight" }]));
    std::fs::remove_file(s.file()).unwrap();
    let e = s.start(json!({})).unwrap_err();
    assert!(e.code == Code::NotPermitted && e.detail.contains("open_app") && !s.file().exists(), "{e:?}");
    s.r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    s.start(json!({})).unwrap();
}

#[test]
fn it_ends_after_its_time_with_a_strip_and_without_replacing_anything() {
    let s = set("limit");
    s.r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    for bad in [json!({ "seconds": 0 }), json!({ "seconds": 7201 }), json!({ "frames": 1 }), json!({ "frames": 7 }), json!({ "to": "a.mp4" }), json!({ "to": s.dir.0.join("a.exe").display().to_string() })] {
        assert_eq!(s.start(bad.clone()).unwrap_err().code, Code::BadRequest, "{bad}");
    }
    s.start(json!({ "seconds": 2, "frames": 3 })).unwrap();
    s.r.good(json!([{ "do": "tap", "text": "General" }]));
    std::thread::sleep(Duration::from_millis(3000));
    assert!(!s.r.obs.status().busy);
    let a = s.stop();
    assert!(a.body["note"].as_str().unwrap().contains("2 s, its limit") && a.body["seconds"] == 2.0, "{}", a.body);
    // the two pages, and maybe one of them sliding in
    assert!(a.images.len() == 1 && (2..=3).contains(&a.body["moments"].as_array().unwrap().len()), "{}", a.body);
    assert!((film::video(&s.file()).last().unwrap().to - 2.0).abs() < 0.05);
    assert!(s.start(json!({})).unwrap_err().detail.contains("exists already"));
}

#[test]
fn a_client_that_leaves_ends_it_with_a_whole_file() {
    let s = set("gone");
    s.r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    s.start(json!({})).unwrap();
    std::thread::sleep(Duration::from_millis(900));
    s.r.obs.client_gone(&s.r.me);
    assert!(!film::video(&s.file()).is_empty());
    assert!(s.stop().body["note"].as_str().unwrap().contains("has left"));
    assert_eq!(s.r.sim.ui(|u| u.place.clone()), Place::App("Settings".into()));
}

/// A square on a picture: Spotlight and the app switcher from 0.3 of the height, the Home Screen from 0.5.
fn has_square(p: &film::Shown, top: f32) -> bool {
    let at = |x: f32, y: f32| p.luma[((y * 926.0 + 20.0) * 3.0 / 8.0) as usize * p.width + (x * 3.0 / 8.0) as usize];
    [402.0, 408.0, 414.0].iter().all(|&x| at(x, top) < 40)
}

/// Not promised to anybody, but it has to work where it can: the first page of the Home Screen, and Spotlight as `open_app`
/// left it.
#[test]
fn the_home_screen_that_comes_by_itself_ends_it_and_is_not_in_it() {
    for (name, from_icon) in [("byhand", true), ("ended", false)] {
        let s = set_with(name, false);
        s.r.good(json!([{ "do": "home" }, { "do": "open_app", "name": "Settings" }]));
        // iOS goes back to Spotlight only for a while after an opening from there
        s.r.sim.ui(|u| u.home_to_spotlight = !from_icon);
        s.start(json!({})).unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        s.r.sim.ui(|u| u.home());
        std::thread::sleep(Duration::from_millis(1500));
        let a = s.stop();
        assert!(a.body["note"].as_str().is_some_and(|n| n.contains("without an input")), "{name}: {}", a.body);
        let v = film::video(&s.file());
        assert!(!v.is_empty() && !v.iter().any(|p| has_square(p, 0.3) || has_square(p, 0.5)), "{name}");
    }
}

/// It ends by itself, and closing the file takes a moment. Whoever asks for it in that moment gets it all the same, with the
/// reason; so does who asks later, whatever else looked meanwhile.
#[test]
fn a_file_that_is_just_being_closed_is_not_lost() {
    for (name, later) in [("closing", 0), ("closinglater", 3000)] {
        let s = set_late(name, false, Duration::ZERO, Duration::from_millis(2500));
        s.r.good(json!([{ "do": "home" }, { "do": "open_app", "name": "Settings" }]));
        s.r.sim.ui(|u| u.home_to_spotlight = false);
        s.start(json!({})).unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        s.r.sim.ui(|u| u.home());
        let status = || s.r.call(Call::Record { phone: None, cmd: RecordCmd::Status }).unwrap().body;
        let end = std::time::Instant::now() + Duration::from_secs(10);
        while status()["recording"] == true {
            assert!(std::time::Instant::now() < end, "the net did not end it");
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(later));
        let a = s.r.call(Call::Record { phone: None, cmd: RecordCmd::Stop }).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert!(a.body["file"].as_str().is_some_and(|f| f.ends_with("a.mp4")) && a.body["note"].as_str().is_some_and(|n| n.contains("without an input")), "{name}: {}", a.body);
        assert!(!film::video(&s.file()).is_empty());
        // once
        assert!(s.r.call(Call::Record { phone: None, cmd: RecordCmd::Stop }).is_err(), "{name}");
    }
}

/// Every app and page the simulated phone has, each long enough for two looks.
#[test]
fn ordinary_pages_do_not_end_it() {
    let s = set_with("pages", false);
    s.r.good(json!([{ "do": "home" }, { "do": "open_app", "name": "Settings" }]));
    s.start(json!({})).unwrap();
    let mut pages: Vec<Vec<&'static str>> = testkit::APPS.iter().map(|a| vec![a.0]).collect();
    pages.extend(["1Tap", "2Scr", "3Key", "4Txt", "5Pag", "6Drg", "7Btn", "8Nav", "9Reel"].map(|t| vec!["InputProbe", t]));
    pages.extend(["General", "Privacy & Security", "Accessibility", "Home Screen", "Search", "Wallpaper"].map(|t| vec!["Settings", t]));
    for p in pages {
        s.r.sim.ui(|u| {
            u.open_app(p[0]);
            u.stack = p.clone();
        });
        std::thread::sleep(Duration::from_millis(2300));
        let b = s.r.call(Call::Record { phone: None, cmd: RecordCmd::Status }).unwrap().body;
        assert_eq!(b["recording"], true, "{p:?} ended it: {b}");
    }
    s.stop();
}

/// Nobody fetched it with `stop`: the file is there, and somebody has to hear where.
#[test]
fn a_new_one_tells_of_the_last_one_that_ended_by_itself() {
    let s = set("before");
    s.r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    s.start(json!({ "seconds": 1 })).unwrap();
    std::thread::sleep(Duration::from_millis(2500));
    assert!(s.file().exists());
    // one that can't begin loses nothing
    assert_eq!(s.start(json!({})).unwrap_err().code, Code::BadRequest);
    let next = s.dir.0.join("b.mp4").display().to_string();
    let a = s.start(json!({ "to": next })).unwrap();
    let note = a.body["note"].as_str().unwrap();
    assert!(note.contains(&s.file().display().to_string()) && note.contains("its limit"), "{note}");
    assert_eq!(a.body["file"], next.as_str());
    let a = s.stop();
    assert!(a.body["file"] == next.as_str() && a.body.get("note").is_none(), "{}", a.body);
}

/// How long Spotlight stays after its result was tapped and has disappeared: that changes much of the picture, and the chosen
/// row is gone. The last one never opens the app.
const LINGERS: [f64; 6] = [0.3, 0.8, 1.5, 2.5, 4.0, 999.0];

/// Nobody has the switch for this: the recording begins right after the app was opened.
#[test]
fn a_recording_right_after_an_app_was_opened_has_no_spotlight() {
    let bad = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|t| {
        for (i, (lingers, slow)) in LINGERS.iter().flat_map(|l| [(*l, 0.0), (*l, 1.0)]).chain([(0.0, 1.0), (0.0, 2.0)]).enumerate() {
            let bad = &bad;
            t.spawn(move || {
                let s = set_with(&format!("after{i}"), false);
                s.r.good(json!([{ "do": "open_app", "name": "Settings" }]));
                s.r.sim.ui(|u| (u.rows_go, u.spotlight_slow) = (lingers, slow));
                let (b, _) = s.r.batch_observe(json!([{ "do": "open_app", "name": "Notes" }]), "none");
                let place = s.r.sim.ui(|u| u.place.clone());
                let started = s.start(json!({}));
                let what = format!("stays {lingers} s, slow {slow}: ok {}, then {place:?}, start {:?}", b.ok, started.as_ref().map(drop).map_err(|e| e.code));
                if started.is_ok() {
                    std::thread::sleep(Duration::from_millis(1500));
                    s.stop();
                    let v = film::video(&s.file());
                    let n = v.iter().filter(|p| is_private(p)).count();
                    println!("{what}, {n} of {} pictures private", v.len());
                    if n > 0 {
                        bad.lock().unwrap().push(what);
                    }
                } else {
                    println!("{what}");
                }
            });
        }
    });
    assert!(bad.lock().unwrap().is_empty(), "{:#?}", bad.lock().unwrap());
}

/// The picture and the words that the batch itself ends with, and those of the next look.
#[test]
fn an_answer_right_after_an_app_was_opened_has_no_spotlight() {
    let bad = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|t| {
        for (i, (lingers, slow)) in LINGERS.iter().flat_map(|l| [(*l, 0.0), (*l, 1.0)]).enumerate() {
            let bad = &bad;
            t.spawn(move || {
                let s = set_with(&format!("answer{i}"), false);
                for observe in ["image", "text"] {
                    s.r.sim.ui(|u| (u.rows_go, u.spotlight_slow) = (0.0, 0.0));
                    s.r.good(json!([{ "do": "open_app", "name": "Settings" }]));
                    s.r.sim.ui(|u| (u.rows_go, u.spotlight_slow) = (lingers, slow));
                    let (b, a) = s.r.batch_observe(json!([{ "do": "open_app", "name": "Notes" }]), observe);
                    let place = s.r.sim.ui(|u| u.place.clone());
                    let next = s.r.call(Call::Screen(serde_json::from_value(json!({ "force": true })).unwrap()));
                    let said = a.body.to_string();
                    let words = testkit::PRIVATE.iter().any(|p| p.split(' ').take(3).all(|w| said.contains(w)));
                    let seen = a.images.iter().filter(|i| shows_square(i)).count();
                    let after = next.iter().flat_map(|a| &a.images).filter(|i| shows_square(i)).count();
                    let what = format!("{observe}, stays {lingers} s, slow {slow}: ok {}, then {place:?}, private words {words}, private pictures {seen}, in the next look {after}", b.ok);
                    println!("{what}");
                    if words || seen + after > 0 {
                        bad.lock().unwrap().push(what);
                    }
                    // back out of it
                    s.r.sim.ui(|u| u.home());
                    std::thread::sleep(Duration::from_millis(2200));
                }
            });
        }
    });
    assert!(bad.lock().unwrap().is_empty(), "{:#?}", bad.lock().unwrap());
}

/// The black square of Spotlight, on a whole picture of the screen.
fn shows_square<D: AsRef<[u8]>>(i: &proto::wire::Image<D>) -> bool {
    let (px, w, h) = capture::jpeg::decode(i.data.as_ref(), capture::color::Rgb::Rgb).unwrap();
    let k = w as f32 / 428.0;
    let at = |x: f32, y: f32| ((y * k) as usize * w as usize + (x * k) as usize) * 3;
    // a cut-out has it elsewhere, and is no whole screen
    h as f32 > 900.0 * k && [(400.0, 0.0), (408.0, 6.0), (414.0, -6.0)].iter().all(|(x, y)| px[at(*x, 926.0 * 0.3 + 20.0 + y)] < 60)
}

/// Spotlight's key seems to do nothing, `open_app` gives up on it and goes for the icon, and only then it opens: up to 1.8 s
/// after a press. What comes later than 2 s nobody can tell from the user's own hand.
#[test]
fn a_spotlight_that_opens_after_everybody_gave_up_on_it_is_not_seen() {
    let bad = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|t| {
        for (i, (press, after)) in (1..=4u32).flat_map(|p| [300u64, 800, 1300, 1800].map(|a| (p, a))).enumerate() {
            let bad = &bad;
            t.spawn(move || {
                let s = set(&format!("late{i}"));
                s.r.good(json!([{ "do": "open_app", "name": "Settings" }]));
                s.start(json!({})).unwrap();
                std::thread::sleep(Duration::from_millis(900));
                s.r.sim.ui(|u| u.deaf = 99);
                let (went, over) = (std::sync::atomic::AtomicBool::new(false), std::sync::atomic::AtomicBool::new(false));
                let seq = std::sync::atomic::Ordering::SeqCst;
                std::thread::scope(|t| {
                    t.spawn(|| {
                        while s.r.sim.ui(|u| u.deaf) > 99 - press && !over.load(seq) {
                            std::thread::sleep(Duration::from_millis(2));
                        }
                        std::thread::sleep(Duration::from_millis(after));
                        s.r.sim.ui(|u| {
                            // no other press came meanwhile, or it is that one's turn
                            if u.deaf == 99 - press && u.place == Place::Home {
                                u.deaf = 0;
                                went.store(true, seq);
                                u.spotlight();
                            }
                        });
                    });
                    s.r.batch(json!([{ "do": "open_app", "name": "Notes" }]));
                    over.store(true, seq);
                });
                std::thread::sleep(Duration::from_millis(1500));
                let a = s.stop();
                let v = film::video(&s.file());
                let all: Vec<String> = v.iter().filter(|p| is_private(p)).map(|p| format!("{:.3}-{:.3}", p.from, p.to)).collect();
                let what = format!("{after} ms after press {press}: opened over Home {}, private {all:?}, hidden {}", went.load(seq), a.body["hidden"]);
                println!("{what}");
                if !all.is_empty() {
                    bad.lock().unwrap().push(what);
                }
            });
        }
    });
    assert!(bad.lock().unwrap().is_empty(), "{:#?}", bad.lock().unwrap());
}

/// The user presses the side button, or the phone locks by itself, in the middle of a recording. However late the news of it
/// comes, not one picture of what follows is in the file.
#[test]
fn a_phone_that_goes_off_is_cut_out_at_the_end() {
    let bad = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|t| {
        // how it tells: at once, late, not at all; and how long after it `stop` comes
        for (i, (tells, locks, wait)) in [Some(0.0), Some(0.8), None].into_iter().flat_map(|n| [(n, true), (n, false)]).flat_map(|(n, l)| [(n, l, 40), (n, l, 300), (n, l, 3000)]).enumerate() {
            let bad = &bad;
            t.spawn(move || {
                let s = set_with(&format!("off{i}"), false);
                s.r.good(json!([{ "do": "home" }, { "do": "open_app", "name": "Settings" }]));
                s.r.sim.ui(|u| (u.tells, u.lock_note) = (tells, Some("Mom: the code is 471147".into())));
                s.start(json!({})).unwrap();
                std::thread::sleep(Duration::from_millis(2500));
                s.r.sim.ui(|u| if locks { u.lock() } else { u.sleep() });
                std::thread::sleep(Duration::from_millis(wait));
                let what = format!("tells {tells:?}, {}, stop after {wait} ms", if locks { "locked" } else { "display off" });
                let a = match s.r.call(Call::Record { phone: None, cmd: RecordCmd::Stop }) {
                    Ok(a) => a,
                    Err(e) => return bad.lock().unwrap().push(format!("{what}: {e:?}")),
                };
                let v = film::video(&s.file());
                let dark = |p: &film::Shown| p.luma.iter().step_by(97).filter(|&&l| l < 20).count() > p.luma.len() / 97 / 2;
                let (seconds, off) = (v.last().map_or(0.0, |p| p.to), v.iter().filter(|p| is_private(p) || dark(p)).count());
                println!("{what}: {seconds:.2} s, {} pictures, {off} of them from after it, {}", v.len(), a.body["note"]);
                let told = a.body["note"].as_str().is_some_and(|n| n.contains("was locked or its display went off"));
                if off > 0 || !told || !(0.5..2.7).contains(&seconds) {
                    bad.lock().unwrap().push(format!("{what}: {seconds:.2} s, {off} pictures from after it, {}", a.body));
                }
            });
        }
    });
    assert!(bad.lock().unwrap().is_empty(), "{:#?}", bad.lock().unwrap());
}

/// The user opens an app that they have blocked. The phone's log says so up to 2 s later, and nobody else can. It also counts
/// when whoever records has let the phone go meanwhile.
#[test]
fn a_blocked_app_ends_it_and_is_not_in_it() {
    std::thread::scope(|t| {
        for (i, (late, held)) in [(0, true), (2000, true), (0, false), (2000, false)].into_iter().enumerate() {
            t.spawn(move || {
                let dir = film::TempDir::new(&format!("list{i}"));
                let lease = if held { Duration::from_secs(60) } else { Duration::from_millis(500) };
                let cfg = Config { blocked: observer::blocked::Blocked::at(dir.0.join("apps.json")), lease, ..quick() };
                let s = set_as(&format!("blocked{i}"), Duration::ZERO, Duration::ZERO, cfg);
                s.r.good(json!([{ "do": "home" }, { "do": "open_app", "name": "Notes" }]));
                s.start(json!({})).unwrap();
                std::thread::sleep(Duration::from_millis(4500));
                let on = s.r.call(Call::Record { phone: None, cmd: RecordCmd::Status }).unwrap();
                assert_eq!(on.body["recording"], true, "Notes is not blocked: {}", on.body);
                s.r.sim.ui(|u| {
                    (u.marked_app, u.tells_front) = (Some("Settings"), false);
                    u.go(Place::App("Settings".into()));
                });
                std::thread::sleep(Duration::from_millis(late));
                s.r.sim.ui(|u| u.tells_front = true);
                std::thread::sleep(Duration::from_millis(1500));
                let a = s.stop();
                let v = film::video(&s.file());
                let what = format!("line {late} ms late, held {held}: {}", a.body);
                assert!(!v.iter().any(is_private) && v.last().is_some_and(|p| p.to > 0.5), "{what}");
                let note = a.body["note"].as_str().unwrap_or_default();
                assert!(note.contains("blocked on this PC") && !note.contains("Settings"), "{what}");
            });
        }
    });
}

/// Nobody calls while the user has Spotlight open. The next call finds it, and what came since it opened is cut, not only
/// the last moment.
#[test]
fn what_the_user_opened_long_before_a_call_finds_it_is_cut_out() {
    let s = set_with("found-late", false);
    s.r.good(json!([{ "do": "home" }, { "do": "open_app", "name": "Notes" }]));
    s.start(json!({})).unwrap();
    std::thread::sleep(Duration::from_millis(3500));
    s.r.screen(json!({ "force": true })).unwrap();
    std::thread::sleep(Duration::from_millis(3500));
    s.r.sim.ui(|u| u.spotlight());
    std::thread::sleep(Duration::from_millis(5000));
    let e = s.r.screen(json!({ "force": true })).unwrap_err();
    assert_eq!(e.code, Code::Interrupted, "{e:?}");
    let a = s.stop();
    let v = film::video(&s.file());
    assert!(!v.iter().any(is_private) && v.last().is_some_and(|p| p.to > 3.0), "{}", a.body);
    assert!(a.body["note"].as_str().is_some_and(|n| n.contains("using the iPhone")), "{}", a.body);
}

/// The same for a picture that is saved: the phone has the last word before the file gets its name.
#[test]
fn a_picture_is_not_saved_once_the_phone_has_locked() {
    for wait in [0, 40, 400] {
        let s = set_with(&format!("offsave{wait}"), false);
        s.r.good(json!([{ "do": "open_app", "name": "Settings" }]));
        s.r.sim.ui(|u| u.tells = None);
        let to = s.dir.0.join("a.png").display().to_string();
        let sim = s.r.sim.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            sim.ui(|u| u.lock());
        });
        std::thread::sleep(Duration::from_millis(wait));
        let r = s.r.call(Call::Screen(serde_json::from_value(json!({ "save_to": to })).unwrap()));
        t.join().unwrap();
        // done before it locked, or nothing at all
        match r {
            Ok(_) => assert!(wait == 0 && !png_shows_square(&s.dir.0.join("a.png")), "{wait}"),
            Err(e) => assert!(!s.dir.0.join("a.png").exists(), "{wait}: {e:?}"),
        }
    }
}

fn png_shows_square(f: &std::path::Path) -> bool {
    let mut r = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(f).unwrap())).read_info().unwrap();
    let mut px = vec![0; r.output_buffer_size().unwrap()];
    let i = r.next_frame(&mut px).unwrap();
    let (n, k) = (i.color_type.samples(), i.width as f32 / 428.0);
    [(400.0, 0.0), (408.0, 6.0), (414.0, -6.0)].iter().all(|&(x, y)| px[(((926.0 * 0.3 + 20.0 + y) * k) as usize * i.width as usize + (x * k) as usize) * n] < 60)
}
