//! Touches in a turned app. iOS keeps them within the size that the app in front had when Bluetooth connected, so for a place
//! beyond that it is connected again: once, and never where that would harm. Over the cable the picture of such an app comes
//! upright, with everything in it on its side, and is turned before anybody looks at it.

mod common;

use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use common::*;
use phone::Eyes;
use pipe::Service;
use proto::*;
use serde_json::{Value, json};
use testkit::{Model, Page, Rgb, Scene};

/// A page that takes every touch, and looks different each time it is turned.
#[derive(Default)]
struct Pad {
    look: u8,
    mark: bool,
    from: (f32, f32),
    to: (f32, f32),
    ups: u32,
    wheel: f64,
    /// Shows that it was tapped, as an app does.
    answers: bool,
    /// Shows a word that somebody waits for.
    word: bool,
    taps: u32,
    /// How many of them had come by the time Bluetooth was connected again.
    taps_before: Option<u32>,
}

impl Page for Pad {
    fn draw(&self, s: &mut Scene, (w, h): (f32, f32), _: f64) {
        s.fill(testkit::Rect::new(0.0, 0.0, w, h), 0.0, [Rgb(255, 255, 255), Rgb(120, 180, 240), Rgb(90, 90, 90), Rgb(240, 200, 120)][self.look as usize % 4]);
        if self.mark {
            s.fill(testkit::Rect::new(20.0, h - 110.0, 110.0, 90.0), 0.0, Rgb(20, 20, 200));
        }
        if self.word {
            s.text(20.0, h - 40.0, 17.0, Rgb(20, 20, 20), false, "Go on");
        }
        // no words, but something that a scroll moves
        for i in 0..12 {
            s.fill(testkit::Rect::new(20.0, (i as f32 * 70.0 - self.wheel as f32).rem_euclid(h - 60.0), 60.0 + 20.0 * i as f32, 30.0), 0.0, Rgb(200, 40, 40));
        }
    }
    fn tap(&mut self, _: Option<u32>, _: (f32, f32), _: f64) {
        self.mark ^= self.answers;
        self.taps += 1;
    }
    fn down(&mut self, p: (f32, f32), _: f64) {
        self.from = p;
    }
    fn drag(&mut self, p: (f32, f32), _: f64) {
        self.to = p;
    }
    fn up(&mut self, _: (f32, f32), _: f64) {
        self.ups += 1;
    }
    fn wheel(&mut self, _: (f32, f32), down: f64, _: f64, _: f64) {
        self.wheel += down;
    }
}

struct T(Rig, f32);

/// The page in front, upright, as it was when Bluetooth connected.
fn open(model: Model) -> T {
    rig_of(rig_on(model))
}

fn rig_of(r: Rig) -> T {
    r.sim.ui(|u| u.show(Pad::default()));
    let v = r.screen(json!({ "force": true })).unwrap().0;
    // only now it surely sends pictures
    r.sim.shown();
    let k = v.width as f32 / r.sim.ui(|u| u.size().0);
    T(r, k)
}

impl T {
    /// The app turns; the picture that the phone sends stays upright.
    fn turn(&self, q: u8) {
        self.0.sim.ui(|u| {
            u.says_turned = q;
            u.page::<Pad>().look = q;
        });
        self.0.sim.shown();
        self.0.screen(json!({ "force": true })).unwrap();
    }
    /// In points: `x` of the app's short side and `y` of its long one, from where its content begins.
    fn spot(&self, x: f32, y: f32) -> (f32, f32) {
        let (w, h) = self.0.sim.ui(|u| u.size());
        if w > h { (w * y, h * x) } else { (w * x, h * y) }
    }
    fn at(&self, x: f32, y: f32) -> Value {
        let p = self.spot(x, y);
        json!([p.0 * self.1, p.1 * self.1])
    }
    fn run(&self, a: Value) -> BatchResult {
        self.0.screen(json!({ "force": true })).unwrap();
        self.0.batch(json!([a])).0
    }
    fn tap(&self, x: f32, y: f32) -> BatchResult {
        self.run(json!({ "do": "tap", "at": self.at(x, y) }))
    }
    /// It landed where it was sent.
    fn hits(&self, x: f32, y: f32) -> BatchResult {
        let b = self.tap(x, y);
        assert!(b.ok, "{x} {y}: {b:?}");
        let (to, p) = (self.spot(x, y), *self.0.sim.ui(|u| u.landed.clone()).last().unwrap());
        assert!((p.0 - to.0).abs() < 1.5 && (p.1 - to.1).abs() < 1.5, "sent {to:?}, landed {p:?}");
        b
    }
    /// Refused or failed, and no finger came down.
    fn stops(&self, a: Value, code: Code) -> Error {
        let n = self.0.sim.ui(|u| u.touches);
        let f = self.run(a.clone()).failed.unwrap_or_else(|| panic!("{a} went through"));
        assert!(f.error.code == code && !f.sent, "{a}: {f:?}");
        assert_eq!(self.0.sim.ui(|u| u.touches), n, "{a}");
        f.error
    }
}

