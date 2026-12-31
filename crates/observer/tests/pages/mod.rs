//! Controls that a finger moves, as the simulated phone shows them, each with its awkward sides.
#![allow(dead_code)]

use testkit::{Page, Rect, Rgb, Scene};

const PAGE: Rgb = Rgb(242, 242, 247);
const CARD: Rgb = Rgb(255, 255, 255);
const INK: Rgb = Rgb(0, 0, 0);
const GREY: Rgb = Rgb(120, 120, 128);
const RAIL: Rgb = Rgb(210, 210, 216);
const BLUE: Rgb = Rgb(0, 122, 255);
const SLOP: f32 = 10.0;

fn page(s: &mut Scene, size: (f32, f32), title: &str) {
    s.fill(Rect::new(0.0, 0.0, size.0, size.1), 0.0, PAGE);
    s.centred(size.0 / 2.0, 70.0, 17.0, INK, true, title);
}

/// A finger on something that follows it after iOS's slop.
#[derive(Clone, Copy)]
struct Touch {
    from: (f32, f32),
    last: (f32, f32),
    since: f64,
}

impl Touch {
    fn new(p: (f32, f32), now: f64) -> Touch {
        Touch { from: p, last: p, since: now }
    }

    fn way(&self, slop: f32) -> (f32, f32) {
        let f = |a: f32, b: f32| if (b - a).abs() <= slop { 0.0 } else { b - a - slop * (b - a).signum() };
        (f(self.from.0, self.last.0), f(self.from.1, self.last.1))
    }
}

#[derive(Clone)]
pub struct Column {
    pub values: Vec<String>,
    /// The row in the middle, in between while it turns.
    pub at: f32,
    pub endless: bool,
    /// Rows outside of it can't be chosen: the wheel goes back.
    pub allowed: std::ops::RangeInclusive<usize>,
    goal: Option<f32>,
    rested: f64,
}

impl Column {
    pub fn new<T: ToString>(values: impl IntoIterator<Item = T>, at: usize, endless: bool) -> Column {
        let values: Vec<String> = values.into_iter().map(|v| v.to_string()).collect();
        Column { allowed: 0..=values.len() - 1, values, at: at as f32, endless, goal: None, rested: 0.0 }
    }

    pub fn allow(mut self, r: std::ops::RangeInclusive<usize>) -> Column {
        self.allowed = r;
        self
    }

    pub fn row(&self) -> usize {
        self.at.round().rem_euclid(self.values.len() as f32) as usize
    }

    pub fn value(&self) -> &str {
        &self.values[self.row()]
    }

    fn get(&self, i: i32) -> Option<&str> {
        let n = self.values.len() as i32;
        let i = if self.endless { i.rem_euclid(n) } else { i };
        self.values.get(usize::try_from(i).ok()?).map(|s| s.as_str())
    }

    fn end(&self) -> f32 {
        self.values.len() as f32 - 1.0
    }
}

