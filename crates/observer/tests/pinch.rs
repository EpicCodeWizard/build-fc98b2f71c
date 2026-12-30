//! Two real fingers: the user's switches are borrowed for them and always go back, and what is said is what the picture shows.

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use common::*;
use observer::{Config, Kept, Lent, Observer};
use phone::{Fingers, Hands};
use pipe::Service;
use proto::*;
use serde_json::{Value, json};
use testkit::{Fault, Rect, Rgb, Scene};

/// A drawing that two fingers enlarge and turn, about the point between them.
struct Map {
    scale: f32,
    degrees: f32,
    shift: (f32, f32),
    before: (f32, f32, (f32, f32)),
    most: f32,
    turns: bool,
    taps: u32,
}

impl Default for Map {
    fn default() -> Map {
        Map { scale: 1.0, degrees: 0.0, shift: (0.0, 0.0), before: (1.0, 0.0, (0.0, 0.0)), most: 20.0, turns: true, taps: 0 }
    }
}

fn turned((x, y): (f32, f32), k: f32, degrees: f32) -> (f32, f32) {
    let (s, c) = degrees.to_radians().sin_cos();
    (k * (c * x - s * y), k * (s * x + c * y))
}

impl testkit::Page for Map {
    fn draw(&self, s: &mut Scene, (w, h): (f32, f32), _: f64) {
        s.fill(Rect::new(0.0, 0.0, w, h), 0.0, Rgb(238, 236, 226));
        let mut seed = 7u32;
        let mut next = |n: f32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1 << 24) as f32 * n
        };
        for _ in 0..700 {
            let (p, d, c) = ((next(1700.0) - 640.0, next(2400.0) - 740.0), 6.0 + next(34.0), 20.0 + next(190.0));
            let q = turned(p, self.scale, self.degrees);
            let d = d * self.scale;
            let r = Rect::new(q.0 + self.shift.0 - d / 2.0, q.1 + self.shift.1 - d / 2.0, d, d);
            if r.x + d > 0.0 && r.y + d > 0.0 && r.x < w && r.y < h {
                s.fill(r, d / 2.0, Rgb(c as u8, c as u8, 200 - c as u8 / 2));
            }
        }
        s.fill(Rect::new(0.0, 0.0, w, 60.0), 0.0, Rgb(250, 250, 250));
        s.centred(w / 2.0, 48.0, 17.0, Rgb(0, 0, 0), true, "Harbour");
    }
    fn tap(&mut self, _: Option<u32>, _: (f32, f32), _: f64) {
        self.taps += 1;
    }
    fn pinch(&mut self, about: (f32, f32), to: (f32, f32), scale: f32, degrees: f32) {
        let (s0, d0, t0) = self.before;
        let k = (s0 * scale).clamp(0.2, self.most) / s0;
        let d = if self.turns { degrees } else { 0.0 };
        let q = turned((t0.0 - about.0, t0.1 - about.1), k, d);
        (self.scale, self.degrees, self.shift) = (s0 * k, d0 + d, (q.0 + to.0, q.1 + to.1));
    }
    fn pinched(&mut self) {
        self.before = (self.scale, self.degrees, self.shift);
    }
}

fn touch() -> Config {
    Config { touch: true, ..quick() }
}

/// The user agreed some time ago, the window is closed, and the map is in front.
fn on(m: Map) -> Rig {
    let r = rig_with(testkit::Config::default(), touch());
    r.pc.kept.lock().unwrap().insert("SIM-0001".into(), Kept { fingers: true, straight: true, ..Kept::default() });
    r.sim.ui(|u| {
        u.magnified = false;
        u.show(m);
    });
    r.screen(json!({ "force": true })).unwrap();
    r
}

fn mid() -> [f32; 2] {
    let k = 1280.0 / testkit::Model::PLUS.h;
    [214.0 * k, 500.0 * k]
}

fn pinch(scale: f64, degrees: f64) -> Value {
    json!({ "do": "pinch", "at": mid(), "scale": scale, "degrees": degrees })
}

fn switched(r: &Rig) -> Vec<String> {
    r.sim.calls().into_iter().filter_map(|c| c.strip_prefix("switch ").map(str::to_owned)).collect()
}

fn as_before(r: &Rig) -> bool {
    r.sim.ui(|u| u.assistive && !u.zoom) && r.pc.kept.lock().unwrap().values().all(|k| k.lent.is_none())
}

/// It is given back by a thread of its own.
#[track_caller]
fn comes_back(r: &Rig) {
    let end = Instant::now() + Duration::from_secs(30);
    while !as_before(r) {
        assert!(Instant::now() < end, "{:?}", switched(r));
        std::thread::sleep(Duration::from_millis(20));
    }
}

const ROUND: [&str; 4] = ["AssistiveTouch false", "Zoom true", "Zoom false", "AssistiveTouch true"];

