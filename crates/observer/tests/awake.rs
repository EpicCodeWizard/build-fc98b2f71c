//! The user's rule: once the display is off or the phone is locked, everything is let go, nothing is sent, nothing wakes it
//! and nothing goes on by itself. While an agent uses it, it stays on until it is handed back.

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::*;
use proto::Code;
use serde_json::{Value, json};
use testkit::Config;

/// Nothing may reach the phone later than this after its display went off.
const AT_ONCE: Duration = Duration::from_millis(300);

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn sent(r: &Rig) -> u32 {
    r.sim.inputs()
}

/// How the phone tells: at once, late, or not at all.
fn ways() -> [(Option<f64>, bool, &'static str); 3] {
    [(Some(0.0), false, "notices"), (Some(0.1), true, "late notices, no passcode"), (None, false, "asked only")]
}

/// The side button `after` the start of the action. Gives the answer and what was sent later than `AT_ONCE`.
fn off_during(r: &Rig, a: &Value, after: Duration) -> (proto::BatchResult, u32) {
    let sim = r.sim.clone();
    let t = std::thread::spawn(move || {
        std::thread::sleep(after);
        sim.ui(|u| u.sleep());
        std::thread::sleep(AT_ONCE);
        sim.inputs()
    });
    let (b, _) = r.batch(a.clone());
    let then = t.join().unwrap();
    // and nothing follows, also not to keep it awake
    std::thread::sleep(ms(1200));
    (b, sent(r) - then)
}

fn stopped(b: &proto::BatchResult, what: &str) {
    let e = &b.failed.as_ref().unwrap_or_else(|| panic!("{what}: it went on: {b:?}")).error;
    assert!(e.code == Code::PhoneLocked && e.detail.contains("nothing goes on by itself") && e.user_action.is_some(), "{what}: {e:?}");
}

#[test]
fn everything_stops_when_the_display_goes_off() {
    for (tells, no_passcode, how) in ways() {
        for (a, after) in [
            (json!([{ "do": "drag", "from": { "at": [295, 1000] }, "to": { "at": [295, 300] }, "ms": 3000 }, { "do": "tap", "at": [295, 640] }]), 1200),
            (json!([{ "do": "scroll_to", "text": "No such row" }]), 1200),
            (json!([{ "do": "wait_for", "text": "Never", "timeout_ms": 6000 }, { "do": "tap", "at": [295, 640] }]), 1200),
            (json!([{ "do": "wait", "ms": 3000 }, { "do": "home" }]), 1200),
        ] {
            let what = format!("{how}: {a}");
            let r = rig_with(Config::default(), observer::Config { nudge: ms(300), ..quick() });
            r.sim.ui(|u| (u.tells, u.no_passcode) = (tells, no_passcode));
            r.good(json!([{ "do": "open_app", "name": "Settings" }]));
            let (b, late) = off_during(&r, &a, ms(after));
            stopped(&b, &what);
            assert_eq!(late, 0, "{what}: sent after the display went off");
            assert!(r.sim.ui(|u| !u.display_on && u.locked()), "{what}: it woke the phone");
        }
    }
}

#[test]
fn typing_stops_in_the_middle_of_the_text() {
    for (tells, no_passcode, how) in ways() {
        let r = rig();
        r.sim.ui(|u| (u.tells, u.no_passcode) = (tells, no_passcode));
        r.good(json!([{ "do": "open_app", "name": "Notes" }]));
        let (b, late) = off_during(&r, &json!([{ "do": "type", "text": "all of this will never be there ".repeat(60) }]), ms(900));
        stopped(&b, how);
        assert_eq!(late, 0, "{how}");
    }
}

/// Every later call is refused too, and sends nothing, until the phone itself says that it is unlocked.
#[test]
fn nothing_wakes_it_and_nothing_goes_on_by_itself() {
    let r = rig_with(Config::default(), observer::Config { nudge: ms(200), ..quick() });
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    r.sim.ui(|u| u.sleep());
    std::thread::sleep(AT_ONCE);
    let n = sent(&r);
    for a in [json!({ "do": "home" }), json!({ "do": "tap", "at": [295, 640] }), json!({ "do": "key", "keys": "return" }), json!({ "do": "swipe", "direction": "up" }), json!({ "do": "type", "text": "1" }), json!({ "do": "open_app", "name": "Notes" })] {
        let e = match r.call(proto::wire::Call::Batch(serde_json::from_value(json!({ "actions": [a.clone()] })).unwrap())) {
            Err(e) => e,
            Ok(v) => serde_json::from_value::<proto::BatchResult>(v.body).unwrap().failed.unwrap_or_else(|| panic!("{a}")).error,
        };
        assert_eq!(e.code, Code::PhoneLocked, "{a}: {e:?}");
    }
    std::thread::sleep(ms(1000));
    assert_eq!((sent(&r) - n, r.sim.ui(|u| u.display_on)), (0, false));
    // on again: still nothing until the agent acts
    r.sim.ui(|u| u.unlock());
    std::thread::sleep(ms(100));
    let before = r.sim.inputs() - r.sim.nudges();
    std::thread::sleep(ms(1500));
    assert_eq!(r.sim.inputs() - r.sim.nudges(), before, "something went on by itself");
    r.good(json!([{ "do": "tap", "text": "General" }]));
}

/// The recording ends by itself, says why, and nothing starts it again.
#[test]
fn a_recording_ends_with_the_display() {
    use proto::RecordCmd;
    use proto::wire::Call;
    for (tells, no_passcode, how) in ways() {
        let r = rig();
        r.sim.ui(|u| (u.tells, u.no_passcode) = (tells, no_passcode));
        r.good(json!([{ "do": "open_app", "name": "Settings" }]));
        r.call(Call::Record { phone: None, cmd: RecordCmd::Start { to: r"C:\never-written.mp4".into(), audio: false, seconds: None, frames: None } }).unwrap();
        // no call is running
        r.sim.ui(|u| u.sleep());
        std::thread::sleep(ms(1500));
        r.sim.ui(|u| u.unlock());
        std::thread::sleep(ms(1000));
        let s = r.call(Call::Record { phone: None, cmd: RecordCmd::Stop }).unwrap().body;
        assert!(s["note"].as_str().is_some_and(|n| n.contains("was locked or its display went off")), "{how}: {s}");
    }
}

/// A phone that is off before the first call: nothing is sent, and nothing of its screen comes out.
#[test]
fn a_phone_that_was_off_from_the_start_stays_off() {
    for (tells, _, how) in ways() {
        let r = rig();
        // a phone without a passcode never says that it is locked, and without a picture nobody can tell
        r.sim.ui(|u| {
            u.tells = tells;
            u.sleep();
        });
        let n = sent(&r);
        let e = match r.call(proto::wire::Call::Batch(serde_json::from_value(json!({ "actions": [{ "do": "home" }] })).unwrap())) {
            Err(e) => e,
            Ok(v) => serde_json::from_value::<proto::BatchResult>(v.body).unwrap().failed.unwrap_or_else(|| panic!("{how}")).error,
        };
        assert_eq!((e.code, sent(&r) - n, r.sim.ui(|u| u.display_on)), (Code::PhoneLocked, 0, false), "{how}");
    }
}

/// No answer is no proof, whatever its picture shows: a lock screen can be read as such only in some languages.
#[test]
fn a_phone_that_cannot_be_asked_gets_nothing() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    r.sim.ui(|u| u.says_locked = Some(None));
    // for a moment that is nothing: it leaves USB when capture starts
    std::thread::sleep(ms(3000));
    let n = sent(&r);
    let e = r.call(proto::wire::Call::Batch(serde_json::from_value(json!({ "actions": [{ "do": "home" }] })).unwrap())).unwrap_err();
    assert!(e.code == Code::LockUnknown && e.retryable, "{e:?}");
    std::thread::sleep(ms(700));
    assert_eq!(sent(&r), n);
}

