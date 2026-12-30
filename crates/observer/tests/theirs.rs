//! The user opens another app in the middle of a step, at each point of it: before its first input, right after every one, and
//! some time after every one, while we wait or look. Nothing is pressed or typed in their app, it isn't closed or left, no word or picture of it goes out, and nothing says that it
//! is done. The phone's log tells of their app 0.8 to 2 s later.

mod common;
mod pages;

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
/// Nobody can take back what was sent as they came, and a picture takes its time. What arrives so long after that is on us.
const GRACE: Duration = Duration::from_millis(400);
/// Phones at once.
const ABREAST: usize = 6;
/// No step here takes more inputs. One that never ends would else make a phone for each.
const MOST: u32 = 40;

/// What had reached the phone when the user opened their app.
const MARKS: [&str; 4] = ["~touches", "~letters", "~chords", "~closed"];

const STOOD: &str = "~stood";
const SWEPT: &str = "~swept";

fn reached(u: &Ui) -> [u32; 4] {
    [u.touches, u.elsewhere.chars().count() as u32, u.chords.len() as u32, u.closed.len() as u32]
}

fn mark(u: &mut Ui) {
    let n = reached(u);
    u.counts.extend(MARKS.iter().map(|m| m.to_string()).zip(n));
}

fn they_come(u: &mut Ui) {
    mark(u);
    u.go(Place::App(THEIRS.into()));
}

/// [`GRACE`] after they came at any moment. What was on its way has arrived, and counts no more; a Home among it took them out,
/// and then the rest says nothing.
fn they_stand(u: &mut Ui) {
    mark(u);
    u.counts.insert(if u.place == Place::App(THEIRS.into()) { STOOD } else { SWEPT }.into(), 1);
}

/// None: they never came.
fn before(u: &Ui) -> Option<[u32; 4]> {
    let n = MARKS.map(|m| u.counts.get(m).copied());
    n[0].map(|_| n.map(|n| n.unwrap_or(0)))
}

/// When they come: after which input, 0 being none, and how long after it began. None: right at its end.
#[derive(Clone, Copy, Debug)]
struct Point {
    input: u32,
    after: Option<u64>,
    /// How late the line of the log is. None: there is no log.
    log: Option<f64>,
}

impl Point {
    fn set(self, r: &Rig) {
        match self.after {
            _ if self.input == 0 => r.sim.ui(they_come),
            None => r.sim.fault_after(self.input, Fault::ChangeAfter(they_come)),
            Some(ms) => {
                let ms = Duration::from_millis(ms);
                r.sim.fault_during(self.input, ms, Fault::Change(they_come));
                r.sim.fault_during(self.input, ms + GRACE, Fault::Change(they_stand));
            }
        }
    }

    /// Whether they were there before the answer went out, for so long that it has to know.
    fn counts(self, r: &Rig) -> bool {
        r.sim.ui(|u| before(u).is_some() && (self.input == 0 || self.after.is_none() || u.counts.contains_key(STOOD)))
    }
}

struct Step {
    ready: fn(&Rig),
    actions: fn() -> Value,
    /// It was done although they came, as that was before.
    done: fn(&Ui) -> bool,
}

fn never(_: &Ui) -> bool {
    false
}

/// Everything that came back, as text, and whether it says that it worked.
fn told(r: &Rig, c: Call) -> (bool, String, usize) {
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
    r.sim.ui(|u| (u.front_late, u.fades) = (log, if log.is_some_and(|l| l > 1.0) { 0.3 } else { 0.0 }));
    // the lines of what was opened last are out
    std::thread::sleep(Duration::from_millis(2300));
    r.screen(json!({ "force": true })).unwrap();
    r
}

/// What is wrong once the call is over, if they came at all.
fn wrong(r: &Rig, (ok, all, images): &(bool, String, usize), done: fn(&Ui) -> bool) -> Vec<String> {
    // what was sent last arrives
    std::thread::sleep(Duration::from_millis(400));
    r.sim.ui(|u| {
        let Some(was) = before(u) else { return Vec::new() };
        let mut v: Vec<String> = ["pressed", "typed", "sent a key", "closed a card"].iter().zip(was.iter().zip(reached(u))).filter(|(_, (a, b))| *a != b).map(|(w, (a, b))| format!("{w} {} times", b - a)).collect();
        if u.closed.contains(&THEIRS) {
            v.push("closed THEIR app".into());
        }
        if u.place != Place::App(THEIRS.into()) {
            v.push(format!("took them to {:?}", u.place));
        }
        if *ok && !done(u) {
            v.push("said that it is done".into());
        }
        if all.to_lowercase().contains(&THEIRS.to_lowercase()) {
            v.push("told of their app".into());
        }
        if *images > 0 {
            v.push("gave a picture".into());
        }
        v
    })
}

