//! Whatever the user has done with the phone, the agent goes on with what shows: to press DROP before that is up to them. And what our own
//! steps bring up is hidden where it is private.

mod common;

use std::sync::atomic::Ordering::SeqCst;
use std::time::Duration;

use common::*;
use phone::Eyes;
use pipe::Service;
use proto::wire::Call;
use proto::{Code, RecordCmd};
use serde_json::json;
use testkit::{Fault, Model, PRIVATE, Page, Place, Rect, Rgb, Scene, Ui};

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
    // a busy PC takes a while until the phone has said that it is unlocked
    assert!(eventually(|| r.screen(json!({ "force": true })).is_ok()));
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

/// Spotlight comes up right before one of the pictures that a batch asks for: each of them in turn, so that every one is once the first
/// to show it, also the one that the answer is made from. Every picture that is given is one of the app.
fn comes_before_each_picture(steps: serde_json::Value, observe: &str) {
    // one after the other: each has some rigs at a time, and a busy PC doesn't say in time whether they are locked
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let run = |at: u32| {
        let r = tapped();
        let asked = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let n = asked.clone();
        *r.pc.glance.lock().unwrap() = Some(Box::new(move |sim| {
            if n.fetch_add(1, SeqCst) == at {
                let old = sim.latest().map(|f| f.id());
                sim.ui(SPOTLIGHT);
                let since = std::time::Instant::now();
                while sim.latest().map(|f| f.id()) == old {
                    assert!(since.elapsed() < ms(20_000), "no picture of Spotlight, but {:?}", sim.ui(|u| (u.place.clone(), u.black)));
                    std::thread::sleep(ms(5));
                }
                // a little further in, if it still moves. Once it stands there is no newer picture to wait for
                std::thread::sleep(ms(60));
            }
        }));
        let (b, a) = r.batch_observe(steps.clone(), observe);
        let n = asked.load(SeqCst);
        *r.pc.glance.lock().unwrap() = None;
        let what = format!("{steps} {observe}, before picture {at} of {n}");
        for i in &a.images {
            let (px, w, h) = capture::jpeg::decode(&i.data, capture::color::Rgb::Rgb).unwrap();
            let edge = |y: usize| px[(y * w as usize + 2) * 3..][..3].to_vec();
            let of_the_app = [h / 5, h / 3, h / 2].iter().all(|y| edge(*y as usize).iter().all(|v| *v >= 235));
            assert!(of_the_app, "{what}: {b:?}");
        }
        assert!(!PRIVATE.iter().any(|p| a.body.to_string().contains(p)), "{what}: {}", a.body);
        (n, !a.images.is_empty() || b.view.is_some())
    };
    let (n, given) = run(u32::MAX);
    println!("{steps} {observe}: {n} pictures asked for");
    assert!(given && n > 3, "{observe}: given {given}");
    let all: Vec<u32> = (0..n + 3).collect();
    let held = std::sync::atomic::AtomicU32::new(0);
    for some in all.chunks(3) {
        std::thread::scope(|s| {
            for at in some {
                let (run, held) = (&run, &held);
                s.spawn(move || held.fetch_add(!run(*at).1 as u32, SeqCst));
            }
        });
    }
    println!("{steps} {observe}: asked for, held back {} of {}", held.load(SeqCst), all.len());
    assert!(held.load(SeqCst) > 0);
}

#[test]
fn a_cover_that_any_picture_is_the_first_to_show_is_not_given() {
    comes_before_each_picture(json!([{ "do": "wait", "ms": 20 }]), "image");
}

#[test]
fn a_cover_that_any_picture_is_the_first_to_show_is_not_read() {
    comes_before_each_picture(json!([{ "do": "wait", "ms": 20 }]), "text");
}

/// The picture is taken by a step, and the one after it stays there.
#[test]
fn a_cover_that_any_picture_is_the_first_to_show_is_not_kept() {
    comes_before_each_picture(json!([{ "do": "screenshot" }, { "do": "wait", "ms": 20 }]), "none");
}

/// Or it leads away.
#[test]
fn a_cover_that_any_picture_is_the_first_to_show_is_not_kept_on_the_way_out() {
    comes_before_each_picture(json!([{ "do": "screenshot" }, { "do": "home" }]), "none");
}

