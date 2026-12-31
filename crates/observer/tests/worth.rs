//! What each shortcut saves against the plain way: look, tap, type, look. Not a check but a table, for
//! `--ignored --nocapture`; its lines begin with WORTH.
//!
//! The plain way is that of an agent that never errs: it knows where everything is from the simulated phone, sends one
//! input per call and looks at the picture that comes back. A real agent also misses and tries again, so a shortcut saves
//! more on a phone than here, never less. Neither way counts the picture it starts from.
//!
//! Tokens: a picture is width * height / 750, text four letters each, 12 for each call. `old` is the sum as "only what
//! changed" was measured (pictures, text of the view, 12), without the request and the rest of the answer.

mod common;
mod pages;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::{Duration, Instant};

use common::*;
use mcp::render::{self, Shape};
use mcp::table::LINES;
use pages::*;
use proto::*;
use serde_json::{Value, json};
use testkit::{Lab, Model, Place, Rect, Rgb, Rng, Scene};

const INK: Rgb = Rgb(0, 0, 0);

/// One way through one task, and what it cost.
struct Meter {
    r: Rig,
    observe: &'static str,
    calls: u32,
    pictures: u32,
    said: usize,
    heard: usize,
    old: u32,
    time: Duration,
    failed: Vec<String>,
    /// Of the last picture: its height, and its number.
    high: f32,
    frame: u64,
    /// What stood on the screen after each call, for whoever reads pictures.
    seen: Vec<String>,
    reads: String,
    resume: Option<String>,
    /// What the answers noted.
    notes: Vec<String>,
}

impl Meter {
    fn new(model: Model, observe: &'static str, start: fn(&Rig)) -> Meter {
        // as on a phone on the cable
        let r = rig_with(testkit::Config { model, ..Default::default() }, observer::Config { front_log: true, ..quick() });
        start(&r);
        let (v, _) = r.screen(json!({ "force": true })).unwrap();
        let mut m = Meter { r, observe, calls: 0, pictures: 0, said: 0, heard: 0, old: 0, time: Duration::ZERO, failed: Vec::new(), high: v.height as f32, frame: v.frame_id, seen: Vec::new(), reads: String::new(), resume: None, notes: Vec::new() };
        // the picture it starts with is not counted, and is seen
        m.seen = m.texts().into_iter().map(|t| t.0).collect();
        m
    }

    /// As it goes over the wire of MCP, with the texts that an agent gets.
    fn call(&mut self, tool: &str, args: Value) {
        self.calls += 1;
        self.said += args.to_string().chars().count();
        let call = match mcp::tools::call(tool, args.as_object().cloned()).expect("there is such a tool") {
            Ok(c) => c,
            Err(e) => {
                self.failed.push(format!("{args}: {}", e.detail));
                return self.hear(render::error(&e));
            }
        };
        let shape = Shape::of(&call, LINES);
        let t = Instant::now();
        let a = self.r.call(call);
        self.time += t.elapsed();
        let mut view = None;
        match &a {
            Err(e) => self.failed.push(format!("{args}: {}", e.detail)),
            Ok(a) => {
                let n: u32 = a.images.iter().map(|i| i.width * i.height / 750).sum();
                self.pictures += n;
                self.old += n;
                if tool == "screen" {
                    view = serde_json::from_value::<View>(a.body.clone()).ok();
                } else {
                    let b: BatchResult = serde_json::from_value(a.body.clone()).unwrap();
                    if let Some(f) = &b.failed {
                        self.failed.push(format!("{args}: {}", f.error.detail));
                    }
                    self.reads += &b.reads.join("\n");
                    self.resume = b.resume;
                    self.notes.extend(b.notes);
                    view = b.view;
                }
            }
        }
        let v = view.unwrap_or_default();
        if v.height > 0 {
            (self.high, self.frame) = (v.height as f32, v.frame_id);
        }
        self.old += (v.text.map_or(0, |t| t.len()) + v.note.map_or(0, |n| n.len())) as u32 / 4 + 12;
        self.hear(render::shaped(shape, a));
        let now = self.texts().into_iter().map(|t| t.0);
        self.seen.extend(now);
    }

    fn hear(&mut self, r: impl serde::Serialize) {
        let v = serde_json::to_value(r).unwrap();
        self.heard += v["content"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).map(|t| t.chars().count()).sum::<usize>();
    }

    /// These steps in one call, with the look that ends it.
    fn steps(&mut self, actions: Value) {
        let args = if self.observe == "image" { json!({ "actions": actions }) } else { json!({ "actions": actions, "observe": self.observe }) };
        self.call("batch", args);
    }

    /// The same where the answer itself says all, and no picture is wanted.
    fn blind(&mut self, actions: Value) {
        self.call("batch", json!({ "actions": actions, "observe": "none" }));
    }

    fn texts(&self) -> Vec<(String, Rect)> {
        self.r.sim.ui(|u| u.scene().texts)
    }

    fn shows(&self, text: &str) -> bool {
        self.texts().iter().any(|t| t.0 == text)
    }

    /// Points of the phone to pixels of the last picture.
    fn px(&self, x: f32, y: f32) -> [i32; 2] {
        let k = self.high / self.r.sim.ui(|u| u.size().1);
        [(x * k).round() as i32, (y * k).round() as i32]
    }

