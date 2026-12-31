//! `pick`: one wheel to one value, or on by so many rows. In strokes of whole rows that end at rest, each looked at.

use super::sweep::{Hunt, Lane, SWEEP, Step, is_words, passed};
use super::*;
use vision::{Picker, Wheel};

/// Rows and strokes at most.
const ROWS: i32 = 120;
const STROKES: u32 = 16;
const MOST: Duration = Duration::from_secs(20);
/// For a word: a list of 200 in no order takes about 40 s both ways.
const MOST_WORDS: Duration = Duration::from_secs(60);
/// Rows in one stroke while the values are in order.
const STROKE: u32 = 10;
/// Below this a value was not read whole.
pub(super) const SURE: f32 = 0.7;
/// A wheel springs back only after it came to rest.
const WATCH: Duration = Duration::from_millis(600);
/// So long a stroke waits for whatever came over the wheel to go. Banners do so after some 5 s.
const GOES: Duration = Duration::from_secs(8);
/// So long a slow app may leave the wheel between two rows, where nobody can read it. The picture is still meanwhile. A guess.
const HANGS: Duration = Duration::from_secs(3);
/// What a finger covers, from its middle, in points.
const FINGER: f32 = 22.0;

/// The number that a row starts with, in the digits of any script, if nothing but a word follows.
pub(super) fn whole(s: &str) -> Option<i64> {
    const ZEROS: [u32; 12] = [0x30, 0x660, 0x6f0, 0x966, 0x9e6, 0xa66, 0xae6, 0xbe6, 0xc66, 0xce6, 0xe50, 0xff10];
    let digit = |c: char| ZEROS.iter().find_map(|z| (c as u32).checked_sub(*z).filter(|d| *d < 10));
    let s = s.trim();
    let n = s.chars().take_while(|c| digit(*c).is_some()).count();
    let rest = || s.chars().skip(n);
    ((1..=6).contains(&n) && !rest().any(|c| digit(c).is_some() || c.is_ascii_punctuation())).then(|| s.chars().map_while(digit).fold(0, |a, d| a * 10 + d as i64))
}

/// A word on its own means the same whatever its case, a number whatever its zeros. Nothing else is taken for the value.
pub(super) fn same(want: &str, have: &str) -> bool {
    let words = |s: &str| s.split_whitespace().map(str::to_lowercase).collect::<Vec<_>>();
    let bare = |s: &str| s.trim().chars().all(char::is_numeric);
    words(want) == words(have) || bare(want) && whole(want).is_some() && whole(want) == whole(have)
}

/// The same with its capitals, which can be all that tells two rows apart ("mA", "MA").
pub(super) fn exact(want: &str, have: &str) -> bool {
    same(want, have) && (want.split_whitespace().eq(have.split_whitespace()) || want.trim().chars().all(char::is_numeric))
}

/// The whole of the row, and not only its number: "1" is "01" but neither "1 min" nor "1 hour".
fn literal(want: &str, have: &str) -> bool {
    let bare = |s: &str| s.trim().chars().all(char::is_numeric);
    exact(want, have) && (bare(want) == bare(have))
}

fn at(w: &Wheel, by: i32) -> Option<&str> {
    w.rows.iter().find(|r| r.by == by).and_then(|r| r.text.as_deref())
}

/// Nothing can be read right above or right below the middle, and it is no end: something lies there. Numbers that go by on that side
/// aren't seen, so a search could pass what it looks for.
fn blind(w: &Wheel) -> bool {
    let side = |s: i32| at(w, s).is_some();
    w.step.is_none() && if w.endless == Some(false) { !side(-1) && !side(1) } else { !side(-1) || !side(1) }
}

#[derive(Debug, PartialEq)]
enum Next {
    There,
    /// Down the list, or up if negative.
    Turn(i32),
    /// With the values nearest to it.
    Missing(Vec<String>),
    /// Several rows fit, and none of them to the letter.
    Twins(Vec<String>),
    /// The value in the middle can't be told.
    Dark,
    /// It doesn't stay where it is turned to.
    Back,
}

/// The way to a value on a wheel of which only a few rows show.
struct Search {
    want: String,
    /// The side it goes to, and whether the other one was tried.
    side: i32,
    turned: bool,
    /// What was asked for last, and what stood in the middle then.
    asked: i32,
    from: Option<String>,
    /// That stroke was sent again already: one can get lost.
    again: bool,
    /// Where it began, and how far from there.
    first: Option<[Option<String>; 3]>,
    away: i32,
    seen: Vec<String>,
    /// Those of them that fit and stood near enough to the middle to be read for certain.
    fit: Vec<String>,
}

impl Search {
    fn new(want: &str) -> Search {
        Search { want: want.trim().into(), side: 0, turned: false, asked: 0, from: None, again: false, first: None, away: 0, seen: Vec::new(), fit: Vec::new() }
    }