const FAR: [(f32, f32); 3] = [(0.5, 0.55), (0.2, 0.75), (0.8, 0.95)];

#[test]
fn a_far_tap_connects_once_and_lands_right_both_ways() {
    for model in Model::ALL {
        let t = open(model);
        // taps that nothing answers are remarked on
        t.0.sim.ui(|u| u.page::<Pad>().answers = true);
        t.hits(0.5, 0.9);
        t.turn(3);
        // near: iOS puts it where it belongs, so nothing is done for it
        t.hits(0.5, 0.2);
        assert_eq!(t.0.pc.renewed(), 0, "{model:?}");
        let b = t.hits(0.5, 0.6);
        assert!(b.notes.iter().any(|n| n.contains("connected again") && n.contains(" s ")), "{:?}", b.notes);
        for (x, y) in FAR {
            let b = t.hits(x, y);
            assert!(b.notes.is_empty(), "{model:?} {x} {y}: {:?}", b.notes);
        }
        assert_eq!(t.0.pc.renewed(), 1);
        // upright again it is the other way round
        t.turn(0);
        t.hits(0.5, 0.2);
        assert_eq!(t.0.pc.renewed(), 1);
        FAR.iter().for_each(|&(x, y)| drop(t.hits(x, y)));
        assert_eq!(t.0.pc.renewed(), 2);
        // and back
        t.turn(3);
        t.hits(0.5, 0.7);
        assert_eq!(t.0.pc.renewed(), 3);
    }
}

/// Which half is safe there nobody has measured, so none counts as safe.
#[test]
fn turned_the_other_way_every_place_waits_for_the_new_connection() {
    let t = open(Model::PLUS);
    t.turn(1);
    for (x, y) in [(0.5, 0.2), (0.5, 0.8), (0.3, 0.5)] {
        t.hits(x, y);
    }
    assert_eq!(t.0.pc.renewed(), 1);
    // over to the other side: the same size
    t.turn(3);
    t.hits(0.5, 0.8);
    assert_eq!(t.0.pc.renewed(), 1);
}

/// A picture that turns along, as over Wi-Fi.
#[test]
fn a_picture_that_turned_too() {
    for q in [1, 3] {
        let t = open(Model::PRO);
        t.0.sim.ui(|u| u.rotation = q);
        t.0.sim.shown();
        t.hits(0.5, 0.2);
        assert_eq!(t.0.pc.renewed(), 0);
        t.hits(0.5, 0.8);
        t.hits(0.3, 0.6);
        assert_eq!(t.0.pc.renewed(), 1, "{q}");
    }
}

#[test]
fn a_drag_across_connects_before_it_begins_and_a_scroll_never() {
    let t = open(Model::PLUS);
    t.turn(3);
    let b = t.run(json!({ "do": "scroll", "direction": "down", "amount": 0.3, "at": { "at": t.at(0.5, 0.7) } }));
    assert_eq!(t.0.pc.renewed(), 0, "{b:?}");
    t.0.sim.ui(|u| assert!(u.touches == 0 && u.page::<Pad>().wheel > 0.0));
    let b = t.run(json!({ "do": "drag", "from": { "at": t.at(0.5, 0.3) }, "to": { "at": t.at(0.5, 0.6) } }));
    assert!(b.ok, "{b:?}");
    let (from, to) = (t.spot(0.5, 0.3), t.spot(0.5, 0.6));
    t.0.sim.ui(|u| {
        let p = u.page::<Pad>();
        assert!((p.from.0 - from.0).abs() < 2.0 && (p.to.0 - to.0).abs() < 2.0 && (p.to.1 - to.1).abs() < 2.0, "{:?} {:?}", p.from, p.to);
        assert_eq!(p.ups, 1);
    });
    assert_eq!(t.0.pc.renewed(), 1);
}