    /// The middle of this label, `down` points lower. The last one, which lies on top.
    fn at(&self, text: &str, down: f32) -> [i32; 2] {
        let all = self.texts();
        let (x, y) = all.iter().rfind(|t| t.0 == text).unwrap_or_else(|| panic!("{text} doesn't show")).1.centre();
        self.px(x, y + down)
    }

    fn tap(&mut self, text: &str) {
        self.tap_below(text, 0.0);
    }

    fn tap_below(&mut self, text: &str, down: f32) {
        let at = self.at(text, down);
        self.steps(json!([{ "do": "tap", "at": at }]));
    }

    fn tap_at(&mut self, x: f32, y: f32) {
        let at = self.px(x, y);
        self.steps(json!([{ "do": "tap", "at": at }]));
    }

    /// Up the page, a finger's stroke at a time, until it is enough.
    fn stroke_until(&mut self, enough: impl Fn(&Meter) -> bool) {
        self.strokes_until(0.6, enough);
    }

    fn strokes_until(&mut self, amount: f32, enough: impl Fn(&Meter) -> bool) {
        for _ in 0..20 {
            if enough(self) {
                return;
            }
            let (w, h) = self.r.sim.ui(|u| u.size());
            let at = self.px(w / 2.0, h * 0.8);
            self.steps(json!([{ "do": "swipe", "direction": "up", "at": at, "amount": amount }]));
        }
    }

    fn drag(&mut self, a: (f32, f32), b: (f32, f32), lift: bool) {
        let (at, to) = (self.px(a.0, a.1), self.px(b.0, b.1));
        self.steps(if lift { json!([{ "do": "drag", "at": at, "to_at": to, "lift": true }]) } else { json!([{ "do": "drag", "at": at, "to_at": to }]) });
    }

    /// Turns a wheel as a finger does, five rows at most, and looks after each stroke.
    fn turn(&mut self, column: usize, to: usize) {
        for _ in 0..12 {
            let (x, mid, row, by) = self.r.sim.ui(|u| {
                let w = u.size().0;
                let p = u.page::<Wheels>();
                let (c, n) = (&p.columns[column], p.columns[column].values.len() as i32);
                let mut by = to as i32 - c.row() as i32;
                if c.endless && by.abs() * 2 > n {
                    by -= n * by.signum();
                }
                (p.x(column, w), p.mid, p.row, by)
            });
            if by == 0 {
                return;
            }
            if by.abs() < 3 {
                // a tap on a row that shows brings it to the middle
                self.tap_at(x, mid + row * 0.95 * by as f32);
                continue;
            }
            let (way, far) = (by.signum() as f32, by.abs().min(5) as f32 * row + 10.0);
            self.drag((x, mid + way * 85.0), (x, mid + way * (85.0 - far)), false);
        }
    }

    fn text_tokens(&self) -> u32 {
        (self.said / 4 + self.heard / 4) as u32 + 12 * self.calls
    }

    fn tokens(&self) -> u32 {
        self.pictures + self.text_tokens()
    }
}

struct Task {
    /// The action, as `help` and the list call it. Empty: only for the counter-check.
    action: &'static str,
    name: &'static str,
    start: fn(&Rig),
    quick: fn(&mut Meter),
    plain: fn(&mut Meter),
    /// Asked of the phone, not of the answers.
    done: fn(&mut Meter) -> bool,
}

/// A button, what comes some time after a press on it, and a number that goes up with each.
#[derive(Default)]
struct Bell {
    late: f64,
    presses: u32,
    at: f64,
}

impl testkit::Page for Bell {
    fn draw(&self, s: &mut Scene, (w, h): (f32, f32), now: f64) {
        s.fill(Rect::new(0.0, 0.0, w, h), 0.0, Rgb(242, 242, 247));
        s.text(24.0, 180.0, 20.0, INK, false, "Guests");
        s.centred(w / 2.0, 260.0, 34.0, INK, true, &format!("{} people", self.presses + 1));
        s.centred(w / 2.0, 330.0, 20.0, INK, false, if self.presses > 0 && now - self.at >= self.late { "Table is ready" } else { "Nothing yet" });
        let r = Rect::new(40.0, 420.0, w - 80.0, 50.0);
        s.fill(r, 10.0, Rgb(255, 255, 255));
        s.centred(w / 2.0, 452.0, 20.0, INK, false, "Add one");
        s.hit(r, 1);
    }
    fn tap(&mut self, hit: Option<u32>, _: (f32, f32), now: f64) {
        if hit == Some(1) {
            (self.presses, self.at) = (self.presses + 1, now);
        }
    }
    fn busy(&self, now: f64) -> bool {
        self.presses > 0 && now - self.at < self.late + 0.2
    }
}

