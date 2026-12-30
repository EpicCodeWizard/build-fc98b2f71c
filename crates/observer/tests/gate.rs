//! What may go to the phone, and what is said of an input that broke off: findings of the review of 29 December.

mod common;
mod pages;

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;

use common::*;
use pages::{Paper, Rows};
use pipe::Service;
use proto::wire::Call;
use proto::*;
use serde_json::{Value, json};
use testkit::{Fault, Page, Place, Popup, Rect, Rgb, Scene, Timing};

/// An app that sends what is written on Return, opened as an agent opens it. The Home Screen is known.
fn chat() -> Rig {
    let r = rig();
    r.good(json!([{ "do": "home" }, { "do": "open_app", "name": "Notes" }]));
    r.sim.ui(|u| (u.focused, u.sends) = (true, true));
    r.good(json!([{ "do": "wait_for", "stable": true }]));
    r
}

fn ask() -> Popup {
    Popup::new("Delete everything?", "This can't be undone.", &["Cancel", "Delete"])
}

fn middle() -> Value {
    json!({ "do": "tap", "at": [296, 700] })
}

// 3: an input that broke off half way

#[test]
fn a_text_that_broke_off_counts_as_sent_and_is_not_sent_again() {
    let r = chat();
    r.sim.fault(Fault::Stalls);
    let (b, _) = r.batch(json!([{ "do": "type", "text": "hello world" }, { "do": "key", "keys": "return" }]));
    let f = b.failed.clone().unwrap();
    let note = r.sim.ui(|u| u.note.clone());
    assert!(!note.is_empty() && note.len() < 11 && "hello world".starts_with(&note), "{note}");
    assert!(f.sent && !f.error.retryable && f.outcome() == Outcome::Sent, "{f:?}");
    assert!(f.error.detail.contains("Part of it may have been done"), "{f:?}");
    // going on would type it once more behind the first half, and send both
    if let Some(id) = b.resume {
        let again = Call::Batch(BatchArgs { resume: Some(id), ..BatchArgs::default() });
        assert_eq!(r.call(again).unwrap_err().code, Code::NotPermitted);
    }
    assert_eq!(r.sim.ui(|u| (u.note.clone(), u.sent.len())), (note, 0));
}

#[test]
fn a_tap_and_a_return_that_broke_off_count_as_sent() {
    let r = chat();
    // the pointer's way, then the press
    r.sim.fault_after(1, Fault::Stalls);
    let (b, _) = r.batch(json!([middle()]));
    assert!(b.failed.as_ref().is_some_and(|f| f.sent && !f.error.retryable), "{b:?}");
    let r = chat();
    r.good(json!([{ "do": "type", "text": "hello" }]));
    r.sim.fault(Fault::Stalls);
    let (b, _) = r.batch(json!([{ "do": "key", "keys": "return" }]));
    assert!(b.failed.as_ref().is_some_and(|f| f.sent && !f.error.retryable), "{b:?}");
}

/// What is refused before anything leaves is still not sent.
#[test]
fn what_was_refused_at_once_is_not_sent() {
    let r = chat();
    r.sim.fault_after(1, Fault::BluetoothLost);
    let (b, _) = r.batch(json!([{ "do": "type", "text": "one" }, { "do": "type", "text": "two" }]));
    assert!(b.failed.as_ref().is_some_and(|f| f.sent && f.index == 0), "{b:?}");
    let r = chat();
    let (b, _) = r.batch(json!([{ "do": "type", "text": "a\u{4e2d}" }]));
    assert!(b.failed.as_ref().is_some_and(|f| !f.sent && f.error.code == Code::UntypableText), "{b:?}");
}

// 4: a question that the agent hasn't seen

#[test]
fn return_answers_no_question_that_a_tap_before_the_typing_brought() {
    for steps in [
        json!([middle(), { "do": "type", "text": "hello", "submit": true }]),
        json!([middle(), { "do": "type", "text": "hello\nyou", "newlines": true }]),
        json!([middle(), { "do": "type", "text": "hello" }, { "do": "key", "keys": "return" }]),
        json!([middle(), { "do": "wait", "ms": 300 }, { "do": "type", "text": "hello" }, { "do": "key", "keys": "enter" }]),
    ] {
        let r = chat();
        r.screen(json!({ "force": true })).unwrap();
        r.sim.ui(|u| u.popup_by_tap = Some(ask()));
        let (b, a) = r.batch(steps.clone());
        let f = b.failed.clone().unwrap_or_else(|| panic!("{steps}: {b:?}, answered {:?}", r.sim.ui(|u| u.answered.clone())));
        assert_eq!(f.error.code, Code::Interrupted, "{steps} {f:?}");
        assert_eq!(a.images.len(), 1, "the agent has to see it");
        r.sim.ui(|u| assert!(u.answered.is_empty() && u.sent.is_empty() && u.popup.is_some(), "{steps}"));
    }
}

