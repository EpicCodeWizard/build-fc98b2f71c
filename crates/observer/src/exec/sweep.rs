//! Words on a wheel, in whatever order. At rest only two rows on either side can be read, so a stroke would have to end every
//! four rows. Instead the wheel is read while it turns, and a row that went by is turned back to and read at rest: only that
//! counts as the value.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::AtomicBool;

use super::wheel::{SURE, exact, same, whole};
use super::*;
use vision::Wheel;

/// Rows in a stroke. The finger needs room for them on the screen.
pub(super) const SWEEP: u32 = 12;
/// Further from the middle nothing is read for certain.
const CLEAR: f32 = 2.45;
/// So many rows have to come a second time before the wheel counts as gone round. Fewer can repeat by chance.
const ROUND: usize = 12;
/// Rows in a stroke that need no picture on the way: two of them can be read before it and after it.
const SHORT: i32 = 3;
/// So many of those at the most. That is all of a wheel of some 35 rows; a longer one would take minutes.
const SHORTS: u32 = 16;
/// Turns that nobody could follow before short strokes are tried.
const LOST: u32 = 2;
/// Unread rows that are looked at again at the end.
const HOLES: usize = 12;

/// The part of the picture that a wheel's rows pass through, and how they lie on it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Lane {
    pub x: (f32, f32),
    pub mid: f32,
    pub travel: f32,
    /// See `vision::Picker::turn`.
    pub turn: f32,
}

impl Lane {
    fn area(&self) -> Rect {
        let h = self.travel * 2.6;
        Rect::new(self.x.0, self.mid - h, self.x.1 - self.x.0, 2.0 * h)
    }

    /// Rows from the middle, in between while it turns.
    fn row(&self, y: f32) -> f32 {
        let d = (y - self.mid) / self.travel.max(1.0);
        if self.turn < 0.01 { d } else { (d * self.turn).clamp(-1.0, 1.0).asin() / self.turn }
    }

    /// The rows in one picture.
    fn rows(&self, lines: &[TextLine]) -> Vec<(f32, String)> {
        let mut v: Vec<(f32, String)> = Vec::new();
        for l in lines {
            let words: Vec<_> = l.words.iter().filter(|w| (self.x.0..self.x.1).contains(&w.bounds.center().0)).collect();
            let text = words.iter().map(|w| w.text.trim()).collect::<Vec<_>>().join(" ");
            let at = self.row(l.bounds.center().1);
            if text.chars().any(char::is_alphanumeric) && at.abs() <= CLEAR {
                match v.iter_mut().find(|o| (o.0 - at).abs() < 0.35) {
                    // a digit that stands apart from its word
                    Some(o) => o.1 = format!("{} {text}", o.1),
                    None => v.push((at, text)),
                }
            }
        }
        v
    }
}

/// Reads the wheel as it turns, one picture after the other, until `stop`.
fn look_on(u: &Unit, lane: Lane, stop: &AtomicBool) -> Vec<Vec<(f32, String)>> {
    let mut all = Vec::new();
    let mut last = u.eyes.latest().map_or(0, |f| f.id());
    while !stop.load(Relaxed) && all.len() < 200 {
        let Some(f) = u.eyes.newer(last, Duration::from_millis(30)) else { continue };
        last = f.id();
        if u.private.load(Relaxed) || u.veiled() || u.spotlight.load(Relaxed) || u.byhand.is_on() || u.eyes.state() != VideoState::Live {
            break;
        }
        if let Ok(l) = u.reader().read_again(&f, lane.area()) {
            all.push(lane.rows(&l));
        }
    }
    all
}

struct Ends<'a>(&'a AtomicBool);

impl Drop for Ends<'_> {
    fn drop(&mut self) {
        self.0.store(true, Relaxed);
    }
}

/// The rows of several pictures put together, by the texts that two of them share.
#[derive(Default)]
struct Track {
    at: BTreeMap<i32, String>,
    /// Where the middle was last.
    now: f32,
}

