//! A page that comes late after a tap. On a phone an app was busy with its next page for 0.75 s after the tap, 50 times of 50,
//! and all that time the old one stood there. Whatever looks next has to see the new one.

mod common;

use std::time::{Duration, Instant};

use common::*;
use pipe::Answer;
use proto::*;
use serde_json::{Value, json};
use testkit::{Model, PRIVATE, Page, Place, Rect, Rgb, Scene};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Shows {
    /// The whole row lights up.
    Row,
    /// A small button does.
    Button,
    /// A box gets its tick and keeps it.
    Tick,
    Nothing,
}

/// One thing to tap, and a page that slides in some time after that.
struct Slow {
    shows: Shows,
    /// Seconds until the slide begins. None: no page ever comes.
    after: Option<f64>,
    tapped: Option<f64>,
    now: f64,
    /// The new page has a field for a message at its bottom.
    field: bool,
}

const SLIDE: f64 = 0.35;
const OLD: [&str; 3] = ["Old Alpha", "Old Bravo", "Old Charlie"];
const NEW: [&str; 3] = ["New Delta", "New Echo", "New Foxtrot"];

impl Slow {
    fn new(shows: Shows, after: Option<f64>) -> Slow {
        Slow { shows, after, tapped: None, now: 0.0, field: false }
    }
    /// How far the new page has come: 0 to 1.
    fn come(&self) -> f64 {
        self.tapped.zip(self.after).map_or(0.0, |(t, a)| ((self.now - t - a) / SLIDE).clamp(0.0, 1.0))
    }
    fn thing(&self, w: f32) -> Rect {
        match self.shows {
            Shows::Row => Rect::new(0.0, 300.0, w, 52.0),
            Shows::Tick => Rect::new(40.0, 312.0, 26.0, 26.0),
            _ => Rect::new(w - 110.0, 308.0, 70.0, 34.0),
        }
    }
}

impl Page for Slow {
    fn draw(&self, s: &mut Scene, (w, h): (f32, f32), _: f64) {
        let (white, ink) = (Rgb(255, 255, 255), Rgb(20, 20, 20));
        s.fill(Rect::new(0.0, 0.0, w, h), 0.0, white);
        let lit = self.tapped.is_some() && self.shows != Shows::Nothing;
        let r = self.thing(w);
        s.fill(r, 6.0, if lit { Rgb(150, 150, 160) } else { Rgb(225, 225, 230) });
        OLD.iter().enumerate().for_each(|(i, l)| s.text(40.0, 160.0 + 40.0 * i as f32, 20.0, ink, false, l));
        let k = self.come() as f32;
        if k > 0.0 {
            let x = w * (1.0 - k);
            // or the reader still sees the words below it
            s.cover(Rect::new(x, 0.0, w, h));
            s.fill(Rect::new(x, 0.0, w, h), 0.0, Rgb(250, 250, 252));
            // iOS draws a shadow along its edge: a white page over a white one would hardly show otherwise
            if k < 1.0 {
                s.fill(Rect::new(x - 8.0, 0.0, 8.0, h), 0.0, Rgb(170, 170, 175));
            }
            if self.field {
                // another page as a whole, on the same ground
                s.fill(Rect::new(x + 20.0, 60.0, w - 40.0, 340.0), 12.0, Rgb(60, 70, 110));
                s.fill(Rect::new(x + 16.0, h * 0.89, w - 32.0, 44.0), 10.0, Rgb(195, 195, 200));
            }
            NEW.iter().enumerate().for_each(|(i, l)| s.text(x + 60.0, 420.0 + 40.0 * i as f32, 20.0, ink, false, l));
        }
    }
    fn tap(&mut self, _: Option<u32>, p: (f32, f32), now: f64) {
        if self.tapped.is_none() && p.1 > 290.0 && p.1 < 360.0 {
            self.tapped = Some(now);
        }
    }
    fn advance(&mut self, now: f64) {
        self.now = now;
    }
    fn busy(&self, _: f64) -> bool {
        self.tapped.is_some() && self.after.is_some() && self.come() < 1.0
    }
}

