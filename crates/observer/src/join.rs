//! A long page put together from the screens it was read in. Every line has a place in the content: where it stands on
//! the screen, plus how far the page has moved. Two sightings at one place are one line, and equal rows at two places
//! are two. What can't be proven to follow on is set apart as a gap, never guessed.

use vision::{Rect, TextLine, similarity};

use crate::align::{Item, Range, Verdict, decide, digits, fits};

/// So much of the first screen counts as read before the bars are known: the rest may lie under one.
const FIRST: f32 = 0.7;
/// Bars lie in these parts of the screen.
const TOP: f32 = 0.35;
const BOTTOM: f32 = 0.65;

/// A bar reaches further than its words, in points: over a tab's label stands its icon.
const OVER: f32 = 14.0;
const UNDER: f32 = 34.0;
/// AssistiveTouch's button, a line of text and some room, in points.
const CLEAR: f32 = 84.0;
/// How far under the bar the words of a heading can stand that sticks there.
const STUCK: f32 = 32.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Joined {
    /// The page stands where it stood.
    Still,
    /// By so many pixels along the way it is read.
    Moved(f32),
    /// The same, but rows came, went or grew meanwhile.
    Changed(f32),
    /// Only rows that look alike: by how much is the wheel's word.
    Alike(f32),
    /// Nothing proves what lies between. Nothing was taken in.
    Lost,
}

#[derive(Clone, Debug)]
struct Entry {
    item: Item,
    line: TextLine,
    seen: u32,
    /// Seen at the edge only, where something may have covered it or cut it.
    edge: bool,
    doubt: bool,
    /// Another line stood here, too, and only seeing it again tells which is the page's.
    shaky: bool,
    /// Screens on which its place showed something else.
    missed: u32,
    /// The readings it was in.
    sights: Vec<u32>,
    /// The reading it came with, and where on the screen it stood.
    born: u32,
    y: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Text {
    /// A gap in the reading is a line of its own.
    pub text: String,
    pub gaps: usize,
    /// Lines whose digits read differently the second time. They end in `[?]`.
    pub doubts: usize,
    /// The page changed while it was read.
    pub changed: bool,
    /// Rows that look alike stand somewhere: their number may be off.
    pub alike: bool,
    /// Something lay over a part of the page for a moment, such as a banner. Its text is left out.
    pub covered: bool,
}

pub const GAP: &str = "[gap: rows may be missing or repeated here]";

/// The part of the screen between the bars, from two readings of a page that moved: `was` before, `now` after. For
/// a single scroll, which has no page to go by.
pub fn readable(was: &[TextLine], now: &[TextLine], size: (f32, f32), pt: f32) -> (f32, f32) {
    let mut j = Joiner::new(false, size, pt);
    let (was, now) = (j.items(was), j.items(now));
    let stood = |i: &Item| was.iter().any(|(o, _)| o.key == i.key && (o.at - i.at).abs() <= j.tol() && o.in_line(i));
    let held: Vec<Item> = now.iter().map(|(i, _)| i).filter(|i| stood(i)).cloned().collect();
    // a page that didn't move shows no bars
    if held.len() * 5 >= now.len() * 4 { (0.0, size.1) } else { j.between(held.iter()) }
}

/// The longest step, in pixels, after which a good third is still in view, and three rows of it.
pub fn stride(zone: (f32, f32), lines: &[TextLine], pt: f32) -> f32 {
    let high = zone.1 - zone.0;
    let inside: Vec<&TextLine> = lines.iter().filter(|l| l.bounds.center().1 > zone.0 && l.bounds.center().1 < zone.1).collect();
    let mut at: Vec<f32> = inside.iter().map(|l| l.bounds.center().1).collect();
    at.sort_by(f32::total_cmp);
    let mut pitch: Vec<f32> = at.windows(2).map(|w| w[1] - w[0]).filter(|d| *d > 8.0 * pt).collect();
    pitch.sort_by(f32::total_cmp);
    let pitch = pitch.get(pitch.len() * 3 / 4).copied().unwrap_or(0.0);
    let tall = inside.iter().map(|l| l.bounds.h).fold(12.0 * pt, f32::max);
    (0.6 * high).min(high - tall - 3.0 * pitch).max(0.15 * high)
}

pub struct Joiner {
    up: bool,
    size: (f32, f32),
    pt: f32,
    /// Bars left out, along the way of reading.
    zone: (f32, f32),
    /// Places that were read.
    known: (f32, f32),
    off: f32,
    map: Vec<Entry>,
    last: Vec<(Item, TextLine)>,
    fixed: Vec<Item>,
    /// Lines that stood still the last time.
    stood: Vec<Item>,
    /// Lines close to the edge, perhaps cut, and the place of each: they count when nothing better comes.
    cut: Vec<(Item, TextLine, f32)>,
    head: Vec<TextLine>,
    /// The very first screen: a title is on it, and a banner that comes later isn't.
    first: Vec<Item>,
    /// The last screens, line by line at their places.
    recent: Vec<Vec<Item>>,
    /// Where the words of a heading that sticks stand under the bar, once one was seen there.
    pin: Option<f32>,
    /// What our own pointer and AssistiveTouch's button hide, from and to, along the way and across.
    hidden: Vec<[f32; 4]>,
    done: Vec<Vec<TextLine>>,
    added: Vec<TextLine>,
    count: u32,
    /// Where the bar with the time ends.
    clock: f32,
    changed: bool,
    alike: bool,
    covered: bool,
    moved: bool,
}

fn clock(l: &TextLine, h: f32) -> bool {
    l.bounds.center().1 < 0.08 * h && l.text.contains(':') && l.text.chars().filter(char::is_ascii_digit).count() >= 3 && l.text.chars().count() <= 8
}

/// The same but for a slip of the reader.
fn like(a: &Item, b: &Item) -> bool {
    a.key == b.key || digits(&a.text) == digits(&b.text) && similarity(&a.text, &b.text) >= 0.6
}

/// Another line of the same row is in both, so only a part of the row is missing: the reader left it out, or something
/// small hides it, such as our own pointer or AssistiveTouch's button.
fn mated(place: f32, known: &[Item], now: &[(Item, TextLine)], off: f32) -> bool {
    known.iter().filter(|o| (o.at - place).abs() < 0.2 * o.size).any(|o| now.iter().any(|(i, _)| (i.at + off - o.at).abs() < 0.2 * o.size && like(i, o)))
}

/// The same for a line that is gone. Only what was on a screen with it tells: a box hides the row it lies on.
fn beside_it(e: &Entry, known: &[Entry], now: &[(Item, TextLine)], off: f32) -> bool {
    let own: Vec<Item> = known.iter().filter(|o| (o.item.at - e.item.at).abs() < 0.2 * o.item.size && o.sights.iter().any(|s| e.sights.contains(s))).map(|o| o.item.clone()).collect();
    mated(e.item.at, &own, now, off)
}

fn single(v: &[Item], i: &Item) -> bool {
    v.iter().filter(|o| o.key == i.key).count() == 1
}

impl Joiner {
    /// `size` and the lines in native pixels, `pt` pixels per point. `up`: older content is what is read next.
    pub fn new(up: bool, size: (f32, f32), pt: f32) -> Joiner {
        Joiner {
            up,
            size,
            pt,
            zone: (0.0, size.1),
            known: (0.0, 0.0),
            off: 0.0,
            map: Vec::new(),
            last: Vec::new(),
            fixed: Vec::new(),
            stood: Vec::new(),
            cut: Vec::new(),
            head: Vec::new(),
            first: Vec::new(),
            recent: Vec::new(),
            pin: None,
            hidden: Vec::new(),
            done: Vec::new(),
            added: Vec::new(),
            count: 0,
            clock: 0.0,
            changed: false,
            alike: false,
            covered: false,
            moved: false,
        }
    }