#[test]
fn it_never_connects_where_that_would_harm() {
    let t = open(Model::PLUS);
    t.turn(3);
    let far = json!({ "do": "tap", "at": t.at(0.5, 0.8) });
    // a recording would show it
    t.0.sim.record_start(std::path::Path::new("never-written.mp4"), false).unwrap();
    assert!(t.stops(far.clone(), Code::NotPermitted).detail.contains("recording"));
    t.0.sim.record_stop().unwrap();
    // a finger is down
    let (near, there) = (t.at(0.5, 0.2), t.at(0.5, 0.6));
    t.0.screen(json!({ "force": true })).unwrap();
    let (b, _) = t.0.batch(json!([{ "do": "press", "at": near }, { "do": "move", "at": there }]));
    let f = b.failed.unwrap();
    assert!(f.index == 1 && f.error.code == Code::NotPermitted && f.error.detail.contains("release"), "{f:?}");
    assert!(!t.0.sim.held());
    assert_eq!(t.0.pc.renewed(), 0);
    // the phone doesn't say how it is turned: nobody knows what a new connection would be good for
    t.0.sim.ui(|u| u.turn_unknown = true);
    t.stops(far.clone(), Code::NotPermitted);
    assert_eq!(t.0.pc.renewed(), 0);
    t.0.sim.ui(|u| u.turn_unknown = false);
    t.hits(0.5, 0.8);
    assert_eq!(t.0.pc.renewed(), 1);
}

/// All phones of this PC share the services. On one of them an app has turned, so a tap needs a new connection; on the other
/// somebody waits for a word, then taps. The word shows as soon as our tap has `waited` for that phone for a while, or only when it
/// has its answer.
fn while_the_other_works(limit: Duration, waited: bool) -> (BatchResult, [Pad; 2], usize) {
    use testkit::{Config, Sim};
    let ids = std::sync::Arc::<std::sync::atomic::AtomicU64>::default();
    let sims: Vec<Sim> = (0..2).map(|i| Sim::sharing_ids(Config { udid: format!("SIM-{i}"), name: format!("Phone {i}"), ..Config::default() }, ids.clone())).collect();
    let pc = pc(sims.clone());
    *pc.meanwhile.lock().unwrap() = Some(|u| {
        let p = u.page::<Pad>();
        p.taps_before = p.taps_before.or(Some(p.taps));
    });
    let mut cfg = quick();
    cfg.pace.others = limit;
    let obs = std::sync::Arc::new(observer::Observer::new(pc.clone(), cfg));
    let call = |who: &pipe::Client, phone: &str, a: Value| {
        let c = proto::wire::Call::Batch(BatchArgs { phone: Some(phone.into()), actions: serde_json::from_value(a).unwrap(), observe: Some(Observe::None), ..BatchArgs::default() });
        let a = obs.call(who, c, &|_, _, _| {}, &|| false).unwrap();
        serde_json::from_value::<BatchResult>(a.body).unwrap()
    };
    let (me, other) = (client(1, "me"), client(2, "other"));
    sims.iter().for_each(|s| s.ui(|u| u.show(Pad::default())));
    assert!(call(&me, "SIM-0", json!([{ "do": "wait", "ms": 50 }])).ok);
    sims[0].ui(|u| {
        u.says_turned = 3;
        u.page::<Pad>().look = 3;
    });
    sims[0].shown();
    let say = || sims[1].ui(|u| u.page::<Pad>().word = true);
    let far = json!([{ "do": "tap", "at": [1000, 295] }]);
    std::thread::scope(|s| {
        let busy = s.spawn(|| call(&other, "SIM-1", json!([{ "do": "wait_for", "text": "Go on", "timeout_ms": 110_000 }, { "do": "tap", "at": [295, 300] }])));
        let began = (0..1200).any(|_| {
            std::thread::sleep(Duration::from_millis(50));
            obs.status().busy
        });
        let shown = obs.call(&me, proto::wire::Call::Screen(serde_json::from_value(json!({ "phone": "SIM-0", "force": true })).unwrap()), &|_, _, _| {}, &|| false);
        let waits = || obs.waits_for_others() >= 5;
        if waited {
            s.spawn(move || {
                let from = Instant::now();
                while !waits() && from.elapsed() < Duration::from_secs(90) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                say();
            });
        }
        let tap = call(&me, "SIM-0", far.clone());
        // nothing is asserted before this, so that a failure doesn't wait for the other one
        let (still, renewed) = (!busy.is_finished(), pc.renewed());
        let pads = [0, 1].map(|i| {
            sims[i].ui(|u| {
                let p = u.page::<Pad>();
                Pad { taps: p.taps, taps_before: p.taps_before, ..Pad::default() }
            })
        });
        say();
        let others = busy.join().unwrap();
        assert!(began && shown.is_ok() && others.ok, "in use: {began}, {others:?}");
        assert!(waits(), "our tap never waited for the other phone, so this proves nothing: {tap:?}");
        assert!(still || waited, "the other phone was free already");
        assert_eq!(sims[1].ui(|u| u.page::<Pad>().taps), 1, "the other's tap");
        if !tap.ok {
            assert!(call(&me, "SIM-0", far.clone()).ok, "once it is free");
            assert_eq!(pc.renewed(), 1);
        }
        (tap, pads, renewed)
    })
}