    fn next(&mut self, w: &Wheel) -> Next {
        let Some(value) = w.value.clone() else { return Next::Dark };
        for t in w.rows.iter().filter_map(|r| r.text.clone()).chain([value.clone()]) {
            if !self.seen.contains(&t) {
                self.seen.push(t);
            }
        }
        for t in w.rows.iter().filter(|r| r.by != 0 && r.by.abs() <= 2).filter_map(|r| r.text.as_ref()).chain((w.sure >= SURE).then_some(&value)) {
            if same(&self.want, t) && !self.fit.contains(t) {
                self.fit.push(t.clone());
            }
        }
        // the row that is it to the letter, wherever it was seen. Without one there may be only one that fits
        let known = self.fit.iter().any(|t| literal(&self.want, t));
        if !known && self.fit.len() > 1 {
            return Next::Twins(self.fit.clone());
        }
        let want = self.want.clone();
        let fits = |t: &str| if known { literal(&want, t) } else { same(&want, t) };
        if w.sure < SURE {
            // more is written there than was read: it may be what is wanted, or only begin like it
            let (a, b) = (self.want.to_lowercase(), value.to_lowercase());
            if a.contains(&b) || b.contains(&a) {
                return Next::Dark;
            }
        } else if fits(&value) {
            return Next::There;
        }
        let still = self.asked != 0 && self.from.as_ref() == Some(&value);
        let end = self.side != 0 && w.endless == Some(false) && !w.rows.iter().any(|r| r.by.signum() == self.side);
        if still && !end && !self.again {
            self.again = true;
            return Next::Turn(self.asked);
        }
        if still && !end {
            return Next::Back;
        }
        self.again = false;
        let stuck = end;
        let goal = whole(&self.want).filter(|_| self.want.chars().all(char::is_numeric));
        if let (Some(goal), Some(n), Some(step)) = (goal, w.number, w.step.filter(|s| *s != 0)) {
            if (goal - n) % step != 0 {
                return Next::Missing(vec![(goal - (goal - n).rem_euclid(step.abs())).to_string(), (goal + (n - goal).rem_euclid(step.abs())).to_string()]);
            }
            if stuck {
                // it goes no further that way. A wheel that starts over may still have it on the other side
                if self.turned {
                    return Next::Missing(self.near());
                }
                (self.turned, self.side) = (true, -self.side);
            }
            // it can stand in view on the other side, where the wheel starts over
            let seen = w.rows.iter().filter(|r| r.by != 0 && r.text.as_deref().is_some_and(|t| fits(t))).map(|r| r.by).min_by_key(|b| b.abs());
            let straight = ((goal - n) / step).clamp(-ROWS as i64, ROWS as i64) as i32;
            // the other way round it could be passed unseen
            let by = seen.unwrap_or(if self.turned && straight.signum() != self.side { self.side * self.reach(w) } else { straight });
            return self.turn(by, value);
        }
        // words, or numbers of which only one can be read
        if let Some(by) = w.rows.iter().filter(|r| r.by != 0 && r.text.as_deref().is_some_and(|t| fits(t))).map(|r| r.by).min_by_key(|b| b.abs()) {
            return self.turn(by, value);
        }
        let place = [-1, 0, 1].map(|b| if b == 0 { Some(value.clone()) } else { at(w, b).map(str::to_owned) });
        if self.first.as_ref().is_some_and(|f| *f == place) && self.away.abs() > 2 && !stuck {
            // once around
            return Next::Missing(self.near());
        }
        self.first.get_or_insert(place);
        if self.side == 0 {
            self.side = 1;
        }
        // the side may have been chosen only now
        if stuck || w.endless == Some(false) && !w.rows.iter().any(|r| r.by.signum() == self.side) {
            if self.turned {
                return Next::Missing(self.near());
            }
            (self.turned, self.side) = (true, -self.side);
        }
        self.turn(self.side * self.reach(w), value)
    }

    /// So far that the last row that was read comes back on the other side. Where fewer can be read there, not as far: rows that
    /// something hides would go by unseen. At an end there are none, and that hides nothing.
    fn reach(&self, w: &Wheel) -> i32 {
        let read = |side: i32| w.rows.iter().filter(|r| r.by.signum() == side && r.text.is_some()).map(|r| r.by.abs()).max().unwrap_or(0);
        let on = read(self.side);
        let back = if w.endless == Some(false) { on } else { read(-self.side).min(on) };
        (on + back).max(1)
    }

    fn turn(&mut self, by: i32, value: String) -> Next {
        self.from = Some(value);
        (self.asked, self.side) = (by, by.signum());
        Next::Turn(by)
    }

    /// What of that was really done.
    fn went(&mut self, by: i32) {
        self.asked = by;
        self.away += by;
    }

    fn near(&self) -> Vec<String> {
        let mut v: Vec<(f32, &String)> = self.seen.iter().map(|s| (vision::similarity(s, &self.want), s)).collect();
        v.sort_by(|a, b| b.0.total_cmp(&a.0));
        v.into_iter().take(5).map(|x| x.1.clone()).collect()
    }
}

/// How many rows the wheel went on from `a` to `b`, told by the rows in both. None: too little to tell, or it's not clear.
fn turned(a: &Wheel, b: &Wheel) -> Option<i32> {
    if let (Some(x), Some(y), Some(s)) = (a.number, b.number, a.step.filter(|s| *s != 0 && b.step == Some(*s)))
        && a.endless != Some(true) && b.endless != Some(true)
    {
        return ((y - x) % s == 0).then(|| ((y - x) / s) as i32);
    }
    let all = |w: &Wheel| w.rows.iter().filter_map(|r| Some((r.by, if r.by == 0 { w.value.clone() } else { r.text.clone() }?))).collect::<Vec<_>>();
    let (a, b) = (all(a), all(b));
    let mut fits: Vec<i32> = Vec::new();
    for n in -8..=8 {
        let pairs: Vec<bool> = a.iter().filter_map(|(by, t)| b.iter().find(|(c, _)| *c == by - n).map(|(_, u)| t == u)).collect();
        // one row in both is enough only if its text stands nowhere else
        let alone = a.iter().any(|(by, t)| b.iter().any(|(c, u)| *c == by - n && t == u) && a.iter().filter(|x| x.1 == *t).count() == 1 && b.iter().filter(|x| x.1 == *t).count() == 1);
        if !pairs.is_empty() && pairs.iter().all(|p| *p) && (pairs.len() > 1 || alone) {
            fits.push(n);
        }
    }
    if let [n] = fits[..] { Some(n) } else { None }
}