/// Off and on within a batch, too short for a question to see it. The notice does.
#[test]
fn a_short_lock_ends_the_batch_too() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    let sim = r.sim.clone();
    let t = std::thread::spawn(move || {
        std::thread::sleep(ms(700));
        sim.ui(|u| u.sleep());
        std::thread::sleep(ms(20));
        sim.ui(|u| u.unlock());
    });
    let (b, _) = r.batch(json!([{ "do": "wait", "ms": 3000 }, { "do": "tap", "text": "General" }]));
    t.join().unwrap();
    stopped(&b, "off and on");
    assert_eq!(b.completed, 0);
}

/// No client holds the phone any more, but its task goes on: an agent thinks, or asks its user.
#[test]
fn it_stays_on_until_it_is_handed_back() {
    let cfg = || observer::Config { nudge: ms(300), lease: ms(500), forgotten: ms(9000), ..quick() };
    let phone = || Config { auto_lock: Some(ms(1500)), ..Default::default() };
    let r = rig_with(phone(), cfg());
    r.good(json!([{ "do": "home" }]));
    std::thread::sleep(ms(5000));
    assert!(!r.sim.ui(|u| u.locked()), "it locked while the agent was thinking");
    r.good(json!([{ "do": "done" }]));
    let n = r.sim.nudges();
    std::thread::sleep(ms(2500));
    assert!(r.sim.ui(|u| u.locked()), "it was handed back");
    assert_eq!(r.sim.nudges(), n);
    // a client that is gone, paused control, and an agent that forgot
    for how in ["gone", "paused", "forgot"] {
        let r = rig_with(phone(), cfg());
        r.good(json!([{ "do": "home" }]));
        match how {
            "gone" => pipe::Service::client_gone(&*r.obs, &r.me),
            "paused" => pipe::Service::paused(&*r.obs, true),
            _ => std::thread::sleep(ms(9000)),
        }
        let t = Instant::now();
        while !r.sim.ui(|u| u.locked()) && t.elapsed() < ms(4000) {
            std::thread::sleep(ms(20));
        }
        assert!(r.sim.ui(|u| u.locked()), "{how}: still kept awake");
    }
}

