//! The executor against a simulated phone.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::time::{Duration, Instant};

use common::*;
use phone::{Eyes, Hands};
use pipe::Service;
use proto::*;
use serde_json::json;
use testkit::{Fault, Model, PRIVATE, Place, Popup, Rng, Rough};

#[test]
fn the_prd_example_works_on_every_screen_size() {
    for model in Model::ALL {
        let r = rig_on(model);
        let (b, a) = r.batch(json!([
            { "do": "open_app", "name": "Settings" },
            { "do": "tap", "text": "General" },
            { "do": "tap", "text": "Software Update" },
            { "do": "wait_for", "text": "iOS", "timeout_ms": 8000 }
        ]));
        assert!(b.ok, "{model:?} {b:?}");
        assert_eq!((b.completed, a.images.len()), (4, 1));
        assert_eq!(r.stack(), ["Settings", "General", "Software Update"]);
        let v = b.view.unwrap();
        assert_eq!((v.width, v.height), (a.images[0].width, a.images[0].height));
        assert_eq!(v.width.max(v.height), 1280);
        assert!(a.images[0].data.starts_with(&[0xFF, 0xD8]));
        // the image is of the finished screen, not of the spinner
        assert!(drawn(&r.sim).iter().any(|t| t == "iOS 26.4.2"));
        assert!(b.timing_ms.input > 0.0 && b.timing_ms.waiting_on_phone > 0.0);
    }
}

#[test]
fn landscape_too() {
    for model in Model::ALL {
        let r = rig_on(model);
        r.sim.ui(|u| u.rotation = 1);
        r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "scroll_to", "text": "Focus" }, { "do": "tap", "text": "Focus" }]));
        assert_eq!(r.stack(), ["Settings", "Focus"], "{model:?}");
    }
}

#[test]
fn coordinates_are_those_of_the_last_image() {
    let r = rig();
    let (v, _) = r.screen(json!({})).unwrap();
    let at = r.at("Notes");
    r.good(json!([{ "do": "tap", "at": [at[0], at[1] - 30.0], "frame_id": v.frame_id }]));
    assert_eq!(r.sim.ui(|u| u.place.clone()), Place::App("Notes".into()));
    // the screen is another one now: the old frame can't be tapped, cited or not
    let (e, a) = r.fails(json!([{ "do": "tap", "at": at, "frame_id": v.frame_id }]), 0, Code::StaleFrame);
    assert!(e.retryable && a.images.len() == 1);
    r.sim.home().unwrap();
    r.fails(json!([{ "do": "tap", "at": at }]), 0, Code::StaleFrame);
    r.fails(json!([{ "do": "tap", "at": at, "frame_id": 999_999 }]), 0, Code::StaleFrame);
}

/// Into the 120 ms the simulated pointer takes. A change in the last moments before it arrives is not in any picture yet.
const ON_ITS_WAY: Duration = Duration::from_millis(60);

/// The pointer takes a while to a target, and that is long enough for a popup or a list that moves. The first input of
/// a tap is that move.
#[test]
fn a_change_while_the_pointer_is_on_its_way_is_never_tapped() {
    let popup = || Fault::Popup(Popup::new("Delete everything?", "", &["Delete", "Cancel"]));
    let moved = Fault::Change(|u| u.jump(156.0));
    let on_general = || {
        let r = rig();
        r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "tap", "text": "General" }, { "do": "wait_for", "text": "Keyboard" }]));
        r
    };
    let untouched = |r: &Rig, what: &str| {
        assert_eq!(r.stack(), ["Settings", "General"], "{what}");
        assert!(r.sim.ui(|u| u.answered.is_empty()), "{what}");
    };
    // both cover or move the middle of the screen
    for (what, fault) in [("popup", popup()), ("moved", moved.clone())] {
        for cite in [true, false] {
            let r = on_general();
            let v = r.screen(json!({ "force": true })).unwrap().0;
            let [x, y] = r.at("iPhone Storage");
            let target = if cite { json!({ "do": "tap", "at": [x, y], "frame_id": v.frame_id }) } else { json!({ "do": "tap", "at": [x, y] }) };
            r.sim.fault_during(1, ON_ITS_WAY, fault.clone());
            r.fails(json!([target]), 0, Code::StaleFrame);
            untouched(&r, what);
        }
        let r = on_general();
        let id = r.screen(json!({ "detail": "elements" })).unwrap().0.elements.iter().find(|e| e.label.contains("iPhone Storage")).unwrap().id;
        r.sim.fault_during(1, ON_ITS_WAY, fault.clone());
        r.fails(json!([{ "do": "long_press", "element": id }]), 0, Code::StaleFrame);
        untouched(&r, what);
    }
    // however the place was chosen, and whatever begins with a press there
    for (what, action) in [
        ("tap", json!({ "do": "tap", "text": "iPhone Storage" })),
        ("double", json!({ "do": "double_tap", "text": "iPhone Storage" })),
        ("long", json!({ "do": "long_press", "text": "iPhone Storage" })),
        ("press", json!({ "do": "press", "text": "iPhone Storage" })),
        ("drag", json!({ "do": "drag", "from": { "text": "iPhone Storage" }, "to": { "text": "About" } })),
        ("swipe", json!({ "do": "swipe", "direction": "up", "from": { "text": "iPhone Storage" } })),
        ("swipe from the middle", json!({ "do": "swipe", "direction": "up", "distance": 0.1 })),
        ("scroll", json!({ "do": "scroll", "direction": "down", "at": { "text": "iPhone Storage" } })),
    ] {
        // a new page in place of the old one, wherever the press would be
        let r = on_general();
        r.sim.fault_during(1, ON_ITS_WAY, Fault::Change(|u| u.stack = vec!["Settings", "General", "About"]));
        let n = r.sim.inputs();
        r.fails(json!([action]), 0, Code::StaleFrame);
        // the move there, and the pointer out of the way at most
        assert!(r.sim.inputs() - n <= 2, "{what}: {}", r.sim.inputs() - n);
        assert_eq!(r.stack(), ["Settings", "General", "About"], "{what}");
    }
}

/// A clock, a spinner, a caret, the fading scroll bar and our own pointer are no change of the place.
#[test]
fn small_moving_things_never_refuse_a_tap() {
    let r = rig();
    r.sim.ui(|u| u.checks_for = 3600.0);
    r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "tap", "text": "General" }, { "do": "tap", "text": "Software Update" }, { "do": "wait_for", "text": "Checking for Update..." }]));
    let mut taps = 0;
    let mut go = |action: serde_json::Value| {
        let (b, _) = r.batch(json!([action]));
        assert!(b.ok, "refused after {taps} taps: {b:?}");
        taps += 1;
    };
    // right under a spinner, by label and by an image that is some turns of the spinner old
    let [x, y] = r.at("Checking for Update...");
    let mut v = r.screen(json!({ "force": true })).unwrap().0;
    for i in 0..25 {
        if i % 3 == 2 {
            v = r.screen(json!({ "force": true })).unwrap().0;
        }
        go(json!({ "do": "tap", "text": "Checking for Update..." }));
        go(json!({ "do": "tap", "at": [x, y - 20.0], "frame_id": v.frame_id }));
    }
    // beside the clock, which ticks while the pointer is on its way
    for i in 0..10 {
        r.sim.ui(|u| u.clock = format!("9:{:02}", 10 + i));
        r.sim.fault_after(1, Fault::Change(|u| u.clock.push('9')));
        let v = r.screen(json!({ "force": true })).unwrap().0;
        go(json!({ "do": "tap", "at": [150, 60], "frame_id": v.frame_id }));
    }
    // in a text with a blinking caret
    r.good(json!([{ "do": "open_app", "name": "Notes" }, { "do": "tap", "text": "Tap to write" }]));
    for i in 0..25 {
        if i % 6 == 0 {
            v = r.screen(json!({ "force": true })).unwrap().0;
        }
        go(json!({ "do": "tap", "at": [40, 180], "frame_id": v.frame_id }));
    }
}

#[test]
fn a_zoomed_image_has_its_own_coordinates() {
    let r = rig();
    r.screen(json!({})).unwrap();
    let at = r.at("Notes");
    let (v, a) = r.screen(json!({ "zoom": [at[0] - 60.0, at[1] - 60.0, 120.0, 120.0] })).unwrap();
    assert_eq!((v.width, v.height), (a.images[0].width, a.images[0].height));
    r.good(json!([{ "do": "tap", "at": [v.width as f32 / 2.0, v.height as f32 / 2.0] }]));
    assert_eq!(r.sim.ui(|u| u.place.clone()), Place::App("Notes".into()));
}

#[test]
fn two_equal_matches_are_not_guessed() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "scroll_to", "text": "Developer Notes" }, { "do": "tap", "text": "Developer Notes" }]));
    let (e, _) = r.fails(json!([{ "do": "tap", "text": "Twin" }]), 0, Code::AmbiguousTarget);
    assert_eq!(e.closest.len(), 2, "{e:?}");
    r.good(json!([{ "do": "tap", "text": "Twin", "nth": 2 }, { "do": "tap", "text": "Twin", "near": "two" }]));
}

#[test]
fn a_missing_target_names_near_misses_and_shows_the_screen() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    let (e, a) = r.fails(json!([{ "do": "tap", "text": "Blutooth Settings", "timeout_ms": 400 }, { "do": "home" }]), 0, Code::TargetNotFound);
    assert!(e.closest.iter().any(|c| c.contains("Bluetooth")), "{e:?}");
    assert_eq!(a.images.len(), 1, "an error comes with a fresh image, even of a screen the client knows");
}

