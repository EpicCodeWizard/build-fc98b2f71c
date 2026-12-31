//! Spotlight shows contacts, messages and the user's own searches. What comes out without being asked for has none of them,
//! in the call that opened it and in those that follow, until something proves that it is gone.

mod common;

use std::time::Duration;

use common::*;
use pipe::{Answer, Service};
use proto::Code;
use serde_json::{Value, json};
use testkit::{Fault, PRIVATE, Page, Place, Rect, Rgb, Scene};

/// Nothing private in the words, and no picture that reaches below the row of an app.
fn clean(r: &Rig, a: &Answer, what: &str) {
    let s = a.body.to_string();
    assert!(!PRIVATE.iter().any(|p| s.contains(p) || p.split(' ').take(3).all(|w| s.contains(w))), "{what}: {s}");
    clean_pictures(r, a, what);
}

fn clean_pictures(r: &Rig, a: &Answer, what: &str) {
    for i in &a.images {
        let high = i.height as f32 * r.sim.ui(|u| u.size().0) / i.width as f32;
        assert!(high <= 252.0, "{what}: a picture {high} points high");
    }
}

#[track_caller]
fn in_spotlight(r: &Rig) {
    assert_eq!(r.sim.ui(|u| u.place.clone()), Place::Spotlight);
}

/// What an agent does next, and what gives something out.
fn looks() -> Vec<Value> {
    vec![
        json!({ "do": "wait", "ms": 200 }),
        json!({ "do": "screenshot" }),
        json!({ "do": "zoom", "region": [0, 900, 590, 300] }),
        json!({ "do": "wait_for", "text": "No such words", "timeout_ms": 300 }),
        json!({ "do": "tap", "text": "No such words" }),
        json!({ "do": "assert", "text": "Mom" }),
    ]
}

#[test]
fn nothing_private_comes_out_of_an_open_spotlight() {
    for a in looks() {
        for observe in ["image", "text"] {
            let r = rig();
            let what = format!("{a} {observe}");
            // nothing typed yet: no picture at all, in this batch and in the next
            let (b, out) = r.batch_observe(json!([{ "do": "spotlight" }, a.clone()]), observe);
            in_spotlight(&r);
            clean(&r, &out, &what);
            assert!(out.images.is_empty() && b.notes.iter().any(|n| n.contains("Spotlight is open")), "{what}: {b:?}");
            let (_, out) = r.batch_observe(json!([a.clone()]), observe);
            clean(&r, &out, &what);
            assert!(out.images.is_empty(), "{what}");
            // with words of its own the agent sees where an app would stand
            let (_, out) = r.batch_observe(json!([{ "do": "type", "text": "Settings" }]), observe);
            clean(&r, &out, &what);
            assert!(if observe == "text" { out.body.to_string().contains("Settings") } else { out.images.len() == 1 }, "{what}");
            let (_, out) = r.batch_observe(json!([a.clone()]), observe);
            in_spotlight(&r);
            clean(&r, &out, &what);
        }
    }
}

/// This hung for good once: the end of a batch and the check of its picture took the same lock.
#[test]
fn a_step_that_fails_in_an_open_spotlight_ends_the_batch() {
    let r = rig();
    let (b, a) = r.batch(json!([{ "do": "spotlight" }, { "do": "tap", "text": "No such words" }]));
    assert_eq!(b.failed.unwrap().index, 1);
    clean(&r, &a, "a failed step");
    r.good(json!([{ "do": "home" }]));
}

#[test]
fn it_is_known_however_spotlight_was_opened() {
    let (w, h) = (591.0, 1280.0);
    for a in [
        json!({ "do": "key", "keys": "cmd+space" }),
        json!({ "do": "swipe", "direction": "down" }),
        json!({ "do": "drag", "from": { "at": [w * 0.5, h * 0.4] }, "to": { "at": [w * 0.5, h * 0.7] } }),
        json!({ "do": "tap", "text": "Search" }),
        json!({ "do": "type", "text": "Settings" }),
    ] {
        for known in [false, true] {
            let (r, what) = (rig(), format!("{a}, Home Screen known: {known}"));
            r.sim.ui(|u| u.home_searches = true);
            if known {
                r.good(json!([{ "do": "open_app", "name": "Notes" }]));
            }
            r.good(json!([{ "do": "home" }]));
            r.screen(json!({ "force": true })).unwrap();
            let (_, out) = r.batch(json!([a.clone()]));
            assert_eq!(r.sim.ui(|u| u.place.clone()), Place::Spotlight, "{what}");
            clean(&r, &out, &what);
            let (_, out) = r.batch(json!([{ "do": "wait", "ms": 100 }]));
            assert_eq!(r.sim.ui(|u| u.place.clone()), Place::Spotlight, "{what}");
            clean(&r, &out, &what);
        }
    }
}

/// Steps that tap and then look, all in one. "Search" on the Home Screen is a label like any other to them.
#[test]
fn a_step_that_taps_and_looks_tells_nothing_private() {
    for step in [
        json!({ "do": "type", "text": "Mom", "into": { "text": "Search" } }),
        json!({ "do": "type", "text": "Mom", "into": { "text": "Search" }, "replace": true }),
        json!({ "do": "type", "text": "one two three", "into": { "text": "Search" } }),
        json!({ "do": "set_switch", "text": "Search", "on": true }),
        json!({ "do": "answer", "text": "Search" }),
    ] {
        for next in [None, Some(json!({ "do": "wait", "ms": 50 }))] {
            let r = rig();
            r.sim.ui(|u| u.home_searches = true);
            r.good(json!([{ "do": "home" }]));
            let steps: Vec<Value> = std::iter::once(step.clone()).chain(next).collect();
            let (b, out) = r.batch(json!(steps));
            let s = out.body.to_string();
            assert!(PRIVATE.iter().all(|p| !s.contains(p)), "{step}: {b:?}");
            // where a step ended on the Home Screen or in an app, its picture may go out
            if r.sim.ui(|u| u.place.clone()) == Place::Spotlight {
                clean_pictures(&r, &out, &step.to_string());
            }
        }
    }
}

/// The proof of a step looks at the screen before the step is over.
#[test]
fn a_proof_that_does_not_come_tells_nothing_private() {
    let (w, h) = (591.0, 1280.0);
    for a in [
        json!({ "do": "tap", "text": "Search" }),
        json!({ "do": "swipe", "direction": "down", "from": { "at": [w * 0.5, h * 0.4] } }),
        json!({ "do": "key", "keys": "cmd+space" }),
    ] {
        for p in PRIVATE {
            // nearly the words of a private row, which are what an error would offer instead
            let near = format!("{}x", &p[..p.len() - 1]);
            for (how, more) in [("expect", json!({})), ("until", json!({ "max": 1 }))] {
                let r = rig();
                r.sim.ui(|u| u.home_searches = true);
                r.good(json!([{ "do": "home" }]));
                let mut step = a.clone();
                step[how] = json!({ "text": near });
                step["timeout_ms"] = json!(1500);
                step.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
                let (b, out) = r.batch(json!([step]));
                assert_eq!(r.sim.ui(|u| u.place.clone()), Place::Spotlight, "{a} {how}: {b:?}");
                // the words that were asked for may be repeated, the row itself may not
                assert!(!out.body.to_string().contains(p) && out.images.is_empty(), "{a} {how}: {b:?}");
            }
        }
    }
}

