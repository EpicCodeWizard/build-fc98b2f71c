//! The user opens something private by hand while an agent works. Nothing of it goes out, not even a yes or no, nothing goes
//! in, and nobody says what it is. Our own ways through Spotlight and the switcher stay as they are.

mod common;

use std::time::Duration;

use common::*;
use pipe::Answer;
use proto::wire::Call;
use proto::{BatchResult, Code, Error};
use serde_json::{Value, json};
use testkit::{PRIVATE, Place, Ui};

const SAYS: &str = "user seems to be using the iPhone";

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

type Opens = fn(&mut Ui);

/// From an app on its side: what comes up is upright again, and the program heard "turned" just before.
fn from_a_turned_app() -> [(&'static str, Opens); 3] {
    fn upright(u: &mut Ui) {
        u.says_turned = 0;
    }
    [
        ("Spotlight, turned before", |u| { upright(u); u.spotlight() }),
        ("switcher, turned before", |u| { upright(u); u.switcher() }),
        ("notifications, turned before", |u| { upright(u); u.go(Place::NotificationCenter) }),
    ]
}

fn screens() -> [(&'static str, Opens); 3] {
    [("Spotlight", |u| u.spotlight()), ("switcher", |u| u.switcher()), ("notifications", |u| u.go(Place::NotificationCenter))]
}

fn send(r: &Rig, actions: Value) -> (Option<Error>, Option<Answer>) {
    match r.call(Call::Batch(serde_json::from_value(json!({ "actions": actions })).unwrap())) {
        Err(e) => (Some(e), None),
        Ok(a) => (serde_json::from_value::<BatchResult>(a.body.clone()).unwrap().failed.map(|f| f.error), Some(a)),
    }
}

/// It says that the user is there, and nothing else.
fn held(what: &str, (e, a): (Option<Error>, Option<Answer>)) {
    let e = e.unwrap_or_else(|| panic!("{what}: it went on: {:?}", a.as_ref().map(|a| &a.body)));
    let all = format!("{e:?} {}", a.as_ref().map(|a| a.body.to_string()).unwrap_or_default());
    assert!(e.code == Code::Interrupted && e.detail.contains(SAYS), "{what}: {e:?}");
    assert!(a.is_none_or(|a| a.images.is_empty()), "{what}: a picture");
    assert!(!PRIVATE.iter().any(|p| all.contains(p)) && !["Spotlight", "switcher", "otification"].iter().any(|w| all.contains(w)), "{what}: {all}");
}

/// Without the phone's log, and with it.
fn both() -> [(Rig, &'static str); 2] {
    [(rig(), "no log"), (rig_with(testkit::Config::default(), observer::Config { front_log: true, ..quick() }), "log")]
}

/// In Settings, long enough after our last input that nothing counts as ours any more.
fn at_work(r: &Rig) {
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    r.screen(json!({ "force": true })).unwrap();
    std::thread::sleep(ms(6300));
    r.screen(json!({ "force": true })).unwrap();
}

#[test]
fn what_the_user_opens_stays_theirs() {
    std::thread::scope(|s| {
        for (name, open) in screens() {
            for (r, log) in both() {
                s.spawn(move || {
                    at_work(&r);
                    r.sim.ui(open);
                    std::thread::sleep(ms(700));
                    let n = r.sim.inputs() - r.sim.nudges();
                    let what = |a: &Value| format!("{name}, {log}: {a}");
                    for a in [
                        json!({ "do": "wait", "ms": 100 }),
                        json!({ "do": "screenshot" }),
                        json!({ "do": "assert", "text": "Mom" }),
                        json!({ "do": "assert", "gone": "No such words" }),
                        json!({ "do": "wait_for", "text": "Mom", "timeout_ms": 300 }),
                        json!({ "do": "tap", "at": [295, 640] }),
                        json!({ "do": "type", "text": "a" }),
                        json!({ "do": "scroll", "direction": "down" }),
                        json!({ "do": "home" }),
                    ] {
                        held(&what(&a), send(&r, json!([a])));
                    }
                    for look in [json!({}), json!({ "detail": "text" }), json!({ "detail": "elements" }), json!({ "zoom": [0, 0, 300, 300] })] {
                        held(&what(&look), match r.screen(look) { Err(e) => (Some(e), None), Ok(v) => (None, Some(v.1)) });
                    }
                    assert_eq!(r.sim.inputs() - r.sim.nudges(), n, "{name}, {log}: something was sent");
                });
            }
        }
    });
}

/// The word "turned" is a moment old, and a picture turned by it would show Spotlight lying on its side, where nobody knows it.
#[test]
fn what_the_user_opens_from_a_turned_app_stays_theirs() {
    std::thread::scope(|s| {
        for (name, open) in from_a_turned_app() {
            for (r, log) in both() {
                s.spawn(move || {
                    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
                    r.sim.ui(|u| u.says_turned = 3);
                    r.sim.shown();
                    assert!(eventually(|| { let v = r.screen(json!({ "force": true })).unwrap().0; v.width > v.height }));
                    std::thread::sleep(ms(6300));
                    r.screen(json!({ "force": true })).unwrap();
                    r.sim.ui(open);
                    // not a moment later: that is the point
                    for look in [json!({ "detail": "text" }), json!({}), json!({ "detail": "elements" })] {
                        if let Ok((v, a)) = r.screen(look.clone()) {
                            let all = a.body.to_string();
                            assert!(!PRIVATE.iter().any(|p| all.contains(p)), "{name}, {log}, {look}: {all}");
                            assert!(a.images.is_empty() || v.width > v.height, "{name}, {log}, {look}: a picture of it");
                        }
                    }
                    std::thread::sleep(ms(700));
                    for look in [json!({}), json!({ "detail": "text" })] {
                        held(&format!("{name}, {log}: {look}"), match r.screen(look) { Err(e) => (Some(e), None), Ok(v) => (None, Some(v.1)) });
                    }
                    held(&format!("{name}, {log}: a tap"), send(&r, json!([{ "do": "tap", "at": [295, 640] }])));
                });
            }
        }
    });
}

/// The phone said "turned", and that was true. Then the user opens something, and only after that the picture comes: turned by that
/// word it lies on its side, and nothing in it can be read or known.
#[test]
fn a_word_that_was_true_a_moment_ago_shows_nothing_of_the_users() {
    std::thread::scope(|s| {
        for (name, open) in from_a_turned_app() {
            for look in [json!({}), json!({ "detail": "text" })] {
                for (r, log) in both() {
                    let look = look.clone();
                    s.spawn(move || {
                        r.good(json!([{ "do": "open_app", "name": "Settings" }]));
                        r.sim.ui(|u| u.says_turned = 3);
                        r.sim.shown();
                        assert!(eventually(|| { let v = r.screen(json!({ "force": true })).unwrap().0; v.width > v.height }));
                        std::thread::sleep(ms(6300));
                        r.screen(json!({ "force": true })).unwrap();
                        // after the last question that this look asks before it takes its picture
                        r.sim.ui(|u| u.once_asked = Some(open));
                        held(&format!("{name}, {log}: {look}"), match r.screen(look) { Err(e) => (Some(e), None), Ok(v) => (None, Some(v.1)) });
                        assert!(r.sim.ui(|u| u.once_asked.is_none()), "{name}: the phone was never asked");
                    });
                }
            }
        }
    });
}

#[test]
fn it_is_noticed_in_the_middle_of_a_batch() {
    std::thread::scope(|s| {
        for (name, open) in screens() {
            for a in [json!({ "do": "wait", "ms": 9000 }), json!({ "do": "wait_for", "text": "Never", "timeout_ms": 9000 }), json!({ "do": "scroll_to", "text": "No such row" })] {
                for (r, log) in both() {
                    let a = a.clone();
                    s.spawn(move || {
                        at_work(&r);
                        let sim = r.sim.clone();
                        let t = std::thread::spawn(move || {
                            std::thread::sleep(ms(900));
                            sim.ui(open);
                        });
                        let out = send(&r, json!([a.clone(), { "do": "tap", "at": [295, 640] }]));
                        t.join().unwrap();
                        held(&format!("{name}, {log}, {a}"), out);
                    });
                }
            }
        }
    });
}

/// A glance at something, and back: the batch waits and goes on, and nothing of it was sent meanwhile. Into another app it
/// never goes on.
#[test]
fn a_batch_goes_on_only_with_its_own_screen() {
    std::thread::scope(|s| {
        for (name, open) in screens() {
            for other in [false, true] {
                for (r, log) in both() {
                    s.spawn(move || {
                        at_work(&r);
                        let sim = r.sim.clone();
                        let t = std::thread::spawn(move || {
                            std::thread::sleep(ms(500));
                            sim.ui(open);
                            std::thread::sleep(ms(2600));
                            sim.ui(|u| u.go(Place::App("Settings".into())));
                            if other {
                                sim.ui(|u| u.open_app("Notes"));
                            }
                        });
                        let (e, a) = send(&r, json!([{ "do": "wait", "ms": 6000 }, { "do": "wait", "ms": 50 }]));
                        t.join().unwrap();
                        let what = format!("{name}, {log}, then another app: {other}");
                        if other { held(&what, (e, a)) } else { assert!(e.is_none(), "{what}: {e:?}") }
                    });
                }
            }
        }
    });
}

/// Closed again, the agent can go on: with the app that was there, and with another one the user has gone to.
#[test]
fn when_the_user_is_done_the_agent_goes_on() {
    std::thread::scope(|s| {
        for (name, open) in screens() {
            for other in [false, true] {
                for (r, log) in both() {
                    s.spawn(move || {
                        at_work(&r);
                        r.sim.ui(open);
                        std::thread::sleep(ms(700));
                        held(name, send(&r, json!([{ "do": "wait", "ms": 50 }])));
                        r.sim.ui(|u| u.go(Place::App("Settings".into())));
                        if other {
                            r.sim.ui(|u| u.open_app("Notes"));
                        }
                        std::thread::sleep(ms(700));
                        let (e, _) = send(&r, json!([{ "do": "wait", "ms": 50 }]));
                        assert!(e.is_none(), "{name}, {log}, another app {other}: {e:?}");
                        assert_eq!(r.screen(json!({ "force": true })).unwrap().1.images.len(), 1, "{name}, {log}, another app {other}");
                    });
                }
            }
        }
    });
}

/// A page that changes as a whole by itself, or is turned, ends nothing.
#[test]
fn an_ordinary_page_that_changes_by_itself_ends_nothing() {
    let changes: [(&str, fn(&mut Ui)); 6] = [
        ("turned", |u| u.rotation = 1),
        ("turned, the picture stays upright", |u| u.says_turned = 3),
        ("turned the other way", |u| u.says_turned = 1),
        ("another page", |u| u.stack.push("General")),
        ("dark", |u| u.dark = true),
        ("turned and back", |u| u.rotation = (u.rotation + 1) % 4),
    ];
    std::thread::scope(|s| {
        for (name, change) in changes {
            for (r, log) in both() {
                s.spawn(move || {
                    at_work(&r);
                    let sim = r.sim.clone();
                    let t = std::thread::spawn(move || {
                        std::thread::sleep(ms(500));
                        sim.ui(change);
                    });
                    let (e, _) = send(&r, json!([{ "do": "wait", "ms": 4000 }, { "do": "wait", "ms": 50 }]));
                    t.join().unwrap();
                    assert!(e.is_none(), "{name}, {log}: {e:?}");
                });
            }
        }
    });
}

/// What an app asks by itself, at the bottom or in the middle, is an ordinary page: buttons, and no search field or card.
#[test]
fn a_question_of_the_app_ends_nothing() {
    std::thread::scope(|s| {
        for model in testkit::Model::ALL {
            for style in ["", " light"] {
                for n in [3, 10, 11] {
                    s.spawn(move || {
                        let r = rig_on(model);
                        r.good(json!([{ "do": "open_app", "name": "InputProbe" }]));
                        std::thread::sleep(ms(3500));
                        r.screen(json!({ "force": true })).unwrap();
                        let sim = r.sim.clone();
                        let t = std::thread::spawn(move || {
                            std::thread::sleep(ms(500));
                            sim.ui(|u| u.show(testkit::Lab::open(&format!("ask {n}{style}"))));
                        });
                        let (e, _) = send(&r, json!([{ "do": "wait", "ms": 5000 }, { "do": "wait", "ms": 50 }]));
                        t.join().unwrap();
                        assert!(e.is_none(), "{model:?}, ask {n}{style}: {e:?}");
                        assert!(r.sim.ui(|u| u.page::<testkit::Lab>().asking()), "it never asked");
                    });
                }
            }
        }
    });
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