#[test]
fn it_grows_and_turns_as_asked_and_the_switches_go_back() {
    let r = on(Map::default());
    let (b, _) = r.batch(json!([pinch(2.0, 0.0), pinch(1.0, -40.0), { "do": "tap", "at": mid() }]));
    assert!(b.ok, "{b:?}");
    let (scale, degrees, taps) = r.sim.ui(|u| { let m = u.page::<Map>(); (m.scale, m.degrees, m.taps) });
    assert!((scale / 2.0).ln().abs() < 0.12 && (degrees + 40.0).abs() < 6.0 && taps == 1, "{scale} {degrees} {taps}");
    assert!(b.notes.iter().filter(|n| n.starts_with("Measured: ")).count() == 2, "{:?}", b.notes);
    // both used the same change
    assert_eq!(switched(&r), ROUND);
    assert!(as_before(&r));
    let (b, _) = r.batch(json!([pinch(0.25, 0.0)]));
    let now = r.sim.ui(|u| u.page::<Map>().scale);
    assert!(b.ok && (now / scale / 0.25).ln().abs() < 0.15, "{now} {b:?}");
}

#[test]
fn it_says_what_came_and_not_what_was_asked() {
    let r = on(Map { most: 1.5, turns: false, ..Map::default() });
    let (b, _) = r.batch(json!([pinch(3.0, 0.0)]));
    assert!(b.ok && b.notes.iter().any(|n| n.contains("not what was asked for")), "{b:?}");
    // it can't get any larger, and it never turns
    for a in [pinch(2.0, 0.0), pinch(1.0, 60.0)] {
        let (b, _) = r.batch(json!([a]));
        assert_eq!(b.failed.expect("nothing happened").error.code, Code::NotConfirmed);
        assert!(as_before(&r));
    }
}

#[test]
fn without_the_users_yes_a_proof_or_a_cable_nothing_changes() {
    let r = on(Map::default());
    let refused = |r: &Rig, k: Kept| {
        r.pc.kept.lock().unwrap().insert("SIM-0001".into(), k);
        let (b, _) = r.batch(json!([pinch(2.0, 0.0)]));
        let f = b.failed.expect("it was done");
        assert!(!f.sent && switched(r).is_empty() && r.sim.ui(|u| u.gestures()) == [0; 4], "{f:?}");
        f.error
    };
    assert!(refused(&r, Kept::default()).detail.contains("setup"));
    assert!(refused(&r, Kept { fingers: true, ..Kept::default() }).detail.contains("setup"));
    let yes = Kept { fingers: true, straight: true, ..Kept::default() };
    // nothing can be written down, so nothing is borrowed
    r.pc.kept.lock().unwrap().insert("SIM-0001".into(), yes.clone());
    r.pc.unsaved.store(true, Relaxed);
    assert!(refused(&r, yes.clone()).detail.contains("write down"));
    r.pc.unsaved.store(false, Relaxed);
    r.sim.ui(|u| u.switch_silent = true);
    refused(&r, yes.clone());
    r.sim.ui(|u| u.switch_silent = false);
    // locked, and paused
    r.sim.ui(|u| {
        u.passcode = Some("904172".into());
        u.lock();
    });
    std::thread::sleep(Duration::from_millis(900));
    assert!(r.call(batch(json!([pinch(2.0, 0.0)]), "none")).map_or(true, |a| !serde_json::from_value::<BatchResult>(a.body).unwrap().ok));
    r.obs.paused(true);
    assert!(r.call(batch(json!([pinch(2.0, 0.0)]), "none")).is_err());
    assert!(switched(&r).is_empty());
}

#[test]
fn whatever_ends_it_the_switches_go_back() {
    // the phone goes away from Bluetooth, refuses to become a touch screen's phone, the user stops it, an app is put in front
    type Trouble = fn(&Rig);
    let all: [(&str, Trouble); 4] = [
        ("radio", |r| r.pc.no_touch.store(true, Relaxed)),
        ("lost", |r| r.sim.fault_after(r.sim.inputs() + 1, Fault::BluetoothLost)),
        ("pause", |r| {
            let (o, s) = (r.obs.clone(), r.sim.clone());
            std::thread::spawn(move || { while !s.touches() { std::thread::sleep(Duration::from_millis(2)); } o.paused(true) });
        }),
        ("stop", |r| {
            let (o, s) = (r.obs.clone(), r.sim.clone());
            std::thread::spawn(move || { while s.ui(|u| u.gestures()[2] == 0) && s.ui(|u| u.page::<Map>().scale) < 1.1 { std::thread::sleep(Duration::from_millis(2)); } o.stopping(); o.retire() });
        }),
    ];
    for (name, trouble) in all {
        let r = on(Map::default());
        trouble(&r);
        let done = r.call(batch(json!([pinch(3.0, 0.0), pinch(0.4, 0.0)]), "none")).is_ok_and(|a| serde_json::from_value::<BatchResult>(a.body).unwrap().ok);
        assert!(!done, "{name}");
        comes_back(&r);
        assert_eq!(switched(&r), ROUND, "{name}");
        assert!(r.pc.done.lock().unwrap().iter().any(|s| s == "mouse") || name == "stop", "{name}");
    }
}

