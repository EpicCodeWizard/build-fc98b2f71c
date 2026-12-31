//! Drags: by a path, after a tap, or with something picked up. And what all controls that a finger moves share.

use super::*;
use phone::{Carried, Grip, Hold, Seen};

/// For something to be seen to lift, or for a menu to come.
pub(super) const LIFT_MOST: Duration = Duration::from_millis(1500);
/// Held so long, an icon or a row comes off.
const LIFTS: Duration = Duration::from_millis(400);
/// Between a tap and the drag that follows it, the finger down.
const AFTER_TAP: Duration = Duration::from_millis(100);
/// As far as a finger can go, in points, and still rest for iOS.
const RESTS: f64 = 10.0;
/// At the end of a drag, so that things drop there and don't fly on.
const DROPS: Duration = Duration::from_millis(150);
/// Over the goal, until the others have made room.
const ROOM: Duration = Duration::from_millis(500);
/// A refused order springs back after a while.
const WATCH: Duration = Duration::from_millis(700);
/// What lights up under a finger does so within this time. What changes later is the thing lifting off: iOS takes half a second.
const LIT: Duration = Duration::from_millis(350);

/// Sent, and nothing proves that it worked.
pub(super) fn unproven(why: String) -> Error {
    Error::new(Code::NotConfirmed, why)
}

/// It didn't work, and the same again won't either.
pub(super) fn refused(why: String) -> Error {
    Error { retryable: false, ..Error::new(Code::TargetNotFound, why) }
}

/// Refused before a finger came down.
pub(super) fn nothing(why: String) -> Error {
    refused(format!("{why}. Nothing was touched"))
}

/// Fields of a drag beyond its two ends.
pub(super) struct Way<'a> {
    pub hold: Duration,
    pub took: Option<Duration>,
    pub via: &'a [[f32; 2]],
    pub lift: bool,
    pub after_tap: bool,
    /// It may end where a row carries out what lies behind it.
    pub confirm: bool,
}

/// How long a drag that eases in along `way` takes until it is away from where it began: iOS measures no detours.
fn starts_after(way: &[Point], size: (u32, u32), took: Duration) -> Duration {
    let pt = vision::point_scale(size.0, size.1) as f64;
    let p: Vec<(f64, f64)> = way.iter().map(|p| (p.0 * size.0 as f64 / pt, p.1 * size.1 as f64 / pt)).collect();
    let (mut long, mut near) = (0.0, None);
    for w in p.windows(2) {
        let (dx, dy) = (w[1].0 - w[0].0, w[1].1 - w[0].1);
        let far = dx.hypot(dy);
        // in steps of a point
        let n = far.ceil().max(1.0) as usize;
        let away = |k: &usize| (w[0].0 + dx * *k as f64 / n as f64 - p[0].0).hypot(w[0].1 + dy * *k as f64 / n as f64 - p[0].1) >= RESTS;
        near = near.or_else(|| (0..=n).find(away).map(|k| long + far * k as f64 / n as f64));
        long += far;
    }
    let Some(near) = near else { return took + DROPS };
    let (mut a, mut b) = (0.0, 1.0);
    for _ in 0..30 {
        let m = (a + b) / 2.0;
        if long * input::path::eased((m * 1e6) as usize, 1_000_000, false) < near { a = m } else { b = m }
    }
    took.mul_f64(b)
}

/// Where a drag ends, the picture it was chosen on, and whether it was found there by looking.
pub(super) struct Goal {
    pub at: Spot,
    on: Frame,
    found: bool,
}

/// What a finger that rests on `thing` has brought about, from what changed since it lit up.
fn lifted(changes: &[Rect], thing: Rect, size: (u32, u32), pt: f32) -> Seen {
    let near = thing.grow(24.0 * pt);
    let all: f32 = changes.iter().map(Rect::area).sum();
    // a menu dims or blurs what lies around it
    let on = |r: &Rect| !near.intersect(r).is_empty();
    if all > 0.25 * (size.0 as f32 * size.1 as f32) || changes.iter().any(|r| !on(r) && r.h > 60.0 * pt) {
        return Seen::Menu;
    }
    if changes.iter().any(|r| on(r) && r.w.max(r.h) > 20.0 * pt) { Seen::Lifted } else { Seen::NotYet }
}