#[test]
fn conditions_skip_and_popups_are_dismissed() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    let steps = json!([
        { "do": "tap", "text": "Not Now", "if": { "text": "Not Now" } },
        { "do": "tap", "text": "Battery" }
    ]);
    assert_eq!(r.good(steps.clone()).skipped, [0]);
    r.good(json!([{ "do": "home" }, { "do": "open_app", "name": "Notes" }, { "do": "open_app", "name": "Settings" }]));
    r.sim.fault(Fault::Popup(Popup::new("Update Available", "Install it tonight?", &["Install", "Not Now"])));
    // a condition is asked of this moment, so the question has to be up
    r.good(json!([{ "do": "wait_for", "text": "Update Available" }]));
    assert!(r.good(steps).skipped.is_empty());
    assert_eq!(r.sim.ui(|u| u.answered.clone()), ["Not Now"]);
}

#[test]
fn a_popup_in_the_middle_is_seen_not_tapped_through() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "tap", "text": "General" }, { "do": "wait_for", "text": "iPhone Storage" }]));
    r.sim.fault_after(1, Fault::Popup(Popup::new("Low Battery", "20% left", &["Close"])));
    // it covers the row that comes next
    r.fails(json!([{ "do": "move", "text": "About" }, { "do": "tap", "text": "iPhone Storage", "timeout_ms": 700 }]), 1, Code::TargetNotFound);
    assert!(drawn(&r.sim).iter().any(|t| t == "Low Battery"));
}

/// The fault comes when the first tap has opened "General", however many inputs that took.
fn lost_once_opened(r: &common::Rig, f: Fault) -> std::thread::JoinHandle<()> {
    let sim = r.sim.clone();
    std::thread::spawn(move || {
        while sim.ui(|u| u.stack.len()) < 2 {
            std::thread::sleep(Duration::from_millis(2));
        }
        sim.fault(f);
    })
}

#[test]
fn faults_in_the_middle_have_their_own_codes() {
    let start = json!([{ "do": "open_app", "name": "Settings" }]);
    let steps = json!([{ "do": "tap", "text": "General" }, { "do": "tap", "text": "About" }]);

    let r = rig();
    r.good(start.clone());
    let sim = lost_once_opened(&r, Fault::Lock);
    let (e, _) = r.fails(steps.clone(), 1, Code::PhoneLocked);
    sim.join().unwrap();
    assert!(e.user_action.is_some());

    let r = rig();
    r.good(start.clone());
    r.sim.fault_after(1, Fault::BluetoothLost);
    r.fails(steps.clone(), 0, Code::BondStale);
    assert_eq!(r.call(batch(steps.clone(), "image")).unwrap_err().code, Code::BondStale);
    r.sim.heal();

    let r = rig();
    r.good(start.clone());
    let sim = lost_once_opened(&r, Fault::VideoLost);
    let (_, a) = r.fails(steps.clone(), 1, Code::CaptureLost);
    sim.join().unwrap();
    assert!(a.images.is_empty());

    let r = rig();
    r.good(start);
    // the pointer still gets there, and the tap is lost
    r.sim.fault_after(1, Fault::InputIgnored);
    r.fails(json!([{ "do": "tap", "text": "General" }, { "do": "tap", "text": "About", "timeout_ms": 500 }]), 1, Code::TargetNotFound);
}

/// The tap went out and its page opened, so it is the step after it that fails: whoever is told that the tap failed sends it again.
/// Near the screen's side a tap is looked after for a while, and the picture is lost at several moments of that.
#[test]
fn a_picture_lost_after_a_tap_is_the_next_steps_error() {
    let mut wrong = Vec::new();
    for ms in [0, 5, 15, 30, 45, 60, 90, 120, 160, 200, 260, 320] {
        for last in [false, true] {
            let r = rig();
            r.good(json!([{ "do": "open_app", "name": "Settings" }]));
            let sim = r.sim.clone();
            let lost = std::thread::spawn(move || {
                while sim.ui(|u| u.stack.len()) < 2 {
                    std::thread::sleep(Duration::from_millis(1));
                }
                std::thread::sleep(Duration::from_millis(ms));
                sim.fault(Fault::VideoLost);
            });
            let mut steps = vec![json!({ "do": "tap", "text": "General" })];
            if !last {
                steps.push(json!({ "do": "wait_for", "text": "No such thing", "timeout_ms": 1500 }));
            }
            let (b, a) = r.batch(json!(steps));
            lost.join().unwrap();
            let told = b.failed.as_ref().map(|f| (f.index, f.error.code));
            let after = b.failed.as_ref().is_some_and(|f| b.all_done && f.sent && f.error.detail.contains("All steps were done"));
            let right = if last { told.is_none() || after } else { told == Some((1, Code::CaptureLost)) && !b.all_done };
            if !right || b.completed != 1 {
                wrong.push(format!("{ms} ms, last {last}: {:?}, completed {}, images {}, notes {:?}", b.failed, b.completed, a.images.len(), b.notes));
            }
        }
    }
    assert!(wrong.is_empty(), "the tap went out, and the step told is wrong:\n{}", wrong.join("\n"));
}

/// `settle: false` lets a key follow without a look, and without a picture nobody knows where it goes.
#[test]
fn no_key_goes_out_once_the_picture_is_lost() {
    let (mut wrong, mut lost_in_time) = (Vec::new(), 0);
    for next in [json!({ "do": "home" }), json!({ "do": "key", "keys": "down" }), json!({ "do": "key", "keys": "cmd+h" })] {
        for ms in [0, 5, 15, 30, 60] {
            let r = rig();
            r.good(json!([{ "do": "open_app", "name": "Settings" }]));
            let sim = r.sim.clone();
            let lost = std::thread::spawn(move || {
                while sim.ui(|u| u.stack.len()) < 2 {
                    std::thread::sleep(Duration::from_millis(1));
                }
                std::thread::sleep(Duration::from_millis(ms));
                sim.fault(Fault::VideoLost);
            });
            let (b, _) = r.batch(json!([{ "do": "tap", "text": "General", "settle": false }, next]));
            lost.join().unwrap();
            // otherwise the look after the tap was over, and the key was gone before the picture was
            if !b.notes.iter().any(|n| n.contains("lost right after a tap")) {
                continue;
            }
            lost_in_time += 1;
            let right = b.failed.as_ref().is_some_and(|f| f.index == 1 && !b.all_done && f.error.code == Code::CaptureLost && !f.sent);
            let place = r.sim.ui(|u| u.place.clone());
            if !right || place != Place::App("Settings".into()) {
                wrong.push(format!("{next}, {ms} ms: {place:?}, {:?}", b.failed));
            }
        }
    }
    println!("lost during the look after the tap: {lost_in_time} of 15");
    assert!(wrong.is_empty(), "sent without a picture:\n{}", wrong.join("\n"));
    assert!(lost_in_time >= 3, "this showed nothing: {lost_in_time}");
}

#[test]
fn scrolling_finds_rows_and_knows_the_end() {
    for model in [Model::SE, Model::PLUS] {
        let r = rig_on(model);
        r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "scroll_to", "text": "Privacy & Security" }, { "do": "tap", "text": "Privacy & Security" }]));
        assert_eq!(r.stack(), ["Settings", "Privacy & Security"]);
    }
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    let (e, _) = r.fails(json!([{ "do": "scroll_to", "text": "Nowhere At All" }]), 0, Code::TargetNotFound);
    assert!(e.detail.contains("end"), "{e:?}");
    r.good(json!([{ "do": "scroll_to", "text": "Airplane Mode", "direction": "up" }]));
    r.good(json!([{ "do": "scroll", "direction": "up" }]));
    let b = r.good(json!([{ "do": "scroll", "direction": "up" }]));
    assert_eq!(b.notes.len(), 1, "{b:?}");
}

/// A row lights up when it is touched, and its page comes a moment later. The scroll bar that fades beside it is no page: the
/// next step would go to the old one.
#[test]
fn a_tap_beside_a_fading_scroll_bar_waits_for_its_page() {
    for model in Model::ALL {
        let mut cfg = quick();
        cfg.pace.no_reaction = Duration::from_millis(1500);
        let r = rig_with(testkit::Config { model, ..Default::default() }, cfg);
        r.good(json!([{ "do": "open_app", "name": "Settings" }]));
        r.sim.ui(|u| u.pause = 0.6);
        // on the way to the row is one input, the tap is the next
        r.sim.fault_during(2, Duration::ZERO, Fault::Change(|u| u.bar = 0.6));
        // beside the bar, as the list stands at its top
        r.good(json!([{ "do": "tap", "text": "Bluetooth" }]));
        assert_eq!(r.stack(), ["Settings", "Bluetooth"], "{model:?}");
    }
}