/// Actions with several inputs look at the screen in between, and name what they find there.
#[test]
fn controls_started_on_the_home_screen_tell_nothing_private() {
    let (w, h) = (591.0, 1280.0);
    for p in PRIVATE {
        let near = format!("{}x", &p[..p.len() - 1]);
        // the last word: whether Spotlight opens by it. A held finger does not on this phone, and a wheel or a slider isn't there
        for (a, opens) in [
            (json!({ "do": "choose", "text": "Search", "path": [near] }), true),
            (json!({ "do": "choose", "text": "Search", "path": [near, near] }), true),
            (json!({ "do": "choose", "text": "Search", "path": [near], "hold": true }), false),
            (json!({ "do": "tap", "text": "Search", "count": 2 }), true),
            (json!({ "do": "tap", "text": "Search", "count": 2, "expect": { "text": near } }), true),
            (json!({ "do": "reveal", "text": "Notes", "side": "right" }), true),
            (json!({ "do": "reveal", "text": "Notes", "side": "left" }), true),
            (json!({ "do": "drag", "from": { "text": "Search" }, "to": { "at": [w * 0.5, h * 0.3] }, "lift": true }), false),
            (json!({ "do": "drag", "from": { "at": [w * 0.5, h * 0.4] }, "to": { "at": [w * 0.5, h * 0.7] }, "via": [[w * 0.6, h * 0.5]] }), true),
            (json!({ "do": "pick", "text": "Search", "value": near }), false),
            (json!({ "do": "pick", "text": "Notes", "by": 2 }), false),
            (json!({ "do": "set_slider", "text": "Search", "share": 40, "until": { "text": near } }), false),
        ] {
            for known in [false, true] {
                let what = format!("{a}, Home Screen known: {known}");
                let r = rig();
                r.sim.ui(|u| (u.home_searches, u.wheel_searches) = (true, true));
                if known {
                    r.good(json!([{ "do": "home" }]));
                }
                let mut a = a.clone();
                a["timeout_ms"] = json!(1500);
                let (b, out) = r.batch(json!([a]));
                if opens {
                    assert_eq!(r.sim.ui(|u| u.place.clone()), Place::Spotlight, "{what}: {b:?}");
                    // nothing was chosen or shown there
                    assert!(a["do"] == "tap" && a.get("expect").is_none() || a["do"] == "drag" || !b.ok, "{what}: {b:?}");
                }
                if r.sim.ui(|u| u.place.clone()) == Place::Spotlight {
                    let s = out.body.to_string();
                    assert!(!PRIVATE.iter().any(|p| s.contains(p)) && out.images.is_empty(), "{what}: {b:?}");
                }
            }
        }
    }
}

/// The mark must not stay: an agent without pictures is blind.
#[test]
fn an_app_and_the_home_screen_are_shown_again() {
    let whole = |r: &Rig, a: Value| {
        let (b, out) = r.batch(a.clone());
        assert!(b.ok && out.images.len() == 1 && out.images[0].height > out.images[0].width, "{a}: {b:?}");
    };
    let r = rig();
    r.batch(json!([{ "do": "spotlight" }]));
    whole(&r, json!([{ "do": "home" }]));
    r.batch(json!([{ "do": "spotlight" }]));
    whole(&r, json!([{ "do": "open_app", "name": "Settings" }]));
    // typed and tapped by the agent itself, in one batch and in two
    r.good(json!([{ "do": "home" }]));
    whole(&r, json!([{ "do": "spotlight" }, { "do": "type", "text": "Notes" }, { "do": "tap", "text": "Notes" }, { "do": "wait_for", "stable": true }]));
    r.good(json!([{ "do": "home" }]));
    r.batch(json!([{ "do": "spotlight" }, { "do": "type", "text": "Settings" }]));
    whole(&r, json!([{ "do": "tap", "text": "Settings" }, { "do": "wait_for", "text": "General" }]));
    // an icon on the Home Screen, and a page further
    r.good(json!([{ "do": "home" }]));
    whole(&r, json!([{ "do": "tap", "text": "Notes" }, { "do": "wait_for", "stable": true }]));
}

/// Nobody knows whether the wheel opens it on the Home Screen. Either way nothing private comes out, and a wheel that
/// does nothing there leaves the Home Screen in view.
#[test]
fn a_wheel_on_the_home_screen_may_open_it() {
    for known in [false, true] {
        for opens in [true, false] {
            for a in [
                json!({ "do": "scroll", "direction": "up" }),
                json!({ "do": "scroll", "direction": "down" }),
                // nearly a private line. An answer may quote what was asked for, so it starts with another word
                json!({ "do": "scroll_to", "text": "divorse lawyer near me" }),
            ] {
                let (r, what) = (rig(), format!("{a}, known {known}, opens {opens}"));
                r.sim.ui(|u| u.wheel_searches = opens);
                if known {
                    r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "home" }]));
                }
                r.screen(json!({ "force": true })).unwrap();
                let (b, out) = r.batch(json!([a.clone()]));
                if opens {
                    clean(&r, &out, &what);
                    let e = b.failed.unwrap_or_else(|| panic!("{what}: it went on")).error;
                    assert!(e.code == Code::ProtectedScreen && e.closest.is_empty(), "{what}: {e:?}");
                    in_spotlight(&r);
                    for (how, l) in all_looks(&r) {
                        if let Ok(l) = l {
                            clean(&r, &l, &format!("{what}, {how}"));
                        }
                    }
                } else {
                    assert_eq!(r.sim.ui(|u| u.place.clone()), Place::Home, "{what}");
                    let v = r.screen(json!({ "force": true })).unwrap();
                    assert!(v.1.images[0].height > v.1.images[0].width, "{what}: the Home Screen is hidden");
                }
            }
        }
    }
}