/// Wheels side by side.
pub struct Wheels {
    pub columns: Vec<Column>,
    pub mid: f32,
    pub row: f32,
    /// The first wheel, turned to a month, cuts off the days of the second.
    pub months: bool,
    /// Its rows are pictures.
    pub mute: bool,
    /// Taps on the row in the middle, which open the number pad, and values that were chosen.
    pub pads: u32,
    pub chosen: Vec<String>,
    /// Every so many strokes it goes on by 13 rows after the finger left, as iOS does when it still sees speed.
    runs_on: Option<u32>,
    pub strokes: u32,
    pub dark: bool,
    /// The keyboard stands under it.
    pub keyboard: bool,
    /// After the first stroke a notification hangs over the top of the page for so many seconds. It says this.
    pub banner: Option<(f64, &'static str)>,
    /// The app takes so long to bring the wheel to rest after the finger left.
    pub lazy: f64,
    /// Somebody turns it row by row, and rests at each.
    pub creeps: bool,
    /// A tap beside the wheels turns the first one there, as a button that sets it does.
    pub sets: Option<f32>,
    /// The sheet with the wheel closes after so many strokes, and a list with the same words is under it.
    pub closes_after: Option<u32>,
    /// Fingers on the notification, and on the page under the sheet.
    pub strays: u32,
    /// It comes at once, whatever the finger did.
    pub drops_in: bool,
    /// The value stands in the title, too.
    pub tells: bool,
    /// A clock below the wheels: twice a second there is something new to read.
    pub ticks: bool,
    /// So long after `leaves` was said somebody turns the first wheel away.
    pub leaves_in: f64,
    pub leaves: bool,
    leaving: Option<f64>,
    hangs: Option<f64>,
    due: Option<(usize, f64, f32)>,
    touch: Option<(usize, Touch, f32)>,
    moved: bool,
}

impl Wheels {
    pub fn new(columns: Vec<Column>) -> Wheels {
        Wheels { columns, mid: 420.0, row: 32.0, months: false, mute: false, pads: 0, chosen: Vec::new(), runs_on: None, strokes: 0, dark: false, keyboard: false, banner: None, lazy: 0.0, creeps: false, sets: None, closes_after: None, strays: 0, drops_in: false, tells: false, ticks: false, leaves_in: 0.0, leaves: false, leaving: None, hangs: None, due: None, touch: None, moved: false }
    }

    pub fn closed(&self) -> bool {
        self.closes_after.is_some_and(|n| self.strokes >= n)
    }

    fn banner_shows(&self, now: f64) -> Option<&'static str> {
        self.banner.filter(|b| self.hangs.is_some_and(|t| now - t < b.0)).map(|b| b.1)
    }

    pub fn runs_on(mut self, every: Option<u32>) -> Wheels {
        self.runs_on = every;
        self
    }

    /// The text grows with the rows.
    pub fn looks(mut self, dark: bool, row: f32) -> Wheels {
        (self.dark, self.row) = (dark, row);
        self
    }

    /// Somebody else's finger sent it there.
    pub fn send(&mut self, i: usize, to: f32) {
        self.columns[i].goal = Some(to);
    }

    pub fn x(&self, i: usize, w: f32) -> f32 {
        w * (i as f32 + 0.5) / self.columns.len() as f32
    }

    pub fn said(&self) -> String {
        self.columns.iter().map(Column::value).collect::<Vec<_>>().join(" ")
    }
}

const TURN: f32 = 0.3;
/// Where the notification ends.
const BANNER: f32 = 150.0;

impl Page for Wheels {
    fn draw(&self, s: &mut Scene, (w, h): (f32, f32), now: f64) {
        page(s, (w, h), &if self.tells { self.said() } else { "Harvest".into() });
        if self.closed() {
            for (i, t) in self.columns[0].values.iter().enumerate() {
                s.text(24.0, 150.0 + 45.0 * i as f32, 17.0, INK, false, t);
            }
            return;
        }
        if self.mid > 260.0 {
            s.text(24.0, 160.0, 17.0, INK, false, "Choose a time");
        }
        if self.dark {
            s.fill(Rect::new(0.0, 0.0, w, h), 0.0, Rgb(28, 28, 30));
        }
        s.fill(Rect::new(10.0, self.mid - self.row * 0.5, w - 20.0, self.row), 8.0, if self.dark { Rgb(58, 58, 62) } else { Rgb(222, 222, 228) });
        for (i, c) in self.columns.iter().enumerate() {
            let near = c.at.round() as i32;
            for k in near - 3..=near + 3 {
                let by = k as f32 - c.at;
                let (a, Some(t)) = (by * TURN, c.get(k)) else { continue };
                // three on either side, as on iOS
                if a.abs() > 0.95 {
                    continue;
                }
                let y = self.mid + self.row / TURN * a.sin();
                let v = (by.abs() * 62.0).min(190.0) as u8;
                let v = if self.dark { 255 - v } else { v };
                if self.mute {
                    // a leaf or a drop, by its number
                    let d = 10.0 + (k.rem_euclid(3) * 3) as f32;
                    s.fill(Rect::new(self.x(i, w) - d / 2.0, y - 7.0, d, 14.0), 4.0, Rgb(v, v, v));
                    continue;
                }
                let n = s.texts.len();
                // flattened, as they lie on a drum
                let size = 20.0 * self.row / 32.0 * a.cos();
                s.centred(self.x(i, w), y + 0.35 * size, size, Rgb(v, v, v), false, t);
                // the reader never sees a single 0, and nothing for certain that far off the middle
                if t == "0" || by.abs() > 2.4 {
                    s.texts.truncate(n);
                }
            }
        }
        s.centred(w / 2.0, h - 90.0, 17.0, BLUE, false, "Done");
        if self.ticks {
            let t = (now * 2.0) as u32;
            s.text(24.0, h - 140.0, 17.0, INK, false, &format!("{}:{:02}", t / 60, t % 60));
        }
        if self.keyboard {
            testkit::keys(s, Rect::new(0.0, 0.0, w, h));
        }
        if let Some(t) = self.banner_shows(now) {
            let r = Rect::new(8.0, 50.0, w - 16.0, BANNER - 50.0);
            s.cover(r);
            s.fill(r, 20.0, Rgb(250, 250, 252));
            s.fill(Rect::new(22.0, 74.0, 36.0, 36.0), 8.0, BLUE);
            s.text(72.0, 86.0, 15.0, INK, true, "Garden");
            s.text(72.0, 108.0, 15.0, INK, false, t);
        }
    }