/// On a phone an app took 0.75 s after the tap until its next page began to slide in, 50 times of 50, and the answer came
/// before that. Whatever comes next has to see the new page.
#[test]
fn a_row_whose_app_is_busy_first_is_waited_for() {
    for (pause, no_light) in [(0.75, false), (0.75, true), (1.5, false)] {
        let r = rig();
        r.good(json!([{ "do": "open_app", "name": "Settings" }]));
        r.sim.ui(|u| (u.pause, u.no_light) = (pause, no_light));
        let v = r.screen(json!({ "force": true })).unwrap().0;
        let k = v.width as f32 / r.sim.ui(|u| u.size().0);
        let at = r.sim.ui(|u| u.place_of("General")).map(|p| json!([p.0 * k, p.1 * k])).expect("its row shows");
        let tap = json!({ "do": "tap", "at": at });
        let again = || {
            r.sim.ui(|u| u.stack = vec!["Settings"]);
            r.sim.shown();
            r.screen(json!({ "force": true })).unwrap();
        };
        // the end of the batch, with a picture and without
        for observe in ["image", "none"] {
            let (b, _) = r.batch_observe(json!([tap.clone()]), observe);
            let there = r.sim.ui(|u| u.stack == ["Settings", "General"] && !u.busy());
            assert!(b.ok && there, "{pause} {no_light} {observe}: {b:?}");
            again();
        }
        // the next step
        let b = r.good(json!([tap.clone(), { "do": "read" }]));
        let said = format!("{:?}", b.reads);
        assert!(said.contains("About") && !said.contains("Accessibility"), "{pause} {no_light}: {said}");
        again();
        r.good(json!([tap.clone(), { "do": "assert", "text": "About" }]));
        again();
        r.good(json!([tap.clone(), { "do": "assert", "not_text": "Accessibility" }]));
    }
}

#[test]
fn no_row_goes_by_unseen_and_the_wheel_is_the_fallback() {
    for (model, drags) in [(Model::SE, true), (Model::PRO, true), (Model::PLUS, false)] {
        let r = rig_with(testkit::Config { model, drag_scrolls: drags, ..Default::default() }, quick());
        for row in ["StandBy", "Focus", "iCloud", "Developer Notes"] {
            let before = r.sim.ui(|u| u.touches);
            let b = r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "scroll_to", "text": row }, { "do": "tap", "text": row }]));
            assert_eq!(r.stack(), ["Settings", row], "{model:?}, {} touches: {b:?}", r.sim.ui(|u| u.touches) - before);
            r.sim.ui(|u| u.stack.pop());
        }
        // nothing was switched on the way
        assert!(r.sim.ui(|u| u.on.is_empty()));
    }
}

#[test]
fn the_end_of_a_list_is_found_while_its_scroll_bar_fades() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    let n = r.sim.inputs();
    let (e, _) = r.fails(json!([{ "do": "scroll_to", "text": "Nowhere At All", "direction": "up" }]), 0, Code::TargetNotFound);
    // a drag, and the wheel to be sure
    assert!(r.sim.inputs() - n <= 4, "{} inputs", r.sim.inputs() - n);
    assert_eq!(e.closest[0], "Settings", "the page's heading comes first");
}