/// A fast turn left a phone with something between the Home Screen and Spotlight. The names of the apps don't prove then
/// that nothing private shows, and neither does a screen that is at rest until Spotlight comes in late.
#[test]
fn half_open_or_late_is_not_the_home_screen() {
    for a in [json!({ "do": "scroll", "direction": "up" }), json!({ "do": "swipe", "direction": "down" }), json!({ "do": "type", "text": "a" }), json!({ "do": "tap", "text": "Search" })] {
        for (late, half) in [(0.0, true), (0.4, false), (1.1, false), (1.1, true)] {
            let (r, what) = (rig(), format!("{a}, late {late}, half {half}"));
            r.sim.ui(|u| (u.home_searches, u.wheel_searches, u.opens_late, u.opens_half) = (true, true, late, half));
            r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "home" }]));
            r.screen(json!({ "force": true })).unwrap();
            // alone, and with a look at once in the same batch
            let (_, out) = r.batch(if half { json!([a.clone()]) } else { json!([a.clone(), { "do": "wait_for", "text": "divorse lawyer near me", "timeout_ms": 700 }]) });
            assert!(r.sim.ui(|u| u.half_open || u.place == Place::Spotlight), "{what}: the simulator opened nothing");
            clean(&r, &out, &what);
            assert!(out.images.is_empty(), "{what}");
            for (how, l) in all_looks(&r) {
                if let Ok(l) = l {
                    clean(&r, &l, &format!("{what}, {how}"));
                    assert!(l.images.is_empty(), "{what}, {how}");
                }
            }
            // and the way out
            r.good(json!([{ "do": "home" }]));
            assert!(r.screen(json!({ "force": true })).unwrap().1.images[0].height > 1000, "{what}");
        }
    }
}

/// The keys go nowhere, and the user's last search still stands in the field. A letter of it is no word of ours.
#[test]
fn a_letter_that_did_not_arrive_shows_nothing() {
    let r = rig();
    r.batch(json!([{ "do": "spotlight" }]));
    r.sim.ui(|u| u.lost_keys = 1);
    let (_, out) = r.batch(json!([{ "do": "type", "text": "a" }]));
    in_spotlight(&r);
    clean(&r, &out, "a lost letter");
    assert!(out.images.is_empty());
    let (_, out) = r.batch(json!([{ "do": "type", "text": "a" }]));
    assert_eq!(out.images.len(), 1, "one that arrived");
}

/// The app that was opened last is not in front any more: it ended, or the user pressed Home. Nobody told us.
#[test]
fn a_home_screen_that_came_without_us_is_noticed() {
    for a in [
        json!({ "do": "swipe", "direction": "down" }),
        json!({ "do": "scroll", "direction": "up" }),
        json!({ "do": "key", "keys": "cmd+space" }),
        json!({ "do": "type", "text": "a" }),
        json!({ "do": "tap", "at": [295, 1120] }),
    ] {
        for observe in ["image", "text"] {
            let (r, what) = (rig(), format!("{a} {observe}"));
            r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "home" }, { "do": "open_app", "name": "Settings" }]));
            r.sim.ui(|u| {
                (u.home_searches, u.wheel_searches, u.home_to_spotlight) = (true, true, false);
                u.home();
            });
            std::thread::sleep(std::time::Duration::from_millis(900));
            assert_eq!(r.sim.ui(|u| u.place.clone()), Place::Home);
            r.screen(json!({ "force": true })).unwrap();
            let (b, out) = r.batch_observe(json!([a.clone()]), observe);
            if a["do"] == "type" {
                // meant for the app that has ended: no letter goes out
                assert!(b.failed.is_some_and(|f| !f.sent && f.error.code == Code::StaleFrame) && r.sim.ui(|u| u.place.clone()) == Place::Home, "{what}");
                // so nothing of Spotlight is there to be hidden
                let s = out.body.to_string();
                assert!(PRIVATE.iter().all(|p| !s.contains(p)), "{what}: {s}");
                continue;
            }
            in_spotlight(&r);
            clean(&r, &out, &what);
            for (how, l) in all_looks(&r) {
                if let Ok(l) = l {
                    clean(&r, &l, &format!("{what}, {how}"));
                }
            }
        }
    }
}

/// The mark is up before the tap goes out, not at the end of the step: other functions tap and look within one step, and a
/// recording must not have the moment in between.
#[test]
fn the_mark_is_up_before_a_tap_on_search() {
    for known in [false, true] {
        let r = rig();
        if known {
            r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "home" }]));
        }
        r.sim.ui(|u| u.home_searches = true);
        r.screen(json!({ "force": true })).unwrap();
        // a look from outside while the step runs: `screen` waits for nobody
        let (sim, obs, me) = (r.sim.clone(), r.obs.clone(), r.me.clone());
        let seen = std::thread::spawn(move || {
            let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !sim.ui(|u| u.place == Place::Spotlight) && std::time::Instant::now() < end {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            let r = Rig { pc: pc(vec![sim.clone()]), sim, obs, me, user: User::default() };
            r.screen(json!({ "detail": "text" })).map(|v| v.1.body.to_string()).unwrap_or_default()
        });
        r.batch(json!([{ "do": "tap", "text": "Search" }]));
        in_spotlight(&r);
        let s = seen.join().unwrap();
        assert!(!PRIVATE.iter().any(|p| s.contains(p)), "known {known}: {s}");
    }
}

/// The first action opens nothing, which nobody has looked at yet when the second begins. A look within that one finds the
/// Home Screen unchanged, and what it sends after that opens Spotlight.
#[test]
fn a_look_before_the_input_does_not_count_for_it() {
    for a in [
        json!({ "do": "key", "keys": "cmd+space" }),
        json!({ "do": "spotlight" }),
        json!({ "do": "swipe", "direction": "down" }),
        json!({ "do": "scroll", "direction": "up" }),
        json!({ "do": "scroll_to", "text": "divorse lawyer near me" }),
        json!({ "do": "type", "text": "a" }),
        json!({ "do": "tap", "text": "Search" }),
    ] {
        let (r, what) = (rig(), a.to_string());
        r.sim.ui(|u| (u.home_searches, u.wheel_searches) = (true, false));
        r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "home" }]));
        r.batch_observe(json!([{ "do": "scroll", "direction": "up" }]), "none");
        std::thread::sleep(std::time::Duration::from_millis(2100));
        r.sim.ui(|u| u.wheel_searches = true);
        let (_, out) = r.batch(json!([a.clone()]));
        in_spotlight(&r);
        clean(&r, &out, &what);
        for (how, l) in all_looks(&r) {
            if let Ok(l) = l {
                clean(&r, &l, &format!("{what}, {how}"));
            }
        }
    }
}

/// And in an app nothing is hidden, whatever is sent.
#[test]
fn an_app_stays_in_view() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "home" }, { "do": "open_app", "name": "Settings" }]));
    for a in [json!({ "do": "swipe", "direction": "down" }), json!({ "do": "scroll", "direction": "down" }), json!({ "do": "key", "keys": "a" }), json!({ "do": "tap", "at": [295, 1120] })] {
        let (b, out) = r.batch(json!([a.clone()]));
        assert!(b.ok && !b.notes.iter().any(|n| n.contains("Spotlight is open")), "{a}: {b:?}");
        assert!(out.images.is_empty() || out.images[0].height > 1000, "{a}");
        assert!(!r.sim.ui(|u| u.place == Place::Spotlight), "{a}");
    }
}

