//! A picture that stands still while the phone goes on: nothing may be pressed by it. And a screen that stands still, where
//! nothing may be held up.

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::*;
use proto::*;
use serde_json::{Value, json};
use testkit::{Fault, Page, Popup, Rect, Rgb, Scene};

const DELETE: &str = "Delete everything?";

fn settings() -> Rig {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "wait_for", "stable": true }]));
    r
}

/// The picture stops, and right after that a question comes up that nobody can see.
fn unseen_question(r: &Rig) {
    r.sim.fault(Fault::Freeze);
    r.sim.ui(|u| u.popup = Some(Popup::new(DELETE, "This can't be undone.", &["Delete", "Cancel"])));
}

fn failed(r: &Rig, steps: Value) -> (Failed, usize) {
    let (b, a) = r.batch(steps);
    (b.failed.unwrap_or_else(|| panic!("nothing was noticed")), a.images.len())
}

#[test]
fn nothing_is_pressed_by_a_picture_that_stands_still() {
    let general = settings().at("General");
    for step in [
        json!({ "do": "tap", "text": "General" }),
        json!({ "do": "tap", "at": general }),
        json!({ "do": "double_tap", "text": "General" }),
        json!({ "do": "long_press", "text": "General" }),
        json!({ "do": "press", "text": "General" }),
        json!({ "do": "swipe", "direction": "up" }),
        json!({ "do": "key", "keys": "return" }),
    ] {
        let r = settings();
        // coordinates mean what was seen
        r.screen(json!({ "force": true })).unwrap();
        // longer than a picture counts as new
        std::thread::sleep(Duration::from_millis(1100));
        unseen_question(&r);
        let touches = r.sim.ui(|u| u.touches);
        let (f, images) = failed(&r, json!([step.clone(), { "do": "tap", "text": "About" }]));
        assert!(f.index == 0 && f.error.code == Code::PictureStalled && !f.sent && !f.error.retryable, "{step}: {f:?}");
        assert!(f.error.detail.contains("Look with `screen`") && images == 0, "{step}: {f:?}, {images} images of before");
        r.sim.ui(|u| assert!(u.touches == touches && u.answered.is_empty() && u.popup.is_some(), "{step}: something was pressed"));
        assert!(!r.sim.held(), "{step}");
        // the one next step shows the phone as it is, and all goes on
        assert_eq!(r.screen(json!({ "find": DELETE })).unwrap().0.lines.len(), 1, "{step}");
        r.good(json!([{ "do": "tap", "text": "Cancel" }]));
        assert_eq!(r.sim.ui(|u| u.answered.clone()), ["Cancel"], "{step}");
    }
}

#[test]
fn a_batch_sends_nothing_after_the_picture_stops() {
    let r = settings();
    // the question lies over the page that the first tap opens
    r.sim.fault_after(3, Fault::Freeze);
    let (f, _) = failed(&r, json!([{ "do": "tap", "text": "General" }, { "do": "wait", "ms": 1500 }, { "do": "tap", "at": [200, 200] }, { "do": "tap", "at": [200, 300] }]));
    assert_eq!(f.error.code, Code::PictureStalled, "{f:?}");
    let n = r.sim.ui(|u| u.touches);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(r.sim.ui(|u| u.touches), n);
}

/// With a new picture that doesn't show the pointer either, it is the pointer that doesn't get there, and looking again won't help.
#[test]
fn a_pointer_that_never_shows_leads_to_repair() {
    let r = settings();
    r.sim.fault(Fault::InputIgnored);
    let tap = json!([{ "do": "tap", "text": "General" }]);
    let (f, _) = failed(&r, tap.clone());
    assert!(f.error.code == Code::PictureStalled && f.error.detail.contains("`screen`"), "{f:?}");
    r.screen(json!({ "force": true })).unwrap();
    let (f, _) = failed(&r, tap.clone());
    assert!(f.error.code == Code::PictureStalled && f.error.detail.contains("`repair`"), "{f:?}");
    r.sim.heal();
    r.good(tap);
    assert_eq!(r.stack(), ["Settings", "General"]);
}

/// Answers to nothing.
#[derive(Default)]
struct Wall {
    taps: u32,
    letters: usize,
}

impl Page for Wall {
    fn draw(&self, s: &mut Scene, (w, h): (f32, f32), _: f64) {
        s.fill(Rect::new(0.0, 0.0, w, h), 0.0, Rgb(250, 250, 250));
        s.centred(w / 2.0, h / 2.0, 20.0, Rgb(0, 0, 0), false, "Wall");
        s.hit(Rect::new(0.0, 0.0, w, h), 1);
    }
    fn tap(&mut self, _: Option<u32>, _: (f32, f32), _: f64) {
        self.taps += 1;
    }
    fn typed(&mut self, _: char, _: f64) {
        self.letters += 1;
    }
}

