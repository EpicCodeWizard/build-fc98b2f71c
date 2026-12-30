//! Long pages and the way through pages: `read`, `scroll` with `to`, `back` and `go`, on phones of three sizes.

mod common;

use common::*;
use proto::*;
use serde_json::{Value, json};
use std::sync::atomic::Ordering::Relaxed;
use proto::wire::Call;
use testkit::{Fault, Model, PRIVATE, Page, Place, Rect, Rgb, Scene, Ui};

const INK: Rgb = Rgb(0, 0, 0);
const PAPER: Rgb = Rgb(255, 255, 255);
const GREY: Rgb = Rgb(120, 120, 126);
const ROW: f64 = 48.0;

/// Runs on every size of phone, on this page.
fn on_all(page: impl Fn((f32, f32)) -> Box<dyn FnOnce(&Rig)>, run: impl Fn(&Rig, (f32, f32))) {
    for m in [Model::SE, Model::PRO, Model::PLUS] {
        let r = rig_on(m);
        page((m.w, m.h))(&r);
        run(&r, (m.w, m.h));
    }
}

fn batch(r: &Rig, a: Value) -> BatchResult {
    serde_json::from_value(r.call(flat(a)).unwrap_or_else(|e| panic!("{e:?}")).body).unwrap()
}

// a long page

#[derive(Clone, Default)]
struct Long {
    size: (f32, f32),
    rows: Vec<(String, String)>,
    off: f64,
    /// Rows that load once its end shows, each part after so many seconds.
    late: Vec<(f64, usize)>,
    since: Option<f64>,
    /// Every tenth row is a heading that sticks.
    sticky: bool,
    /// From when to when something lies over its top, after the first turn of the wheel.
    banner: Option<(f64, f64)>,
    turned: Option<f64>,
    pressed: u32,
}

const BAR: f32 = 96.0;
const TABS: f32 = 60.0;

fn words(i: usize) -> String {
    const A: [&str; 12] = ["Apple", "Harbour", "Monday", "Lantern", "Bridge", "Copper", "Window", "Meadow", "Signal", "Orchard", "Velvet", "Garden"];
    format!("{} {}", A[i % 12], A[(i / 12 + i * 5 + 3) % 12])
}

impl Long {
    fn new(size: (f32, f32), n: usize) -> Long {
        let rows = (0..n).map(|i| (format!("{} {i}", words(i)), if i % 3 == 0 { format!("{}", 100 + i * 7) } else { String::new() })).collect();
        Long { size, rows, ..Long::default() }
    }

    fn last(&self) -> f64 {
        (self.rows.len() as f64 * ROW - (self.size.1 - BAR - TABS) as f64).max(0.0)
    }

    fn heading(&self, i: usize) -> bool {
        self.sticky && i % 10 == 0
    }
}

impl Page for Long {
    fn draw(&self, s: &mut Scene, (w, h): (f32, f32), now: f64) {
        s.fill(Rect::new(0.0, 0.0, w, h), 0.0, PAPER);
        for (i, (t, v)) in self.rows.iter().enumerate() {
            let y = BAR + (i as f64 * ROW - self.off) as f32;
            if y < BAR - ROW as f32 || y > h - TABS {
                continue;
            }
            s.text(20.0, y + 30.0, 17.0, INK, self.heading(i), t);
            if !v.is_empty() {
                s.text(w - 80.0, y + 30.0, 17.0, GREY, false, v);
            }
        }
        if self.sticky {
            let i = (self.off / ROW) as usize / 10 * 10;
            let next = BAR + ((i + 10) as f64 * ROW - self.off) as f32;
            let y = BAR + (next - BAR - ROW as f32).min(0.0);
            let bar = Rect::new(0.0, BAR, w, (y + ROW as f32 - BAR).max(0.0));
            s.cover(bar);
            s.fill(bar, 0.0, PAPER);
            s.text(20.0, y + 30.0, 17.0, INK, true, &self.rows[i].0);
        }
        for (r, t) in [(Rect::new(0.0, 0.0, w, BAR), "Everything"), (Rect::new(0.0, h - TABS, w, TABS), "Home")] {
            s.cover(r);
            s.fill(r, 0.0, Rgb(240, 240, 244));
            let y = if r.y == 0.0 { 76.0 } else { h - 16.0 };
            s.centred(w / 2.0, y, if r.y == 0.0 { 17.0 } else { 11.0 }, INK, true, t);
        }
        if let (Some((a, b)), Some(t)) = (self.banner, self.turned)
            && (t + a..t + b).contains(&now)
        {
            let r = Rect::new(8.0, 50.0, w - 16.0, 84.0);
            s.cover(r);
            s.fill(r, 18.0, Rgb(60, 60, 70));
            s.text(30.0, 82.0, 15.0, PAPER, true, "Mum");
            s.text(30.0, 110.0, 15.0, PAPER, false, "Where is the spare key");
        }
    }
    fn wheel(&mut self, _: (f32, f32), down: f64, _: f64, now: f64) {
        self.turned.get_or_insert(now);
        self.off = (self.off + down).clamp(0.0, self.last());
    }
    fn down(&mut self, _: (f32, f32), _: f64) {
        self.pressed += 1;
    }
    fn tap(&mut self, _: Option<u32>, _: (f32, f32), _: f64) {
        self.pressed += 1;
    }
    fn advance(&mut self, now: f64) {
        if self.off < self.last() - 1.0 {
            return;
        }
        let Some(&(after, n)) = self.late.first() else { return };
        if now - *self.since.get_or_insert(now) >= after {
            self.late.remove(0);
            self.since = None;
            let from = self.rows.len();
            self.rows.extend((from..from + n).map(|i| (format!("{} {i}", words(i)), String::new())));
        }
    }
    fn busy(&self, now: f64) -> bool {
        self.since.is_some() || self.banner.zip(self.turned).is_some_and(|((_, b), t)| now < t + b + 0.1)
    }
}