/// Kept awake for an agent that thinks, until one of these: not a single movement of the pointer after it.
#[test]
fn nothing_keeps_it_awake_against_the_user() {
    std::thread::scope(|s| {
        for how in ["paused", "off"] {
            s.spawn(move || {
                let r = rig_with(Config::default(), observer::Config { nudge: ms(300), ..quick() });
                r.good(json!([{ "do": "open_app", "name": "Settings" }]));
                r.screen(json!({ "force": true })).unwrap();
                // long enough that nothing counts as ours any more
                std::thread::sleep(ms(6300));
                r.screen(json!({ "force": true })).unwrap();
                let n = r.sim.nudges();
                std::thread::sleep(ms(1500));
                assert!(r.sim.nudges() > n, "{how}: it wasn't kept awake before, so this shows nothing");
                match how {
                    "paused" => pipe::Service::paused(&*r.obs, true),
                    _ => r.sim.ui(|u| u.sleep()),
                }
                std::thread::sleep(ms(600));
                let n = r.sim.nudges();
                std::thread::sleep(ms(2000));
                assert_eq!(r.sim.nudges(), n, "{how}");
            });
        }
    });
}

/// Face ID has unlocked it, and nobody has swiped up yet: the phone says "unlocked", and the messages stand there in full.
#[test]
fn the_lock_screen_of_an_unlocked_phone_is_private_too() {
    for (seen_before, no_passcode) in [(true, false), (true, true), (false, false)] {
        let r = rig();
        let what = format!("known before: {seen_before}, no passcode: {no_passcode}");
        if seen_before {
            r.good(json!([{ "do": "open_app", "name": "Settings" }]));
        }
        r.sim.ui(|u| {
            u.no_passcode = no_passcode;
            u.lock_note = Some("Mom: the code is 4711".into());
            u.sleep();
        });
        std::thread::sleep(ms(500));
        r.sim.ui(|u| (u.display_on, u.says_locked) = (true, Some(Some(false))));
        let n = sent(&r);
        for _ in 0..3 {
            std::thread::sleep(ms(900));
            for a in [json!({ "do": "wait", "ms": 50 }), json!({ "do": "tap", "at": [295, 640] }), json!({ "do": "home" })] {
                let e = r.call(proto::wire::Call::Batch(serde_json::from_value(json!({ "actions": [a.clone()] })).unwrap())).map(|a| a.body).unwrap_err();
                assert!(e.code == Code::PhoneLocked && !format!("{e:?}").contains("4711"), "{what}, {a}: {e:?}");
            }
            for look in [json!({}), json!({ "detail": "text" })] {
                assert_eq!(r.screen(look).map(|v| v.1.body).unwrap_err().code, Code::PhoneLocked, "{what}");
            }
        }
        assert_eq!(sent(&r), n, "{what}");
        // swiped up, back in what was open
        r.sim.ui(|u| {
            u.says_locked = None;
            u.unlock();
        });
        std::thread::sleep(ms(1500));
        if seen_before {
            r.good(json!([{ "do": "tap", "text": "General" }]));
        }
    }
}