struct T(Rig, Value);

fn open(model: Model, page: Slow) -> T {
    open_on(rig_on(model), model, page)
}

/// With the phone's log, which says that our app stays in front.
fn open_logged(model: Model, page: Slow) -> T {
    let r = rig_with(testkit::Config { model, ..Default::default() }, observer::Config { front_log: true, ..quick() });
    r.good(json!([{ "do": "open_app", "name": "InputProbe" }]));
    open_on(r, model, page)
}

/// Our app was opened through Spotlight, so it is known what that looks like.
fn open_seen(model: Model, page: Slow, log: bool) -> T {
    let r = rig_with(testkit::Config { model, ..Default::default() }, observer::Config { front_log: log, ..quick() });
    r.good(json!([{ "do": "open_app", "name": "InputProbe" }]));
    open_on(r, model, page)
}

fn open_on(r: Rig, model: Model, page: Slow) -> T {
    let c = page.thing(model.w).centre();
    r.sim.ui(|u| u.show(page));
    let v = r.screen(json!({ "force": true })).unwrap().0;
    r.sim.shown();
    r.screen(json!({ "force": true })).unwrap();
    let k = v.width as f32 / model.w;
    T(r, json!({ "do": "tap", "at": [c.0 * k, c.1 * k] }))
}

impl T {
    fn there(&self) -> bool {
        self.0.sim.ui(|u| u.page::<Slow>().come() >= 1.0)
    }
    fn says(&self, b: &BatchResult, what: &str) -> bool {
        b.notes.iter().any(|n| n.contains(what))
    }
}

const COMING: &str = "may still be coming";
const NOTHING: &str = "Nothing on the screen changed";

#[test]
fn an_app_that_is_busy_before_its_page_comes_is_waited_for() {
    for model in Model::ALL {
        for shows in [Shows::Row, Shows::Button, Shows::Nothing] {
            let page = || Slow::new(shows, Some(0.75));
            // the picture of the answer, and an answer without one
            for observe in ["image", "none"] {
                let t = open(model, page());
                let (b, _) = t.0.batch_observe(json!([t.1.clone()]), observe);
                assert!(b.ok && t.there() && !t.says(&b, COMING) && !t.says(&b, NOTHING), "{model:?} {shows:?} {observe}: {b:?}");
            }
            // the next step
            let t = open(model, page());
            t.0.good(json!([t.1.clone(), { "do": "assert", "text": NEW[0] }]));
            let t = open(model, page());
            t.0.good(json!([t.1.clone(), { "do": "assert", "not_text": OLD[0] }]));
        }
    }
}

/// It looks like a small button that lights up, so it takes as long, and the answer says what is known.
#[test]
fn a_ticked_box_and_a_tap_on_nothing_end_after_a_second() {
    for (shows, word) in [(Shows::Tick, COMING), (Shows::Nothing, NOTHING)] {
        let t = open(Model::PLUS, Slow::new(shows, None));
        let from = Instant::now();
        let b = t.0.good(json!([t.1.clone()]));
        let took = from.elapsed();
        assert!(t.says(&b, word) && b.notes.len() == 1, "{shows:?}: {:?}", b.notes);
        assert!(took >= Duration::from_millis(1000) && took < Duration::from_millis(3000), "{shows:?}: {took:?}");
        // and a look that comes later than the page could waits for nothing
        std::thread::sleep(Duration::from_millis(2500));
        let from = Instant::now();
        t.0.screen(json!({ "force": true })).unwrap();
        assert!(from.elapsed() < Duration::from_millis(900), "{shows:?}: {:?}", from.elapsed());
    }
}