    /// Reading upwards is reading downwards on a page that stands on its head.
    fn items(&mut self, lines: &[TextLine]) -> Vec<(Item, TextLine)> {
        if let Some(c) = lines.iter().find(|l| clock(l, self.size.1)) {
            self.clock = c.bounds.bottom() + OVER * self.pt;
        }
        let mut v: Vec<(Item, TextLine)> = lines
            .iter()
            .filter(|l| !l.text.trim().is_empty() && !clock(l, self.size.1))
            .map(|l| {
                let mut i = Item::of(l, true);
                if self.up {
                    i.at = self.size.1 - i.at;
                }
                (i, l.clone())
            })
            .collect();
        v.sort_by(|a, b| a.0.at.total_cmp(&b.0.at));
        v
    }

    fn tol(&self) -> f32 {
        1.5 * self.pt
    }

    /// Room for a line that a bar cuts in half.
    fn margin(&self, v: &[(Item, TextLine)]) -> f32 {
        let tall = v.iter().filter(|(i, _)| i.at > self.zone.0 && i.at < self.zone.1).map(|(i, _)| i.size).fold(12.0 * self.pt, f32::max);
        tall.min(0.1 * self.size.1)
    }

    /// The first screen, or the first after a gap.
    pub fn start(&mut self, lines: &[TextLine]) {
        let v = self.items(lines);
        self.off = 0.0;
        self.map.clear();
        self.cut.clear();
        self.recent.clear();
        self.added.clear();
        self.count += 1;
        let end = if self.moved { self.zone.1 - self.margin(&v) - if self.up { STUCK * self.pt } else { 0.0 } } else { FIRST * self.size.1 };
        self.known = (self.zone.0, end);
        for (i, l) in &v {
            if self.is_fixed(i) || i.at < self.known.0 {
                continue;
            }
            if i.at <= end {
                self.put(i.clone(), l.clone(), false, i.at);
            } else if i.at + i.size / 2.0 <= self.zone.1 {
                self.cut.push((i.clone(), l.clone(), i.at));
            }
        }
        if !self.moved {
            self.first = v.iter().map(|(i, _)| i.clone()).collect();
        }
        self.last = v;
    }

    fn is_fixed(&self, i: &Item) -> bool {
        self.fixed.iter().any(|f| like(f, i) && (f.at - i.at).abs() <= self.tol() && f.in_line(i))
    }

    fn put(&mut self, item: Item, line: TextLine, edge: bool, y: f32) {
        self.added.push(line.clone());
        self.map.push(Entry { item, line, seen: 1, edge, doubt: false, shaky: false, missed: 0, sights: vec![self.count], born: self.count, y });
    }

    /// The next screen. `drawn`: how far the drawing moved, for pages with little text. `hint`: how far it was asked to.
    /// Both in pixels, positive along the way of reading.
    pub fn add(&mut self, lines: &[TextLine], drawn: Option<f32>, hint: f32) -> Joined {
        self.added.clear();
        let new = self.items(lines);
        let tol = self.tol();
        let stood = |i: &Item, v: &[(Item, TextLine)]| v.iter().any(|(o, _)| (o.at - i.at).abs() <= tol && o.in_line(i) && like(o, i));
        let same: Vec<bool> = new.iter().map(|(i, _)| stood(i, &self.last)).collect();
        let n = same.iter().filter(|s| **s).count();
        // what a bar holds stays too, so nearly all of it has to
        if n > 0 && n * 5 >= new.len().max(self.last.len()) * 4 || drawn == Some(0.0) && n * 2 >= new.len() {
            self.again(&new);
            self.keep(&new);
            self.last = new;
            return Joined::Still;
        }
        if new.is_empty() && self.last.is_empty() {
            return match drawn {
                Some(0.0) => Joined::Still,
                Some(d) => {
                    self.take(new, self.off + d);
                    Joined::Moved(d)
                }
                None => Joined::Lost,
            };
        }

        // lines that a bar cuts in half read as something else
        let margin = self.margin(&new);
        let zone = self.between(new.iter().zip(&same).filter(|(_, s)| **s).map(|((i, _), _)| i));
        let window = (zone.0 + margin, zone.1 - margin);
        let bar = |e: &Entry| new.iter().zip(&same).any(|((i, _), s)| *s && like(i, &e.item) && (e.item.at - self.off - i.at).abs() <= tol);
        let near = |e: &&Entry| (e.item.at - self.off).abs() < 2.0 * self.size.1 && !bar(e);
        let old: Vec<Item> = self.map.iter().filter(near).map(|e| e.item.clone()).collect();
        let movers: Vec<Item> = new.iter().zip(&same).filter(|(_, s)| !**s).map(|((i, _), _)| i.clone()).collect();
        let known = if self.moved { self.known } else { (window.0 + self.off, self.known.1.min(window.1 + self.off)) };
        let range = Range { known, window };
        let all = fits(&old, &movers, range, tol);
        let hinted = self.off + hint;
        let from = self.off;
        let joined = match decide(&all, Some(hinted), tol) {
            Verdict::At(off) if off + window.0 > known.1 - margin => Joined::Lost,
            Verdict::At(off) => match self.edge_holds(&old, &movers, off, window) {
                true if self.strays(&old, &movers, off, window) => Joined::Changed(off - from),
                true => Joined::Moved(off - from),
                false => self.split(&old, &movers, range).map_or(Joined::Lost, |o| Joined::Changed(o - from)),
            },
            Verdict::Alike(v) => {
                let best = v.iter().filter_map(|o| all.iter().find(|f| f.off == *o)).map(|f| f.quality()).fold(0.0, f32::max);
                let v = v.into_iter().filter(|o| all.iter().any(|f| f.off == *o && f.quality() >= best - 0.08));
                let off = v.min_by(|a, b| (a - hinted).abs().total_cmp(&(b - hinted).abs())).unwrap_or(hinted);
                // the wheel may be off by a third, but not by a row
                if (off - hinted).abs() <= hint.abs().max(20.0 * tol) * 0.5 { Joined::Alike(off - from) } else { Joined::Lost }
            }
            Verdict::None => match drawn {
                Some(d) if !all.iter().any(|f| f.good >= 2 && (f.off - from - d).abs() > 3.0 * tol) && self.agrees(&old, &movers, from + d) => Joined::Moved(d),
                _ => self.split(&old, &movers, range).map_or(Joined::Lost, |o| Joined::Changed(o - from)),
            },
        };
        match joined {
            // no more than the page trembling
            Joined::Moved(d) if d.abs() <= 2.0 * tol => {
                self.again(&new);
                self.last = new;
                return Joined::Still;
            }
            Joined::Moved(d) => self.take(new, from + d),
            Joined::Changed(d) => {
                self.changed = true;
                self.take(new, from + d);
            }
            Joined::Alike(d) => {
                self.alike = true;
                self.take(new, from + d);
            }
            Joined::Still | Joined::Lost => {}
        }
        joined
    }

