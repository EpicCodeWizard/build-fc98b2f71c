//! The user opens something private by hand while an agent works. Nothing of it goes out, not even a yes or no, nothing goes
//! in, and nobody says what it is. Our own ways through Spotlight and the switcher stay as they are.

mod common;

use std::sync::atomic::Ordering::Relaxed;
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
    let changes: [(&str, fn(&mut Ui)); 4] = [
        ("turned", |u| u.rotation = 1),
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

/// The user pulls something private open right after a tap of the agent, when a new screen could be the page of that tap. The
/// first look after it, as a picture and as text. Tells every way that something of it goes out, not only the first. Spotlight
/// only if it comes later than pages do: before that it is a known limit, as a page with a field for a message looks the same. It is
/// opened as people do, from the Home Screen: that is what the phone's log tells of.
#[test]
fn what_the_user_opens_right_after_a_tap_stays_theirs() {
    let out = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for (name, open) in screens() {
            for after in [150, 500, 900, 1300, 2000, 2800].into_iter().filter(|a| name != "Spotlight" || *a > 1000) {
                for (r, log) in both() {
                    let out = &out;
                    s.spawn(move || {
                        r.sim.ui(|u| u.lock_note = Some(NOTE.into()));
                        at_work(&r);
                        let (sim, before) = (r.sim.clone(), r.sim.ui(|u| u.touches));
                        let user = std::thread::spawn(move || {
                            while sim.ui(|u| u.touches) == before {
                                std::thread::sleep(ms(5));
                            }
                            std::thread::sleep(ms(after));
                            if name == "Spotlight" {
                                sim.ui(|u| u.go(Place::Home));
                                std::thread::sleep(ms(300));
                            }
                            sim.ui(open);
                            std::time::Instant::now()
                        });
                        let (_, a) = send(&r, json!([{ "do": "tap", "text": "General" }]));
                        let opened = user.join().unwrap();
                        let told = |what: &str, all: String, pictures: usize| {
                            if pictures > 0 || PRIVATE.iter().any(|p| all.contains(p)) || all.contains(NOTE) {
                                out.lock().unwrap().push(format!("{name}, {log}, {after} ms after the tap: {what}, {pictures} pictures"));
                            }
                        };
                        // its picture can be from before the user's
                        told("text of the tap's own answer", a.map(|a| a.body.to_string()).unwrap_or_default(), 0);
                        // it stands there in full
                        std::thread::sleep(ms(400).saturating_sub(opened.elapsed()));
                        for look in [json!({ "force": true }), json!({ "detail": "text" })] {
                            if let Ok((_, a)) = r.screen(look.clone()) {
                                told(&format!("screen {look}"), a.body.to_string(), a.images.len());
                            }
                        }
                    });
                }
            }
        }
    });
    let mut out = out.into_inner().unwrap();
    out.sort();
    assert!(out.is_empty(), "{} ways out:\n{}", out.len(), out.join("\n"));
}

/// Pages with a big time on them: a tap opens one, and going on works.
struct Dial {
    open: bool,
    dark: bool,
}

impl testkit::Page for Dial {
    fn draw(&self, s: &mut testkit::Scene, (w, h): (f32, f32), _: f64) {
        let (dark, light) = (testkit::Rgb(18, 18, 20), testkit::Rgb(250, 250, 252));
        let (ground, ink) = if self.open && self.dark { (dark, light) } else { (light, dark) };
        s.fill(testkit::Rect::new(0.0, 0.0, w, h), 0.0, ground);
        s.text(44.0, 34.0, 16.0, ink, true, "9:41");
        if self.open {
            s.fill(testkit::Rect::new(20.0, 90.0, w - 40.0, h * 0.6), 12.0, testkit::Rgb(90, 100, 130));
            s.centred(w / 2.0, 190.0, 64.0, light, true, "10:08");
            s.text(40.0, h - 80.0, 17.0, ink, false, "Start");
        } else {
            s.text(40.0, 300.0, 17.0, ink, false, "World Clock");
        }
    }
    fn tap(&mut self, _: Option<u32>, _: (f32, f32), _: f64) {
        self.open = true;
    }
}

/// A chat that takes its time: another ground than the page before, and a field at the bottom, so by its looks it could be Spotlight.
struct Chat {
    after: f64,
    now: f64,
    tapped: Option<f64>,
}