/// Pages one under the other, with the way back as iOS draws it. The simulated Settings only have a small "<" there, which is no
/// arrow of iOS and isn't taken for one.
struct Shelf(Vec<&'static str>);

impl testkit::Page for Shelf {
    fn draw(&self, s: &mut Scene, (w, h): (f32, f32), _: f64) {
        s.fill(Rect::new(0.0, 0.0, w, h), 0.0, Rgb(242, 242, 247));
        s.centred(w / 2.0, 82.0, 17.0, INK, true, self.0.last().unwrap());
        if let [.., above, _] = self.0[..] {
            let blue = Rgb(0, 122, 255);
            for i in 0..=34 {
                let d = i as f32 / 2.0 - 8.5;
                s.fill(Rect::new(16.0 + d.abs() * 1.04, 76.0 + d - 1.2, 2.4, 2.4), 1.2, blue);
            }
            s.text(31.0, 82.0, 17.0, blue, false, above);
            s.hit(Rect::new(0.0, 54.0, 110.0, 44.0), 1);
        }
        for i in 0..5 {
            s.text(20.0, 160.0 + 48.0 * i as f32, 17.0, INK, false, ["Skin", "Flesh", "Seeds", "Leaves", "Roots"][(i + self.0.len()) % 5]);
        }
    }
    fn tap(&mut self, hit: Option<u32>, _: (f32, f32), _: f64) {
        if hit.is_some() {
            self.0.pop();
        }
    }
}

/// Something was scrolled on this phone before, as by any agent at work: only then does it take short drags.
fn settings(r: &Rig) {
    r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "scroll", "direction": "down", "amount": 0.2 }, { "do": "scroll", "direction": "up" }]));
}

fn show(r: &Rig, p: impl testkit::Page) {
    settings(r);
    r.sim.ui(|u| u.show(p));
    r.good(json!([{ "do": "wait_for", "stable": true }]));
}

fn lab(r: &Rig, line: &str) {
    show(r, Lab::open(line));
}

fn orchard(r: &Rig) {
    settings(r);
    r.sim.ui(|u| u.show_probe("8Nav"));
    r.good(json!([{ "do": "wait_for", "stable": true }]));
}

fn about(r: &Rig) {
    settings(r);
    r.good(json!([{ "do": "tap", "text": "General" }, { "do": "tap", "text": "About" }]));
}

fn clock(r: &Rig) {
    show(r, Wheels::new(vec![Column::new(1..=12, 8, true), Column::new((0..60).map(|m| format!("{m:02}")), 41, true), Column::new(["AM", "PM"], 0, false)]));
}

const PLACES: [&str; 30] = [
    "Alder", "Aspen", "Beech", "Birch", "Cedar", "Cherry", "Chestnut", "Cypress", "Elder", "Elm", "Fir", "Hawthorn", "Hazel", "Hickory", "Holly", "Juniper", "Larch", "Linden", "Maple", "Myrtle", "Oak", "Olive", "Pine", "Plane",
    "Poplar", "Rowan", "Spruce", "Sycamore", "Walnut", "Willow",
];

fn said(m: &mut Meter) -> String {
    m.r.sim.ui(|u| u.page::<Wheels>().said())
}

fn field(m: &mut Meter, id: &str) -> String {
    m.r.sim.ui(|u| u.page::<Lab>().field(id).text.clone())
}

/// Below a label that stands above its field, into the field.
const INTO: f32 = 38.0;

fn write(m: &mut Meter, label: &str, text: &str) {
    m.tap_below(label, INTO);
    m.steps(json!([{ "do": "type", "text": text }]));
}

fn three_fields(m: &mut Meter) {
    write(m, "Tree", "Old oak");
    write(m, "Colour", "Brown");
    write(m, "Bed", "Long one");
}

fn three_are_there(m: &mut Meter) -> bool {
    [("Tree", "Old oak"), ("Colour", "Brown"), ("Bed", "Long one")].iter().all(|(l, t)| field(m, l) == *t)
}

/// The rows of the probe's page "8Nav".
const FRUIT: [&str; 40] = [
    "Apple", "Apricot", "Avocado", "Banana", "Blackberry", "Blueberry", "Cherry", "Coconut", "Cranberry", "Date", "Elderberry", "Fig", "Gooseberry", "Grape", "Grapefruit", "Guava", "Kiwi", "Kumquat", "Lemon", "Lime", "Lychee",
    "Mandarin", "Mango", "Melon", "Mulberry", "Nectarine", "Orange", "Papaya", "Peach", "Pear", "Persimmon", "Pineapple", "Plum", "Pomegranate", "Quince", "Raspberry", "Redcurrant", "Strawberry", "Tangerine", "Watermelon",
];

