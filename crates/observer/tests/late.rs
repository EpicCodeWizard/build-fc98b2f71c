//! A page that comes late after a tap. On a phone an app was busy with its next page for 0.75 s after the tap, 50 times of 50,
//! and all that time the old one stood there. Whatever looks next has to see the new one.

mod common;

use std::time::{Duration, Instant};

use common::*;
use pipe::Answer;
use proto::*;
use serde_json::{Value, json};
use testkit::{Model, PRIVATE, Page, Place, Rect, Rgb, Scene, What};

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

/// A list, and from some moment on another page with a button at the same place.
struct Turns {
    over: Option<f64>,
    now: f64,
    /// Taps on the list, and how long the other page had stood there for each tap on that.
    list: u32,
    other: Vec<f64>,
    label: &'static str,
}

impl Page for Turns {
    fn draw(&self, s: &mut Scene, (w, h): (f32, f32), _: f64) {
        let name = if self.over.is_some() { self.label } else { "Apples" };
        let other = self.over.is_some();
        s.fill(Rect::new(0.0, 0.0, w, h), 0.0, if other { Rgb(70, 80, 120) } else { Rgb(255, 255, 255) });
        s.centred(w / 2.0, 90.0, 17.0, if other { Rgb(255, 255, 255) } else { Rgb(20, 20, 20) }, true, if other { "Eve" } else { "Orchard" });
        let r = Rect::new(30.0, h * 0.5, w - 60.0, 50.0);
        s.fill(r, 12.0, if other { Rgb(255, 255, 255) } else { Rgb(242, 242, 247) });
        s.centred(w / 2.0, r.y + 32.0, 18.0, if other { Rgb(0, 122, 255) } else { Rgb(20, 20, 20) }, false, name);
        s.hit(r, 1);
    }
    fn tap(&mut self, hit: Option<u32>, _: (f32, f32), now: f64) {
        match (hit, self.over) {
            (Some(1), Some(t)) => self.other.push(now - t),
            (Some(1), None) => self.list += 1,
            _ => {}
        }
    }
    fn advance(&mut self, now: f64) {
        self.now = now;
    }
}

/// Each tap that was handed over although a picture with `word` had arrived before, by how much. One that arrives in the last 5 ms
/// can come between the look and the tap, as every step takes some time.
fn pressed_though_seen(sim: &testkit::Sim, word: &str) -> Vec<String> {
    let v = sim.moments();
    let mut wrong = Vec::new();
    for (i, m) in v.iter().enumerate().filter(|(_, m)| m.what == What::Down) {
        let there = v[..i].iter().rev().find_map(|o| if let What::Arrived { id, words, .. } = &o.what { (m.at - o.at > Duration::from_millis(5)).then_some((o.at, id, words)) } else { None });
        if let Some((at, id, _)) = there.filter(|p| p.2.iter().any(|w| w == word)) {
            wrong.push(format!("picture {id} with '{word}' had arrived {:.1} ms before the finger", (m.at - at).as_secs_f64() * 1000.0));
        }
    }
    wrong
}

/// What happened around the taps, in ms from the first mark on.
fn told(sim: &testkit::Sim, word: &str) -> String {
    let v = sim.moments();
    let Some(from) = v.iter().find(|m| matches!(m.what, What::Mark(_))).map(|m| m.at) else { return String::new() };
    let ms = |t: std::time::Instant| if t >= from { (t - from).as_secs_f64() * 1000.0 } else { -((from - t).as_secs_f64() * 1000.0) };
    let one = |m: &testkit::Moment| match &m.what {
        What::Arrived { id, of, words } => format!("picture {id} of {:.1}, {}", ms(*of), if words.iter().any(|w| w == word) { "NEW" } else { "old" }),
        What::Looked { id } => format!("looked at {id}"),
        w => format!("{w:?}"),
    };
    v.iter().filter(|m| ms(m.at) > -60.0).map(|m| format!("{:.1} {}", ms(m.at), one(m))).collect::<Vec<_>>().join(" | ")
}

