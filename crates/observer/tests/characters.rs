//! Characters that no key types: the service for them is offered once a text needs it, before anything is typed, and taken back
//! when no agent has the phone any more. Nothing is lost or doubled by it, and whoever types plain text never notices.

mod common;

use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use common::*;
use phone::Eyes;
use pipe::Service;
use proto::*;
use serde_json::{Value, json};
use testkit::{Fault, Lab, Model};

const MIXED: &str = "Gr\u{fc}\u{df}e aus K\u{f6}ln, caf\u{e9} 12";

/// In Notes, with its field in use, on a phone that takes them.
fn notes() -> Rig {
    let r = rig();
    r.pc.takes_characters.store(true, Relaxed);
    r.good(json!([{ "do": "open_app", "name": "Notes" }, { "do": "tap", "text": "Tap to write" }]));
    r
}

fn typed(r: &Rig) -> String {
    r.sim.ui(|u| u.note.clone())
}

fn count(r: &Rig, what: &str) -> usize {
    r.pc.done.lock().unwrap().iter().filter(|s| *s == what).count()
}

fn typing(t: &str) -> Value {
    json!({ "do": "type", "text": t })
}

#[test]
fn a_plain_text_connects_nothing_again() {
    let r = notes();
    r.good(json!([typing("Hello, 100% plain ~")]));
    assert_eq!((typed(&r).as_str(), count(&r, "characters on"), r.pc.renewed()), ("Hello, 100% plain ~", 0, 0));
}

#[test]
fn the_first_text_that_needs_it_connects_once() {
    let r = notes();
    let b = r.good(json!([typing(MIXED)]));
    assert_eq!(typed(&r), MIXED);
    assert!(b.notes.iter().any(|n| n.contains("connected again")) && !b.notes.iter().any(|n| n.contains("confirmed")), "{:?}", b.notes);
    // it was read on the screen, so this phone is known to take them
    assert!(r.sim.told_unicode().is_some_and(|u| u.1), "{:?}", r.sim.told_unicode());
    let b = r.good(json!([typing(" \u{4f60}\u{597d}"), typing(" and plain")]));
    assert_eq!(typed(&r), format!("{MIXED} \u{4f60}\u{597d} and plain"));
    assert!(!b.notes.iter().any(|n| n.contains("connected again")), "{:?}", b.notes);
    assert_eq!((count(&r, "characters on"), r.pc.renewed()), (1, 1));
}

/// Text of all kinds one after the other: by keys, as characters, and by keys again.
#[test]
fn nothing_is_lost_or_doubled_in_the_middle_of_a_batch() {
    for model in Model::ALL {
        let r = rig_on(model);
        r.pc.takes_characters.store(true, Relaxed);
        r.good(json!([{ "do": "open_app", "name": "Notes" }, { "do": "tap", "text": "Tap to write" }, typing("abc "), typing("\u{fc}\u{1f44d} "), typing("xyz "), typing("\u{e9}!")]));
        assert_eq!((typed(&r).as_str(), r.pc.renewed()), ("abc \u{fc}\u{1f44d} xyz \u{e9}!", 1), "{model:?}");
    }
}

#[test]
fn a_phone_that_does_not_take_them_gets_nothing_wrong() {
    let r = notes();
    r.pc.takes_characters.store(false, Relaxed);
    let (e, _) = r.fails(json!([typing(MIXED)]), 0, Code::UntypableText);
    assert!(e.detail.contains("does not take them") && e.detail.contains("Nothing was typed") && !e.detail.contains('\u{fc}'), "{e:?}");
    assert_eq!(typed(&r), "");
    // it isn't tried again and again, and all else goes on
    r.fails(json!([typing(MIXED)]), 0, Code::UntypableText);
    assert_eq!(count(&r, "characters on"), 1);
    r.good(json!([typing("plain")]));
    assert_eq!(typed(&r), "plain");
}

#[test]
fn a_connection_lost_in_the_middle_of_a_text_is_told_and_not_made_up_for() {
    let r = notes();
    r.good(json!([typing("\u{fc}")]));
    r.sim.fault_during(1, Duration::from_millis(60), Fault::BluetoothLost);
    let long = "\u{e4}\u{f6}\u{fc} ".repeat(40);
    let (b, _) = r.batch(json!([typing(&long)]));
    let f = b.failed.expect("it was lost");
    assert!(f.sent && !f.error.retryable, "{f:?}");
    std::thread::sleep(Duration::from_millis(300));
    let all = format!("\u{fc}{long}");
    assert!(all.starts_with(&typed(&r)) && typed(&r).chars().count() < all.chars().count(), "{}", typed(&r));
}