#[test]
fn another_phone_in_use_is_not_interrupted() {
    let (tap, [mine, _], renewed) = while_the_other_works(Duration::from_millis(1500), false);
    let f = tap.failed.unwrap();
    assert!(f.error.code == Code::NotPermitted && f.error.retryable && !f.sent, "{f:?}");
    assert_eq!((mine.taps, renewed), (0, 0));
}

/// It gets free while the tap waits: Bluetooth is connected again only after the last input there.
#[test]
fn a_tap_goes_through_once_the_other_phone_is_free() {
    let (tap, [mine, other], renewed) = while_the_other_works(Duration::from_secs(100), true);
    assert!(tap.ok, "{tap:?}");
    assert_eq!((mine.taps, renewed), (1, 1));
    assert_eq!((mine.taps_before, other.taps_before), (Some(0), Some(1)), "taps before the new connection");
}

#[test]
fn a_phone_that_does_not_come_back_gets_nothing() {
    let mut cfg = quick();
    cfg.pace.turn = Duration::from_millis(1500);
    let t = rig_of(rig_with(testkit::Config { model: Model::PLUS, ..Default::default() }, cfg));
    t.turn(3);
    t.0.pc.stays_away.store(true, Relaxed);
    let from = Instant::now();
    t.stops(json!({ "do": "tap", "at": t.at(0.5, 0.8) }), Code::BondStale);
    assert!(from.elapsed() < Duration::from_secs(30));
    assert_eq!(t.0.pc.renewed(), 1, "once, and no second try by itself");
}

#[test]
fn a_pointer_that_is_not_seen_is_no_proof() {
    let mut cfg = quick();
    cfg.pace.turn = Duration::from_millis(1500);
    let t = rig_of(rig_with(testkit::Config { model: Model::PLUS, ..Default::default() }, cfg));
    t.turn(3);
    t.0.sim.ui(|u| u.assistive = false);
    t.stops(json!({ "do": "tap", "at": t.at(0.5, 0.8) }), Code::BondStale);
}

#[test]
fn an_app_that_turns_meanwhile_gets_nothing() {
    let t = open(Model::PLUS);
    t.turn(3);
    t.0.pc.turns_to.store(1, Relaxed);
    t.stops(json!({ "do": "tap", "at": t.at(0.5, 0.8) }), Code::StaleFrame);
    assert_eq!(t.0.pc.renewed(), 1);
    // and what that connection is good for stays open, upright too
    t.0.pc.turns_to.store(0, Relaxed);
    t.turn(0);
    t.hits(0.5, 0.8);
    assert_eq!(t.0.pc.renewed(), 2);
}