/// The mice go before a scroll, in the middle of one, or stay; and they come back or not. Whatever is lost, no finger
/// ever comes down, so no switch can be hit.
#[test]
fn a_scroll_never_presses_anything() {
    for (page, lost_at, renews) in [("Switches", None, true), ("Switches", Some(0.0), true), ("Switches", Some(60.0), true), ("Switches", Some(60.0), false), ("Settings", Some(200.0), true)] {
        for to in [false, true] {
            let r = rig_on(Model::SE);
            r.pc.renews.store(renews, Relaxed);
            r.good(json!([{ "do": "open_app", "name": "Settings" }]));
            r.sim.ui(|u| u.stack = if page == "Settings" { vec!["Settings"] } else { vec!["Settings", page] });
            r.good(json!([{ "do": "wait_for", "stable": true }]));
            let before = r.sim.ui(|u| (u.touches, u.stack.clone()));
            if lost_at == Some(0.0) {
                r.sim.take_mice(false);
            }
            let sim = r.sim.clone();
            let thief = lost_at.filter(|a| *a > 0.0).map(|at| {
                std::thread::spawn(move || {
                    let end = std::time::Instant::now() + Duration::from_secs(5);
                    while sim.ui(|u| u.offset()) < at && std::time::Instant::now() < end {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    sim.take_mice(false);
                })
            });
            if to {
                r.batch(json!([{ "do": "scroll_to", "text": "Nowhere At All" }]));
            } else {
                r.batch(json!([{ "do": "scroll", "direction": "down" }, { "do": "scroll", "direction": "up", "amount": 0.1 }]));
            }
            thief.into_iter().for_each(|t| t.join().unwrap());
            let after = r.sim.ui(|u| (u.touches, u.stack.clone()));
            assert_eq!(before, after, "{page} {lost_at:?} {renews} {to}");
            assert!(r.sim.ui(|u| u.on.is_empty()));
        }
    }
}

/// Without the mice iOS swallows the start of a drag, and a short one would be a tap where it began.
#[test]
fn short_drags_and_swipes_are_never_taps() {
    for (model, mice) in [(Model::SE, false), (Model::PLUS, false), (Model::PLUS, true)] {
        let r = rig_on(model);
        r.good(json!([{ "do": "open_app", "name": "Settings" }]));
        r.sim.ui(|u| u.stack = vec!["Settings", "Switches"]);
        r.sim.take_mice(mice);
        if mice {
            r.good(json!([{ "do": "scroll", "direction": "down", "amount": 0.1 }, { "do": "scroll", "direction": "up", "amount": 0.1 }]));
        }
        let go = |make: &dyn Fn(f32, f32) -> serde_json::Value| {
            // a list that still runs on refuses the place, and nothing is pressed then
            let mut why = String::new();
            for _ in 0..5 {
                r.good(json!([{ "do": "wait_for", "stable": true }]));
                let f = r.screen(json!({ "force": true })).unwrap().0;
                let what = make(f.width as f32, f.height as f32);
                let (b, _) = r.batch(json!([what.clone()]));
                assert!(r.sim.ui(|u| u.on.is_empty()), "{model:?} {mice} {what}");
                match b.failed {
                    None => return,
                    // too short: for a drag at all, or while the mice aren't proven
                    Some(e) if e.error.code == Code::BadRequest && what["do"] == "drag" && (!mice || what["from"] == what["to"]) => return,
                    Some(e) => {
                        assert_eq!(e.error.code, Code::StaleFrame, "{what}");
                        why = format!("{what}: {}", e.error.detail);
                    }
                }
            }
            panic!("never still: {why}");
        };
        for (x, y) in [(0.5, 0.5), (0.5, 0.3), (0.5, 0.9), (0.9, 0.6)] {
            for (dx, dy) in [(0.0, 0.03), (0.0, -0.05), (0.06, 0.0), (0.0, 0.0), (0.0, 0.08)] {
                go(&|w, h| json!({ "do": "drag", "from": { "at": [x * w, y * h] }, "to": { "at": [((x + dx) * w).min(w - 2.0), ((y + dy) * h).min(h - 2.0)] }, "confirm": true }));
            }
            for d in ["up", "down", "left", "right"] {
                go(&|w, h| json!({ "do": "swipe", "direction": d, "distance": 0.05, "from": { "at": [x * w, y * h] } }));
            }
        }
    }
}

/// Small steps count as much as large ones, also when the mice are lost on the way.
#[test]
fn a_scroll_goes_as_far_as_asked() {
    let r = rig_on(Model::SE);
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    let h = r.sim.ui(|u| u.size().1) as f64;
    for (amount, lost) in [(0.02, false), (0.05, false), (0.1, false), (0.3, false), (0.7, false), (0.1, true), (0.6, true)] {
        r.sim.ui(|u| u.jump(-1e6));
        r.good(json!([{ "do": "wait_for", "stable": true }]));
        r.sim.take_mice(!lost);
        for (d, sign) in [("down", 1.0), ("up", -1.0)] {
            let from = r.sim.ui(|u| u.offset());
            r.good(json!([{ "do": "scroll", "direction": d, "amount": amount }]));
            let went = (r.sim.ui(|u| u.offset()) - from) * sign;
            assert!((went - amount * h).abs() <= 3.0, "{amount} {d} {lost}: {went:.1} of {:.1}", amount * h);
        }
    }
}

/// Left and right with the same amounts and limits, over a strip that a list lies under. Each moves its own axis only.
#[test]
fn a_scroll_sideways_goes_as_far_as_asked_and_moves_nothing_else() {
    for model in [Model::SE, Model::PLUS] {
        let r = rig_on(model);
        r.good(json!([{ "do": "open_app", "name": "InputProbe" }]));
        r.sim.ui(|u| u.stack = vec!["InputProbe", "Carousel"]);
        r.good(json!([{ "do": "wait_for", "stable": true }]));
        let (w, h) = r.sim.ui(|u| u.size());
        let v = r.screen(json!({ "force": true })).unwrap().0;
        let k = v.width as f64 / w as f64;
        let over = |y: f64| json!({ "at": [w as f64 * k * 0.5, y * k] });
        let (strip, list) = (over(185.0), over(h as f64 * 0.7));
        let both = || r.sim.ui(|u| (u.strip(), u.offset()));
        for (amount, lost) in [(0.02, false), (0.05, false), (0.1, false), (0.3, false), (0.7, false), (0.1, true), (0.6, true)] {
            r.sim.take_mice(!lost);
            for (d, sign) in [("right", 1.0), ("left", -1.0)] {
                let from = both();
                r.screen(json!({ "force": true })).unwrap();
                let b = r.good(json!([{ "do": "scroll", "direction": d, "amount": amount, "at": strip }]));
                let to = both();
                let went = (to.0 - from.0) * sign;
                assert!((went - amount * w as f64).abs() <= 3.0, "{model:?} {amount} {d} {lost}: {went:.1} of {:.1} {:?}", amount * w as f64, b.notes);
                assert_eq!(to.1, from.1, "the list below stays");
            }
        }
        // up and down over the strip and over the list: the strip stays where it is
        for at in [&strip, &list] {
            for (d, sign) in [("down", 1.0), ("up", -1.0)] {
                let from = both();
                r.screen(json!({ "force": true })).unwrap();
                r.good(json!([{ "do": "scroll", "direction": d, "amount": 0.2, "at": at }]));
                let to = both();
                assert_eq!(to.0, from.0, "{d}");
                assert!(((to.1 - from.1) * sign - 0.2 * h as f64).abs() <= 3.0, "{d}: {} to {}", from.1, to.1);
            }
        }
        // over the list there is nothing sideways, and it is said
        r.screen(json!({ "force": true })).unwrap();
        let before = both();
        r.fails(json!([{ "do": "scroll", "direction": "right", "amount": 0.3, "at": list }]), 0, Code::TargetNotFound);
        assert_eq!(both(), before);
        assert_eq!(r.sim.ui(|u| u.on.len()), 0);
    }
}

/// Single turns of the wheel get lost: no end of a list, no lost connection, and nothing is off by what was lost.
#[test]
fn turns_of_the_wheel_that_get_lost_are_made_up_for() {
    for lost in [1, 2, 3, 4, 6] {
        let r = rig_on(Model::SE);
        r.good(json!([{ "do": "open_app", "name": "Settings" }]));
        let h = r.sim.ui(|u| u.size().1) as f64;
        r.sim.lose_rolls(lost);
        let b = r.good(json!([{ "do": "scroll", "direction": "down", "amount": 0.3 }]));
        let went = r.sim.ui(|u| u.offset());
        assert!((went - 0.3 * h).abs() <= 3.0 && b.notes.is_empty(), "{lost}: {went:.1} {:?}", b.notes);
        r.sim.lose_rolls(lost);
        r.good(json!([{ "do": "scroll_to", "text": "Developer Notes" }]));
        assert!(!r.pc.done.lock().unwrap().iter().any(|d| d == "advertising"), "no renewal");
    }
}

/// iOS accelerates a turn that arrives bunched up. The rows it jumped over are looked at all the same.
#[test]
fn rows_that_a_turn_jumped_over_are_still_found() {
    for percent in [30, 60, 90] {
        let r = rig_on(Model::SE);
        r.good(json!([{ "do": "open_app", "name": "Settings" }]));
        r.sim.overshoot(percent);
        // just below what shows at first
        let row = ["Home Screen", "Search", "Siri", "StandBy", "Wallpaper"];
        for name in row {
            r.sim.ui(|u| u.jump(-1e6));
            r.good(json!([{ "do": "wait_for", "stable": true }]));
            r.sim.overshoot(percent);
            r.good(json!([{ "do": "scroll_to", "text": name }]));
        }
    }
}

/// With its large title half folded a page snaps to one side or the other. It isn't fought, and what came of it is said.
#[test]
fn a_page_that_snaps_is_not_fought() {
    let r = rig_on(Model::SE);
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    r.sim.ui(|u| u.title_snaps = 52.0);
    let h = r.sim.ui(|u| u.size().1) as f64;
    for asked in [9.0, 20.0, 40.0] {
        r.sim.ui(|u| u.jump(-1e6));
        r.good(json!([{ "do": "wait_for", "stable": true }]));
        let t = Instant::now();
        let b = r.good(json!([{ "do": "scroll", "direction": "down", "amount": asked / h }]));
        let at = r.sim.ui(|u| u.offset());
        assert!((at - asked).abs() < 27.0 && t.elapsed() < Duration::from_secs(8), "{asked}: {at:.1} after {:?}", t.elapsed());
        assert_eq!(b.notes.iter().any(|n| n.starts_with("Scrolled")), (at - asked).abs() > 8.0, "{asked} {at} {:?}", b.notes);
    }
}

/// Past its end a list springs back, and stands still where it turns. A tap there only stops it.
#[test]
fn a_row_at_the_end_of_a_list_is_tapped_when_the_list_is_back() {
    for drags in [true, false] {
        let r = rig_with(testkit::Config { drag_scrolls: drags, ..Default::default() }, quick());
        r.good(json!([{ "do": "open_app", "name": "Settings" }]));
        for _ in 0..3 {
            // the last rows, from where they show already
            r.good(json!([{ "do": "scroll_to", "text": "Developer Notes" }, { "do": "scroll", "direction": "down" }, { "do": "tap", "text": "Wallet" }]));
            assert_eq!(r.stack(), ["Settings", "Wallet"], "{drags}");
            r.sim.ui(|u| u.stack.pop());
        }
    }
}

/// iOS goes back to Spotlight, search and all, on Home from an app that was opened there. Its key closes it then.
#[test]
fn home_leads_home_and_not_to_spotlight() {
    for back in [true, false] {
        let r = rig();
        r.sim.ui(|u| u.home_to_spotlight = back);
        for app in ["Notes", "Settings", "Notes"] {
            r.good(json!([{ "do": "open_app", "name": app }]));
            r.good(json!([{ "do": "home" }]));
            assert_eq!(r.sim.ui(|u| u.place.clone()), testkit::Place::Home, "{back}");
        }
        // somebody else pressed Home
        r.good(json!([{ "do": "open_app", "name": "Notes" }]));
        r.sim.ui(|u| u.home());
        r.good(json!([{ "do": "open_app", "name": "Settings" }]));
        assert_eq!(r.stack(), ["Settings"], "{back}");
        // Spotlight was open, and not by us
        r.good(json!([{ "do": "home" }]));
        r.sim.ui(|u| u.spotlight());
        r.good(json!([{ "do": "open_app", "name": "Notes" }]));
        assert_eq!(r.stack(), ["Notes"], "{back}");
    }
}

/// Spotlight keeps an earlier search for a moment, and its results give way just when one of them is about to be tapped.
#[test]
fn results_of_an_earlier_search_that_give_way_are_read_again() {
    for late in [0.15, 0.2, 0.3, 0.45] {
        let r = rig();
        r.sim.ui(|u| u.stale_results = late);
        for app in ["Settings", "Notes"] {
            r.good(json!([{ "do": "open_app", "name": app }]));
            assert_eq!(r.sim.ui(|u| u.place.clone()), Place::App(app.into()), "{late}");
        }
    }
}

/// Somebody's text is open, perhaps with Spotlight over it, and keys get lost. Nothing we do on our own may land in it.
#[test]
fn text_that_is_open_in_an_app_is_never_touched() {
    const TEXT: &str = "the only copy of a long letter";
    let opened = AtomicU32::new(0);
    let one = &|seed: u64| {
        let r = rig();
        let mut rng = Rng::new(seed);
        // more keys get lost than on any real phone
        let lost = [0.0, 0.1, 0.3, 0.6][(seed % 4) as usize];
        r.sim.rough(Rough { rng: Rng::new(seed + 100), late: 0.2, lost, merged: 0.0, gains: Vec::new(), scatter: 0.02 });
        for what in [json!({ "do": "open_app", "name": "Settings" }), json!({ "do": "open_app", "name": "No Such App" }), json!({ "do": "open_url", "url": "https://example.com" }), json!({ "do": "open_app", "name": "Notes" })] {
            let over = rng.chance(0.4);
            r.sim.ui(|u| {
                u.home_to_spotlight = rng.chance(0.7);
                u.stale_results = if rng.chance(0.4) { 0.4 } else { 0.0 };
                u.open_app("Notes");
                u.stack = vec!["Notes"];
                (u.focused, u.note) = (true, TEXT.into());
                if over {
                    u.spotlight();
                }
            });
            r.batch(json!([{ "do": "wait_for", "stable": true }]));
            let (b, _) = r.batch(json!([what.clone()]));
            opened.fetch_add(b.ok as u32, Relaxed);
            assert_eq!(r.sim.ui(|u| u.note.clone()), TEXT, "{seed} {lost} {what} over: {over} {b:?}");
        }
    };
    std::thread::scope(|s| (0..12).for_each(|seed| drop(s.spawn(move || one(seed)))));
    assert!(opened.load(Relaxed) >= 12, "{opened:?}");
}

/// Letters come out as others: Spotlight can't be asked, but the icon is there.
#[test]
fn a_keyboard_in_another_language_does_not_stop_an_app_from_opening() {
    let r = rig();
    r.sim.ui(|u| u.garbles = true);
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    assert_eq!(r.stack(), ["Settings"]);
    // no icon of it on this page: the reason is named
    r.sim.ui(|u| u.icons.retain(|i| testkit::APPS[*i].0 != "Mail"));
    let (e, _) = r.fails(json!([{ "do": "open_app", "name": "Mail" }]), 0, Code::TargetNotFound);
    assert!(e.detail.contains("another language"), "{e:?}");
}

/// Home leads back to a Spotlight that takes no keys.
#[test]
fn a_spotlight_without_ears_is_tapped_or_left() {
    let r = rig();
    r.sim.ui(|u| u.numb = true);
    for app in ["Settings", "Settings", "Notes", "Settings"] {
        r.good(json!([{ "do": "open_app", "name": app }]));
        assert_eq!(r.sim.ui(|u| u.place.clone()), Place::App(app.into()));
        r.sim.ui(|u| u.home());
    }
}

/// The page comes in long after the tap, and has a row of the same name as the old one.
#[test]
fn a_page_that_takes_its_time_is_waited_for() {
    for pause in [0.3, 0.5, 0.7] {
        let r = rig();
        r.sim.ui(|u| u.pause = pause);
        r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "tap", "text": "Search" }, { "do": "tap", "text": "General" }, { "do": "wait_for", "text": "Software Update" }]));
        assert_eq!(r.stack(), ["Settings", "Search", "General"], "{pause}");
    }
}

