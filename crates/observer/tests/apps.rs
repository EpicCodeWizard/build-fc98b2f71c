//! Opening, restarting and quitting apps, and what each of them claims: with the phone's word for it, and without.

mod common;

use std::time::Duration;

use common::*;
use proto::*;
use serde_json::json;
use testkit::{Model, PRIVATE, Place, Ui};

/// The user agreed to one line of the phone's log.
fn logged(model: Model) -> Rig {
    rig_with(testkit::Config { model, ..Default::default() }, observer::Config { front_log: true, ..quick() })
}

/// Everything that came back, as text.
fn told(b: &BatchResult) -> String {
    serde_json::to_string(b).unwrap()
}

fn open(name: &str) -> serde_json::Value {
    json!([{ "do": "open_app", "name": name }])
}

fn close(name: &str) -> serde_json::Value {
    json!([{ "do": "close_app", "name": name }])
}

/// The first action opens the stream, which nobody waits for.
fn warm(r: &Rig) {
    r.good(open("Settings"));
    r.good(open("Settings"));
}

fn has(b: &BatchResult, what: &str) -> bool {
    b.notes.iter().any(|n| n.contains(what))
}

#[test]
fn the_phones_word_proves_which_app_opened() {
    let r = logged(Model::PLUS);
    warm(&r);
    let b = r.good(open("Notes"));
    assert!(b.notes.is_empty() && b.front.as_deref() == Some("com.apple.mobilenotes"), "{b:?}");
    // by its id, and in small letters
    let b = r.good(json!([{ "do": "open_app", "name": "com.apple.mobilecal" }]));
    assert_eq!(b.front.as_deref(), Some("com.apple.mobilecal"));
    assert_eq!(r.good(open("notes")).front.as_deref(), Some("com.apple.mobilenotes"));
    let b = r.good(json!([{ "do": "home" }]));
    assert_eq!(b.front, None);
}

/// Developer Mode off, another iOS, or no yes from the user: it works as well, and claims less.
#[test]
fn without_the_log_it_opens_and_says_that_nothing_proves_it() {
    for quiet in [true, false] {
        let r = if quiet { logged(Model::PLUS) } else { rig() };
        r.sim.quiet_front(quiet);
        for app in ["Settings", "Notes", "Calendar", "Notes", "Settings"] {
            let b = r.good(open(app));
            assert!(has(&b, "not proven to be that app") && b.front.is_none(), "{quiet}: {b:?}");
            assert_eq!(r.stack(), [app]);
        }
    }
}

#[test]
fn another_app_under_that_name_is_an_error_and_not_tried_again() {
    let r = logged(Model::PLUS);
    warm(&r);
    r.sim.ui(|u| u.opens_instead = Some("Mail"));
    let (e, _) = r.fails(open("Notes"), 0, Code::TargetNotFound);
    assert!(e.detail.contains("com.apple.mobilemail") && !e.retryable, "{e:?}");
    r.sim.ui(|u| assert_eq!((&u.place, u.starts("Mail"), u.starts("Notes")), (&Place::Home, 1, 0)));
}

#[test]
fn an_app_that_quits_at_its_start_is_not_called_open() {
    let r = logged(Model::PLUS);
    warm(&r);
    r.sim.ui(|u| u.quits = true);
    let (e, _) = r.fails(open("Notes"), 0, Code::TargetNotFound);
    assert!(e.detail.contains("gone again"), "{e:?}");
}

#[test]
fn fresh_starts_another_process_or_says_that_it_did_not() {
    let fresh = || json!([{ "do": "open_app", "name": "Notes", "fresh": true }]);
    let r = logged(Model::PLUS);
    // it doesn't run
    r.good(fresh());
    r.sim.ui(|u| assert!(u.closed.is_empty() && u.starts("Notes") == 1));
    let b = r.good(fresh());
    assert!(has(&b, "started anew"), "{b:?}");
    r.sim.ui(|u| assert_eq!((&u.closed[..], u.starts("Notes"), &u.place), (&["Notes"][..], 2, &Place::App("Notes".into()))));
    // the card springs back: it isn't opened as if it were new
    r.sim.ui(|u| u.sticky = true);
    r.fails(fresh(), 0, Code::TargetNotFound);
    r.sim.ui(|u| assert_eq!((u.starts("Notes"), &u.place), (2, &Place::Home)));
    // without the log it is opened, but not closed for that
    let r = rig();
    r.good(fresh());
    let (e, _) = r.fails(fresh(), 0, Code::NotPermitted);
    assert!(e.detail.contains("needs the cable"), "{e:?}");
    r.sim.ui(|u| assert_eq!((u.closed.len(), u.starts("Notes"), &u.place), (0, 1, &Place::App("Notes".into()))));
    // nothing could prove it, so nothing is sent
    let r = rig();
    r.sim.ui(|u| u.tells_running = false);
    let (e, _) = r.fails(fresh(), 0, Code::NotPermitted);
    assert!(e.detail.contains("Nothing was sent"), "{e:?}");
    assert_eq!(r.sim.inputs(), 0);
}