    fn down(&mut self, p: (f32, f32), now: f64) {
        self.moved = false;
        if self.closed() || p.1 < BANNER && self.banner_shows(now).is_some() {
            self.strays += 1;
            return;
        }
        if (p.1 - self.mid).abs() < self.row * 3.6 {
            let i = ((p.0 / 428.0 * self.columns.len() as f32) as usize).min(self.columns.len() - 1);
            self.columns[i].goal = None;
            // a finger stops it, also what the app was still to do
            self.due.take_if(|d| d.0 == i);
            self.touch = Some((i, Touch::new(p, now), self.columns[i].at));
        }
    }

    fn drag(&mut self, p: (f32, f32), _: f64) {
        let Some((i, t, at)) = &mut self.touch else { return };
        t.last = p;
        let c = &mut self.columns[*i];
        c.at = *at - t.way(SLOP).1 / self.row;
        if !c.endless {
            c.at = c.at.clamp(-0.4, c.end() + 0.4);
        }
        self.moved = true;
    }

    fn up(&mut self, _: (f32, f32), now: f64) {
        if let Some((i, _, from)) = self.touch.take() {
            self.strokes += 1;
            self.hangs.get_or_insert(now);
            let on = self.runs_on.is_some_and(|n| self.strokes.is_multiple_of(n));
            let c = &mut self.columns[i];
            let to = c.at.round() + if on { 13.0 * (c.at - from).signum() } else { 0.0 };
            let to = if c.endless { to } else { to.clamp(0.0, c.end()) };
            if self.lazy > 0.0 { self.due = Some((i, now + self.lazy, to)) } else { c.goal = Some(to) }
        }
    }

    fn tap(&mut self, _: Option<u32>, p: (f32, f32), now: f64) {
        self.touch = None;
        if self.closed() || p.1 < BANNER && self.banner_shows(now).is_some() {
            // `down` counted it
            return;
        }
        let i = ((p.0 / 428.0 * self.columns.len() as f32) as usize).min(self.columns.len() - 1);
        let by = ((p.1 - self.mid) / self.row).round();
        if by.abs() > 4.0 {
            if let Some(to) = self.sets.take() {
                self.columns[0].goal = Some(to);
            }
        } else if by == 0.0 {
            self.pads += 1;
        } else if by.abs() < 3.0 {
            let c = &mut self.columns[i];
            c.goal = Some(c.at.round() + by);
        }
    }