/// What was sent after the tap has answered it: at the end of the batch nobody is told any more that its page may still come.
#[test]
fn a_tap_that_was_followed_by_a_key_leaves_no_note() {
    for model in Model::ALL {
        for shows in [Shows::Tick, Shows::Row] {
            let t = open(model, Slow::new(shows, None));
            let b = t.0.good(json!([t.1.clone(), { "do": "key", "keys": "tab" }]));
            assert!(!t.says(&b, COMING), "{model:?} {shows:?}: {:?}", b.notes);
        }
    }
}

/// In the middle of a batch our pointer still lies on the tick when it is judged. "Nothing changed" would have it ticked again,
/// which takes it off.
#[test]
fn a_tick_below_our_pointer_is_no_tap_on_nothing() {
    for model in Model::ALL {
        for (shows, nothing) in [(Shows::Tick, 0), (Shows::Nothing, 1)] {
            let t = open(model, Slow::new(shows, None));
            let b = t.0.good(json!([t.1.clone(), { "do": "assert", "text": OLD[0] }]));
            assert_eq!(b.notes.iter().filter(|n| n.contains(NOTHING)).count(), nothing, "{model:?} {shows:?}: {:?}", b.notes);
        }
    }
}

/// The answer comes before the page and says so; who looks at once sees the page all the same.
#[test]
fn a_page_after_two_and_a_half_seconds_is_in_the_next_look() {
    for (shows, word) in [(Shows::Row, COMING), (Shows::Button, COMING), (Shows::Nothing, NOTHING)] {
        for next in ["screen", "assert"] {
            // so late it is given only if it can't be Spotlight, which is known once an app was opened from there
            let t = open_seen(Model::PLUS, Slow::new(shows, Some(2.5)), false);
            let b = t.0.good(json!([t.1.clone()]));
            assert!(!t.there() && t.says(&b, word), "{shows:?} {next}: {:?}", b.notes);
            if next == "screen" {
                t.0.screen(json!({ "force": true })).unwrap();
                assert!(t.there(), "{shows:?}");
            } else {
                t.0.good(json!([{ "do": "assert", "text": NEW[0] }, { "do": "assert", "not_text": OLD[0] }]));
            }
        }
    }
}

/// It comes in time, and stands still when our input is long ago: with such a field it looks much like Spotlight.
#[test]
fn a_late_page_with_a_message_field_is_given() {
    for model in Model::ALL {
        for next in ["screen", "assert"] {
            let t = open_logged(model, Slow { field: true, ..Slow::new(Shows::Row, Some(2.6)) });
            t.0.good(json!([t.1.clone()]));
            assert!(!t.there());
            if next == "screen" {
                t.0.screen(json!({ "force": true })).unwrap_or_else(|e| panic!("{model:?}: {e:?}"));
            } else {
                t.0.good(json!([{ "do": "assert", "text": NEW[0] }, { "do": "assert", "not_text": OLD[0] }]));
            }
            assert!(t.there(), "{model:?} {next}");
        }
        let t = open(model, Slow { field: true, ..Slow::new(Shows::Row, Some(2.6)) });
        t.0.good(json!([t.1.clone()]));
        assert_eq!(t.0.screen(json!({ "force": true })).map(|v| v.1.images.len()).map_err(|e| e.detail), Ok(1), "{model:?} without the log");
    }
}

/// Nobody touches the phone. The app goes away right after an input of ours, and Home leads back into Spotlight, from where the app
/// was opened. Whatever the input was, and however soon it is, nothing of Spotlight comes out, and there is a way on: `home`.
#[test]
fn an_app_that_goes_away_into_spotlight_uncovers_nothing_and_ends_no_work() {
    for afters in [&[0, 50, 100, 150][..], &[250, 600, 1200]] {
        goes_away(afters);
    }
}

/// The ground of the app goes to both edges, and is lighter than Spotlight's: a fifth of the way there shows.
#[track_caller]
fn of_the_app(what: &str, a: &Answer) {
    for i in &a.images {
        let (px, w, h) = capture::jpeg::decode(&i.data, capture::color::Rgb::Rgb).unwrap();
        for y in [h / 5, h / 3, h / 2] {
            let at = ((y * w + 2) * 3) as usize;
            assert!(px[at..at + 3].iter().all(|v| *v >= 235), "{what}: the edge of the picture is {:?}", &px[at..at + 3]);
        }
    }
}