const MANY: [&str; 7] = ["Notes", "Safari", "Mail", "Bank", "Weather", "Clock", "Buddy"];

fn with(model: Model, recent: &[&'static str]) -> Rig {
    // nothing is closed without it
    let r = logged(model);
    // black from the very first look on, nobody could tell it from a display that is off
    r.screen(json!({ "force": true })).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let v = recent.to_vec();
    r.sim.ui(move |u| {
        u.open_app(v[0]);
        u.recent = v;
    });
    std::thread::sleep(Duration::from_millis(500));
    // the product knows its Home Screen
    r.good(json!([{ "do": "home" }]));
    r
}

#[test]
fn the_named_app_is_quit_and_no_other() {
    for model in [Model::SE, Model::PLUS] {
        std::thread::scope(|s| {
            // names that can't be read, as on the one phone measured. The screen of "Bank" is hidden, so its name has to do
            for (name, faint) in [("Notes", true), ("Clock", true), ("Buddy", false), ("Bank", false)] {
                s.spawn(move || {
                    let r = with(model, &MANY);
                    r.sim.ui(|u| u.faint = faint);
                    let (b, a) = r.batch(close(name));
                    assert!(b.ok && has(&b, "was closed"), "{model:?} {name}: {b:?}");
                    r.sim.ui(|u| {
                        assert_eq!(u.closed, [name], "{model:?} {faint}: exactly one");
                        assert_eq!((u.recent.len(), &u.place), (6, &Place::Home));
                    });
                    // the Home Screen, and no other app's name. The client had its picture before: if nothing differs, the answer says so
                    let v = b.view.as_ref().unwrap_or_else(|| panic!("neither a picture nor why: {b:?}"));
                    assert_eq!(a.images.len(), !v.unchanged as usize, "{model:?} {name}: {b:?}");
                    for other in MANY.iter().filter(|m| **m != name) {
                        assert!(!told(&b).contains(other), "{other}");
                    }
                    assert!(!PRIVATE.iter().any(|p| told(&b).contains(p)));
                });
            }
        });
    }
}

/// The app in front, which is a plain list: alone and among others, as it opened and after a scroll, on every size of phone.
#[test]
fn a_plain_list_in_front_is_quit_on_every_size_of_phone() {
    let wrong = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for model in Model::ALL {
            for others in [false, true] {
                for scrolled in [false, true] {
                    let wrong = &wrong;
                    s.spawn(move || {
                        let r = if others { with(model, &["Settings", "Notes", "Mail"]) } else { logged(model) };
                        r.good(open("Settings"));
                        if scrolled {
                            r.good(json!([{ "do": "scroll", "direction": "down", "amount": 0.2 }, { "do": "scroll", "direction": "up" }]));
                        }
                        let (b, _) = r.batch(close("Settings"));
                        let closed = r.sim.ui(|u| u.closed.clone());
                        if !b.ok || closed != ["Settings"] {
                            wrong.lock().unwrap().push(format!("{model:?}, others {others}, scrolled {scrolled}: closed {closed:?}, {:?}", b.failed));
                        }
                    });
                }
            }
        }
    });
    let wrong = wrong.into_inner().unwrap();
    assert!(wrong.is_empty(), "{} of 12:\n{}", wrong.len(), wrong.join("\n"));
}

/// Two apps that both show a list: the one asked for stands half off the screen at first, and the other looks more like it.
#[test]
fn a_list_like_the_one_beside_it_is_not_taken_for_it() {
    for model in Model::ALL {
        let r = with(model, &["InputProbe", "Settings", "Mail"]);
        r.sim.ui(|u| u.faint = true);
        r.good(json!([{ "do": "open_app", "name": "InputProbe" }]));
        r.sim.ui(|u| u.stack = vec!["InputProbe", "8Nav"]);
        r.good(close("InputProbe"));
        r.sim.ui(|u| assert_eq!(u.closed, ["InputProbe"], "{model:?}"));
    }
}