/// It can come at any moment: right after the pointer's way, the tap or the letters. Return never takes a button of it.
#[test]
fn return_answers_no_question_whenever_it_comes() {
    for (n, ms) in [(1, 0), (2, 0), (2, 60), (2, 150), (3, 0), (3, 10), (3, 30)] {
        // where a button of it will be, and where none will
        for at in [[296, 700], [296, 300]] {
            let r = chat();
            r.screen(json!({ "force": true })).unwrap();
            if ms == 0 {
                r.sim.fault_after(n, Fault::Popup(ask()));
            } else {
                r.sim.fault_during(n, Duration::from_millis(ms), Fault::Popup(ask()));
            }
            let (b, _) = r.batch(json!([{ "do": "tap", "at": at }, { "do": "type", "text": "hello", "submit": true }]));
            r.sim.ui(|u| {
                let returns = u.chords.iter().filter(|c| c.contains("return") || c.contains("enter")).count();
                let what = format!("{at:?} after input {n} + {ms} ms: {returns} Return, answered {:?}, up {}, sent {:?}, {:?}", u.answered, u.popup.is_some(), u.sent, b.failed.as_ref().map(|f| f.error.code));
                println!("{what}");
                // a tap that is on its way already can still land on it, and the text goes to the app then
                assert_eq!(returns, u.sent.len(), "{what}");
                assert!(at[1] == 700 || u.answered.is_empty(), "{what}");
            });
        }
    }
}

/// One that the agent has a picture of is its own to answer.
#[test]
fn a_question_that_was_seen_is_answered() {
    let r = chat();
    r.sim.ui(|u| u.popup = Some(ask()));
    r.good(json!([{ "do": "wait_for", "stable": true }]));
    r.screen(json!({ "force": true })).unwrap();
    r.good(json!([{ "do": "key", "keys": "return" }]));
    assert_eq!(r.sim.ui(|u| u.answered.clone()), ["Delete"]);
}

// what `verify` doubts is not sent

#[test]
fn a_text_that_reads_back_wrong_is_not_sent() {
    let wrong: [fn(&mut testkit::Ui); 2] = [|u| u.garbles = true, |u| u.no_shift = true];
    for (i, w) in wrong.into_iter().enumerate() {
        for step in [
            json!({ "do": "type", "text": "Hello Anna, Read This", "verify": true, "submit": true }),
            json!({ "do": "type", "text": "Hello Anna, Read This\nand more", "verify": true, "newlines": true }),
        ] {
            let r = chat();
            r.sim.ui(w);
            let (b, a) = r.batch(json!([step.clone()]));
            let (sent, note) = r.sim.ui(|u| (u.sent.clone(), u.note.clone()));
            assert!(sent.is_empty() && !note.is_empty(), "{i} {step}: {sent:?} {b:?}");
            let f = b.failed.expect("said so");
            assert_eq!((f.error.code, f.sent), (Code::NotConfirmed, true), "{i} {step} {f:?}");
            assert!(f.error.detail.contains("Return was not pressed"), "{f:?}");
            assert_eq!(a.images.len(), 1, "the agent has to see it");
        }
    }
}

#[test]
fn a_text_that_reads_back_right_is_sent() {
    let r = chat();
    r.good(json!([{ "do": "type", "text": "Hello Anna, Read This", "verify": true, "submit": true }]));
    assert_eq!(r.sim.ui(|u| u.sent.clone()), ["Hello Anna, Read This"]);
    r.good(json!([{ "do": "type", "text": "first words\nsecond words", "verify": true, "newlines": true, "submit": true }]));
    assert_eq!(r.sim.ui(|u| u.sent.clone()), ["Hello Anna, Read This", "first words", "second words"]);
}

// 5: the app has ended

#[test]
fn text_for_an_app_that_ended_calls_nobody() {
    let ended: fn(&mut testkit::Ui) = |u| {
        u.home_to_spotlight = false;
        u.home();
    };
    for steps in [
        json!([middle(), { "do": "wait", "ms": 900 }, { "do": "type", "text": "Mom", "submit": true }]),
        json!([middle(), { "do": "wait", "ms": 900 }, { "do": "type", "text": "Mom\n", "newlines": true }]),
    ] {
        let r = chat();
        r.sim.ui(|u| (u.home_searches, u.contact) = (true, Some("Mom")));
        r.sim.fault_after(2, Fault::ChangeAfter(ended));
        let (b, a) = r.batch(steps.clone());
        assert!(!b.ok, "{steps}: {b:?}");
        r.sim.ui(|u| assert!(u.called == 0 && u.place == Place::Home, "{steps}: called {}, {:?}", u.called, u.place));
        assert!(!a.body.to_string().contains("spare key"));
    }
}