/// Another page comes up by itself while a tap gets ready, long after our last input, at any moment of that. A tap that is on its way
/// can't be called back, but none may go out when a picture of the other page is there already, however long that is.
#[test]
fn a_tap_does_not_land_on_a_page_that_came_meanwhile() {
    let (late, window) = (std::sync::Mutex::new(Vec::new()), std::sync::Mutex::new(Vec::new()));
    let done = std::sync::atomic::AtomicU32::new(0);
    std::thread::scope(|s| {
        for label in ["Plums", "Send"] {
            for ms in (0..720).step_by(20) {
                let (late, window, done) = (&late, &window, &done);
                s.spawn(move || {
                    let r = rig_alone(quick());
                    r.sim.ui(|u| u.show(Turns { over: None, now: 0.0, list: 0, other: Vec::new(), label }));
                    r.screen(json!({ "force": true })).unwrap();
                    r.sim.shown();
                    r.screen(json!({ "force": true })).unwrap();
                    // nothing counts as ours any more
                    std::thread::sleep(Duration::from_millis(4000));
                    let sim = r.sim.clone();
                    r.sim.watch_taps();
                    let user = std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(ms));
                        sim.ui(|u| {
                            let p = u.page::<Turns>();
                            p.over = Some(p.now);
                        });
                        sim.mark("came");
                    });
                    let (b, _) = r.batch(json!([{ "do": "tap", "text": "Apples", "timeout_ms": 500 }]));
                    user.join().unwrap();
                    let (list, other) = r.sim.ui(|u| {
                        let p = u.page::<Turns>();
                        (p.list, p.other.clone())
                    });
                    let seen = pressed_though_seen(&r.sim, label);
                    done.fetch_add((list > 0) as u32, std::sync::atomic::Ordering::Relaxed);
                    println!("TIMES\t{label} {ms}\t{other:?}\t{seen:?}\t{}", told(&r.sim, label));
                    window.lock().unwrap().extend(other.iter().map(|t| (t * 1000.0).round() as u32));
                    if !seen.is_empty() {
                        late.lock().unwrap().push(format!("{label}, page after {ms} ms: {seen:?}"));
                    }
                    // nobody can close this last moment: the picture is behind by the time it takes to draw it, about 30 ms on a busy PC, the
                    // press takes 50 and the phone 20. Measured: up to 129
                    if other.iter().any(|t| *t > 0.15) {
                        late.lock().unwrap().push(format!("{label}, page after {ms} ms: tapped {other:?} s later"));
                    }
                    assert!(!b.ok || list + other.len() as u32 == 1, "{label} {ms}: {b:?}");
                });
            }
        }
    });
    let late = late.into_inner().unwrap();
    let mut window = window.into_inner().unwrap();
    window.sort();
    println!("WINDOW ms on the other page until the tap: {window:?}");
    println!("DONE {}", done.load(std::sync::atomic::Ordering::Relaxed));
    assert!(late.is_empty(), "{} of 72:\n{}", late.len(), late.join("\n"));
}

/// A row to pick up and one to put it on. The page that comes has the first word at the same place, and something else at the goal.
struct TwoPlaces {
    over: Option<f64>,
    now: f64,
    from: Option<(f32, f32)>,
    /// Drags on the first page, and on the other one, where each ended.
    mine: u32,
    other: Vec<(f32, f32)>,
    taps: u32,
    /// The other page has the same ground and the same rows, and everything else is new.
    alike: bool,
}

impl TwoPlaces {
    fn new(alike: bool) -> TwoPlaces {
        TwoPlaces { over: None, now: 0.0, from: None, mine: 0, other: Vec::new(), taps: 0, alike }
    }
}

