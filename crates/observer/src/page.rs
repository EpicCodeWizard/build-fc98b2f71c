//! A list for tests: what a reader that errs sees of it, and a wheel that errs.

use std::collections::HashSet;

use vision::{Rect, TextLine, Word};

pub struct Rng(pub u64);

impl Rng {
    pub fn bits(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    pub fn unit(&mut self) -> f32 {
        (self.bits() >> 40) as f32 / (1u64 << 24) as f32
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.bits() >> 20) as usize % n.max(1)
    }
    pub fn chance(&mut self, p: f32) -> bool {
        self.unit() < p
    }
}

#[derive(Clone, Debug)]
pub struct Row {
    /// Grows from top to bottom. Rows that came later have none.
    pub id: i64,
    pub text: String,
    pub value: Option<String>,
    pub h: f32,
    pub heading: bool,
}

pub struct Page {
    pub w: f32,
    pub h: f32,
    pub pt: f32,
    pub top: f32,
    pub bottom: f32,
    pub rows: Vec<Row>,
    pub off: f32,
    pub slips: f32,
    pub lost: f32,
    pub scatter: f32,
    pub double: f32,
    pub dead: f32,
    pub banner: f32,
    pub alive: f32,
    pub sticky: bool,
    /// Rows that were read at least once between the bars.
    pub read: HashSet<i64>,
    /// The same on the last screen alone.
    pub seen: HashSet<i64>,
    pub verbose: bool,
    /// Screens the banner stays, and one more: 1 is over.
    shown: usize,
    rng: Rng,
    fresh: u32,
}

const WORDS: [&str; 24] = [
    "Apple", "Harbour", "Quiet", "Monday", "Lantern", "Bridge", "Copper", "Window", "Meadow", "Signal", "Orchard", "Pepper", "Winter", "Pocket", "Velvet", "Garden", "Rocket", "Marble", "Candle", "Forest", "Button", "Silver",
    "Tunnel", "Basket",
];

impl Page {
    pub fn any(r: &mut Rng) -> Page {
        let (w, h, pt) = [(750.0, 1334.0, 2.0), (1179.0, 2556.0, 3.0), (1284.0, 2778.0, 3.0)][r.below(3)];
        let big = [1.0, 1.0, 1.6][r.below(3)];
        let (even, numbered) = (r.chance(0.4), r.chance(0.4));
        let first = r.below(300);
        let rows = (0..20 + r.below(80))
            .map(|i| {
                let text = if numbered { format!("Row {}", first + i) } else { format!("{} {}", WORDS[r.below(24)], WORDS[r.below(24)]) };
                let value = match r.below(5) {
                    0 => Some("On".into()),
                    1 => Some(format!("{}", r.below(1000))),
                    _ => None,
                };
                Row { id: i as i64, text, value, h: if even { 48.0 } else { 40.0 + 50.0 * r.unit() } * pt * big, heading: false }
            })
            .collect();
        let bars = r.below(3) as f32;
        Page {
            w,
            h,
            pt,
            top: (50.0 + 45.0 * bars) * pt,
            bottom: [0.0, 49.0, 83.0][r.below(3)] * pt,
            rows,
            off: 0.0,
            slips: 0.0,
            lost: 0.0,
            scatter: 0.03,
            double: 0.0,
            dead: 0.0,
            banner: 0.0,
            alive: 0.0,
            sticky: false,
            read: HashSet::new(),
            seen: HashSet::new(),
            verbose: false,
            shown: 0,
            rng: Rng(r.bits() | 1),
            fresh: 0,
        }
    }

    pub fn size(&self) -> (f32, f32) {
        (self.w, self.h)
    }

    pub fn equal_runs(&mut self, r: &mut Rng, least: usize, most: usize) {
        for _ in 0..1 + r.below(3) {
            let (from, n) = (r.below(self.rows.len()), least + r.below(most - least + 1));
            let h = self.rows[from].h;
            for row in self.rows.iter_mut().skip(from).take(n) {
                (row.text, row.value, row.h) = ("OK".into(), None, h);
            }
        }
    }

    pub fn headings(&mut self, r: &mut Rng) {
        self.sticky = true;
        let mut i = 0;
        while i < self.rows.len() {
            self.rows[i].heading = true;
            self.rows[i].value = None;
            self.rows[i].text = format!("Section {}", char::from(b'A' + (i % 26) as u8));
            i += 3 + r.below(15);
        }
    }

    pub fn last(&self) -> f32 {
        (self.rows.iter().map(|r| r.h).sum::<f32>() - (self.h - self.top - self.bottom)).max(0.0)
    }

    pub fn more(&mut self, n: usize) {
        let from = self.rows.len() as i64;
        let late = self.rows.iter().filter(|r| r.text.starts_with("Late")).count();
        self.rows.extend((0..n).map(|i| Row { id: from + i as i64, text: format!("Late {}", late + i), value: None, h: 48.0 * self.pt, heading: false }));
    }