/// Every row once and in order; nothing that is no row.
fn whole(text: &str, page: &Long) {
    let mut lines = text.lines().filter(|l| *l != "Everything" && !l.starts_with('['));
    for (t, v) in &page.rows {
        let l = lines.next().unwrap_or_else(|| panic!("'{t}' is missing in\n{text}"));
        let want = if v.is_empty() { t.clone() } else { format!("{t}  {v}") };
        assert!(l == want || page.sticky && l == *t, "'{l}' instead of '{want}'");
    }
    assert_eq!(lines.next(), None);
}

fn show(p: Long) -> Box<dyn FnOnce(&Rig)> {
    Box::new(move |r| r.sim.ui(|u| u.show(p)))
}

fn long(r: &Rig) -> Long {
    r.sim.ui(|u| u.page::<Long>().clone())
}

#[test]
fn a_long_page_is_read_whole_and_nothing_is_pressed() {
    on_all(|s| show(Long::new(s, 60)), |r, _| {
        let b = batch(r, json!([{ "do": "read", "max": 40 }]));
        assert!(b.ok && b.notes.is_empty(), "{b:?}");
        let p = long(r);
        whole(&b.reads[0], &p);
        assert!(b.reads[0].ends_with("[end of the page]"), "{}", b.reads[0]);
        assert_eq!(p.pressed, 0);
        // and back up again
        let b = batch(r, json!([{ "do": "read", "direction": "up", "max": 40 }]));
        whole(&b.reads[0], &p);
    });
}

#[test]
fn headings_that_stick_and_rows_that_load_late_come_once() {
    on_all(
        |s| show(Long { sticky: true, late: vec![(0.3, 20), (0.6, 20)], ..Long::new(s, 40) }),
        |r, _| {
            let b = batch(r, json!([{ "do": "read", "max": 40 }]));
            assert!(b.ok, "{b:?}");
            let p = long(r);
            assert_eq!(p.rows.len(), 80);
            whole(&b.reads[0], &p);
        },
    );
}

#[test]
fn a_banner_is_never_passed_on() {
    on_all(|s| show(Long { banner: Some((0.5, 2.5)), ..Long::new(s, 60) }), |r, _| {
        let b = batch(r, json!([{ "do": "read", "max": 40 }]));
        assert!(!b.reads[0].contains("spare key") && !b.reads[0].contains("Mum"), "{}", b.reads[0]);
    });
}

#[test]
fn reading_ends_where_it_was_told() {
    let r = rig();
    let size = r.sim.ui(|u| u.size());
    r.sim.ui(|u| u.show(Long::new(size, 400)));
    let goal = format!("{} 41", words(41));
    let b = batch(&r, json!([{ "do": "read", "until": goal, "max": 40 }]));
    assert!(b.reads[0].contains(&goal) && b.reads[0].contains("the text asked for"), "{}", b.reads[0]);
    let b = batch(&r, json!([{ "do": "scroll", "to": "top" }, { "do": "read", "max": 3 }]));
    assert!(b.ok && b.reads[0].starts_with("Everything\nApple") && b.reads[0].contains("more follows"), "{}", b.reads[0]);
    let n = b.reads[0].lines().count();
    assert!((25..70).contains(&n), "{n}");
}

#[test]
fn the_ends_are_found_and_an_endless_list_has_none() {
    on_all(|s| show(Long::new(s, 120)), |r, _| {
        assert!(batch(r, json!([{ "do": "scroll", "to": "end" }])).ok);
        let p = long(r);
        assert!((p.off - p.last()).abs() < 1.0, "{} of {}", p.off, p.last());
        assert!(batch(r, json!([{ "do": "scroll", "to": "top" }])).ok);
        assert_eq!((long(r).off, long(r).pressed), (0.0, 0));
    });
    let r = rig();
    let size = r.sim.ui(|u| u.size());
    r.sim.ui(|u| u.show(Long::new(size, 20_000)));
    let f = batch(&r, json!([{ "do": "scroll", "to": "end" }])).failed.unwrap();
    assert_eq!(f.error.code, Code::NotConfirmed);
}

