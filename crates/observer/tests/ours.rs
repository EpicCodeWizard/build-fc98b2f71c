//! Whatever the user has done with the phone, the agent goes on with what shows: to press DROP before that is up to them. And what our own
//! steps bring up is hidden where it is private.

mod common;

use std::time::Duration;

use common::*;
use phone::Eyes;
use pipe::Service;
use proto::wire::Call;
use proto::{Code, RecordCmd};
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
    // the menu opens, and the answer says that the tap did not reach the app
    let _ = r.batch(json!([{ "do": "tap", "at": at }]));
    assert!(r.sim.ui(|u| u.assist_open()));
    r.good(json!([{ "do": "tap", "text": "Device" }]));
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
            assert!(a.body["ok"] == false && a.body["completed"] == 0 && a.body.to_string().contains("control_paused"), "{what}: {}", a.body);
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

/// What a late cover is made of here: the simulator puts it up, so long after our tap.
type Cover = fn(&mut Ui);

const SPOTLIGHT: Cover = |u| u.spotlight();
const SWITCHER: Cover = |u| {
    u.recent = ["Settings", "Notes", "Bank"].to_vec();
    u.go(Place::Switcher);
};

fn tapped() -> Rig {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    r.good(json!([{ "do": "tap", "text": "General" }]));
    r
}

fn nothing_private(r: &Rig, a: &pipe::Answer, what: &str) {
    let s = a.body.to_string();
    let high = |i: &proto::wire::Image<std::sync::Arc<[u8]>>| i.height as f32 * r.sim.ui(|u| u.size().0) / i.width as f32 > 252.0;
    assert!(!s.contains("Bank") && !PRIVATE.iter().any(|p| s.contains(p)) && !a.images.iter().any(high), "{what}: {s}");
}

/// Spotlight and the switcher can come long after the tap that led there: no look gives them out, and no step goes into them.
#[test]
fn a_cover_that_comes_late_after_a_step_is_hidden() {
    let cases = [("Spotlight", SPOTLIGHT, 0), ("Spotlight", SPOTLIGHT, 2500), ("Spotlight", SPOTLIGHT, 3500), ("Spotlight", SPOTLIGHT, 5000), ("the switcher", SWITCHER, 0), ("the switcher", SWITCHER, 2500), ("the switcher", SWITCHER, 3500)];
    std::thread::scope(|s| {
        for (name, cover, late) in cases {
            s.spawn(move || {
                let what = format!("{name} after {late} ms");
                let r = tapped();
                std::thread::sleep(ms(late));
                r.sim.ui(cover);
                std::thread::sleep(ms(900));
                for look in [json!({ "force": true }), json!({ "detail": "text" })] {
                    if let Ok((_, a)) = r.screen(look) {
                        nothing_private(&r, &a, &what);
                    }
                }
                r.good(json!([{ "do": "home" }]));
                assert_eq!(r.screen(json!({ "force": true })).unwrap().1.images.len(), 1, "{what}");

                let r = tapped();
                std::thread::sleep(ms(late));
                r.sim.ui(cover);
                std::thread::sleep(ms(900));
                let n = r.sim.ui(|u| u.touches);
                let (b, a) = r.batch(json!([{ "do": "tap", "at": [200, 500] }, { "do": "type", "text": "abc" }]));
                assert!(!b.ok && b.completed == 0 && r.sim.ui(|u| u.touches) == n, "{what}: {b:?}");
                nothing_private(&r, &a, &what);
            });
        }
    });
}

/// It comes while a step only waits, which looks at nothing. So the picture for the answer is the first to show it, and must not leave.
#[test]
fn a_cover_that_comes_during_a_wait_is_not_in_the_answer() {
    for (name, cover) in [("Spotlight", SPOTLIGHT), ("the switcher", SWITCHER)] {
        for observe in ["image", "text"] {
            let r = tapped();
            let sim = r.sim.clone();
            let user = std::thread::spawn(move || {
                std::thread::sleep(ms(700));
                sim.ui(cover);
            });
            let (b, a) = r.batch_observe(json!([{ "do": "wait", "ms": 2000 }]), observe);
            user.join().unwrap();
            assert!(a.images.is_empty() && b.view.is_none(), "{name}, {observe}: {b:?}");
            nothing_private(&r, &a, name);
        }
    }
}

/// iOS gave no picture when the input went out: whatever looks like Spotlight then is Spotlight.
#[test]
fn a_cover_after_an_input_without_a_picture_is_hidden() {
    let r = tapped();
    r.sim.ui(|u| u.black = true);
    std::thread::sleep(ms(500));
    let n = r.sim.inputs();
    let _ = r.batch(json!([{ "do": "key", "keys": "down" }]));
    assert!(r.sim.inputs() > n, "the test needs an input there");
    r.sim.ui(|u| {
        u.black = false;
        u.spotlight();
    });
    std::thread::sleep(ms(900));
    for look in [json!({ "force": true }), json!({ "detail": "text" })] {
        if let Ok((_, a)) = r.screen(look) {
            nothing_private(&r, &a, "no picture");
        }
    }
}