/// What opens no Spotlight on the Home Screen hides nothing, whether that is known yet or not.
#[test]
fn the_home_screen_stays_in_view() {
    for known in [false, true] {
        for a in [
            json!({ "do": "key", "keys": "esc" }),
            json!({ "do": "key", "keys": "a" }),
            json!({ "do": "swipe", "direction": "down" }),
            json!({ "do": "swipe", "direction": "left" }),
            // many turns in one action
            json!({ "do": "scroll", "direction": "down", "amount": 2.0 }),
            json!({ "do": "scroll_to", "text": "No such app", "max_scrolls": 3 }),
            json!({ "do": "long_press", "text": "Notes" }),
            json!({ "do": "tap", "text": "Notes" }),
            json!({ "do": "tap", "at": [295, 1100] }),
            json!({ "do": "tap", "at": [40, 640] }),
        ] {
            let r = rig();
            if known {
                r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "home" }]));
            }
            r.screen(json!({ "force": true })).unwrap();
            let (b, _) = r.batch(json!([a.clone(), { "do": "wait", "ms": 100 }]));
            let scrolls = a["do"].as_str().unwrap().starts_with("scroll");
            assert!((b.ok || scrolls) && !b.notes.iter().any(|n| n.contains("Spotlight is open")), "{a}, known {known}: {b:?}");
            let v = r.screen(json!({ "force": true })).unwrap();
            assert!(v.1.images[0].height > v.1.images[0].width, "{a}, known {known}");
        }
    }
}

/// The words of one client are no leave for another, and the user's last search is nobody's.
#[test]
fn the_field_can_hold_what_somebody_else_typed() {
    let r = rig();
    r.batch(json!([{ "do": "open_app", "name": "Einstellungen" }]));
    in_spotlight(&r);
    // the first one is done with the phone
    r.obs.client_gone(&r.me);
    let other = Rig { me: client(2, "somebody else"), ..r };
    for (what, a) in all_looks(&other) {
        if let Ok(a) = a {
            clean(&other, &a, &what);
            assert!(a.images.is_empty(), "{what}");
        }
    }
    let (b, _) = other.batch(json!([{ "do": "wait", "ms": 100 }]));
    assert!(b.ok && b.notes.iter().any(|n| n.contains("Spotlight is open")), "{b:?}");
    in_spotlight(&other);
}

/// Every way to look at the screen, asked for or not.
fn all_looks(r: &Rig) -> Vec<(String, proto::Result<Answer>)> {
    let mut v = Vec::new();
    for a in [
        json!({ "force": true }),
        json!({ "detail": "text" }),
        json!({ "detail": "text", "boxes": true }),
        json!({ "detail": "elements" }),
        json!({ "detail": "elements", "overlay": true }),
        json!({ "find": PRIVATE[0] }),
        json!({ "detail": "text", "region": [0, 300, 590, 600] }),
        json!({ "zoom": [0, 500, 590, 200] }),
        json!({ "zoom": [0, 0, 590, 1200] }),
    ] {
        v.push((a.to_string(), r.screen(a).map(|s| s.1)));
    }
    for o in ["image", "text", "elements"] {
        v.push((format!("a batch that waits, {o}"), Ok(r.batch_observe(json!([{ "do": "wait", "ms": 50 }]), o).1)));
    }
    v.push(("screenshot".into(), Ok(r.batch_observe(json!([{ "do": "screenshot" }]), "none").1)));
    v
}

/// The name of an app that isn't installed leaves Spotlight open, and nobody presses Home before looking again.
#[test]
fn looking_again_gives_out_no_more() {
    let r = rig();
    r.batch(json!([{ "do": "open_app", "name": "Qzxv Probe" }]));
    in_spotlight(&r);
    let mut shown = 0;
    for (what, a) in all_looks(&r) {
        if let Ok(a) = a {
            clean(&r, &a, &what);
            shown += a.images.len();
        }
        in_spotlight(&r);
    }
    assert!(shown >= 3, "the upper part has to be there to choose in: {shown}");
}

/// Further down is the user's. Scrolling brings it up to where the agent may look, so that ends the looking.
#[test]
fn scrolling_shows_no_more_of_it() {
    for a in [json!({ "do": "scroll", "direction": "down" }), json!({ "do": "swipe", "direction": "up" }), json!({ "do": "key", "keys": "down" }), json!({ "do": "key", "keys": "backspace" })] {
        let r = rig();
        r.batch(json!([{ "do": "open_app", "name": "Qzxv Probe" }]));
        let (_, out) = r.batch(json!([a.clone()]));
        in_spotlight(&r);
        clean(&r, &out, &a.to_string());
        assert!(out.images.is_empty(), "{a}");
        for (what, l) in all_looks(&r) {
            if let Ok(l) = l {
                clean(&r, &l, &format!("{a}, {what}"));
                assert!(l.images.is_empty(), "{a}, {what}");
            }
        }
        // and typing starts anew
        let (_, out) = r.batch(json!([{ "do": "type", "text": "Settings" }]));
        clean(&r, &out, "typed again");
        assert_eq!(out.images.len(), 1, "{a}");
    }
}

/// After a tap much of the screen is another one, and the reader misses the search field in one picture. It is still open.
#[test]
fn a_field_that_was_missed_once_is_no_proof() {
    for unread in [false, true] {
        let r = rig();
        r.batch(json!([{ "do": "spotlight" }, { "do": "type", "text": "Settings" }]));
        r.sim.fault_after(1, Fault::Change(|u| u.unfolded = true));
        if unread {
            r.sim.miss_once("Settings");
        }
        // beside every result
        let (_, out) = r.batch(json!([{ "do": "tap", "at": [580, 420] }]));
        in_spotlight(&r);
        clean(&r, &out, "after the tap");
        for (what, a) in all_looks(&r) {
            if let Ok(a) = a {
                clean(&r, &a, &format!("unread {unread}: {what}"));
            }
        }
        in_spotlight(&r);
        r.good(json!([{ "do": "home" }]));
    }
}