    /// The wheel, in pixels, and what happens to the list meanwhile.
    pub fn roll(&mut self, asked: f32) {
        let mut d = asked * (1.0 + self.scatter * (2.0 * self.rng.unit() - 1.0));
        if self.rng.chance(self.double) {
            d *= 1.8;
        }
        if self.rng.chance(self.dead) {
            d = 0.0;
        }
        self.off = (self.off + d).round().clamp(0.0, self.last());
        if self.rng.chance(self.alive) {
            let i = self.rng.below(self.rows.len());
            match self.rng.below(3) {
                0 => {
                    self.fresh += 1;
                    self.rows.insert(i, Row { id: -1 - self.fresh as i64, text: format!("New {}", WORDS[self.fresh as usize % 24]), value: None, h: 50.0 * self.pt, heading: false });
                }
                1 => self.rows[i].h += 30.0 * self.pt,
                _ => self.rows[i].h = (self.rows[i].h - 15.0 * self.pt).max(34.0 * self.pt),
            }
            self.off = self.off.min(self.last());
        }
    }

    fn slip(&mut self, s: &str) -> String {
        if !self.rng.chance(self.slips) {
            return s.into();
        }
        let mut c: Vec<char> = s.chars().collect();
        let i = self.rng.below(c.len());
        c[i] = char::from(b'a' + self.rng.below(26) as u8);
        c.into_iter().collect()
    }

    fn line(&mut self, id: i64, text: &str, x: f32, y: f32, high: f32) -> TextLine {
        let y = y + (self.rng.unit() - 0.5) * self.pt;
        let text = self.slip(text);
        let w = 9.0 * self.pt * text.chars().count() as f32;
        TextLine { bounds: Rect::new(if x < 0.0 { self.w + x - w } else { x }, y - high / 2.0, w, high), confidence: 0.8 + 0.2 * self.rng.unit(), words: vec![Word { text: id.to_string(), bounds: Rect::default() }], text }
    }

    pub fn see(&mut self) -> Vec<TextLine> {
        self.seen.clear();
        let (pt, high) = (self.pt, 17.0 * self.pt);
        let mut out = vec![self.line(-9000, "9:41", 40.0 * pt, 24.0 * pt, 12.0 * pt)];
        if self.top > 80.0 * pt {
            out.push(self.line(-9001, "My things", 0.4 * self.w, 75.0 * pt, high));
        }
        if self.top > 130.0 * pt {
            out.push(self.line(-9003, "Find in list", 50.0 * pt, 118.0 * pt, high));
        }
        if self.bottom > 0.0 {
            for (i, t) in ["Home", "Search", "Profile"].iter().enumerate() {
                out.push(self.line(-9002, t, (0.1 + 0.3 * i as f32) * self.w, self.h - self.bottom + 39.0 * pt, 10.0 * pt));
            }
        }
        // once, for a screen or two
        if self.banner > 0.0 && self.shown == 0 && self.rng.chance(self.banner) {
            self.shown = 2 + self.rng.below(2);
        }
        let banner = self.shown > 1 && self.banner > 0.0;
        if banner {
            self.shown -= 1;
        }
        let (over, mut y) = (if banner { 130.0 * pt } else { 0.0 }, self.top - self.off);
        let mut stuck: Option<(i64, String)> = None;
        let mut pushed = f32::MAX;
        let mut body = Vec::new();
        for r in self.rows.clone() {
            let (at, mid) = (y, y + r.h / 2.0);
            y += r.h;
            if r.heading && self.sticky {
                if at <= self.top {
                    stuck = Some((r.id, r.text.clone()));
                } else {
                    pushed = pushed.min(at);
                }
            }
            if mid + high / 2.0 > self.top && mid - high / 2.0 < self.h - self.bottom && !(r.heading && self.sticky && at <= self.top) {
                body.push((r, mid));
            }
        }
        let head = 36.0 * pt;
        let under = if stuck.is_some() { self.top + head.min(pushed - self.top) } else { self.top }.max(over);
        for (r, mid) in body {
            let whole = mid - high / 2.0 >= under && mid + high / 2.0 <= self.h - self.bottom;
            if mid + high / 2.0 <= under || self.rng.chance(self.lost) {
                continue;
            }
            if whole {
                // too close to a bar it can't be told from a line that is cut
                let clear = mid - high / 2.0 >= under + 12.0 * pt && mid + high / 2.0 <= self.h - self.bottom - 12.0 * pt;
                if r.id >= 0 && clear {
                    self.seen.insert(r.id);
                }
                let l = self.line(r.id, &r.text, 20.0 * pt, mid, high);
                out.push(l);
                if let Some(v) = &r.value {
                    let l = self.line(r.id, v, -20.0 * pt, mid, high);
                    out.push(l);
                }
            } else {
                // cut through: the reader makes something of it
                let half: String = r.text.chars().filter(|_| self.rng.chance(0.6)).collect();
                if half.trim().len() > 1 {
                    let l = self.line(r.id, &half, 20.0 * pt, mid.clamp(under + 4.0 * pt, self.h - self.bottom - 4.0 * pt), 8.0 * pt);
                    out.push(l);
                }
            }
        }
        if let Some((id, t)) = stuck.filter(|_| !banner) {
            let l = self.line(id, &t, 20.0 * pt, self.top + head / 2.0 + (pushed - self.top - head).min(0.0), high);
            out.push(l);
        }
        if banner {
            out.push(self.line(-9010, "Mum", 80.0 * pt, 75.0 * pt, high));
            out.push(self.line(-9010, "Where are you", 80.0 * pt, 98.0 * pt, high));
        }
        out
    }
}