/// Typed on the Home Screen, letters open Spotlight. Return there takes the first hit, so that has to be meant.
#[test]
fn return_goes_into_spotlight_only_if_it_was_opened_on_purpose() {
    let r = rig();
    r.good(json!([{ "do": "home" }]));
    r.sim.ui(|u| (u.home_searches, u.contact) = (true, Some("Mom")));
    let (b, _) = r.batch(json!([{ "do": "type", "text": "Mom", "submit": true }]));
    assert!(!b.ok && r.sim.ui(|u| u.called) == 0, "{b:?}");
    let r = rig();
    r.good(json!([{ "do": "home" }, { "do": "spotlight" }, { "do": "type", "text": "Weather", "submit": true }, { "do": "wait_for", "stable": true }]));
    assert_eq!(r.sim.ui(|u| u.place.clone()), Place::App("Weather".into()));
}

/// The limits of `open_url` hold for typing the same into Spotlight.
#[test]
fn a_link_that_calls_or_runs_something_is_no_text_for_spotlight() {
    for text in ["tel:5551234", "sms:5551234", "shortcuts://run-shortcut?name=x"] {
        for steps in [json!([{ "do": "spotlight" }, { "do": "type", "text": text, "submit": true }]), json!([{ "do": "spotlight" }, { "do": "type", "text": text }, { "do": "key", "keys": "return" }])] {
            let r = rig();
            r.good(json!([{ "do": "home" }]));
            let (b, _) = r.batch(steps.clone());
            assert!(b.failed.as_ref().is_some_and(|f| f.error.code == Code::NotPermitted), "{steps}: {b:?}");
            assert!(r.sim.ui(|u| u.url.is_none() && u.called == 0), "{steps}");
        }
    }
    // a plain address is what Spotlight is for, and an app gets any text
    let r = rig();
    r.good(json!([{ "do": "home" }, { "do": "spotlight" }, { "do": "type", "text": "https://example.com", "submit": true }]));
    let r = chat();
    r.good(json!([{ "do": "type", "text": "tel:5551234", "submit": true }]));
    assert_eq!(r.sim.ui(|u| u.sent.clone()), ["tel:5551234"]);
}

// 9: after a pause

/// Never at rest, so that every input looks at a new picture before it goes out.
struct Restless(u32);

impl Page for Restless {
    fn draw(&self, s: &mut Scene, (w, h): (f32, f32), now: f64) {
        let on = (now * 6.0) as i64 % 2 == 0;
        s.fill(Rect::new(0.0, 0.0, w, h), 0.0, Rgb(255, 255, 255));
        s.fill(Rect::new(0.0, h * 0.5, w, h * 0.4), 0.0, if on { Rgb(20, 60, 200) } else { Rgb(240, 200, 40) });
        s.text(24.0, 200.0, 20.0, Rgb(0, 0, 0), false, if on { "Now this" } else { "Now that" });
    }
    fn key(&mut self, _: &str, _: f64) -> bool {
        self.0 += 1;
        true
    }
}

#[test]
fn nothing_goes_out_once_a_pause_is_on() {
    let timing = Timing { ocr: Duration::from_millis(250), ..Timing::default() };
    let r = rig_with(testkit::Config { timing, ..Default::default() }, quick());
    r.sim.ui(|u| u.show(Restless(0)));
    for ms in (0..12).map(|i| 60 * i) {
        r.obs.paused(false);
        let over = AtomicBool::new(false);
        std::thread::scope(|s| {
            s.spawn(|| {
                let _ = r.call(batch(json!([{ "do": "key", "keys": "left", "times": 1 }, { "do": "key", "keys": "right" }, { "do": "key", "keys": "left" }]), "none"));
                over.store(true, Relaxed);
            });
            std::thread::sleep(Duration::from_millis(200 + ms));
            r.obs.paused(true);
            std::thread::sleep(Duration::from_millis(30));
            let n = r.sim.ui(|u| u.page::<Restless>().0);
            assert!(eventually(|| over.load(Relaxed)));
            std::thread::sleep(Duration::from_millis(60));
            assert_eq!(r.sim.ui(|u| u.page::<Restless>().0), n, "a key after the pause, {ms} ms");
        });
    }
}