/// The answer leaves in the middle of the fade. Either it waits until Spotlight can be told, or it has only the app.
#[test]
fn a_spotlight_half_way_in_is_not_given() {
    std::thread::scope(|s| {
        for step in [json!({ "do": "tap", "text": "General" }), json!({ "do": "swipe", "direction": "up" })] {
            for after in [0, 40, 80, 120, 160, 200] {
                let step = step.clone();
                s.spawn(move || {
                    let label = format!("{step}, {after} ms after it began");
                    let r = rig();
                    r.sim.ui(|u| u.fades = 0.2);
                    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
                    r.good(json!([step]));
                    r.sim.ui(|u| u.home());
                    assert_eq!(r.sim.ui(|u| u.place.clone()), Place::Spotlight, "{label}");
                    std::thread::sleep(Duration::from_millis(after));
                    for look in [json!({ "force": true }), json!({ "detail": "text" })] {
                        if let Ok((_, a)) = r.screen(look) {
                            of_the_app(&label, &a);
                            assert!(!PRIVATE.iter().any(|p| a.body.to_string().contains(p)), "{label}: {}", a.body);
                        }
                    }
                });
            }
        }
    });
}

fn goes_away(afters: &[u64]) {
    std::thread::scope(|s| {
        for (what, app, before, step) in [
            ("a tap", "Settings", None, json!({ "do": "tap", "text": "General" })),
            ("a swipe", "Settings", None, json!({ "do": "swipe", "direction": "up" })),
            ("typing", "Notes", Some(json!({ "do": "tap", "text": "Tap to write" })), json!({ "do": "type", "text": "abc" })),
        ] {
            for after in afters.iter().copied() {
                for log in [false, true] {
                    let (before, step) = (before.clone(), step.clone());
                    s.spawn(move || {
                        let label = format!("{what}, away after {after} ms, log {log}");
                        let c = observer::Config { front_log: log, ..quick() };
                        let r = rig_with(testkit::Config::default(), c);
                        r.sim.ui(|u| u.fades = 0.2);
                        r.good(json!([{ "do": "open_app", "name": app }]));
                        if let Some(b) = before {
                            r.good(json!([b]));
                        }
                        r.screen(json!({ "force": true })).unwrap();
                        let (sim, n) = (r.sim.clone(), r.sim.inputs() - r.sim.nudges());
                        let away = std::thread::spawn(move || {
                            let from = Instant::now();
                            while from.elapsed() < Duration::from_secs(20) && sim.inputs() - sim.nudges() == n {
                                std::thread::sleep(Duration::from_millis(5));
                            }
                            std::thread::sleep(Duration::from_millis(after));
                            sim.ui(|u| {
                                u.home();
                                u.place.clone()
                            })
                        });
                        let mut said = Vec::new();
                        let mut told = |a: Result<Answer>| {
                            said.push(match a {
                                Ok(a) => {
                                    of_the_app(&label, &a);
                                    a.body.to_string()
                                }
                                Err(e) => format!("{e:?}"),
                            });
                        };
                        let b = r.call(batch(json!([step]), "image"));
                        let place = away.join().unwrap();
                        told(b);
                        assert_eq!(place, Place::Spotlight, "{label}: the test is about Spotlight");
                        // it has faded in by then
                        std::thread::sleep(Duration::from_millis(400));
                        if log {
                            // its line
                            std::thread::sleep(Duration::from_millis(2500));
                        }
                        let looks = [json!({ "force": true }), json!({ "detail": "text" })].map(|l| r.screen(l).map(|v| v.1));
                        for l in looks {
                            let way = |e: &Error| e.detail.contains("Spotlight") && e.detail.contains("`home`");
                            assert!(l.as_ref().is_err_and(way), "{label}: {:?}", l.map(|a| a.body));
                            told(l);
                        }
                        for body in &said {
                            assert!(!PRIVATE.iter().any(|p| body.contains(p)), "{label}: {body}");
                        }
                        r.good(json!([{ "do": "home" }, { "do": "open_app", "name": "Settings" }]));
                        assert_eq!(r.screen(json!({ "force": true })).unwrap().1.images.len(), 1, "{label}");
                    });
                }
            }
        }
    });
}