    fn advance(&mut self, now: f64) {
        if std::mem::take(&mut self.drops_in) {
            self.hangs = Some(now);
        }
        if std::mem::take(&mut self.leaves) {
            self.leaving = Some(now + self.leaves_in);
        }
        if self.leaving.take_if(|t| now >= *t).is_some() {
            self.send(0, 9.0);
        }
        if let Some((i, _, to)) = self.due.take_if(|d| now >= d.1) {
            self.columns[i].goal = Some(to);
        }
        if self.creeps {
            let c = &mut self.columns[0];
            if c.goal.is_none() && now - c.rested > 0.4 && c.at < c.end() {
                c.goal = Some(c.at.round() + 1.0);
            }
        }
        let mut done = None;
        for (i, c) in self.columns.iter_mut().enumerate() {
            let Some(g) = c.goal else { continue };
            // no faster than iOS's runs on
            c.at += ((g - c.at) * 0.35).clamp(-0.5, 0.5);
            if (g - c.at).abs() < 0.02 {
                (c.at, c.goal, c.rested) = (g, None, now);
                done = Some(i);
            }
        }
        if let Some(i) = done {
            self.chosen.push(self.said());
            if self.months && i == 0 {
                let days = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][self.columns[0].row()];
                let c = &mut self.columns[1];
                c.values = (1..=days).map(|d: i32| d.to_string()).collect();
                c.allowed = 0..=days as usize - 1;
                if c.at > c.end() {
                    c.goal = Some(c.end());
                }
            }
        }
        for c in &mut self.columns {
            if c.goal.is_none() && c.rested > 0.0 && now - c.rested > 0.2 && !c.allowed.contains(&c.row()) {
                c.goal = Some(if c.row() < *c.allowed.start() { *c.allowed.start() } else { *c.allowed.end() } as f32);
            }
        }
    }

    fn busy(&self, now: f64) -> bool {
        let creeps = self.creeps && self.columns[0].at < self.columns[0].end();
        let hangs = self.drops_in || self.banner.is_some_and(|b| self.hangs.is_some_and(|t| now - t < b.0 + 0.2));
        self.ticks || self.leaves || self.leaving.is_some() || self.touch.is_some() || self.due.is_some() || creeps || hangs || self.columns.iter().any(|c| c.goal.is_some() || now - c.rested < 0.4)
    }
}

/// How a slider differs from iOS's own.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Kind {
    #[default]
    Plain,
    /// Every so many of 100.
    Steps(f32),
    /// Goes on by itself when the finger leaves.
    Jumps(f32),
    /// Built on a pan, with its slop.
    Pan,
    /// Goes only this part of the finger's way.
    Slow(f32),
    /// When the finger leaves, the page goes on, and another slider stands a little further down, at this value.
    Swaps(f32),
    /// Goes on by itself all the time.
    Plays,
    /// Doesn't listen.
    Off,
    /// The page scrolls instead.
    Slides,
}

pub struct SliderPage {
    pub kind: Kind,
    /// 0 to 100, from the left or the bottom.
    pub value: f32,
    pub upright: bool,
    /// What the app makes of it, and shows.
    pub shown: Option<fn(f32) -> String>,
    /// The lowest and highest value it ever had.
    pub reached: (f32, f32),
    pub taps: u32,
    slid: f32,
    touch: Option<(Touch, f32)>,
    /// The knob's middle goes to the very ends of the track, and it hangs over them.
    pub hangs: bool,
    /// Of the knob, and its size. iOS's own is white, 27 and round, or in apps built for iOS 26 a wide one: 38 by 24, from memory.
    pub blue: bool,
    pub wide: f32,
    pub tall: f32,
    /// Half as large again under a finger.
    pub grows: bool,
}

impl SliderPage {
    pub fn new(kind: Kind, value: f32) -> SliderPage {
        SliderPage { kind, value, upright: false, shown: None, reached: (value, value), taps: 0, slid: 0.0, touch: None, hangs: false, blue: false, wide: 28.0, tall: 28.0, grows: false }
    }

    /// Where the knob's middle goes at 0, and how long its way is.
    fn rail(&self) -> ((f32, f32), f32) {
        if self.upright { ((120.0, 640.0), 260.0) } else { ((60.0, 420.0 + self.slid), 260.0) }
    }

    pub fn knob(&self) -> (f32, f32) {
        let (a, long) = self.rail();
        let d = long * self.value / 100.0;
        if self.upright { (a.0, a.1 - d) } else { (a.0 + d, a.1) }
    }

