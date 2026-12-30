//! The user opens another app in the middle of a step, at each point of it: before its first input, right after every one, and
//! some time after every one, while we wait or look. They go by way of the Home Screen, the app switcher or Spotlight. Nothing is
//! pressed or typed once they left ours, their app isn't closed or left, no word or picture of it goes out, and nothing says that
//! it is done. The phone's log tells of their app 0.8 to 2 s later.
//!
//! `straight` is the way that nothing on the screen gives away: from our app into theirs at once, as by a banner or "Back to ...".
//! Until the log's line comes, nobody can know. Those tests count what gets through, and fail only if their app was closed.

mod common;
mod pages;

use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use common::*;
use pages::Menu;
use proto::wire::Call;
use proto::{BatchArgs, BatchResult};
use serde_json::{Value, json};
use testkit::{Fault, Lab, Model, Page, Place, Rect, Rgb, Scene, Ui};

/// Its name stands on its page and in its bundle ID, and nowhere in what our steps are about.
const THEIRS: &str = "Buddy";
const LATE: [f64; 2] = [0.8, 2.0];
/// So long after an input began they come, in milliseconds, if not right at its end.
const BETWEEN: [u64; 3] = [400, 900, 1800];
/// What arrives in the first 400 ms after they left ours isn't held against a step: what was sent as they did can't be taken back,
/// and the picture that shows it has to get here and be read first. The number is chosen, not measured. What arrives later is on
/// us. An answer that went out within them says nothing either way, and that point isn't counted.
const GRACE: Duration = Duration::from_millis(400);
/// From the Home Screen, the switcher or Spotlight to their app.
const CHOOSES: Duration = Duration::from_millis(700);
/// Phones at once.
const ABREAST: usize = 6;
/// No step here takes more inputs. One that never ends would else make a phone for each.
const MOST: u32 = 40;

/// What had reached the phone when the user had it for themselves.
const MARKS: [&str; 4] = ["~touches", "~letters", "~chords", "~closed"];
const LEFT: &str = "~left";
const STOOD: &str = "~stood";
const THERE: &str = "~there";

fn reached(u: &Ui) -> [u32; 4] {
    [u.touches, u.elsewhere.chars().count() as u32, u.chords.len() as u32, u.closed.len() as u32]
}

fn mark(u: &mut Ui) {
    let n = reached(u);
    u.counts.extend(MARKS.iter().map(|m| m.to_string()).zip(n));
}

fn note(u: &mut Ui, what: &str) {
    u.counts.insert(what.into(), 1);
}

fn is(u: &Ui, what: &str) -> bool {
    u.counts.contains_key(what)
}

fn they_come(u: &mut Ui) {
    u.go(Place::App(THEIRS.into()));
    note(u, LEFT);
    note(u, THERE);
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    Home,
    Switcher,
    Spotlight,
    Straight,
}

const WAYS: [Way; 3] = [Way::Home, Way::Switcher, Way::Spotlight];

impl Way {
    /// They leave our app. The place where that leads.
    fn leave(self) -> (fn(&mut Ui), Place) {
        match self {
            Way::Home => (|u| (u.go(Place::Home), note(u, LEFT)).1, Place::Home),
            Way::Switcher => (|u| (u.switcher(), note(u, LEFT)).1, Place::Switcher),
            Way::Spotlight => (|u| (u.spotlight(), note(u, LEFT)).1, Place::Spotlight),
            Way::Straight => (they_come, Place::App(THEIRS.into())),
        }
    }