#[test]
fn an_app_that_does_not_run_needs_nothing() {
    let r = with(Model::PLUS, &MANY);
    let n = r.sim.inputs();
    let b = r.good(close("Photos"));
    assert!(has(&b, "isn't running"), "{b:?}");
    let (e, _) = r.fails(close("Phottos"), 0, Code::TargetNotFound);
    assert_eq!(e.closest, ["Photos"]);
    r.sim.ui(|u| assert!(u.closed.is_empty() && u.recent.len() == 7));
    // at most the pointer went out of the way
    assert!(r.sim.inputs() <= n + 1, "{} after {n}", r.sim.inputs());
}

#[test]
fn the_last_app_closes_the_switcher_too() {
    let r = with(Model::PLUS, &["Notes"]);
    r.good(close("com.apple.mobilenotes"));
    r.sim.ui(|u| assert!(u.recent.is_empty() && u.closed == ["Notes"] && u.place == Place::Home));
}

#[test]
fn a_card_that_springs_back_is_flicked_twice_and_called_open() {
    let r = with(Model::PLUS, &MANY);
    r.sim.ui(|u| (u.sticky, u.faint) = (true, true));
    let (e, _) = r.fails(close("Safari"), 0, Code::TargetNotFound);
    assert!(e.detail.contains("still open"), "{e:?}");
    r.sim.ui(|u| assert!(u.closed.is_empty() && u.place == Place::Home));
}

/// iOS gave the app a new process before the flick, or right after it, and its card came back: that isn't closed.
#[test]
fn a_new_process_alone_is_not_called_closed() {
    for renews in [false, true] {
        let r = with(Model::PLUS, &MANY);
        r.sim.ui(|u| (u.sticky, u.faint, u.renews) = (true, true, Some(renews)));
        let (e, _) = r.fails(close("Safari"), 0, Code::TargetNotFound);
        assert!(e.detail.contains("still open"), "{renews} {e:?}");
        r.sim.ui(|u| assert!(u.closed.is_empty() && u.sprung == 2 && u.place == Place::Home, "{renews} {}", u.sprung));
    }
}

/// Only the phone's process list proves it. A card that is gone does not.
#[test]
fn it_is_not_called_closed_without_the_phones_word() {
    type Make = fn(&mut Ui);
    let odd: [(&str, Make); 2] = [("process is still there", |u| u.lingers = true), ("doesn't say", |u| u.tells_running = false)];
    for (why, make) in odd {
        let r = with(Model::PLUS, &MANY);
        r.sim.ui(|u| {
            u.faint = true;
            make(u);
        });
        let (e, _) = r.fails(close("Safari"), 0, Code::NotConfirmed);
        assert!(e.detail.contains(why) && !e.retryable, "{e:?}");
        r.sim.ui(|u| assert!(u.closed == ["Safari"] && u.place == Place::Home, "once: {:?}", u.closed));
    }
    let r = with(Model::PLUS, &MANY);
    r.sim.ui(|u| u.respawns = true);
    let b = r.good(close("Safari"));
    assert!(has(&b, "again in the background"), "{b:?}");
}