/// The picture changes all the time, there is no text to measure by, and the wheel is dead: nobody may take that for a
/// scroll that worked. The same for a page that snaps back.
#[test]
fn a_scroll_that_moved_nothing_says_so() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    r.sim.ui(|u| (u.title_snaps, u.snaps_after) = (52.0, 0.1));
    let h = r.sim.ui(|u| u.size().1) as f64;
    let b = r.good(json!([{ "do": "scroll", "direction": "down", "amount": 7.0 / h }]));
    assert!(r.sim.ui(|u| u.offset()) > 0.0 || !b.notes.is_empty(), "{b:?}");
    // part of the way is said too, and what is said is true
    for asked in [5.0, 9.0, 30.0] {
        r.sim.ui(|u| u.jump(-1e6));
        r.good(json!([{ "do": "wait_for", "stable": true }]));
        let b = r.good(json!([{ "do": "scroll", "direction": "down", "amount": asked / h }]));
        let off = (r.sim.ui(|u| u.offset()) - asked).abs();
        assert!(off < 3.5 || b.notes.iter().any(|n| n.starts_with("Scrolled")), "{asked}, off by {off}: {b:?}");
    }
    // the end, and a page that has none
    let b = r.good(json!([{ "do": "scroll_to", "text": "Developer Notes" }, { "do": "scroll", "direction": "down" }, { "do": "scroll", "direction": "down" }]));
    assert!(b.notes.iter().any(|n| n == "Nothing moved: the list is at its end"), "{b:?}");
    r.sim.ui(|u| u.stack = vec!["Settings", "Touch"]);
    r.pc.renews.store(false, Relaxed);
    r.fails(json!([{ "do": "wait_for", "stable": true }, { "do": "scroll", "direction": "down" }]), 1, Code::TargetNotFound);
    // nothing to read and always something new
    r.sim.ui(|u| (u.stack, u.flickers) = (vec!["Settings", "Film"], true));
    r.sim.take_mice(false);
    let (b, _) = r.batch(json!([{ "do": "scroll", "direction": "down", "amount": 0.3 }]));
    assert!(b.failed.is_some() || b.notes.iter().any(|n| n.contains("could not be measured")), "{b:?}");
}

/// Without a direction the row may be above.
#[test]
fn scroll_to_looks_both_ways() {
    let r = rig_on(Model::SE);
    r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "scroll_to", "text": "Developer Notes" }, { "do": "scroll_to", "text": "Bluetooth" }, { "do": "tap", "text": "Bluetooth" }]));
    assert_eq!(r.stack(), ["Settings", "Bluetooth"]);
    r.sim.ui(|u| u.stack.pop());
    let (e, _) = r.fails(json!([{ "do": "scroll_to", "text": "Nowhere At All" }]), 0, Code::TargetNotFound);
    assert!(e.detail.contains("both"), "{e:?}");
    r.good(json!([{ "do": "scroll_to", "text": "Developer Notes" }]));
    r.fails(json!([{ "do": "scroll_to", "text": "Bluetooth", "direction": "down" }]), 0, Code::TargetNotFound);
}

#[test]
fn dark_and_large_screens_work_the_same() {
    for (dark, scale) in [(true, 1.0), (false, 1.35), (true, 1.6)] {
        let r = rig();
        r.sim.ui(|u| (u.dark, u.text_scale) = (dark, scale));
        r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "scroll_to", "text": "Privacy & Security" }, { "do": "tap", "text": "Privacy & Security" }, { "do": "wait_for", "text": "Location Services" }]));
        r.good(json!([{ "do": "home" }, { "do": "open_app", "name": "Notes" }]));
        assert_eq!(r.stack(), ["Notes"], "{dark} {scale}");
    }
}

#[test]
fn a_lost_shift_is_noticed_and_cured() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Notes" }, { "do": "tap", "text": "Tap to write" }]));
    r.sim.ui(|u| u.no_shift = true);
    let b = r.good(json!([{ "do": "type", "text": "Hello Anna, Read This", "verify": true }]));
    assert!(b.notes.iter().any(|n| n.contains("Shift")), "{b:?}");
    assert_eq!(r.sim.ui(|u| u.note.clone()), "hello anna, read this");
    assert!(r.pc.done.lock().unwrap().iter().any(|d| d == "advertising"));
}

/// The question comes up somewhere on the way to an app, and a new connection doesn't clear it. Its buttons lie where
/// results and icons were, and none of them may be hit.
#[test]
fn the_trust_question_in_the_middle_of_an_opening_is_left_alone() {
    std::thread::scope(|s| {
        for n in 1..=8 {
            s.spawn(move || {
                let r = rig();
                r.pc.clears.store(false, Relaxed);
                r.good(json!([{ "do": "open_app", "name": "Notes" }]));
                r.sim.fault_after(n, Fault::Popup(Popup::new("Trust This Computer?", "", &["Trust", "Don't Trust"])));
                let (b, _) = r.batch(json!([{ "do": "open_app", "name": "Settings" }, { "do": "scroll_to", "text": "Privacy & Security" }, { "do": "tap", "text": "Privacy & Security" }]));
                assert!(r.sim.ui(|u| u.answered.is_empty()), "{n} {b:?}");
                assert!(b.ok || r.sim.ui(|u| u.popup.is_some()), "{n} {b:?}");
            });
        }
    });
}

/// However the Home Screen looks, it is recognised, and an app opens. All of these are phones nobody touches.
#[test]
fn every_kind_of_home_screen_is_recognised() {
    type Make = fn(&mut testkit::Ui);
    let kinds: [(&str, Make); 9] = [
        ("plain", |_| {}),
        ("a wallpaper that moves", |u| u.wallpaper_moves = true),
        ("badges", |u| u.badges = true),
        ("a clock that runs", |u| u.second_hand = true),
        ("lights on the icons and a clock, as on a real phone", |u| (u.glints, u.second_hand) = (true, true)),
        ("the second page", |u| u.page_two = true),
        ("mostly a widget", |u| u.widget = true),
        ("dark", |u| u.dark = true),
        ("all of it", |u| (u.wallpaper_moves, u.badges, u.second_hand, u.page_two, u.dark) = (true, true, true, true, true)),
    ];
    let look = |(name, make): (&str, Make), in_app: bool| {
        let r = rig();
        r.sim.ui(|u| {
            make(u);
            if in_app {
                u.open_app("Notes");
            }
        });
        r.good(json!([{ "do": "wait", "ms": 400 }]));
        let t = Instant::now();
        r.good(json!([{ "do": "home" }]));
        println!("{name}, from an app: {in_app}: first Home {:?}", t.elapsed());
        for app in ["Settings", "Notes"] {
            let (b, _) = r.batch(json!([{ "do": "open_app", "name": app }]));
            assert!(b.ok, "{name}, from an app: {in_app}: {b:?}");
            assert_eq!(r.stack(), [app], "{name}");
            r.good(json!([{ "do": "home" }]));
            assert_eq!(r.sim.ui(|u| u.place.clone()), Place::Home, "{name}");
        }
    };
    let all = || kinds.iter().flat_map(|k| [(*k, false), (*k, true)]);
    // a phone whose picture never stands still takes a whole PC for itself, or no picture is on time
    let moves = |k: &(&str, Make)| ["a wallpaper that moves", "all of it"].contains(&k.0);
    all().filter(|(k, _)| moves(k)).for_each(|(k, in_app)| look(k, in_app));
    let still: Vec<_> = all().filter(|(k, _)| !moves(k)).collect();
    for some in still.chunks(4) {
        std::thread::scope(|s| {
            for &(k, in_app) in some {
                let look = &look;
                s.spawn(move || look(k, in_app));
            }
        });
    }
}

/// Pages that slide in with a way back, large titles that fold, a list with an end, and real switches: as in system apps.
#[test]
fn pages_with_folding_titles_lists_and_switches() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "InputProbe" }]));
    r.sim.ui(|u| (u.title_snaps, u.snaps_after) = (52.0, 0.3));
    r.good(json!([{ "do": "tap", "text": "8Nav" }, { "do": "scroll_to", "text": "Raspberry" }, { "do": "tap", "text": "Raspberry" }, { "do": "wait_for", "text": "Harvest" }]));
    assert_eq!(r.stack(), ["InputProbe", "8Nav", "Raspberry"]);
    r.good(json!([{ "do": "tap", "text": "Storage" }, { "do": "scroll_to", "text": "Storage 20" }]));
    assert_eq!(r.stack(), ["InputProbe", "8Nav", "Raspberry", "Storage"]);
    // neither end has it, and nothing on the way was pressed
    let (b, _) = r.batch(json!([{ "do": "scroll_to", "text": "Storage 99" }]));
    assert_eq!(b.failed.unwrap().error.code, Code::TargetNotFound);
    assert!(r.sim.ui(|u| u.on.is_empty() && u.stack.len() == 4));
}