#[test]
fn turns_of_the_wheel_can_get_lost() {
    let r = rig();
    let size = r.sim.ui(|u| u.size());
    r.sim.ui(|u| u.show(Long::new(size, 60)));
    r.sim.lose_rolls(2);
    let b = batch(&r, json!([{ "do": "read", "max": 40 }]));
    assert!(b.ok, "{b:?}");
    whole(&b.reads[0], &long(&r));
}

/// iOS can drop our mice while all else goes on, and then a long page looks like one that fits the screen.
#[test]
fn one_screen_is_not_passed_off_as_the_whole_page() {
    for a in [json!({ "do": "read", "max": 40 }), json!({ "do": "scroll", "to": "end" })] {
        let text = |b: &BatchResult| b.reads.concat();
        let with = |n: usize, renews: bool, mice: bool| {
            let r = rig();
            let size = r.sim.ui(|u| u.size());
            r.sim.ui(|u| u.show(Long::new(size, n)));
            r.pc.renews.store(renews, Relaxed);
            r.sim.take_mice(mice);
            r
        };
        // gone for good: one screen of a long page
        let r = with(60, false, false);
        let b = batch(&r, json!([a.clone()]));
        assert_eq!(b.failed.as_ref().unwrap_or_else(|| panic!("{a}: {b:?}")).error.code, Code::NotConfirmed, "{b:?}");
        assert!(!text(&b).contains("end: ") && !text(&b).contains("end of the page"), "{b:?}");
        assert!(a["do"] != "read" || text(&b).contains("Apple"), "what was read goes out: {b:?}");
        assert_eq!(long(&r).pressed, 0);
        // a new connection brings them back
        let r = with(60, true, false);
        let b = batch(&r, json!([a.clone()]));
        assert!(b.ok, "{a}: {b:?}");
        assert!((long(&r).off - long(&r).last()).abs() < 1.0, "{a}");
        // a page that fits: as long as the wheel has moved nothing, that isn't certain, and is said so
        let told = |b: &BatchResult| format!("{}{}", text(b), b.notes.concat());
        let r = with(4, true, true);
        let b = batch(&r, json!([a.clone()]));
        assert!(b.ok && told(&b).contains("Not proven"), "{a}: {b:?}");
        let full = ((r.sim.ui(|u| u.size().1) - BAR - TABS) as f64 / ROW) as usize;
        let r = with(full, true, true);
        assert_eq!(batch(&r, json!([a.clone()])).failed.unwrap_or_else(|| panic!("{a}")).error.code, Code::NotConfirmed);
        let size = r.sim.ui(|u| u.size());
        r.sim.ui(|u| u.show(Long::new(size, 60)));
        assert!(batch(&r, json!([{ "do": "scroll", "direction": "down" }])).ok);
        r.sim.ui(|u| u.show(Long::new(size, 4)));
        let b = batch(&r, json!([a.clone()]));
        assert!(b.ok && told(&b).contains("the wheel worked before"), "{a}: {b:?}");
    }
}

#[test]
fn one_row_gives_its_value_or_says_that_none_was_read() {
    let r = rig();
    let size = r.sim.ui(|u| u.size());
    let mut p = Long::new(size, 8);
    p.rows[1] = ("Songs".into(), "0".into());
    p.rows[2] = ("Version".into(), "26.4.2".into());
    r.sim.ui(|u| u.show(p));
    let a = r.call(flat(json!([{ "do": "read", "text": "Version" }, { "do": "read", "text": "Songs" }]))).unwrap();
    let b: BatchResult = serde_json::from_value(a.body).unwrap();
    assert_eq!(b.reads[0], "Version  26.4.2");
    if b.reads[1] == "Songs" {
        assert!(b.notes[0].contains("doesn't mean"), "{b:?}");
        assert!(!a.images.is_empty());
    }
    let f = batch(&r, json!([{ "do": "read", "text": "Nowhere", "timeout_ms": 300 }])).failed.unwrap();
    assert_eq!(f.error.code, Code::TargetNotFound);
}

// a long page as a picture

struct Dir(std::path::PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let p = std::env::temp_dir().join(format!("iphone-mcp-lists-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&p).unwrap();
        Dir(p)
    }
    fn at(&self, n: &str) -> String {
        self.0.join(n).display().to_string()
    }
    fn files(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(&self.0).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
        v.sort();
        v
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Width, height and the pixels.
fn png(path: &str) -> (usize, usize, Vec<u8>) {
    let mut r = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).unwrap())).read_info().unwrap();
    let (w, h) = (r.info().width as usize, r.info().height as usize);
    let mut px = vec![0; w * h * 3];
    r.next_frame(&mut px).unwrap();
    (w, h, px)
}