// 14: a finger that stays down from one call to the next

#[test]
fn a_finger_from_the_call_before_runs_no_rows_action_either() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "wait_for", "stable": true }]));
    let (w, _) = r.sim.ui(|u| u.size());
    let v = r.screen(json!({ "force": true })).unwrap().0;
    let k = v.width as f32 / w;
    let y = v.height as f32 * 0.5;
    let at = |x: f32| json!([w * k * x, y]);
    r.good(json!([{ "do": "press", "at": at(0.8) }]));
    let (b, _) = r.batch(json!([{ "do": "move", "at": at(0.1) }]));
    assert!(b.failed.as_ref().is_some_and(|f| f.error.code == Code::NotPermitted && f.error.detail.contains("confirm")), "{b:?}");
    r.batch(json!([{ "do": "release" }]));
    assert_eq!(r.sim.ui(|u| u.row_actions), 0);
    // let go, it is over: the pointer goes where it likes
    r.good(json!([{ "do": "move", "at": at(0.8) }, { "do": "move", "at": at(0.1) }]));
}

// 20: the search for swapped keys

#[test]
fn a_shortcut_that_led_to_spotlight_shows_nothing_of_it() {
    let r = rig();
    r.good(json!([{ "do": "home" }, { "do": "open_app", "name": "Settings" }, { "do": "wait_for", "stable": true }]));
    // whatever opened it there, nobody here chose it
    r.good(json!([{ "do": "home" }]));
    r.sim.ui(|u| {
        u.spotlight();
        u.open_app("Settings");
        u.home_to_spotlight = true;
    });
    r.good(json!([{ "do": "wait_for", "stable": true }]));
    let (b, a) = r.batch(json!([{ "do": "key", "keys": "cmd+h" }]));
    let s = a.body.to_string();
    let shows = r.sim.ui(|u| u.place.clone()) == Place::Spotlight;
    assert!(!testkit::PRIVATE.iter().any(|p| s.contains(p)) && (!shows || a.images.is_empty()), "{b:?}");
    let (b, a) = r.batch_observe(json!([{ "do": "wait", "ms": 50 }]), "text");
    assert!(!testkit::PRIVATE.iter().any(|p| a.body.to_string().contains(p)), "{b:?}");
}

// 40 to 44: fingers and taps that end somewhere else than was checked

fn on(page: impl Page) -> Rig {
    let r = rig();
    r.sim.ui(|u| u.show(page));
    r.good(json!([{ "do": "wait_for", "stable": true }]));
    r.screen(json!({ "force": true })).unwrap();
    r
}

/// Points of the phone to pixels of the image that the agent has.
fn px(x: f32, y: f32) -> Value {
    let k = 1280.0 / testkit::Model::PLUS.h;
    json!([x * k, y * k])
}

/// "Edit" opens no menu but another page, with a button that deletes in its place.
#[derive(Default)]
struct Opens {
    page: bool,
    deleted: u32,
}

impl Page for Opens {
    fn draw(&self, s: &mut Scene, (w, h): (f32, f32), _: f64) {
        let ink = Rgb(0, 0, 0);
        s.fill(Rect::new(0.0, 0.0, w, h), 0.0, Rgb(242, 242, 247));
        s.fill(Rect::new(280.0, 110.0, 120.0, 40.0), 10.0, Rgb(255, 255, 255));
        s.centred(340.0, 136.0, 17.0, ink, false, if self.page { "Delete all" } else { "Edit" });
        s.hit(Rect::new(280.0, 110.0, 120.0, 40.0), 0);
        let rows = if self.page { ["Colour", "Weight", "Origin", "Season", "Price"] } else { ["Apple", "Pear", "Quince", "Fig", "Date"] };
        for (i, t) in rows.iter().enumerate() {
            s.text(24.0, 300.0 + 60.0 * i as f32, 17.0, ink, false, t);
        }
    }
    fn tap(&mut self, hit: Option<u32>, _: (f32, f32), _: f64) {
        if hit == Some(0) {
            self.deleted += self.page as u32;
            self.page = true;
        }
    }
}

#[test]
fn a_page_that_came_instead_of_a_menu_is_not_tapped() {
    let r = on(Opens::default());
    let (b, _) = r.batch(json!([{ "do": "choose", "text": "Edit", "path": ["Rename"] }]));
    let f = b.failed.unwrap();
    assert_eq!(r.sim.ui(|u| u.page::<Opens>().deleted), 0, "{f:?}");
    assert!(!f.error.detail.contains("closed again"), "{f:?}");
}