/// On a phone, bursts of the wheel went only 40% of the table's way on average, and between a quarter and 60% of it.
#[test]
fn bursts_that_fall_short_are_made_up_for() {
    for (gain, scatter, most) in [(1.0, 0.02, 8), (0.4, 0.45, 16)] {
        let r = rig_on(Model::PLUS);
        r.good(json!([{ "do": "open_app", "name": "InputProbe" }]));
        r.sim.ui(|u| u.stack = vec!["InputProbe", "Carousel"]);
        r.sim.rough(Rough { rng: Rng::new(7), late: 0.0, lost: 0.0, merged: 0.0, gains: vec![gain; 40], scatter });
        let (w, h) = r.sim.ui(|u| u.size());
        // away from both ends
        r.good(json!([{ "do": "scroll", "direction": "down", "amount": 1.5 }]));
        for pt in [5.0, 12.0, 30.0, 80.0, 200.0, 450.0, 800.0] {
            for (d, sign) in [("down", 1.0), ("up", -1.0), ("right", 1.0), ("left", -1.0)] {
                let upright = matches!(d, "down" | "up");
                if !upright && pt > 450.0 {
                    continue;
                }
                let v = r.screen(json!({ "force": true })).unwrap().0;
                let k = v.width as f64 / w as f64;
                let at = json!({ "at": [w as f64 * k * 0.5, if upright { h as f64 * k * 0.6 } else { 185.0 * k }] });
                let place = || r.sim.ui(|u| if upright { u.offset() } else { u.strip() });
                let shown = r.sim.recent(v.frame_id).unwrap();
                let (from, turns, t) = (place(), r.sim.inputs(), Instant::now());
                let (b, _) = r.batch(json!([{ "do": "scroll", "direction": d, "amount": pt / if upright { h } else { w } as f64, "at": at }]));
                // about 1 in 1250 was refused as changed, and nobody knows by what
                assert!(b.ok, "{gain} {d} {pt}: {b:?}\n{}", what_changed(&shown, &r.sim.latest().unwrap()));
                let (off, turns) = ((place() - from) * sign - pt, r.sim.inputs() - turns);
                println!("gain {gain}: {d} {pt} off {off:.1}, {turns} inputs, {:.1} s {:?}", t.elapsed().as_secs_f64(), b.notes);
                assert!(off.abs() <= 3.0, "{gain} {d} {pt}: off by {off:.1}, {:?}", b.notes);
                assert!(turns <= most, "{gain} {d} {pt}: {turns} inputs");
            }
        }
    }
}

/// Our probe app goes black against burn-in. A black picture can also mean that the phone hides it.
#[test]
fn a_black_page_is_left_for_another_app() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "InputProbe" }, { "do": "key", "keys": "cmd+0" }]));
    assert!(r.sim.ui(|u| u.black));
    std::thread::sleep(Duration::from_millis(1500));
    r.good(json!([{ "do": "open_app", "name": "Notes" }]));
    assert_eq!(r.stack(), ["Notes"]);
    r.good(json!([{ "do": "open_app", "name": "InputProbe" }, { "do": "key", "keys": "cmd+0" }]));
    std::thread::sleep(Duration::from_millis(1500));
    r.good(json!([{ "do": "home" }]));
    assert_eq!(r.sim.ui(|u| u.place.clone()), Place::Home);
}

/// The user opens their app at a fixed point of `open_app`, not by the clock. Whatever becomes of the step, it says "done" only if
/// the app that was asked for is in front at the end, nothing of theirs gets out, and no letter goes into it once it is there.
#[test]
fn somebody_who_uses_the_phone_is_not_fought() {
    type Point = fn(&mut testkit::Ui) -> bool;
    let points: [(&str, Point, &[u64]); 5] = [
        ("before Home", |_| true, &[0]),
        ("between Home and Spotlight", |u| u.place == Place::Home, &[0, 200]),
        ("while typing", |u| u.place == Place::Spotlight && !u.query.is_empty() && u.query.len() < "Settings".len(), &[0]),
        ("before the tap", |u| u.place == Place::Spotlight && u.query.eq_ignore_ascii_case("Settings"), &[0, 100]),
        ("after the tap", |u| u.place == Place::App("Settings".into()), &[0, 50, 150, 300, 600, 1200]),
    ];
    let times = std::env::var("TIMES").ok().and_then(|v| v.parse().ok()).unwrap_or(3);
    let mut all = Vec::new();
    for (name, point, later) in points {
        for log in [true, false] {
            all.extend(later.iter().flat_map(|l| vec![(name, point, *l, log); times]));
        }
    }
    let (done, wrong) = (std::sync::Mutex::new(std::collections::BTreeMap::<String, [u32; 5]>::new()), std::sync::Mutex::new(Vec::new()));
    for part in all.chunks(12) {
        std::thread::scope(|s| {
            for &(name, point, later, log) in part {
                let (done, wrong) = (&done, &wrong);
                s.spawn(move || {
                    let r = rig_with(testkit::Config { model: Model::PLUS, ..Default::default() }, observer::Config { front_log: log, ..quick() });
                    r.good(json!([{ "do": "open_app", "name": "Mail" }]));
                    r.screen(json!({ "force": true })).unwrap();
                    // the log has told about that one by then
                    std::thread::sleep(Duration::from_millis(2500));
                    let (sim, over) = (r.sim.clone(), Arc::new(AtomicBool::new(false)));
                    let theirs = |u: &mut testkit::Ui| {
                        u.open_app("Notes");
                        u.stack = vec!["Notes"];
                        (u.focused, u.note) = (true, "theirs".into());
                    };
                    let user = {
                        let (sim, over) = (sim.clone(), over.clone());
                        std::thread::spawn(move || {
                            while !sim.ui(point) {
                                if over.load(Relaxed) {
                                    return false;
                                }
                                std::thread::sleep(Duration::from_millis(1));
                            }
                            std::thread::sleep(Duration::from_millis(later));
                            sim.ui(theirs);
                            true
                        })
                    };
                    if name == "before Home" {
                        while !sim.ui(|u| u.place == Place::App("Notes".into())) {
                            std::thread::sleep(Duration::from_millis(1));
                        }
                    }
                    let out = r.call(batch(json!([{ "do": "open_app", "name": "Settings" }]), "image"));
                    let (front, note) = r.sim.ui(|u| (u.place.clone(), u.note.clone()));
                    over.store(true, Relaxed);
                    let came = user.join().unwrap();
                    let said = match &out {
                        Ok(a) => a.body.to_string(),
                        Err(e) => format!("{e:?}"),
                    };
                    let ok = out.as_ref().is_ok_and(|a| a.body["ok"] == true);
                    let settings = front == Place::App("Settings".into());
                    let shown = out.as_ref().is_ok_and(|a| !a.images.is_empty()) && front == Place::App("Notes".into());
                    let letters = note.len().saturating_sub("theirs".len());
                    let what = format!("{name} + {later} ms, log {log}");
                    let mut d = done.lock().unwrap();
                    let n = d.entry(what.clone()).or_default();
                    n[0] += 1;
                    n[1] += (ok && settings) as u32;
                    n[2] += !came as u32;
                    n[3] += (letters > 0) as u32;
                    // without the log an app that opens right after our tap can't be told from the one that was meant, and the answer says so
                    let honest = said.contains("not proven to be that app");
                    n[4] += (ok && !settings && honest) as u32;
                    // the letters are on their way as one input
                    if ok && !settings && !(honest && !log) || shown && !(honest && !log) || said.contains("theirs") || letters > 0 && name != "while typing" && name != "between Home and Spotlight" {
                        wrong.lock().unwrap().push(format!("{what}: front {front:?}, their note {note:?}, {} images, {said}", out.as_ref().map_or(0, |a| a.images.len())));
                    }
                });
            }
        });
    }
    println!("each: runs, opened all the same, over before the point, letters in their note, not proven and theirs in front");
    done.into_inner().unwrap().iter().for_each(|(k, v)| println!("{k}: {v:?}"));
    let wrong = wrong.into_inner().unwrap();
    assert!(wrong.is_empty(), "{} of {}:\n{}", wrong.len(), all.len(), wrong.join("\n"));
}

/// The key that opens Spotlight can get lost while another animation runs, which then looks like Spotlight's own.
#[test]
fn a_lost_spotlight_key_is_pressed_again() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Notes" }]));
    r.sim.ui(|u| u.deaf = 1);
    r.sim.fault_during(1, Duration::from_millis(1), Fault::Change(|u| u.home()));
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    assert_eq!(r.stack(), ["Settings"]);
    assert_eq!(r.sim.ui(|u| u.note.clone()), "");
}

#[test]
fn a_return_that_spotlight_misses_is_made_up_for() {
    let r = rig();
    r.sim.ui(|u| u.returns = 1);
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    assert_eq!(r.stack(), ["Settings"]);
}

#[test]
fn a_tap_that_changes_nothing_is_mentioned() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "tap", "text": "General" }, { "do": "tap", "text": "About" }]));
    let b = r.good(json!([{ "do": "tap", "text": "Model Name" }]));
    assert!(b.notes.iter().any(|n| n.contains("Model Name") && n.contains("Nothing")), "{b:?}");
}

