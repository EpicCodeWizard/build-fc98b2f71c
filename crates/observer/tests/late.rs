//! A page that comes late after a tap. On a phone an app was busy with its next page for 0.75 s after the tap, 50 times of 50,
//! and all that time the old one stood there. Whatever looks next has to see the new one.

mod common;

use std::time::{Duration, Instant};

use common::*;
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
            let t = open(Model::PLUS, Slow::new(shows, Some(2.5)));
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

/// It comes in time, and stands still when our input is too long ago to explain it: with such a field it looks like something
/// that the user opened. The phone's log tells them apart. Without it nobody can, and it is held back.
#[test]
fn a_late_page_with_a_message_field_is_not_taken_for_the_users() {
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
        let e = t.0.screen(json!({ "force": true })).map(|v| v.1.body).unwrap_err();
        assert!(e.code == Code::Interrupted, "{model:?} without the log: {e:?}");
    }
}

/// The user pulls Spotlight open while a tap of ours that opened nothing is still waited for. Nobody may take that for its page.
#[test]
fn what_the_user_opens_meanwhile_is_no_late_page() {
    std::thread::scope(|s| {
        for after in [1400, 2500, 4000] {
            for what in ["Spotlight", "switcher", "notifications"] {
                s.spawn(move || {
                    let t = open(Model::PLUS, Slow::new(Shows::Nothing, None));
                    // something the switcher has cards of
                    let (sim, opened) = (t.0.sim.clone(), std::sync::Arc::new(std::sync::Mutex::new(None::<Instant>)));
                    let when = opened.clone();
                    let user = std::thread::spawn(move || {
                        let from = Instant::now();
                        // a tap that never comes is told by the batch
                        while from.elapsed() < Duration::from_secs(20) && sim.ui(|u| u.page::<Slow>().tapped.is_none()) {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        std::thread::sleep(Duration::from_millis(after));
                        sim.ui(|u| match what {
                            "Spotlight" => u.spotlight(),
                            "switcher" => u.switcher(),
                            _ => u.go(Place::NotificationCenter),
                        });
                        *when.lock().unwrap() = Some(Instant::now());
                    });
                    let mut said = Vec::new();
                    let (b, a) = t.0.batch_observe(json!([t.1.clone()]), "text");
                    assert!(t.0.sim.ui(|u| u.page::<Slow>().tapped.is_some()), "{what} after {after} ms: {b:?}");
                    said.push(format!("{b:?} {}", a.body));
                    let from = Instant::now();
                    while from.elapsed() < Duration::from_millis(after + 2500) {
                        // it has faded in by then
                        let up = opened.lock().unwrap().is_some_and(|o| o.elapsed() > Duration::from_millis(400));
                        said.push(match t.0.screen(json!({ "detail": "text" })) {
                            Ok((_, a)) if up => panic!("{what} after {after} ms: an answer while it was open: {}", a.body),
                            Ok((_, a)) => a.body.to_string(),
                            Err(e) => format!("{e:?}"),
                        });
                    }
                    user.join().unwrap();
                    let out = said.iter().find(|a| PRIVATE.iter().any(|p| a.contains(p)));
                    assert!(out.is_none(), "{what} after {after} ms: {out:?}");
                    assert!(said.last().unwrap().contains("user seems to be using"), "{what} after {after} ms: {:?}", said.last());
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
