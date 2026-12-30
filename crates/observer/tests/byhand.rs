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
    const NOTE: &str = "Secret from Anna";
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