const TASKS: &[Task] = &[
    Task {
        action: "tap",
        name: "two taps on labels, in one call",
        start: settings,
        quick: |m| m.steps(json!([{ "do": "tap", "text": "General" }, { "do": "tap", "text": "About" }])),
        plain: |m| {
            m.tap("General");
            m.tap("About");
        },
        done: |m| m.r.stack() == ["Settings", "General", "About"],
    },
    Task {
        action: "tap",
        name: "until: five presses to a number",
        start: |r| show(r, Bell::default()),
        quick: |m| m.steps(json!([{ "do": "tap", "text": "Add one", "until": { "text": "6 people" }, "max": 9 }])),
        plain: |m| (0..5).for_each(|_| m.tap("Add one")),
        done: |m| m.r.sim.ui(|u| u.page::<Bell>().presses) == 5,
    },
    Task {
        action: "tap",
        name: "count: three taps",
        start: |r| show(r, Bell::default()),
        quick: |m| m.steps(json!([{ "do": "tap", "text": "Add one", "count": 3 }])),
        plain: |m| (0..3).for_each(|_| m.tap("Add one")),
        done: |m| m.r.sim.ui(|u| u.page::<Bell>().presses) == 3,
    },
    Task {
        action: "tap",
        name: "expect: a press and its proof, no picture",
        start: |r| show(r, Bell { late: 0.5, ..Bell::default() }),
        quick: |m| m.blind(json!([{ "do": "tap", "text": "Add one", "expect": { "text": "Table is ready" } }])),
        plain: |m| {
            m.tap("Add one");
            while !m.seen.iter().any(|t| t == "Table is ready") && m.calls < 9 {
                m.steps(json!([{ "do": "wait", "ms": 1000 }]));
            }
        },
        done: |m| m.r.sim.ui(|u| u.page::<Bell>().presses) == 1,
    },
    Task {
        action: "open_app",
        name: "another app",
        start: settings,
        quick: |m| m.steps(json!([{ "do": "open_app", "name": "Notes" }])),
        plain: |m| {
            m.steps(json!([{ "do": "home" }]));
            m.tap("Notes");
        },
        done: |m| m.r.sim.ui(|u| u.place.clone()) == Place::App("Notes".into()),
    },
    Task {
        action: "close_app",
        name: "the app in front",
        start: settings,
        quick: |m| m.steps(json!([{ "do": "close_app", "name": "Settings" }])),
        // the switcher is never shown to an agent, so it has to know where the card is
        plain: |m| {
            let (w, h) = m.r.sim.ui(|u| u.size());
            let at = m.px(w * 0.5, h * 0.6);
            m.steps(json!([{ "do": "app_switcher" }, { "do": "swipe", "direction": "up", "at": at, "amount": 0.4 }]));
        },
        done: |m| m.r.sim.ui(|u| !u.recent.contains(&"Settings")),
    },
    Task {
        action: "open_url",
        name: "a web address",
        start: settings,
        quick: |m| m.steps(json!([{ "do": "open_url", "url": "https://example.com/a" }])),
        plain: |m| {
            m.steps(json!([{ "do": "spotlight" }]));
            m.steps(json!([{ "do": "type", "text": "https://example.com/a" }]));
            m.steps(json!([{ "do": "key", "keys": "return" }]));
        },
        done: |m| m.r.sim.ui(|u| u.url.clone()).as_deref() == Some("https://example.com/a"),
    },
    Task {
        action: "system_menu",
        name: "the Control Center",
        start: settings,
        quick: |m| m.steps(json!([{ "do": "system_menu", "item": "control_center" }])),
        plain: |m| {
            let (x, y) = m.r.sim.ui(|u| (u.size().0 - 35.0, u.assist_y.min(u.size().1 - 60.0) + 27.0));
            m.tap_at(x, y);
            m.tap("Control Center");
        },
        done: |m| m.r.sim.ui(|u| u.place.clone()) == Place::ControlCenter,
    },
    Task {
        action: "scroll",
        name: "by amount, until a row shows",
        start: orchard,
        quick: |m| {
            while !m.shows("Pear") && m.calls < 20 {
                m.steps(json!([{ "do": "scroll", "direction": "down" }]));
            }
        },
        plain: |m| m.stroke_until(|m| m.shows("Pear")),
        done: |m| m.shows("Pear"),
    },
    Task {
        action: "scroll",
        name: "to the end of 40 rows",
        start: orchard,
        quick: |m| m.steps(json!([{ "do": "scroll", "to": "end" }])),
        plain: |m| m.stroke_until(|m| m.shows("Watermelon")),
        done: |m| m.shows("Watermelon"),
    },
    Task {
        action: "scroll_to",
        name: "a row far down",
        start: orchard,
        quick: |m| m.steps(json!([{ "do": "scroll_to", "text": "Raspberry" }])),
        plain: |m| m.stroke_until(|m| m.shows("Raspberry")),
        done: |m| m.shows("Raspberry"),
    },
    Task {
        action: "read",
        name: "a page of 40 rows as text",
        start: orchard,
        quick: |m| m.blind(json!([{ "do": "read", "max": 40 }])),
        // an agent with eyes needs no text: the pictures are the reading
        // A list runs on after a stroke, and a long one skips rows that no picture ever showed: whoever reads takes short ones
        plain: |m| m.strokes_until(0.3, |m| m.shows("Watermelon")),
        done: |m| {
            let all = |has: &dyn Fn(&str) -> bool| FRUIT.iter().all(|f| has(f));
            all(&|t: &str| m.reads.lines().any(|l| l == t || l.starts_with(&format!("{t}  ")))) || all(&|t: &str| m.seen.iter().any(|s| s == t))
        },
    },
    Task {
        action: "read",
        name: "one row's value",
        start: about,
        quick: |m| m.blind(json!([{ "do": "read", "text": "iOS Version" }])),
        plain: |m| m.call("screen", json!({ "force": true })),
        done: |m| m.reads.contains("26.4.2") || m.seen.iter().any(|t| t == "26.4.2"),
    },
    Task {
        action: "go",
        name: "through two pages",
        start: settings,
        quick: |m| m.steps(json!([{ "do": "go", "path": ["General", "About"] }])),
        plain: |m| {
            m.tap("General");
            m.tap("About");
        },
        done: |m| m.r.stack() == ["Settings", "General", "About"],
    },
    Task {
        action: "back",
        name: "two pages up",
        start: |r| show(r, Shelf(vec!["Orchard", "Apple", "Colour"])),
        quick: |m| m.steps(json!([{ "do": "back", "until": "Orchard" }])),
        plain: |m| (0..2).for_each(|_| m.tap_at(22.0, 76.0)),
        done: |m| m.r.sim.ui(|u| u.page::<Shelf>().0.clone()) == ["Orchard"],
    },
    Task {
        action: "reveal",
        name: "what lies behind a row",
        start: |r| show(r, Rows::new(0, 1)),
        quick: |m| m.steps(json!([{ "do": "reveal", "text": "Eggs", "side": "right" }])),
        plain: |m| {
            let at = m.at("Eggs", 0.0);
            m.steps(json!([{ "do": "swipe", "direction": "left", "at": at }]));
        },
        done: |m| m.r.sim.ui(|u| u.page::<Rows>().open()).is_some_and(|o| o.0 == "Eggs"),
    },
    Task {
        action: "drag",
        name: "a row lifted to another",
        start: |r| {
            let mut p = Rows::new(0, 0);
            p.lifts = true;
            show(r, p);
        },
        quick: |m| m.steps(json!([{ "do": "drag", "text": "Eggs", "to_text": "Rice", "lift": true }])),
        plain: |m| {
            let (at, to) = (m.at("Eggs", 0.0), m.at("Rice", 0.0));
            m.steps(json!([{ "do": "drag", "at": at, "to_at": to, "lift": true }]));
        },
        done: |m| m.r.sim.ui(|u| u.page::<Rows>().rows[..5].to_vec()) == ["Milk", "Bread", "Salt", "Rice", "Eggs"],
    },
    Task {
        action: "pick",
        name: "a time, 9:41 to 7:15",
        start: clock,
        quick: |m| {
            let (w, mid) = m.r.sim.ui(|u| (u.size().0, u.page::<Wheels>().mid));
            let (h, min) = (m.px(w / 6.0, mid), m.px(w / 2.0, mid));
            m.steps(json!([{ "do": "pick", "at": h, "value": "7" }, { "do": "pick", "at": min, "value": "15" }]));
        },
        plain: |m| {
            m.turn(0, 6);
            m.turn(1, 15);
        },
        done: |m| said(m) == "7 15 AM",
    },
    Task {
        action: "pick",
        name: "a word, 14 rows on",
        start: |r| show(r, Wheels::new(vec![Column::new(PLACES, 4, false)])),
        quick: |m| {
            let (w, mid) = m.r.sim.ui(|u| (u.size().0, u.page::<Wheels>().mid));
            let at = m.px(w / 2.0, mid);
            m.steps(json!([{ "do": "pick", "at": at, "value": "Maple" }]));
        },
        plain: |m| m.turn(0, 18),
        done: |m| said(m) == "Maple",
    },
    Task {
        action: "set_slider",
        name: "from 30 to 70 percent",
        start: |r| {
            known_button(r, None);
            show(r, SliderPage::new(Kind::Plain, 30.0));
        },
        quick: |m| {
            let k = m.r.sim.ui(|u| u.page::<SliderPage>().knob());
            let at = m.px(k.0, k.1);
            m.steps(json!([{ "do": "set_slider", "at": at, "share": 70 }]));
        },
        plain: |m| {
            for _ in 0..4 {
                let (k, v) = m.r.sim.ui(|u| (u.page::<SliderPage>().knob(), u.page::<SliderPage>().value));
                if (v - 70.0).abs() < 1.5 {
                    return;
                }
                m.drag(k, (k.0 + 2.6 * (70.0 - v), k.1), false);
            }
        },
        done: |m| (m.r.sim.ui(|u| u.page::<SliderPage>().value) - 70.0).abs() < 1.5,
    },
    Task {
        action: "set_switch",
        name: "one switch",
        start: settings,
        quick: |m| m.steps(json!([{ "do": "set_switch", "text": "Airplane Mode", "on": true }])),
        plain: |m| m.tap("Airplane Mode"),
        done: |m| m.r.sim.ui(|u| u.on.contains("Airplane Mode")),
    },
    Task {
        action: "choose",
        name: "an entry of a menu",
        start: |r| show(r, Menu::new(&["Size", "Date", "Kind"])),
        quick: |m| m.steps(json!([{ "do": "choose", "text": "Sort", "item": "Date" }])),
        plain: |m| {
            m.tap("Sort");
            m.tap("Date");
        },
        done: |m| m.r.sim.ui(|u| u.page::<Menu>().chosen.clone()) == ["Date"],
    },
    Task {
        action: "type",
        name: "into: three fields",
        start: |r| lab(r, "form 1 light"),
        quick: |m| m.steps(json!([{ "do": "type", "into": "Tree", "text": "Old oak" }, { "do": "type", "into": "Colour", "text": "Brown" }, { "do": "type", "into": "Bed", "text": "Long one" }])),
        plain: three_fields,
        done: three_are_there,
    },
    Task {
        action: "type",
        name: "replace: another text in a field",
        start: |r| lab(r, "form 6 light"),
        quick: |m| m.steps(json!([{ "do": "type", "into": "Colour", "text": "Red", "replace": true }])),
        plain: |m| {
            m.tap_below("Colour", INTO);
            m.steps(json!([{ "do": "key", "keys": "cmd+a" }]));
            m.steps(json!([{ "do": "type", "text": "Red" }]));
        },
        done: |m| field(m, "Colour") == "Red",
    },
    Task {
        action: "type",
        name: "submit: a line sent with Return",
        start: |r| lab(r, "form 9 light"),
        quick: |m| m.steps(json!([{ "do": "type", "into": "Return sends", "text": "Water it", "submit": true }])),
        plain: |m| {
            write(m, "Return sends", "Water it");
            m.steps(json!([{ "do": "key", "keys": "return" }]));
        },
        done: |m| m.r.sim.ui(|u| u.page::<Lab>().sent.clone()) == ["Water it"],
    },
    Task {
        action: "answer",
        name: "a question",
        start: |r| {
            lab(r, "ask 2 light");
            // it asks by itself half a second after it opened
            r.good(json!([{ "do": "wait_for", "text": "OK" }, { "do": "wait_for", "stable": true }]));
        },
        quick: |m| m.steps(json!([{ "do": "answer", "text": "OK" }])),
        plain: |m| m.tap("OK"),
        done: |m| m.r.sim.ui(|u| u.page::<Lab>().answers.len()) == 1,
    },
    Task {
        action: "wait_for",
        name: "a text that comes after 9 s",
        start: |r| show(r, Bell { late: 9.0, ..Bell::default() }),
        quick: |m| m.steps(json!([{ "do": "tap", "text": "Add one" }, { "do": "wait_for", "text": "Table is ready", "timeout_ms": 30000 }])),
        plain: |m| {
            m.tap("Add one");
            while !m.shows("Table is ready") && m.calls < 20 {
                m.steps(json!([{ "do": "wait", "ms": 3000 }]));
            }
        },
        done: |m| m.shows("Table is ready"),
    },
    Task {
        action: "assert",
        name: "whether a text stands there",
        start: about,
        quick: |m| m.blind(json!([{ "do": "assert", "text": "Test Phone" }])),
        plain: |m| m.call("screen", json!({ "force": true })),
        done: |m| m.failed.is_empty(),
    },
    Task {
        action: "skip",
        name: "resume: on after a wrong label, one of four",
        start: |r| lab(r, "form 1 light"),
        quick: |m| {
            let step = |l: &str, t: &str| json!({ "do": "type", "into": l, "text": t, "timeout_ms": 500 });
            m.steps(json!([step("Tree", "Old oak"), step("Shelf", "Brown"), step("Bed", "Long one"), step("Pots", "7")]));
            m.failed.clear();
            let id = m.resume.take().unwrap_or_default();
            m.call("batch", json!({ "resume": id, "actions": [step("Colour", "Brown")] }));
        },
        plain: |m| {
            let step = |l: &str, t: &str| json!({ "do": "type", "into": l, "text": t, "timeout_ms": 500 });
            m.steps(json!([step("Tree", "Old oak"), step("Shelf", "Brown"), step("Bed", "Long one"), step("Pots", "7")]));
            m.failed.clear();
            m.steps(json!([step("Colour", "Brown"), step("Bed", "Long one"), step("Pots", "7")]));
        },
        done: |m| three_are_there(m) && field(m, "Pots") == "7",
    },
    Task {
        action: "screen",
        name: "diff: what one press changed",
        start: |r| show(r, Bell::default()),
        quick: |m| {
            let f = m.frame;
            m.r.sim.ui(|u| u.page::<Bell>().presses = 1);
            std::thread::sleep(Duration::from_millis(400));
            m.call("screen", json!({ "diff": f }));
        },
        plain: |m| {
            m.r.sim.ui(|u| u.page::<Bell>().presses = 1);
            std::thread::sleep(Duration::from_millis(400));
            m.call("screen", json!({ "force": true }));
        },
        done: |m| m.failed.is_empty(),
    },
];