#[test]
fn typing_is_checked_but_never_repeated() {
    let r = rig();
    let text = "Hello there, this is a note with (some) punctuation: 100% fine!";
    let b = r.good(json!([{ "do": "open_app", "name": "Notes" }, { "do": "tap", "text": "Tap to write" }, { "do": "type", "text": text, "verify": true }]));
    assert_eq!(r.sim.ui(|u| u.note.clone()), text);
    assert!(b.notes.iter().all(|n| n.starts_with("Opened by")), "{b:?}");
    // the phone "corrects" it: reported, and left alone
    r.sim.ui(|u| u.note.clear());
    r.sim.fault(Fault::InputIgnored);
    let b = r.good(json!([{ "do": "type", "text": "secret words", "verify": true, "sensitive": true }]));
    assert_eq!(b.notes.len(), 1);
    assert!(!b.notes[0].contains("secret"));
    r.sim.heal();
    assert_eq!(r.sim.ui(|u| u.note.clone()), "");
    // digits are where the reader errs, so no claim is made about them
    r.sim.fault(Fault::InputIgnored);
    let b = r.good(json!([{ "do": "type", "text": "00:1A:2B", "verify": true }]));
    assert!(b.notes[0].contains("could not be confirmed"), "{b:?}");
    r.sim.heal();
    // what the phone made of it is quoted when it looks like the text
    r.sim.ui(|u| u.note = "helo ".into());
    let b = r.good(json!([{ "do": "type", "text": "there wordd", "verify": true }]));
    assert!(b.notes.is_empty(), "{b:?}");
    r.sim.ui(|u| u.note.clear());
    let (e, a) = r.fails(json!([{ "do": "type", "text": "caf\u{e9}", "sensitive": true }]), 0, Code::UntypableText);
    assert!(!e.detail.contains('\u{e9}') && !a.body.to_string().contains('\u{e9}'));
}

#[test]
fn spotlight_never_leaks() {
    let leaks = |a: &pipe::Answer| {
        let s = a.body.to_string();
        PRIVATE.iter().any(|p| s.contains(p))
    };
    let r = rig();
    // no such app: only the upper part of Spotlight is given, and near misses come from the app list
    let (e, a) = r.fails(json!([{ "do": "open_app", "name": "Setings" }]), 0, Code::AmbiguousTarget);
    assert!(e.detail.contains("Near names in the list: Settings"));
    assert!(!leaks(&a) && a.images.len() == 1 && a.images[0].height < a.images[0].width);
    assert!(drawn(&r.sim).iter().any(|t| PRIVATE.contains(&t.as_str())), "it is still open");
    r.good(json!([{ "do": "home" }]));
    // found by nothing that can be read: back Home before the picture is taken
    r.sim.ui(|u| (u.odd_name, u.nameless) = (true, false));
    let (_, a) = r.batch(json!([{ "do": "open_app", "name": "Settings" }]));
    assert!(!leaks(&a) && !drawn(&r.sim).iter().any(|t| PRIVATE.contains(&t.as_str())));
    r.sim.ui(|u| u.odd_name = false);
    r.good(json!([{ "do": "home" }]));
    // Bluetooth is gone with Spotlight open: no picture at all
    r.sim.fault_after(2, Fault::BluetoothLost);
    let (_, a) = r.fails(json!([{ "do": "open_app", "name": "Settings" }]), 0, Code::BondStale);
    assert!(drawn(&r.sim).iter().any(|t| PRIVATE.contains(&t.as_str())), "Spotlight should still be open");
    assert!(a.images.is_empty() && !leaks(&a));
    r.sim.heal();
    // asked for text, the same holds
    r.sim.home().unwrap();
    r.sim.ui(|u| u.odd_name = true);
    let (_, a) = r.batch_observe(json!([{ "do": "open_app", "name": "Settings" }]), "text");
    assert!(!leaks(&a));
}

#[test]
fn opens_by_bundle_id_and_by_address() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "com.example.buddy" }]));
    assert_eq!(r.sim.ui(|u| u.place.clone()), Place::App("Buddy".into()));
    r.good(json!([{ "do": "open_url", "url": "https://example.com/a?b=1" }, { "do": "wait_for", "text": "First Result" }]));
    assert_eq!(r.sim.ui(|u| u.url.clone()).as_deref(), Some("https://example.com/a?b=1"));
}

#[test]
fn a_protected_screen_is_named() {
    let r = rig();
    // opening it is fine, looking at it isn't
    let (b, a) = r.batch(json!([{ "do": "open_app", "name": "Bank" }]));
    assert!(b.ok && a.images.is_empty(), "{b:?}");
    assert!(b.view.unwrap().note.is_some());
    assert_eq!(r.screen(json!({})).unwrap_err().code, Code::ProtectedScreen);
    r.fails(json!([{ "do": "tap", "text": "Balance" }]), 0, Code::ProtectedScreen);
    r.good(json!([{ "do": "home" }]));
}

#[test]
fn gestures_reach_the_phone() {
    let r = rig();
    r.screen(json!({})).unwrap();
    let (a, b) = (r.at("Notes"), r.at("Clock"));
    r.screen(json!({ "force": true })).unwrap();
    let up = |p: [f32; 2]| json!([p[0], p[1] - 30.0]);
    let icon = json!([{ "do": "drag", "from": { "at": up(a) }, "to": { "at": up(b) }, "hold_ms": 600 }]);
    // 143 points: too short for a phone on which nothing was scrolled yet
    r.fails(icon.clone(), 0, Code::BadRequest);
    assert_eq!(r.sim.ui(|u| u.icons.clone()), [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
    r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "scroll", "direction": "down", "amount": 0.2 }, { "do": "home" }]));
    r.screen(json!({ "force": true })).unwrap();
    r.good(icon);
    assert_eq!(r.sim.ui(|u| u.icons.clone()), [0, 2, 3, 4, 5, 6, 1, 7, 8, 9, 10]);
    r.good(json!([{ "do": "long_press", "text": "Mail" }, { "do": "wait_for", "text": "Remove App" }, { "do": "tap", "text": "Edit Home Screen" }]));
    r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "swipe", "direction": "up" }]));
    assert!(!drawn(&r.sim).iter().any(|t| t == "Airplane Mode"));
    r.good(json!([{ "do": "scroll_to", "text": "General", "direction": "up" }, { "do": "press", "text": "General" }, { "do": "move", "text": "Camera" }, { "do": "release" }]));
    assert!(!r.sim.held());
}

#[test]
fn system_items_go_by_key_then_by_the_assistive_touch_menu() {
    let r = rig();
    r.good(json!([{ "do": "system_menu", "item": "control_center" }]));
    assert_eq!(r.sim.ui(|u| u.place.clone()), Place::ControlCenter);
    // it opens, is not shown, and doesn't stay
    let (b, a) = r.batch(json!([{ "do": "home" }, { "do": "app_switcher" }]));
    assert!(b.ok && b.notes.iter().any(|n| n.contains("no picture of it")), "{b:?}");
    assert_eq!((r.sim.ui(|u| u.place.clone()), a.images.len()), (Place::Home, 1));
    r.good(json!([{ "do": "home" }]));
    // no key for this one, and nobody has seen the button yet
    r.fails(json!([{ "do": "system_menu", "item": "shake" }]), 0, Code::TargetNotFound);
}

#[test]
fn waits_and_asserts() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "tap", "text": "General" }]));
    let (e, _) = r.fails(json!([{ "do": "wait_for", "text": "Nope", "timeout_ms": 200 }]), 0, Code::WaitTimeout);
    assert!(e.retryable);
    r.fails(json!([{ "do": "wait_for", "change": true, "timeout_ms": 200 }]), 0, Code::WaitTimeout);
    r.fails(json!([{ "do": "assert", "text": "Nope" }]), 0, Code::AssertFailed);
    r.fails(json!([{ "do": "assert", "not_text": "About" }]), 0, Code::AssertFailed);
    // long enough for the slowest PC to catch a glimpse of it
    r.sim.ui(|u| u.checks_for = 8.0);
    r.good(json!([
        { "do": "assert", "text": "About", "not_text": "Nope" },
        { "do": "tap", "text": "Software Update" },
        { "do": "wait_for", "text": "Checking for Update..." },
        { "do": "wait_for", "gone": "Checking for Update...", "stable": true, "timeout_ms": 60000 },
        { "do": "assert", "text": "Your iPhone is up to date" }
    ]));
}

#[test]
fn templates_find_icons() {
    let r = rig();
    let at = r.at("Weather");
    r.screen(json!({ "force": true })).unwrap();
    let (v, _) = r.screen(json!({ "save_template": [at[0] - 40.0, at[1] - 75.0, 80.0, 60.0] })).unwrap();
    let id = v.template.unwrap();
    r.good(json!([{ "do": "assert", "image": id }, { "do": "tap", "image": id }, { "do": "wait_for", "text": "Nothing here" }]));
    assert_eq!(r.stack(), ["Weather"]);
    r.fails(json!([{ "do": "tap", "image": "t9" }]), 0, Code::BadRequest);
}

#[test]
fn elements_can_be_tapped_by_number() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    let (v, a) = r.screen(json!({ "detail": "elements", "overlay": true })).unwrap();
    assert_eq!(a.images.len(), 1);
    let id = v.elements.iter().find(|e| e.label.contains("Battery")).unwrap_or_else(|| panic!("{:?}", v.elements)).id;
    r.good(json!([{ "do": "tap", "element": id }]));
    assert_eq!(r.stack(), ["Settings", "Battery"]);
    r.fails(json!([{ "do": "tap", "element": id }]), 0, Code::StaleFrame);
    r.fails(json!([{ "do": "tap", "element": 9999 }]), 0, Code::TargetNotFound);
}

