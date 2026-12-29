//! Spotlight shows contacts, messages and the user's own searches. What comes out without being asked for has none of them,
//! in the call that opened it and in those that follow, until something proves that it is gone.

mod common;

use common::*;
use pipe::{Answer, Service};
use proto::Code;
use serde_json::{Value, json};
use testkit::{Fault, PRIVATE, Place};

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
            let (_, out) = r.batch_observe(json!([a.clone()]), observe);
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
            let r = Rig { pc: pc(vec![sim.clone()]), sim, obs, me };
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