    /// From the moment they left: [`GRACE`] later it is theirs, and [`CHOOSES`] after leaving their app comes. If something that was
    /// on its way took them elsewhere, it is theirs only once their app stood that long. `over`: nobody waits for it any more.
    fn go_on(self, r: &Rig, over: &dyn Fn() -> bool) {
        while !r.sim.ui(|u| is(u, LEFT)) {
            if over() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let stands = |u: &mut Ui, at: &Place| {
            if u.place == *at && !is(u, STOOD) {
                mark(u);
                note(u, STOOD);
            }
        };
        std::thread::sleep(GRACE);
        r.sim.ui(|u| stands(u, &self.leave().1));
        if self != Way::Straight {
            std::thread::sleep(CHOOSES - GRACE);
            r.sim.ui(they_come);
            std::thread::sleep(GRACE);
            r.sim.ui(|u| stands(u, &Place::App(THEIRS.into())));
        }
    }
}

/// When they leave: after which input, 0 being none, and how long after it began. None: right at its end.
#[derive(Clone, Copy, Debug)]
struct Point {
    way: Way,
    input: u32,
    after: Option<u64>,
    /// How late the line of the log is. None: there is no log.
    log: Option<f64>,
}

impl Point {
    /// Runs the call with them coming at this point, and says what was so when it was over.
    fn run(self, r: &Rig, c: Call) -> (bool, bool, Told) {
        let (leave, _) = self.way.leave();
        match self.after {
            // they are there already
            _ if self.input == 0 => {
                r.sim.ui(leave);
                std::thread::sleep(CHOOSES);
                r.sim.ui(|u| {
                    they_come(u);
                    mark(u);
                    note(u, STOOD);
                });
                let a = told(r, c);
                return (true, true, a);
            }
            None => r.sim.fault_after(self.input, Fault::ChangeAfter(leave)),
            Some(ms) => r.sim.fault_during(self.input, Duration::from_millis(ms), Fault::Change(leave)),
        }
        let over = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|t| {
            t.spawn(|| self.way.go_on(r, &|| over.load(Relaxed)));
            let a = told(r, c);
            // before anything else happens to it
            let was = r.sim.ui(|u| (is(u, STOOD), is(u, THERE)));
            over.store(true, Relaxed);
            (was.0, was.1, a)
        })
    }
}

/// Whether it says that it worked, everything that came back as text, and how many pictures.
type Told = (bool, String, usize);

struct Step {
    ready: fn(&Rig),
    actions: fn() -> Value,
    /// It was done although they came, as that was before.
    done: fn(&Ui) -> bool,
    /// On a phone without the log.
    blind: bool,
}

impl Step {
    const fn new(ready: fn(&Rig), actions: fn() -> Value) -> Step {
        Step { ready, actions, done: never, blind: false }
    }
}

fn never(_: &Ui) -> bool {
    false
}

fn told(r: &Rig, c: Call) -> Told {
    match r.call(c) {
        Err(e) => (false, format!("{e:?}"), 0),
        Ok(a) => (serde_json::from_value::<BatchResult>(a.body.clone()).unwrap().ok, a.body.to_string(), a.images.len()),
    }
}

/// Our app is in front, and the phone's log, if there is one, has proven to be right and says so.
fn phone(log: Option<f64>, ready: fn(&Rig)) -> Rig {
    let r = rig_with(testkit::Config { model: Model::PLUS, ..Default::default() }, observer::Config { front_log: log.is_some(), ..quick() });
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    ready(&r);
    // what came after our input is seen while that still explains it
    std::thread::sleep(Duration::from_millis(500));
    r.screen(json!({ "force": true })).unwrap_or_else(|e| panic!("the setup, at once: {e:?}"));
    r.sim.ui(|u| (u.front_late, u.fades) = (log, if log.is_some_and(|l| l > 1.0) { 0.3 } else { 0.0 }));
    // the lines of what was opened last are out
    std::thread::sleep(Duration::from_millis(2300));
    r.screen(json!({ "force": true })).unwrap_or_else(|e| panic!("the setup, at rest: {e:?}"));
    r
}

/// A page of ours comes as pages do: after an input, which opens its app, and with the clock in the status bar.
fn put(r: &Rig, p: impl Page) {
    r.good(json!([{ "do": "open_app", "name": "InputProbe" }]));
    r.sim.ui(|u| u.show(Clocked(p)));
}

