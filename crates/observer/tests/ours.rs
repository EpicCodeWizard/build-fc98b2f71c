//! Whatever the user has done with the phone, the agent goes on with what shows: to press DROP before that is up to them. And what our own
//! steps bring up is hidden where it is private.

mod common;

use std::time::Duration;

use common::*;
use pipe::Service;
use proto::Code;
use serde_json::json;
use testkit::{PRIVATE, Place, Ui};

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// Without the phone's log, and with it.
fn both() -> [(Rig, &'static str); 2] {
    [(rig(), "no log"), (rig_with(testkit::Config::default(), observer::Config { front_log: true, ..quick() }), "log")]
}

/// Opened by hand while an agent works, or while it was paused: a look and a tap both work, however late or soon they come.
#[test]
fn an_app_that_the_user_opens_is_worked_with() {
    for paused in [false, true] {
        for wait in [300, 3500] {
            for (r, log) in both() {
                let what = format!("{log}, paused {paused}, {wait} ms");
                r.good(json!([{ "do": "open_app", "name": "Notes" }]));
                r.screen(json!({ "force": true })).unwrap();
                std::thread::sleep(ms(3500));
                if paused {
                    r.obs.paused(true);
                }
                r.sim.ui(|u: &mut Ui| {
                    u.open_app("Settings");
                });
                std::thread::sleep(ms(wait));
                if paused {
                    let n = r.sim.inputs();
                    assert_eq!(r.call(batch(json!([{ "do": "tap", "text": "General" }]), "image")).map(|a| a.body).unwrap_err().code, Code::ControlPaused, "{what}");
                    assert_eq!(r.sim.inputs(), n, "{what}");
                    r.obs.paused(false);
                }
                let (_, a) = r.screen(json!({ "force": true })).unwrap_or_else(|e| panic!("{what}: {e:?}"));
                assert_eq!(a.images.len(), 1, "{what}");
                let (b, a) = r.batch(json!([{ "do": "tap", "text": "General" }, { "do": "assert", "text": "About" }]));
                assert!(b.ok && a.images.len() == 1, "{what}: {b:?}");
            }
        }
    }
}

/// The agent taps its way through AssistiveTouch's menu into the app switcher: nothing of it comes out, and `home` leads on.
#[test]
fn the_switcher_by_a_tap_of_ours_is_hidden() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    r.sim.ui(|u| u.recent = ["Settings", "Notes", "Bank"].to_vec());
    let v = r.screen(json!({ "force": true })).unwrap().0;
    let c = r.sim.ui(|u| ((u.size().0 - 35.0, u.assist_y + 27.0), u.size()));
    let at = json!([c.0.0 / c.1.0 * v.width as f32, c.0.1 / c.1.1 * v.height as f32]);
    let mut said = Vec::new();
    for steps in [json!([{ "do": "tap", "at": at }]), json!([{ "do": "tap", "text": "Device" }])] {
        r.good(steps);
    }
    let (b, a) = r.batch(json!([{ "do": "tap", "text": "App Switcher" }, { "do": "read" }]));
    assert_eq!(r.sim.ui(|u| u.place.clone()), Place::Switcher, "{b:?}");
    assert!(a.images.is_empty(), "{b:?}");
    said.push(a.body.to_string());
    for look in [json!({ "force": true }), json!({ "detail": "text" })] {
        said.push(format!("{:?}", r.screen(look).map(|v| v.1.body).expect_err("the switcher was given")));
    }
    assert!(!said.iter().any(|s| s.contains("Bank") || PRIVATE.iter().any(|p| s.contains(p))), "{said:?}");
    r.good(json!([{ "do": "home" }]));
    assert_eq!(r.screen(json!({ "force": true })).unwrap().1.images.len(), 1);
}

/// Pause and stop come while an input is on its way: what follows of it stays here, and so does the next step.
#[test]
fn nothing_goes_out_after_a_pause_in_the_middle_of_an_input() {
    for (what, step) in [
        ("typing", json!({ "do": "type", "text": "a long text that takes a good while to be typed, letter after letter, on any phone there is. ".repeat(6) })),
        ("a long press", json!({ "do": "long_press", "at": [200, 500], "ms": 5000 })),
        ("the wheel", json!({ "do": "scroll", "direction": "down", "amount": 9.0 })),
    ] {
        let r = rig();
        r.good(json!([{ "do": "open_app", "name": if what == "typing" { "Notes" } else { "Settings" } }]));
        if what == "typing" {
            r.good(json!([{ "do": "tap", "text": "Tap to write" }]));
        }
        let n = r.sim.inputs();
        std::thread::scope(|s| {
            let j = s.spawn(|| r.call(batch(json!([step, { "do": "tap", "at": [200, 300] }]), "image")));
            assert!(eventually(|| r.sim.inputs() > n), "{what}: it never began");
            r.obs.paused(true);
            // what was already handed over when the pause came
            std::thread::sleep(ms(150));
            let n = r.sim.inputs();
            let a = j.join().unwrap();
            std::thread::sleep(ms(1500));
            assert_eq!(r.sim.inputs(), n, "{what}: something went out after the pause: {:?}", a.as_ref().map(|a| &a.body));
            let a = a.unwrap();
            assert!(a.body["ok"] == false && a.body["completed"] == 0 && a.images.is_empty() && a.body.to_string().contains("control_paused"), "{what}: {}", a.body);
        });
    }
}

/// Everything of ours that brings up another screen, with pauses that an agent makes.
#[test]
fn what_we_do_ourselves_is_no_alarm() {
    let r = rig();
    for a in [
        json!([{ "do": "open_app", "name": "Settings" }]),
        json!([{ "do": "tap", "text": "General" }]),
        json!([{ "do": "scroll", "direction": "down", "amount": 2.0 }]),
        json!([{ "do": "scroll", "direction": "up", "amount": 3.0 }]),
        json!([{ "do": "home" }]),
        json!([{ "do": "swipe", "direction": "left" }]),
        json!([{ "do": "home" }]),
        json!([{ "do": "open_app", "name": "Notes" }]),
        json!([{ "do": "type", "text": "one two" }]),
        json!([{ "do": "home" }, { "do": "open_app", "name": "Settings" }, { "do": "scroll_to", "text": "Focus" }, { "do": "tap", "text": "Focus" }]),
    ] {
        r.good(a.clone());
        for pause in [100, 3500] {
            std::thread::sleep(ms(pause));
            r.screen(json!({ "force": true })).unwrap_or_else(|e| panic!("{a}, {pause} ms later: {e:?}"));
        }
    }
}

/// Notification Center that was asked for is given, and what is done in there goes on.
#[test]
fn notification_center_that_was_asked_for_is_given() {
    for (r, log) in both() {
        r.good(json!([{ "do": "open_app", "name": "Settings" }]));
        r.good(json!([{ "do": "system_menu", "item": "notification_center" }]));
        assert_eq!(r.sim.ui(|u| u.place.clone()), Place::NotificationCenter, "{log}");
        assert_eq!(r.screen(json!({ "force": true })).unwrap().1.images.len(), 1, "{log}");
        r.good(json!([{ "do": "key", "keys": "down" }]));
        assert!(r.screen(json!({ "force": true })).is_ok(), "{log}");
        r.good(json!([{ "do": "home" }]));
    }
}