fn alike(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || a.to_lowercase() == b.to_lowercase()
}

impl Track {
    fn put(&mut self, i: i32, text: &str) {
        let e = self.at.entry(i).or_insert_with(|| text.into());
        // the reader leaves something out sooner than it adds something
        if text.len() > e.len() && text.to_lowercase().starts_with(&e.to_lowercase()) {
            *e = text.into();
        }
    }

    /// False: nothing says how far the wheel went since the last one. `side`: which way it is turning.
    fn add(&mut self, rows: &[(f32, String)], side: i32) -> bool {
        let Some(m) = rows.iter().min_by(|a, b| a.0.abs().total_cmp(&b.0.abs())) else { return true };
        let phase = m.0 - m.0.round();
        let rows: Vec<(i32, &str)> = rows.iter().filter(|r| (r.0 - phase - (r.0 - phase).round()).abs() < 0.3).map(|r| ((r.0 - phase).round() as i32, r.1.as_str())).collect();
        if self.at.is_empty() {
            rows.iter().for_each(|r| self.put(r.0, r.1));
            self.now = -phase;
            return true;
        }
        let from = self.now.round() as i32;
        let (mut best, mut second) = ((0.0, 0), 0.0);
        for by in -1..=9 {
            let base = from + by * side;
            let mut score = 0.0;
            for (r, t) in &rows {
                score += match self.at.get(&(base + r)) {
                    Some(k) if alike(k, t) => 1.0,
                    // letters taken for others, or an end left out
                    Some(k) if vision::similarity(k, t) > 0.75 || k.starts_with(t) || t.starts_with(k.as_str()) => 0.5,
                    Some(_) => -1.0,
                    None => 0.0,
                };
            }
            if score > best.0 {
                (second, best) = (best.0, (score, base));
            } else if score > second {
                second = score;
            }
        }
        if best.0 < 1.0 || best.0 == second {
            return false;
        }
        rows.iter().for_each(|r| self.put(best.1 + r.0, r.1));
        self.now = best.1 as f32 - phase;
        true
    }
}

/// What went by between two rests: how far the wheel went if every picture joins the one before, and the rows counted from
/// where it stands now.
pub(super) fn passed(before: &Wheel, looks: &[Vec<(f32, String)>], now: &Wheel, side: i32) -> (Option<i32>, Vec<(i32, String)>) {
    let rest = |w: &Wheel| w.rows.iter().filter(|r| r.by.abs() <= 2).filter_map(|r| Some((r.by as f32, if r.by == 0 { w.value.clone() } else { r.text.clone() }?))).collect::<Vec<_>>();
    let mut t = Track::default();
    let mut whole = t.add(&rest(before), side) && !t.at.is_empty();
    for l in looks.iter().chain([&rest(now)]) {
        if !t.add(l, side) {
            whole = false;
            t = Track::default();
            t.add(l, side);
        }
    }
    let at = t.now.round() as i32;
    (whole.then_some(at), t.at.into_iter().map(|(i, s)| (i - at, s)).collect())
}

#[derive(Debug, PartialEq)]
pub(super) enum Step {
    There,
    /// To a row that was seen.
    Go(i32),
    /// On along the wheel, this way.
    Sweep(i32),
    /// All of it was seen. `sure`: every row was read.
    Missing { near: Vec<String>, sure: bool },
    /// More is written in the middle than was read, or nothing can be read at all.
    Dark,
    /// It doesn't stay where it is turned to.
    Back,
}

/// The way to a word. Rows are counted from where it began, as long as every turn could be followed.
pub(super) struct Hunt {
    want: String,
    pos: i32,
    known: BTreeMap<i32, String>,
    /// Rows that were read at rest and are something else.
    no: BTreeSet<i32>,
    side: i32,
    turned: bool,
    /// All of it went by. What is left are single rows, some of them many strokes away.
    seen: bool,
    /// Some rows passed unread, and nobody knows where they are.
    gaps: bool,
    still: u32,
    /// Short strokes that are left, once a slow PC has missed what went by, and whether they were begun at all.
    careful: u32,
    tried: bool,
    lost: u32,
    /// The next stroke is a short one.
    short: bool,
}