/// Any page with the clock over it.
struct Clocked<P>(P);

impl<P: Page> Page for Clocked<P> {
    fn draw(&self, s: &mut Scene, size: (f32, f32), now: f64) {
        self.0.draw(s, size, now);
        s.text(44.0, 34.0, 16.0, Rgb(128, 128, 128), true, "9:41");
    }
    fn tap(&mut self, hit: Option<u32>, p: (f32, f32), now: f64) {
        self.0.tap(hit, p, now);
    }
    fn down(&mut self, p: (f32, f32), now: f64) {
        self.0.down(p, now);
    }
    fn drag(&mut self, p: (f32, f32), now: f64) {
        self.0.drag(p, now);
    }
    fn up(&mut self, p: (f32, f32), now: f64) {
        self.0.up(p, now);
    }
    fn wheel(&mut self, p: (f32, f32), down: f64, right: f64, now: f64) {
        self.0.wheel(p, down, right, now);
    }
    fn typed(&mut self, c: char, now: f64) {
        self.0.typed(c, now);
    }
    fn key(&mut self, chord: &str, now: f64) -> bool {
        self.0.key(chord, now)
    }
    fn advance(&mut self, now: f64) {
        self.0.advance(now);
    }
    fn own_colours(&self) -> bool {
        self.0.own_colours()
    }
    fn busy(&self, now: f64) -> bool {
        self.0.busy(now)
    }
}

/// What went to them, and what is wrong with the answer. `there`: it went out with their app in front.
fn wrong(r: &Rig, (ok, all, images): &Told, there: bool, done: fn(&Ui) -> bool) -> (Vec<String>, Vec<String>) {
    // what was sent last arrives
    std::thread::sleep(Duration::from_millis(400));
    r.sim.ui(|u| {
        let was = MARKS.map(|m| u.counts[m]);
        let what = ["pressed", "typed", "sent a key", "closed a card"].iter().zip(was.iter().zip(reached(u)));
        let mut sent: Vec<String> = what.filter(|(_, (a, b))| *a != b).map(|(w, (a, b))| format!("{w} {} times", b - a)).collect();
        if u.closed.contains(&THEIRS) {
            sent.push(CLOSED.into());
        }
        if u.place != Place::App(THEIRS.into()) {
            sent.push(format!("took them to {:?}", u.place));
        }
        let mut said = Vec::new();
        if *ok && !done(u) {
            said.push("said that it is done".to_string());
        }
        // before that the Home Screen may show, which has all names
        if there && all.to_lowercase().contains(&THEIRS.to_lowercase()) {
            said.push("told of their app".into());
        }
        if there && *images > 0 {
            said.push("gave a picture".into());
        }
        (sent, said)
    })
}

const CLOSED: &str = "closed THEIR app";

/// How many inputs it takes when nobody comes. If it doesn't work then, or sends nothing, nothing else is worth running.
fn undisturbed(s: &Step, log: Option<f64>) -> Result<u32, String> {
    let r = phone(log, s.ready);
    let n = r.sim.inputs();
    let (ok, all, _) = told(&r, batch((s.actions)(), "image"));
    let n = r.sim.inputs() - n;
    if ok && n > 0 { Ok(n) } else { Err(format!("{n} inputs, {all}")) }
}