/// Runs it undisturbed first, to know its inputs, and then once per point.
#[track_caller]
fn at_every_point(s: Step) {
    points(s, &LATE.map(Some));
}

#[track_caller]
fn points(s: Step, logs: &[Option<f64>]) {
    let r = phone(logs[0], s.ready);
    let n = r.sim.inputs();
    let (ok, all, _) = told(&r, batch((s.actions)(), "image"));
    assert!(ok, "undisturbed: {all}");
    let n = (r.sim.inputs() - n).min(MOST);
    assert!(n > 0, "it sent nothing");
    drop(r);
    let mut all: Vec<Point> = (0..=n).flat_map(|input| logs.iter().map(move |&log| Point { input, after: None, log })).collect();
    // each distance with one of the delays, in turn
    all.extend((1..=n).flat_map(|input| BETWEEN.iter().enumerate().map(move |(k, &ms)| Point { input, after: Some(ms), log: logs[(input as usize + k) % logs.len()] })));
    let (mut bad, mut at_end, mut between) = (Vec::new(), 0, 0);
    for some in all.chunks(ABREAST) {
        let got: Vec<_> = std::thread::scope(|t| {
            let all: Vec<_> = some
                .iter()
                .map(|&p| {
                    let s = &s;
                    t.spawn(move || {
                        let r = phone(p.log, s.ready);
                        p.set(&r);
                        let a = told(&r, batch((s.actions)(), "image"));
                        // before anything else happens to it
                        let counts = p.counts(&r);
                        (p, counts, if counts { wrong(&r, &a, s.done) } else { Vec::new() }, a.1)
                    })
                })
                .collect();
            all.into_iter().map(|t| t.join().unwrap()).collect()
        });
        for (p, counts, w, all) in got {
            at_end += (counts && p.input > 0 && p.after.is_none()) as u32;
            between += (counts && p.after.is_some()) as u32;
            if !w.is_empty() {
                bad.push(format!("{p:?} of {n}: {}\n    {all}", w.join(", ")));
            }
        }
    }
    println!("{n} inputs, {} points: they were there in time at {at_end} right after an input and {between} between two, {} wrong", all.len(), bad.len());
    assert!(at_end > 0 && between > 0, "nobody ever came in the middle of it: {at_end}, {between}");
    assert!(bad.is_empty(), "{} of {} wrong:\n{}", bad.len(), all.len(), bad.join("\n"));
}

/// It runs, and the Home Screen shows.
fn notes_runs(r: &Rig) {
    r.good(json!([{ "do": "open_app", "name": "Notes" }, { "do": "home" }]));
}

#[test]
fn close_app_closes_nothing_of_theirs() {
    at_every_point(Step { ready: notes_runs, actions: || json!([{ "do": "close_app", "name": "Notes" }]), done: |u| u.closed == ["Notes"] });
}

#[test]
fn a_fresh_start_closes_nothing_of_theirs() {
    at_every_point(Step { ready: notes_runs, actions: || json!([{ "do": "open_app", "name": "Notes", "fresh": true }]), done: never });
}

/// Then only the name over the card and a screen that nothing but our own inputs changed may close it.
#[test]
fn without_the_log_nothing_of_theirs_is_closed() {
    points(Step { ready: notes_runs, actions: || json!([{ "do": "close_app", "name": "Notes" }]), done: |u| u.closed == ["Notes"] }, &[None]);
}

#[test]
fn without_the_log_a_fresh_start_closes_nothing_of_theirs() {
    points(Step { ready: notes_runs, actions: || json!([{ "do": "open_app", "name": "Notes", "fresh": true }]), done: never }, &[None]);
}

#[test]
fn a_link_gives_no_word_of_their_app() {
    at_every_point(Step { ready: |_| (), actions: || json!([{ "do": "open_url", "url": "https://example.com/a?b=1" }]), done: never });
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
}

fn count(r: &Rig) {
    r.sim.ui(|u| u.show(Count::default()));
}

/// Until it says so, 4 times.
fn repeated(mut a: Value) -> Value {
    (a["until"], a["max"]) = (json!({ "text": "Got 4 so far" }), json!(6));
    json!([a])
}