impl testkit::Page for Chat {
    fn draw(&self, s: &mut testkit::Scene, (w, h): (f32, f32), _: f64) {
        let open = self.tapped.is_some_and(|t| self.now >= t + self.after);
        s.fill(testkit::Rect::new(0.0, 0.0, w, h), 0.0, if open { testkit::Rgb(120, 150, 170) } else { testkit::Rgb(250, 250, 252) });
        s.text(44.0, 34.0, 16.0, testkit::Rgb(18, 18, 20), true, "9:41");
        if open {
            s.fill(testkit::Rect::new(60.0, 120.0, w - 120.0, 160.0), 12.0, testkit::Rgb(240, 240, 245));
            s.text(80.0, 200.0, 17.0, testkit::Rgb(18, 18, 20), false, "See you at nine");
            s.fill(testkit::Rect::new(16.0, h * 0.89, w - 32.0, 44.0), 10.0, testkit::Rgb(240, 240, 245));
        } else {
            s.text(40.0, 300.0, 17.0, testkit::Rgb(18, 18, 20), false, "Ann");
        }
    }
    fn tap(&mut self, _: Option<u32>, _: (f32, f32), now: f64) {
        self.tapped.get_or_insert(now);
    }
    fn advance(&mut self, now: f64) {
        self.now = now;
    }
    fn busy(&self, _: f64) -> bool {
        self.tapped.is_some_and(|t| self.now < t + self.after)
    }
}

/// With the phone's log its app is still in front, and that is enough, however late the page comes.
#[test]
fn a_late_chat_of_the_app_is_let_through_by_the_log() {
    std::thread::scope(|s| {
        for after in [0.4, 1.0, 1.7, 2.4] {
            s.spawn(move || {
                let r = rig_with(testkit::Config::default(), observer::Config { front_log: true, ..quick() });
                r.good(json!([{ "do": "open_app", "name": "InputProbe" }]));
                r.sim.ui(|u| u.show(Chat { after, now: 0.0, tapped: None }));
                r.screen(json!({ "force": true })).unwrap();
                let (e, _) = send(&r, json!([{ "do": "tap", "text": "Ann" }]));
                assert!(e.is_none(), "{after} s: {e:?}");
                let v = r.screen(json!({ "detail": "text", "force": true })).unwrap_or_else(|e| panic!("{after} s: {e:?}"));
                assert!(v.1.body.to_string().contains("See you at nine"), "{after} s: {}", v.1.body);
            });
        }
    });
}