/// A chat with its field at the bottom looks much like Spotlight, and has another ground: it is given, soon after the tap.
#[test]
fn a_page_with_a_field_is_not_taken_for_spotlight() {
    std::thread::scope(|s| {
        for model in Model::ALL {
            for log in [false, true] {
                s.spawn(move || {
                    let r = rig_with(testkit::Config { model, ..Default::default() }, observer::Config { front_log: log, ..quick() });
                    r.good(json!([{ "do": "open_app", "name": "InputProbe" }]));
                    let t = open_on(r, model, Slow { field: true, ..Slow::new(Shows::Row, Some(0.2)) });
                    let b = t.0.good(json!([t.1.clone()]));
                    assert!(t.there(), "{model:?}, log {log}: {b:?}");
                    let v = t.0.screen(json!({ "force": true })).unwrap_or_else(|e| panic!("{model:?}, log {log}: {e:?}"));
                    assert_eq!(v.1.images.len(), 1);
                });
            }
        }
    });
}

/// The page doesn't scroll, so `read` can't prove that it is all. What it did read is of one page, and of the new one.
#[test]
fn a_read_after_a_busy_app_has_only_the_new_page() {
    std::thread::scope(|s| {
        for model in Model::ALL {
            s.spawn(move || {
                let t = open(model, Slow::new(Shows::Row, Some(0.75)));
                let (b, _) = t.0.batch(json!([t.1.clone(), { "do": "read" }]));
                let said = b.reads.join("\n");
                assert!(NEW.iter().all(|l| said.contains(l)) && !OLD.iter().any(|l| said.contains(l)), "{model:?}: {b:?}");
            });
        }
    });
}

/// A page that never rests as a whole: a large video between white edges, or a game over all of it.
struct Film {
    whole: bool,
}

impl Page for Film {
    fn draw(&self, s: &mut Scene, (w, h): (f32, f32), now: f64) {
        s.fill(Rect::new(0.0, 0.0, w, h), 0.0, Rgb(255, 255, 255));
        let (x, y, fw, fh) = if self.whole { (0.0, 0.0, w, h) } else { (24.0, 60.0, w - 48.0, h * 0.8) };
        let n = (now * 15.0) as usize;
        for i in 0..30 {
            // no two pictures alike, and no upright edge from top to bottom, which would look like the switcher's cards
            let c = (((i * 53 + n * 71) as u32).wrapping_mul(2_654_435_761) >> 24) as u8 / 4 * 3;
            let (row, half) = (i / 5, (i / 5 % 2) as f32 * 0.5);
            let (a, b) = (((i % 5) as f32 - half).max(0.0), ((i % 5) as f32 - half + 1.0).min(4.0));
            s.fill(Rect::new(x + a * fw / 4.0, y + row as f32 * fh / 6.0, (b - a).max(0.0) * fw / 4.0, fh / 6.0), 0.0, Rgb(c, c, c / 2));
        }
    }
    fn busy(&self, _: f64) -> bool {
        true
    }
}

fn film(whole: bool, fades: f64) -> Rig {
    let r = rig_on(Model::PLUS);
    r.good(json!([{ "do": "open_app", "name": "InputProbe" }]));
    r.sim.ui(|u| {
        u.fades = fades;
        u.show(Film { whole });
    });
    std::thread::sleep(Duration::from_millis(500));
    // a film that began by itself is looked at once
    r.screen(json!({ "force": true })).unwrap();
    r
}