    fn keep(&mut self, new: &[(Item, TextLine)]) {
        if self.recent.len() == 5 {
            self.recent.remove(0);
        }
        self.recent.push(new.iter().map(|(i, _)| Item { at: i.at + self.off, ..i.clone() }).collect());
    }

    /// The same screen once more: what was at its edge and is gone may have been a box over it.
    fn again(&mut self, new: &[(Item, TextLine)]) {
        // near the bar behind, lines are cut and hidden all the time
        let from = self.zone.0 + 0.2 * (self.zone.1 - self.zone.0);
        let rest = self.map.clone();
        for e in self.map.iter_mut().filter(|e| e.edge) {
            let y = e.item.at - self.off;
            if y > from && y < self.zone.1 {
                let there = new.iter().any(|(i, _)| (i.at - y).abs() < 0.6 * i.size && like(i, &e.item));
                e.seen += there as u32;
                e.missed += (!there && !beside_it(e, &rest, new, self.off)) as u32;
            }
        }
    }

    /// The screen looks as it did at `off`, line by line: so it stands there again, whatever else would explain it.
    pub fn stands_at(&mut self, lines: &[TextLine], then: &[TextLine], off: f32) -> bool {
        let (new, then) = (self.items(lines), self.items(then));
        let tol = self.tol();
        let same = new.iter().filter(|(i, _)| then.iter().any(|(o, _)| (o.at - i.at).abs() <= tol && o.in_line(i) && like(o, i))).count();
        let yes = same >= 3 && same * 10 >= new.len().max(then.len()) * 9;
        if yes {
            self.added.clear();
            self.take(new, off);
        }
        yes
    }

    /// No line that is in both contradicts the drawing.
    fn agrees(&self, old: &[Item], new: &[Item], off: f32) -> bool {
        !new.iter().any(|n| {
            let place = n.at + off;
            old.iter().any(|o| (o.at - place).abs() < 0.5 * o.size && o.in_line(n) && similarity(&o.text, &n.text) < 0.5)
        })
    }

    /// A row that is there once stood somewhere else before: the rest of the page moved another way than its end.
    fn strays(&self, old: &[Item], new: &[Item], off: f32, window: (f32, f32)) -> bool {
        let from = window.0 + (STUCK + OVER) * self.pt;
        new.iter().any(|n| {
            let place = n.at + off;
            n.at > from && n.at < window.1 && n.key.len() > 3 && place <= self.known.1 - self.tol() && single(new, n)
                && old.iter().any(|o| o.key == n.key && single(old, o) && o.in_line(n) && o.at >= self.known.0 && (o.at - place).abs() > 3.0 * self.tol() && o.at - off > from && o.at - off < window.1)
        })
    }

    /// The last rows known are where the next ones go on: if one of them is somewhere else now, rows came or went.
    fn edge_holds(&self, old: &[Item], new: &[Item], off: f32, window: (f32, f32)) -> bool {
        let tol = self.tol();
        let mut last: Vec<&Item> = old.iter().filter(|o| o.at <= self.known.1 && o.at - off >= window.0 && o.at - off <= window.1).collect();
        last.sort_by(|a, b| b.at.total_cmp(&a.at));
        // read a little differently it may still be the same row, further on
        let elsewhere = |n: &Item, o: &Item| {
            let place = n.at + off;
            let known = old.iter().any(|x| (x.at - place).abs() < 0.6 * x.size.min(n.size) && x.in_line(n));
            n.at > window.0 + 0.2 * (window.1 - window.0) && n.in_line(o) && !known && (n.key == o.key && single(old, o) || (place - o.at).abs() < 12.0 * o.size && similarity(&n.text, &o.text) >= 0.7)
        };
        let (mut held, mut wrong, mut rows) = (0, 0, Vec::<(f32, bool, bool)>::new());
        for o in last {
            let here = new.iter().find(|n| (n.at + off - o.at).abs() <= 1.5 * tol && n.in_line(o));
            let (good, bad) = match here {
                Some(n) => (n.key == o.key || similarity(&n.text, &o.text) >= 0.6, n.key != o.key && similarity(&n.text, &o.text) < 0.6),
                // unread this time, unless it stands elsewhere
                None => (false, new.iter().any(|n| elsewhere(n, o))),
            };
            let n = rows.len();
            match rows.last_mut().filter(|r| (r.0 - o.at).abs() < 0.6 * o.size) {
                Some(r) => (r.1, r.2) = (r.1 | good, r.2 | bad),
                None if n == 4 => break,
                None => rows.push((o.at, good, bad)),
            }
        }
        for (_, good, bad) in rows {
            held += good as u32;
            // a short value is easily misread, but not a whole row
            wrong += (bad && !good) as u32;
        }
        // beside the known ones no new one may stand, nor one that is known from another place
        let strangers = new.iter().any(|n| {
            let place = n.at + off;
            place > self.known.1 - 4.0 * n.size && place <= self.known.1 - tol && n.at > window.0 + 0.2 * (window.1 - window.0) && !old.iter().any(|o| (o.at - place).abs() < 0.6 * o.size.min(n.size))
                && old.iter().any(|o| o.key == n.key && single(old, o))
        });
        held > 0 && wrong == 0 && !strangers
    }