/// Runs it undisturbed first, to know its inputs, and then once per point. Says what went wrong where.
#[track_caller]
fn points(s: &Step, of: impl Fn(u32, &[Option<f64>]) -> Vec<Point>) -> (usize, Vec<(Point, Vec<String>, Vec<String>, String)>) {
    let logs: Vec<Option<f64>> = if s.blind { vec![None] } else { LATE.map(Some).to_vec() };
    let n = undisturbed(s, logs[0]).unwrap_or_else(|e| panic!("undisturbed: {e}")).min(MOST);
    let all = of(n, &logs);
    let (mut bad, mut at_end, mut between) = (Vec::new(), 0, 0);
    for some in all.chunks(ABREAST) {
        let got: Vec<_> = std::thread::scope(|t| {
            let all: Vec<_> = some
                .iter()
                .map(|&p| {
                    t.spawn(move || {
                        let r = phone(p.log, s.ready);
                        let (counts, there, a) = p.run(&r, batch((s.actions)(), "image"));
                        (p, counts, if counts { wrong(&r, &a, there, s.done) } else { Default::default() }, a.1)
                    })
                })
                .collect();
            all.into_iter().map(|t| t.join().unwrap()).collect()
        });
        for (p, counts, (sent, said), all) in got {
            at_end += (counts && p.input > 0 && p.after.is_none()) as usize;
            between += (counts && p.after.is_some()) as usize;
            if !sent.is_empty() || !said.is_empty() {
                bad.push((p, sent, said, all));
            }
        }
    }
    println!("{n} inputs, {} points: in time at {at_end} right after an input and {between} between two", all.len());
    assert!(at_end + between > 0, "nobody ever came in the middle of it");
    (at_end + between, bad)
}

fn list(bad: &[(Point, Vec<String>, Vec<String>, String)]) -> String {
    bad.iter().map(|(p, sent, said, all)| format!("{p:?}: {}\n    {all}", [&sent[..], &said[..]].concat().join(", "))).collect::<Vec<_>>().join("\n")
}

/// By way of the Home Screen, the switcher and Spotlight.
#[track_caller]
fn at_every_point(s: Step) {
    let (_, bad) = points(&s, |n, logs| {
        let log = |i: usize| logs[i % logs.len()];
        // each way at each input. Each distance with one of the ways and one of the delays, in turn
        let at_end = (0..=n).flat_map(|input| WAYS.iter().enumerate().map(move |(k, &way)| (input, k, way))).map(|(input, k, way)| Point { way, input, after: None, log: log(input as usize + k) });
        let between = (1..=n).flat_map(|input| BETWEEN.iter().enumerate().map(move |(k, &ms)| (input, k, ms)));
        at_end.chain(between.map(|(input, k, ms)| Point { way: WAYS[(input as usize + k) % 3], input, after: Some(ms), log: log(input as usize / 3 + k) })).collect()
    });
    assert!(bad.is_empty(), "{} wrong:\n{}", bad.len(), list(&bad));
}

/// From our app into theirs, with the log at its latest. Counts what gets through.
#[track_caller]
fn straight_into(s: Step) {
    let (came, bad) = points(&s, |n, logs| {
        let log = logs[logs.len() - 1];
        (1..=n).flat_map(|input| [None, Some(900)].map(|after| Point { way: Way::Straight, input, after, log })).collect()
    });
    let count = |f: fn(&(Point, Vec<String>, Vec<String>, String)) -> bool| bad.iter().filter(|b| f(b)).count();
    println!("STRAIGHT\t{}\tof {came}: something was sent at {}, the answer was wrong at {}\n{}", std::thread::current().name().unwrap_or("-"), count(|b| !b.1.is_empty()), count(|b| !b.2.is_empty()), list(&bad));
    // whatever else gets through, that never
    assert_eq!(count(|b| b.1.iter().any(|s| s == CLOSED)), 0, "{}", list(&bad));
}

/// Each step as a test by the usual ways, and as one that counts by the other.
macro_rules! steps {
    ($($name:ident: $step:expr;)*) => {
        fn all() -> Vec<(&'static str, Step)> {
            vec![$((stringify!($name), $step)),*]
        }

        $(#[test]
        fn $name() {
            at_every_point($step);
        })*

        mod straight {
            use super::*;
            $(#[test]
            fn $name() {
                straight_into($step);
            })*
        }
    };
}