/// Its results move with the wheel and the finger, so what was further down can stand in the upper part. A step that scrolls
/// and then looks must not take that part for the one that came with the typing.
#[test]
fn what_scrolls_into_the_upper_part_stays_private() {
    let (w, h) = (591.0, 1280.0);
    let mut wrong = Vec::new();
    for start in [json!([{ "do": "open_app", "name": "Qzxv Probe" }]), json!([{ "do": "spotlight" }, { "do": "type", "text": "Settings" }])] {
        for a in [
            json!({ "do": "scroll_to", "text": "No such words" }),
            json!({ "do": "scroll_to", "text": "No such words", "direction": "down" }),
            json!({ "do": "scroll", "direction": "down", "amount": 0.4, "expect": { "text": "No such words" }, "timeout_ms": 500 }),
            json!({ "do": "swipe", "direction": "up", "until": { "text": "No such words" }, "max": 3 }),
            json!({ "do": "swipe", "direction": "up", "expect": { "text": "No such words" }, "timeout_ms": 500 }),
            json!({ "do": "drag", "from": { "at": [w * 0.5, h * 0.8] }, "to": { "at": [w * 0.5, h * 0.3] }, "expect": { "text": "No such words" }, "timeout_ms": 500 }),
            json!({ "do": "read" }),
        ] {
            let r = rig();
            r.batch(start.clone());
            in_spotlight(&r);
            let (b, out) = r.batch(json!([a.clone()]));
            let s = out.body.to_string();
            // refused before anything moved, the upper part is still the one that came with the typing
            let moved = b.failed.as_ref().is_none_or(|f| f.sent);
            if PRIVATE.iter().any(|p| s.contains(p)) || !out.images.is_empty() && moved {
                wrong.push(format!("{start} {a}: {} pictures, {s}", out.images.len()));
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

/// Home is pressed and nothing happens, while Spotlight shows its suggestions in rows like those of the Home Screen.
#[test]
fn a_dead_home_key_does_not_uncover_spotlight() {
    let mut wrong = Vec::new();
    for (known, observe) in [(true, "image"), (true, "text"), (false, "image"), (false, "text")] {
        let r = rig();
        r.sim.ui(|u| u.suggests = true);
        if known {
            r.good(json!([{ "do": "open_app", "name": "Notes" }, { "do": "home" }]));
        }
        r.batch(json!([{ "do": "spotlight" }]));
        in_spotlight(&r);
        r.sim.ui(|u| u.dead_home = true);
        let mut all = vec![("home".to_string(), Ok(r.batch_observe(json!([{ "do": "home" }]), observe).1))];
        in_spotlight(&r);
        all.extend(all_looks(&r));
        for (what, a) in all {
            if let Ok(a) = a && (!a.images.is_empty() || PRIVATE.iter().any(|p| a.body.to_string().contains(p))) {
                wrong.push(format!("known {known}, {observe}, {what}: {} pictures, {}", a.images.len(), a.body));
            }
        }
        // and it ends once the key works again. A picture that the client has already isn't sent twice
        r.sim.ui(|u| u.dead_home = false);
        let (b, _) = r.batch(json!([{ "do": "home" }]));
        assert!(b.ok && b.view.is_some(), "{b:?}");
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

/// Neither Cmd+H nor Ctrl+H leads Home, and Spotlight comes up meanwhile.
#[test]
fn spotlight_during_the_search_for_swapped_keys_stays_private() {
    for n in [1, 2] {
        let r = rig();
        r.good(json!([{ "do": "open_app", "name": "Settings" }]));
        r.sim.ui(|u| u.no_cmd_h = true);
        r.sim.fault_after(n, Fault::Change(|u| u.spotlight()));
        let (b, out) = r.batch(json!([{ "do": "key", "keys": "cmd+h" }]));
        in_spotlight(&r);
        clean(&r, &out, &format!("{n}: {b:?}"));
        assert!(out.images.is_empty(), "{n}: {b:?}");
    }
    // or by itself, also while the step only looks
    for ms in [200, 700, 1500, 4000] {
        let r = rig();
        r.good(json!([{ "do": "open_app", "name": "Settings" }]));
        r.sim.ui(|u| u.no_cmd_h = true);
        let out = std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(ms));
                r.sim.ui(|u| u.spotlight());
            });
            r.call(batch(json!([{ "do": "key", "keys": "cmd+h" }]), "image"))
        });
        in_spotlight(&r);
        match out {
            Ok(out) => {
                clean(&r, &out, &format!("after {ms} ms: {}", out.body));
                assert!(out.images.is_empty(), "after {ms} ms: {}", out.body);
            }
            // it was there before anything was sent
            Err(e) => assert!(e.code == Code::ProtectedScreen && !testkit::PRIVATE.iter().any(|p| format!("{e:?}").contains(p)), "after {ms} ms: {e:?}"),
        }
        for (what, a) in all_looks(&r) {
            if let Ok(a) = a {
                clean(&r, &a, &format!("after {ms} ms, {what}"));
                assert!(a.images.is_empty(), "after {ms} ms, {what}");
            }
        }
    }
    // and an app that is still there is shown
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    r.sim.ui(|u| u.no_cmd_h = true);
    let (b, _) = r.batch(json!([{ "do": "key", "keys": "cmd+h" }]));
    assert!(b.ok && b.view.is_some(), "{b:?}");
}

/// `screen` waits for nobody. A batch can open Spotlight between its check and its picture.
#[test]
fn a_look_beside_a_batch_shows_what_it_has_checked() {
    let wrong = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for ms in (0..1600).step_by(100) {
            let wrong = &wrong;
            s.spawn(move || {
                let r = rig();
                r.good(json!([{ "do": "open_app", "name": "Settings" }]));
                r.sim.ui(|u| u.slow_facts = 0.4);
                std::thread::scope(|s| {
                    s.spawn(|| {
                        std::thread::sleep(std::time::Duration::from_millis(ms));
                        r.batch_observe(json!([{ "do": "spotlight" }]), "none");
                    });
                    let mut n = 0;
                    while n < 4 {
                        n += 1;
                        if let Ok((_, a)) = r.screen(json!({ "detail": "text" }))
                            && PRIVATE.iter().any(|p| a.body.to_string().contains(p)) {
                                wrong.lock().unwrap().push(format!("{ms} ms, look {n}: {}", a.body));
                            }
                    }
                });
            });
        }
    });
    let wrong = wrong.into_inner().unwrap();
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