    /// Two parts moved by different distances: rows came, went or grew between them. The part next to what comes counts.
    fn split(&self, old: &[Item], new: &[Item], range: Range) -> Option<f32> {
        let tol = self.tol();
        let mut last: Vec<&Item> = old.iter().filter(|o| o.at <= self.known.1).collect();
        last.sort_by(|a, b| b.at.total_cmp(&a.at));
        // the last rows known, all of them, in one piece
        let tail: Vec<Item> = last.into_iter().take(8).cloned().collect();
        let mut found: Vec<f32> = Vec::new();
        for f in fits(&tail, new, Range { known: (f32::MAX, f32::MAX), window: range.window }, tol) {
            let run = tail
                .iter()
                .take_while(|o| new.iter().any(|n| (n.at + f.off - o.at).abs() <= 1.5 * tol && n.in_line(o) && (n.key == o.key || similarity(&n.text, &o.text) >= 0.6)))
                .collect::<Vec<_>>();
            let one = |k: &str| tail.iter().filter(|o| o.key == k).count() == 1 && new.iter().filter(|n| n.key == k).count() == 1;
            if run.len() >= 3 && run.iter().filter(|o| one(&o.key)).count() >= 3 {
                found.push(f.off);
            }
        }
        match found[..] {
            [off] => Some(off),
            _ => None,
        }
    }

    /// Takes a screen in whose distance is known.
    fn take(&mut self, new: Vec<(Item, TextLine)>, off: f32) {
        let tol = self.tol();
        self.count += 1;
        if (off - self.off).abs() > 2.0 * tol {
            self.bars(&new, off);
        }
        let first = !self.moved;
        self.moved = true;
        let margin = self.margin(&new);
        // read upwards, a heading that sticks lies where the next rows come in
        let window = (self.zone.0, self.zone.1 - margin - if self.up { STUCK * self.pt } else { 0.0 });
        if first {
            // the bars were not known when the first screen was read
            let (lo, hi) = (window.0 + self.off, window.1 + self.off);
            self.map.retain(|e| e.item.at >= lo && e.item.at <= hi);
            self.known = (lo, self.known.1.min(hi));
        }
        let height = window.1 - window.0;
        // places where something else stood the last time
        let mut over: Vec<f32> = Vec::new();
        let mut cut = Vec::new();
        for (i, l) in &new {
            if self.is_fixed(i) {
                continue;
            }
            let place = i.at + off;
            if i.at < window.0 || i.at > window.1 {
                if i.at > window.1 && i.at + i.size / 2.0 <= self.zone.1 {
                    cut.push((Item { at: place, ..i.clone() }, l.clone(), i.at));
                }
                continue;
            }
            let inner = i.at > window.0 + 0.15 * height && i.at < window.1 - 0.15 * height;
            let mine = Item { at: place, ..i.clone() };
            let meets = |e: &Entry| (e.item.at - place).abs() < 0.6 * e.item.size.min(i.size) && e.item.across.0 < i.across.1 && i.across.0 < e.item.across.1;
            if let Some(e) = self.map.iter_mut().find(|e| meets(e)) {
                if e.item.key == i.key || similarity(&e.line.text, &l.text) >= 0.6 {
                    e.seen += 1;
                    e.sights.push(self.count);
                    if e.line.text != l.text {
                        e.doubt |= digits(&e.line.text) != digits(&l.text);
                        if inner && (e.edge || l.confidence > e.line.confidence) {
                            (e.item.key, e.item.text, e.line) = (i.key.clone(), i.text.clone(), l.clone());
                        }
                    }
                    e.edge &= !inner;
                } else if e.edge && e.seen <= e.missed + 1 {
                    // something lay over it at the edge, or the row is another one now
                    self.covered |= e.item.key.len() > 3 && i.key.len() > 3 && similarity(&e.item.text, &i.text) < 0.4;
                    (e.item, e.line, e.edge, e.shaky) = (mine, l.clone(), !inner, !inner);
                    self.added.push(l.clone());
                    over.push(place);
                }
                continue;
            }
            if place > self.known.1 - tol {
                let edge = i.at > window.1 - 0.25 * height;
                self.put(mine, l.clone(), edge, i.at);
            } else if place >= self.known.0 + margin && !self.changed && (i.at > window.0 + margin || !self.map.iter().any(|e| (e.item.at - place).abs() < 1.2 * e.item.size)) {
                // read now and not before. Under the bar it may be a heading that sticks, or a banner, which hides
                // what is known to stand there
                let hides = self.map.iter().any(|e| (e.item.at - place).abs() < 40.0 * self.pt && e.item.at - off > window.0 && !new.iter().any(|(n, _)| (n.at + off - e.item.at).abs() < 0.6 * n.size));
                let pinned = i.at < window.0 + 0.2 * height && hides || self.pin.is_some_and(|y| i.at <= y + tol) && self.map.iter().filter(|e| e.item.key == i.key).count() == 1;
                // rows that are known are hidden there
                self.covered |= pinned && hides;
                if !pinned {
                    let known: Vec<Item> = self.map.iter().map(|e| e.item.clone()).collect();
                    let sure = mated(place, &known, &new, off);
                    self.put(mine, l.clone(), !inner, i.at);
                    if let Some(e) = self.map.last_mut() {
                        // the place was seen empty: a box that comes and goes, or a row the reader left out then
                        e.doubt = !sure;
                    }
                }
            }
        }
        for (i, l, from) in std::mem::take(&mut self.cut) {
            let y = i.at - off;
            if y >= window.1 {
                cut.push((i, l, from));
                continue;
            }
            let near = |o: &Item, at: f32| (at - i.at).abs() < 1.2 * o.size.max(i.size);
            // a bar's own words stay where they are
            let bar = new.iter().any(|(n, _)| (n.at - from).abs() <= tol && like(n, &i));
            if !self.changed && !bar && y > window.0 && y < window.1 && !self.map.iter().any(|e| near(&e.item, e.item.at)) && !new.iter().any(|(n, _)| near(n, n.at + off)) {
                self.put(i, l, false, y);
                if let Some(e) = self.map.last_mut() {
                    e.doubt = true;
                }
            }
        }
        self.cut = cut;
        // what was only seen at the edge and isn't there now was a box over the page
        let (now, count) = (&new, self.count);
        let rest = self.map.clone();
        for e in self.map.iter_mut().filter(|e| e.edge && e.seen > 1) {
            let y = e.item.at - off;
            let there = now.iter().any(|(i, _)| (i.at - y).abs() < 0.6 * i.size && like(i, &e.item));
            e.missed += (y > window.0 + 0.2 * height && y < window.1 && !there && !beside_it(e, &rest, now, off)) as u32;
        }
        let lone = |e: &Entry| {
            let y = e.item.at - off;
            // hidden, not gone
            let behind = self.hidden.iter().any(|b| y > b[0] - e.item.size && y < b[1] + e.item.size && e.item.across.0 < b[3] && b[2] < e.item.across.1);
            !behind && e.edge && e.seen == 1 && e.born < count && y > window.0 + 0.15 * height && y < window.1 && !now.iter().any(|(i, _)| (i.at - y).abs() < 0.6 * i.size && (like(i, &e.item) || e.shaky))
        };
        // with the rest of its row in place it was no box
        let part = |e: &Entry| beside_it(e, &rest, now, off);
        over.extend(self.map.iter().filter(|e| lone(e) && !part(e)).map(|e| e.item.at));
        over.sort_by(f32::total_cmp);
        over.dedup_by(|a, b| (*a - *b).abs() < 8.0 * self.pt);
        // one line can be the reader's slip, two are a box
        let several = over.len() >= 2;
        self.covered |= several;
        let mut map = std::mem::take(&mut self.map);
        map.retain_mut(|e| {
            let alone = lone(e) && !part(e);
            e.doubt |= alone;
            // cut in half, a line stands a little off its place
            let half = alone && now.iter().any(|(i, _)| (i.at + off - e.item.at).abs() < 1.2 * i.size && i.across.0 < e.item.across.1 && e.item.across.0 < i.across.1);
            !alone || !half && !several
        });
        self.map = map;
        self.known.1 = self.known.1.max(window.1 + off);
        self.off = off;
        self.keep(&new);
        self.last = new;
    }