    fn set(&mut self, v: f32) {
        let v = v.clamp(0.0, 100.0);
        self.value = if let Kind::Steps(n) = self.kind { (v / n).round() * n } else { v };
        self.reached = (self.reached.0.min(self.value), self.reached.1.max(self.value));
    }
}

impl Page for SliderPage {
    fn draw(&self, s: &mut Scene, size: (f32, f32), _: f64) {
        page(s, size, "Sound");
        for (i, t) in ["Ringer", "Alarm", "Music"].iter().enumerate() {
            s.text(24.0, 160.0 + 40.0 * i as f32 + self.slid, 17.0, INK, false, t);
        }
        let ((x, y), long) = self.rail();
        let k = self.knob();
        let over = if self.hangs { 0.0 } else { self.wide / 2.0 };
        if self.upright {
            s.fill(Rect::new(x - 2.0, y - long - 14.0, 4.0, long + 28.0), 2.0, RAIL);
            s.fill(Rect::new(x - 2.0, k.1, 4.0, y + 14.0 - k.1), 2.0, BLUE);
        } else {
            s.fill(Rect::new(x - over, y - 2.0, long + 2.0 * over, 4.0), 2.0, RAIL);
            s.fill(Rect::new(x - over, y - 2.0, k.0 - x + over, 4.0), 2.0, BLUE);
        }
        s.same.extend([s.ops.len(), s.ops.len() + 1]);
        let more = if self.grows && self.touch.is_some() { 1.5 } else { 1.0 };
        let (a, b) = (self.wide * more / 2.0, self.tall * more / 2.0);
        if !self.blue {
            s.fill(Rect::new(k.0 - a - 1.0, k.1 - b - 1.0, 2.0 * a + 2.0, 2.0 * b + 2.0), b + 1.0, Rgb(200, 200, 205));
        }
        s.fill(Rect::new(k.0 - a, k.1 - b, 2.0 * a, 2.0 * b), b, if self.blue { BLUE } else { CARD });
        if let Some(f) = self.shown {
            s.text(330.0, 330.0, 17.0, GREY, false, &f(self.value));
        }
    }

    fn down(&mut self, p: (f32, f32), now: f64) {
        let k = self.knob();
        let on = (p.0 - k.0).hypot(p.1 - k.1) < 22.0;
        if on || self.kind == Kind::Slides {
            self.touch = Some((Touch::new(p, now), self.value));
        }
    }

    fn drag(&mut self, p: (f32, f32), _: f64) {
        let Some((t, was)) = &mut self.touch else { return };
        t.last = p;
        let (d, was) = (t.way(if self.kind == Kind::Pan { SLOP } else { 0.0 }), *was);
        match self.kind {
            Kind::Off => {}
            Kind::Slides => self.slid = d.0 * 0.5,
            Kind::Slow(k) => self.set(was + if self.upright { -d.1 } else { d.0 } * k / 260.0 * 100.0),
            _ => self.set(was + if self.upright { -d.1 } else { d.0 } / 260.0 * 100.0),
        }
    }

    fn up(&mut self, _: (f32, f32), _: f64) {
        match (self.touch.take(), self.kind) {
            (Some(_), Kind::Jumps(n)) => self.set(self.value + n),
            (Some(_), Kind::Swaps(v)) => {
                self.slid = 10.0;
                self.set(v);
            }
            _ => {}
        }
    }

    fn tap(&mut self, _: Option<u32>, _: (f32, f32), _: f64) {
        self.touch = None;
        self.taps += 1;
    }

    fn advance(&mut self, _: f64) {
        if self.kind == Kind::Plays && self.touch.is_none() {
            self.set((self.value + 0.3) % 100.0);
        }
    }

    fn busy(&self, _: f64) -> bool {
        self.kind == Kind::Plays
    }
}