/// The live page is the first to find Spotlight, between two looks of a batch, and a newer picture of it has come when the batch takes its
/// next one. That one is marked already and is not judged as new: it must not leave all the same. Each picture in turn again.
fn the_page_finds_it_before_each_picture(steps: serde_json::Value, observe: &str) {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let run = |at: u32| {
        let r = tapped();
        let asked = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let (n, obs) = (asked.clone(), r.obs.clone());
        // whether the live page gave a picture of Spotlight
        let shown = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let gave = shown.clone();
        *r.pc.glance.lock().unwrap() = Some(Box::new(move |sim| {
            if n.fetch_add(1, SeqCst) != at {
                return;
            }
            let newer = |change: Cover| {
                let old = sim.latest().map(|f| f.id());
                sim.ui(change);
                let since = std::time::Instant::now();
                while sim.latest().map(|f| f.id()) == old {
                    assert!(since.elapsed() < ms(20_000), "no newer picture, {:?}", sim.ui(|u| (u.place.clone(), u.black)));
                    std::thread::sleep(ms(5));
                }
                std::thread::sleep(ms(60));
            };
            let look = || gave.fetch_or(view::Source::look(&*obs, 0, ms(500)).picture.is_some(), SeqCst);
            newer(SPOTLIGHT);
            look();
            newer(|u| u.query.push('a'));
            look();
        }));
        let (b, a) = r.batch_observe(steps.clone(), observe);
        let n = asked.load(SeqCst);
        *r.pc.glance.lock().unwrap() = None;
        let what = format!("{steps} {observe}, before picture {at} of {n}");
        assert!(!shown.load(SeqCst), "{what}: the live page gave Spotlight");
        for i in &a.images {
            let (px, w, h) = capture::jpeg::decode(&i.data, capture::color::Rgb::Rgb).unwrap();
            let edge = |y: usize| px[(y * w as usize + 2) * 3..][..3].to_vec();
            assert!([h / 5, h / 3, h / 2].iter().all(|y| edge(*y as usize).iter().all(|v| *v >= 235)), "{what}: a picture of Spotlight, {b:?}");
        }
        assert!(!PRIVATE.iter().any(|p| a.body.to_string().contains(p)), "{what}: {}", a.body);
        n
    };
    let n = run(u32::MAX);
    assert!(n > 3, "{n}");
    for some in (0..n + 3).collect::<Vec<u32>>().chunks(3) {
        std::thread::scope(|s| {
            for at in some {
                let run = &run;
                s.spawn(move || run(*at));
            }
        });
    }
}

#[test]
fn what_the_page_found_first_is_not_given() {
    the_page_finds_it_before_each_picture(json!([{ "do": "wait", "ms": 20 }]), "image");
}

#[test]
fn what_the_page_found_first_is_not_read() {
    the_page_finds_it_before_each_picture(json!([{ "do": "wait", "ms": 20 }]), "text");
}