    /// An index of letters at the side is no bar.
    fn thin(&self, i: &Item) -> bool {
        i.across.0 > 0.92 * self.size.0 && i.across.1 - i.across.0 < 0.06 * self.size.0
    }

    /// The page without the bars that hold these lines. A bar that was misread once is still there.
    fn between<'a>(&self, held: impl Iterator<Item = &'a Item>) -> (f32, f32) {
        let h = self.size.1;
        let (over, under) = (OVER * self.pt, UNDER * self.pt);
        let (over, under) = if self.up { (under, over) } else { (over, under) };
        let clock = if self.up { (0.0, h - self.clock) } else { (self.clock, h) };
        let all = (self.zone.0.max(clock.0), self.zone.1.min(clock.1));
        held.filter(|i| !self.thin(i)).fold(all, |(top, bottom), i| {
            if i.at < TOP * h {
                (top.max(i.at + i.size / 2.0 + over), bottom)
            } else if i.at > BOTTOM * h {
                (top, bottom.min(i.at - i.size / 2.0 - under))
            } else {
                (top, bottom)
            }
        })
    }

    /// Lines that stood still while the page moved are bars, and the page is read between them.
    fn bars(&mut self, new: &[(Item, TextLine)], off: f32) {
        let tol = self.tol();
        let mut stayed: Vec<(Item, TextLine)> = Vec::new();
        let mut stood = Vec::new();
        for (i, l) in new {
            // an equal row can come to stand where the last one stood, but then that one is further on
            let went = |o: &Item| new.iter().any(|(n, _)| (n.at - (o.at - off + self.off)).abs() <= 1.5 * tol && n.in_line(o) && like(n, o));
            let before = self.last.iter().any(|(o, _)| (o.at - i.at).abs() <= tol && o.in_line(i) && like(o, i) && !went(o));
            let content = self.map.iter().any(|e| like(&e.item, i) && (e.item.at - i.at - off).abs() <= 1.5 * tol && e.item.in_line(i));
            // a heading's text can come to stand anywhere once; what floats over the page stands there again and again
            let middle = i.at >= TOP * self.size.1 && i.at <= BOTTOM * self.size.1;
            if before {
                stood.push(i.clone());
            }
            let there = |v: &[Item]| v.iter().any(|o| like(o, i) && (o.at - i.at).abs() <= tol && o.in_line(i));
            // rows of which there are many can do so, too
            let common = self.map.iter().filter(|e| e.item.key == i.key).count() > 1;
            // a bar is there from the start, or stands there again and again
            if before && !content && !common && (there(&self.stood) || !middle && there(&self.first)) {
                stayed.push((i.clone(), l.clone()));
            }
        }
        // rows of the page that stand still while others move: something came or went between them
        let known = |i: &Item| self.map.iter().any(|e| like(&e.item, i) && (e.item.at - i.at - self.off).abs() <= tol);
        let mut fresh: Vec<f32> = stayed.iter().map(|(i, _)| i).filter(|i| !self.is_fixed(i) && known(i)).map(|i| i.at).collect();
        fresh.dedup_by(|a, b| (*a - *b).abs() < 8.0 * self.pt);
        self.changed |= self.moved && self.count > 2 && fresh.len() >= 2;
        for (i, l) in &stayed {
            let place = i.at + self.off;
            self.map.retain(|e| !((e.y - i.at).abs() <= tol && like(&e.item, i) && (e.item.at - place).abs() <= tol));
            let first = self.first.iter().any(|o| (o.at - i.at).abs() <= tol && o.in_line(i) && like(o, i));
            let top = l.bounds.center().1 < TOP * self.size.1 && !self.thin(i);
            self.covered |= top && !first && i.key.len() > 3 && !self.is_fixed(i) && !self.map.iter().any(|e| like(&e.item, i));
            let heading = top && first;
            if heading && !self.map.iter().any(|e| e.item.key == i.key) && !self.head.iter().any(|o| crate::align::key(&o.text) == i.key) {
                self.head.push(l.clone());
            }
        }
        // it stands here and has its place elsewhere
        let pin = stayed.iter().map(|(i, _)| i).find(|i| i.at < TOP * self.size.1 && self.map.iter().any(|e| e.item.key == i.key && (e.item.at - i.at - off).abs() > 2.0 * tol));
        self.pin = pin.map(|i| i.at).or(self.pin);
        self.stood = stood;
        self.zone = self.between(stayed.iter().map(|(i, _)| i));
        self.fixed = stayed.into_iter().map(|(i, _)| i).collect();
    }