impl Hunt {
    pub fn new(want: &str) -> Hunt {
        Hunt { want: want.trim().into(), pos: 0, known: BTreeMap::new(), no: BTreeSet::new(), side: 0, turned: false, seen: false, gaps: false, still: 0, careful: 0, tried: false, lost: 0, short: false }
    }

    /// Rows for one `Step::Sweep`.
    pub fn stride(&self) -> i32 {
        if self.short { SHORT } else { SWEEP as i32 }
    }

    pub fn went(&mut self, moved: Option<i32>, rows: Vec<(i32, String)>) {
        self.still = if moved == Some(0) { self.still + 1 } else { 0 };
        match moved {
            Some(m) => self.pos += m,
            None => {
                (self.pos, self.known, self.no, self.seen, self.gaps) = (0, BTreeMap::new(), BTreeSet::new(), false, true);
                self.lost += 1;
            }
        }
        if self.careful > 0 {
            self.careful -= 1;
            if self.careful == 0 || moved.is_none() {
                (self.careful, self.gaps) = (0, true);
            }
        } else if self.lost >= LOST && !self.tried {
            self.again();
        }
        for (i, t) in rows {
            let e = self.known.entry(self.pos + i).or_insert_with(|| t.clone());
            if t.len() > e.len() {
                *e = t;
            }
        }
    }

    /// From here on as if nothing had been seen, in strokes that can be followed without a picture on the way.
    fn again(&mut self) {
        *self = Hunt { careful: SHORTS, tried: true, side: self.side, ..Hunt::new(&self.want) };
    }

    /// The first side to look: a list in alphabetical order tells it.
    fn ordered(&self) -> i32 {
        let v: Vec<String> = self.known.values().map(|t| t.to_lowercase()).collect();
        let want = self.want.to_lowercase();
        let (up, down) = (v.windows(2).all(|w| w[0] < w[1]), v.windows(2).all(|w| w[0] > w[1]));
        match self.known.get(&self.pos).map(|t| t.to_lowercase()) {
            Some(now) if v.len() >= 4 && up => if want < now { -1 } else { 1 },
            Some(now) if v.len() >= 4 && down => if want > now { -1 } else { 1 },
            _ => 1,
        }
    }

    /// The wheel began again: what stands so many rows further on is the same everywhere, but for a row misread.
    fn around(&self) -> bool {
        let (Some(a), Some(b)) = (self.known.keys().next(), self.known.keys().next_back()) else { return false };
        (3..=b - a).any(|by| {
            let v: Vec<bool> = self.known.iter().filter_map(|(i, t)| Some(alike(t, self.known.get(&(i + by))?))).collect();
            v.len() >= ROUND && v.iter().filter(|same| !**same).count() * 5 <= v.len()
        })
    }