fn said(p: &Picker) -> String {
    p.wheels.iter().map(|w| if w.sure < SURE && w.value.is_some() { format!("{} (not read whole)", w.value.as_deref().unwrap_or_default()) } else { w.value.clone().unwrap_or("?".into()) }).collect::<Vec<_>>().join(" ")
}

/// Which other wheels show another value now.
fn others(a: &Picker, b: &Picker) -> Vec<String> {
    if a.wheels.len() != b.wheels.len() {
        return Vec::new();
    }
    a.wheels.iter().zip(&b.wheels).enumerate().filter(|(i, _)| *i != b.at).filter_map(|(_, (x, y))| Some((x.value.as_ref()?, y.value.as_ref()?))).filter(|(x, y)| x != y).map(|(x, y)| format!("'{x}' to '{y}'")).collect()
}

impl Exec<'_> {
    pub(super) fn pick(&mut self, target: &Target, value: Option<&str>, by: Option<i32>, most: Duration) -> Result<()> {
        if value.is_some_and(|v| v.trim().is_empty()) || by.is_some_and(|n| n == 0 || n.abs() > ROWS) {
            return Err(Error::new(Code::BadRequest, format!("`value` is empty, or `by` is not 1 to {ROWS} rows either way")));
        }
        self.fine_enough()?;
        let s = self.locate(target, most, false)?;
        self.bare_place(s)?;
        (self.wheel_looks, self.wheel_turned) = (None, false);
        let (first, at) = self.bare_wheels(s)?;
        match (value, by) {
            (Some(v), None) if is_words(&first.wheels[first.at]) => self.pick_word(v, first, at),
            (Some(v), None) => self.pick_value(v, first, at),
            (None, Some(n)) => self.pick_rows(n, first, at),
            _ => Err(Error::new(Code::BadRequest, "`pick` needs one of `value` and `by`")),
        }
    }

    /// The same as `wheels`, once AssistiveTouch's button is out of the way: over the rows it hides them, and beside them it can
    /// look like a wheel of its own.
    fn bare_wheels(&mut self, s: Spot) -> Result<(Picker, Spot)> {
        let seen = self.wheels(s);
        let hidden = match &seen {
            Ok((p, _)) => p.wheels[p.at].value.is_none() || blind(&p.wheels[p.at]),
            Err(e) => e.code == Code::TargetNotFound,
        };
        if !hidden {
            return seen;
        }
        let pt = vision::point_scale(s.size.0, s.size.1);
        // over another wheel it breaks the edges of the bar that all of them share, and then none is seen
        let wide = if seen.is_err() { s.size.0 as f32 } else { 40.0 * pt };
        let near = Rect::new(s.p.0 - wide, s.p.1 - 90.0 * pt, 2.0 * wide, 180.0 * pt);
        let f = self.now()?;
        let Some((b, _)) = self.find_button(&f)?.filter(|(b, _)| !near.intersect(b).is_empty()) else { return seen };
        if !self.clear_button(Spot { p: b.center(), size: s.size })? {
            return seen;
        }
        self.park_aside(s)?;
        self.notes.push("AssistiveTouch's floating button lay over the wheel and was moved aside".into());
        // that it is gone is no change that anybody else made
        self.wheel_looks = None;
        self.wheels(s).map_err(|e| if e.code == Code::TargetNotFound { refused("Not a wheel as far as this picture tells. AssistiveTouch's floating button was moved aside, nothing else was touched. Give `at` in the middle of the wheel's column".into()) } else { e })
    }

    /// The picker at a place, and the place in the middle of that wheel.
    fn wheels(&mut self, s: Spot) -> Result<(Picker, Spot)> {
        let f = self.now()?;
        let lines = self.lines(&f)?;
        // of an open Spotlight nothing may be read beyond `lines`
        let whole = matches!(self.spotlight_part(&f)?, Part::All);
        let t = Instant::now();
        let u = self.u;
        let again = |v: &[Rect]| if whole { u.reader().read_each(&f.planes(), v).unwrap_or_default() } else { Vec::new() };
        let r = vision::picker_again(&f.planes(), &lines, s.p, &again);
        self.clock.vision += t.elapsed();
        let p = r.map_err(|why| self.no_wheel(why))?;
        let at = (p.wheels[p.at].bounds.center().0, p.band.center().1);
        let size = size_of(&f);
        let first = self.wheel_looks.take().map_or_else(|| f.clone(), |l| l.0);
        self.wheel_looks = Some((first, f));
        Ok((p, Spot { p: at, size }))
    }

    /// The same after an input. One look can meet the wheel or something over it still moving, or hanging between two rows.
    fn wheels_after(&mut self, s: Spot) -> Result<Picker> {
        let end = Instant::now() + HANGS;
        loop {
            match self.wheels(s) {
                Err(e) if e.code == Code::NotConfirmed && Instant::now() < end => {
                    self.wait(self.pace.launch)?;
                    // on its way it would show rows that it doesn't stop at
                    self.settle()?;
                }
                r => return Ok(r?.0),
            }
        }
    }

    fn no_wheel(&self, why: &str) -> Error {
        if self.wheel_turned {
            return unproven(format!("The wheel was turned and can't be read any more ({why}). Look before you do anything"));
        }
        Error::new(Code::TargetNotFound, format!("Not a wheel as far as this picture tells ({why}), so nothing was touched. A day in a calendar is a `tap`; give `at` in the middle of the wheel's column"))
    }

    /// One stroke. Gives how far it was sent, the picker after it, and where its wheel is.
    fn turn(&mut self, p: &Picker, s: Spot, rows: i32, most: u32) -> Result<(i32, Picker)> {
        let pt = vision::point_scale(s.size.0, s.size.1);
        // from the row beside the middle that leaves more room. Should the stroke get lost and arrive as a tap, it turns the wheel by
        // one; in the middle it could open the number pad
        let from = Spot { p: (s.p.0, s.p.1 + p.travel * rows.signum() as f32), ..s };
        let to = Spot { p: (from.p.0, (from.p.1 - p.travel * rows as f32).clamp(0.0, s.size.1 as f32 - 1.0)), ..from };
        let was = self.reconnected;
        self.reach(&[from.point(), to.point()], s.size)?;
        if self.reconnected != was {
            // the pointer was moved about until it showed, and may lie on the wheel
            self.park_aside(s)?;
            if self.wheels(s)?.0.wheels[p.at].value != p.wheels[p.at].value {
                return Err(stale());
            }
        }
        let (row, mut n) = ((p.travel / pt) as f64, 0);
        let fresh;
        let p = if self.clear_button(from)? {
            // without the button more of the wheels can be told apart than before
            self.park_aside(s)?;
            self.wheel_looks = None;
            fresh = self.wheels(s)?.0;
            if fresh.wheels[fresh.at].value != p.wheels[p.at].value {
                return Err(if self.wheel_turned { unproven(format!("The wheel is moving, and not by us. Wheels: {}", said(&fresh))) } else { stale() });
            }
            &fresh
        } else {
            p
        };
        let home = self.home_again();
        self.finger_from(from.point(), from.size)?;
        self.app_still_shows()?;
        // what `expect` has to read is read before the last look, or what comes meanwhile gets the finger
        self.look_first()?;
        // the pointer goes there first: what comes while it is on its way is seen before it presses
        self.basis = None;
        self.aim(from)?;
        self.nothing_over(p, s, from.p, to.p.1)?;
        self.path.go(from.p);
        self.path.go((from.p.0, from.p.1 - p.travel * rows as f32));
        let at = from.point();
        self.may_open = home;
        self.input(true, |h| {
            n = h.rows(at, row, rows, most)?;
            Ok(())
        })?;
        self.wheel_turned = true;
        self.may_open = false;
        self.park_aside(s)?;
        self.still_readable()?;
        let now = self.wheels_after(s)?;
        if (now.band.center().1 - p.band.center().1).abs() > 0.4 * p.travel || now.wheels.len() != p.wheels.len() {
            return Err(unproven("The page itself moved, not only the wheel. Look before you do anything".into()));
        }
        Ok((n, now))
    }

    /// On the newest picture the wheel is as it was read, and nothing lies over it or came in the way of the finger: a stroke that
    /// begins on a notification opens it or sends it away. It is waited for, as most go by themselves.
    fn nothing_over(&mut self, p: &Picker, s: Spot, from: (f32, f32), to: f32) -> Result<()> {
        let (w, h) = (s.size.0 as f32, s.size.1 as f32);
        let pt = vision::point_scale(s.size.0, s.size.1);
        let (me, r) = (&p.wheels[p.at], FINGER * pt);
        let (top, bottom) = (from.1.min(to) - r, from.1.max(to) + r);
        let way = Rect::new(from.0 - r, top, 2.0 * r, bottom - top);
        let wheel = Rect::new(me.bounds.x.min(from.0 - r), p.band.center().1 - 2.5 * p.travel, me.bounds.w.max(2.0 * r), 5.0 * p.travel);
        // a caret, a clock or a label that tells the value may change beside the wheel
        let own = Rect::new(p.band.x, p.band.center().1 - 4.0 * p.travel, p.band.w, 8.0 * p.travel);
        let large = |r: &Rect| r.w > 120.0 * pt && r.h > 40.0 * pt && (r.y < own.y || r.bottom() > own.bottom() || r.x < own.x - 8.0 || r.right() > own.right() + 8.0);
        let end = Instant::now() + GOES;
        loop {
            let f = self.now()?;
            if size_of(&f) != s.size {
                return Err(if self.wheel_turned { unproven("The app turned, and nothing more was sent. Look before you do anything".into()) } else { stale() });
            }
            let Some((first, last)) = self.wheel_looks.clone() else { return Ok(()) };
            let v = crate::motion::changes(Thumb::of(&*last), &*f, &self.path);
            let came = v.as_ref().is_none_or(|v| v.iter().any(|r| large(r) && !(r.intersect(&way).is_empty() && r.intersect(&wheel).is_empty())));
            let moved = came || v.is_some_and(|v| v.iter().any(|r| !r.intersect(&wheel).is_empty()));
            // it can have come before the last look, too
            let mut over = came || crate::banner::on_the_way(from.0, top, &f, &first, &self.path);
            if !over && crate::banner::in_zone(from.1, w, h) && self.known.is_some() {
                over = self.u.arrived().is_none_or(|a| a.ago.is_some_and(|t| t < GOES));
            }
            if !moved && !over {
                return Ok(());
            }
            if Instant::now() >= end {
                let what = if self.wheel_turned { format!("The wheel was turned before, and nothing more was sent. It stood at {}", said(p)) } else { "The wheel was not touched".into() };
                return Err(Error::new(Code::Interrupted, format!("Something lies over the wheel or in the way of the finger, such as a notification, and did not go within {} s. {what}. Look before you go on", GOES.as_secs())));
            }
            self.pump(Duration::from_millis(50))?;
            if moved && !over {
                // read again; as long as that isn't possible the picture from before stays the measure
                if let Ok((now, _)) = self.wheels(s)
                    && (now.wheels.len() != p.wheels.len() || now.wheels[now.at].value != me.value)
                {
                    return Err(if self.wheel_turned { unproven(format!("The wheel is moving, and not by us. Wheels: {}", said(&now))) } else { stale() });
                }
            }
        }
    }

    /// The wheel still shows the same a while after it came to rest.
    fn wheel_stays(&mut self, p: Picker, s: Spot) -> Result<std::result::Result<Picker, Picker>> {
        self.wait(WATCH)?;
        self.settle()?;
        let now = self.wheels_after(s)?;
        let (was, is) = (&p.wheels[p.at], &now.wheels[now.at]);
        if was.value == is.value && is.sure < SURE && was.sure >= SURE {
            // the same words, and this time something beside them that wasn't read
            return Err(self.unread(&now));
        }
        // reading takes a moment, and what is told has to stand there after it, too
        self.pump(self.pace.two_frames)?;
        let g = self.now()?;
        let row = Rect::new(is.bounds.x, now.band.y, is.bounds.w, now.band.h);
        if self.wheel_looks.as_ref().is_some_and(|(_, f)| f.id() != g.id() && crate::motion::differs_in(Thumb::of(&**f), &*g, row, &self.path)) {
            return Err(unproven("The wheel is moving, and not by us: it went on while it was read. Look before you do anything".into()));
        }
        Ok(if was.value == is.value { Ok(now) } else { Err(now) })
    }

    /// Nothing was turned. The user's finger may be on it, or it may only pass there.
    fn stood(&mut self, want: &str, p: Picker, s: Spot) -> Result<()> {
        match self.wheel_stays(p, s)? {
            Ok(now) => self.notes.push(format!("The wheel stood at '{want}' already. Wheels: {}", said(&now))),
            Err(now) => return Err(unproven(format!("The wheel is moving, and not by us. Wheels: {}", said(&now)))),
        }
        Ok(())
    }

    fn pick_value(&mut self, want: &str, first: Picker, s: Spot) -> Result<()> {
        let (mut search, mut p, start) = (Search::new(want), first.clone(), Instant::now());
        let mut dark = 0;
        for stroke in 0.. {
            self.may_go_on()?;
            let next = search.next(&p.wheels[p.at]);
            // what is in view already can be turned to
            if !self.wheel_turned && matches!(next, Next::Turn(_)) && blind(&p.wheels[p.at]) && !p.wheels[p.at].rows.iter().any(|r| r.text.as_deref().is_some_and(|t| same(want, t))) {
                return Err(refused(format!("Right above or below the middle of this wheel nothing can be read, as when something lies over it, so '{want}' could go by unseen. The wheel was not touched. Move what lies there, or turn it with `by`")));
            }
            let by = match next {
                Next::There if stroke == 0 => return self.stood(want, p, s),
                Next::There => {
                    let now = match self.wheel_stays(p, s)? {
                        Ok(now) => now,
                        Err(now) => return Err(refused(format!("The wheel went back by itself, so '{want}' can't be chosen here now. Wheels: {}{}", said(&now), changed(&first, &now)))),
                    };
                    self.notes.push(format!("Wheels: {}{}", said(&now), changed(&first, &now)));
                    return Ok(());
                }
                Next::Turn(by) => by,
                Next::Missing(near) => {
                    let e = if self.wheel_turned { refused(format!("'{want}' is not on this wheel. It stands at another value now: {}", said(&p))) } else { refused(format!("'{want}' is not on this wheel, and it was not touched")) };
                    return Err(e.closest(near));
                }
                Next::Twins(rows) => {
                    let touched = if self.wheel_turned { format!("The wheel was turned and stands at another value now: {}", said(&p)) } else { "The wheel was not touched".into() };
                    return Err(refused(format!("'{want}' fits several rows of this wheel. Give the whole row as `value`. {touched}")).closest(rows));
                }
                Next::Back => return Err(refused(format!("{}. Wheels: {}{}", again(p.wheels[p.at].value.as_deref(), want), said(&p), changed(&first, &p)))),
                Next::Dark => {
                    dark += 1;
                    // a highlight or our own pointer can lie over the row
                    if dark < 3 {
                        self.wait(self.pace.launch)?;
                        p = self.wheels(s)?.0;
                        continue;
                    }
                    return Err(self.unread(&p));
                }
            };
            if stroke >= STROKES || start.elapsed() > MOST {
                return Err(unproven(format!("'{want}' did not come within {STROKES} strokes. Wheels: {}", said(&p))));
            }
            let before = p.wheels[p.at].clone();
            let (n, now) = self.turn(&p, s, by, STROKE)?;
            search.went(n);
            if turned(&before, &now.wheels[now.at]) == Some(n) {
                self.u.note_mouse(Mouse::Taken);
            }
            p = now;
        }
        unreachable!("the strokes are counted")
    }

    /// Where the rows of the wheel at hand pass: between the wheels beside it.
    fn lane(p: &Picker) -> Lane {
        let me = p.wheels[p.at].bounds;
        let left = p.wheels.iter().map(|w| w.bounds).filter(|b| b.right() < me.center().0).map(|b| (b.right() + me.x) / 2.0).fold(p.band.x, f32::max);
        let right = p.wheels.iter().map(|w| w.bounds).filter(|b| b.x > me.center().0).map(|b| (b.x + me.right()) / 2.0).fold(p.band.right(), f32::min);
        Lane { x: (left, right), mid: p.band.center().1, travel: p.travel, turn: p.turn }
    }

    fn pick_word(&mut self, want: &str, first: Picker, s: Spot) -> Result<()> {
        let (mut hunt, mut p, start, mut dark, mut turned) = (Hunt::new(want), first.clone(), Instant::now(), 0, false);
        loop {
            self.may_go_on()?;
            let by = match hunt.next(&p.wheels[p.at]) {
                Step::There if !turned => return self.stood(want, p, s),
                Step::There => {
                    let now = match self.wheel_stays(p, s)? {
                        Ok(now) => now,
                        Err(now) => return Err(refused(format!("The wheel went back by itself, so '{want}' can't be chosen here now. Wheels: {}{}", said(&now), changed(&first, &now)))),
                    };
                    self.notes.push(format!("Wheels: {}{}", said(&now), changed(&first, &now)));
                    return Ok(());
                }
                Step::Go(by) => by,
                Step::Sweep(side) => side * hunt.stride(),
                Step::Missing { near, sure } => {
                    let at = if self.wheel_turned { format!(". It stands at another value now: {}", said(&p)) } else { ". The wheel was not touched".into() };
                    let e = if sure { refused(format!("'{want}' is not on this wheel{at}")) } else { unproven(format!("'{want}' was not seen on this wheel, but some of its rows went by unread{at}")) };
                    return Err(e.closest(near));
                }
                Step::Back => return Err(refused(format!("{}. Wheels: {}{}", again(p.wheels[p.at].value.as_deref(), want), said(&p), changed(&first, &p)))),
                Step::Dark => {
                    dark += 1;
                    // a highlight or our own pointer can lie over the row
                    if dark < 3 {
                        self.wait(self.pace.launch)?;
                        p = self.wheels(s)?.0;
                        continue;
                    }
                    return Err(self.unread(&p));
                }
            };
            dark = 0;
            if start.elapsed() > MOST_WORDS {
                return Err(unproven(format!("'{want}' was not found within {} s. Wheels: {}. The same `pick` again goes on from here", MOST_WORDS.as_secs(), said(&p))));
            }
            // of an open Spotlight nothing may be read beyond what `wheels` reads
            let lane = (!self.u.spotlight.load(Relaxed)).then(|| Self::lane(&p));
            turned = true;
            let (now, looks) = self.watching(lane, |x| x.turn(&p, s, by, SWEEP));
            let (_, now) = now?;
            let (moved, rows) = passed(&p.wheels[p.at], &looks, &now.wheels[now.at], by.signum());
            debug::note("wheel", json!({ "asked": by, "moved": moved, "looks": looks.len(), "read": rows.len() }));
            if moved.is_some_and(|m| m.signum() == by.signum()) {
                self.u.note_mouse(Mouse::Taken);
            }
            hunt.went(moved, rows);
            p = now;
        }
    }

    /// The row in the middle doesn't tell which value it is.
    fn unread(&self, p: &Picker) -> Error {
        let why = match &p.wheels[p.at].value {
            Some(v) => format!("The middle of the wheel reads '{v}', but more is written there that can't be read, so it can be another value. Look at the image"),
            None => "The value in the middle of the wheel can't be read. Turn it with `by` and look".into(),
        };
        if self.wheel_turned { unproven(why) } else { refused(format!("{why}. The wheel was not touched")) }
    }

    fn pick_rows(&mut self, rows: i32, first: Picker, s: Spot) -> Result<()> {
        let (mut left, mut p) = (rows, first.clone());
        for _ in 0..ROWS {
            self.may_go_on()?;
            // no further than rows that show before and after
            let w = &p.wheels[p.at];
            let seen = w.rows.iter().filter(|r| r.by.signum() == left.signum()).map(|r| r.by.abs()).max().unwrap_or(1).max(1);
            let (_, now) = self.turn(&p, s, left.signum() * left.abs().min(seen), STROKE)?;
            let Some(n) = turned(w, &now.wheels[now.at]) else {
                return Err(unproven(format!("The wheel was turned, but its rows can't be read, so how far is not known. {} of {rows} rows are certain. Look", rows - left)));
            };
            if n == 0 {
                return Err(refused(format!("The wheel is at its end after {} of {rows} rows. Wheels: {}", rows - left, said(&now))));
            }
            self.u.note_mouse(Mouse::Taken);
            (left, p) = (left - n, now);
            if left == 0 {
                break;
            }
        }
        if left != 0 {
            return Err(unproven(format!("The wheel was turned {} of {rows} rows and did not get further. Wheels: {}. Look", rows - left, said(&p))));
        }
        match self.wheel_stays(p, s)? {
            Ok(now) => self.notes.push(format!("Wheels: {}{}", said(&now), changed(&first, &now))),
            Err(now) => return Err(refused(format!("The wheel went back by itself. Wheels: {}", said(&now)))),
        }
        Ok(())
    }
}

