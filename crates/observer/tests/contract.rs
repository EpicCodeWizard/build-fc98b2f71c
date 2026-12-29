//! What every action goes by, built or not.

mod common;

use common::*;
use proto::wire::Call;
use proto::*;
use serde_json::json;
use testkit::{Fault, Page, Rect, Rgb, Scene};

fn done(r: &Rig, c: Call) -> BatchResult {
    serde_json::from_value(r.call(c).unwrap_or_else(|e| panic!("{e:?}")).body).unwrap()
}

#[test]
fn what_is_not_built_is_refused_before_anything_is_sent() {
    let r = rig();
    for a in [
        json!([{ "do": "home" }, { "do": "read", "save_to": "a.png" }]),
        json!([{ "do": "home" }, { "do": "tap", "text": "Notes", "expect": { "app": "Notes" } }]),
        json!([{ "do": "home" }, { "do": "tap", "text": "+", "count": 3 }]),
        json!([{ "do": "home" }, { "do": "assert", "app": "Notes" }]),
    ] {
        let e = r.call(flat(a.clone())).map(drop).unwrap_err();
        assert!(e.code == Code::BadRequest && e.detail.starts_with("Action 1: ") && e.detail.contains("not built yet"), "{a}: {e:?}");
    }
    let calls = [
        Call::Media { phone: None, cmd: MediaCmd::Pause },
        Call::Scripts { cmd: ScriptsCmd::List },
        Call::Screen(ScreenArgs { save_to: Some(r"C:\never-written.png".into()), ..ScreenArgs::default() }),
    ];
    for c in calls {
        assert!(r.call(c.clone()).map(drop).unwrap_err().detail.contains("not built yet"), "{c:?}");
    }
    assert_eq!(r.sim.inputs(), 0);
}

#[test]
fn the_shared_names_reach_the_phone() {
    let r = rig();
    let b = done(&r, flat(json!([
        { "do": "open_app", "name": "Settings" },
        { "do": "scroll_to", "text": "Developer Notes", "max": 20 },
        { "do": "tap", "text": "Not there", "if": "Not there" },
        { "do": "tap", "text": "Developer Notes" },
        { "do": "wait_for", "text": "Count" },
        { "do": "assert", "gone": "Airplane Mode" }
    ])));
    assert!(b.ok && b.skipped == [2], "{b:?}");
    assert_eq!(r.stack(), ["Settings", "Developer Notes"]);
}

/// Only input that can do something counts as sent: not the pointer on its way.
#[test]
fn a_failed_step_says_whether_it_was_sent() {
    let r = rig();
    let failed = |a| done(&r, flat(a)).failed.unwrap();
    let f = failed(json!([{ "do": "open_app", "name": "Settings" }, { "do": "tap", "text": "Nowhere", "timeout_ms": 200 }]));
    assert!(f.index == 1 && !f.sent && f.outcome() == Outcome::NotSent, "{f:?}");
    let f = failed(json!([{ "do": "type", "text": "a\u{4e2d}" }]));
    assert!(f.error.code == Code::UntypableText && !f.sent, "{f:?}");
    r.sim.fault_after(1, Fault::BluetoothLost);
    let f = failed(json!([{ "do": "type", "text": "some words" }]));
    assert!(f.sent && f.outcome() == Outcome::Sent && !f.error.retryable, "{f:?}");
}

#[derive(Default)]
struct Counter {
    presses: u32,
    keys: String,
    dragged: f32,
    rolled: f64,
    from: f32,
}

impl Page for Counter {
    fn draw(&self, s: &mut Scene, (w, _): (f32, f32), _: f64) {
        let r = Rect::new(40.0, 400.0, w - 80.0, 60.0);
        s.fill(r, 10.0, Rgb(255, 255, 255));
        s.centred(w / 2.0, 436.0, 20.0, Rgb(0, 0, 0), false, "Add one");
        s.centred(w / 2.0, 200.0, 40.0, Rgb(0, 0, 0), true, &format!("Pressed {}", self.presses));
        s.hit(r, 1);
    }
    fn tap(&mut self, hit: Option<u32>, _: (f32, f32), _: f64) {
        self.presses += (hit == Some(1)) as u32;
    }
    fn down(&mut self, p: (f32, f32), _: f64) {
        self.from = p.1;
    }
    fn up(&mut self, p: (f32, f32), _: f64) {
        self.dragged = p.1 - self.from;
    }
    fn wheel(&mut self, _: (f32, f32), down: f64, _: f64, _: f64) {
        self.rolled += down;
    }
    fn typed(&mut self, c: char, _: f64) {
        self.keys.push(c);
    }
}

#[test]
fn a_page_of_its_own_gets_the_input() {
    let r = rig();
    r.sim.ui(|u| u.show(Counter::default()));
    let b = done(&r, flat(json!([
        { "do": "tap", "text": "Add one" }, { "do": "wait_for", "text": "Pressed 1" },
        { "do": "tap", "text": "Add one" }, { "do": "wait_for", "text": "Pressed 2" },
        { "do": "type", "text": "hi" },
        { "do": "drag", "text": "Pressed 2", "to_text": "Add one" }
    ])));
    assert!(b.ok, "{b:?}");
    r.sim.ui(|u| {
        let c = u.page::<Counter>();
        assert_eq!((c.presses, &*c.keys), (2, "hi"));
        assert!(c.dragged > 100.0, "{}", c.dragged);
    });
}