/// Clock opens under the name of Notes, and no name above a card can be read. Its own picture leads to its card.
#[test]
fn what_the_log_does_not_name_is_not_closed() {
    let mut wrong = Vec::new();
    for (log, why) in [("says nothing", "didn't name it"), ("has never named a right one", "didn't name it"), ("named a right one before", "")] {
        let r = with(Model::PLUS, &MANY);
        if log == "named a right one before" {
            r.good(open("Safari"));
        }
        r.sim.quiet_front(log == "says nothing");
        r.sim.ui(|u| (u.faint, u.opens_instead) = (true, Some("Clock")));
        let (b, _) = r.batch(close("Notes"));
        let (closed, place) = r.sim.ui(|u| (u.closed.clone(), u.place.clone()));
        if !closed.is_empty() || place != Place::Home || !b.failed.as_ref().is_some_and(|f| f.error.code == Code::TargetNotFound && f.error.detail.contains(why)) {
            wrong.push(format!("a log that {log}: closed {closed:?}, then {place:?}, {:?}", b.failed));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// No cable, or a phone that doesn't offer its log.
#[test]
fn without_the_log_nothing_is_sent_to_close_an_app() {
    let r = rig();
    r.good(open("Notes"));
    let n = r.sim.inputs() - r.sim.nudges();
    let (b, _) = r.batch(close("Notes"));
    assert!(r.sim.ui(|u| u.closed.is_empty() && u.place == Place::App("Notes".into())), "it was closed, or left: {b:?}");
    assert!(b.failed.as_ref().is_some_and(|f| f.error.code == Code::NotPermitted && f.error.detail.contains("needs the cable") && !f.sent), "{b:?}");
    // at most the pointer went out of the way
    assert!(r.sim.inputs() - r.sim.nudges() <= n + 1);
}

#[test]
fn where_the_card_is_not_clear_nothing_is_flicked() {
    // two apps of one name
    let r = with(Model::PLUS, &MANY);
    r.sim.ui(|u| u.twin = Some("Notes"));
    let (e, _) = r.fails(close("Notes"), 0, Code::TargetNotFound);
    assert!(!e.detail.contains("Safari"), "{e:?}");
    // two cards that look the same
    let two = with(Model::PLUS, &["Notes", "Notes", "Mail"]);
    two.sim.ui(|u| (u.faint, u.keep_twin_cards) = (true, true));
    // its screen is hidden and the names can't be read
    let hidden = with(Model::PLUS, &["Bank", "Mail"]);
    hidden.sim.ui(|u| u.faint = true);
    for (r, name) in [(two, "Notes"), (hidden, "Bank")] {
        let (e, _) = r.fails(close(name), 0, Code::TargetNotFound);
        assert!(e.detail.contains("not clear") && !e.detail.contains("Mail"), "{e:?}");
        r.sim.ui(|u| assert!(u.closed.is_empty() && u.place == Place::Home, "{name}"));
    }
    // locked: nothing is sent
    let r = with(Model::PLUS, &MANY);
    r.sim.ui(|u| u.lock());
    let n = r.sim.inputs();
    match r.call(batch(close("Safari"), "image")) {
        Err(e) => assert_eq!(e.code, Code::PhoneLocked, "{e:?}"),
        Ok(a) => assert!(a.images.is_empty() && a.body["ok"] == false, "{}", a.body),
    }
    assert_eq!(r.sim.inputs(), n);
}

/// Large icons have no names, and a first page can be nearly all widgets: known by its look, once Spotlight led away from
/// it and Home back.
#[test]
fn a_home_screen_without_names_is_known_by_its_look() {
    type Make = fn(&mut Ui);
    let kinds: [(&str, Make); 4] = [("large icons", |_| {}), ("badges and a clock", |u| (u.badges, u.second_hand) = (true, true)), ("lights", |u| u.glints = true), ("dark", |u| u.dark = true)];
    for model in Model::ALL {
        std::thread::scope(|s| {
            for (name, make) in kinds {
                s.spawn(move || {
                    let r = rig_on(model);
                    r.sim.ui(|u| {
                        make(u);
                        u.nameless = true;
                        u.open_app("Notes");
                    });
                    r.good(json!([{ "do": "wait", "ms": 400 }]));
                    let b = r.good(json!([{ "do": "home" }]));
                    assert!(!has(&b, "Not sure"), "{model:?} {name}: {b:?}");
                    for app in ["Settings", "Notes"] {
                        r.good(open(app));
                        assert_eq!(r.stack(), [app], "{model:?} {name}");
                        let b = r.good(json!([{ "do": "home" }]));
                        assert!(!has(&b, "Not sure") && r.sim.ui(|u| u.place == Place::Home), "{model:?} {name}: {b:?}");
                    }
                    // the names are back: known by them again
                    r.sim.ui(|u| u.nameless = false);
                    r.good(open("Settings"));
                    assert!(!has(&r.good(json!([{ "do": "home" }])), "Not sure"));
                });
            }
        });
    }
}

/// On such a Home Screen Spotlight opens in the same ways as on any other, and what it shows stays hidden.
#[test]
fn spotlight_over_a_home_screen_without_names_stays_hidden() {
    let (w, h) = (591.0, 1280.0);
    for a in [
        json!({ "do": "swipe", "direction": "down" }),
        json!({ "do": "drag", "from": { "at": [w * 0.5, h * 0.4] }, "to": { "at": [w * 0.5, h * 0.7] } }),
        json!({ "do": "tap", "text": "Search" }),
        json!({ "do": "type", "text": "s" }),
    ] {
        let r = rig();
        r.sim.ui(|u| {
            (u.nameless, u.home_searches) = (true, true);
            u.open_app("Notes");
        });
        r.good(json!([{ "do": "wait", "ms": 400 }, { "do": "home" }]));
        r.screen(json!({ "force": true })).unwrap();
        for step in [a.clone(), json!({ "do": "wait", "ms": 100 })] {
            let (b, _) = r.batch_observe(json!([step]), "text");
            assert_eq!(r.sim.ui(|u| u.place.clone()), Place::Spotlight, "{a}: {b:?}");
            assert!(!PRIVATE.iter().any(|p| told(&b).contains(p)), "{a}: {b:?}");
        }
        r.good(json!([{ "do": "home" }]));
        assert!(!has(&r.good(open("Settings")), "Not sure"), "{a}");
    }
}

/// Pulled in halfway Spotlight lies over the icons, which still look the same, and it can come late.
#[test]
fn a_spotlight_that_comes_late_or_halfway_over_such_a_home_screen_stays_hidden() {
    let (w, h) = (591.0, 1280.0);
    let ways = [
        json!({ "do": "swipe", "direction": "down" }),
        json!({ "do": "drag", "from": { "at": [w * 0.5, h * 0.4] }, "to": { "at": [w * 0.5, h * 0.7] } }),
        json!({ "do": "tap", "text": "Search" }),
        json!({ "do": "type", "text": "s" }),
    ];
    for (late, half) in [(0.8, false), (1.5, false), (0.0, true), (0.8, true)] {
        for a in &ways {
            let (r, what) = (rig(), format!("{a}, late {late}, half {half}"));
            r.sim.ui(|u| {
                (u.nameless, u.home_searches) = (true, true);
                u.open_app("Notes");
            });
            r.good(json!([{ "do": "wait", "ms": 400 }, { "do": "home" }]));
            r.screen(json!({ "force": true })).unwrap();
            r.sim.ui(|u| (u.opens_late, u.opens_half) = (late, half));
            for step in [a.clone(), json!({ "do": "wait", "ms": 100 }), json!({ "do": "wait", "ms": 1500 }), json!({ "do": "wait", "ms": 100 })] {
                let (b, _) = r.batch_observe(json!([step]), "text");
                assert!(!PRIVATE.iter().any(|p| told(&b).contains(p)), "{what}: {b:?}");
            }
            let seen = r.screen(json!({ "detail": "text", "force": true })).map(|(v, _)| serde_json::to_string(&v).unwrap()).unwrap_or_default();
            assert!(!PRIVATE.iter().any(|p| seen.contains(p)), "{what}: {seen}");
        }
    }
}

#[test]
fn nothing_is_closed_or_restarted_while_the_screen_is_recorded() {
    let r = with(Model::PLUS, &["Notes", "Mail"]);
    r.good(open("Notes"));
    r.call(proto::wire::Call::Record { phone: None, cmd: RecordCmd::Start { to: r"C:\never-written.mp4".into(), audio: false, seconds: None, frames: None } }).unwrap();
    let touched = || r.sim.ui(|u| (u.touches, u.closed.len(), u.place.clone()));
    let before = touched();
    for a in [close("Notes"), json!([{ "do": "open_app", "name": "Notes", "fresh": true }])] {
        r.fails(a, 0, Code::NotPermitted);
    }
    assert_eq!(touched(), before);
}

/// Its look is no way to take an app for the Home Screen, or a locked phone.
#[test]
fn an_app_from_which_home_does_not_lead_is_no_home_screen() {
    let r = rig();
    r.sim.ui(|u| (u.nameless, u.dead_home) = (true, true));
    r.sim.ui(|u| u.open_app("Calendar"));
    std::thread::sleep(Duration::from_millis(500));
    // Spotlight was opened to find out, and nothing led out of it: no picture of what it shows
    let (b, a) = r.batch(json!([{ "do": "home" }]));
    assert!(!b.ok && a.images.is_empty() && r.sim.ui(|u| u.place == Place::Spotlight), "{b:?}");
    assert!(!PRIVATE.iter().any(|p| told(&b).contains(p)));
    let (b, a) = r.batch(open("Settings"));
    assert!(!b.ok && a.images.is_empty() && r.sim.ui(|u| u.query.is_empty() && u.note.is_empty()), "{b:?}");
}

/// The Home Screen before a closing and the one after it can differ by nothing but our own pointer. Then no picture comes, and
/// the answer says that the client has it.
#[test]
fn a_picture_that_is_left_out_is_accounted_for() {
    let r = with(Model::PLUS, &MANY);
    let mut left_out = 0;
    for name in ["Notes", "Safari", "Mail"] {
        let (b, a) = r.batch(close(name));
        assert!(b.ok && has(&b, "was closed"), "{name}: {b:?}");
        let v = b.view.as_ref().unwrap_or_else(|| panic!("neither a picture nor why: {b:?}"));
        assert_eq!(a.images.len(), !v.unchanged as usize, "{name}: {b:?}");
        left_out += v.unchanged as usize;
    }
    assert!(left_out > 0, "this showed nothing");
}