/// Two strokes in a row, and the same value as before. A phone that takes no finger looks the same as a wheel that springs back.
fn again(value: Option<&str>, want: &str) -> String {
    format!("The wheel stood at '{}' again after two strokes: it did not turn, or went back by itself, so '{want}' can't be chosen here now", value.unwrap_or("?"))
}

fn changed(a: &Picker, b: &Picker) -> String {
    let v = others(a, b);
    if v.is_empty() { String::new() } else { format!(". Changed by itself: {}", v.join(", ")) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vision::WheelRow;

    #[test]
    fn a_wheel_that_stands_where_it_was_is_not_said_to_have_gone_back() {
        let t = again(Some("21"), "28");
        assert!(t.contains("'21'") && t.contains("'28'") && t.contains("did not turn, or went back"), "{t}");
    }

    /// What shows of a wheel of these values: `reach` rows on either side, read as far as `clear`.
    fn wheel(all: &[&str], at: i32, endless: bool, reach: i32, clear: i32) -> Wheel {
        let n = all.len() as i32;
        let get = |i: i32| if endless { Some(all[i.rem_euclid(n) as usize]) } else { all.get(usize::try_from(i).ok()?).copied() };
        let rows = (-reach..=reach).filter_map(|by| Some(WheelRow { by, bounds: Rect::default(), text: Some(get(at + by)?).filter(|_| by.abs() <= clear).map(Into::into) })).collect::<Vec<_>>();
        let num = |by| get(at + by).and_then(whole);
        // as `vision` tells it, from three numbers in a row: "1 min", "5 min", "15 min" have none
        let steps: Vec<i64> = [(-2, -1), (-1, 0), (0, 1), (1, 2)].iter().filter_map(|(a, b)| Some(num(*b)? - num(*a)?)).collect();
        let step = steps.iter().copied().filter(|s| steps.iter().filter(|t| *t == s).count() > 1).min_by_key(|s| s.abs());
        let end = !endless && (at < reach || at + reach >= n);
        Wheel { bounds: Rect::default(), rows, value: get(at).map(Into::into), number: num(0), step, endless: if end { Some(false) } else { None }, sure: 0.9, why: "" }
    }

    /// Plays a search to its end. Gives the last answer, the row it stands at, and the strokes.
    fn play(all: &[&str], start: i32, endless: bool, want: &str) -> (Next, i32, u32) {
        let (mut s, mut at, n) = (Search::new(want), start, all.len() as i32);
        for stroke in 0..200 {
            match s.next(&wheel(all, at, endless, 3, 2)) {
                Next::Turn(by) => {
                    let by = by.clamp(-(STROKE as i32), STROKE as i32);
                    s.went(by);
                    at = if endless { (at + by).rem_euclid(n) } else { (at + by).clamp(0, n - 1) };
                }
                end => return (end, at, stroke),
            }
        }
        panic!("no end: {want}")
    }

    fn text(v: impl IntoIterator<Item = i64>, pad: usize) -> Vec<String> {
        v.into_iter().map(|n| format!("{n:0pad$}")).collect()
    }

    #[test]
    fn every_value_is_found_from_every_start() {
        let minutes = text(0..60, 2);
        let fives = text((0..60).step_by(5), 2);
        let years = text((1950..=2050).rev(), 4);
        let hours: Vec<String> = [12].into_iter().chain(1..12).map(|h: i64| h.to_string()).collect();
        let words = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"].map(String::from).to_vec();
        for (all, endless) in [(&minutes, true), (&minutes, false), (&fives, true), (&years, false), (&hours, true), (&hours, false), (&words, true), (&words, false)] {
            let v: Vec<&str> = all.iter().map(|s| s.as_str()).collect();
            for start in (0..v.len()).step_by(v.len() / 6) {
                for want in 0..v.len() {
                    let (end, at, strokes) = play(&v, start as i32, endless, v[want]);
                    assert_eq!((end, at as usize), (Next::There, want), "{endless} {} from {}", v[want], v[start]);
                    assert!(strokes <= STROKES, "{} from {}: {strokes}", v[want], v[start]);
                }
            }
        }
    }

    #[test]
    fn what_is_not_there_ends_and_never_loops() {
        let fives = text((0..60).step_by(5), 2);
        let v: Vec<&str> = fives.iter().map(|s| s.as_str()).collect();
        assert_eq!(play(&v, 3, true, "7"), (Next::Missing(vec!["5".into(), "10".into()]), 3, 0));
        let days = text(1..=30, 0);
        let v: Vec<&str> = days.iter().map(|s| s.as_str()).collect();
        assert!(matches!(play(&v, 3, false, "31").0, Next::Missing(_)));
        let months = ["Januar", "Februar", "März", "April", "Mai", "Juni", "Juli", "August"];
        for endless in [true, false] {
            let (end, _, strokes) = play(&months, 2, endless, "June");
            let Next::Missing(near) = end else { panic!("{end:?}") };
            assert!(near.contains(&"Juni".into()) && strokes < 8, "{near:?} {strokes}");
        }
        assert!(matches!(play(&["AM", "PM"], 0, false, "Noon").0, Next::Missing(_)));
    }

    /// AssistiveTouch's button over the rows above the middle, or below it. From 41 in strokes of four, 44 went by unseen.
    #[test]
    fn what_goes_by_on_a_hidden_side_is_not_passed() {
        let minutes = text(0..60, 2);
        let v: Vec<&str> = minutes.iter().map(|s| s.as_str()).collect();
        for hidden in [-1, 1] {
            let show = |at: i32| {
                let mut w = wheel(&v, at, true, 3, 2);
                w.rows.retain(|r| r.by.signum() != hidden);
                w.step = None;
                w
            };
            assert!(blind(&show(41)) && !blind(&wheel(&v, 41, true, 3, 2)));
            for want in 42..=52 {
                let (mut s, mut at) = (Search::new(v[want]), 41);
                let end = (0..20).find_map(|_| match s.next(&show(at)) {
                    Next::Turn(by) => {
                        s.went(by);
                        at += by;
                        None
                    }
                    end => Some(end),
                });
                assert_eq!((end, at as usize), (Some(Next::There), want), "hidden {hidden}");
            }
        }
        // an end isn't hidden, on either side
        let ends = |at| wheel(&["AM", "PM"], at, false, 3, 2);
        assert!(!blind(&ends(0)) && !blind(&ends(1)));
    }

    #[test]
    fn a_stroke_that_got_lost_is_no_end() {
        let minutes = text(0..60, 2);
        let v: Vec<&str> = minutes.iter().map(|s| s.as_str()).collect();
        for lost in 0..4 {
            let (mut s, mut at) = (Search::new("52"), 10);
            for stroke in 0..20 {
                match s.next(&wheel(&v, at, true, 3, 2)) {
                    Next::Turn(by) => {
                        s.went(by.clamp(-10, 10));
                        at += if stroke == lost { 0 } else { by.clamp(-10, 10) };
                    }
                    end => {
                        assert_eq!((end, at), (Next::There, 52), "{lost}");
                        break;
                    }
                }
            }
        }
    }

    /// A day outside the limits: it rests there and goes back before anybody looks.
    #[test]
    fn a_wheel_that_goes_back_is_not_searched_the_other_way() {
        let days = text(1..=31, 0);
        let v: Vec<&str> = days.iter().map(|s| s.as_str()).collect();
        let (mut s, mut at) = (Search::new("28"), 10);
        for _ in 0..9 {
            match s.next(&wheel(&v, at, false, 3, 2)) {
                Next::Turn(by) => {
                    assert!(by > 0, "{at}: {by}");
                    s.went(by.min(10));
                    at = (at + by.min(10)).min(20);
                }
                end => return assert_eq!((end, at), (Next::Back, 20)),
            }
        }
        panic!("no end");
    }

    #[test]
    fn a_number_that_fits_two_rows_is_asked_back() {
        let times = ["1 min", "5 min", "15 min", "1 hour"];
        for start in 0..4 {
            for (i, want) in times.iter().enumerate() {
                let (end, at, _) = play(&times, start, false, want);
                assert_eq!((end, at as usize), (Next::There, i), "{want} from {start}");
            }
            assert_eq!(play(&times, start, false, "5").0, Next::There, "only one fits");
        }
        // both are in view
        for start in 1..3 {
            let (end, ..) = play(&times, start, false, "1");
            let mut rows = match end {
                Next::Twins(rows) => rows,
                e => panic!("from {start}: {e:?}"),
            };
            rows.sort();
            assert_eq!(rows, ["1 hour", "1 min"]);
        }
        let amps = ["1 mA", "5 mA", "1 MA", "5 MA"];
        for start in 1..3 {
            for (i, want) in amps.iter().enumerate() {
                assert_eq!(play(&amps, start, false, want).1 as usize, i, "{want} from {start}");
            }
        }
    }

    #[test]
    fn close_words_are_other_values() {
        assert!(same("juli", "Juli") && !same("Juli", "Juni") && !same("May", "Mayor"));
        assert!(same("5", "05") && same("05", "5") && same("7", "٧") && same("3", "3 min") && !same("3", "30") && !same("3 min", "3 hours"));
        assert!(same("Wed 6 Jan", "Wed 6 Jan") && !same("6", "Wed 6 Jan"));
        assert_eq!((whole("14日"), whole("3:15"), whole("0"), whole("x1")), (Some(14), None, Some(0), None));
    }

    #[test]
    fn a_wheel_that_can_not_be_read_is_not_turned() {
        let mut w = wheel(&["a", "b", "c"], 1, false, 1, 1);
        w.value = None;
        assert_eq!(Search::new("c").next(&w), Next::Dark);
    }

    #[test]
    fn a_value_that_was_not_read_whole_is_never_the_one() {
        let mut w = wheel(&["Fig 4", "Tangerine", "Plum 3"], 1, false, 1, 1);
        w.sure = 0.5;
        assert_eq!((Search::new("Tangerine").next(&w), Search::new("Tangerine 5").next(&w)), (Next::Dark, Next::Dark));
        // and it is passed on the way to another one
        assert_eq!(Search::new("Plum 3").next(&w), Next::Turn(1));
    }

    #[test]
    fn rows_are_counted_by_what_stays_in_view() {
        let all = ["ash", "beech", "cedar", "date", "elm", "fig", "gum", "holly"];
        let at = |i, endless| wheel(&all, i, endless, 2, 2);
        for n in -2..=2 {
            assert_eq!(turned(&at(3, false), &at(3 + n, false)), Some(n), "{n}");
            assert_eq!(turned(&at(0, true), &at((n + 8) % 8, true)), Some(n), "{n}");
        }
        assert_eq!(turned(&at(0, false), &at(7, false)), None, "nothing in both");
        let mute = |i| wheel(&all, i, false, 2, -1);
        let (mut a, mut b) = (mute(3), mute(4));
        (a.value, b.value) = (None, None);
        assert_eq!(turned(&a, &b), None);
        // every other row the same: it could have gone on by any even number
        let twice = ["on", "off", "on", "off", "on", "off", "on", "off"];
        assert_eq!(turned(&wheel(&twice, 3, false, 2, 2), &wheel(&twice, 5, false, 2, 2)), None);
    }
}