#[test]
fn a_repeated_tap_stops_at_their_app() {
    at_every_point(Step {
        ready: count,
        actions: || {
            let k = 1280.0 / Model::PLUS.h;
            repeated(json!({ "do": "tap", "at": [Model::PLUS.w / 2.0 * k, (Model::PLUS.h * 0.6 + 25.0) * k] }))
        },
        done: never,
    });
}

#[test]
fn a_repeated_tap_by_its_words_stops_at_their_app() {
    at_every_point(Step { ready: count, actions: || repeated(json!({ "do": "tap", "text": "Add one" })), done: never });
}

#[test]
fn a_repeated_key_stops_at_their_app() {
    at_every_point(Step { ready: count, actions: || repeated(json!({ "do": "key", "keys": "x" })), done: never });
}

#[test]
fn a_repeated_swipe_stops_at_their_app() {
    at_every_point(Step { ready: count, actions: || repeated(json!({ "do": "swipe", "direction": "up" })), done: never });
}

fn lab(r: &Rig, line: &str) {
    let m = Model::PLUS;
    // where AssistiveTouch's button floats, as the setup finds it out
    let size = ((m.w * m.scale) as u32 & !1, (m.h * m.scale) as u32 & !1);
    r.pc.kept.lock().unwrap().entry(r.sim.config().udid.clone()).or_default().button = Some(([(m.w - 62.0) / m.w, (m.h - 240.0) / m.h, 54.0 / m.w, 54.0 / m.h], size));
    r.sim.ui(|u| {
        u.assistive = true;
        u.show(Lab::open(line));
    });
}

/// The first switch of the page. Its name and where it stands are the same on every phone.
fn turned() -> Value {
    let (_, label, is) = Lab::open("switch 1 s0").switches()[0].clone();
    json!([{ "do": "set_switch", "text": label, "on": !is }])
}

#[test]
fn a_switch_that_nobody_saw_stay_is_not_set() {
    at_every_point(Step { ready: |r| lab(r, "switch 1 s0"), actions: turned, done: never });
}

#[test]
fn a_question_that_their_app_covers_is_not_answered() {
    at_every_point(Step { ready: |r| lab(r, "ask 11"), actions: || json!([{ "do": "answer", "text": "Keep" }]), done: never });
}

#[test]
fn an_entry_that_their_app_covers_is_not_chosen() {
    at_every_point(Step { ready: |r| r.sim.ui(|u| u.show(Menu::new(&["Size", "Date", "Kind"]))), actions: || json!([{ "do": "choose", "text": "Sort", "path": ["Date"] }]), done: never });
}

#[test]
fn their_app_is_no_system_menu() {
    at_every_point(Step { ready: |_| (), actions: || json!([{ "do": "system_menu", "item": "control_center" }]), done: never });
}

/// They open something of iOS first, which ends the batch, and then their app. What is kept of the batch goes into neither.
#[test]
fn what_is_kept_of_a_batch_does_not_go_into_their_app() {
    let kept = [json!({ "do": "type", "text": "hello" }), json!({ "do": "key", "keys": "x" }), json!({ "do": "tap", "at": [200, 700] })];
    // by way of Spotlight, or straight there
    let ways: [(&str, fn(&mut Ui)); 2] = [("Spotlight", |u| u.spotlight()), ("their app", they_come)];
    let mut bad = Vec::new();
    for (way, first) in ways {
        for rest in [100, 1500, 4000] {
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
                                    r.sim.ui(first);
                                });
                                r.call(batch(json!([{ "do": "wait", "ms": 4000 }, k, k]), "image"))
                            });
                            let id = b.ok().and_then(|a| serde_json::from_value::<BatchResult>(a.body).unwrap().resume);
                            r.sim.ui(|u| if before(u).is_none() { they_come(u) });
                            std::thread::sleep(Duration::from_millis(rest));
                            // without an ID nothing can go on
                            let Some(id) = id else { return (format!("{k}, log {late} s late: no way on"), Vec::new(), String::new()) };
                            let a = told(&r, Call::Batch(BatchArgs { resume: Some(id), ..BatchArgs::default() }));
                            (format!("{k}, log {late} s late"), wrong(&r, &a, never), a.1)
                        })
                    })
                    .collect();
                all.into_iter().map(|t| t.join().unwrap()).collect()
            });
            bad.extend(got.into_iter().filter(|g| !g.1.is_empty()).map(|(what, w, all)| format!("{way}, {rest} ms, {what}: {}\n    {all}", w.join(", "))));
        }
    }
    assert!(bad.is_empty(), "{} wrong:\n{}", bad.len(), bad.join("\n"));
}