/// The phone tells of its unlock when the last picture of that is over, and then its screen stands still. No other picture comes,
/// so waiting for one would call it locked for good.
#[test]
fn late_news_of_an_unlock_is_no_new_lock() {
    std::thread::scope(|s| {
        for late in [0.0, 0.4, 1.0, 2.5] {
            s.spawn(move || {
                let r = rig();
                r.good(json!([{ "do": "open_app", "name": "Settings" }]));
                r.sim.ui(|u| {
                    u.tells = Some(late);
                    u.lock();
                });
                std::thread::sleep(ms((late * 1000.0) as u64 + 1000));
                assert_eq!(r.screen(json!({})).map(|v| v.1.body).unwrap_err().code, Code::PhoneLocked, "{late} s late");
                r.sim.ui(|u| u.unlock());
                std::thread::sleep(ms((late * 1000.0) as u64 + 2000));
                r.good(json!([{ "do": "tap", "text": "General" }]));
            });
        }
    });
}

/// The thread that asks about the lock has seen only the app before this one when the phone is locked. Unlocked again, the app of
/// the last call is there, and that is proof enough.
#[test]
fn the_screen_of_the_last_call_is_known_after_an_unlock() {
    for look in [false, true] {
        let r = rig();
        r.good(json!([{ "do": "open_app", "name": "Mail" }]));
        std::thread::sleep(ms(600));
        r.sim.ui(|u| u.behind = true);
        r.good(json!([{ "do": "open_app", "name": "Settings" }]));
        if look {
            r.screen(json!({ "force": true })).unwrap();
        }
        r.sim.ui(|u| {
            u.behind = false;
            u.lock();
        });
        std::thread::sleep(ms(1200));
        assert_eq!(r.screen(json!({})).map(|v| v.1.body).unwrap_err().code, Code::PhoneLocked);
        r.sim.ui(|u| u.unlock());
        std::thread::sleep(ms(2000));
        r.good(json!([{ "do": "tap", "text": "General" }]));
    }
}

/// Gives its phone back: whoever still held it would keep its last pictures as well.
#[test]
fn nothing_holds_a_phone_that_nobody_needs_any_more() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    r.screen(json!({ "force": true })).unwrap();
    let eyes = Arc::downgrade(&phone::Eyes::latest(&r.sim).unwrap());
    drop(r);
    let end = Instant::now() + Duration::from_secs(20);
    while eyes.strong_count() > 0 && Instant::now() < end {
        std::thread::sleep(ms(50));
    }
    assert_eq!(eyes.strong_count(), 0, "somebody still holds the last picture");
}

/// The question about the lock never comes back, with and without notices. Every call ends by itself, says that the phone gives no
/// answer, and has nothing of the screen. Once an answer comes, all goes on.
#[test]
fn a_question_that_never_comes_back_ends_every_call() {
    std::thread::scope(|s| {
        for tells in [Some(0.0), None] {
            s.spawn(move || {
                let r = rig();
                r.sim.ui(|u| u.tells = tells);
                r.good(json!([{ "do": "open_app", "name": "Settings" }]));
                r.sim.ui(|u| u.hangs = true);
                let n = sent(&r);
                for a in [json!({ "do": "wait", "ms": 50 }), json!({ "do": "tap", "at": [295, 640] })] {
                    let t = Instant::now();
                    match r.call(proto::wire::Call::Batch(serde_json::from_value(json!({ "actions": [a.clone()] })).unwrap())) {
                        Err(e) => assert_eq!(e.code, Code::LockUnknown, "{tells:?} {a}: {e:?}"),
                        Ok(v) => assert!(v.images.is_empty() && v.body["ok"] == false && !v.body.to_string().contains("Bluetooth"), "{tells:?} {a}: {}", v.body),
                    }
                    assert!(t.elapsed() < Duration::from_secs(12), "{tells:?} {a}: {:?}", t.elapsed());
                }
                for look in [json!({}), json!({ "detail": "text" })] {
                    let t = Instant::now();
                    assert_eq!(r.screen(look.clone()).map(|v| v.1.body).unwrap_err().code, Code::LockUnknown, "{tells:?} {look}");
                    assert!(t.elapsed() < Duration::from_secs(12), "{tells:?} {look}: {:?}", t.elapsed());
                }
                assert_eq!(sent(&r), n, "{tells:?}: something was sent");
                r.sim.ui(|u| u.hangs = false);
                std::thread::sleep(ms(2500));
                r.good(json!([{ "do": "tap", "text": "General" }]));
            });
        }
    });
}