/// What an action has to bring about is compared with the screen after the new connection: neither the pointer that woke nor a
/// change meanwhile is its work.
#[test]
fn a_new_connection_proves_no_tap() {
    let t = open(Model::PLUS);
    t.turn(3);
    // far from the tap, or its own place would count as changed
    *t.0.pc.meanwhile.lock().unwrap() = Some(|u| u.page::<Pad>().mark = true);
    let b = t.run(json!({ "do": "tap", "at": t.at(0.5, 0.8), "expect": { "change": true }, "timeout_ms": 1500 }));
    let f = b.failed.unwrap_or_else(|| panic!("proven by the connection"));
    assert!(f.error.code != Code::BadRequest, "{f:?}");
    assert_eq!(t.0.pc.renewed(), 1);
}

/// Bluetooth can drop and come back by itself at any time, whichever way the app is turned then. How it was at that moment
/// is seen a little later, and that is no proof: a connection too many is better than a touch elsewhere.
#[test]
fn a_connection_that_the_phone_made_itself() {
    // the program sees it within a quarter of a second, and asks then how the app is turned
    let again = |t: &T, seen: bool| {
        let n = t.0.sim.ui(|u| u.turn_asked);
        t.0.sim.connect();
        t.0.pc.connections.fetch_add(1, Relaxed);
        assert!(!seen || eventually(|| t.0.sim.ui(|u| u.turn_asked) > n));
    };
    // while turned, and used upright
    let t = open(Model::PLUS);
    t.turn(3);
    again(&t, true);
    t.turn(0);
    t.hits(0.5, 0.2);
    assert_eq!(t.0.pc.renewed(), 0);
    t.hits(0.5, 0.8);
    assert_eq!(t.0.pc.renewed(), 1);
    // while upright, and it turned before anybody looked
    again(&t, false);
    t.turn(3);
    t.hits(0.5, 0.8);
    t.hits(0.5, 0.6);
    assert_eq!(t.0.pc.renewed(), 2);
    // while turned, and used so: one that wasn't needed, and right all the same
    again(&t, true);
    t.hits(0.5, 0.8);
    t.hits(0.5, 0.6);
    assert_eq!(t.0.pc.renewed(), 3);
}

/// The phone's word counts, not how much of the picture changed: a page can look the same turned.
#[test]
fn an_app_that_looks_the_same_turned() {
    for q in [3, 1] {
        let t = open(Model::PLUS);
        t.hits(0.5, 0.9);
        t.0.sim.ui(|u| u.says_turned = q);
        t.hits(0.5, 0.8);
        assert_eq!(t.0.pc.renewed(), 1, "{q}");
        t.0.sim.ui(|u| u.says_turned = 0);
        t.hits(0.5, 0.8);
        assert_eq!(t.0.pc.renewed(), 2, "{q}");
    }
    // near, but nobody has measured this side
    let t = open(Model::PLUS);
    t.0.sim.ui(|u| u.says_turned = 1);
    t.hits(0.5, 0.2);
    assert_eq!(t.0.pc.renewed(), 1);
}

/// It turned, and the picture of that is still on its way: at worst nothing is pressed, never elsewhere.
#[test]
fn a_turn_that_the_picture_shows_late() {
    let r = rig_with(testkit::Config { model: Model::PLUS, timing: testkit::Timing { lag: Duration::from_millis(400), ..Default::default() }, ..Default::default() }, quick());
    let t = rig_of(r);
    t.hits(0.5, 0.9);
    std::thread::sleep(Duration::from_millis(1000));
    t.0.sim.ui(|u| {
        u.says_turned = 3;
        u.page::<Pad>().look = 3;
    });
    let (n, to) = (t.0.sim.ui(|u| u.landed.len()), t.spot(0.5, 0.8));
    let (b, _) = t.0.batch(json!([{ "do": "tap", "at": t.at(0.5, 0.8) }]));
    let v = t.0.sim.ui(|u| u.landed[n..].to_vec());
    assert!(if b.ok { v.len() == 1 && (v[0].0 - to.0).abs() < 1.5 } else { v.is_empty() }, "{v:?} {b:?}");
}