/// Whether it got there, and what it cost.
type Way = std::result::Result<(Meter, bool), String>;

fn way(t: &Task, model: Model, observe: &'static str, go: impl Fn(&mut Meter)) -> Way {
    catch_unwind(AssertUnwindSafe(|| {
        let mut m = Meter::new(model, observe, t.start);
        go(&mut m);
        let done = (t.done)(&mut m);
        (m, done)
    }))
    .map_err(|e| e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default())
}

fn print(kind: &str, w: &Way) -> String {
    let one = |s: &str| s.replace('\n', " ").chars().take(220).collect::<String>();
    match w {
        Err(e) => format!("{kind} PANIC {}", one(e)),
        Ok((m, done)) => {
            let bad = if m.failed.is_empty() { String::new() } else { format!(" failed {}: {}", m.failed.len(), one(&m.failed[0])) };
            let there = if *done { String::new() } else { format!(" NOT THERE, and it said {:?}", one(&m.notes.join(" | "))) };
            format!("{kind} calls {} pictures {} text {} total {} old {} s {:.1}{there}{bad}", m.calls, m.pictures, m.text_tokens(), m.tokens(), m.old, m.time.as_secs_f32())
        }
    }
}

/// The views that this version gives.
fn views() -> Vec<&'static str> {
    let batch = mcp::tools::SET.tools.iter().find(|t| t.name == "batch").map(|t| serde_json::to_value(t).unwrap()).unwrap();
    let has = |v: &str| batch["inputSchema"]["properties"]["observe"]["enum"].as_array().is_some_and(|a| a.iter().any(|x| x == v));
    ["image", "small", "changes"].into_iter().filter(|v| has(v)).collect()
}