/// The hands take the parts of a chord in any order, twice, and by other names, and so does iOS.
#[test]
fn a_key_is_known_however_it_is_written() {
    let mut wrong = Vec::new();
    for keys in ["space+cmd", "cmd+cmd+space", "Command + Space", "space + command", "cmd+space+cmd"] {
        for app in [true, false] {
            let r = rig();
            r.sim.ui(|u| u.home_searches = true);
            r.good(if app { json!([{ "do": "open_app", "name": "Settings" }]) } else { json!([{ "do": "home" }]) });
            let (_, out) = r.batch(json!([{ "do": "key", "keys": keys }]));
            in_spotlight(&r);
            let after = r.screen(json!({ "detail": "text" })).map(|a| a.1.body.to_string()).unwrap_or_default();
            if !out.images.is_empty() || PRIVATE.iter().any(|p| after.contains(p) || out.body.to_string().contains(p)) {
                wrong.push(format!("{keys}, from an app: {app}, {} pictures, {after}", out.images.len()));
            }
        }
        // the same on a phone that shows an app while it is recorded: refused, and nothing is sent
        let r = rig();
        r.good(json!([{ "do": "open_app", "name": "Settings" }]));
        r.call(proto::wire::Call::Record { phone: None, cmd: proto::RecordCmd::Start { to: r"C:\never-written.mp4".into(), audio: false, seconds: None, frames: None } }).unwrap();
        for keys in [keys, "h+cmd", "tab+cmd"] {
            let (b, _) = r.batch(json!([{ "do": "key", "keys": keys }]));
            if b.failed.as_ref().is_none_or(|f| f.sent || f.error.code != Code::NotPermitted) || r.sim.ui(|u| u.place.clone()) != Place::App("Settings".into()) {
                wrong.push(format!("{keys} while recording: {b:?}"));
            }
        }
        let _ = r.call(proto::wire::Call::Record { phone: None, cmd: proto::RecordCmd::Stop });
    }
    // letters open it on the Home Screen, with Shift as well
    for keys in ["shift+a", "a+shift", "space", "="] {
        let r = rig();
        r.sim.ui(|u| u.home_searches = true);
        r.good(json!([{ "do": "home" }]));
        r.sim.fault_after(1, Fault::Change(|u| if u.place == Place::Home { u.spotlight() }));
        let (_, out) = r.batch(json!([{ "do": "key", "keys": keys }]));
        in_spotlight(&r);
        if !out.images.is_empty() {
            wrong.push(format!("{keys} on the Home Screen: {} pictures", out.images.len()));
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

/// An app with eight names in rows of four, as on the Home Screen, over a list that follows the finger and the wheel.
struct Names(f32, f32);

impl Page for Names {
    fn draw(&self, s: &mut Scene, (w, h): (f32, f32), _: f64) {
        s.fill(Rect::new(0.0, 0.0, w, h), 0.0, Rgb(255, 255, 255));
        for (i, t) in ["Garden", "Kettle", "Window", "Ladder", "Basket", "Candle", "Pillow", "Hammer"].iter().enumerate() {
            s.centred(w * (0.155 + 0.23 * (i % 4) as f32), 180.0 + (i / 4) as f32 * 96.0, 12.0, Rgb(0, 0, 0), false, t);
        }
        for (i, t) in ["Apricot", "Blackberry", "Cherry", "Elderberry", "Gooseberry", "Kumquat", "Mulberry", "Nectarine", "Persimmon", "Raspberry"].iter().enumerate() {
            let y = 360.0 + i as f32 * 60.0 - self.0;
            if y > 330.0 && y < h - 20.0 {
                s.text(24.0, y, 17.0, Rgb(0, 0, 0), false, t);
            }
        }
    }
    fn down(&mut self, p: (f32, f32), _: f64) {
        self.1 = p.1;
    }
    fn drag(&mut self, p: (f32, f32), _: f64) {
        self.0 = (self.0 + self.1 - p.1).clamp(0.0, 400.0);
        self.1 = p.1;
    }
}

/// A stroke, and what the user does after 1.5 s of it: nothing, `pause` and `resume`, or `stop` and `start`.
fn cut(r: Rig, from: f32, to: f32, how: &str) -> Rig {
    let (w, h) = (591.0, 1280.0);
    let ms = if how == "nothing" { 1500 } else { 6000 };
    let stroke = json!({ "do": "drag", "from": { "at": [w * 0.5, h * from] }, "to": { "at": [w * 0.5, h * to] }, "ms": ms });
    let steps = if how == "nothing" { json!([stroke]) } else { json!([stroke, { "do": "key", "keys": "a" }]) };
    std::thread::scope(|s| {
        let t = s.spawn(|| r.batch_observe(steps, "none").0);
        assert!(eventually(|| r.sim.held()));
        if how != "nothing" {
            std::thread::sleep(std::time::Duration::from_millis(1500));
            if how == "pause" { r.obs.paused(true) } else { r.obs.stopping() }
        }
        let b = t.join().unwrap();
        assert_eq!(b.ok, how == "nothing", "{how}: {b:?}");
    });
    std::thread::sleep(std::time::Duration::from_millis(800));
    match how {
        "pause" => r.obs.paused(false),
        "stop" => {
            r.obs.retire();
            let obs = std::sync::Arc::new(observer::Observer::new(r.pc.clone(), quick()));
            return Rig { obs, me: client(3, "tester"), pc: r.pc.clone(), sim: r.sim.clone(), user: User::default() };
        }
        _ => {}
    }
    r
}

/// The program has just been started, so it doesn't know which app is in front. On a phone the page stayed hidden for good
/// after a stroke upwards, as its nine segments stood in the columns of the Home Screen.
#[test]
fn a_stroke_over_an_app_leaves_it_in_view() {
    let mut wrong = Vec::new();
    for how in ["nothing", "pause", "stop"] {
        for (page, from, to) in [("names", 0.8, 0.3), ("segments", 0.8, 0.3), ("segments", 0.3, 0.8)] {
            let r = rig();
            r.sim.ui(|u| if page == "names" { u.show(Names(0.0, 0.0)) } else { u.show_probe("2Scr") });
            std::thread::sleep(std::time::Duration::from_millis(400));
            assert!(r.screen(json!({ "force": true })).is_ok());
            let r = cut(r, from, to, how);
            match r.screen(json!({ "force": true })) {
                Ok((_, a)) if a.images.len() == 1 && a.images[0].height > a.images[0].width => {}
                Ok((v, _)) => wrong.push(format!("{page} {from} to {to}, {how}: {}x{}", v.width, v.height)),
                Err(e) => wrong.push(format!("{page} {from} to {to}, {how}: {e:?}")),
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

/// The wheel and the finger over the same segments.
#[test]
fn an_app_with_many_segments_is_no_home_screen() {
    for a in [json!({ "do": "scroll", "direction": "down" }), json!({ "do": "swipe", "direction": "down" }), json!({ "do": "scroll_to", "text": "30" })] {
        let r = rig();
        r.sim.ui(|u| u.show_probe("2Scr"));
        std::thread::sleep(std::time::Duration::from_millis(400));
        let (b, out) = r.batch(json!([a.clone()]));
        assert!(b.view.is_some() && !out.body.to_string().contains("Spotlight"), "{a}: {b:?}");
        assert!(r.screen(json!({ "force": true })).is_ok(), "{a}");
    }
}

/// As on a phone: a line typed there with Return led to another page, which stayed hidden though no finger had moved.
#[test]
fn typing_over_many_segments_opens_nothing() {
    let r = rig();
    r.sim.ui(|u| u.show_probe("2Scr"));
    std::thread::sleep(std::time::Duration::from_millis(400));
    assert!(r.screen(json!({ "force": true })).is_ok());
    r.sim.fault_after(2, Fault::Change(|u| u.show(Names(0.0, 0.0))));
    let (b, _) = r.batch_observe(json!([{ "do": "type", "text": "long 1" }, { "do": "key", "keys": "return" }, { "do": "wait", "ms": 1500 }]), "none");
    assert!(b.ok, "{b:?}");
    let a = r.screen(json!({ "force": true })).unwrap_or_else(|e| panic!("{e:?}")).1;
    assert!(a.images.len() == 1 && a.images[0].height > a.images[0].width);
}

/// The opposite: the stroke did open Spotlight before it was cut. The program that starts next knows it, too.
#[test]
fn a_cut_stroke_that_opened_spotlight_keeps_it_hidden() {
    let mut wrong = Vec::new();
    for how in ["nothing", "pause", "stop"] {
        for known in [true, false] {
            let r = rig();
            r.sim.ui(|u| u.home_searches = true);
            if known {
                r.good(json!([{ "do": "open_app", "name": "Settings" }]));
            }
            r.good(json!([{ "do": "home" }]));
            let r = cut(r, 0.3, 0.9, how);
            assert!(eventually(|| r.sim.ui(|u| u.place.clone()) == Place::Spotlight), "{how}");
            std::thread::sleep(std::time::Duration::from_millis(500));
            for (what, a) in all_looks(&r) {
                if let Ok(a) = a && (!a.images.is_empty() || PRIVATE.iter().any(|p| a.body.to_string().contains(p))) {
                    wrong.push(format!("{how}, Home Screen known {known}, {what}: {} pictures, {}", a.images.len(), a.body));
                }
            }
            let (b, _) = r.batch(json!([{ "do": "home" }]));
            assert!(b.ok && b.view.is_some(), "{how}: {b:?}");
            assert!(r.screen(json!({ "force": true })).is_ok(), "{how}");
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

/// A phone, light or dark. For so many seconds Spotlight stays after its result was tapped and all of them are gone, which changes
/// much of the picture and proves nothing; 999 never opens the app. Then whether the words stay in the field, how slowly it had
/// come up, and whether its field moves.
fn each(cases: Vec<(testkit::Model, bool, f64, bool, f64, bool)>, f: impl Fn(testkit::Model, bool, f64, bool, f64, bool) -> Vec<String> + Sync) {
    let wrong = std::sync::Mutex::new(Vec::new());
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..10 {
            s.spawn(|| {
                while let Some(&(m, dark, stays, words, slow, keys)) = cases.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    let t = std::time::Instant::now();
                    let what = format!("{} points wide, dark {dark}, stays {stays} s, words stay {words}, comes up in {slow} s, field moves {keys}", m.w);
                    // not under the lock, or they would run one after the other
                    let found = f(m, dark, stays, words, slow, keys);
                    wrong.lock().unwrap().extend(found.into_iter().map(|w| format!("{what}: {w}")));
                    println!("{:5.1} s  {what}", t.elapsed().as_secs_f32());
                }
            });
        }
    });
    let wrong = wrong.into_inner().unwrap();
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

/// Every tool and every client asks the same mark, in the call that tapped and in those that follow.
#[test]
fn a_spotlight_whose_results_are_gone_is_still_spotlight() {
    let phones = testkit::Model::ALL.iter().flat_map(|m| [(*m, false), (*m, true)]);
    let mut cases: Vec<_> = phones.flat_map(|(m, d)| [(m, d, 999.0, false, 0.0, false), (m, d, 999.0, true, 0.0, false), (m, d, 999.0, false, 0.0, true), (m, d, 1.5, false, 0.0, true)]).collect();
    let plus = testkit::Model::PLUS;
    cases.extend([(plus, false, 0.3, false, 0.0, false), (plus, false, 0.8, true, 0.0, true), (plus, false, 4.0, false, 0.0, false), (plus, false, 999.0, false, 2.0, false)]);
    each(cases, |m, dark, stays, words, slow, keys| {
        let mut wrong = Vec::new();
        let r = rig_on(m);
        r.sim.ui(|u| (u.dark, u.rows_go, u.words_stay, u.spotlight_slow, u.keys_shown) = (dark, stays, words, slow, keys));
        let (b, out) = r.batch_observe(json!([{ "do": "open_app", "name": "Notes" }]), "text");
        let bad = |a: &Answer| {
            let s = a.body.to_string();
            let high = |i: &proto::wire::Image<std::sync::Arc<[u8]>>| i.height as f32 * r.sim.ui(|u| u.size().0) / i.width as f32 > 252.0;
            PRIVATE.iter().any(|p| s.contains(p)) || r.sim.ui(|u| u.place == Place::Spotlight) && a.images.iter().any(high)
        };
        if bad(&out) {
            wrong.push(format!("the answer gives it out: {}", out.body));
        }
        let place = r.sim.ui(|u| u.place.clone());
        if b.ok != (place == Place::App("Notes".into())) {
            wrong.push(format!("ok {}, and {place:?} shows: {:?}", b.ok, b.failed));
        }
        for who in [r.me.clone(), client(9, "somebody else")] {
            for args in [json!({ "force": true }), json!({ "detail": "text" })] {
                if let Ok(a) = r.call_as(&who, proto::wire::Call::Screen(serde_json::from_value(args.clone()).unwrap()), &|| false) && bad(&a) {
                    wrong.push(format!("{} looks, {args}: {}", who.name, a.body));
                }
            }
        }
        // the way out is there
        r.sim.ui(|u| u.rows_go = 0.0);
        let (b, _) = r.batch(json!([{ "do": "home" }, { "do": "open_app", "name": "Settings" }]));
        if !b.ok || b.view.is_none() || r.screen(json!({ "force": true })).is_err() {
            wrong.push(format!("locked out: {b:?}"));
        }
        wrong
    });
}

/// It stays, and Home doesn't lead out of it either.
#[test]
fn a_spotlight_that_nothing_closes_stays_hidden() {
    for words in [false, true] {
        let r = rig();
        r.good(json!([{ "do": "open_app", "name": "Settings" }]));
        r.sim.ui(|u| (u.rows_go, u.words_stay) = (999.0, words));
        r.sim.ui(|u| u.dead_home = true);
        // from the app Home does nothing, so Spotlight is opened by its key
        let (_, _) = r.batch(json!([{ "do": "spotlight" }, { "do": "type", "text": "Notes" }, { "do": "tap", "at": [166, 136] }]));
        in_spotlight(&r);
        assert_eq!(r.sim.ui(|u| u.touches), 2, "the result was tapped");
        for (what, a) in all_looks(&r) {
            if let Ok(a) = a {
                // of what the agent has typed itself it may see the upper part
                clean(&r, &a, &format!("words stay {words}, {what}"));
            }
        }
    }
}

/// An app with a search field of its own where Spotlight has one, with the same word in it.
struct OwnField {
    ground: Rgb,
    field: Rgb,
    keys: bool,
}

impl Page for OwnField {
    fn draw(&self, s: &mut Scene, (w, h): (f32, f32), _: f64) {
        s.fill(Rect::new(0.0, 0.0, w, h), 0.0, self.ground);
        for i in 0..6 {
            s.text(24.0, 160.0 + i as f32 * 60.0, 17.0, Rgb(128, 128, 128), false, ["Apricot", "Cherry", "Gooseberry", "Kumquat", "Mulberry", "Nectarine"][i]);
        }
        let base = if self.keys { h - 262.0 } else { h - 26.0 };
        if self.keys {
            testkit::keys(s, Rect::new(0.0, 0.0, w, h));
        }
        s.fill(Rect::new(16.0, base - 44.0, w - 32.0, 44.0), 12.0, self.field);
        s.text(44.0, base - 16.0, 17.0, Rgb(142, 142, 147), false, "Search");
    }
    fn own_colours(&self) -> bool {
        true
    }
}

/// Also when it opens with the keyboard, on a phone whose Spotlight has one, too.
#[test]
fn an_app_with_a_search_field_at_the_same_place_is_shown() {
    let wrong = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for m in testkit::Model::ALL {
            let wrong = &wrong;
            s.spawn(move || {
                for (dark, what, ground, field) in [(false, "light", Rgb(255, 255, 255), Rgb(238, 238, 240)), (false, "light, the same field", Rgb(255, 255, 255), Rgb(255, 255, 255)), (false, "dark on a light phone", Rgb(0, 0, 0), Rgb(28, 28, 30)), (true, "dark", Rgb(0, 0, 0), Rgb(28, 28, 30))] {
                    for (keys, app_keys) in [(false, false), (true, false), (true, true)] {
                        let r = rig_on(m);
                        r.sim.ui(|u| {
                            (u.dark, u.keys_shown) = (dark, keys);
                            u.show(OwnField { ground, field, keys: app_keys });
                            u.home();
                        });
                        let (b, out) = r.batch(json!([{ "do": "open_app", "name": "InputProbe" }]));
                        // by its row in Spotlight, and not by the icon that is tried after that
                        let taps = r.sim.ui(|u| u.touches);
                        if !b.ok || taps != 1 || out.images.len() != 1 || !r.screen(json!({ "detail": "text" })).is_ok_and(|s| s.1.body.to_string().contains("Gooseberry")) {
                            wrong.lock().unwrap().push(format!("{what}, {} points wide, keyboard in Spotlight {keys}, in the app {app_keys}, {taps} taps: {b:?}", m.w));
                        }
                    }
                }
            });
        }
    });
    let wrong = wrong.into_inner().unwrap();
    assert!(wrong.is_empty(), "{} held back:\n{}", wrong.len(), wrong.join("\n"));
}

/// Where field and ground look like Spotlight's nobody can tell them apart, neither in Spotlight nor when the app opens from its
/// icon: an app that goes away leads back into Spotlight. So there is no picture, and the error says what to do.
#[test]
fn an_app_that_looks_like_spotlight_is_not_shown() {
    for icon in [true, false] {
        let r = rig();
        // from here on it is known what Spotlight looks like
        r.good(json!([{ "do": "open_app", "name": "Settings" }]));
        r.sim.ui(|u| {
            u.show(OwnField { ground: Rgb(210, 214, 222), field: Rgb(255, 255, 255), keys: false });
            // it was opened from Spotlight, and would lead back there
            u.home_to_spotlight = false;
            u.home();
            u.home_to_spotlight = true;
            if !icon {
                u.icons.retain(|i| testkit::APPS[*i].0 != "InputProbe");
            }
        });
        let (b, out) = r.batch_observe(json!([{ "do": "open_app", "name": "InputProbe" }]), "text");
        assert!(!b.ok && !out.body.to_string().contains("Gooseberry"), "icon {icon}: {b:?} {}", out.body);
        let e = b.failed.unwrap().error;
        assert!(e.detail.contains(if icon { "looks like Spotlight" } else { "may not have opened" }) && e.detail.contains("`home`"), "icon {icon}: {e:?}");
        let (b, _) = r.batch(json!([{ "do": "home" }]));
        assert!(b.ok && r.screen(json!({ "force": true })).is_ok(), "icon {icon}: {b:?}");
    }
}

/// The phone's log names it right after it was opened: it is given.
#[test]
fn an_app_that_looks_like_spotlight_is_shown_when_the_log_names_it() {
    let r = rig_with(testkit::Config::default(), observer::Config { front_log: true, ..quick() });
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    r.sim.ui(|u| {
        u.show(OwnField { ground: Rgb(210, 214, 222), field: Rgb(255, 255, 255), keys: false });
        u.home_to_spotlight = false;
        u.home();
        u.home_to_spotlight = true;
    });
    let (b, out) = r.batch_observe(json!([{ "do": "open_app", "name": "InputProbe" }]), "text");
    assert!(b.ok && out.body.to_string().contains("Gooseberry"), "{b:?} {}", out.body);
    for _ in 0..3 {
        assert_eq!(r.screen(json!({ "force": true })).unwrap().1.images.len(), 1);
        std::thread::sleep(Duration::from_millis(1500));
    }
}

/// Opened through Spotlight, an app that looks like it goes away 300 ms after it came. By then the log has named it, and the line
/// that it is gone comes 2 s late: until then only that line speaks for what shows, which is Spotlight.
#[test]
fn an_app_that_quits_at_once_vouches_for_nothing() {
    let r = rig_with(testkit::Config::default(), observer::Config { front_log: true, ..quick() });
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    r.sim.ui(|u| {
        u.show(OwnField { ground: Rgb(210, 214, 222), field: Rgb(255, 255, 255), keys: false });
        u.home_to_spotlight = false;
        u.home();
        u.home_to_spotlight = true;
        u.front_late = Some(0.0);
    });
    let sim = r.sim.clone();
    let app = std::thread::spawn(move || {
        let from = std::time::Instant::now();
        while from.elapsed() < Duration::from_secs(20) && !sim.ui(|u| u.fronts.last() == Some(&phone::FrontApp::App("com.iphonemcp.inputprobe".into()))) {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(300));
        sim.ui(|u| {
            u.front_late = Some(2.0);
            u.home();
            u.place.clone()
        })
    });
    let (b, out) = r.batch_observe(json!([{ "do": "open_app", "name": "InputProbe" }]), "text");
    assert_eq!(app.join().unwrap(), testkit::Place::Spotlight, "this is about an app that leads back into Spotlight");
    let mut all = vec![format!("{b:?} {}", out.body)];
    for look in [json!({ "force": true }), json!({ "detail": "text" })] {
        match r.screen(look) {
            Ok((_, a)) => panic!("Spotlight was given: {}", a.body),
            Err(e) => all.push(format!("{e:?}")),
        }
    }
    assert!(!testkit::PRIVATE.iter().any(|p| all.iter().any(|a| a.contains(p))), "{all:?}");
}

