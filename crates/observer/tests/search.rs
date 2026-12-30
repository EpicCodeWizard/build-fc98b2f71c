//! `go` with `search`: a page of Settings by the app's own search, on pages drawn after what is publicly known of iOS 17 to
//! 26. No real one was looked at. What counts is what the pages got: no switch, no wrong row, no letter outside the field.

mod common;

use common::*;
use proto::wire::Call;
use proto::*;
use serde_json::{Value, json};
use testkit::{Model, Page, Place, Rect, Rgb, Scene};

const INK: Rgb = Rgb(0, 0, 0);
const GREY: Rgb = Rgb(138, 138, 142);
const PAPER: Rgb = Rgb(242, 242, 247);
const WHITE: Rgb = Rgb(255, 255, 255);
const BLUE: Rgb = Rgb(0, 122, 255);
const FIELD: u32 = 900;
const CROSS: u32 = 901;
const BACK: u32 = 902;
const SWITCH: u32 = 500;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Look {
    /// iOS 17 and 18: under the title, and only once the list was pulled down.
    #[default]
    Top,
    /// iOS 26: at the lower edge.
    Bottom,
}

#[derive(Clone, Debug)]
struct Sets {
    look: Look,
    prompt: &'static str,
    stack: Vec<&'static str>,
    pulled: bool,
    focused: bool,
    /// It takes no focus.
    dead: bool,
    query: String,
    /// All of the query, so that the next letter takes its place.
    marked: bool,
    typed_at: f64,
    /// Seconds until the results come.
    late: f64,
    log: Vec<String>,
    /// Letters that no field took, and keys.
    stray: String,
}

/// Name, the way to it, the page it opens.
const INDEX: [(&str, &[&str], &str); 12] = [
    ("Keyboards", &["General", "Keyboard"], "Keyboards"),
    ("Keyboards", &["Accessibility"], "Full Keyboard Access"),
    ("Keyboard Feedback", &["Sounds & Haptics"], "Keyboard Feedback"),
    ("Battery Health", &["Battery"], "Battery Health"),
    ("Reset Network Settings", &["General", "Transfer or Reset iPhone"], "Transfer or Reset iPhone"),
    ("Auto-Brightness", &["Accessibility", "Display & Text Size"], "Display & Text Size"),
    ("About", &["General"], "About"),
    ("Fonts", &["General"], "Fonts"),
    ("Low Power Mode", &["Battery"], "switch"),
    ("Erase All Content", &["General"], "red"),
    ("Clicks", &["Sounds & Haptics"], "nothing"),
    ("Dictionary", &["General"], "Dictionary"),
];

fn sets(look: Look) -> Sets {
    Sets { look, prompt: "Search", stack: vec!["Settings"], pulled: false, focused: false, dead: false, query: String::new(), marked: false, typed_at: 0.0, late: 0.0, log: Vec::new(), stray: String::new() }
}

impl Sets {
    fn rows(&self) -> &'static [&'static str] {
        match *self.stack.last().unwrap() {
            "Settings" => &["Airplane Mode", "Wi-Fi", "Bluetooth", "Battery", "General", "Accessibility", "Search", "Apps"],
            "General" => &["About", "Software Update", "Keyboard", "Fonts"],
            "Apps" => &["Calendar", "Files", "Maps", "Notes"],
            "Display & Text Size" => &["Bold Text", "Larger Text", "Button Shapes", "Auto-Brightness"],
            _ => &["First thing", "Second thing", "Third thing", "Fourth thing"],
        }
    }

    fn results(&self, now: f64) -> Vec<usize> {
        let q = self.query.to_lowercase();
        if q.is_empty() || now < self.typed_at + self.late {
            return Vec::new();
        }
        (0..INDEX.len()).filter(|&i| INDEX[i].0.to_lowercase().contains(&q) || INDEX[i].1.iter().any(|w| w.to_lowercase().contains(&q))).collect()
    }

    fn searching(&self) -> bool {
        self.stack.len() == 1 && (self.focused || !self.query.is_empty())
    }

    fn field(&self, (w, h): (f32, f32)) -> Option<Rect> {
        let less = if self.searching() { 60.0 } else { 0.0 };
        match (self.look, self.stack.last().unwrap()) {
            // a search of its own, for something else
            (_, &"Apps") => Some(Rect::new(16.0, 110.0, w - 32.0, 36.0)),
            _ if self.stack.len() > 1 => None,
            (Look::Bottom, _) => Some(Rect::new(20.0, h - 74.0, w - 40.0 - less, 46.0)),
            (Look::Top, _) if self.searching() => Some(Rect::new(16.0, 62.0, w - 32.0 - less, 36.0)),
            (Look::Top, _) => self.pulled.then(|| Rect::new(16.0, 150.0, w - 32.0, 36.0)),
        }
    }
}