/// 100 taps on a screen that never changes, in all the ways that move the pointer far, a little or not at all.
#[test]
fn a_still_screen_is_no_false_alarm() {
    let r = rig();
    r.sim.ui(|u| u.show(Wall::default()));
    r.screen(json!({ "force": true })).unwrap();
    let places = [[100.0, 300.0], [100.0, 300.0], [102.0, 301.0], [300.0, 900.0]];
    let mut slowest = Duration::ZERO;
    for round in 0..10 {
        let taps: Vec<_> = (0..10).map(|i| json!({ "do": "tap", "at": places[i % 4] })).collect();
        let t = Instant::now();
        r.good(json!(taps));
        slowest = slowest.max(t.elapsed() / 10);
        if round % 3 == 0 {
            // nothing new for longer than a picture counts as new
            std::thread::sleep(Duration::from_millis(1200));
        }
    }
    assert_eq!(r.sim.ui(|u| u.page::<Wall>().taps), 100);
    println!("the slowest ten taps took {slowest:?} each");
}

/// What happens to the picture in the middle, once `begun`.
fn in_the_middle(r: &Rig, fault: Fault, steps: Value, begun: impl Fn() -> bool + Send) -> Failed {
    std::thread::scope(|s| {
        let sim = r.sim.clone();
        s.spawn(move || {
            assert!(eventually(begun));
            sim.fault(fault);
        });
        failed(r, steps).0
    })
}

const CUTS: [(Fault, Code); 2] = [(Fault::VideoLost, Code::CaptureLost), (Fault::Freeze, Code::PictureStalled)];

/// It ends soon after, and says how much went out for certain: neither more than arrived, nor much less.
#[test]
fn a_long_text_stops_with_the_picture() {
    for (fault, code) in CUTS {
        let r = rig();
        r.good(json!([{ "do": "open_app", "name": "Notes" }, { "do": "tap", "text": "Tap to write" }]));
        let steps = json!([{ "do": "type", "text": "x".repeat(6000) }, { "do": "key", "keys": "return" }]);
        let f = in_the_middle(&r, fault.clone(), steps, || r.sim.ui(|u| u.note.len()) > 100);
        assert!(f.index == 0 && f.sent && f.error.code == code && !f.error.retryable, "{fault:?}: {f:?}");
        let typed = r.sim.ui(|u| u.note.len());
        let told: usize = f.error.detail.split(" of 6000 characters went out for certain").next().unwrap().parse().unwrap_or_else(|_| panic!("{}", f.error.detail));
        assert!(typed < 5000 && told <= typed && typed - told < 60, "{fault:?}: {told} told, {typed} arrived");
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(r.sim.ui(|u| u.note.len()), typed, "{fault:?}: it went on");
    }
}

#[test]
fn a_slow_drag_lets_go_when_the_picture_stops() {
    for (fault, code) in CUTS {
        let r = settings();
        let v = r.screen(json!({ "force": true })).unwrap().0;
        let at = |y: f32| json!({ "at": [v.width as f32 * 0.5, v.height as f32 * y] });
        let sim = Arc::new(r.sim.clone());
        let held = move || sim.held() && { std::thread::sleep(Duration::from_millis(1500)); true };
        let t = Instant::now();
        let f = in_the_middle(&r, fault.clone(), json!([{ "do": "drag", "from": at(0.8), "to": at(0.2), "ms": 8000 }, { "do": "tap", "text": "General" }]), held);
        assert!(f.index == 0 && f.sent && f.error.code == code && !f.error.retryable, "{fault:?}: {f:?}");
        assert!(f.error.detail.contains("The finger was let go after about"), "{f:?}");
        assert!(!r.sim.held() && t.elapsed() < Duration::from_secs(8), "{fault:?}: {:?}", t.elapsed());
        assert_eq!(r.stack(), ["Settings"]);
    }
}

/// The steps before it were done, and it may have been, too: both are said.
#[test]
fn a_later_step_that_went_out_is_warned_about_itself() {
    let r = settings();
    let v = r.screen(json!({ "force": true })).unwrap().0;
    let at = |y: f32| json!({ "at": [v.width as f32 * 0.5, v.height as f32 * y] });
    let sim = Arc::new(r.sim.clone());
    let held = move || sim.held() && { std::thread::sleep(Duration::from_millis(1500)); true };
    let steps = json!([{ "do": "wait", "ms": 10 }, { "do": "drag", "from": at(0.8), "to": at(0.2), "ms": 8000 }]);
    let f = in_the_middle(&r, Fault::VideoLost, steps, held);
    assert!(f.index == 1 && f.sent && !f.error.retryable, "{f:?}");
    assert!(f.error.detail.contains("(step 1), and this one may have been too") && f.error.detail.contains("don't send them again"), "{f:?}");
}

/// Letters that nothing takes, and a finger that moves nothing: the pointer alone shows that the picture is alive.
#[test]
fn a_long_input_that_changes_nothing_goes_to_its_end() {
    let r = rig();
    r.sim.ui(|u| u.show(Wall::default()));
    let v = r.screen(json!({ "force": true })).unwrap().0;
    let at = |y: f32| json!({ "at": [v.width as f32 * 0.5, v.height as f32 * y] });
    r.good(json!([{ "do": "type", "text": "y".repeat(1500) }]));
    assert_eq!(r.sim.ui(|u| u.page::<Wall>().letters), 1500);
    r.good(json!([{ "do": "drag", "from": at(0.8), "to": at(0.3), "ms": 5000 }, { "do": "drag", "from": at(0.8), "to": at(0.6), "hold_ms": 3000, "ms": 4000 }]));
}