/// The last picture stands still while the display goes off, and the phone has no passcode, so it says `unlocked`: that picture
/// is no sign that the display is on, however long ago the news came.
#[test]
fn a_picture_from_before_the_display_went_off_never_counts() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    r.sim.fault(testkit::Fault::Freeze);
    r.sim.ui(|u| {
        u.no_passcode = true;
        u.sleep();
    });
    let n = sent(&r);
    for _ in 0..3 {
        std::thread::sleep(ms(1500));
        let e = r.call(proto::wire::Call::Batch(serde_json::from_value(json!({ "actions": [{ "do": "home" }] })).unwrap())).map(|a| a.body).unwrap_err();
        assert_eq!(e.code, Code::PhoneLocked, "{e:?}");
    }
    assert_eq!(sent(&r), n, "it was woken");
}

/// The news of a lock comes a moment after the picture of it. What was read from that goes nowhere either.
#[test]
fn what_was_read_before_the_news_is_not_given() {
    for (after, late) in [(150, 0.3), (400, 0.3), (700, 0.2), (1000, 0.25)] {
        let r = rig();
        r.good(json!([{ "do": "open_app", "name": "Settings" }]));
        r.sim.ui(|u| (u.tells, u.lock_note) = (Some(late), Some("Mom: the code is 4711".into())));
        let sim = r.sim.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(ms(after));
            sim.ui(|u| u.lock());
        });
        let (b, a) = r.batch(json!([{ "do": "read", "max": 6 }]));
        t.join().unwrap();
        let s = a.body.to_string();
        assert!(b.failed.is_some() && b.reads.is_empty() && !s.contains("Mom") && !s.contains("4711"), "{after} ms, news {late} s late: {s}");
        assert!(a.images.is_empty());
    }
}

/// Refused, it would be tried again and again.
#[test]
fn done_alone_always_works() {
    let r = rig();
    r.good(json!([{ "do": "home" }]));
    r.sim.ui(|u| u.sleep());
    std::thread::sleep(ms(400));
    let n = sent(&r);
    r.good(json!([{ "do": "done" }]));
    pipe::Service::paused(&*r.obs, true);
    r.good(json!([{ "do": "done" }]));
    assert_eq!(sent(&r), n);
}

#[test]
fn done_comes_last() {
    let r = rig();
    let e = r.call(proto::wire::Call::Batch(serde_json::from_value(json!({ "actions": [{ "do": "done" }, { "do": "home" }] })).unwrap())).unwrap_err();
    assert!(e.code == Code::BadRequest && e.detail.contains("comes last"), "{e:?}");
}

/// Two threads watch whether the phone is open. They held each other, and with that every picture of a phone that nobody used any more.
#[test]
fn nothing_is_kept_of_a_phone_that_is_gone() {
    for (tells, _, how) in ways() {
        let r = rig();
        r.sim.ui(|u| u.tells = tells);
        r.screen(json!({ "force": true })).unwrap();
        let picture = Arc::downgrade(&phone::Eyes::latest(&r.sim).unwrap());
        assert!(picture.strong_count() > 0, "{how}");
        drop(r);
        assert!(eventually(|| picture.strong_count() == 0), "{how}: still held {} times", picture.strong_count());
    }
}