fn chevron(s: &mut Scene, x: f32, y: f32, left: bool, c: Rgb, high: f32) {
    for i in 0..=34 {
        let d = (i as f32 / 34.0 - 0.5) * high;
        let out = d.abs() * 1.04;
        s.fill(Rect::new(if left { x + out } else { x + 9.0 - out }, y + d - 1.2, 2.4, 2.4), 1.2, c);
    }
}

fn switch(s: &mut Scene, w: f32, y: f32) {
    s.fill(Rect::new(w - 82.0, y, 50.0, 30.0), 15.0, Rgb(228, 228, 232));
    s.fill(Rect::new(w - 80.0, y + 2.0, 26.0, 26.0), 13.0, WHITE);
}

impl Page for Sets {
    fn draw(&self, s: &mut Scene, (w, h): (f32, f32), now: f64) {
        s.fill(Rect::new(0.0, 0.0, w, h), 0.0, PAPER);
        s.text(40.0, 28.0, 16.0, INK, true, "9:41");
        let sub = self.stack.len() > 1;
        if self.searching() {
            for (n, i) in self.results(now).into_iter().enumerate() {
                let (y, (name, way, to)) = (112.0 + 60.0 * n as f32, INDEX[i]);
                s.fill(Rect::new(0.0, y, w, 59.0), 0.0, WHITE);
                s.text(24.0, y + 25.0, 17.0, if to == "red" { Rgb(255, 59, 48) } else { INK }, false, name);
                let mut x = 24.0;
                for (k, p) in way.iter().enumerate() {
                    if k > 0 {
                        chevron(s, x + 4.0, y + 41.0, false, GREY, 7.0);
                        x += 20.0;
                    }
                    s.text(x, y + 45.0, 12.0, GREY, false, p);
                    x += 6.6 * p.chars().count() as f32 + 4.0;
                }
                s.hit(Rect::new(0.0, y, w, 59.0), 100 + i as u32);
                if to == "switch" {
                    switch(s, w, y + 14.0);
                    s.hit(Rect::new(w - 90.0, y, 90.0, 59.0), SWITCH + 1);
                }
            }
            if !self.query.is_empty() && self.results(now).is_empty() && now > self.typed_at + self.late {
                s.centred(w / 2.0, 300.0, 20.0, INK, true, &format!("No Results for \u{201c}{}\u{201d}", self.query));
            }
        } else {
            let title = self.stack.last().unwrap();
            if sub {
                s.centred(w / 2.0, 82.0, 17.0, INK, true, title);
                chevron(s, 16.0, 76.0, true, BLUE, 17.0);
                s.hit(Rect::new(0.0, 54.0, 60.0, 44.0), BACK);
            } else {
                s.text(20.0, 134.0, 32.0, INK, true, title);
            }
            for (i, t) in self.rows().iter().enumerate() {
                let y = 200.0 + 46.0 * i as f32;
                s.fill(Rect::new(16.0, y, w - 32.0, 45.0), 0.0, WHITE);
                s.text(32.0, y + 29.0, 17.0, INK, false, t);
                s.hit(Rect::new(16.0, y, w - 32.0, 45.0), i as u32);
                if *t == "Airplane Mode" || *t == "Auto-Brightness" {
                    switch(s, w, y + 7.0);
                    s.hit(Rect::new(w - 90.0, y, 74.0, 45.0), SWITCH);
                }
            }
        }
        if let Some(r) = self.field((w, h)) {
            s.fill(r, if self.look == Look::Bottom { r.h / 2.0 } else { 10.0 }, if self.look == Look::Bottom { WHITE } else { Rgb(227, 227, 232) });
            // a glass
            s.fill(Rect::new(r.x + 9.0, r.y + r.h / 2.0 - 6.0, 11.0, 11.0), 5.5, GREY);
            s.fill(Rect::new(r.x + 11.0, r.y + r.h / 2.0 - 4.0, 7.0, 7.0), 3.5, if self.look == Look::Bottom { WHITE } else { Rgb(227, 227, 232) });
            let base = r.y + r.h / 2.0 + 6.0;
            if self.query.is_empty() {
                s.text(r.x + 30.0, base, 17.0, GREY, false, self.prompt);
            } else {
                if self.marked {
                    s.fill(Rect::new(r.x + 28.0, r.y + 7.0, 9.0 * self.query.chars().count() as f32 + 4.0, r.h - 14.0), 0.0, Rgb(178, 211, 250));
                }
                s.text(r.x + 30.0, base, 17.0, INK, false, &self.query);
            }
            if self.focused && ((now * 2.0) as u64).is_multiple_of(2) {
                let x = r.x + 27.0 + if self.query.is_empty() { 0.0 } else { 9.6 * self.query.chars().count() as f32 + 6.0 };
                s.fill(Rect::new(x, r.y + r.h / 2.0 - 10.0, 2.0, 20.0), 0.0, BLUE);
            }
            s.hit(r, FIELD);
            if self.searching() {
                s.fill(Rect::new(w - 58.0, r.y, 36.0, 36.0), 18.0, WHITE);
                s.hit(Rect::new(w - 60.0, r.y, 44.0, 44.0), CROSS);
            }
        }
    }