/// Rows that light up under a finger, 0.25 s late, and never lift. The list goes with the finger, and a row to the side runs what lies behind it.
#[derive(Default)]
struct Lit {
    down: Option<((f32, f32), f64)>,
    last: (f32, f32),
    off: f32,
    ran: u32,
}

impl Page for Lit {
    fn draw(&self, s: &mut Scene, (w, h): (f32, f32), now: f64) {
        s.fill(Rect::new(0.0, 0.0, w, h), 0.0, Rgb(242, 242, 247));
        for (i, t) in ["Milk", "Bread", "Eggs", "Salt", "Rice", "Oats", "Beans"].iter().enumerate() {
            let y = 180.0 + 60.0 * i as f32 + self.off;
            let lit = self.down.is_some_and(|(p, t)| now - t > 0.25 && (y..y + 60.0).contains(&p.1));
            s.fill(Rect::new(0.0, y, w, 59.0), 0.0, if lit { Rgb(200, 200, 205) } else { Rgb(255, 255, 255) });
            s.text(24.0, y + 36.0, 17.0, Rgb(0, 0, 0), false, t);
        }
    }
    fn down(&mut self, p: (f32, f32), now: f64) {
        (self.down, self.last) = (Some((p, now)), p);
    }
    fn drag(&mut self, p: (f32, f32), _: f64) {
        self.off += p.1 - self.last.1;
        self.last = p;
    }
    fn up(&mut self, p: (f32, f32), _: f64) {
        self.ran += (p.0 < 0.17 * 428.0) as u32;
        self.down = None;
    }
    fn busy(&self, _: f64) -> bool {
        self.down.is_some()
    }
}

#[test]
fn a_row_that_only_lights_up_is_not_lifted() {
    let r = on(Lit::default());
    let (b, _) = r.batch(json!([{ "do": "drag", "from": { "at": px(300.0, 270.0) }, "to": { "at": px(40.0, 270.0) }, "lift": true }]));
    assert!(!b.ok && r.sim.ui(|u| u.page::<Lit>().ran) == 0, "{b:?}");
    // the list went along, and nothing changed its place in it
    let r = on(Lit::default());
    let (b, _) = r.batch(json!([{ "do": "drag", "from": { "text": "Milk" }, "to": { "text": "Bread" }, "lift": true }]));
    assert!(!b.ok, "{b:?}");
}

#[test]
fn a_finger_that_is_down_goes_nowhere_with_the_next_tap() {
    let r = on(Paper::default());
    r.good(json!([{ "do": "press", "at": px(100.0, 300.0) }]));
    let e = r.call(batch(json!([{ "do": "tap", "at": px(300.0, 700.0) }]), "none")).map(|a| serde_json::from_value::<BatchResult>(a.body).unwrap());
    let e = e.map_or_else(|e| e, |b| b.failed.expect("a tap with a finger down").error);
    assert_eq!(e.code, Code::BadRequest, "{e:?}");
    // a look and moving it on are fine, and it ends where it was told to
    r.good(json!([{ "do": "wait", "ms": 50 }, { "do": "move", "at": px(110.0, 420.0) }]));
    r.good(json!([{ "do": "release" }]));
    let strokes = r.sim.ui(|u| u.page::<Paper>().strokes.clone());
    assert_eq!(strokes.len(), 1);
    assert!(strokes[0].iter().all(|p| p.0 < 130.0 && p.1 < 440.0), "{strokes:?}");
}

#[test]
fn a_way_round_a_corner_runs_no_rows_action() {
    let r = on(Rows::new(0, 1));
    let (b, _) = r.batch(json!([{ "do": "drag", "from": { "at": px(300.0, 210.0) }, "via": [px(20.0, 210.0)], "to": { "at": px(20.0, 800.0) } }]));
    assert!(b.failed.as_ref().is_some_and(|f| f.error.code == Code::NotPermitted), "{b:?}");
    let (b, _) = r.batch(json!([{ "do": "press", "at": px(300.0, 210.0) }, { "do": "move", "at": px(200.0, 210.0) }, { "do": "move", "at": px(20.0, 800.0) }, { "do": "release" }]));
    assert!(b.failed.as_ref().is_some_and(|f| f.index == 2 && f.error.code == Code::NotPermitted), "{b:?}");
    assert!(r.sim.ui(|u| u.page::<Rows>().ran.is_empty()));
    // down a list and then to the side is no row's business
    r.good(json!([{ "do": "drag", "from": { "at": px(300.0, 210.0) }, "via": [px(300.0, 500.0)], "to": { "at": px(200.0, 700.0) } }]));
}