/// A button with a menu, over a page that has some of its words too.
pub struct Menu {
    pub entries: Vec<&'static str>,
    /// What one of them opens in its place.
    pub sub: Option<(usize, Vec<&'static str>)>,
    /// Opens by a long press only, and after so many seconds.
    pub hold: bool,
    pub late: f64,
    /// Doesn't answer to any entry.
    pub stiff: bool,
    pub chosen: Vec<String>,
    /// Taps that reached the page itself.
    pub page_taps: u32,
    open: Option<Vec<&'static str>>,
    opens: Option<f64>,
    down: Option<f64>,
}

impl Menu {
    pub fn new(entries: &[&'static str]) -> Menu {
        Menu { entries: entries.to_vec(), sub: None, hold: false, late: 0.1, stiff: false, chosen: Vec::new(), page_taps: 0, open: None, opens: None, down: None }
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }
}

impl Page for Menu {
    fn draw(&self, s: &mut Scene, size: (f32, f32), _: f64) {
        page(s, size, "Orchard");
        for (i, t) in ["Name", "Apple", "Date", "Pear", "Quince"].iter().enumerate() {
            s.text(24.0, 300.0 + 60.0 * i as f32, 17.0, INK, false, t);
        }
        let b = Rect::new(280.0, 110.0, 110.0, 40.0);
        s.fill(b, 10.0, CARD);
        s.centred(335.0, 136.0, 17.0, BLUE, false, self.chosen.last().map_or("Sort", |c| c.as_str()));
        s.hit(b, 0);
        if let Some(v) = &self.open {
            let m = Rect::new(180.0, 160.0, 220.0, 44.0 * v.len() as f32);
            s.cover(m);
            s.fill(m, 12.0, Rgb(252, 252, 252));
            for (i, t) in v.iter().enumerate() {
                s.text(200.0, 188.0 + 44.0 * i as f32, 17.0, INK, false, t);
                s.hit(Rect::new(180.0, 160.0 + 44.0 * i as f32, 220.0, 44.0), i as u32 + 1);
            }
        }
    }

    fn down(&mut self, p: (f32, f32), now: f64) {
        self.down = (self.hold && (280.0..390.0).contains(&p.0) && (110.0..150.0).contains(&p.1)).then_some(now);
    }

    fn drag(&mut self, _: (f32, f32), _: f64) {
        self.down = None;
    }

    fn up(&mut self, _: (f32, f32), _: f64) {
        self.down = None;
    }

    fn tap(&mut self, hit: Option<u32>, _: (f32, f32), now: f64) {
        self.down = None;
        match (hit, self.open.take()) {
            (Some(n), Some(v)) if n > 0 => {
                let i = n as usize - 1;
                if self.stiff {
                    self.open = Some(v);
                } else if let Some((at, sub)) = self.sub.take_if(|s| s.0 == i) {
                    self.open = Some(sub.clone());
                    self.sub = Some((at, sub)).filter(|_| false);
                } else {
                    self.chosen.push(v[i].into());
                }
            }
            (_, Some(_)) => {}
            (Some(0), None) if !self.hold => self.opens = Some(now + self.late),
            (_, None) => self.page_taps += 1,
        }
    }

    fn advance(&mut self, now: f64) {
        if self.opens.is_some_and(|t| now >= t) || self.down.is_some_and(|t| now - t > 0.5) {
            (self.opens, self.down, self.open) = (None, None, Some(self.entries.clone()));
        }
    }

    fn busy(&self, _: f64) -> bool {
        self.opens.is_some() || self.down.is_some()
    }
}

/// Rows with buttons behind them, or rows that can be moved.
pub struct Rows {
    pub rows: Vec<&'static str>,
    /// Buttons at the left and at the right.
    pub left: usize,
    pub right: usize,
    /// A long press lifts a row; it is told apart from one that opens a menu.
    pub lifts: bool,
    pub menu: bool,
    /// The app puts a moved row back.
    pub refuses: bool,
    /// What ran by a full swipe.
    pub ran: Vec<&'static str>,
    pub taps: Vec<usize>,
    open: Option<(usize, f32)>,
    touch: Option<(usize, Touch)>,
    lifted: bool,
    /// How far up or down the finger went.
    aside: f32,
    /// So far the list goes along with a finger that also goes down, and where it is.
    pub push: f32,
    off: f32,
    /// Which row the wheel pushes, how far, and when last.
    pushed: Option<(usize, f32, f64)>,
    back: Option<(f64, Vec<&'static str>)>,
    menu_open: bool,
}

const HIGH: f32 = 60.0;
const TOP: f32 = 180.0;

impl Rows {
    pub fn new(left: usize, right: usize) -> Rows {
        Rows {
            rows: vec!["Milk", "Bread", "Eggs", "Salt", "Rice", "Oats", "Beans"],
            left,
            right,
            lifts: false,
            menu: false,
            refuses: false,
            ran: Vec::new(),
            taps: Vec::new(),
            open: None,
            touch: None,
            lifted: false,
            aside: 0.0,
            pushed: None,
            push: 0.0,
            off: 0.0,
            back: None,
            menu_open: false,
        }
    }