    /// The next screen doesn't follow on: it begins a part of its own.
    pub fn gap(&mut self, lines: &[TextLine]) {
        self.close();
        self.moved = true;
        let tol = self.tol();
        let new = self.items(lines);
        let held: Vec<Item> = new.iter().map(|(i, _)| i).filter(|i| self.last.iter().any(|(o, _)| (o.at - i.at).abs() <= tol && o.in_line(i) && like(o, i))).cloned().collect();
        self.zone = self.between(held.iter().filter(|i| i.at < TOP * self.size.1 || i.at > BOTTOM * self.size.1));
        self.start(lines);
    }

    fn close(&mut self) {
        for (i, l, y) in std::mem::take(&mut self.cut) {
            // whole, as far as can be told, and nothing better came
            let near = self.map.iter().any(|e| (e.item.at - i.at).abs() < 1.2 * e.item.size.max(i.size));
            if self.moved && !near && i.at <= self.known.1 + 2.0 * i.size + STUCK * self.pt {
                self.put(i, l, false, y);
                if let Some(e) = self.map.last_mut() {
                    e.doubt = true;
                }
            }
        }
        let (up, h) = (self.up, self.size.1);
        let mut map = std::mem::take(&mut self.map);
        // a box that was there at more than one look
        let boxed = |e: &Entry| e.edge && e.missed > 0 && e.missed >= e.seen;
        self.covered |= map.iter().any(boxed);
        map.retain(|e| !boxed(e));
        map.sort_by(|a, b| (b.seen, !b.edge).cmp(&(a.seen, !a.edge)).then(b.item.size.total_cmp(&a.item.size)));
        // two lines never lie over each other: the one seen worse was cut. Cut lines also stand a little off, with a part of
        // the same letters
        let beside = |a: &Entry, b: &Entry| a.item.across.0 < b.item.across.1 && b.item.across.0 < a.item.across.1;
        let apart = |a: &Entry, b: &Entry| (a.item.at - b.item.at).abs();
        let mut kept: Vec<Entry> = Vec::new();
        // two equal rows this close were on one screen together, or it is one row that moved
        let reach = 0.35 * (self.zone.1 - self.zone.0);
        // but for a letter
        let twin = |a: &Item, b: &Item| a.key == b.key || digits(&a.text) == digits(&b.text) && similarity(&a.text, &b.text) >= 0.85;
        self.changed |= map.iter().enumerate().any(|(n, a)| {
            map[..n].iter().any(|b| twin(&a.item, &b.item) && a.item.key.len() > 3 && beside(a, b) && apart(a, b) < reach && !a.sights.iter().any(|s| b.sights.contains(s)))
        });
        for e in map {
            if kept.iter().any(|o| beside(o, &e) && apart(o, &e) < 0.42 * (o.item.size + e.item.size)) {
                // seen more than once, it was no cut line but a box over the row, or the row over the box
                self.covered |= e.seen > 1;
                continue;
            }
            // but two dates in one row are two lines
            let part = |o: &Entry| o.item.key == e.item.key || o.item.key.len().abs_diff(e.item.key.len()) > 1;
            let twin = kept.iter().position(|o| beside(o, &e) && part(o) && apart(o, &e) < 1.3 * o.item.size.max(e.item.size) && similarity(&o.item.text, &e.item.text) >= 0.5);
            match twin {
                Some(i) if e.item.key.len() > kept[i].item.key.len() => kept[i] = e,
                Some(_) => {}
                None => kept.push(e),
            }
        }
        let mut part: Vec<TextLine> = kept
            .into_iter()
            .map(|e| {
                let at = if up { h - e.item.at } else { e.item.at };
                let mut l = e.line;
                l.bounds = Rect::new(l.bounds.x, at - l.bounds.h / 2.0, l.bounds.w, l.bounds.h);
                if e.doubt || e.shaky && e.seen == 1 {
                    l.text.push_str(" [?]");
                }
                l
            })
            .collect();
        part.sort_by(|a, b| a.bounds.center().1.total_cmp(&b.bounds.center().1));
        self.done.push(part);
    }

    /// Boxes on the screen that hide what is under them. Every row is then seen once more beside them.
    pub fn hide(&mut self, boxes: &[Rect]) {
        let h = self.size.1;
        self.hidden = boxes.iter().map(|r| if self.up { [h - r.bottom(), h - r.y, r.x, r.right()] } else { [r.y, r.bottom(), r.x, r.right()] }).collect();
    }

    /// How far to go next, in pixels: a good third stays in view, and at least three rows.
    pub fn step(&self) -> f32 {
        if !self.moved {
            // nothing was seen before this screen, so what a box hides on it, known or not, has to come out beside it. This is
            // more than AssistiveTouch's button and a line of text are high
            return (0.1 * self.size.1).max(CLEAR * self.pt);
        }
        let (h, up) = (self.size.1, self.up);
        // back to the way it stands on the screen
        let zone = if up { (h - self.zone.1, h - self.zone.0) } else { self.zone };
        let lines: Vec<TextLine> = self.last.iter().map(|(_, l)| l.clone()).collect();
        // what a box hides now, the last screen or the next one shows beside it
        let margin = self.margin(&self.last);
        let beside = self.hidden.iter().map(|[from, to, ..]| (from - self.zone.0).max(self.zone.1 - to) - 2.0 * margin).fold(f32::MAX, f32::min);
        stride(zone, &lines, self.pt).min(beside).max(0.1 * h)
    }

    /// The page's height between the bars.
    pub fn height(&self) -> f32 {
        self.zone.1 - self.zone.0
    }

    pub fn zone(&self) -> (f32, f32) {
        self.zone
    }

    /// The page moved in a way that no turn of the wheel explains.
    pub fn unsteady(&mut self) {
        self.changed = true;
    }

    /// How far the page is read, in pixels from where this part began.
    pub fn read(&self) -> f32 {
        self.known.1
    }