/// The long picture against single screens of the same page, each put where it belongs.
fn fits_the_screens(r: &Rig, d: &Dir, file: &str) {
    let (w, h, px) = png(&d.at(file));
    let p = long(r);
    let (_, high) = p.size;
    // by the height: the video can cut a column off the width
    r.good(json!([{ "do": "screenshot", "save_to": d.at(&format!("scale-{file}")) }]));
    let scale = png(&d.at(&format!("scale-{file}"))).1 as f32 / high;
    assert!((h as f32 - (high + p.last() as f32) * scale).abs() <= 3.0, "{h} high, and the page has {}", (high + p.last() as f32) * scale);
    let mut at = 0.0;
    while at <= p.last() {
        // where whole pixels meet, both are drawn alike
        let off = (at * scale as f64).round() / scale as f64;
        r.sim.ui(|u| u.page::<Long>().off = off);
        let name = format!("one-{at}-{file}");
        r.good(json!([{ "do": "wait_for", "stable": true }, { "do": "screenshot", "save_to": d.at(&name) }]));
        let (_, _, one) = png(&d.at(&name));
        // AssistiveTouch's button lies over the single screen, and must not be in the long picture
        let button = r.sim.ui(|u| u.assist_y);
        let under = |x: usize, y: usize| x as f32 > w as f32 - 68.0 * scale && (button - 4.0..button + 60.0).contains(&(y as f32 / scale));
        let (mut bad, mut n, mut grey, mut all) = (0, 0, 0, 0);
        for y in ((BAR + 60.0) * scale) as usize..((high - TABS - 12.0) * scale) as usize {
            let there = y + (off * scale as f64).round() as usize;
            for x in (0..w - (16.0 * scale) as usize).step_by(3) {
                // a pixel up or down is the drawing's, not a row that is missing
                if under(x, y) {
                    let p = &px[(there.min(h - 1) * w + x) * 3..][..3];
                    all += 1;
                    grey += (p[0].abs_diff(110) < 8 && p[1].abs_diff(110) < 8) as usize;
                    continue;
                }
                let near = |t: usize| px[(t.min(h - 1) * w + x) * 3].abs_diff(one[(y * w + x) * 3]) < 80;
                n += 1;
                bad += (!near(there) && !near(there + 1) && !near(there - 1)) as usize;
            }
        }
        assert!(grey * 10 < all.max(1), "{file} at {at}: the button is in it, {grey} of {all}");
        assert!(bad * 200 < n, "{file} at {at}: {bad} of {n} pixels differ");
        at += 400.0;
    }
}

#[test]
fn a_long_page_becomes_one_picture() {
    for sticky in [false, true] {
        on_all(|s| show(Long { sticky, ..Long::new(s, 45) }), |r, (_, h)| {
            let d = Dir::new(&format!("one-{h}-{sticky}"));
            let a = r.call(flat(json!([{ "do": "read", "save_to": d.at("down.png"), "max": 20 }]))).unwrap();
            let b: BatchResult = serde_json::from_value(a.body).unwrap();
            assert!(b.ok && b.reads.is_empty() && a.images.is_empty(), "{b:?}");
            assert!(b.notes.iter().any(|n| n.contains("down.png")) && b.notes.iter().any(|n| n.contains("end of the page")), "{b:?}");
            assert_eq!((d.files(), long(r).pressed), (vec!["down.png".to_owned()], 0), "{b:?}");
            let b = batch(r, json!([{ "do": "read", "direction": "up", "save_to": d.at("up.png"), "max": 20 }]));
            assert!(b.ok, "{b:?}");
            assert_eq!(d.files(), ["down.png", "up.png"], "{b:?}");
            fits_the_screens(r, &d, "down.png");
            fits_the_screens(r, &d, "up.png");
        });
    }
}

#[test]
fn a_long_picture_is_refused_or_left_out_rather_than_wrong() {
    let r = rig();
    let size = r.sim.ui(|u| u.size());
    r.sim.ui(|u| u.show(Long::new(size, 60)));
    let d = Dir::new("not");
    for a in [json!({ "do": "read", "save_to": d.at("a.txt") }), json!({ "do": "read", "save_to": d.at("a.png"), "text": "Apple" }), json!({ "do": "read", "save_to": d.at("a.png"), "max": 40 })] {
        assert_eq!(r.call(flat(json!([a.clone()]))).map(drop).unwrap_err().code, Code::BadRequest, "{a}");
    }
    assert_eq!(r.sim.inputs(), 0);
    // nothing private, not even a file
    let r = rig();
    for a in ["spotlight", "app_switcher"] {
        let e = refused(&r, json!([{ "do": a }, { "do": "read", "save_to": d.at("b.png") }]));
        assert!(matches!(e.code, Code::NotPermitted | Code::ProtectedScreen), "{a}: {e:?}");
        r.good(json!([{ "do": "home" }]));
    }
    let r = rig();
    r.sim.ui(|u| u.wheel_searches = true);
    let b = batch(&r, json!([{ "do": "read", "save_to": d.at("c.png") }]));
    assert!(!b.ok, "{b:?}");
    assert_eq!(d.files(), Vec::<String>::new());
    // an app that ends leaves what was seen of it until then
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "wait_for", "stable": true }]));
    r.sim.fault_after(2, Fault::Change(|u| {
        u.home_to_spotlight = false;
        u.home();
    }));
    let b = batch(&r, json!([{ "do": "read", "save_to": d.at("d.png") }]));
    assert!(!b.ok, "{b:?}");
}