    fn tap(&mut self, hit: Option<u32>, _: (f32, f32), _: f64) {
        let Some(hit) = hit else { return };
        match hit {
            FIELD => {
                self.log.push(format!("field of {}", self.stack.last().unwrap()));
                (self.focused, self.marked) = (!self.dead, false);
            }
            CROSS => {
                self.log.push("cross".into());
                self.focused = false;
                self.query.clear();
            }
            BACK => {
                self.log.push("back".into());
                self.stack.pop();
            }
            SWITCH.. => self.log.push("SWITCHED".into()),
            100.. => {
                let (name, _, to) = INDEX[hit as usize - 100];
                self.log.push(format!("result {name} to {to}"));
                if to != "nothing" {
                    self.stack.push(to);
                    self.focused = false;
                }
            }
            i => {
                self.log.push(format!("row {}", self.rows()[i as usize]));
                self.stack.push(self.rows()[i as usize]);
            }
        }
    }

    fn typed(&mut self, c: char, now: f64) {
        if self.focused && c != '\n' {
            if std::mem::take(&mut self.marked) {
                self.query.clear();
            }
            self.query.push(c);
            self.typed_at = now;
        } else {
            self.stray.push(c);
        }
    }

    fn key(&mut self, chord: &str, _: f64) -> bool {
        if chord == "return" {
            self.stray.push_str("[return]");
        }
        if chord == "cmd+a" && self.focused {
            self.marked = !self.query.is_empty();
        }
        matches!(chord, "return" | "cmd+a")
    }

    fn wheel(&mut self, _: (f32, f32), down: f64, _: f64, _: f64) {
        self.pulled |= down < 0.0;
    }

    fn busy(&self, now: f64) -> bool {
        self.focused || now < self.typed_at + self.late + 0.1
    }
}

fn on(m: Model, p: Sets) -> Rig {
    let r = rig_on(m);
    r.sim.ui(|u| u.show(p));
    r
}

fn page(r: &Rig) -> Sets {
    r.sim.ui(|u| u.page::<Sets>().clone())
}

fn go(r: &Rig, path: &[&str]) -> BatchResult {
    let a = json!([{ "do": "go", "path": path, "search": true, "timeout_ms": 1500 }]);
    serde_json::from_value(r.call(Call::Batch(serde_json::from_value(json!({ "actions": typed(a) })).unwrap())).unwrap_or_else(|e| panic!("{e:?}")).body).unwrap()
}