/// The phone doesn't come back after the new connection: nothing was typed by then.
#[test]
fn a_phone_that_stays_away_got_nothing() {
    let mut cfg = quick();
    cfg.pace.turn = Duration::from_millis(1500);
    let r = rig_with(testkit::Config::default(), cfg);
    r.pc.takes_characters.store(true, Relaxed);
    r.good(json!([{ "do": "open_app", "name": "Notes" }, { "do": "tap", "text": "Tap to write" }]));
    r.pc.stays_away.store(true, Relaxed);
    let (b, _) = r.batch(json!([typing(MIXED)]));
    let f = b.failed.unwrap();
    assert!(!f.sent && f.error.detail.contains("Nothing was typed"), "{f:?}");
    assert_eq!(typed(&r), "");
}

#[test]
fn it_never_connects_again_where_that_would_harm() {
    let r = notes();
    r.sim.record_start(std::path::Path::new("never-written.mp4"), false).unwrap();
    let (e, _) = r.fails(json!([typing(MIXED)]), 0, Code::NotPermitted);
    assert!(e.detail.contains("recording") && e.detail.contains("Nothing was typed"), "{e:?}");
    assert_eq!((typed(&r).as_str(), r.pc.renewed()), ("", 0));
}

#[test]
fn it_is_taken_back_however_the_agent_leaves() {
    for way in ["done", "pause", "an error, then away"] {
        let mut cfg = quick();
        cfg.lease = Duration::from_millis(400);
        let r = rig_with(testkit::Config::default(), cfg);
        r.pc.takes_characters.store(true, Relaxed);
        r.good(json!([{ "do": "open_app", "name": "Notes" }, { "do": "tap", "text": "Tap to write" }, typing(MIXED)]));
        assert!(r.pc.offered.load(Relaxed), "{way}");
        match way {
            "done" => drop(r.good(json!([{ "do": "done" }]))),
            "pause" => r.obs.paused(true),
            _ => {
                r.fails(json!([{ "do": "tap", "text": "Nowhere", "timeout_ms": 100 }]), 0, Code::TargetNotFound);
                r.obs.client_gone(&r.me);
            }
        }
        assert!(eventually(|| !r.pc.offered.load(Relaxed)), "{way}: it stays offered");
        assert_eq!((typed(&r).as_str(), count(&r, "characters off")), (MIXED, 1), "{way}");
        // and it comes again when it is needed again
        r.obs.paused(false);
        r.good(json!([typing("\u{e9}")]));
        assert_eq!((typed(&r), count(&r, "characters on")), (format!("{MIXED}\u{e9}"), 2), "{way}");
    }
}

#[test]
fn it_stays_while_an_agent_has_the_phone() {
    let r = notes();
    r.good(json!([typing("\u{fc}")]));
    for _ in 0..4 {
        std::thread::sleep(Duration::from_millis(600));
        r.good(json!([{ "do": "wait", "ms": 10 }]));
    }
    assert_eq!((count(&r, "characters off"), r.pc.renewed()), (0, 1));
}

#[test]
fn a_form_takes_them_too() {
    let r = rig();
    r.pc.takes_characters.store(true, Relaxed);
    r.sim.ui(|u| u.show(Lab::open("form 1")));
    r.sim.shown();
    r.screen(json!({ "force": true })).unwrap();
    r.good(json!([{ "do": "type", "into": "Tree", "text": "B\u{e4}ume" }, { "do": "type", "into": "Colour", "text": "Gr\u{fc}n" }]));
    r.good(json!([{ "do": "type", "into": "Colour", "text": "Wei\u{df}", "replace": true }]));
    let got = r.sim.ui(|u| u.page::<Lab>().fields.iter().filter(|f| !f.text.is_empty()).map(|f| (f.id.clone(), f.text.clone())).collect::<Vec<_>>());
    assert_eq!(got, [("Tree".to_owned(), "B\u{e4}ume".to_owned()), ("Colour".to_owned(), "Wei\u{df}".to_owned())]);
    assert_eq!(r.pc.renewed(), 1);
}