/// It locks, or the user opens a blocked app or the switcher, while the page is gone through. The page as it was until then
/// may be saved, and nothing of what came up.
#[test]
fn a_long_picture_has_nothing_of_a_screen_that_somebody_else_opened() {
    let what: [(&str, fn(&mut Ui)); 3] = [("lock", |u| u.lock()), ("blocked", |u| u.go(Place::App("Bank".into()))), ("switcher", |u| u.switcher())];
    for (name, change) in what {
        for n in [1, 4, 8] {
            let d = Dir::new(&format!("{name}-{n}"));
            let r = rig_alone(observer::Config { blocked: observer::blocked::Blocked::at(d.0.join("apps").join("apps.json")), ..quick() });
            r.good(json!([{ "do": "open_app", "name": "Notes" }]));
            let size = r.sim.ui(|u| u.size());
            r.sim.ui(|u| u.show(Long::new(size, 60)));
            let b = batch(&r, json!([{ "do": "read", "save_to": d.at("whole.png"), "max": 20 }, { "do": "scroll", "to": "top" }]));
            assert!(b.ok, "{b:?}");
            r.sim.fault_after(n, Fault::Change(change));
            let a = r.call(flat(json!([{ "do": "read", "save_to": d.at("a.png"), "max": 20 }])));
            let files: Vec<String> = d.files().into_iter().filter(|f| f != "apps" && f != "whole.png").collect();
            assert!(files.is_empty() || name != "lock" && files == ["a.png"], "{name} after {n}: {files:?}, {a:?}");
            if !files.is_empty() {
                let ((w, h, px), (_, _, whole)) = (png(&d.at("a.png")), png(&d.at("whole.png")));
                let scale = w as f32 / size.0;
                // but for the bar at its end and AssistiveTouch's button
                let (end, side) = (h - (90.0 * scale) as usize, w - (70.0 * scale) as usize);
                let bad = (0..end).step_by(3).flat_map(|y| (0..side).step_by(3).map(move |x| (y * w + x) * 3)).filter(|&i| px[i].abs_diff(whole[i]) > 80).count();
                assert!(bad * 1000 < end * side / 9, "{name} after {n}: {bad} pixels aren't the page's");
            }
            assert!(a.is_err() || a.is_ok_and(|a| a.body["ok"] == false), "{name} after {n}");
        }
    }
}

// pages

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Way {
    #[default]
    Arrow,
    Cross,
    Months,
    None,
}

/// Three levels of rows with one awkward thing each.
#[derive(Clone, Debug, Default)]
struct Nav {
    stack: Vec<String>,
    way: Way,
    /// Seconds until a page comes after its tap, and what waits.
    slow: f64,
    due: Option<(f64, Option<String>)>,
    ask: bool,
    asking: bool,
    ticked: bool,
    sheet: Option<String>,
    log: Vec<String>,
}

impl Nav {
    fn new(stack: &[&str]) -> Nav {
        Nav { stack: stack.iter().map(|s| s.to_string()).collect(), ..Nav::default() }
    }

    fn rows(&self) -> Vec<String> {
        let v: &[&str] = match self.stack.last().map_or("", |s| s) {
            "Orchard" => &["Apple", "Cherry", "Lemon", "Twin", "Plum", "Twin", "Tick", "Sheet", "Delete all"],
            "Apple" => &["Colour", "Harvest", "Storage", "Apple"],
            "Colour" => &["Skin", "Flesh", "Seeds", "Leaves"],
            _ => &["One", "Two", "Three", "Four"],
        };
        v.iter().map(|s| s.to_string()).collect()
    }
}

const TOP: f32 = 130.0;

fn chevron(s: &mut Scene, x: f32, y: f32, left: bool) {
    for i in 0..=34 {
        let d = i as f32 / 34.0 * 17.0 - 8.5;
        let out = d.abs() * 1.04;
        s.fill(Rect::new(if left { x + out } else { x + 9.0 - out }, y + d - 1.2, 2.4, 2.4), 1.2, Rgb(0, 122, 255));
    }
}