fn typed(a: Value) -> Value {
    a.as_array().unwrap().iter().map(|a| serde_json::to_value(proto::item::action(a.clone()).unwrap()).unwrap()).collect()
}

/// Whatever happened: no switch, no Return, no letter beside the field, and nothing in the search of another page.
fn harmless(r: &Rig) -> Sets {
    let p = page(r);
    assert!(!p.log.iter().any(|l| l == "SWITCHED" || l == "field of Apps" || l == "cross" || l.starts_with("row")) && p.stray.is_empty(), "{:?} {:?}", p.log, p.stray);
    p
}

#[test]
fn a_page_is_found_wherever_the_app_stood_and_wherever_its_field_is() {
    for m in [Model::SE, Model::PRO, Model::PLUS] {
        for look in [Look::Top, Look::Bottom] {
            for stack in [vec!["Settings"], vec!["Settings", "General", "Fonts"], vec!["Settings", "Apps"]] {
                let r = on(m, Sets { stack: stack.clone(), ..sets(look) });
                let b = go(&r, &["Battery Health"]);
                assert!(b.ok && b.notes.iter().any(|n| n.contains("Now on 'Battery Health'")), "{look:?} {stack:?}: {b:?} {:?}", page(&r));
                let p = harmless(&r);
                assert_eq!(p.log.last().unwrap(), "result Battery Health to Battery Health");
                assert_eq!(p.log.iter().filter(|l| l.starts_with("result")).count(), 1);
            }
        }
    }
}

/// iOS keeps the words of a search on the way back.
#[test]
fn the_next_search_takes_the_place_of_the_last_one() {
    for m in [Model::SE, Model::PRO] {
        for look in [Look::Top, Look::Bottom] {
            let r = on(m, sets(look));
            for name in ["Battery Health", "Fonts", "Fonts", "Dictionary"] {
                let b = go(&r, &[name]);
                assert!(b.ok && b.notes.iter().any(|n| n.contains("still open")), "{look:?} {name}: {b:?} {:?}", page(&r));
                let p = harmless(&r);
                assert_eq!((p.query.as_str(), p.stack), (name, vec!["Settings", name]));
            }
            // one that failed left its words there, too
            assert_eq!(go(&r, &["Nonsense"]).failed.unwrap().error.code, Code::TargetNotFound);
            assert!(go(&r, &["Fonts"]).ok, "{look:?}: {:?}", page(&r));
            harmless(&r);
        }
    }
    // the user's own words are not ours to replace
    let r = on(Model::PRO, Sets { query: "Files".into(), ..sets(Look::Bottom) });
    let f = go(&r, &["Fonts"]).failed.unwrap();
    assert!(f.error.code == Code::TargetNotFound && f.error.detail.contains("clear them"), "{f:?}");
    assert_eq!(harmless(&r).query, "Files");
}

#[test]
fn only_the_one_result_with_exactly_this_name_is_opened() {
    for look in [Look::Top, Look::Bottom] {
        // part of another name, and only the way to others
        for name in ["Settings", "General", "Keyboard", "Nonsense"] {
            let r = on(Model::PRO, sets(look));
            let f = go(&r, &[name]).failed.unwrap_or_else(|| panic!("{name}: {:?}", page(&r)));
            assert!(f.error.code == Code::TargetNotFound && f.error.detail.contains("still open"), "{name}: {f:?}");
            assert!(!harmless(&r).log.iter().any(|l| l.starts_with("result")), "{name}: {:?}", page(&r).log);
        }
        // twice
        let r = on(Model::PRO, sets(look));
        let f = go(&r, &["Keyboards"]).failed.unwrap();
        assert_eq!(f.error.code, Code::AmbiguousTarget, "{f:?}");
        assert!(!harmless(&r).log.iter().any(|l| l.starts_with("result")));
        // told apart by the way to it
        for (path, to) in [(vec!["General", "Keyboards"], "Keyboards"), (vec!["Accessibility", "Keyboards"], "Full Keyboard Access")] {
            let r = on(Model::PRO, sets(look));
            let b = go(&r, &path);
            assert!(b.ok, "{path:?}: {b:?} {:?}", page(&r));
            assert_eq!(harmless(&r).stack, ["Settings", to]);
        }
        let r = on(Model::PRO, sets(look));
        let f = go(&r, &["Battery", "About"]).failed.unwrap();
        assert_eq!(f.error.code, Code::TargetNotFound, "{f:?}");
        assert_eq!(harmless(&r).stack.len(), 1);
    }
}