    pub fn next(&mut self, w: &Wheel) -> Step {
        self.short = self.careful > 0;
        for r in w.rows.iter().filter(|r| r.by != 0 && r.by.abs() <= 2) {
            if let Some(t) = &r.text {
                let e = self.known.entry(self.pos + r.by).or_insert_with(|| t.clone());
                if t.len() > e.len() {
                    e.clone_from(t);
                }
            }
        }
        match &w.value {
            Some(v) if w.sure >= SURE => {
                if exact(&self.want, v) {
                    return Step::There;
                }
                self.known.insert(self.pos, v.clone());
                // other capitals count once it is sure that no row has these
                if !same(&self.want, v) {
                    self.no.insert(self.pos);
                }
            }
            Some(v) => {
                let (a, b) = (self.want.to_lowercase(), v.to_lowercase());
                if a.contains(&b) || b.contains(&a) {
                    return Step::Dark;
                }
                self.no.insert(self.pos);
            }
            None if w.rows.iter().all(|r| r.text.is_none()) => return Step::Dark,
            None if self.known.get(&self.pos).is_some_and(|t| same(&self.want, t)) && !self.no.contains(&self.pos) => return Step::Dark,
            None => {
                self.gaps |= !self.known.contains_key(&self.pos);
                self.no.insert(self.pos);
            }
        }
        let hit = self.known.iter().filter(|(i, t)| !self.no.contains(i) && exact(&self.want, t)).map(|x| x.0 - self.pos).min_by_key(|d| d.abs());
        if self.still > 0 && self.still < 3 && w.endless != Some(false) {
            // a stroke can get lost. One that goes round to where it began looks the same, a short one doesn't
            self.short = true;
            // the first one went to a row in view, so no side was chosen yet
            let side = if self.side != 0 { self.side } else { hit.map_or_else(|| self.ordered(), i32::signum) };
            return if self.still == 1 { Step::Sweep(side) } else { Step::Back };
        }
        if let Some(d) = hit {
            return Step::Go(d);
        }
        if self.side == 0 {
            self.side = self.ordered();
        }
        let end = w.endless == Some(false) && !w.rows.iter().any(|r| r.by.signum() == self.side);
        // a row with nothing on it looks like an end, too, until a stroke that way moves nothing
        let ends = end && self.still > 0;
        self.seen |= w.endless != Some(false) && self.around() || ends && self.turned;
        // AM and PM
        let short = w.endless == Some(false) && w.rows.iter().all(|r| r.by.abs() <= 1 && r.text.is_some());
        if self.seen || short {
            let twins: BTreeMap<i32, &String> = self.known.iter().filter(|(i, t)| !self.no.contains(i) && same(&self.want, t)).map(|(i, t)| (*i, t)).collect();
            let texts: BTreeSet<&String> = twins.values().copied().collect();
            if texts.len() > 1 {
                return Step::Missing { near: texts.into_iter().cloned().collect(), sure: true };
            }
            match twins.keys().map(|i| i - self.pos).min_by_key(|d| d.abs()) {
                Some(0) => return Step::There,
                Some(d) => return Step::Go(d),
                None => {}
            }
        }
        if self.seen {
            // in passing the reader can leave out an end, and only a rest tells
            let want = self.want.to_lowercase();
            let part = |t: &str| t.chars().filter(|c| c.is_alphanumeric()).count() > 1 && (want.starts_with(&t.to_lowercase()) || want.ends_with(&t.to_lowercase()));
            if let Some(d) = self.known.iter().filter(|(i, t)| !self.no.contains(i) && part(t)).map(|x| x.0 - self.pos).min_by_key(|d| d.abs()) {
                return Step::Go(d);
            }
            // rows that nobody could read on the way
            if let (Some(a), Some(b)) = (self.known.keys().next(), self.known.keys().next_back()) {
                let v: Vec<i32> = (*a..=*b).filter(|i| !self.known.contains_key(i) && !self.no.contains(i)).collect();
                if v.len() <= HOLES
                    && let Some(i) = v.iter().min_by_key(|i| (*i - self.pos).abs())
                {
                    return Step::Go(i - self.pos);
                }
                self.gaps |= !v.is_empty();
            }
            if self.gaps && !self.tried && self.known.len() <= (SHORTS * SHORT as u32) as usize {
                self.again();
                return self.next(w);
            }
            let mut v: Vec<&String> = self.known.values().collect();
            v.sort_by(|a, b| vision::similarity(b, &self.want).total_cmp(&vision::similarity(a, &self.want)));
            v.dedup();
            return Step::Missing { near: v.into_iter().take(5).cloned().collect(), sure: !self.gaps };
        }
        if ends {
            (self.turned, self.side) = (true, -self.side);
        }
        Step::Sweep(self.side)
    }
}

/// Words, and not numbers that follow each other.
pub(super) fn is_words(w: &Wheel) -> bool {
    w.number.is_none() && w.rows.iter().filter(|r| r.text.as_deref().and_then(whole).is_some()).count() < 2
}