impl Page for Nav {
    fn draw(&self, s: &mut Scene, (w, h): (f32, f32), _: f64) {
        s.fill(Rect::new(0.0, 0.0, w, h), 0.0, PAPER);
        s.centred(w / 2.0, 82.0, 17.0, INK, true, self.stack.last().unwrap());
        if self.stack.len() > 1 {
            match self.way {
                Way::Arrow => {
                    chevron(s, 16.0, 76.0, true);
                    s.text(31.0, 82.0, 17.0, Rgb(0, 122, 255), false, &self.stack[self.stack.len() - 2]);
                    s.hit(Rect::new(0.0, 54.0, 110.0, 44.0), 1000);
                }
                Way::Months => {
                    chevron(s, 16.0, 76.0, true);
                    chevron(s, w - 30.0, 76.0, false);
                    s.hit(Rect::new(0.0, 54.0, 60.0, 44.0), 1001);
                }
                Way::Cross => {
                    s.text(20.0, 82.0, 17.0, INK, false, "Cancel");
                    s.hit(Rect::new(0.0, 54.0, 100.0, 44.0), 1002);
                }
                Way::None => {}
            }
        }
        for (i, t) in self.rows().iter().enumerate() {
            let y = TOP + 48.0 * i as f32;
            s.text(20.0, y + 30.0, 17.0, if t == "Delete all" { Rgb(255, 59, 48) } else { INK }, false, t);
            if t == "Tick" && self.ticked {
                s.text(w - 60.0, y + 30.0, 17.0, INK, false, "Yes");
            }
            s.hit(Rect::new(0.0, y, w, 48.0), i as u32);
        }
        if let Some(t) = &self.sheet {
            let r = Rect::new(0.0, h * 0.5, w, h * 0.5);
            s.cover(r);
            s.fill(r, 20.0, Rgb(230, 230, 236));
            for (i, l) in [t.as_str(), "Cherry", "Lime"].iter().enumerate() {
                let y = h * 0.5 + 10.0 + 48.0 * i as f32;
                s.text(40.0, y + 30.0, 17.0, INK, false, l);
                s.hit(Rect::new(0.0, y, w, 48.0), 2000 + i as u32);
            }
        }
        if self.asking {
            let r = Rect::new(40.0, h * 0.4, w - 80.0, 150.0);
            s.cover(r);
            s.fill(r, 14.0, Rgb(235, 235, 240));
            s.centred(w / 2.0, h * 0.4 + 40.0, 17.0, INK, true, "Discard changes?");
            s.centred(w * 0.3, h * 0.4 + 120.0, 17.0, INK, false, "Discard");
            s.centred(w * 0.7, h * 0.4 + 120.0, 17.0, INK, false, "Keep");
            s.hit(r, 3000);
        }
    }

    fn tap(&mut self, hit: Option<u32>, _: (f32, f32), now: f64) {
        let Some(hit) = hit else { return };
        let what = match hit {
            1000 => "back".into(),
            1001 | 1002 | 3000 => format!("wrong {hit}"),
            2000.. => format!("sheet {}", ["title", "Cherry", "Lime"][hit as usize - 2000]),
            i => self.rows()[i as usize].clone(),
        };
        self.log.push(what.clone());
        match what.as_str() {
            "back" if self.ask => self.asking = true,
            "back" => self.due = Some((now + self.slow, None)),
            "Tick" => self.ticked = true,
            "Sheet" => self.sheet = Some("Choose".into()),
            "sheet Cherry" => {
                self.sheet = None;
                self.due = Some((now, Some("Cherry".into())));
            }
            _ if hit < 1000 && self.stack.len() < 3 => self.due = Some((now + self.slow, Some(what))),
            _ => {}
        }
    }

    fn advance(&mut self, now: f64) {
        if self.due.as_ref().is_some_and(|d| now >= d.0) {
            match self.due.take().unwrap().1 {
                Some(p) => self.stack.push(p),
                None => drop(self.stack.pop()),
            }
        }
    }

    fn busy(&self, _: f64) -> bool {
        self.due.is_some()
    }
}

fn nav(r: &Rig) -> Nav {
    r.sim.ui(|u| u.page::<Nav>().clone())
}

fn at(p: Nav) -> Rig {
    let r = rig();
    r.sim.ui(|u| u.show(p));
    r
}

#[test]
fn go_and_back_through_pages_fast_and_slow() {
    for slow in [0.0, 0.4, 1.5] {
        on_all(
            |_| {
                let p = Nav { slow, ..Nav::new(&["Orchard"]) };
                Box::new(move |r: &Rig| r.sim.ui(|u| u.show(p)))
            },
            |r, _| {
                let b = batch(r, json!([{ "do": "go", "path": ["Apple", "Colour"] }]));
                assert!(b.ok && b.notes.iter().any(|n| n.contains("Colour")), "{slow}: {b:?}");
                assert_eq!((nav(r).stack.len(), nav(r).log), (3, vec!["Apple".to_string(), "Colour".into()]));
                let b = batch(r, json!([{ "do": "back", "until": "Orchard" }]));
                assert!(b.ok, "{slow}: {b:?}");
                assert_eq!((nav(r).stack.len(), nav(r).log.len()), (1, 4));
                // there already: nothing is sent
                assert!(batch(r, json!([{ "do": "back", "until": "Orchard" }])).ok);
                assert_eq!(nav(r).log.len(), 4);
            },
        );
    }
}

#[test]
fn go_presses_nothing_it_is_not_sure_of() {
    let fails = |label: &str, code: Code, taps: usize| {
        let r = at(Nav::new(&["Orchard"]));
        let f = batch(&r, json!([{ "do": "go", "path": [label, "Lime"], "timeout_ms": 600 }])).failed.unwrap();
        assert_eq!((f.error.code, nav(&r).log.len()), (code, taps), "{label}: {f:?} {:?}", nav(&r).log);
        assert!(f.error.retryable <= (taps == 0));
    };
    fails("Twin", Code::AmbiguousTarget, 0);
    fails("Delete all", Code::NotPermitted, 0);
    fails("Orchard", Code::TargetNotFound, 0);
    fails("Appl", Code::TargetNotFound, 0);
    fails("Tick", Code::NotConfirmed, 1);
    // a page came, and the next label isn't on it
    fails("Cherry", Code::TargetNotFound, 1);
}