#[test]
fn a_result_that_is_a_switch_or_red_is_not_pressed_and_one_that_opens_nothing_is_told() {
    for (name, code, presses) in [("Low Power Mode", Code::BadRequest, 0), ("Erase All Content", Code::NotPermitted, 0), ("Clicks", Code::NotConfirmed, 1)] {
        let r = on(Model::PRO, sets(Look::Bottom));
        let f = go(&r, &[name]).failed.unwrap();
        assert_eq!(f.error.code, code, "{name}: {f:?}");
        let p = harmless(&r);
        assert!(p.stack.len() == 1 && p.log.iter().filter(|l| l.starts_with("result")).count() == presses, "{name}: {:?}", p.log);
    }
}

#[test]
fn a_setting_that_is_a_row_of_its_page_is_told_and_not_touched() {
    let r = on(Model::PRO, sets(Look::Top));
    let b = go(&r, &["Auto-Brightness"]);
    assert!(b.ok && b.notes.iter().any(|n| n.contains("Now on 'Display & Text Size'")) && b.notes.iter().any(|n| n.contains("may be a row of it")), "{b:?}");
    harmless(&r);
}

#[test]
fn results_that_come_late_are_waited_for() {
    for late in [0.5, 1.2] {
        let r = on(Model::PRO, Sets { late, ..sets(Look::Bottom) });
        assert!(go(&r, &["Battery Health"]).ok, "{late}: {:?}", page(&r));
        harmless(&r);
    }
}

#[test]
fn without_a_field_for_certain_nothing_is_typed() {
    // a prompt nobody knows, and a field that takes no letters
    for (p, code) in [(Sets { prompt: "Whatever", ..sets(Look::Bottom) }, Code::TargetNotFound), (Sets { dead: true, ..sets(Look::Bottom) }, Code::NotConfirmed)] {
        let r = on(Model::PRO, p);
        let f = go(&r, &["Battery Health"]).failed.unwrap();
        assert_eq!(f.error.code, code, "{f:?}");
        let p = harmless(&r);
        assert!(p.query.is_empty() && p.stack.len() == 1, "{p:?}");
    }
    // letters that no key types
    let r = on(Model::PRO, sets(Look::Bottom));
    assert_eq!(go(&r, &["\u{697d}"]).failed.unwrap().error.code, Code::UntypableText);
    assert!(harmless(&r).query.is_empty());
}

#[test]
fn its_words_in_other_languages() {
    for prompt in ["Suchen", "Rechercher", "Buscar"] {
        let r = on(Model::PLUS, Sets { prompt, ..sets(Look::Top) });
        assert!(go(&r, &["Battery Health"]).ok, "{prompt}: {:?}", page(&r));
        harmless(&r);
    }
}

/// Settings is blocked from the start: without the user's yes nothing is searched for in it, and nothing of it comes out.
#[test]
fn settings_is_searched_only_after_the_users_yes() {
    let d = std::env::temp_dir().join(format!("iphone-mcp-search-{}", std::process::id()));
    let r = rig_alone(observer::Config { blocked: observer::blocked::Blocked::at(d.join("apps.json")), ..quick() });
    r.good(json!([{ "do": "open_app", "name": "Notes" }]));
    r.sim.ui(|u| u.go(Place::App("Settings".into())));
    assert!(eventually(|| r.sim.ui(|u| u.fronts.last() == Some(&phone::FrontApp::App("com.apple.Preferences".into())))));
    let n = r.sim.inputs() - r.sim.nudges();
    let b = go(&r, &["Battery Health"]);
    assert_eq!(b.failed.as_ref().map(|f| f.error.code), Some(Code::NotPermitted), "{b:?}");
    assert_eq!(r.sim.inputs() - r.sim.nudges(), n);
    assert!(!format!("{b:?}").contains("Airplane"), "{b:?}");
    let _ = std::fs::remove_dir_all(d);
}