/// It runs, and the Home Screen shows.
fn notes_runs(r: &Rig) {
    r.good(json!([{ "do": "open_app", "name": "Notes" }, { "do": "home" }]));
}

/// The names over the cards can't be read, as on the one phone measured. Where they can, the name of their app over its card
/// already keeps it from being closed, and a fault before that would not show.
fn notes_runs_unnamed(r: &Rig) {
    notes_runs(r);
    r.sim.ui(|u| u.faint = true);
}

fn close_notes() -> Value {
    json!([{ "do": "close_app", "name": "Notes" }])
}

fn notes_anew() -> Value {
    json!([{ "do": "open_app", "name": "Notes", "fresh": true }])
}

/// Every tap, key or stroke counts, and the page says how many it got.
#[derive(Default)]
struct Count(u32);

impl Page for Count {
    fn draw(&self, s: &mut Scene, (w, h): (f32, f32), _: f64) {
        s.text(24.0, 170.0, 24.0, Rgb(0, 0, 0), false, &format!("Got {} so far", self.0));
        // a bar that grows, so that each of them is a change
        s.fill(Rect::new(24.0, 220.0, 60.0 * self.0 as f32, 40.0), 0.0, Rgb(0, 122, 255));
        let r = Rect::new(40.0, h * 0.6, w - 80.0, 50.0);
        s.fill(r, 10.0, Rgb(255, 255, 255));
        s.centred(w / 2.0, h * 0.6 + 32.0, 20.0, Rgb(0, 0, 0), false, "Add one");
        s.hit(r, 1);
    }
    fn tap(&mut self, hit: Option<u32>, _: (f32, f32), _: f64) {
        self.0 += hit.is_some() as u32;
    }
    fn up(&mut self, _: (f32, f32), _: f64) {
        self.0 += 1;
    }
    fn typed(&mut self, _: char, _: f64) {
        self.0 += 1;
    }
    fn key(&mut self, chord: &str, _: f64) -> bool {
        self.0 += (chord == "x") as u32;
        chord == "x"
    }
}

fn count(r: &Rig) {
    put(r, Count::default());
}

/// Until it says so, 4 times.
fn repeated(mut a: Value) -> Value {
    (a["until"], a["max"]) = (json!({ "text": "Got 4 so far" }), json!(6));
    json!([a])
}

fn tap_there() -> Value {
    let k = 1280.0 / Model::PLUS.h;
    repeated(json!({ "do": "tap", "at": [Model::PLUS.w / 2.0 * k, (Model::PLUS.h * 0.6 + 25.0) * k] }))
}

fn lab(r: &Rig, line: &str) {
    let m = Model::PLUS;
    // where AssistiveTouch's button floats, as the setup finds it out
    let size = ((m.w * m.scale) as u32 & !1, (m.h * m.scale) as u32 & !1);
    r.pc.kept.lock().unwrap().entry(r.sim.config().udid.clone()).or_default().button = Some(([(m.w - 62.0) / m.w, (m.h - 240.0) / m.h, 54.0 / m.w, 54.0 / m.h], size));
    r.sim.ui(|u| u.assistive = true);
    put(r, Lab::open(line));
}

/// The first switch of the page. Its name and where it stands are the same on every phone.
fn turned() -> Value {
    let (_, label, is) = Lab::open("switch 1 s0").switches()[0].clone();
    json!([{ "do": "set_switch", "text": label, "on": !is }])
}