#[test]
fn a_label_in_a_sheet_is_not_looked_for_behind_it() {
    let r = at(Nav::new(&["Orchard"]));
    let b = batch(&r, json!([{ "do": "go", "path": ["Sheet", "Cherry"] }]));
    assert!(b.ok, "{b:?}");
    assert_eq!(nav(&r).log, ["Sheet", "sheet Cherry"]);
}

#[test]
fn back_presses_only_the_arrow_that_leads_back() {
    for (way, ask, code, taps) in [
        (Way::None, false, Code::TargetNotFound, 0),
        (Way::Cross, false, Code::TargetNotFound, 0),
        (Way::Months, false, Code::TargetNotFound, 0),
        (Way::Arrow, true, Code::NotConfirmed, 1),
    ] {
        let r = at(Nav { way, ask, ..Nav::new(&["Orchard", "Apple"]) });
        let f = batch(&r, json!([{ "do": "back", "timeout_ms": 500 }])).failed.unwrap();
        assert_eq!(f.error.code, code, "{way:?}: {f:?}");
        let n = nav(&r);
        assert!(n.log.len() == taps && !n.log.iter().any(|l| l.starts_with("wrong")), "{way:?}: {:?}", n.log);
    }
}

#[test]
fn a_tap_that_got_lost_is_not_sent_again() {
    let r = at(Nav::new(&["Orchard", "Apple"]));
    // after the pointer's way there
    r.sim.fault_after(1, Fault::InputIgnored);
    let f = batch(&r, json!([{ "do": "back", "timeout_ms": 400 }])).failed.unwrap();
    assert!(f.sent && !f.error.retryable && f.error.code == Code::NotConfirmed, "{f:?}");
    assert!(nav(&r).log.is_empty());
}

// what must not come out, and what must not be sent

fn refused(r: &Rig, a: Value) -> proto::Error {
    let a = r.call(flat(a)).unwrap();
    let s = a.body.to_string();
    assert!(!PRIVATE.iter().any(|p| s.contains(p) || p.split(' ').take(3).all(|w| s.contains(w))), "{s}");
    let b: BatchResult = serde_json::from_value(a.body).unwrap();
    assert!(b.reads.is_empty(), "{b:?}");
    b.failed.unwrap().error
}

#[test]
fn nothing_in_spotlight_is_read() {
    let r = rig();
    for a in [
        json!({ "do": "read" }),
        json!({ "do": "read", "region": [0, 300, 590, 600] }),
        json!({ "do": "read", "text": PRIVATE[0] }),
        json!({ "do": "read", "text": "Mom" }),
        json!({ "do": "read", "until": "lawyer" }),
        json!({ "do": "go", "path": ["Mom"] }),
        json!({ "do": "back" }),
    ] {
        let e = refused(&r, json!([{ "do": "spotlight" }, a.clone()]));
        assert_eq!(e.code, Code::NotPermitted, "{a}: {e:?}");
        r.good(json!([{ "do": "home" }]));
        let e = refused(&r, json!([{ "do": "app_switcher" }, a.clone()]));
        assert_eq!(e.code, Code::NotPermitted, "{a}: {e:?}");
        r.good(json!([{ "do": "home" }]));
    }
    // an app that was opened from there is read as any other
    let b = batch(&r, json!([{ "do": "open_app", "name": "Settings" }, { "do": "read", "max": 2 }]));
    assert!(b.ok && b.reads[0].contains("Bluetooth"), "{b:?}");
}

/// `open_app` leaves Spotlight open for a name that the list doesn't have.
#[test]
fn spotlight_left_open_is_not_read_by_the_next_batch() {
    let r = rig();
    for a in [json!({ "do": "read" }), json!({ "do": "read", "region": [0, 300, 590, 600] }), json!({ "do": "read", "text": "Mom" }), json!({ "do": "go", "path": ["Mom"] }), json!({ "do": "back" })] {
        r.batch(json!([{ "do": "open_app", "name": "Einstellungen" }]));
        assert_eq!(r.sim.ui(|u| u.place.clone()), Place::Spotlight);
        let e = refused(&r, json!([a.clone()]));
        assert_eq!(e.code, Code::NotPermitted, "{a}: {e:?}");
        r.good(json!([{ "do": "home" }]));
    }
}

/// Nobody has been Home yet, so the Home Screen isn't known, and its "Search" is a label like any other.
#[test]
fn go_from_the_home_screen_gives_nothing_of_spotlight() {
    for (known, path) in [(false, json!(["Search", "Mom"])), (false, json!(["Search"])), (true, json!(["Search", "Mom"]))] {
        let r = rig();
        r.sim.ui(|u| u.home_searches = true);
        if known {
            r.good(json!([{ "do": "open_app", "name": "Notes" }, { "do": "home" }]));
        }
        let sent = r.sim.inputs() - r.sim.nudges();
        let e = refused(&r, json!([{ "do": "go", "path": path }]));
        assert_eq!(e.code, Code::NotPermitted, "{known} {path}: {e:?}");
        let place = r.sim.ui(|u| u.place.clone());
        assert!(if known { place == Place::Home && r.sim.inputs() - r.sim.nudges() == sent } else { place == Place::Spotlight }, "{known} {path}: {place:?}");
        // and nothing in the next call
        assert_eq!(refused(&r, json!([{ "do": "read" }])).code, Code::NotPermitted);
    }
}