    /// Where the page stands, in pixels from where the last part began.
    pub fn off(&self) -> f32 {
        self.off
    }

    /// Lines that came with the last screen.
    pub fn added(&self) -> &[TextLine] {
        &self.added
    }

    pub fn letters(&self) -> usize {
        self.done.iter().flatten().map(|l| l.text.len()).sum::<usize>() + self.map.iter().map(|e| e.item.text.len()).sum::<usize>()
    }

    /// From top to bottom.
    fn parts(&mut self, end: bool) -> Vec<Vec<TextLine>> {
        if end || !self.moved {
            for (i, l) in std::mem::take(&mut self.last) {
                let place = i.at + self.off;
                let met = self.map.iter().any(|e| (e.item.at - place).abs() < 0.6 * e.item.size.min(i.size) && e.item.across.0 < i.across.1 && i.across.0 < e.item.across.1);
                if place > self.known.1 && i.at <= self.zone.1 && !met && !self.is_fixed(&i) {
                    // a box that came up at last would be on one screen only
                    let sure = self.recent.len() < 2 || self.recent.iter().filter(|v| v.iter().any(|o| (o.at - place).abs() < 0.6 * i.size && like(o, &i))).count() >= 2;
                    self.put(Item { at: place, ..i.clone() }, l, false, i.at);
                    if let Some(e) = self.map.last_mut().filter(|_| !sure) {
                        e.doubt = true;
                    }
                }
            }
        }
        self.close();
        let mut parts = std::mem::take(&mut self.done);
        if self.up {
            parts.reverse();
        }
        parts
    }