#[test]
fn what_the_page_found_first_is_not_kept() {
    the_page_finds_it_before_each_picture(json!([{ "do": "screenshot" }, { "do": "wait", "ms": 20 }]), "none");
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

/// The same over many openings, on a small, a middle and a large phone, with the next look at every moment of the growing window.
#[test]
fn no_opening_app_is_taken_for_the_switcher() {
    let (wrong, n) = (std::sync::Mutex::new(Vec::new()), std::sync::atomic::AtomicU32::new(0));
    std::thread::scope(|s| {
        for (model, half) in Model::ALL.into_iter().flat_map(|m| [(m, 0), (m, 1)]) {
            let (wrong, n) = (&wrong, &n);
            s.spawn(move || {
                let r = rig_on(model);
                for i in 0..24u64 {
                    let app = ["Weather", "Notes", "Settings"][i as usize % 3];
                    r.good(json!([{ "do": "home" }]));
                    let tap = json!({ "do": "tap", "text": app });
                    let after = i * 25 + half * 12;
                    let steps = match (i + half) % 3 {
                        0 => json!([tap]),
                        1 => json!([tap, { "do": "key", "keys": "down" }]),
                        _ => json!([tap, { "do": "wait", "ms": after }, { "do": "screenshot" }]),
                    };
                    let a = r.call(batch(steps, "image"));
                    std::thread::sleep(ms(after));
                    let look = r.screen(json!({ "force": true }));
                    n.fetch_add(1, SeqCst);
                    for said in [a.map_or_else(|e| format!("{e:?}"), |a| a.body.to_string()), look.map_or_else(|e| format!("{e:?}"), |_| String::new())] {
                        if said.contains("switcher") {
                            wrong.lock().unwrap().push(format!("{model:?}, {app}, {after} ms: {said}"));
                        }
                    }
                    assert_eq!(r.sim.ui(|u| u.place.clone()), Place::App(app.into()));
                }
            });
        }
    });
    let (wrong, n) = (wrong.into_inner().unwrap(), n.into_inner());
    println!("{} of {n} openings taken for the app switcher", wrong.len());
    assert!(wrong.is_empty(), "{} of {n}:\n{}", wrong.len(), wrong.join("\n"));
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

/// A white page that looks like its own card in the switcher for 4 s after a tap, and then doesn't.
struct Card(Option<f64>);

impl Page for Card {
    fn draw(&self, s: &mut Scene, (w, h): (f32, f32), now: f64) {
        let card = self.0.is_some_and(|t| now - t < 4.0);
        let ground = if card { Rgb(120, 120, 130) } else if self.0.is_none() { Rgb(255, 255, 255) } else { Rgb(242, 242, 247) };
        s.fill(Rect::new(0.0, 0.0, w, h), 0.0, ground);
        if card {
            return s.fill(Rect::new(w * 0.16, h * 0.15, w * 0.68, h * 0.68), 20.0, Rgb(255, 255, 255));
        }
        let (word, y) = if self.0.is_none() { ("Open", h * 0.4) } else { ("Arrived", h * 0.3) };
        let at = Rect::new(40.0, y, 120.0, 50.0);
        s.fill(at, 10.0, if self.0.is_none() { Rgb(215, 215, 220) } else { Rgb(255, 255, 255) });
        s.centred(100.0, y + 32.0, 20.0, Rgb(0, 0, 0), false, word);
        s.hit(at, 1);
    }
    fn tap(&mut self, _: Option<u32>, _: (f32, f32), now: f64) {
        self.0 = self.0.or(Some(now));
    }
    fn busy(&self, now: f64) -> bool {
        self.0.is_some_and(|t| now - t < 4.2)
    }
}

/// Nothing is given while it looks like the switcher. Once nothing of that is left, a second look is enough, without `home`.
#[test]
fn a_false_alarm_ends_by_itself() {
    let r = rig();
    r.sim.ui(|u| u.show(Card(None)));
    r.good(json!([{ "do": "wait_for", "stable": true }]));
    let a = r.call(batch(json!([{ "do": "tap", "text": "Open" }, { "do": "wait", "ms": 2600 }]), "image"));
    assert!(a.as_ref().is_ok_and(|a| a.images.is_empty() && a.body.to_string().contains("may be open")), "{:?}", a.map(|a| a.body));
    let n = r.sim.inputs();
    assert!(eventually(|| r.screen(json!({ "detail": "text" })).is_ok_and(|v| v.1.body.to_string().contains("Arrived"))));
    r.good(json!([{ "do": "assert", "text": "Arrived" }]));
    assert_eq!(r.sim.inputs(), n, "something was sent to get out");
}

/// The real one stays hidden for as long as it is open, however often somebody looks.
#[test]
fn the_switcher_stays_hidden_however_often_it_is_looked_at() {
    let r = tapped();
    r.sim.ui(SWITCHER);
    let end = std::time::Instant::now() + ms(8000);
    while std::time::Instant::now() < end {
        for look in [json!({ "force": true }), json!({ "detail": "text" })] {
            assert!(r.screen(look).is_err(), "it was given");
        }
        std::thread::sleep(ms(200));
    }
    r.good(json!([{ "do": "home" }]));
}

/// A step takes a picture before anybody can tell that this is the switcher, and the next one leads away: nothing of it is kept.
#[test]
fn what_a_step_took_of_a_cover_stays_back_when_the_next_one_leads_away() {
    let all: Vec<_> = [json!({ "do": "screenshot" }), json!({ "do": "zoom", "region": [0, 0, 400, 800] }), json!({ "do": "read", "text": "Bank" })].into_iter().flat_map(|step| [0, 100, 250, 400, 550, 700].map(|after| (step.clone(), after))).collect();
    for some in all.chunks(4) {
        std::thread::scope(|s| {
            for (step, after) in some {
                s.spawn(move || {
                    let r = tapped();
                    r.sim.ui(SWITCHER);
                    std::thread::sleep(ms(*after));
                    let a = r.call(batch(json!([step, { "do": "home" }]), "none"));
                    let a = a.unwrap_or_else(|e| panic!("{e:?}"));
                    assert!(a.images.is_empty() && !a.body.to_string().contains("Bank"), "{step} {after} ms after it came: {}", a.body);
                });
            }
        });
    }
}

/// A step that is refused because of the switcher doesn't make it go away.
#[test]
fn a_refused_step_leaves_the_switcher_hidden() {
    let r = tapped();
    // no answer waits for a fade any more, and it is still looked for
    std::thread::sleep(ms(3200));
    r.sim.ui(SWITCHER);
    let (b, a) = r.batch(json!([{ "do": "tap", "at": [200, 500] }]));
    assert!(!b.ok && a.images.is_empty(), "{b:?}");
    for i in 0..15 {
        // something on it changes, so there is a newer picture each time
        r.sim.ui(|u| u.recent = if i % 2 == 0 { ["Notes", "Settings", "Bank"].to_vec() } else { ["Settings", "Notes", "Bank"].to_vec() });
        std::thread::sleep(ms(200));
        assert!(r.screen(json!({ "force": true })).is_err(), "it was given at look {i}");
    }
}

/// The recording is watched all the time, so Spotlight is found there first. The next step is refused all the same, and no letter goes in.
#[test]
fn a_cover_that_somebody_else_found_still_stops_the_next_input() {
    for step in [json!({ "do": "type", "text": "abc", "submit": true }), json!({ "do": "tap", "at": [200, 300] })] {
        let r = rig();
        r.good(json!([{ "do": "open_app", "name": "Notes" }, { "do": "tap", "text": "Tap to write" }]));
        r.call(Call::Record { phone: None, cmd: RecordCmd::Start { to: r"C:\never-written.mp4".into(), audio: false, seconds: None, frames: None } }).unwrap();
        r.good(json!([{ "do": "type", "text": "one" }]));
        r.sim.ui(SPOTLIGHT);
        assert!(eventually(|| r.sim.recording().is_none()), "nobody found it");
        let n = r.sim.inputs();
        let (b, a) = r.batch(json!([step]));
        assert!(!b.ok && a.images.is_empty(), "{b:?}");
        assert_eq!((r.sim.inputs(), r.sim.ui(|u| u.query.clone())), (n, String::new()), "{step}: it went into Spotlight: {b:?}");
    }
}

/// Both cards are as white as what lies behind them, so they have no edges. After a finger from the lower edge that is the switcher all the
/// same, and what stands on the other card stays hidden.
#[test]
fn cards_without_edges_are_hidden_after_a_finger_from_below() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Notes" }]));
    // by the finger, not by the pointer that goes there first
    r.sim.fault_after(2, Fault::Change(|u| {
        u.behind_cards = Rgb(255, 255, 255);
        u.recent = ["Notes", "Bank", "Settings"].to_vec();
        u.go(Place::Switcher);
    }));
    let a = r.call(batch(json!([{ "do": "drag", "from": { "at": [295, 1262] }, "to": { "at": [295, 700] } }]), "image")).unwrap();
    assert_eq!(r.sim.ui(|u| u.place.clone()), Place::Switcher, "{}", a.body);
    nothing_private(&r, &a, "the answer to the drag");
    assert!(a.images.is_empty(), "{}", a.body);
    for _ in 0..10 {
        assert!(r.screen(json!({ "force": true })).is_err());
        std::thread::sleep(ms(150));
    }
    r.good(json!([{ "do": "home" }]));
}

/// The same, and one picture has no cards on it, later than they are looked for after an input. The next tap still doesn't go into the
/// switcher, where it would open or close an app of the user's.
#[test]
fn no_tap_goes_into_the_switcher_after_a_refused_step() {
    let r = tapped();
    let since = std::time::Instant::now();
    std::thread::sleep(ms(3200));
    r.sim.ui(SWITCHER);
    std::thread::sleep(ms(900));
    let (b, a) = r.batch(json!([{ "do": "tap", "at": [200, 500] }]));
    assert!(!b.ok && a.images.is_empty(), "{b:?}");
    std::thread::sleep(ms(6500).saturating_sub(since.elapsed()));
    r.sim.ui(|u| u.go(Place::App("Settings".into())));
    std::thread::sleep(ms(150));
    assert!(r.screen(json!({ "force": true })).is_err(), "one picture alone proves nothing");
    r.sim.ui(SWITCHER);
    std::thread::sleep(ms(300));
    let n = r.sim.inputs();
    let (b, a) = r.batch(json!([{ "do": "tap", "at": [200, 500] }]));
    assert!(!b.ok && a.images.is_empty(), "{b:?}");
    assert_eq!((r.sim.inputs(), r.sim.ui(|u| u.place.clone())), (n, Place::Switcher), "it went into the switcher: {b:?}");
}