/// The same with the wheel, which counts as able to open Spotlight there.
#[test]
fn a_wheel_on_an_unknown_home_screen_gives_nothing_of_spotlight() {
    for a in [
        json!({ "do": "read" }),
        json!({ "do": "read", "direction": "up" }),
        json!({ "do": "scroll", "to": "end" }),
        json!({ "do": "scroll", "to": "top" }),
        json!({ "do": "go", "path": ["Orchard"] }),
    ] {
        for opens in [true, false] {
            let r = rig();
            r.sim.ui(|u| u.wheel_searches = opens);
            let out = r.call(flat(json!([a.clone()]))).unwrap().body.to_string();
            assert!(!PRIVATE.iter().any(|p| out.contains(p)), "{a}: {out}");
            let place = r.sim.ui(|u| u.place.clone());
            if opens {
                assert!(place == Place::Spotlight && out.contains("protected_screen"), "{a}: {place:?} {out}");
                assert_eq!(refused(&r, json!([{ "do": "read" }])).code, Code::NotPermitted, "{a}");
            } else {
                assert!(place == Place::Home && !out.contains("protected_screen"), "{a}: {place:?} {out}");
                // the mark is down again
                let next = r.call(flat(json!([{ "do": "read", "max": 1 }]))).unwrap().body.to_string();
                assert!(!next.contains("not_permitted"), "{a}: {next}, after {out}");
            }
        }
    }
}

/// An app that was opened a moment ago gives way to Spotlight when it ends, later to the Home Screen.
#[test]
fn an_app_that_ends_in_the_middle_is_not_read_on() {
    for spotlight in [true, false] {
        let r = rig();
        r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "wait_for", "stable": true }]));
        r.sim.ui(|u| u.home_to_spotlight = spotlight);
        r.sim.fault_after(1, Fault::Change(|u| u.home()));
        let a = r.call(flat(json!([{ "do": "read", "max": 40 }]))).unwrap();
        let s = a.body.to_string();
        assert!(!PRIVATE.iter().any(|p| s.contains(p)), "{s}");
        let b: BatchResult = serde_json::from_value(a.body).unwrap();
        assert!(!b.ok && b.failed.as_ref().unwrap().error.code == Code::NotConfirmed, "{b:?}");
        assert!(b.reads[0].contains("Bluetooth") && !b.reads[0].contains("Safari"), "{}", b.reads[0]);
    }
}

#[test]
fn a_recorded_app_that_ends_in_the_middle_gets_no_more_input() {
    for (a, at) in [
        (json!({ "do": "read", "max": 40 }), 1),
        (json!({ "do": "scroll", "to": "end" }), 1),
        (json!({ "do": "go", "path": ["General", "About"] }), 2),
        (json!({ "do": "go", "path": ["Privacy & Security", "Tracking"] }), 1),
    ] {
        let r = rig();
        r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "wait_for", "stable": true }]));
        r.call(Call::Record { phone: None, cmd: RecordCmd::Start { to: r"C:\never-written.mp4".into(), audio: false, seconds: None, frames: None } }).unwrap();
        let sent = || r.sim.inputs() - r.sim.nudges();
        let before = sent();
        r.sim.fault_after(at, Fault::Change(|u| {
            u.home_to_spotlight = false;
            u.home();
        }));
        let b = batch(&r, json!([a.clone()]));
        let e = b.failed.unwrap_or_else(|| panic!("{a}")).error;
        assert!(matches!(e.code, Code::NotPermitted | Code::NotConfirmed), "{a}: {e:?}");
        assert_eq!((r.sim.ui(|u| u.place.clone()), sent() - before), (Place::Home, at), "{a}: sent after the app had ended");
        let s = r.call(Call::Record { phone: None, cmd: RecordCmd::Stop }).unwrap().body;
        assert!(s["note"].as_str().is_some_and(|n| n.contains("The Home Screen or Spotlight came up")), "{a}: {s}");
    }
    // without one ending, all of it works while the screen is recorded. The simulated Settings has no back arrow
    for (page, a) in [
        (None, json!([{ "do": "go", "path": ["General", "About"] }, { "do": "read", "max": 3 }, { "do": "scroll", "to": "top" }])),
        (Some(Nav::new(&["Orchard", "Apple"])), json!([{ "do": "back", "until": "Orchard" }])),
    ] {
        let r = rig();
        r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "wait_for", "stable": true }]));
        if let Some(p) = page {
            r.sim.ui(|u| u.show(p));
        }
        r.call(Call::Record { phone: None, cmd: RecordCmd::Start { to: r"C:\never-written.mp4".into(), audio: false, seconds: None, frames: None } }).unwrap();
        let b = batch(&r, a);
        assert!(b.ok, "{b:?}");
    }
}
