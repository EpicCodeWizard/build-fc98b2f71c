//! A page that comes late after a tap. On a phone an app was busy with its next page for 0.75 s after the tap, 50 times of 50,
//! and all that time the old one stood there. Whatever looks next has to see the new one.

mod common;

use std::time::{Duration, Instant};

use common::*;
use proto::*;
use serde_json::{Value, json};
use testkit::{Model, Page, Rect, Rgb, Scene, What};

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
            s.fill(Rect::new(x, 0.0, w, h), 0.0, Rgb(242, 242, 247));
            if self.field {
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
    let r = rig_on(model);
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
            let b = t.0.good(json!([t.1.clone(), { "do": "read" }]));
            let said = b.reads.join("\n");
            assert!(said.contains(NEW[0]) && !said.contains(OLD[0]), "{model:?} {shows:?}: {said}");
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

/// The answer comes before the page and says so; who looks at once sees the page all the same.
#[test]
fn a_page_after_two_and_a_half_seconds_is_in_the_next_look() {
    for (shows, word) in [(Shows::Row, COMING), (Shows::Button, COMING), (Shows::Nothing, NOTHING)] {
        for next in ["screen", "read"] {
            let t = open(Model::PLUS, Slow::new(shows, Some(2.5)));
            let b = t.0.good(json!([t.1.clone()]));
            assert!(!t.there() && t.says(&b, word), "{shows:?} {next}: {:?}", b.notes);
            if next == "screen" {
                t.0.screen(json!({ "force": true })).unwrap();
                assert!(t.there(), "{shows:?}");
            } else {
                let said = t.0.good(json!([{ "do": "read" }])).reads.join("\n");
                assert!(said.contains(NEW[0]) && !said.contains(OLD[0]), "{shows:?}: {said}");
            }
        }
    }
}

/// It comes in time, and stands still when our input is too long ago to explain it: with such a field it looks like something
/// that the user opened.
#[test]
fn a_late_page_with_a_message_field_is_not_taken_for_the_users() {
    for model in Model::ALL {
        for next in ["screen", "read"] {
            let t = open(model, Slow { field: true, ..Slow::new(Shows::Row, Some(2.8)) });
            t.0.good(json!([t.1.clone()]));
            assert!(!t.there());
            if next == "screen" {
                t.0.screen(json!({ "force": true })).unwrap_or_else(|e| panic!("{model:?}: {e:?}"));
            } else {
                let said = t.0.good(json!([{ "do": "read" }])).reads.join("\n");
                assert!(said.contains(NEW[0]) && !said.contains(OLD[0]), "{model:?}: {said}");
            }
            assert!(t.there(), "{model:?} {next}");
        }
    }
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

/// Until the page was read for the first time in this step. Times are counted from there, so that a slow PC changes nothing.
fn first_look(sim: &testkit::Sim) {
    let end = Instant::now() + Duration::from_secs(30);
    while Instant::now() < end && !sim.moments().iter().any(|m| matches!(m.what, What::Read { .. })) {
        std::thread::sleep(Duration::from_millis(3));
    }
}

/// So long `after` the first look the other page comes. What the step did, and each finger that came down though its picture was there.
fn over_two_places(step: Value, after: u64, alike: bool) -> (BatchResult, Vec<String>, (u32, usize, u32)) {
    let r = rig_alone(quick());
    r.sim.ui(|u| u.show(TwoPlaces::new(alike)));
    r.screen(json!({ "force": true })).unwrap();
    r.sim.shown();
    r.screen(json!({ "force": true })).unwrap();
    std::thread::sleep(Duration::from_millis(4000));
    let sim = r.sim.clone();
    r.sim.watch_taps();
    let user = std::thread::spawn(move || {
        first_look(&sim);
        std::thread::sleep(Duration::from_millis(after));
        sim.ui(|u| {
            let p = u.page::<TwoPlaces>();
            p.over = Some(p.now);
        });
        sim.mark("came");
    });
    let (b, _) = r.batch(json!([step]));
    user.join().unwrap();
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
            for after in (0..1200).step_by(60) {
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
            for (after, alike) in (0..720).step_by(40).flat_map(|t| [(t, false), (t, true)]) {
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
            for (after, alike) in (0..1000).step_by(40).flat_map(|t| [(t, false), (t, true)]) {
                let (step, wrong, all) = (step.clone(), &wrong, &all);
                s.spawn(move || {
                    let r = rig_alone(quick());
                    r.sim.ui(|u| u.show(Steps { over: None, now: 0.0, alike, taps: (0, 0) }));
                    r.screen(json!({ "force": true })).unwrap();
                    r.sim.shown();
                    r.screen(json!({ "force": true })).unwrap();
                    std::thread::sleep(Duration::from_millis(4000));
                    let sim = r.sim.clone();
                    r.sim.watch_taps();
                    let user = std::thread::spawn(move || {
                        first_look(&sim);
                        std::thread::sleep(Duration::from_millis(after));
                        sim.ui(|u| {
                            let p = u.page::<Steps>();
                            p.over = p.over.or(Some(p.now));
                        });
                        sim.mark("came");
                    });
                    let (b, _) = r.batch(json!([step]));
                    user.join().unwrap();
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