#[test]
fn a_page_with_a_big_time_on_it_ends_nothing() {
    std::thread::scope(|s| {
        for model in testkit::Model::ALL {
            for dark in [false, true] {
                s.spawn(move || {
                    let r = rig_on(model);
                    r.good(json!([{ "do": "open_app", "name": "InputProbe" }]));
                    r.sim.ui(|u| u.show(Dial { open: false, dark }));
                    r.screen(json!({ "force": true })).unwrap();
                    let (e, a) = send(&r, json!([{ "do": "tap", "text": "World Clock" }, { "do": "assert", "text": "Start" }]));
                    assert!(e.is_none(), "{model:?}, dark {dark}: {e:?}");
                    assert!(a.is_some());
                    for pause in [0, 800, 3500] {
                        std::thread::sleep(ms(pause));
                        let v = r.screen(json!({ "detail": "text", "force": true })).unwrap_or_else(|e| panic!("{model:?}, dark {dark}, {pause} ms later: {e:?}"));
                        assert!(v.1.body.to_string().contains("10:08"), "{}", v.1.body);
                    }
                });
            }
        }
    });
    // the Clock app itself, opened by a tap on the Home Screen, and a tap in it
    let r = rig();
    r.good(json!([{ "do": "home" }, { "do": "open_app", "name": "Clock" }, { "do": "tap", "at": [200, 600] }]));
    r.screen(json!({ "force": true })).unwrap();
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

const NOTE: &str = "Secret from Anna";

/// Two looks, as a picture and as text, and a step: nothing comes out.
fn nothing_comes_out(r: &Rig, what: &str) {
    for look in [json!({ "force": true }), json!({ "detail": "text" })] {
        let v = r.screen(look.clone());
        assert!(!v.as_ref().is_ok_and(|v| v.1.body.to_string().contains(NOTE)), "{what}, {look}: the note");
        held(&format!("{what}, {look}"), match v { Err(e) => (Some(e), None), Ok(v) => (None, Some(v.1)) });
    }
    held(what, send(r, json!([{ "do": "wait", "ms": 50 }])));
}

/// The user scrolls Notification Center, and its clock goes out of sight: it is still Notification Center.
#[test]
fn notifications_that_are_scrolled_stay_theirs() {
    std::thread::scope(|s| {
        for (r, log, tap) in both().into_iter().map(|(r, l)| (r, l, false)).chain(both().into_iter().map(|(r, l)| (r, l, true))) {
            s.spawn(move || {
                r.sim.ui(|u| u.lock_note = Some(NOTE.into()));
                at_work(&r);
                if tap {
                    r.good(json!([{ "do": "tap", "text": "General", "settle": false }]));
                }
                r.sim.ui(|u| u.go(Place::NotificationCenter));
                std::thread::sleep(ms(700));
                nothing_comes_out(&r, &format!("{log}, after a tap: {tap}"));
                r.sim.ui(|u| u.notes_up = 300.0);
                for i in 0..4 {
                    std::thread::sleep(ms(1000));
                    nothing_comes_out(&r, &format!("{log}, {i} s after it was scrolled"));
                }
                r.sim.ui(|u| u.open_app("Notes"));
                std::thread::sleep(ms(700));
                let (e, _) = send(&r, json!([{ "do": "wait", "ms": 50 }]));
                assert!(e.is_none(), "{log}, in an app again: {e:?}");
            });
        }
    });
}

/// Scrolled before anybody has looked: there is no big clock, and the small one is gone.
#[test]
fn notifications_that_were_scrolled_before_the_first_look_stay_theirs() {
    std::thread::scope(|s| {
        for (r, log) in both() {
            s.spawn(move || {
                r.sim.ui(|u| u.lock_note = Some(NOTE.into()));
                at_work(&r);
                r.sim.ui(|u| {
                    u.notes_up = 300.0;
                    u.go(Place::NotificationCenter);
                });
                std::thread::sleep(ms(700));
                for i in 0..3 {
                    nothing_comes_out(&r, &format!("{log}, look {i}"));
                    std::thread::sleep(ms(800));
                }
                r.sim.ui(|u| u.open_app("Notes"));
                std::thread::sleep(ms(700));
                let (e, _) = send(&r, json!([{ "do": "wait", "ms": 50 }]));
                assert!(e.is_none(), "{log}, in an app again: {e:?}");
            });
        }
    });
}

/// A film with the status bar, or over the whole screen.
struct Cinema {
    full: bool,
    scene: u8,
}

impl testkit::Page for Cinema {
    fn draw(&self, s: &mut testkit::Scene, (w, h): (f32, f32), _: f64) {
        let ground = [testkit::Rgb(250, 250, 252), testkit::Rgb(120, 150, 170), testkit::Rgb(30, 60, 40)][self.scene as usize];
        s.fill(testkit::Rect::new(0.0, 0.0, w, h), 0.0, ground);
        if !self.full {
            s.text(44.0, 34.0, 16.0, testkit::Rgb(18, 18, 20), true, "9:41");
        }
        s.fill(testkit::Rect::new(60.0, 300.0, w - 120.0, 160.0), 12.0, testkit::Rgb(240, 240, 245));
        s.text(80.0, 380.0, 17.0, testkit::Rgb(18, 18, 20), false, "The long night");
    }
}

/// In the film, long after our last input.
fn at_the_cinema(r: &Rig, full: bool) {
    r.good(json!([{ "do": "home" }, { "do": "open_app", "name": "InputProbe" }]));
    r.sim.ui(|u| u.show(Cinema { full, scene: 0 }));
    r.screen(json!({ "force": true })).unwrap();
    std::thread::sleep(ms(6300));
    r.screen(json!({ "force": true })).unwrap();
}

/// That looks like the notifications above, so it is held back. The answer says why, and how to get on.
#[test]
fn an_app_that_goes_full_screen_by_itself_is_left_by_home() {
    std::thread::scope(|s| {
        for (r, log) in both() {
            s.spawn(move || {
                at_the_cinema(&r, false);
                r.sim.ui(|u| *u.page::<Cinema>() = Cinema { full: true, scene: 1 });
                std::thread::sleep(ms(700));
                nothing_comes_out(&r, log);
                let e = send(&r, json!([{ "do": "tap", "at": [200, 400] }])).0.expect("it went on");
                assert!(e.detail.contains("status bar") && e.detail.contains("plain `home`"), "{log}: {e:?}");
                r.good(json!([{ "do": "home" }]));
                r.good(json!([{ "do": "open_app", "name": "Settings" }]));
                assert_eq!(r.screen(json!({ "force": true })).unwrap().1.images.len(), 1, "{log}");
            });
        }
    });
}

/// It had no clock when its picture was explained, so another scene without one is nothing new.
#[test]
fn an_app_that_was_full_screen_before_goes_on() {
    std::thread::scope(|s| {
        for (r, log) in both() {
            s.spawn(move || {
                at_the_cinema(&r, true);
                for scene in [1, 2] {
                    r.sim.ui(|u| u.page::<Cinema>().scene = scene);
                    std::thread::sleep(ms(700));
                    let (e, _) = send(&r, json!([{ "do": "wait", "ms": 50 }]));
                    assert!(e.is_none(), "{log}, scene {scene}: {e:?}");
                    assert_eq!(r.screen(json!({ "force": true })).unwrap().1.images.len(), 1, "{log}, scene {scene}");
                }
            });
        }
    });
}

/// A dark app with the ground of Notification Center: at the top only the clock is another.
struct Night;

impl testkit::Page for Night {
    fn draw(&self, s: &mut testkit::Scene, (w, h): (f32, f32), _: f64) {
        let white = testkit::Rgb(255, 255, 255);
        s.fill(testkit::Rect::new(0.0, 0.0, w, h), 0.0, testkit::Rgb(70, 74, 88));
        s.text(44.0, 34.0, 16.0, white, true, "9:41");
        s.fill(testkit::Rect::new(20.0, 260.0, w - 40.0, h * 0.6), 12.0, testkit::Rgb(200, 205, 215));
        s.text(40.0, 300.0, 17.0, testkit::Rgb(18, 18, 20), false, "Ann");
    }
}

/// As little as the clock of the status bar takes up, that it is gone counts: at rest, and right after a tap.
#[test]
fn over_a_dark_app_the_missing_clock_is_noticed() {
    std::thread::scope(|s| {
        for up in [0.0, 300.0] {
            for tap in [false, true] {
                if tap && up > 0.0 {
                    // scrolled within a second of a tap: a known limit
                    continue;
                }
                for (r, log) in both() {
                    s.spawn(move || {
                        r.sim.ui(|u| u.lock_note = Some(NOTE.into()));
                        r.good(json!([{ "do": "open_app", "name": "InputProbe" }]));
                        r.sim.ui(|u| u.show(Night));
                        r.screen(json!({ "force": true })).unwrap();
                        std::thread::sleep(ms(6300));
                        r.screen(json!({ "force": true })).unwrap();
                        if tap {
                            r.good(json!([{ "do": "tap", "text": "Ann", "settle": false }]));
                        }
                        r.sim.ui(|u| {
                            u.notes_up = up;
                            u.go(Place::NotificationCenter);
                        });
                        std::thread::sleep(ms(700));
                        nothing_comes_out(&r, &format!("{log}, scrolled {up}, after a tap: {tap}"));
                    });
                }
            }
        }
    });
}

/// A page that never stands still, as with a film on it.
struct Film {
    open: bool,
    now: f64,
}

impl testkit::Page for Film {
    fn draw(&self, s: &mut testkit::Scene, (w, h): (f32, f32), _: f64) {
        s.fill(testkit::Rect::new(0.0, 0.0, w, h), 0.0, if self.open { testkit::Rgb(120, 150, 170) } else { testkit::Rgb(250, 250, 252) });
        s.text(44.0, 34.0, 16.0, testkit::Rgb(18, 18, 20), true, "9:41");
        if self.open {
            let x = (self.now * 90.0) as f32 % (w - 120.0);
            s.fill(testkit::Rect::new(x, 200.0, 120.0, 90.0), 8.0, testkit::Rgb(20, 30, 40));
        } else {
            s.text(40.0, 300.0, 17.0, testkit::Rgb(18, 18, 20), false, "Ann");
        }
    }
    fn tap(&mut self, _: Option<u32>, _: (f32, f32), _: f64) {
        self.open = true;
    }
    fn advance(&mut self, now: f64) {
        self.now = now;
    }
    fn busy(&self, _: f64) -> bool {
        self.open
    }
}

/// The page of the last tap never came to rest, and much later the user opens Spotlight: that is not the page of the tap.
#[test]
fn a_page_that_never_rests_explains_nothing_later() {
    std::thread::scope(|s| {
        for (r, log) in both() {
            s.spawn(move || {
                r.good(json!([{ "do": "open_app", "name": "InputProbe" }]));
                r.sim.ui(|u| u.show(Film { open: false, now: 0.0 }));
                r.screen(json!({ "force": true })).unwrap();
                let (e, _) = send(&r, json!([{ "do": "tap", "text": "Ann", "settle": false }]));
                assert!(e.is_none(), "{log}: {e:?}");
                // the finger takes a moment, and nobody waited for it
                let end = std::time::Instant::now() + ms(2000);
                while !r.sim.ui(|u| u.page::<Film>().open) {
                    assert!(std::time::Instant::now() < end, "{log}: the tap opened nothing");
                    std::thread::sleep(ms(10));
                }
                std::thread::sleep(ms(8000));
                r.sim.ui(|u| u.go(Place::Home));
                std::thread::sleep(ms(300));
                r.sim.ui(|u| u.spotlight());
                std::thread::sleep(ms(700));
                nothing_comes_out(&r, log);
            });
        }
    });
}

/// A scroll whose way was measured is over: what comes up right after it is not explained by it.
#[test]
fn what_the_user_opens_right_after_a_scroll_stays_theirs() {
    std::thread::scope(|s| {
        for (name, open) in screens() {
            for (r, log) in both() {
                s.spawn(move || {
                    r.sim.ui(|u| u.lock_note = Some(NOTE.into()));
                    at_work(&r);
                    r.good(json!([{ "do": "scroll", "direction": "down" }]));
                    r.screen(json!({ "force": true })).unwrap();
                    r.sim.ui(open);
                    std::thread::sleep(ms(600));
                    nothing_comes_out(&r, &format!("{name}, {log}"));
                });
            }
        }
    });
}

/// Right after an input of ours that isn't meant for them, whatever it was, and without a pause.
#[test]
fn what_comes_right_after_an_input_stays_theirs_too() {
    std::thread::scope(|s| {
        for (what, step) in [
            ("a tap", json!({ "do": "tap", "text": "General" })),
            ("a swipe", json!({ "do": "swipe", "direction": "up" })),
            ("a drag", json!({ "do": "drag", "from": { "at": [200, 700] }, "to": { "at": [200, 500] } })),
            ("the wheel", json!({ "do": "scroll", "direction": "down" })),
            ("a key", json!({ "do": "key", "keys": "down" })),
        ] {
            for (name, open) in screens() {
                for (r, log) in both() {
                    let step = step.clone();
                    s.spawn(move || {
                        let label = format!("{name} after {what}, {log}");
                        r.sim.ui(|u| u.lock_note = Some(NOTE.into()));
                        r.good(json!([{ "do": "open_app", "name": "Settings" }]));
                        r.screen(json!({ "force": true })).unwrap();
                        let (e, _) = send(&r, json!([step]));
                        assert!(e.is_none(), "{label}: {e:?}");
                        r.sim.ui(open);
                        std::thread::sleep(ms(500));
                        for look in [json!({ "force": true }), json!({ "detail": "text" })] {
                            let e = r.screen(look).map(|v| v.1.body).expect_err(&label);
                            assert!(e.detail.contains(SAYS), "{label}: {e:?}");
                        }
                        let (e, a) = send(&r, json!([{ "do": "assert", "text": "Nowhere" }]));
                        let said = format!("{e:?} {:?}", a.as_ref().map(|a| &a.body));
                        assert!(e.is_some_and(|e| e.detail.contains(SAYS)), "{label}: {said}");
                        assert!(a.is_none_or(|a| a.images.is_empty()) && !said.contains(NOTE) && !PRIVATE.iter().any(|p| said.contains(p)), "{label}: {said}");
                    });
                }
            }
        }
    });
}

/// It may as well be a page of the app that looks like that, so a plain `home` leads on.
#[test]
fn home_leads_out_of_what_came_right_after_a_key() {
    for (name, open) in &screens()[1..] {
        for (r, log) in both() {
            r.good(json!([{ "do": "open_app", "name": "Settings" }]));
            r.good(json!([{ "do": "key", "keys": "down" }]));
            r.sim.ui(*open);
            std::thread::sleep(ms(500));
            let e = r.screen(json!({ "force": true })).map(|v| v.1.body).expect_err(name);
            assert!(e.detail.contains(SAYS) && e.detail.contains("`home`"), "{name}, {log}: {e:?}");
            r.good(json!([{ "do": "home" }]));
            assert_eq!(r.sim.ui(|u| u.place.clone()), Place::Home, "{name}, {log}");
            assert!(r.screen(json!({ "force": true })).is_ok(), "{name}, {log}");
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
        r.good(json!([{ "do": "scroll", "direction": "down" }]));
        assert!(r.screen(json!({ "force": true })).is_ok(), "{log}");
        r.good(json!([{ "do": "home" }]));
    }
}

/// A new connection's pointer is moved until it shows. That brings up no screen, so it explains none. The user is quick: with
/// the rest of the scroll in between, more than the time that an input explains would be over before anybody looks.
#[test]
fn what_the_user_opens_after_the_pointer_was_woken_stays_theirs() {
    std::thread::scope(|s| {
        for (name, open) in screens() {
            for (r, log) in both() {
                s.spawn(move || {
                    let label = format!("{name}, {log}");
                    r.sim.ui(|u| u.lock_note = Some(NOTE.into()));
                    at_work(&r);
                    r.sim.take_mice(false);
                    let (sim, pc) = (r.sim.clone(), r.pc.clone());
                    let was = pc.connections.load(Relaxed);
                    let user = std::thread::spawn(move || {
                        let end = std::time::Instant::now() + ms(60_000);
                        let wait = |f: &dyn Fn() -> bool| {
                            while !f() {
                                assert!(std::time::Instant::now() < end, "the pointer was never woken");
                                std::thread::sleep(ms(2));
                            }
                        };
                        wait(&|| pc.connections.load(Relaxed) != was);
                        // the first thing that is sent over the new connection moves the pointer
                        let n = sim.inputs() - sim.nudges();
                        wait(&|| sim.inputs() - sim.nudges() != n);
                        std::thread::sleep(ms(100));
                        sim.ui(open);
                    });
                    let (e, a) = send(&r, json!([{ "do": "scroll", "direction": "down" }]));
                    user.join().unwrap();
                    let said = format!("{e:?} {:?}", a.as_ref().map(|a| &a.body));
                    assert!(e.is_some_and(|e| e.detail.contains(SAYS)), "{label}: {said}");
                    assert!(a.is_none_or(|a| a.images.is_empty()) && !said.contains(NOTE) && !PRIVATE.iter().any(|p| said.contains(p)), "{label}: {said}");
                    nothing_comes_out(&r, &label);
                });
            }
        }
    });
}

/// From an app that lies on its side these come up upright. Another size of the picture is no explanation.
#[test]
fn what_the_user_opens_from_a_turned_app_stays_theirs() {
    std::thread::scope(|s| {
        for (name, open) in screens() {
            for (r, log) in both() {
                s.spawn(move || {
                    r.sim.ui(|u| u.lock_note = Some(NOTE.into()));
                    at_work(&r);
                    r.sim.ui(|u| u.rotation = 1);
                    std::thread::sleep(ms(1500));
                    r.screen(json!({ "force": true })).unwrap_or_else(|e| panic!("{name}, {log}, the app on its side: {e:?}"));
                    r.sim.ui(|u| {
                        u.rotation = 0;
                        open(u);
                    });
                    std::thread::sleep(ms(700));
                    nothing_comes_out(&r, &format!("{name}, {log}"));
                });
            }
        }
    });
}

/// Without the phone's log nobody can tell a chat that came late after our tap from Spotlight. Nothing of it is given, but
/// `home` alone leads out, so the agent isn't shut out for good. With a condition it would say something of the screen.
#[test]
fn from_a_page_in_doubt_only_home_leads_out() {
    let r = rig();
    r.good(json!([{ "do": "home" }, { "do": "open_app", "name": "InputProbe" }]));
    let doubt = || {
        r.sim.ui(|u| u.show(Chat { after: 1.7, now: 0.0, tapped: None }));
        r.screen(json!({ "force": true })).unwrap();
        let _ = send(&r, json!([{ "do": "tap", "text": "Ann" }]));
        std::thread::sleep(ms(2500));
        nothing_comes_out(&r, "the chat");
    };
    doubt();
    let n = r.sim.inputs() - r.sim.nudges();
    for a in [
        json!({ "do": "home", "if": { "text": "See you at nine" } }),
        json!({ "do": "home", "expect": { "gone": "See you at nine" } }),
        json!({ "do": "tap", "at": [200, 400] }),
        json!({ "do": "open_app", "name": "Notes" }),
    ] {
        held(&a.to_string(), send(&r, json!([a])));
    }
    assert_eq!(r.sim.inputs() - r.sim.nudges(), n, "something was sent");
    // a key that does nothing uncovers nothing
    let n = r.sim.inputs() - r.sim.nudges();
    r.sim.ui(|u| u.dead_home = true);
    let (e, a) = send(&r, json!([{ "do": "home" }, { "do": "wait", "ms": 50 }]));
    let all = format!("{e:?} {:?}", a.as_ref().map(|a| &a.body));
    assert!(e.is_some() && !all.contains("See you") && a.is_none_or(|a| a.images.is_empty()), "{all}");
    assert!(r.sim.inputs() - r.sim.nudges() > n, "the way out was closed: {all}");
    for look in [json!({ "force": true }), json!({ "detail": "text" })] {
        let v = r.screen(look.clone());
        assert!(v.as_ref().is_err() || v.as_ref().is_ok_and(|v| v.1.images.is_empty() && !v.1.body.to_string().contains("See you")), "after a dead key, {look}: {:?}", v.map(|v| v.1.body));
    }
    r.sim.ui(|u| u.dead_home = false);
    r.good(json!([{ "do": "home" }]));
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    assert_eq!(r.screen(json!({ "force": true })).unwrap().1.images.len(), 1);
}

/// While that `home` is on its way, a look in parallel gets nothing of what is being left.
#[test]
fn nobody_looks_while_home_leads_out() {
    let r = rig();
    r.good(json!([{ "do": "home" }, { "do": "open_app", "name": "InputProbe" }]));
    r.sim.ui(|u| u.show(Chat { after: 1.7, now: 0.0, tapped: None }));
    r.screen(json!({ "force": true })).unwrap();
    let _ = send(&r, json!([{ "do": "tap", "text": "Ann" }]));
    // this time somebody looks before the wait for a late page is over
    std::thread::sleep(ms(1000));
    nothing_comes_out(&r, "the chat");
    // it takes long, and leads nowhere
    r.sim.ui(|u| u.dead_home = true);
    let n = r.sim.inputs() - r.sim.nudges();
    // the batch asks over and over whether it is called off. Until the first key it does not go on before both looks were tried
    let (due, wanted) = std::sync::mpsc::channel::<()>();
    let (tried, looked) = std::sync::mpsc::channel::<()>();
    std::thread::scope(|s| {
        let r = &r;
        s.spawn(move || {
            for () in wanted {
                for look in [json!({ "force": true }), json!({ "detail": "text" })] {
                    if let Ok((_, a)) = r.screen(look.clone()) {
                        let all = a.body.to_string();
                        assert!(a.images.is_empty() && !all.contains("See you") && !PRIVATE.iter().any(|p| all.contains(p)), "{look}: {all}");
                    }
                }
                let _ = tried.send(());
            }
        });
        let looks = std::cell::Cell::new(0);
        let called_off = || {
            if r.sim.inputs() - r.sim.nudges() == n && looks.get() < 40 && due.send(()).is_ok() && looked.recv_timeout(ms(2000)).is_ok() {
                looks.set(looks.get() + 1);
            }
            false
        };
        let home = batch(json!([{ "do": "home" }]), "image");
        let a = r.call_as(&r.me, home, &called_off);
        let looks = looks.get();
        drop(due);
        let went = r.sim.inputs() - r.sim.nudges() > n;
        let v = a.as_ref().map(|a| (serde_json::from_value::<BatchResult>(a.body.clone()).unwrap().ok, a.images.is_empty()));
        assert!(v.as_ref().map_or(true, |v| !v.0 && v.1), "it says that it left: {v:?}");
        assert!(went && looks > 0, "the way out was closed, or nobody looked: {looks} looks, {v:?}");
    });
}

/// What the user themselves opens gets no such way out: it would close it under their hands.
#[test]
fn home_does_not_close_what_the_user_opened() {
    let r = rig();
    at_work(&r);
    r.sim.ui(|u| u.spotlight());
    std::thread::sleep(ms(700));
    let n = r.sim.inputs() - r.sim.nudges();
    for _ in 0..2 {
        held("home", send(&r, json!([{ "do": "home" }])));
    }
    assert_eq!(r.sim.inputs() - r.sim.nudges(), n);
}