impl Exec<'_> {
    /// `f` turns the wheel; meanwhile it is read.
    pub(super) fn watching<R>(&mut self, lane: Option<Lane>, f: impl FnOnce(&mut Self) -> R) -> (R, Vec<Vec<(f32, String)>>) {
        let (u, stop) = (self.u, AtomicBool::new(false));
        let stop = &stop;
        std::thread::scope(|t| {
            let looks = lane.map(|l| t.spawn(move || look_on(u, l, stop)));
            let r = {
                let _ends = Ends(stop);
                f(self)
            };
            (r, looks.and_then(|h| h.join().ok()).unwrap_or_default())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vision::WheelRow;

    fn names() -> Vec<String> {
        // 200 rows in no order, each word up to five times: alone, or with a digit
        let w = ["Apple", "Fig", "Kiwi", "Lemon", "Mango", "Melon", "Olive", "Peach", "Pear", "Plum", "Quince", "Tangerine", "Cherry", "Date", "Grape", "Guava", "Lime", "Lychee", "Papaya", "Raspberry"];
        let mut v: Vec<String> = (0..200).map(|i| if i / 20 == 0 { w[i].into() } else { format!("{} {}", w[i % 20], i / 20 + 1) }).collect();
        let mut r = testkit::Rng::new(7);
        for i in (1..v.len()).rev() {
            v.swap(i, (r.between(0.0, i as f64 + 0.999) as usize).min(i));
        }
        v
    }

    fn wheel(all: &[String], at: i32, endless: bool) -> Wheel {
        let n = all.len() as i32;
        let get = |i: i32| if endless { all.get(i.rem_euclid(n) as usize) } else { all.get(usize::try_from(i).ok()?) };
        let rows: Vec<WheelRow> = (-3..=3).filter_map(|by| get(at + by).map(|t| WheelRow { by, bounds: Rect::default(), text: (by.abs() <= 2).then(|| t.clone()) })).collect();
        let end = !endless && (at < 3 || at + 3 >= n);
        Wheel { bounds: Rect::default(), rows, value: get(at).cloned(), number: None, step: None, endless: end.then_some(false), sure: 0.8, why: "" }
    }

    /// What is read on the way from `a` to `b`, `step` rows further each time. Some rows are missed.
    fn looks(all: &[String], a: i32, b: i32, step: f32, miss: f64, endless: bool, r: &mut testkit::Rng) -> Vec<Vec<(f32, String)>> {
        let n = all.len() as i32;
        let mut v = Vec::new();
        let mut p = a as f32;
        let side = (b - a).signum() as f32;
        while (b as f32 - p) * side > 0.0 {
            p += step * side;
            let mut one = Vec::new();
            for i in (p - 2.4).ceil() as i32..=(p + 2.4).floor() as i32 {
                let i2 = if endless { i.rem_euclid(n) } else { i };
                if let Some(t) = usize::try_from(i2).ok().and_then(|i| all.get(i)).filter(|_| !r.chance(miss)) {
                    one.push((i as f32 - p, t.clone()));
                }
            }
            v.push(one);
        }
        v
    }

    #[test]
    fn rows_that_go_by_are_put_together() {
        let (all, mut r) = (names(), testkit::Rng::new(3));
        for (a, b, step, miss) in [(50, 62, 1.0, 0.0), (50, 62, 2.0, 0.1), (62, 50, 1.4, 0.15), (10, 40, 1.7, 0.1), (100, 100, 1.0, 0.0)] {
            let v = looks(&all, a, b, step, miss, false, &mut r);
            let (moved, rows) = passed(&wheel(&all, a, false), &v, &wheel(&all, b, false), if b < a { -1 } else { 1 });
            // not known is allowed, wrong isn't
            assert!(moved.is_none_or(|m| m == b - a), "{a} to {b}: {moved:?}");
            assert!(moved.is_some() || miss > 0.0, "{a} to {b}");
            assert!(rows.iter().all(|(i, t)| all[(b + i) as usize] == *t), "{rows:?}");
        }
        // pictures too far apart: nothing is made up
        let (moved, rows) = passed(&wheel(&all, 20, false), &[], &wheel(&all, 32, false), 1);
        assert!(moved.is_none() && rows.iter().all(|(i, t)| all[(32 + i) as usize] == *t));
    }

    /// Plays a hunt. Every tenth stroke runs on by some rows, as wheels do.
    fn play(all: &[String], start: i32, endless: bool, want: &str, miss: f64) -> (Step, String, u32) {
        let (mut h, mut at, n, mut r) = (Hunt::new(want), start, all.len() as i32, testkit::Rng::new(start as u64 + 11));
        for stroke in 0..120 {
            let w = wheel(all, at, endless);
            let by = match h.next(&w) {
                Step::Go(d) => d.clamp(-(SWEEP as i32), SWEEP as i32),
                Step::Sweep(side) => side * SWEEP as i32 + if r.chance(0.1) { side * 9 } else { 0 },
                end => return (end, w.value.unwrap(), stroke),
            };
            let to = if endless { at + by } else { (at + by).clamp(0, n - 1) };
            let v = looks(all, at, to, 1.2, miss, endless, &mut r);
            let (moved, rows) = passed(&w, &v, &wheel(all, to, endless), by.signum());
            h.went(moved, rows);
            at = to;
        }
        panic!("no end: {want}");
    }

    #[test]
    fn a_word_anywhere_is_found_and_never_another_one() {
        let all = names();
        for endless in [false, true] {
            for start in [0, 44, 90, 133, 199] {
                for want in (0..200).step_by(9) {
                    for miss in [0.0, 0.1] {
                        let (end, at, strokes) = play(&all, start, endless, &all[want], miss);
                        assert_eq!((end, &at), (Step::There, &all[want]), "{endless} from {start}, {miss}");
                        assert!(strokes < 45, "{strokes} strokes from {start} to {want}, endless {endless}, {miss}");
                    }
                }
            }
        }
    }

    #[test]
    fn what_is_not_there_ends() {
        for all in [names(), names()[..9].to_vec(), vec!["AM".into(), "PM".into()]] {
            for endless in [false, true] {
                if endless && all.len() < 7 {
                    continue;
                }
                let (end, ..) = play(&all, 1, endless, "Parsley", 0.0);
                assert!(matches!(end, Step::Missing { sure: true, .. }), "{endless} {}: {end:?}", all.len());
            }
        }
    }

    /// No picture on the way, as on a slow PC: the second time through nothing goes by unread, so what isn't there is denied for certain.
    #[test]
    fn rows_that_went_by_unread_are_looked_at_again() {
        let all = names()[..14].to_vec();
        for endless in [false, true] {
            for start in [0, 5, 13] {
                for want in ["Parsley", &all[7]] {
                    let (mut h, mut at) = (Hunt::new(want), start);
                    let end = (0..60).find_map(|_| {
                        let w = wheel(&all, at, endless);
                        let by = match h.next(&w) {
                            Step::Go(d) => d.clamp(-(SWEEP as i32), SWEEP as i32),
                            Step::Sweep(side) => side * h.stride(),
                            end => return Some(end),
                        };
                        let to = if endless { at + by } else { (at + by).clamp(0, 13) };
                        let (moved, rows) = passed(&w, &[], &wheel(&all, to, endless), by.signum());
                        h.went(moved, rows);
                        at = to;
                        None
                    });
                    let right = if want == "Parsley" { matches!(end, Some(Step::Missing { sure: true, .. })) } else { end == Some(Step::There) && at.rem_euclid(14) == 7 };
                    assert!(right, "{want} from {start}, endless {endless}: {end:?} at {at}");
                }
            }
        }
    }

    /// The reader always drops the last digit of one row. Whoever asks for it is never told that it isn't there.
    #[test]
    fn a_row_that_is_never_read_whole_is_not_denied() {
        let mut all = names();
        all[150] = "Tomato 5".into();
        let short: Vec<String> = all.iter().map(|t| if t == "Tomato 5" { "Tomato".into() } else { t.clone() }).collect();
        for (want, start) in [("Tomato 5", 20), ("Tomato 5", 190), ("Tomato", 20)] {
            let (mut h, mut at, mut r) = (Hunt::new(want), start, testkit::Rng::new(1));
            let end = (0..90).find_map(|_| {
                let mut w = wheel(&short, at, false);
                w.sure = if at == 150 { 0.5 } else { 0.8 };
                let by = match h.next(&w) {
                    Step::Go(d) => d.clamp(-(SWEEP as i32), SWEEP as i32),
                    Step::Sweep(side) => side * SWEEP as i32,
                    end => return Some(end),
                };
                let to = (at + by).clamp(0, 199);
                let (moved, rows) = passed(&w, &looks(&short, at, to, 1.2, 0.0, false, &mut r), &wheel(&short, to, false), by.signum());
                h.went(moved, rows);
                at = to;
                None
            });
            assert_eq!((end, at), (Some(Step::Dark), 150), "{want} from {start}");
        }
    }

    /// No picture on the way shows it, only a rest on it.
    #[test]
    fn a_row_that_is_never_read_in_passing_is_turned_back_to() {
        let mut all = names();
        all[150] = "Tomato 5".into();
        for (want, there) in [("Tomato 5", true), ("Parsley", false)] {
            let (mut h, mut at, mut r) = (Hunt::new(want), 20, testkit::Rng::new(1));
            let rest = |at: i32| {
                let mut w = wheel(&all, at, false);
                w.rows.iter_mut().filter(|r| r.by != 0 && at + r.by == 150).for_each(|r| r.text = None);
                w
            };
            let mut stood = false;
            let end = (0..90).find_map(|_| {
                stood |= at == 150;
                let w = rest(at);
                let by = match h.next(&w) {
                    Step::Go(d) => d.clamp(-(SWEEP as i32), SWEEP as i32),
                    Step::Sweep(side) => side * SWEEP as i32,
                    end => return Some(end),
                };
                let to = (at + by).clamp(0, 199);
                let mut v = looks(&all, at, to, 1.2, 0.0, false, &mut r);
                v.iter_mut().for_each(|o| o.retain(|x| x.1 != "Tomato 5"));
                let (moved, rows) = passed(&w, &v, &rest(to), by.signum());
                h.went(moved, rows);
                at = to;
                None
            });
            assert!(stood, "{want}: {end:?}");
            assert!(if there { end == Some(Step::There) } else { matches!(end, Some(Step::Missing { sure: true, .. })) }, "{want}: {end:?}");
        }
    }

    /// Capitals can be all that tells two rows apart. Whoever writes neither of them gets neither.
    #[test]
    fn capitals_count_where_the_wheel_has_both() {
        let mut all = names();
        (all[30], all[31], all[120]) = ("mA".into(), "MA".into(), "Ma".into());
        for start in [0, 29, 33, 100, 199] {
            for want in ["mA", "MA", "Ma"] {
                let (end, at, _) = play(&all, start, false, want, 0.0);
                assert_eq!((end, at.as_str()), (Step::There, want), "from {start}");
            }
            let (end, ..) = play(&all, start, false, "ma", 0.0);
            assert_eq!(end, Step::Missing { near: ["MA", "Ma", "mA"].map(String::from).to_vec(), sure: true }, "from {start}");
            // only one is there: it is meant
            let (end, at, _) = play(&all, start, false, &all[60].to_uppercase(), 0.0);
            assert_eq!((end, &at), (Step::There, &all[60]), "from {start}");
        }
        let half = ["AM", "PM"].map(String::from);
        assert_eq!((play(&half, 0, false, "pm", 0.0).2, play(&half, 1, false, "pm", 0.0).2), (1, 0), "strokes");
    }

    /// The first rows come again long before the end. Only a rest right behind them could be taken for a round, so they come again
    /// at every distance.
    #[test]
    fn rows_that_repeat_are_no_round() {
        for far in 20..=40 {
            let mut all: Vec<String> = names()[..60].to_vec();
            for i in 0..5 {
                all[far + i] = all[i].clone();
            }
            for start in 0..=5 {
                let (end, at, _) = play(&all, start, true, &all[50], 0.0);
                assert_eq!((end, &at), (Step::There, &all[50]), "again after {far}, from {start}");
            }
        }
    }

    /// Beside it, nothing shows on one side, as at an end.
    #[test]
    fn a_row_with_nothing_on_it_is_no_end() {
        let all = names();
        let blank = 101;
        let show = |at: i32| {
            let mut w = wheel(&all, at, false);
            if (at - blank).abs() <= 3 {
                w.rows.retain(|r| if at < blank { at + r.by < blank } else { at + r.by > blank });
                w.endless = Some(false);
            }
            w
        };
        for (start, want) in [(100, 180), (102, 20), (88, 180), (89, 195)] {
            let (mut h, mut at, mut r) = (Hunt::new(&all[want]), start, testkit::Rng::new(2));
            let end = (0..60).find_map(|_| {
                let w = show(at);
                let by = match h.next(&w) {
                    Step::Go(d) => d.clamp(-(SWEEP as i32), SWEEP as i32),
                    Step::Sweep(side) => side * SWEEP as i32,
                    end => return Some(end),
                };
                let to = (at + by).clamp(0, 199);
                let v = looks(&all, at, to, 1.2, 0.0, false, &mut r);
                let (moved, rows) = passed(&w, &v, &show(to), by.signum());
                h.went(moved, rows);
                at = to;
                None
            });
            assert_eq!((end, at), (Some(Step::There), want as i32), "from {start}");
        }
    }

    #[test]
    fn an_order_tells_the_side() {
        let all: Vec<String> = ["Austria", "Belgium", "Chile", "Denmark", "Egypt", "France", "Greece", "Hungary", "India", "Japan", "Kenya", "Latvia", "Malta", "Norway", "Oman", "Peru"].map(String::from).to_vec();
        for (start, want) in [(12, "Belgium"), (2, "Oman")] {
            let mut h = Hunt::new(want);
            assert_eq!(h.next(&wheel(&all, start, false)), Step::Sweep(if want < all[start as usize].as_str() { -1 } else { 1 }));
        }
    }

    /// The row was in view, and the stroke to it got lost.
    #[test]
    fn a_lost_first_stroke_is_sent_the_same_way_again() {
        let all: Vec<String> = ["Beans", "Leek", "Garlic", "Sorrel", "Carrot", "Onion", "Radish", "Thyme", "Endive", "Basil"].map(String::from).to_vec();
        for (want, by) in [("Beans", -2), ("Leek", -1), ("Sorrel", 1), ("Carrot", 2)] {
            let mut h = Hunt::new(want);
            assert_eq!(h.next(&wheel(&all, 2, true)), Step::Go(by));
            h.went(Some(0), Vec::new());
            assert_eq!((h.next(&wheel(&all, 2, true)), h.stride()), (Step::Sweep(by.signum()), SHORT));
            // and once more in vain: it goes back by itself
            h.went(Some(0), Vec::new());
            assert_eq!(h.next(&wheel(&all, 2, true)), Step::Back);
        }
    }

    #[test]
    fn what_was_not_read_whole_is_not_the_one() {
        let all: Vec<String> = ["Fig 4", "Tangerine", "Plum 3", "Lemon"].map(String::from).to_vec();
        let mut w = wheel(&all, 1, false);
        w.sure = 0.5;
        assert_eq!((Hunt::new("Tangerine").next(&w), Hunt::new("Tangerine 5").next(&w)), (Step::Dark, Step::Dark));
        assert_eq!(Hunt::new("Lemon").next(&w), Step::Go(2));
    }
}