/// In tokens: its own words in the list that every conversation carries, and what `help` says of it to those who ask.
fn learning(action: &str) -> (usize, usize) {
    let list = mcp::text::batch();
    let own = list.match_indices(action).find_map(|(i, _)| {
        let alone = !list[..i].ends_with(|c: char| c.is_alphanumeric() || matches!(c, '_' | '`'));
        let rest = &list[i + action.len()..];
        (alone && !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_')).then(|| action.len() + if rest.starts_with('(') { rest.find(')').map_or(0, |n| n + 1) } else { 0 })
    });
    (own.unwrap_or(0).div_ceil(4), mcp::help::help(action).chars().count() / 4)
}

/// Shortcuts that this base doesn't have say so themselves.
fn not_here(w: &Way) -> bool {
    matches!(w, Ok((m, _)) if m.failed.iter().any(|f| f.contains("aren't safe yet")))
}

/// Tasks for which an agent has no plain way, because the app switcher is never shown to it.
const NO_PLAIN: [&str; 1] = ["the app in front"];

fn table(size: &str, model: Model) {
    let mut wrong = Vec::new();
    for observe in views() {
        for t in TASKS {
            let (q, p) = (way(t, model, observe, t.quick), way(t, model, observe, t.plain));
            let there = |w: &Way| w.as_ref().is_ok_and(|w| w.1);
            let verdict = match (&q, &p) {
                _ if not_here(&q) => "NOT IN THIS BASE".into(),
                (Ok((a, true)), Ok((b, true))) => format!("ratio {:.2} {}", a.tokens() as f32 / b.tokens() as f32, if a.tokens() < b.tokens() { "saves" } else { "SAVES NOTHING" }),
                (Ok((_, true)), _) => "no plain way got there".into(),
                _ => "SHORTCUT DID NOT GET THERE".into(),
            };
            println!("WORTH {size} {observe} | {} | {} | {verdict} | {} | {}", t.action, t.name, print("shortcut", &q), print("plain", &p));
            if !there(&q) && !not_here(&q) || !there(&p) && !NO_PLAIN.contains(&t.name) {
                wrong.push(format!("{observe} {} ({})", t.action, t.name));
            }
        }
    }
    assert!(wrong.is_empty(), "one of both ways didn't get there: {wrong:#?}");
}

#[test]
#[ignore]
fn worth_on_a_small_phone() {
    table("SE", Model::SE);
}

#[test]
#[ignore]
fn worth_on_a_middle_phone() {
    table("PRO", Model::PRO);
}

#[test]
#[ignore]
fn worth_on_a_large_phone() {
    table("PLUS", Model::PLUS);
}

#[test]
#[ignore]
fn what_a_shortcut_costs_to_learn() {
    let all: usize = mcp::tools::SET.tools.iter().map(|t| serde_json::to_string(t).unwrap().chars().count()).sum();
    println!("WORTH LEARN the whole list of tools: {} tokens", all / 4);
    let mut names: Vec<_> = TASKS.iter().map(|t| t.action).collect();
    names.dedup();
    for n in names {
        let (list, help) = learning(n);
        println!("WORTH LEARN {n}: {list} in the list, {help} if `help` is asked");
        assert!(help > 0, "{n}");
    }
}

/// The counter-check: a shortcut that does nothing gets nowhere, and with the plain way after it, it costs more than that
/// way alone. A table that called this one worth it would be worth nothing itself.
#[test]
#[ignore]
fn a_shortcut_that_does_nothing_comes_out_as_worse() {
    let idle = |m: &mut Meter| m.steps(json!([{ "do": "wait", "ms": 1 }]));
    for name in ["into: three fields", "a row far down", "an entry of a menu"] {
        let t = TASKS.iter().find(|t| t.name == name).unwrap();
        let alone = way(t, Model::PRO, "image", idle);
        let both = way(t, Model::PRO, "image", |m| {
            idle(m);
            (t.plain)(m);
        });
        let plain = way(t, Model::PRO, "image", t.plain);
        println!("WORTH NOTHING {name} | {} | {} | {}", print("alone", &alone), print("and the plain way", &both), print("plain", &plain));
        let (Ok((_, false)), Ok((b, true)), Ok((p, true))) = (&alone, &both, &plain) else { panic!("{name}") };
        assert!(b.tokens() > p.tokens() && b.calls == p.calls + 1, "{name}: {} against {}", b.tokens(), p.tokens());
    }
}

/// The slider by eye: nobody tells an agent where the knob and the ends of the track are, it reads them off the picture. How wrong
/// that is was not measured, so there is a row for each of three guesses, in pixels of the picture. It looks after each drag and
/// goes on until it thinks that the knob is there. A drag that ends near the side of the screen is refused at first, as it could run
/// a list row's action, and it sends that again with `confirm`. Its lines begin with FAIR.
#[test]
#[ignore]
fn a_slider_by_eye_and_by_set_slider() {
    let ways = [(30.0, 70.0), (70.0, 72.0), (72.0, 20.0), (20.0, 100.0), (100.0, 50.0), (0.0, 33.0), (45.0, 55.0), (90.0, 5.0)];
    println!("FAIR | phone | eye off by | way | within 1.5 | worst | says it is there and is not | calls | tokens | ms |");
    for model in Model::ALL {
        for off in [3.0f32, 6.0, 12.0] {
            for tool in [false, true] {
                let (mut near, mut worst, mut false_done, mut calls, mut tokens, mut ms) = (0, 0.0f32, 0, 0, 0, 0.0);
                for (i, (from, want)) in ways.into_iter().enumerate() {
                    let mut rng = Rng::new(7 + 100 * i as u64 + off as u64);
                    let mut m = Meter::new(model, "image", settings);
                    known_button(&m.r, None);
                    m.r.sim.ui(|u| u.show(SliderPage::new(Kind::Plain, from)));
                    m.r.good(json!([{ "do": "wait_for", "stable": true }]));
                    // the picture that it starts from
                    m.r.screen(json!({ "force": true })).unwrap();
                    let k = m.high / model.h;
                    let mut eye = |x: f32| x + (rng.unit() as f32 * 2.0 - 1.0) * off / k;
                    let is = |m: &Meter| m.r.sim.ui(|u| (u.page::<SliderPage>().knob(), u.page::<SliderPage>().value));
                    let mut there = false;
                    if tool {
                        let ((x, y), _) = is(&m);
                        let at = m.px(eye(x), y);
                        m.steps(json!([{ "do": "set_slider", "at": at, "share": want }]));
                        there = m.failed.is_empty();
                    } else {
                        for n in 0..=5 {
                            let ((x, y), _) = is(&m);
                            let (knob, left, right) = (eye(x), eye(60.0), eye(320.0));
                            let goal = left + (right - left) * want / 100.0;
                            // no nearer than the eye tells
                            there = (knob - goal).abs() <= 1.0f32.max(0.5 * off / k);
                            if there || n == 5 {
                                break;
                            }
                            let so_far = m.failed.len();
                            m.drag((knob, y), (goal, y), false);
                            if m.failed.len() > so_far && m.failed[so_far].contains("confirm") {
                                m.failed.truncate(so_far);
                                let (at, to) = (m.px(knob, y), m.px(goal, y));
                                m.steps(json!([{ "do": "drag", "at": at, "to_at": to, "confirm": true }]));
                            }
                        }
                    }
                    let wrong = (is(&m).1 - want).abs();
                    near += (wrong <= 1.5) as u32;
                    worst = worst.max(wrong);
                    false_done += (there && wrong > 1.5) as u32;
                    (calls, tokens, ms) = (calls + m.calls, tokens + m.tokens(), ms + m.time.as_secs_f32() * 1000.0);
                    if !m.failed.is_empty() {
                        println!("FAIR not done, {}: {model:?} {from} to {want}: {:?}", if tool { "set_slider" } else { "by eye" }, m.failed);
                    }
                }
                let n = ways.len() as f32;
                println!("FAIR | {} | {off} px | {} | {near} of {n} | {worst:.1} | {false_done} | {:.1} | {:.0} | {:.0} |", model.w, if tool { "set_slider" } else { "by eye" }, calls as f32 / n, tokens as f32 / n, ms / n);
            }
        }
    }
}

/// The switcher is never shown to an agent, so without `close_app` it flicks where a card may be. With one app that is the middle;
/// with more the card in front stands at the side, and the middle belongs to another app. "look, then flick" is what an agent would do
/// that was shown the switcher, which none is: it gets the true place of the card, and a call and a picture more. FAIR, too.
#[test]
#[ignore]
fn an_app_closed_blindly_and_by_close_app() {
    println!("FAIR | phone | open | way | closed | another one closed | calls | tokens | ms |");
    for model in Model::ALL {
        for (open, name) in [(vec!["Settings"], "Settings"), (vec!["Settings", "Notes"], "Settings"), (vec!["Mail", "Notes", "Clock"], "Mail"), (vec!["Notes", "Mail"], "Mail")] {
            for way in ["flick at 0.5", "flick at 0.9", "look, then flick", "close_app"] {
                let mut m = Meter::new(model, "image", settings);
                m.r.good(json!([{ "do": "home" }]));
                let v = open.clone();
                m.r.sim.ui(move |u| {
                    u.open_app(v[0]);
                    u.recent = v;
                });
                m.r.good(json!([{ "do": "wait_for", "stable": true }]));
                m.r.screen(json!({ "force": true })).unwrap();
                if way == "close_app" {
                    m.steps(json!([{ "do": "close_app", "name": name }]));
                } else {
                    let x = match way {
                        "flick at 0.5" => 0.5,
                        "flick at 0.9" => 0.9,
                        _ => {
                            m.steps(json!([{ "do": "app_switcher" }]));
                            m.pictures += (m.high * m.high * model.w / model.h) as u32 / 750;
                            // as the simulated switcher places its cards, parts of the width: what shows of this one between the
                            // side of the screen and the newer card that lies over it
                            let i = open.iter().position(|a| *a == name).unwrap() as f32;
                            let left = 0.16 - 0.6 * i + if open.len() > 1 { 0.4 } else { 0.0 };
                            (left.max(0.0) + (left + if i > 0.0 { 0.6 } else { 0.68 }).min(1.0)) / 2.0
                        }
                    };
                    let at = m.px(model.w * x, model.h * 0.6);
                    m.steps(json!([{ "do": "app_switcher" }, { "do": "swipe", "direction": "up", "at": at, "amount": 0.4 }]));
                }
                let left = m.r.sim.ui(|u| u.recent.clone());
                let other = open.iter().filter(|a| **a != name && !left.contains(a)).count();
                println!("FAIR | {} | {open:?} | {way} on {name} | {} | {other} | {} | {} | {:.0} | {:?}", model.w, !left.contains(&name), m.calls, m.tokens(), m.time.as_secs_f32() * 1000.0, m.failed);
            }
        }
    }
}