impl Exec<'_> {
    /// For an action with more than one input, before each but the first: whether the Home Screen shows by now, where a finger or
    /// the wheel can open Spotlight. A tap by `press_at` is judged by that itself. Looks, so it goes before the pointer is aimed.
    pub(super) fn home_again(&mut self) -> bool {
        // stands for any action that sends something
        self.before_home_input(&Do::Home);
        self.home_icons.is_some()
    }

    /// After an input, before an action reads what came of it. Spotlight shows the user's own things, and must neither be quoted
    /// nor taken for an answer: with nothing to read, a menu would count as gone and its entry as chosen.
    pub(super) fn still_readable(&mut self) -> Result<()> {
        self.may_open = false;
        if self.u.spotlight.load(Relaxed) && !matches!(self.whether_it_opened()?.1, Part::All) {
            return Err(Error::new(Code::ProtectedScreen, HIDDEN));
        }
        Ok(())
    }

    /// Before the first look, if a step before this one left the pointer somewhere.
    pub(super) fn bare_place(&mut self, s: Spot) -> Result<()> {
        if self.touched { self.park_aside(s) } else { self.settle() }
    }

    /// What needs every point of a finger's way is refused where iOS is known to swallow some.
    pub(super) fn fine_enough(&self) -> Result<()> {
        if self.u.mouse() == Mouse::Suspect {
            return Err(Error::new(Code::PhoneNotReady, "The iPhone shortens drags just now, so nothing can be set exactly and nothing was touched. `setup` with `repair` may help"));
        }
        if self.holding {
            return Err(Error::new(Code::BadRequest, "A finger is down since `press`: `release` it first"));
        }
        Ok(())
    }

    /// Presses an aimed pointer and keeps the finger down.
    pub(super) fn take_hold(&mut self, s: Spot, grip: Grip, t: Touch) -> Result<Box<dyn Hold>> {
        let mut got = None;
        self.finger_from(s.point(), s.size)?;
        self.to_place(s, false, t, |h, p| {
            got = Some(h.hold(p, grip)?);
            Ok(())
        })?;
        // whatever moves is the answer
        self.cause = Cause::Text;
        got.ok_or_else(|| Error::new(Code::Internal, "The finger did not come down"))
    }

    /// Moves a finger that is down, and gives the picture once things are where it took them.
    pub(super) fn guided<R>(&mut self, h: &mut Box<dyn Hold>, go: impl FnOnce(&mut dyn Hold) -> Result<R>) -> Result<(Frame, R)> {
        self.check()?;
        let t = Instant::now();
        self.u.presses.fetch_add(1, SeqCst);
        let r = go(&mut **h);
        self.clock.input += self.core.trace.since(Stage::Input, t);
        self.u.note_input();
        let r = r.map_err(|e| self.blame(e))?;
        if let Some(f) = self.u.eyes.latest().or_else(|| self.last.clone()) {
            (self.acted, self.cause) = (Some((f, Instant::now())), Cause::Text);
        }
        self.settle()?;
        Ok((self.now()?, r))
    }

    /// The pointer leaves what it moved, as nothing can be read under it, and the screen comes to rest.
    pub(super) fn park_aside(&mut self, s: Spot) -> Result<()> {
        self.settle()?;
        let (w, h) = (s.size.0 as f32, s.size.1 as f32);
        let aside = Spot { p: (w * 0.985, if s.p.1 > h * 0.5 { h * 0.35 } else { h * 0.65 }), size: s.size };
        self.basis = None;
        self.aim(aside)?;
        self.settle()
    }

    pub(super) fn drag(&mut self, from: &Target, to: &Target, w: Way, find: Duration) -> Result<()> {
        if w.lift && (w.after_tap || !w.via.is_empty()) || w.after_tap && !w.hold.is_zero() {
            return Err(Error::new(Code::BadRequest, "`lift` goes without `via` and `after_tap`, and `after_tap` without `hold_ms`"));
        }
        let plain = !w.lift && !w.after_tap && w.via.is_empty();
        if !plain {
            self.fine_enough()?;
        }
        let picked = w.hold >= LIFTS;
        if w.lift {
            // what is held first and then carried pulls nothing down; `carry` looks at the place alone
            self.may_open = false;
        }
        let b = self.locate(to, find, false)?;
        // chosen on the same picture as the ends
        let f = self.now()?;
        let map = self.map(&f);
        let via: Vec<(f32, f32)> = w.via.iter().map(|p| map.native(*p)).collect();
        let (fw, fh) = (b.size.0 as f32, b.size.1 as f32);
        if via.iter().any(|p| !(0.0..fw).contains(&p.0) || !(0.0..fh).contains(&p.1)) {
            return Err(nothing("`via` leaves the picture".into()));
        }
        let first = self.locate(from, find, false)?;
        // while a finger is down nothing can be done about a part that touches don't arrive at
        let ends: Vec<Point> = [first.point()].into_iter().chain(via.iter().map(|p| Spot { p: *p, size: b.size }.point())).chain([b.point()]).collect();
        // before the pointer moves, and again below from where it really begins. What is to be lifted may not lift
        let home = (picked || w.lift) && self.is_home()?;
        let free = w.confirm || home;
        way_safe(&ends, b.size, free)?;
        self.reach(&ends, b.size)?;
        // that can have taken seconds
        let goal = if plain { self.drag_goal(from, to, find)? } else { self.goal(to, find)? };
        let b = goal.at;
        if w.lift {
            return self.carry(from, to, goal, (free, home), find);
        }
        if picked && !home && self.opens_menus(&f, first.p)? {
            // a menu can open under the finger while it rests, and lifting it over an entry takes that, which nobody was asked about
            return Err(Error::new(Code::NotPermitted, "Nothing was touched: outside the Home Screen a finger that rests so long opens menus, and would press what it lifts on. To pick something up and carry it, use `lift: true`; for a menu, `choose`. If this is the Home Screen, send `home` first: it isn't known yet"));
        }
        let through: Vec<Point> = via.iter().map(|p| Spot { p: *p, size: b.size }.point()).chain([b.point()]).collect();
        let from_there = |a: Point| [a].into_iter().chain(through.iter().copied()).collect::<Vec<_>>();
        let first = self.locate(from, find, false)?;
        way_safe(&from_there(first.point()), b.size, free)?;
        // what is picked up comes last: nothing may change between its check and the press
        let a = self.arrive_once(from, find)?;
        self.still_the_goal(&goal)?;
        way_safe(&from_there(a.point()), b.size, free)?;
        for p in via.iter().map(|p| Spot { p: *p, size: a.size }.point()).chain([b.point()]) {
            self.u.beyond(p, b.size)?;
        }
        self.finger_from(a.point(), a.size)?;
        if via.is_empty() && !w.after_tap {
            self.may_open &= b.p.1 - a.p.1 > (b.p.0 - a.p.0).abs();
        }
        self.path.go(a.p);
        self.path.go(b.p);
        let mut way = vec![a.point()];
        way.extend(via.iter().map(|p| Spot { p: *p, size: a.size }.point()));
        way.push(b.point());
        if w.via.is_empty() {
            way = no_tap(a.point(), b.point(), a.size, w.after_tap || self.u.mouse() == Mouse::Taken)?;
        }
        let took = w.took.unwrap_or(Duration::from_millis(if w.after_tap { 500 } else { 400 + 150 * via.len() as u64 }));
        let hold = if w.after_tap { AFTER_TAP } else { w.hold };
        // iOS takes a finger that has hardly moved for one that rests, and a drag starts from a standstill
        if !home && hold + starts_after(&way, a.size, took) > LIFTS && self.opens_menus(&f, a.p)? {
            return Err(Error::new(Code::NotPermitted, "Nothing was touched: outside the Home Screen a finger that starts so slowly opens menus, and would press what it lifts on. Take a shorter `ms` or a longer way, and no `hold_ms`"));
        }
        self.row_ends(a, &from_there(a.point()), free, home)?;
        if w.after_tap {
            // it is a tap there before it is a drag
            self.touch = match self.touch {
                Touch::RowEnd(_, end) => Touch::TapRowEnd(a, end),
                _ => Touch::TapDrag(a),
            };
            // the thing answers to the press before it is moved
            return self.input(true, move |h| h.tap_then_drag(way[0], &way[1..], hold, took));
        }
        self.way = Some(stalled::Moving::new(&way, a.size, hold, took));
        // a short stop at the end, so it drops there and doesn't fly on
        self.input(true, move |h| h.drag(&way, hold, took, DROPS))
    }

    /// A finger that rests there can bring up a menu. The knob of a slider has none, and neither has an app on the Home Screen that is
    /// carried on at once.
    fn opens_menus(&mut self, f: &Frame, p: (f32, f32)) -> Result<bool> {
        if self.u.home_shows(f)? == Some(true) {
            return Ok(false);
        }
        let pt = vision::point_scale(size_of(f).0, size_of(f).1);
        Ok(!self.slider_at(f, p).is_ok_and(|s| s.knob.is_some_and(|k| k.grow(4.0 * pt).contains(p))))
    }

    /// The line whose middle is nearest to a place's, if it lies on it.
    fn line_at(lines: &[TextLine], p: (f32, f32), pt: f32) -> Option<TextLine> {
        let far = |l: &TextLine| (l.bounds.center().1 - p.1).abs();
        lines.iter().filter(|l| far(l) < 26.0 * pt).min_by(|a, b| far(a).total_cmp(&far(b))).cloned()
    }

    pub(super) fn goal(&mut self, to: &Target, find: Duration) -> Result<Goal> {
        let at = self.locate(to, find, false)?;
        Ok(match &self.basis {
            Some(Basis::Seen(f)) => Goal { at, on: f.clone(), found: true },
            _ => Goal { at, on: self.now()?, found: false },
        })
    }

    /// The goal was chosen first, and the way to the start takes a while. If another page came since, the start was found on that one.
    fn still_the_goal(&mut self, g: &Goal) -> Result<()> {
        let f = self.now()?;
        if f.id() == g.on.id() {
            return Ok(());
        }
        // the start by its place alone: on a page that moves all the time the user knows what they do, as before
        let looked = matches!(self.basis, Some(Basis::Seen(_)));
        let (f, other) = if looked || g.found { self.turned_since(&g.on, f)? } else { (f, false) };
        if other || g.found && disturbed(Thumb::of(&*g.on), &*f, g.at.p, &self.path) {
            return Err(stale());
        }
        Ok(())
    }

    /// Press until it lifts, carry, let go where the others made room, and see that it stays there.
    fn carry(&mut self, from: &Target, to: &Target, goal: Goal, (free, at_home): (bool, bool), find: Duration) -> Result<()> {
        let b = goal.at;
        let a = self.arrive_once(from, find)?;
        self.still_the_goal(&goal)?;
        row_safe(a.point(), b.point(), b.size, free)?;
        self.u.beyond(b.point(), b.size)?;
        self.finger_from(a.point(), a.size)?;
        let before = self.now()?;
        let pt = vision::point_scale(a.size.0, a.size.1);
        let lines = self.lines(&before)?;
        let (thing, goal) = (Self::line_at(&lines, a.p, pt), Self::line_at(&lines, b.p, pt));
        let size = a.size;
        let around = thing.as_ref().map_or(Rect::new(a.p.0, a.p.1, 0.0, 0.0), |l| l.bounds).grow(12.0 * pt).union(&Rect::new(a.p.0, a.p.1, 0.0, 0.0).grow(FINGER * pt));
        self.path.go(b.p);
        if !self.same_place(a)? {
            return Err(stale());
        }
        // as `press_at` does it: this press goes out by itself
        let home = self.home_icons.is_some();
        // and what did not lift pulls Spotlight down there
        self.may_open = self.on_search(a) || home && b.p.1 > a.p.1;
        let (p, q, eyes, path) = (a.point(), b.point(), self.u.eyes.clone(), self.path);
        // counted from the first look with the finger down: what comes before the press can take long
        let (mut end, mut lit, mut pressed) = (None, None::<Frame>, None::<Instant>);
        // it may not lift, and then the row goes along
        self.row_ends(a, &[a.point(), b.point()], free, at_home)?;
        let r = self.input(true, |h| {
            end = Some(h.carry(p, q, LIFT_MOST, ROOM, &mut || {
                let Some(f) = eyes.latest() else { return Ok(Seen::NotYet) };
                if pressed.get_or_insert_with(Instant::now).elapsed() < LIT || lit.is_none() {
                    lit = Some(f);
                    return Ok(Seen::NotYet);
                }
                let v = lit.as_ref().and_then(|l| changes(Thumb::of(&**l), &*f, &path)).unwrap_or_default();
                Ok(lifted(&v, around, size, pt))
            })?);
            Ok(())
        });
        self.may_open = false;
        r?;
        let what = thing.as_ref().map_or("it".into(), |l| format!("'{}'", l.text));
        match end {
            Some(Carried::Dropped) => {}
            Some(Carried::Menu) => return Err(refused(format!("A menu came instead of {what} lifting, so nothing was moved. The menu may still be open"))),
            _ => return Err(refused(format!("{what} did not lift within {} ms, so nothing was moved. A handle at its side may be the place to take", LIFT_MOST.as_millis()))),
        }
        self.settle()?;
        self.wait(WATCH)?;
        self.settle()?;
        self.still_readable()?;
        let (Some(thing), Some(goal)) = (thing, goal) else {
            self.notes.push("It was picked up, carried and dropped. Without text on it, whether it stayed there only the image tells".into());
            return Ok(());
        };
        let after = self.now()?;
        let now = self.lines(&after)?;
        let find = |t: &str| {
            let mut v = now.iter().filter(|l| l.text == t);
            v.next().filter(|_| v.next().is_none()).map(|l| l.bounds.center())
        };
        let (Some(is), Some(beside)) = (find(&thing.text), find(&goal.text)) else {
            return Err(unproven(format!("{what} was dropped at '{}', and both can't be found again for certain. Look", to.text.as_deref().unwrap_or(&goal.text))));
        };
        // against the other one: when the whole list went along with the finger, both moved by the same
        let (was, by) = (thing.bounds.center(), goal.bounds.center());
        let moved = ((is.0 - beside.0) - (was.0 - by.0)).hypot((is.1 - beside.1) - (was.1 - by.1)) > 12.0 * pt;
        // next to each other now: nothing else reads between them
        let between = now.iter().filter(|l| l.text != thing.text && l.text != goal.text).any(|l| {
            let c = l.bounds.center();
            (is.0 - beside.0).abs() < 40.0 * pt && (l.bounds.x - thing.bounds.x).abs() < 12.0 * pt && c.1 > is.1.min(beside.1) && c.1 < is.1.max(beside.1)
        });
        if !moved {
            return Err(refused(format!("{what} went back to where it was: it can't be put there")));
        }
        if between {
            return Err(unproven(format!("{what} was moved, but does not stand beside '{}'. Look at the order", goal.text)));
        }
        self.notes.push(format!("{what} stands beside '{}' now", goal.text));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_resting_finger_brought_about() {
        let size = (1284, 2778);
        let row = Rect::new(60.0, 900.0, 1160.0, 150.0);
        let see = |v: &[Rect]| lifted(v, row, size, 3.0);
        assert_eq!(see(&[]), Seen::NotYet);
        // a clock at the top, a caret
        assert_eq!(see(&[Rect::new(100.0, 60.0, 90.0, 40.0), Rect::new(70.0, 940.0, 6.0, 50.0)]), Seen::NotYet);
        // the whole row grows a shadow, however short its text
        assert_eq!(lifted(&[Rect::new(0.0, 880.0, 1284.0, 210.0)], Rect::new(60.0, 950.0, 90.0, 50.0), size, 3.0), Seen::Lifted);
        assert_eq!(see(&[Rect::new(50.0, 1040.0, 1180.0, 30.0)]), Seen::Lifted);
        // everything goes dim, or a menu comes up further down
        assert_eq!(see(&[Rect::new(0.0, 0.0, 1284.0, 2778.0)]), Seen::Menu);
        assert_eq!(see(&[Rect::new(50.0, 890.0, 1180.0, 170.0), Rect::new(500.0, 1200.0, 700.0, 500.0)]), Seen::Menu);
    }
}
