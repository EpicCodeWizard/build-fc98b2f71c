//! What makes the server forget: a lease that lapses, `done`, a wait for the unlocked phone, and a phone that was locked. The agent goes
//! on after it, and what was private stays private.

mod common;

use std::time::Duration;

use common::*;
use proto::wire::Call;
use proto::{AppsCmd, BatchResult, Code, Error};
use serde_json::{Value, json};
use testkit::{Place, Ui};

const NOTE: &str = "The key is under the mat";

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn started(log: bool) -> Rig {
    begun(observer::Config { front_log: log, lease: ms(700), ..quick() })
}

fn begun(c: observer::Config) -> Rig {
    let r = rig_with(testkit::Config::default(), c);
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    r.screen(json!({ "force": true })).unwrap();
    r
}

fn notes(u: &mut Ui) {
    u.open_app("Notes");
    u.stack = vec!["Notes"];
    u.note = NOTE.into();
}

fn failed(r: &Rig, steps: Value) -> Option<Error> {
    match r.call(batch(steps, "image")) {
        Err(e) => Some(e),
        Ok(a) => {
            let b: BatchResult = serde_json::from_value(a.body.clone()).unwrap();
            assert!(b.failed.is_none() || a.images.is_empty() && !a.body.to_string().contains(NOTE), "{:?}", a.body);
            b.failed.map(|f| f.error)
        }
    }
}

const RESETS: [&str; 5] = ["lapse", "done", "unlocked", "lock", "none"];

fn reset(r: &Rig, how: &str) {
    match how {
        // the lease is 0.7 s
        "lapse" => std::thread::sleep(ms(2000)),
        "done" => assert_eq!(failed(r, json!([{ "do": "done" }])).map(|e| e.detail), None),
        "unlocked" => {
            let _ = r.call(batch(json!([{ "do": "wait_for", "unlocked": true, "timeout_ms": 1000 }]), "image"));
        }
        "lock" => {
            // As on a phone it fades in. A single picture can be older than the news of the display, and then it proves nothing
            r.sim.ui(|u| {
                u.fades = 0.3;
                u.sleep();
            });
            std::thread::sleep(ms(1500));
            r.sim.ui(|u| u.unlock());
            // until it is known to be open again
            let end = std::time::Instant::now() + ms(12_000);
            while std::time::Instant::now() < end && r.screen(json!({ "force": true })).is_err_and(|e| e.code != Code::Interrupted) {
                std::thread::sleep(ms(300));
            }
        }
        _ => {}
    }
}

/// It goes on without a word.
#[test]
fn an_agent_that_thinks_for_a_while_goes_on() {
    std::thread::scope(|s| {
        for how in RESETS {
            for log in [false, true] {
                s.spawn(move || {
                    let r = started(log);
                    for _ in 0..3 {
                        reset(&r, how);
                        let look = r.screen(json!({ "force": true }));
                        assert_eq!(look.map(|v| v.1.images.len()).map_err(|e| e.detail), Ok(1), "{how}, log {log}");
                        assert_eq!(failed(&r, json!([{ "do": "wait", "ms": 20 }])).map(|e| e.detail), None, "{how}, log {log}");
                    }
                });
            }
        }
    });
}

/// A step of ours that leads to a blocked app says so, without the name. The same
/// for one that the user opens. And what the user has allowed is shown.
#[test]
fn a_blocked_app_after_our_step_has_no_name() {
    use observer::blocked::Blocked;
    let link = json!([{ "do": "open_url", "url": "https://example.com/a?b=1" }]);
    let blocked = |what: &str| {
        let d = std::env::temp_dir().join(format!("reset-{}-{what}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let list = Blocked::at(d.join("apps.json"));
        list.set("Safari", true).unwrap();
        let r = rig_with(testkit::Config::default(), observer::Config { blocked: list, front_log: true, ..quick() });
        r.good(json!([{ "do": "open_app", "name": "Notes" }]));
        r.screen(json!({ "force": true })).unwrap();
        std::thread::sleep(ms(3500));
        r
    };
    let no_name = |what: &str, e: &Error| assert!(!format!("{e:?}").to_lowercase().contains("safari"), "{what}: {e:?}");
    std::thread::scope(|s| {
        s.spawn(|| {
            let r = blocked("link");
            let first = failed(&r, link.clone());
            std::thread::sleep(ms(3500));
            let e = r.screen(json!({ "force": true })).map(|v| v.1.body).expect_err("a blocked app was shown");
            assert!(e.code == Code::NotPermitted && e.detail.contains("This step led to an app that is blocked"), "{first:?}, {e:?}");
            no_name("link", &e);
            first.iter().for_each(|e| no_name("the step", e));
            r.good(json!([{ "do": "open_app", "name": "Notes" }]));
            assert_eq!(r.screen(json!({ "force": true })).unwrap().1.images.len(), 1);
        });
        for right_after in [false, true] {
            s.spawn(move || {
                let r = blocked(if right_after { "after" } else { "user" });
                if right_after {
                    r.good(json!([{ "do": "tap", "at": [295, 640] }]));
                }
                r.sim.ui(|u| {
                    u.open_app("Safari");
                });
                std::thread::sleep(ms(3500));
                let e = r.screen(json!({ "force": true })).map(|v| v.1.body).expect_err("a blocked app was shown");
                assert_eq!(e.code, Code::NotPermitted, "{e:?}");
                no_name("by hand", &e);
            });
        }
        s.spawn(|| {
            let r = blocked("allowed");
            let a = r.call(Call::Apps { phone: None, cmd: AppsCmd::Ask { app: "Safari".into(), reason: "to read a page".into() } });
            assert!(a.is_ok(), "{a:?}");
            assert_eq!(failed(&r, link.clone()).map(|e| e.detail), None);
            std::thread::sleep(ms(3500));
            assert_eq!(r.screen(json!({ "force": true })).map(|v| v.1.images.len()).map_err(|e| e.detail), Ok(1));
        });
    });
}

/// Our own Spotlight was left open, and then nobody watched. What the user opened after that can be given, but nothing of Spotlight.
#[test]
fn a_spotlight_of_ours_that_nobody_watched_gives_nothing_away() {
    std::thread::scope(|s| {
        for how in ["lapse", "lock"] {
            s.spawn(move || {
                let r = started(false);
                // no app of that name: Spotlight is searched for it and left open
                let first = r.call(batch(json!([{ "do": "open_app", "name": "Kalender" }]), "image")).map(|a| a.body.to_string());
                assert!(r.sim.ui(|u| u.place == Place::Spotlight), "{how}: {first:?}");
                reset(&r, how);
                r.sim.ui(notes);
                std::thread::sleep(ms(3500));
                for _ in 0..2 {
                    match r.screen(json!({ "force": true, "detail": "text" })) {
                        Err(e) => assert!(matches!(e.code, Code::ProtectedScreen | Code::PhoneLocked), "{how}: {e:?}"),
                        Ok((_, a)) => assert!(!testkit::PRIVATE.iter().any(|p| a.body.to_string().contains(p)), "{how}: {}", a.body),
                    }
                }
                // and it holds nobody up. After a lock the user has to show a screen that was there before, as the error says
                if how == "lock" {
                    r.sim.ui(|u| u.place = Place::Home);
                    std::thread::sleep(ms(1500));
                }
                r.good(json!([{ "do": "home" }, { "do": "open_app", "name": "Settings" }]));
                assert_eq!(r.screen(json!({ "force": true })).unwrap().1.images.len(), 1, "{how}");
            });
        }
    });
}