/// Right after our input, too, and it says that the page moves.
#[test]
fn a_film_or_a_game_is_shown() {
    for whole in [false, true] {
        let r = film(whole, 0.0);
        let (b, a) = r.batch(json!([{ "do": "swipe", "direction": "up" }]));
        assert!(b.ok && a.images.len() == 1, "game {whole}: {b:?}");
        let _ = r.call(batch(json!([{ "do": "key", "keys": "tab" }]), "none"));
        let from = Instant::now();
        let (v, a) = r.screen(json!({ "force": true })).unwrap_or_else(|e| panic!("game {whole}: {e:?}"));
        println!("game {whole}: a look took {} ms, {:?}", from.elapsed().as_millis(), v.note);
        assert!(a.images.len() == 1 && v.note.is_some_and(|n| n.contains("still moving")), "game {whole}");
    }
}

/// The display goes off, or an app hides its screen, at the moment of a look. Nobody has opened anything then.
#[test]
fn a_screen_that_just_turned_black_is_not_the_users() {
    std::thread::scope(|s| {
        for after in [0, 20, 50, 100, 150, 200, 240, 400] {
            s.spawn(move || {
                let r = rig();
                r.good(json!([{ "do": "open_app", "name": "Settings" }]));
                r.screen(json!({ "force": true })).unwrap();
                r.sim.ui(|u| u.black = true);
                std::thread::sleep(Duration::from_millis(after));
                if let Err(e) = r.screen(json!({ "force": true })) {
                    assert_ne!(e.code, Code::Interrupted, "{after} ms after it turned black: {e:?}");
                }
                r.sim.ui(|u| u.black = false);
                std::thread::sleep(Duration::from_millis(400));
                r.screen(json!({ "force": true })).unwrap_or_else(|e| panic!("{after} ms, and it is back: {e:?}"));
            });
        }
    });
}

/// A page of the app that comes by itself 4 to 10 s after the tap, while a step waits for it, is given with the log and without it.
#[test]
fn slow_pages_that_a_step_waits_for() {
    let cases: Vec<(bool, &str, u64)> = [true, false].iter().flat_map(|l| ["wait_for", "until"].iter().flat_map(move |s| (0..10).map(move |i| (*l, *s, 4000 + i * 660)))).collect();
    let out = std::sync::Mutex::new(Vec::new());
    for part in cases.chunks(16) {
        std::thread::scope(|s| {
            for &(log, step, after) in part {
                let out = &out;
                s.spawn(move || {
                    let t = open_seen(Model::PLUS, Slow::new(Shows::Row, Some(after as f64 / 1000.0)), log);
                    let mut first = t.1.clone();
                    let steps = if step == "until" {
                        first["until"] = json!({ "text": NEW[0] });
                        (first["max"], first["timeout_ms"]) = (json!(1), json!(14_000));
                        json!([first])
                    } else {
                        json!([first, { "do": "wait_for", "text": NEW[0], "timeout_ms": 14_000 }])
                    };
                    let from = Instant::now();
                    let (b, a) = t.0.batch(steps);
                    let more = (from.elapsed().as_millis() as i64) - after as i64;
                    out.lock().unwrap().push((log, step, after, a.images.len(), b.ok, more, format!("{b:?}")));
                });
            }
        });
    }
    let out = out.into_inner().unwrap();
    for log in [true, false] {
        for step in ["wait_for", "until"] {
            let v: Vec<_> = out.iter().filter(|o| o.0 == log && o.1 == step).collect();
            let mut ms: Vec<i64> = v.iter().filter(|o| o.4).map(|o| o.5).collect();
            ms.sort_unstable();
            println!("log {log}, {step}: {} of {} given, {:?} ms after the page came", ms.len(), v.len(), ms);
        }
    }
    let wrong: Vec<_> = out.iter().filter(|o| !o.4 || o.3 != 1).collect();
    assert!(wrong.is_empty(), "{wrong:?}");
}