/// What an agent gets of an app on its side: a wide picture with its words, and everything by text as always.
#[test]
fn text_is_read_tapped_scrolled_and_typed_in_a_turned_app() {
    for q in [3, 1] {
        let r = rig();
        r.good(json!([{ "do": "open_app", "name": "Settings" }]));
        r.sim.ui(|u| u.says_turned = q);
        assert!(eventually(|| { let v = r.screen(json!({ "force": true })).unwrap().0; v.width > v.height }), "{q}");
        let (v, a) = r.screen(json!({ "detail": "text", "force": true })).unwrap();
        assert!(a.body.to_string().contains("Wi-Fi") && !a.body.to_string().contains("on its side") && v.width > v.height, "{q}: {}", a.body);
        // near and far in one batch, and down a list that is much shorter now
        r.good(json!([{ "do": "scroll_to", "text": "General" }, { "do": "tap", "text": "General" }, { "do": "wait_for", "text": "About" }]));
        assert!(r.sim.ui(|u| u.stack.contains(&"General")), "{q}: {:?}", r.stack());
        r.good(json!([{ "do": "open_app", "name": "Notes" }, { "do": "tap", "text": "Tap to write" }, { "do": "type", "text": "Wide words" }, { "do": "wait_for", "text": "Wide words" }]));
        assert!(r.sim.ui(|u| u.touches) > 0);
    }
}

/// The app turns while a batch runs: the next step by text looks anew and lands right. Each way, there and back.
#[test]
fn an_app_that_turns_in_the_middle_of_a_batch() {
    for (from, to) in [(0, 3), (0, 1), (3, 0), (1, 0), (3, 1), (1, 3)] {
        let r = rig();
        r.good(json!([{ "do": "open_app", "name": "Settings" }]));
        r.sim.ui(|u| u.says_turned = from);
        r.sim.shown();
        r.screen(json!({ "force": true })).unwrap();
        let sim = r.sim.clone();
        let turns = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(600));
            sim.ui(|u| u.says_turned = to);
        });
        let (b, _) = r.batch(json!([{ "do": "wait", "ms": 1200 }, { "do": "scroll_to", "text": "General" }, { "do": "tap", "text": "General" }, { "do": "wait_for", "text": "About" }]));
        turns.join().unwrap();
        assert!(b.ok && r.sim.ui(|u| u.stack.contains(&"General")), "{from} to {to}: {b:?} {:?}", r.stack());
    }
}

/// A place chosen on the picture from before the turn is no place any more, also from left to right, where the size stays.
#[test]
fn a_place_from_before_the_turn_is_refused_or_right() {
    for (from, to) in [(0, 3), (0, 1), (3, 0), (1, 0), (3, 1), (1, 3)] {
        let r = rig();
        r.good(json!([{ "do": "open_app", "name": "Settings" }]));
        r.sim.ui(|u| u.says_turned = from);
        r.sim.shown();
        let v = r.screen(json!({ "force": true })).unwrap().0;
        let k = v.width as f32 / r.sim.ui(|u| u.size().0);
        let at: (f32, f32) = r.at("Wi-Fi").into();
        r.sim.ui(|u| u.says_turned = to);
        let n = r.sim.ui(|u| u.landed.len());
        let (b, _) = r.batch(json!([{ "do": "tap", "at": [at.0, at.1] }]));
        let v = r.sim.ui(|u| u.landed[n..].to_vec());
        // from side to side the same word stands at the same place of a wide page
        let right = from % 2 == to % 2 && v.len() == 1 && (v[0].0 - at.0 / k).abs() < 2.0 && (v[0].1 - at.1 / k).abs() < 2.0;
        assert!(v.is_empty() && b.failed.is_some() || right, "{from} to {to}: {v:?} {b:?}");
    }
}

/// Nobody can tell any more: then it is shown as it comes, and nothing goes where a touch may land elsewhere.
#[test]
fn without_the_phones_word_the_picture_is_not_turned() {
    let t = open(Model::PLUS);
    t.turn(3);
    assert!({ let v = t.0.screen(json!({ "force": true })).unwrap().0; v.width > v.height });
    t.0.sim.ui(|u| u.turn_unknown = true);
    std::thread::sleep(Duration::from_millis(1300));
    let v = t.0.screen(json!({ "force": true })).unwrap().0;
    assert!(v.width < v.height, "{} x {}", v.width, v.height);
    let n = t.0.sim.ui(|u| u.touches);
    let (b, _) = t.0.batch(json!([{ "do": "tap", "at": [300, 1000] }]));
    assert!(b.failed.is_some_and(|f| f.error.code == Code::NotPermitted && !f.sent) && t.0.sim.ui(|u| u.touches) == n);
}