    /// `end`: nothing comes after the last screen, so what lies at its edge belongs to it.
    pub fn finish(mut self, end: bool) -> Text {
        let parts = self.parts(end);
        let body = parts.iter().map(|p| vision::plain_text(p)).collect::<Vec<_>>().join(&format!("\n{GAP}\n"));
        let head = vision::plain_text(&self.head);
        Text {
            text: if head.is_empty() { body } else { format!("{head}\n{body}") },
            gaps: parts.len() - 1,
            doubts: parts.iter().flatten().filter(|l| l.text.ends_with(" [?]")).count(),
            changed: self.changed,
            alike: self.alike,
            covered: self.covered,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page::{Page, Rng};
    use crate::reading::{Act, Limits, Read, View};

    struct Run {
        parts: Vec<Vec<TextLine>>,
        text: Text,
    }

    fn read(p: &mut Page, up: bool) -> Run {
        let mut plan = Read::new(up, p.size(), p.pt, Limits { screens: 10_000, letters: usize::MAX, until: None });
        // a banner over the very first screen can't be told from the page
        let banner = std::mem::take(&mut p.banner);
        for turn in 0.. {
            assert!(turn < 2000, "no end");
            let had = plan.join.count;
            let act = plan.next(View { lines: &p.see(), same: false, drawn: None, busy: false, hidden: &[] });
            if plan.join.count > had {
                let seen = std::mem::take(&mut p.seen);
                p.read.extend(seen);
            }
            p.banner = banner;
            if p.verbose {
                let j = &plan.join;
                println!("off {} of {} -> {act:?} zone {:?} known {:?} at {}", p.off, p.last(), j.zone, j.known, j.off);
            }
            match act {
                Act::Roll(d) => p.roll(d * p.pt),
                Act::Done(_) => break,
                Act::Rest(_) | Act::CheckWheel => {}
            }
        }
        let mut j = plan.join;
        let parts = j.parts(true);
        Run { text: Text { text: String::new(), gaps: parts.len() - 1, doubts: 0, changed: j.changed, alike: j.alike, covered: j.covered }, parts }
    }

    fn id(l: &TextLine) -> i64 {
        l.words[0].text.parse().unwrap()
    }

    /// What is wrong and was not reported.
    fn silent(p: &Page, r: &Run) -> Option<String> {
        if r.text.changed || r.text.alike {
            return None;
        }
        // read on both sides of a gap, a row can be missing on one of them, where the reader left it out
        let given: Vec<i64> = r.parts.iter().flatten().map(id).collect();
        for part in &r.parts {
            let ids: Vec<i64> = part.iter().filter(|l| l.bounds.x < 100.0 * p.pt && !l.text.ends_with("[?]")).map(id).filter(|i| *i >= 0).collect();
            for w in ids.windows(2) {
                if w[1] <= w[0] {
                    return Some(format!("{} comes after {}", w[1], w[0]));
                }
                if let Some(m) = (w[0] + 1..w[1]).filter(|_| !r.text.covered).find(|i| p.read.contains(i) && !given.contains(i)) {
                    return Some(format!("{m} is missing"));
                }
            }
        }
        // a box over the page, or a bar, is no part of it
        r.parts.iter().flatten().find(|l| id(l) <= -9000 && r.text.gaps == 0 && !r.text.covered && !l.text.ends_with("[?]")).map(|l| format!("'{}' is not in the page", l.text))
    }

    /// `RUNS` makes it more lists, `SEED` prints a single one.
    fn many(name: &str, runs: u64, most_flagged: f32, set: impl Fn(&mut Rng, &mut Page)) {
        let runs = std::env::var("RUNS").ok().and_then(|n| n.parse().ok()).unwrap_or(runs);
        let (mut bad, mut flagged) = (Vec::new(), 0);
        for seed in 1..=runs {
            let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let mut p = Page::any(&mut rng);
            p.verbose = std::env::var("SEED").is_ok_and(|s| s == seed.to_string());
            if !p.verbose && std::env::var("SEED").is_ok() {
                continue;
            }
            set(&mut rng, &mut p);
            let up = rng.chance(0.3);
            if up {
                p.off = p.last();
            }
            let r = read(&mut p, up);
            flagged += (r.text.gaps > 0 || r.text.changed || r.text.alike || r.text.covered) as u32;
            if std::env::var("SEED").is_ok_and(|s| s == seed.to_string()) {
                println!("{seed}: {:?}", r.text);
                for l in r.parts.iter().flatten() {
                    println!("{:>6} {:>8.0} {}", id(l), l.bounds.y, l.text);
                }
            }
            if let Some(e) = silent(&p, &r) {
                bad.push(format!("{seed} up={up}: {e}"));
            }
        }
        println!("{name}: {} silent, {flagged} reported, of {runs}", bad.len());
        assert!(bad.is_empty(), "{name}: {} of {runs}: {:?}", bad.len(), &bad[..bad.len().min(8)]);
        assert!(flagged as f32 <= most_flagged * runs as f32, "{name}: {flagged} of {runs} reported");
    }

    #[test]
    fn a_plain_list_has_every_row_once() {
        many("plain", 150, 0.03, |_, p| p.slips = 0.0);
    }

    #[test]
    fn a_reader_that_errs_loses_no_row() {
        many("slips", 150, 0.15, |r, p| {
            p.slips = [0.01, 0.03, 0.1][r.below(3)];
            p.lost = 0.01;
        });
    }

    #[test]
    fn a_wheel_that_errs_loses_no_row() {
        many("wheel", 150, 0.2, |r, p| {
            p.slips = 0.02;
            p.scatter = 0.1 + 0.3 * r.unit();
            p.double = 0.05;
            p.dead = 0.05;
        });
    }

    #[test]
    fn equal_rows_are_counted_or_reported() {
        many("equal", 150, 1.0, |r, p| {
            p.slips = 0.02;
            p.equal_runs(r, 2, 20);
        });
    }

    #[test]
    fn headings_that_stick_come_once() {
        many("headings", 150, 0.15, |r, p| {
            p.slips = 0.02;
            p.headings(r);
        });
    }

    #[test]
    fn a_banner_is_no_row() {
        many("banner", 150, 1.0, |_, p| {
            p.slips = 0.02;
            p.banner = 0.3;
        });
    }

    #[test]
    fn rows_that_come_go_or_grow_are_reported() {
        many("alive", 150, 1.0, |r, p| {
            p.slips = 0.02;
            p.alive = 0.1 + 0.3 * r.unit();
        });
    }

    #[test]
    fn everything_at_once() {
        many("all", 150, 1.0, |r, p| {
            (p.slips, p.lost, p.scatter, p.double, p.dead) = (0.05, 0.01, 0.2, 0.02, 0.02);
            p.equal_runs(r, 2, 8);
            p.headings(r);
            (p.alive, p.banner) = (0.05, 0.1);
        });
    }

    fn line(t: &str, x: f32, y: f32) -> TextLine {
        TextLine { text: t.into(), bounds: Rect::new(x, y, 12.0 * t.chars().count() as f32, 30.0), confidence: 1.0, words: Vec::new() }
    }

    #[test]
    fn a_page_that_fits_the_screen_is_given_as_it_is() {
        let mut j = Joiner::new(false, (600.0, 1000.0), 2.0);
        let v = [line("9:41", 40.0, 10.0), line("About", 250.0, 60.0), line("Name", 20.0, 200.0), line("Test", 480.0, 200.0), line("End", 20.0, 900.0)];
        j.start(&v);
        assert_eq!(j.add(&v, None, 300.0), Joined::Still);
        assert_eq!(j.finish(true).text, "About\nName  Test\nEnd");
    }

    #[test]
    fn a_step_leaves_rows_of_the_readable_part_in_view() {
        // an SE with a title, a search row and tabs: half the screen would leave two rows
        let page = |off: f32| {
            let mut v = vec![line("9:41", 330.0, 10.0), line("Title", 320.0, 70.0), line("Search", 60.0, 190.0), line("Home", 60.0, 1300.0), line("Profile", 500.0, 1300.0)];
            v.extend((0..60).map(|i| line(&format!("Name {}{}", char::from(b'A' + i / 26), char::from(b'A' + i % 26)), 40.0, 250.0 + 88.0 * i as f32 - off)).filter(|l| l.bounds.y > 235.0 && l.bounds.y < 1220.0));
            v
        };
        let zone = readable(&page(0.0), &page(400.0), (750.0, 1334.0), 2.0);
        assert!(zone.0 > 220.0 && zone.0 < 260.0 && zone.1 > 1220.0 && zone.1 < 1300.0, "{zone:?}");
        let step = stride(zone, &page(400.0), 2.0);
        assert!(step < 0.6 * (zone.1 - zone.0) + 1.0 && zone.1 - zone.0 - step > 3.0 * 88.0, "{step}");
        assert_eq!(readable(&page(0.0), &page(0.0), (750.0, 1334.0), 2.0), (0.0, 1334.0));
    }

    #[test]
    fn a_box_over_the_page_makes_the_steps_shorter() {
        let page = |off: f32| (0..60).map(|i| line(&format!("Name {}{}", char::from(b'A' + i / 26), char::from(b'A' + i % 26)), 40.0, 50.0 + 88.0 * i as f32 - off)).filter(|l| l.bounds.y > 0.0 && l.bounds.y < 1300.0).collect::<Vec<_>>();
        for up in [false, true] {
            let mut j = Joiner::new(up, (750.0, 1334.0), 2.0);
            j.start(&page(1000.0));
            j.add(&page(if up { 700.0 } else { 1300.0 }), None, 300.0);
            let free = j.step();
            j.hide(&[Rect::new(600.0, 610.0, 120.0, 120.0)]);
            let step = j.step();
            // a row behind it stands above or below it on the screen before or after
            assert!(step < free && (step < 610.0 - 40.0 || step < 1334.0 - 730.0 - 40.0), "{step} of {free}");
        }
    }

    #[test]
    fn digits_that_read_differently_are_marked() {
        let page = |off: f32, n: &str| (0..20).map(|i| line(&if i == 9 { format!("Total {n}") } else { format!("Row {}", char::from(b'A' + i as u8)) }, 20.0, 100.0 + 90.0 * i as f32 - off)).filter(|l| l.bounds.y > 0.0 && l.bounds.y < 970.0).collect::<Vec<_>>();
        let mut j = Joiner::new(false, (600.0, 1000.0), 2.0);
        j.start(&page(0.0, "450"));
        assert!(matches!(j.add(&page(300.0, "450"), None, 300.0), Joined::Moved(d) if d == 300.0));
        assert!(matches!(j.add(&page(500.0, "480"), None, 200.0), Joined::Moved(_)));
        let t = j.finish(false);
        assert_eq!(t.doubts, 1);
        assert!(t.text.contains("[?]"), "{}", t.text);
    }

    #[test]
    fn a_page_without_text_goes_by_its_drawing() {
        let mut j = Joiner::new(false, (600.0, 1000.0), 2.0);
        j.start(&[]);
        assert_eq!(j.add(&[], None, 300.0), Joined::Lost);
        assert_eq!(j.add(&[], Some(290.0), 300.0), Joined::Moved(290.0));
        assert_eq!(j.add(&[], Some(0.0), 300.0), Joined::Still);
    }
}