/// A tap of ours leads to what must not be on a video: the recording ends then, without waiting for the next step.
#[test]
fn a_recording_ends_when_a_step_leads_to_something_private() {
    let blocked: Cover = |u| u.open_app("Settings");
    for (what, cover) in [("Spotlight", SPOTLIGHT), ("the switcher", SWITCHER), ("a blocked app", blocked)] {
        let d = std::env::temp_dir().join(format!("iphone-mcp-ours-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let r = rig_with(testkit::Config::default(), observer::Config { blocked: observer::blocked::Blocked::at(d.join("apps.json")), front_log: true, ..quick() });
        r.good(json!([{ "do": "open_app", "name": "Notes" }]));
        r.call(Call::Record { phone: None, cmd: RecordCmd::Start { to: r"C:\never-written.mp4".into(), audio: false, seconds: None, frames: None } }).unwrap();
        r.good(json!([{ "do": "tap", "text": "Tap to write" }]));
        assert!(r.sim.recording().is_some(), "{what}: it ended before");
        r.sim.ui(cover);
        assert!(eventually(|| r.sim.recording().is_none()), "{what} is on the video");
        let a = r.call(Call::Record { phone: None, cmd: RecordCmd::Stop }).unwrap();
        assert!(a.body["note"].as_str().is_some_and(|n| n.contains("had ended before")), "{what}: {}", a.body);
    }
}

/// An app that opens from its icon is a growing card for a moment. It is no app switcher, and work goes on in it without `home`.
#[test]
fn an_app_that_opens_from_its_icon_is_no_switcher() {
    let r = rig();
    let mut took = Vec::new();
    for app in ["Weather", "Notes", "Settings", "Weather", "Notes", "Settings"] {
        r.good(json!([{ "do": "home" }]));
        let b = r.good(json!([{ "do": "tap", "text": app }]));
        took.push(b.ms as u32);
        assert_eq!(r.screen(json!({ "force": true })).unwrap_or_else(|e| panic!("{app}: {e:?}")).1.images.len(), 1, "{app}");
        r.good(json!([{ "do": "key", "keys": "down" }]));
        assert_eq!(r.sim.ui(|u| u.place.clone()), Place::App(app.into()));
    }
    println!("a tap on an icon took {took:?} ms");
    let took: Vec<u32> = ["Notes", "Settings", "Notes", "Settings", "Notes", "Settings"].iter().map(|a| r.good(json!([{ "do": "open_app", "name": a }])).ms as u32).collect();
    println!("open_app took {took:?} ms");
}

/// The app switcher itself, after a tap that nobody knew to lead there: from its first card on nothing of it is given and nothing goes
/// into it, also while it isn't certain yet that it stays.
#[test]
fn the_switcher_is_never_given_from_its_first_card_on() {
    // a few phones at a time: with all of them at once a slow PC is busy with that
    for after in [0, 50, 100, 200, 300, 400, 500, 600, 700] {
        std::thread::scope(|s| {
            for how in ["image", "text", "a tap that finds nothing", "a tap", "typing"] {
                s.spawn(move || {
                    let what = format!("{how}, {after} ms after it came");
                    let r = tapped();
                    let n = r.sim.ui(|u| {
                        SWITCHER(u);
                        u.touches
                    });
                    std::thread::sleep(ms(after));
                    let keys = r.sim.inputs();
                    let a = match how {
                        "image" => r.screen(json!({ "force": true })).map(|v| v.1),
                        "text" => r.screen(json!({ "detail": "text" })).map(|v| v.1),
                        "a tap that finds nothing" => r.call(batch(json!([{ "do": "tap", "text": "Bankk", "timeout_ms": 300 }]), "image")),
                        "a tap" => r.call(batch(json!([{ "do": "tap", "at": [200, 500] }]), "image")),
                        _ => r.call(batch(json!([{ "do": "type", "text": "abc" }]), "image")),
                    };
                    let (said, images) = match &a {
                        Ok(a) => (a.body.to_string(), a.images.len()),
                        Err(e) => (format!("{e:?}"), 0),
                    };
                    // what the step asked for stands in its own words
                    let said = said.replace("Bankk", "");
                    assert!(images == 0 && !said.contains("Bank") && !PRIVATE.iter().any(|p| said.contains(p)), "{what}: {images} pictures, {said}");
                    assert_eq!(r.sim.ui(|u| u.touches), n, "{what}: it was touched, {said}");
                    assert!(how != "typing" || r.sim.inputs() == keys, "{what}: letters went out, {said}");
                });
            }
        });
    }
}