impl Page for TwoPlaces {
    fn draw(&self, s: &mut Scene, (w, h): (f32, f32), _: f64) {
        let other = self.over.is_some();
        let (ground, ink) = if other && !self.alike { (Rgb(70, 80, 120), Rgb(255, 255, 255)) } else { (Rgb(255, 255, 255), Rgb(20, 20, 20)) };
        s.fill(Rect::new(0.0, 0.0, w, h), 0.0, ground);
        s.centred(w / 2.0, 90.0, 17.0, ink, true, if other { "Evening" } else { "Orchard" });
        if other && self.alike {
            s.fill(Rect::new(0.0, h * 0.52, w, h * 0.42), 0.0, Rgb(200, 120, 60));
        }
        for (y, t) in [(0.35, "Apples"), (0.65, if other && !self.alike { "Rubbish" } else { "Basket" })] {
            s.centred(w / 2.0, h * y, 20.0, ink, false, t);
            s.hit(Rect::new(30.0, h * y - 35.0, w - 60.0, 50.0), 1);
        }
    }
    fn tap(&mut self, _: Option<u32>, _: (f32, f32), _: f64) {
        self.taps += self.over.is_some() as u32;
    }
    fn drag(&mut self, p: (f32, f32), _: f64) {
        self.from = Some(p);
    }
    fn up(&mut self, p: (f32, f32), _: f64) {
        if self.from.take().is_some() {
            if self.over.is_some() { self.other.push(p) } else { self.mine += 1 }
        }
    }
    fn advance(&mut self, now: f64) {
        self.now = now;
    }
}

/// Taps on what was found on the old page, though a picture of the new one was there. The first text that was read tells where it was found.
fn chosen_before(sim: &testkit::Sim, word: &str) -> Vec<String> {
    let v = sim.moments();
    let new: std::collections::HashSet<u64> = v.iter().filter_map(|m| if let What::Arrived { id, words, .. } = &m.what { words.iter().any(|w| w == word).then_some(*id) } else { None }).collect();
    let seen = pressed_though_seen(sim, word);
    let first = v.iter().find_map(|m| if let What::Read { id } = m.what { Some(new.contains(&id)) } else { None });
    if first == Some(true) { Vec::new() } else { seen }
}