    pub fn open(&self) -> Option<(&'static str, f32)> {
        self.open.map(|(i, x)| (self.rows[i], x))
    }

    fn row(p: (f32, f32), n: usize) -> Option<usize> {
        let i = ((p.1 - TOP) / HIGH).floor();
        (i >= 0.0 && (i as usize) < n).then_some(i as usize)
    }
}

impl Page for Rows {
    fn draw(&self, s: &mut Scene, (w, h): (f32, f32), _: f64) {
        page(s, (w, h), "Shopping");
        let names = ["Delete", "Flag", "Share", "Pin"];
        for (i, t) in self.rows.iter().enumerate() {
            let y = TOP + HIGH * i as f32 + self.off;
            let mut x = self.open.filter(|o| o.0 == i).map_or(0.0, |o| o.1);
            let mut dy = 0.0;
            if let Some((_, touch)) = self.touch.filter(|t| t.0 == i) {
                if self.lifted {
                    dy = touch.last.1 - touch.from.1;
                } else {
                    let d = touch.way(SLOP).0;
                    // a row with nothing behind it doesn't follow
                    x += if d < 0.0 && self.right == 0 || d > 0.0 && self.left == 0 { 0.0 } else { d };
                }
            }
            let n = if x < 0.0 { self.right } else { self.left };
            for (k, name) in names.iter().take(n).enumerate() {
                let bx = if x < 0.0 { w + x + 74.0 * k as f32 } else { x - 74.0 * (k + 1) as f32 };
                s.fill(Rect::new(bx, y, 74.0, HIGH - 1.0), 0.0, if k == 0 { Rgb(255, 59, 48) } else { Rgb(255, 149, 0) });
                if x.abs() > 60.0 * (k + 1) as f32 {
                    s.text(bx + 10.0, y + 36.0, 14.0, CARD, false, name);
                }
            }
            if self.lifted && dy != 0.0 || self.lifted && self.touch.is_some_and(|t| t.0 == i) {
                // its shadow
                s.fill(Rect::new(-6.0, y + dy - 10.0, w + 12.0, HIGH + 20.0), 10.0, Rgb(170, 170, 176));
            }
            s.fill(Rect::new(x, y + dy, w, HIGH - 1.0), 0.0, CARD);
            if x + 24.0 > 0.0 {
                s.text(x + 24.0, y + dy + 36.0, 17.0, INK, false, t);
            }
        }
        if self.menu_open {
            let m = Rect::new(120.0, 640.0, 260.0, 100.0);
            // what lies behind is blurred
            s.cover(Rect::new(0.0, 0.0, w, h));
            s.fill(Rect::new(0.0, 0.0, w, h), 0.0, Rgb(150, 150, 156));
            s.fill(m, 12.0, CARD);
            s.text(140.0, 670.0, 17.0, INK, false, "Weigh");
            s.text(140.0, 715.0, 17.0, INK, false, "Wash");
        }
    }

    fn down(&mut self, p: (f32, f32), now: f64) {
        self.touch = Self::row(p, self.rows.len()).map(|i| (i, Touch::new(p, now)));
        self.aside = 0.0;
    }

    fn drag(&mut self, p: (f32, f32), _: f64) {
        if let Some((_, t)) = &mut self.touch {
            t.last = p;
            self.aside = self.aside.max((p.1 - t.from.1).abs());
        }
    }