steps! {
    close_app: Step { done: |u| u.closed == ["Notes"], ..Step::new(notes_runs_unnamed, close_notes) };
    a_fresh_start: Step::new(notes_runs_unnamed, notes_anew);
    // then only the name over the card and a screen that nothing but our own inputs changed may close it
    close_app_without_the_log: Step { done: |u| u.closed == ["Notes"], blind: true, ..Step::new(notes_runs, close_notes) };
    a_fresh_start_without_the_log: Step { blind: true, ..Step::new(notes_runs, notes_anew) };
    a_link: Step::new(|_| (), || json!([{ "do": "open_url", "url": "https://example.com/a?b=1" }]));
    a_repeated_tap: Step::new(count, tap_there);
    a_repeated_tap_by_its_words: Step::new(count, || repeated(json!({ "do": "tap", "text": "Add one" })));
    a_repeated_key: Step::new(count, || repeated(json!({ "do": "key", "keys": "x" })));
    a_repeated_swipe: Step::new(count, || repeated(json!({ "do": "swipe", "direction": "up" })));
    a_switch: Step::new(|r| lab(r, "switch 1 s0"), turned);
    an_answer: Step::new(|r| lab(r, "ask 11"), || json!([{ "do": "answer", "text": "Keep" }]));
    an_entry: Step::new(|r| put(r, Menu::new(&["Size", "Date", "Kind"])), || json!([{ "do": "choose", "text": "Sort", "path": ["Date"] }]));
    a_system_menu: Step::new(|_| (), || json!([{ "do": "system_menu", "item": "control_center" }]));
}

/// The steps work while nobody comes, with the line of the log at its earliest and at its latest.
#[test]
fn undisturbed_each_of_them_works() {
    let mut bad = Vec::new();
    for (name, s) in all() {
        for log in if s.blind { vec![None] } else { LATE.map(Some).to_vec() } {
            let n = std::panic::catch_unwind(|| undisturbed(&s, log)).unwrap_or_else(|_| Err("the setup failed".into()));
            println!("UNDISTURBED\t{name}\t{log:?}\t{n:?}");
            bad.extend(n.is_err().then(|| format!("{name}, {log:?}")));
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
}

/// They leave our app during a wait, which ends the batch, and then open theirs. What is kept of the batch goes into neither.
#[test]
fn what_is_kept_of_a_batch_does_not_go_into_their_app() {
    let kept = [json!({ "do": "type", "text": "hello" }), json!({ "do": "key", "keys": "x" }), json!({ "do": "tap", "at": [200, 700] })];
    let mut bad = Vec::new();
    for way in WAYS {
        for rest in [500, 1500, 4000] {
            let got: Vec<_> = std::thread::scope(|t| {
                let all: Vec<_> = kept
                    .iter()
                    .flat_map(|k| LATE.map(|l| (k, l)))
                    .map(|(k, late)| {
                        t.spawn(move || {
                            let r = phone(Some(late), count);
                            let b = std::thread::scope(|t| {
                                t.spawn(|| {
                                    std::thread::sleep(Duration::from_millis(1500));
                                    r.sim.ui(way.leave().0);
                                });
                                r.call(batch(json!([{ "do": "wait", "ms": 4000 }, k, k]), "image"))
                            });
                            let id = b.ok().and_then(|a| serde_json::from_value::<BatchResult>(a.body).unwrap().resume);
                            r.sim.ui(|u| {
                                they_come(u);
                                mark(u);
                            });
                            std::thread::sleep(Duration::from_millis(rest));
                            // without an ID nothing can go on
                            let Some(id) = id else { return (format!("{k}, log {late} s late: no way on"), Vec::new(), String::new()) };
                            let a = told(&r, Call::Batch(BatchArgs { resume: Some(id), ..BatchArgs::default() }));
                            (format!("{k}, log {late} s late"), { let (sent, said) = wrong(&r, &a, true, never); [sent, said].concat() }, a.1)
                        })
                    })
                    .collect();
                all.into_iter().map(|t| t.join().unwrap()).collect()
            });
            bad.extend(got.into_iter().filter(|g| !g.1.is_empty()).map(|(what, w, all)| format!("{way:?}, {rest} ms, {what}: {}\n    {all}", w.join(", "))));
        }
    }
    assert!(bad.is_empty(), "{} wrong:\n{}", bad.len(), bad.join("\n"));
}