/// The first look. On a slow machine the phone doesn't say for a while whether it is locked.
fn answers(r: &Rig) {
    let end = Instant::now() + Duration::from_secs(60);
    while let Err(e) = r.screen(json!({ "force": true })) {
        assert!(e.code == Code::LockUnknown && Instant::now() < end, "{e:?}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// So many phones at a time. With two hundred the first picture of some doesn't come in time.
struct Slot;

static SLOTS: (std::sync::Mutex<u32>, std::sync::Condvar) = (std::sync::Mutex::new(24), std::sync::Condvar::new());

impl Slot {
    fn take() -> Slot {
        let mut n = SLOTS.1.wait_while(SLOTS.0.lock().unwrap(), |n| *n == 0).unwrap();
        *n -= 1;
        Slot
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        *SLOTS.0.lock().unwrap() += 1;
        SLOTS.1.notify_one();
    }
}

/// Before the call has looked at all.
const BEFORE: u64 = u64::MAX;
/// Longer than a call takes to press, on any machine.
const LONG_AFTER: u64 = 6000;

/// When the page turns: `after` so many ms from the first move of the pointer in this call. Then the goal has been chosen, and the press can't
/// have gone out yet, however slow the machine is. A set time from the start of the call would be all the way through on one machine and
/// not yet at the first look on another.
struct Turning(testkit::Sim, u32, u64);

impl Turning {
    /// Before the call.
    fn new(sim: &testkit::Sim, after: u64) -> Turning {
        Turning(sim.clone(), sim.inputs() - sim.nudges(), after)
    }
    fn wait(&self) {
        let end = Instant::now() + Duration::from_secs(30);
        while Instant::now() < end && self.0.inputs() - self.0.nudges() <= self.1 {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(self.2));
    }
}

/// So long `after` the first look the other page comes. What the step did, and each finger that came down though its picture was there.
fn over_two_places(step: Value, after: u64, alike: bool) -> (BatchResult, Vec<String>, (u32, usize, u32)) {
    let _slot = Slot::take();
    let r = rig_alone(quick());
    r.sim.ui(|u| u.show(TwoPlaces::new(alike)));
    answers(&r);
    r.sim.shown();
    r.screen(json!({ "force": true })).unwrap();
    std::thread::sleep(Duration::from_millis(4000));
    r.sim.watch_taps();
    let turn = |sim: &testkit::Sim| {
        sim.ui(|u| {
            let p = u.page::<TwoPlaces>();
            p.over = Some(p.now);
        });
        sim.mark("came");
    };
    let b = if after == BEFORE {
        turn(&r.sim);
        std::thread::sleep(Duration::from_millis(600));
        r.batch(json!([step])).0
    } else {
        let at = Turning::new(&r.sim, after);
        let user = std::thread::spawn(move || {
            at.wait();
            turn(&at.0);
        });
        let b = r.batch(json!([step])).0;
        user.join().unwrap();
        b
    };
    let did = r.sim.ui(|u| {
        let p = u.page::<TwoPlaces>();
        (p.mine, p.other.len(), p.taps)
    });
    let v = if alike { chosen_before(&r.sim, "Evening") } else { pressed_though_seen(&r.sim, "Evening") };
    (b, v, did)
}

/// 264: a drag has two places. If the page turns on the way to the first, the second is one of the old page, so nothing is picked up.
#[test]
fn a_drag_does_not_go_from_one_page_to_the_goal_of_another() {
    let (wrong, all) = (std::sync::Mutex::new(Vec::new()), std::sync::Mutex::new([0; 3]));
    std::thread::scope(|s| {
        for (kind, step) in [
            ("drag", json!({ "do": "drag", "from": { "text": "Apples" }, "to": { "text": "Basket" }, "timeout_ms": 500 })),
            ("lift", json!({ "do": "drag", "from": { "text": "Apples" }, "to": { "text": "Basket" }, "lift": true, "timeout_ms": 500 })),
            // the goal by its place: only the turn of the page can tell
            ("to a place", json!({ "do": "drag", "from": { "text": "Apples" }, "to": { "at": [295, 832] }, "timeout_ms": 500 })),
        ] {
            for after in (0..600).step_by(50).chain([800, 1200, 1800, LONG_AFTER]) {
                let (step, wrong, all) = (step.clone(), &wrong, &all);
                s.spawn(move || {
                    let (b, seen, did) = over_two_places(step, after, false);
                    println!("NEW {kind} {after} ms: ok {} {:?} {did:?} {seen:?}", b.ok, b.failed.as_ref().map(|f| f.error.code));
                    let mut n = all.lock().unwrap();
                    n[0] += did.0;
                    n[1] += did.1 as u32;
                    n[2] += (!b.ok && did.0 as usize + did.1 == 0) as u32;
                    if !seen.is_empty() {
                        wrong.lock().unwrap().push(format!("{kind}, page after {after} ms: {seen:?}"));
                    }
                });
            }
        }
    });
    let ([mine, other, refused], wrong) = (*all.lock().unwrap(), wrong.into_inner().unwrap());
    println!("NEW drags: {mine} on the first page, {other} within the last moment, {refused} refused");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(mine > 0 && refused > 0, "{mine} {refused}");
}

/// 264: `if`, an area and a number among several were meant for the page that was there then. A plain name is looked for again, and
/// then the answer says so.
#[test]
fn what_was_chosen_on_the_page_before_is_not_used_on_the_next() {
    let (wrong, said) = (std::sync::Mutex::new(Vec::new()), std::sync::atomic::AtomicU32::new(0));
    std::thread::scope(|s| {
        for (kind, step) in [
            ("if", json!({ "do": "tap", "text": "Apples", "if": { "text": "Orchard" }, "timeout_ms": 500 })),
            ("if at", json!({ "do": "tap", "at": [295, 448], "if": { "text": "Orchard" }, "timeout_ms": 500 })),
            ("nth", json!({ "do": "tap", "text": "Apples", "nth": 1, "timeout_ms": 500 })),
            ("region", json!({ "do": "tap", "text": "Apples", "region": [0, 256, 590, 640], "timeout_ms": 500 })),
            ("name", json!({ "do": "tap", "text": "Apples", "timeout_ms": 500 })),
        ] {
            // 269: also where the place looks the same on both pages, and only the rest tells them apart
            // between the pointer's move and a press by name lie only some hundredths of a second
            for (after, alike) in (0..60).step_by(4).chain((60..400).step_by(40)).chain([600, 1000]).flat_map(|t| [(t, false), (t, true)]) {
                let (step, wrong, said) = (step.clone(), &wrong, &said);
                s.spawn(move || {
                    let (b, seen, did) = over_two_places(step, after, alike);
                    let told = b.notes.iter().any(|n| n.contains("Another page came up"));
                    println!("NEW {kind} alike {alike} {after} ms: ok {} told {told} {did:?} {seen:?}", b.ok);
                    // looked for from the start on the other page, or not found there any more: that is an ordinary tap
                    if kind == "name" {
                        if told {
                            said.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                        if told && b.ok && did.2 == 0 {
                            wrong.lock().unwrap().push(format!("{after} ms: told, but no tap on that page: {b:?}"));
                        }
                    } else if told {
                        wrong.lock().unwrap().push(format!("{kind}, page after {after} ms: looked for again, {b:?}"));
                    } else if (alike || kind == "if" || kind == "if at") && !seen.is_empty() {
                        wrong.lock().unwrap().push(format!("{kind}, page after {after} ms: {seen:?}"));
                    }
                });
            }
        }
    });
    let wrong = wrong.into_inner().unwrap();
    for k in ["if,", "if at,", "nth,", "region,"] {
        println!("NEW wrong with {k} {}", wrong.iter().filter(|w| w.starts_with(k)).count());
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(said.into_inner() > 0, "it never had to look again, so this proves nothing");
}

/// A page with "Next", and the last one, which has a button of that name as well.
struct Steps {
    over: Option<f64>,
    now: f64,
    /// The last page looks quite different, or only below the button.
    alike: bool,
    taps: (u32, u32),
}

impl Page for Steps {
    fn draw(&self, s: &mut Scene, (w, h): (f32, f32), _: f64) {
        let last = self.over.is_some();
        let (ground, ink) = if last && !self.alike { (Rgb(70, 80, 120), Rgb(255, 255, 255)) } else { (Rgb(255, 255, 255), Rgb(20, 20, 20)) };
        s.fill(Rect::new(0.0, 0.0, w, h), 0.0, ground);
        s.centred(w / 2.0, 90.0, 17.0, ink, true, if last { "Summary" } else { "Question" });
        if last && self.alike {
            s.fill(Rect::new(0.0, h * 0.52, w, h * 0.42), 0.0, Rgb(200, 120, 60));
        }
        let r = Rect::new(30.0, h * 0.35 - 25.0, w - 60.0, 50.0);
        s.fill(r, 12.0, Rgb(0, 122, 255));
        s.centred(w / 2.0, r.y + 32.0, 18.0, Rgb(255, 255, 255), true, "Next");
        s.hit(r, 1);
    }
    fn tap(&mut self, hit: Option<u32>, _: (f32, f32), now: f64) {
        match (hit, self.over) {
            (Some(1), None) => (self.taps.0, self.over) = (self.taps.0 + 1, Some(now)),
            (Some(1), Some(_)) => self.taps.1 += 1,
            _ => {}
        }
    }
    fn advance(&mut self, now: f64) {
        self.now = now;
    }
}

/// 271: "tap Next until Summary". The last page comes by itself between the look for "Summary" and the press: then it is looked for
/// there first, and "Next" on that page is never pressed. The same with `expect`.
#[test]
fn a_goal_is_looked_for_again_when_the_page_turned_before_the_press() {
    let (wrong, all) = (std::sync::Mutex::new(Vec::new()), std::sync::Mutex::new((0, 0)));
    std::thread::scope(|s| {
        for (kind, step) in [
            ("until", json!({ "do": "tap", "text": "Next", "until": { "text": "Summary" }, "timeout_ms": 500 })),
            // 278: `if` was for the first page, and what `until` waits for never comes
            ("if", json!({ "do": "tap", "text": "Next", "if": { "text": "Question" }, "until": { "text": "Nowhere" }, "max": 1, "timeout_ms": 500 })),
            ("expect", json!({ "do": "tap", "text": "Next", "expect": { "text": "Summary" }, "timeout_ms": 1500 })),
        ] {
            for (after, alike) in (0..400).step_by(40).chain([600, 800, 1200, BEFORE, LONG_AFTER]).flat_map(|t| [(t, false), (t, true)]) {
                if after == BEFORE && kind == "expect" {
                    continue;
                }
                let (step, wrong, all) = (step.clone(), &wrong, &all);
                s.spawn(move || {
                    let _slot = Slot::take();
                    let r = rig_alone(quick());
                    r.sim.ui(|u| u.show(Steps { over: None, now: 0.0, alike, taps: (0, 0) }));
                    answers(&r);
                    r.sim.shown();
                    r.screen(json!({ "force": true })).unwrap();
                    std::thread::sleep(Duration::from_millis(4000));
                    r.sim.watch_taps();
                    let turn = |sim: &testkit::Sim| {
                        sim.ui(|u| {
                            let p = u.page::<Steps>();
                            p.over = p.over.or(Some(p.now));
                        });
                        sim.mark("came");
                    };
                    let b = if after == BEFORE {
                        turn(&r.sim);
                        std::thread::sleep(Duration::from_millis(600));
                        r.batch(json!([step])).0
                    } else {
                        let at = Turning::new(&r.sim, after);
                        let user = std::thread::spawn(move || {
                            at.wait();
                            turn(&at.0);
                        });
                        let b = r.batch(json!([step])).0;
                        user.join().unwrap();
                        b
                    };
                    let taps = r.sim.ui(|u| u.page::<Steps>().taps);
                    let seen = pressed_though_seen(&r.sim, "Summary");
                    println!("NEW {kind} alike {alike} {after} ms: ok {} {:?} {taps:?} {seen:?}", b.ok, b.failed.as_ref().map(|f| f.error.code));
                    let mut n = all.lock().unwrap();
                    n.0 += taps.0;
                    n.1 += (taps == (0, 0)) as u32;
                    if !seen.is_empty() {
                        wrong.lock().unwrap().push(format!("{kind}, alike {alike}, page after {after} ms: {taps:?} {seen:?}"));
                    }
                    if kind == "until" && !b.ok {
                        wrong.lock().unwrap().push(format!("{kind}, alike {alike}, page after {after} ms: {b:?}"));
                    }
                });
            }
        }
    });
    let ((first, none), wrong) = (*all.lock().unwrap(), wrong.into_inner().unwrap());
    println!("NEW goals: {first} pressed on the first page, {none} needed no press");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(first > 0 && none > 0);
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

/// 318: two pages with the same bars and the same button. The other one comes in white and fills row by row, or it comes in the place
/// where a film ran before.
struct Rows {
    /// The first page has a film until its first tap.
    film: bool,
    /// A film on both pages, all the time.
    runs_on: bool,
    /// Only a small place moves by itself, on both pages: the one where a swipe up begins.
    spot: bool,
    /// Fingers that came down on the second page, and how long it had stood there.
    late: Vec<f64>,
    /// All fingers that came down.
    downs: u32,
    over: Option<f64>,
    now: f64,
    taps: (u32, u32),
}

const COLOURS: [Rgb; 5] = [Rgb(40, 70, 130), Rgb(140, 60, 50), Rgb(60, 120, 80), Rgb(150, 120, 40), Rgb(90, 60, 130)];

impl Page for Rows {
    fn draw(&self, s: &mut Scene, (w, h): (f32, f32), now: f64) {
        let ink = Rgb(20, 20, 20);
        s.fill(Rect::new(0.0, 0.0, w, h), 0.0, Rgb(255, 255, 255));
        // in the film's place the new page has its title there, too, and all around it is as before
        let title = if self.over.is_some() { "Evening" } else { "Orchard" };
        s.centred(w / 2.0, 90.0, 17.0, ink, true, if self.film { "Garden" } else { title });
        let runs = self.runs_on || self.film && self.taps.0 == 0;
        for i in 0..5 {
            let came = self.over.is_none_or(|t| self.film || now - t >= [0.1, 0.25, 0.4, 0.5, 0.6][i]);
            let c = match self.over {
                _ if runs => COLOURS[(i + (now * 12.0) as usize) % 5],
                Some(_) => COLOURS[(i + 2) % 5],
                None => COLOURS[i],
            };
            if came {
                s.fill(Rect::new(0.0, 120.0 + i as f32 * 0.1 * h, w, 0.095 * h), 0.0, c);
            }
        }
        if self.film {
            s.text(40.0, 150.0, 20.0, Rgb(255, 255, 255), true, title);
        }
        for (i, t) in ["Apples", "Pears"].iter().enumerate() {
            let r = Rect::new(30.0, h * 0.72 + 66.0 * i as f32, w - 60.0, 50.0);
            s.fill(r, 12.0, Rgb(225, 225, 230));
            s.centred(w / 2.0, r.y + 32.0, 18.0, ink, false, t);
            s.hit(r, 1);
        }
        if self.spot {
            let n = (now * 12.0) as usize;
            for i in 0..4 {
                s.fill(Rect::new(w / 2.0 - 60.0 + 60.0 * (i % 2) as f32, h * 0.75 - 60.0 + 60.0 * (i / 2) as f32, 60.0, 60.0), 0.0, COLOURS[(i + n) % 5]);
            }
        }
    }
    fn tap(&mut self, _: Option<u32>, _: (f32, f32), _: f64) {
        if self.over.is_some() { self.taps.1 += 1 } else { self.taps.0 += 1 }
    }
    fn down(&mut self, _: (f32, f32), now: f64) {
        self.downs += 1;
        self.late.extend(self.over.map(|t| now - t));
    }
    fn advance(&mut self, now: f64) {
        self.now = now;
    }
    fn busy(&self, _: f64) -> bool {
        self.runs_on || self.spot || self.film && self.taps.0 == 0
    }
}

#[test]
fn a_page_that_fills_up_is_no_film() {
    let (wrong, first) = (std::sync::Mutex::new(Vec::new()), std::sync::atomic::AtomicU32::new(0));
    let (wrong, first) = (&wrong, &first);
    std::thread::scope(|s| {
        for film in [false, true] {
            // the second step of the film goes to another button, so that the pointer moves again
            let word = if film { "Pears" } else { "Apples" };
            for (kind, step) in [("if", json!({ "do": "tap", "text": word, "if": { "text": "Orchard" }, "timeout_ms": 500 })), ("nth", json!({ "do": "tap", "text": word, "nth": 1, "timeout_ms": 500 }))] {
                for after in (0..60).step_by(10).chain((60..400).step_by(40)).chain([600, LONG_AFTER]) {
                    let step = step.clone();
                    s.spawn(move || {
                        let _slot = Slot::take();
                        let r = rig_alone(quick());
                        r.sim.ui(|u| u.show(Rows { film, runs_on: false, spot: false, late: Vec::new(), downs: 0, over: None, now: 0.0, taps: (0, 0) }));
                        answers(&r);
                        std::thread::sleep(Duration::from_millis(if film { 500 } else { 4000 }));
                        r.sim.watch_taps();
                        let mut at = Turning::new(&r.sim, after);
                        let user = std::thread::spawn(move || {
                            let end = Instant::now() + Duration::from_secs(30);
                            while film && at.0.ui(|u| u.page::<Rows>().taps.0) == 0 && Instant::now() < end {
                                std::thread::sleep(Duration::from_millis(5));
                            }
                            at.1 = at.0.inputs() - at.0.nudges();
                            at.wait();
                            at.0.ui(|u| {
                                let p = u.page::<Rows>();
                                p.over = Some(p.now);
                            });
                            at.0.mark("came");
                        });
                        let steps = if film { json!([{ "do": "tap", "text": "Apples" }, step]) } else { json!([step]) };
                        let (b, _) = r.batch(steps);
                        user.join().unwrap();
                        let taps = r.sim.ui(|u| u.page::<Rows>().taps);
                        let seen = chosen_before(&r.sim, "Evening");
                        println!("NEW rows film {film} {kind} {after} ms: ok {} {taps:?} {seen:?}", b.ok);
                        first.fetch_add((taps.0 > film as u32) as u32, std::sync::atomic::Ordering::Relaxed);
                        if film && taps.0 == 0 || !seen.is_empty() {
                            wrong.lock().unwrap().push(format!("film {film}, {kind}, page after {after} ms: {taps:?} {seen:?} {:?}", b.failed));
                        }
                    });
                }
            }
        }
    });
    let wrong = wrong.lock().unwrap();
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
    assert!(first.load(std::sync::atomic::Ordering::Relaxed) > 0);
}

/// 319: a swipe without a start goes out over a film, too, but not on another page than the one `if` saw. The film is small, as over a
/// large one a step with `if` is refused anyway.
#[test]
fn a_swipe_over_a_film_stays_on_the_page_that_if_saw() {
    // it goes out where the page stays, and without `if` over the film as well
    let with_if = json!({ "do": "swipe", "direction": "up", "if": { "text": "Orchard" } });
    for (runs_on, spot, step) in [(false, false, with_if.clone()), (false, true, with_if), (true, false, json!({ "do": "swipe", "direction": "up" }))] {
        let r = rig_alone(quick());
        r.sim.ui(|u| u.show(Rows { film: false, runs_on, spot, late: Vec::new(), downs: 0, over: None, now: 0.0, taps: (0, 0) }));
        answers(&r);
        let (b, _) = r.batch(json!([step]));
        assert!(b.ok && r.sim.ui(|u| u.page::<Rows>().downs) == 1, "film {runs_on}, a small one {spot}: {b:?}");
    }
    let wrong = &std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for after in (0..100).step_by(20).chain((100..900).step_by(100)) {
            s.spawn(move || {
                let _slot = Slot::take();
                let r = rig_alone(quick());
                r.sim.ui(|u| u.show(Rows { film: false, runs_on: false, spot: true, late: Vec::new(), downs: 0, over: None, now: 0.0, taps: (0, 0) }));
                answers(&r);
                std::thread::sleep(Duration::from_millis(500));
                r.sim.watch_taps();
                let at = Turning::new(&r.sim, after);
                let user = std::thread::spawn(move || {
                    at.wait();
                    at.0.ui(|u| {
                        let p = u.page::<Rows>();
                        p.over = Some(p.now);
                    });
                    at.0.mark("came");
                });
                let (b, _) = r.batch(json!([{ "do": "swipe", "direction": "up", "if": { "text": "Orchard" }, "timeout_ms": 500 }]));
                user.join().unwrap();
                let late = r.sim.ui(|u| u.page::<Rows>().late.clone());
                println!("NEW swipe {after} ms: ok {} {:?} {late:?}", b.ok, b.failed.as_ref().map(|f| f.error.code));
                // the last picture before the finger can still be one of the old page
                if late.iter().any(|t| *t > 0.5) {
                    wrong.lock().unwrap().push(format!("page after {after} ms: {late:?} {:?}", b.failed));
                }
            });
        }
    });
    let wrong = wrong.lock().unwrap();
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
}