    fn up(&mut self, p: (f32, f32), now: f64) {
        let Some((i, t)) = self.touch.take() else { return };
        if std::mem::take(&mut self.lifted) {
            let to = Self::row(p, self.rows.len()).unwrap_or(i);
            let before = self.rows.clone();
            let r = self.rows.remove(i);
            self.rows.insert(to, r);
            self.back = (self.refuses && to != i).then_some((now + 0.4, before));
            return;
        }
        let x = t.way(SLOP).0;
        let n = if x < 0.0 { self.right } else { self.left };
        self.open = None;
        if self.aside >= SLOP {
            self.off += self.push;
        }
        if n == 0 && self.aside < SLOP {
            // with nothing behind it, however far the finger went sideways
            self.taps.push(i);
        }
        // a full swipe does the first thing. Measured: what counts is where the finger ends. So is how far a row has to go to stay open
        if n > 0 && (x < -40.0 && p.0 < 0.17 * 428.0 || x > 40.0 && p.0 > 0.83 * 428.0) {
            self.ran.push(self.rows[i]);
            self.rows.remove(i);
        } else if n > 0 && x.abs() > 37.0 * n as f32 {
            self.open = Some((i, 74.0 * n as f32 * x.signum()));
        }
    }

    fn tap(&mut self, _: Option<u32>, p: (f32, f32), _: f64) {
        self.touch = None;
        if self.open.take().is_none()
            && let Some(i) = Self::row(p, self.rows.len())
        {
            self.taps.push(i);
        }
    }

    /// The wheel sideways pushes the row under the pointer, and never does more.
    fn wheel(&mut self, p: (f32, f32), _: f64, right: f64, now: f64) {
        let Some(i) = Self::row(p, self.rows.len()).filter(|_| right != 0.0) else { return };
        let (j, x, _) = self.pushed.filter(|q| q.0 == i).unwrap_or((i, 0.0, now));
        self.pushed = Some((j, x - right as f32, now));
        let x = x - right as f32;
        let n = if x < 0.0 { self.right } else { self.left };
        if n > 0 && x.abs() > 37.0 * n as f32 {
            self.open = Some((i, 74.0 * n as f32 * x.signum()));
        }
    }

    fn advance(&mut self, now: f64) {
        if self.pushed.is_some_and(|q| now - q.2 > 0.4) {
            self.pushed = None;
        }
        if let Some((_, t)) = self.touch
            && (t.last.0 - t.from.0).hypot(t.last.1 - t.from.1) < SLOP
            && now - t.since > 0.5
            && !self.lifted
        {
            self.menu_open |= self.menu;
            self.lifted = self.lifts && !self.menu;
        }
        if self.back.as_ref().is_some_and(|b| now >= b.0) {
            self.rows = self.back.take().unwrap().1;
        }
    }

    fn busy(&self, _: f64) -> bool {
        self.touch.is_some() || self.back.is_some() || self.pushed.is_some()
    }
}

/// Writes down where the finger went.
#[derive(Default)]
pub struct Paper {
    pub taps: u32,
    pub strokes: Vec<Vec<(f32, f32)>>,
    /// Strokes that began within 450 ms of a tap.
    pub zooms: u32,
    tapped: f64,
}

impl Page for Paper {
    fn draw(&self, s: &mut Scene, size: (f32, f32), _: f64) {
        page(s, size, "Paper");
        s.text(24.0, 200.0, 17.0, INK, false, "Start");
        s.text(300.0, 600.0, 17.0, INK, false, "Finish");
    }

    fn down(&mut self, p: (f32, f32), now: f64) {
        self.strokes.push(vec![p]);
        self.zooms += (self.tapped > 0.0 && now - self.tapped < 0.45) as u32;
    }

    fn drag(&mut self, p: (f32, f32), _: f64) {
        if let Some(l) = self.strokes.last_mut() {
            l.push(p);
        }
    }

    fn tap(&mut self, _: Option<u32>, _: (f32, f32), now: f64) {
        self.strokes.pop();
        self.taps += 1;
        self.tapped = now;
    }
}