#[test]
fn a_pulled_cable_or_a_dead_program_is_made_good_later() {
    let r = on(Map::default());
    let (pc, s) = (r.pc.clone(), r.sim.clone());
    let pull = std::thread::spawn(move || {
        while !s.touches() {
            std::thread::sleep(Duration::from_millis(2));
        }
        s.ui(|u| u.switch_refused = true);
        pc.change(0, |p| p.cable = false);
    });
    let _ = r.batch(json!([pinch(2.0, 0.0)]));
    pull.join().unwrap();
    assert!(!as_before(&r) && r.sim.ui(|u| !u.assistive && u.zoom), "nothing could be put back");
    r.sim.ui(|u| u.switch_refused = false);
    r.pc.change(0, |p| p.cable = true);
    comes_back(&r);

    // the note of a program that died in the middle, with the user's own Zoom on
    let r = on(Map::default());
    r.sim.ui(|u| (u.assistive, u.zoom) = (false, true));
    r.pc.kept.lock().unwrap().get_mut("SIM-0001").unwrap().lent = Some(Lent { assistive: true, zoom: true });
    let _next = Arc::new(Observer::new(r.pc.clone(), touch()));
    let end = Instant::now() + Duration::from_secs(30);
    while r.sim.ui(|u| !u.assistive) || r.pc.kept.lock().unwrap()["SIM-0001"].lent.is_some() {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(r.sim.ui(|u| u.zoom), "theirs stays on");
}

#[test]
fn setup_asks_once_tries_it_out_and_closes_the_window() {
    let next = |r: &Rig, yes: bool| r.setup(json!({ "action": "next", "confirm": yes })).unwrap();
    let asks = |s: &SetupResult| s.notes.iter().any(|n| n.contains("two fingers on this iPhone"));
    let kept = |r: &Rig| r.pc.kept.lock().unwrap().get("SIM-0001").cloned().unwrap_or_default();
    let new = || rig_with(testkit::Config::default(), Config { touch: true, ..waiting() });
    let r = new();
    // a yes to something else is none to this
    let s = next(&r, true);
    assert!(s.ready && s.needs_confirm && asks(&s) && switched(&r).is_empty(), "{s:?}");
    let s = next(&r, true);
    assert!(s.ready && !s.needs_confirm && s.notes.iter().any(|n| n.starts_with("Two fingers work")), "{s:?}");
    assert!(as_before(&r) && !r.sim.ui(|u| u.magnified) && kept(&r).fingers && kept(&r).straight);
    assert_eq!((switched(&r), r.sim.ui(|u| (u.gestures()[3], u.on_home.0, u.icons.clone()))), (ROUND.map(String::from).to_vec(), (2, r.sim.ui(|u| u.gestures()[1]), (0..r.sim.ui(|u| u.icons.len())).collect())));
    assert!(!asks(&next(&r, false)));

    // no is no, and it isn't asked again
    let r = new();
    assert!(next(&r, false).needs_confirm);
    for yes in [false, true] {
        assert!(!asks(&next(&r, yes)));
    }
    assert!(switched(&r).is_empty() && !kept(&r).fingers);

    // a yes that can't be written down changes nothing, and one that met a pause holds
    let r = new();
    next(&r, false);
    r.pc.unsaved.store(true, Relaxed);
    assert!(next(&r, true).notes.iter().any(|n| n.contains("could not write down")) && switched(&r).is_empty());
    let r = new();
    next(&r, false);
    let (o, s) = (r.obs.clone(), r.sim.clone());
    let j = std::thread::spawn(move || {
        while !s.touches() {
            std::thread::sleep(Duration::from_millis(2));
        }
        o.paused(true);
    });
    assert_eq!(r.setup(json!({ "action": "next", "confirm": true })).unwrap_err().code, Code::ControlPaused);
    j.join().unwrap();
    assert!(as_before(&r) && !kept(&r).straight);
    r.obs.paused(false);
    assert!(next(&r, false).notes.iter().any(|n| n.starts_with("Two fingers work")));

    // a window that can't be closed: said, and nothing is enlarged with fingers that land elsewhere
    let r = new();
    r.sim.ui(|u| u.stuck_window = true);
    next(&r, false);
    let s = next(&r, true);
    assert!(s.notes.iter().any(|n| n.starts_with("Two fingers don't work yet")) && !kept(&r).straight && as_before(&r), "{s:?}");
    r.sim.ui(|u| u.show(Map::default()));
    let (b, _) = r.batch(json!([pinch(2.0, 0.0)]));
    assert!(!b.ok && r.sim.ui(|u| u.page::<Map>().scale) == 1.0);

    // without a cable nobody is asked for what can't be done
    let r = new();
    r.pc.change(0, |p| (p.cable, p.wireless, p.services) = (false, true, true));
    assert!(!asks(&next(&r, false)));
}

#[test]
fn a_recording_is_not_broken_into() {
    let r = on(Map::default());
    phone::Eyes::record_start(&r.sim, std::path::Path::new("x.mp4"), false).unwrap();
    let (b, _) = r.batch(json!([pinch(2.0, 0.0)]));
    assert!(!b.ok && switched(&r).is_empty(), "{b:?}");
    assert!(Hands::ready(&r.sim));
}