#[test]
fn cancel_and_pause_stop_a_long_input_and_release_it() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Notes" }, { "do": "tap", "text": "Tap to write" }]));
    let stop = AtomicBool::new(false);
    // a minute of typing, unless it is stopped
    let long = json!([{ "do": "type", "text": "x".repeat(15_000) }]);
    let typing = || eventually(|| r.sim.ui(|u| u.note.len()) > 0);
    std::thread::scope(|s| {
        s.spawn(|| {
            typing();
            stop.store(true, Relaxed);
        });
        let a = r.call_as(&r.me, batch(long.clone(), "image"), &|| stop.load(Relaxed)).unwrap();
        let b: BatchResult = serde_json::from_value(a.body).unwrap();
        assert_eq!(b.failed.unwrap().error.code, Code::Cancelled);
    });
    r.sim.ui(|u| u.note.clear());
    std::thread::scope(|s| {
        s.spawn(|| {
            typing();
            r.obs.paused(true);
        });
        r.fails(long, 0, Code::ControlPaused);
    });
    let typed = r.sim.ui(|u| u.note.len());
    assert!(typed < 15_000, "{typed}");
    assert_eq!(r.call(batch(json!([{ "do": "home" }]), "none")).unwrap_err().code, Code::ControlPaused);
    assert!(r.obs.status().paused);
    r.obs.paused(false);
    r.good(json!([{ "do": "home" }]));
}

#[test]
fn a_pressed_finger_is_let_go_on_errors() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "press", "text": "General" }]));
    assert!(r.sim.held(), "a press lasts across calls");
    r.fails(json!([{ "do": "assert", "text": "Nope" }]), 0, Code::AssertFailed);
    r.good(json!([{ "do": "press", "text": "General" }]));
    r.obs.client_gone(&r.me);
    assert!(!r.sim.held());
}

#[test]
fn real_text_recognition_reads_the_simulated_screen() {
    let r = rig();
    r.screen(json!({})).unwrap();
    let f = phone::Eyes::latest(&r.sim).unwrap();
    let Ok(ocr) = vision::WindowsOcr::new(&["en-US"]) else { return };
    let lines = vision::Ocr::read(&ocr, &(*f).planes(), None);
    let seen = |t: &str| lines.iter().any(|l| l.text.contains(t));
    assert!(["Settings", "Notes", "Weather", "Photos"].iter().all(|t| seen(t)), "{} lines", lines.len());
}

/// What the observer itself adds to each action: time when no input call ran and the phone's screen was at rest. Says
/// nothing in an unoptimised build or on a busy PC: `cargo test --release -p observer overhead -- --test-threads 1`.
#[test]
#[cfg_attr(debug_assertions, ignore = "measures a release build")]
fn overhead_per_action() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    let mut per = Vec::new();
    for _ in 0..6 {
        let t = Instant::now();
        r.good(json!([{ "do": "tap", "text": "General" }, { "do": "tap", "text": "About" }, { "do": "wait_for", "text": "iOS Version" }]));
        per.push(r.sim.idle_between(t, Instant::now()).as_secs_f32() * 1000.0 / 3.0);
        let back = |r: &Rig| r.sim.tap((0.05, 0.08), 1).unwrap();
        back(&r);
        std::thread::sleep(Duration::from_millis(500));
        back(&r);
        std::thread::sleep(Duration::from_millis(500));
    }
    per.sort_by(f32::total_cmp);
    println!("overhead per action, ms: p50 {:.1}, max {:.1}, all {per:.1?}", per[per.len() / 2], per[per.len() - 1]);
    // the target is 30 ms; the bound leaves room for a busy test machine
    assert!(per[per.len() / 2] < 90.0, "{per:?}");
}

#[test]
fn a_row_is_tapped_and_not_a_breadcrumb_above_it() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "scroll_to", "text": "Search" }, { "do": "tap", "text": "Search" }, { "do": "tap", "text": "General" }]));
    assert_eq!(r.stack(), ["Settings", "Search", "General"]);
    r.sim.ui(|u| u.stack = vec!["Settings", "Search"]);
    let (e, _) = r.fails(json!([{ "do": "tap", "text": "Keyboard", "timeout_ms": 1300 }]), 0, Code::TargetNotFound);
    assert!(e.closest.iter().any(|c| c == "Keyboards"), "{e:?}");
}

#[test]
fn a_transition_that_starts_late_is_waited_for() {
    for pause in [0.06, 0.2, 0.3] {
        let r = rig();
        r.sim.ui(|u| u.pause = pause);
        r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "tap", "text": "General" }]));
        // the row lit up at once; the picture that was returned is of the new page
        let drawn = drawn(&r.sim);
        assert!(drawn.iter().any(|t| t == "Software Update") && !drawn.iter().any(|t| t == "Airplane Mode"), "{pause}");
        // Back is a round button in the corner
        r.screen(json!({ "force": true })).unwrap();
        r.good(json!([{ "do": "tap", "at": [39, 102] }]));
        assert_eq!(r.stack(), ["Settings"]);
        assert!(common::drawn(&r.sim).iter().any(|t| t == "Airplane Mode"), "{pause}");
    }
}

/// Pictures arrive late and reading takes long, while the phone goes on as always: slower, but never wrong.
#[test]
fn a_slow_pc_finds_the_same_things() {
    for (lag, ocr) in [(400, 15), (0, 1200), (250, 700)] {
        let ms = Duration::from_millis;
        let timing = testkit::Timing { lag: ms(lag), ocr: ms(ocr), ..Default::default() };
        let r = rig_with(testkit::Config { model: Model::SE, timing, ..Default::default() }, quick());
        r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "scroll_to", "text": "Privacy & Security" }, { "do": "tap", "text": "Privacy & Security" }]));
        assert_eq!(r.stack(), ["Settings", "Privacy & Security"], "{lag} {ocr}");
        r.sim.ui(|u| u.stack.pop());
        let b = r.good(json!([{ "do": "scroll_to", "text": "General", "direction": "up" }, { "do": "tap", "text": "General" }, { "do": "tap", "text": "Software Update" }, { "do": "wait_for", "text": "Your iPhone is up to date", "timeout_ms": 1300 }]));
        assert!(b.notes.is_empty(), "{b:?}");
        let (e, _) = r.fails(json!([{ "do": "tap", "text": "Nothing Like It", "timeout_ms": 100 }]), 0, Code::TargetNotFound);
        assert!(e.retryable);
        assert!(!r.pc.done.lock().unwrap().iter().any(|d| d == "advertising"), "a late picture is no lost mouse");
    }
}

fn renewals(r: &Rig) -> usize {
    r.pc.done.lock().unwrap().iter().filter(|d| *d == "advertising").count()
}

/// The strip above a list that stays: turns that iOS adds up take it out of sight, and the list must not pass for it.
#[test]
fn a_strip_goes_as_far_as_asked_or_says_that_it_did_not() {
    for (far, amount) in [(0, 0.5), (60, 0.5), (100, 0.5), (400, 0.5), (60, 0.6), (300, 0.6)] {
        let r = rig();
        r.good(json!([{ "do": "open_app", "name": "InputProbe" }]));
        r.sim.ui(|u| u.stack = vec!["InputProbe", "Carousel"]);
        r.good(json!([{ "do": "wait_for", "stable": true }]));
        let (w, h) = r.sim.ui(|u| u.size());
        let at = json!({ "at": [295, 1280.0 * 155.0 / h] });
        for direction in ["right", "left"] {
            let before = renewals(&r);
            // this many percent more than asked, once
            r.sim.overshoot(far);
            let from = r.sim.ui(|u| u.strip());
            r.screen(json!({ "force": true })).unwrap();
            let b = r.good(json!([{ "do": "scroll", "direction": direction, "amount": amount, "at": at }]));
            let off = ((r.sim.ui(|u| u.strip()) - from).abs() - amount * w as f64).abs();
            let unsure = b.notes.iter().any(|n| n.starts_with("Not sure how far"));
            assert!(off <= 3.0 || unsure, "{far}% {direction} {amount}: off by {off}: {b:?}");
            assert!(far > 0 || !unsure, "{direction} {amount} could be measured: {b:?}");
            assert_eq!(renewals(&r), before, "Bluetooth was renewed for nothing");
        }
    }
}

/// Exactly what went wrong: no tile in both pictures, or tiles without text, over a list that stays. One turn, and it says
/// that it can't tell.
#[test]
fn a_row_that_can_not_be_read_gets_one_turn() {
    for (pictures, far) in [(false, 400), (true, 0), (true, 100)] {
        let r = rig();
        r.good(json!([{ "do": "open_app", "name": "InputProbe" }]));
        r.sim.ui(|u| (u.stack, u.strip_of_pictures) = (vec!["InputProbe", "Carousel"], pictures));
        r.good(json!([{ "do": "wait_for", "stable": true }]));
        let h = r.sim.ui(|u| u.size().1);
        r.screen(json!({ "force": true })).unwrap();
        r.sim.overshoot(far);
        let (n, before) = (r.sim.rolls(), renewals(&r));
        let b = r.good(json!([{ "do": "scroll", "direction": "right", "amount": 0.5, "at": { "at": [295, 1280.0 * 155.0 / h] } }]));
        assert_eq!(r.sim.rolls() - n, 1, "{pictures} {far}: {b:?}");
        assert!(r.sim.ui(|u| u.strip()) > 100.0 && b.notes.iter().any(|n| n.starts_with("Not sure how far")), "{pictures} {far}: {b:?}");
        assert_eq!(renewals(&r), before);
    }
}
