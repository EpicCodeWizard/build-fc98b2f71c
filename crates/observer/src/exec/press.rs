//! Input: where a finger goes, and that what it is meant for is still there.

use super::*;
use crate::guarded::same_name;
use phone::FrontApp;

/// A list that moved further than this during a sideways swipe is reported, in points.
const SHIFTED: f64 = 20.0;
/// Three times this long a page is watched to learn what on it moves by itself.
const LIVES: Duration = Duration::from_millis(200);
/// iOS has a slop of 10 points before a finger is a drag.
const LEAST_DRAG: f64 = 12.0;

/// When iOS didn't take this PC's mice it swallows the first part of a pressed move, and a shorter one is a tap where it
/// began. Seen: up to 95 points lost of 200, and one way of 38 that opened a page. The margin is a guess.
pub(super) const NO_TAP: f32 = 150.0;

/// The way of a finger from `a` to `b`. Where iOS may not have taken the mice, by a place far enough from `a` that iOS can't take it for a tap there.
pub(super) fn no_tap(a: Point, b: Point, size: (u32, u32), mice: bool) -> Result<Vec<Point>> {
    let pt = vision::point_scale(size.0, size.1) as f64;
    let (w, h) = (size.0 as f64 / pt, size.1 as f64 / pt);
    let (dx, dy) = ((b.0 - a.0) * w, (b.1 - a.1) * h);
    let far = dx.hypot(dy);
    let need = NO_TAP as f64;
    // with working mice every point of the way arrives, and a slider goes where it is told
    if far >= need || mice && far >= LEAST_DRAG {
        return Ok(vec![a, b]);
    }
    if mice {
        return Err(Error::new(Code::BadRequest, format!("iOS takes a way under {LEAST_DRAG} points for a tap, so nothing was pressed. Drag further")));
    }
    // on in the same direction, or where there is room
    let dir = if far > 1.0 { (dx / far, dy / far) } else { (0.0, 1.0) };
    let to = |s: f64| ((a.0 + dir.0 * need * s / w).clamp(0.02, 0.98), (a.1 + dir.1 * need * s / h).clamp(0.02, 0.98));
    let away = |p: &Point| ((p.0 - a.0) * w).hypot((p.1 - a.1) * h);
    let over = if away(&to(1.0)) >= need * 0.95 || away(&to(1.0)) >= away(&to(-1.0)) { to(1.0) } else { to(-1.0) };
    Ok(vec![a, over, b])
}

/// More than one thing of a step was chosen on a page, and another page has come.
pub(super) fn other_page() -> Error {
    Error::new(Code::StaleFrame, "Most of the screen changed while the pointer was on its way, so nothing was pressed: what this step was told was for the page before. Look at the new image. If the page moves all the time, leave out `if`, and name a place by `at` and not by `nth`, `region` or a text")
}

pub(super) fn stale() -> Error {
    Error::new(Code::StaleFrame, "The screen changed at that spot since it was looked at, so nothing was pressed. Look at the new image")
}

/// So close to the side, as a part of the width, a finger that came sideways must not end by itself: a row of a list
/// carries out what lies behind it there, such as Delete. On a phone 428 points wide, after half the width, it did at 0.2
/// and nearer, and at 0.25 never (0 of 20). That is close, and a narrower phone may count points: hence the margin.
pub(super) const ROW_END: f64 = 0.35;

/// How far a sideways swipe goes down and comes back up on its way, in points. A list takes a purely sideways one over a row with
/// nothing behind it for a tap, and opens the row: 6 of 6 measured. With 10 points it still did 15 of 20 times, with 15 points never
/// in 60. Rows with buttons still opened (80 of 80, none ran), and pages turned by exactly one (80 of 80).
///
/// The list can come along: in 200 ms swipes it was more than 20 points off in 1 of 30 (138), else at most 10. In 100 ms it was 11
/// of 30, up to 180: so no sideways swipe is faster than [`ASIDE_LEAST`].
const DIP: f64 = 15.0;
pub(super) const ASIDE_LEAST: Duration = Duration::from_millis(200);

/// The way of a sideways swipe with that dip. It is at rest up and down at both ends, so it lets go purely sideways.
pub(super) fn dipped(a: Point, b: Point, size: (u32, u32)) -> Vec<Point> {
    const PARTS: usize = 24;
    let high = size.1 as f64 / vision::point_scale(size.0, size.1) as f64;
    // up instead where the bar at the bottom is near
    let dip = DIP / high * if a.1.max(b.1) > 0.85 { -1.0 } else { 1.0 };
    (0..=PARTS)
        .map(|i| {
            let k = i as f64 / PARTS as f64;
            (a.0 + (b.0 - a.0) * k, a.1 + (b.1 - a.1) * k + dip * (std::f64::consts::PI * k).sin().powi(2))
        })
        .collect()
}

/// Whether a list takes this for a push of the row. Slanted ways count: it decides at the start of one which it is.
fn sideways(a: Point, b: Point, size: (u32, u32)) -> bool {
    (b.0 - a.0).abs() * size.0 as f64 > (b.1 - a.1).abs() * size.1 as f64 * 0.5
}

/// The same as `row_safe` for a way with corners: a row that went along at the start is judged by where the finger ends, whatever
/// it did in between.
pub(super) fn way_safe(way: &[Point], size: (u32, u32), confirm: bool) -> Result<()> {
    let [a, .., b] = *way else { return Ok(()) };
    row_safe(a, b, size, confirm)?;
    let pt = vision::point_scale(size.0, size.1) as f64;
    let far = |p: &Point| ((p.0 - a.0) * size.0 as f64).hypot((p.1 - a.1) * size.1 as f64) > 10.0 * pt;
    match way[1..].iter().find(|p| far(p)) {
        Some(p) if sideways(a, *p, size) => row_safe(a, (b.0, a.1), size, confirm),
        _ => Ok(()),
    }
}

/// Where a finger that is down goes next: `true` once it has pushed a row aside.
pub(super) fn move_safe(f: crate::unit::Finger, b: Point, size: (u32, u32), confirm: bool) -> Result<bool> {
    let aside = f.aside || sideways(f.from, b, size);
    row_safe(f.from, if aside { (b.0, f.from.1) } else { b }, size, confirm)?;
    Ok(aside)
}

/// Refuses a way sideways that ends where rows carry out their action, unless that was agreed to.
pub(super) fn row_safe(a: Point, b: Point, size: (u32, u32), confirm: bool) -> Result<()> {
    let dx = b.0 - a.0;
    let sideways = sideways(a, b, size);
    // from the very edge it is the way back
    let back = dx > 0.0 && a.0 < 0.03;
    // a hair of rounding is no way into it
    let end = if dx < 0.0 { b.0 } else { 1.0 - b.0 };
    if confirm || !sideways || back || end >= ROW_END - 0.002 {
        return Ok(());
    }
    Err(Error::new(Code::NotPermitted, "Nothing was sent: a finger that ends so near the side of the screen can run a list row's action at once, such as Delete or Archive. To only show a row's actions, use `swipe` with the row as `from` and no `distance`, then tap one. A slider has `set_slider`; for anything else like it repeat with `confirm: true`. On anything that could delete or archive, ask the user first"))
}

impl Exec<'_> {
    /// [`way_safe`], and where only `confirm` makes it go, the user is asked before the press.
    pub(super) fn row_ends(&mut self, a: Spot, way: &[Point], confirm: bool, free: bool) -> Result<()> {
        way_safe(way, a.size, confirm || free)?;
        let over = !free && way_safe(way, a.size, false).is_err();
        let end = way.last().map_or(a.p, |p| (p.0 as f32 * a.size.0 as f32, p.1 as f32 * a.size.1 as f32));
        self.touch = if over { Touch::RowEnd(a, end) } else { Touch::Drag(a, end) };
        Ok(())
    }

    /// Where a drag goes. A short one is exact only when iOS took the mice, which a scroll that moved something has shown.
    /// Without that it is refused: a detour would run a slider through other values. Nothing is turned here to find out, as a
    /// wheel over a picker changes its value (measured: 12 of 18).
    pub(super) fn drag_goal(&mut self, from: &Target, to: &Target, find: Duration) -> Result<drag::Goal> {
        let goal = self.goal(to, find)?;
        let b = goal.at;
        if self.u.mouse() == Mouse::Taken {
            return Ok(goal);
        }
        let a = self.locate(from, find, false)?;
        let far = (b.p.0 - a.p.0).hypot(b.p.1 - a.p.1) / vision::point_scale(a.size.0, a.size.1);
        if far >= NO_TAP {
            return Ok(goal);
        }
        Err(Error::new(Code::BadRequest, format!("Nothing was touched: a drag of {far:.0} points is only exact once a `scroll` has moved something since the iPhone connected. Scroll a list a little, here or on another page, then drag; or drag at least {NO_TAP:.0} points")))
    }

    pub(super) fn blame(&self, e: Error) -> Error {
        // a release from outside fails the call that was running: say why it happened
        self.check().err().unwrap_or(e)
    }

    /// One input call. `long` ones can be interrupted. The first of a step with `expect` looks before.
    pub(super) fn input(&mut self, long: bool, f: impl FnOnce(&dyn Hands) -> Result<()> + Send) -> Result<()> {
        self.look_first()?;
        let t = std::mem::take(&mut self.touch);
        self.judged = self.to_judge(t);
        self.gate(t)?;
        // before it goes out: whatever happens to this call, it is known then
        lock(&self.live.0).step(self.step, State::Running, true);
        let u = self.u;
        let _open = u.pass.open(t);
        self.send(long, f)
    }

    pub(super) fn send(&mut self, long: bool, f: impl FnOnce(&dyn Hands) -> Result<()> + Send) -> Result<()> {
        self.check()?;
        // a tap of this step may have brought a blocked app up
        if !self.leaving {
            self.core.barred(self.ask.client.id, self.u)?;
        }
        self.sending = true;
        let r = self.send_now(long, f);
        self.sending = false;
        r
    }

    /// Judging what a press does takes a moment, and a question to the user a minute. Another page may have come since the pointer arrived.
    fn still_there(&mut self) -> Result<()> {
        let Some((s, seen, living, way)) = self.landed.take() else { return Ok(()) };
        let Some(f) = self.u.eyes.latest().filter(|f| f.id() != seen.id()) else { return Ok(()) };
        let was = Thumb::of(&*seen);
        let other = !living && turned_beside(was, &*f, &self.lives);
        // the way the pointer came: a drag has entered the finger's by now
        if other || disturbed(was, &*f, s.p, &way) {
            self.page_went = other;
            self.feed(f);
            return Err(stale());
        }
        Ok(())
    }

    fn send_now(&mut self, long: bool, f: impl FnOnce(&dyn Hands) -> Result<()> + Send) -> Result<()> {
        // whatever speaks against it is asked for here, as long as it is certain that nothing has left. Of an error that comes from
        // the hands themselves nobody knows how far it got
        if !self.hands.ready() {
            return Err(self.u.hands().err().unwrap_or_else(|| Error::new(Code::BondStale, "The phone is paired but not listening to this PC")));
        }
        if let Some(e) = self.u.refusal() {
            return Err(self.blame(e));
        }
        self.check()?;
        let t = Instant::now();
        if !self.touched {
            self.core.trace.add(Stage::FirstInput, self.ask.at.elapsed());
        }
        self.touched = true;
        // a film on the page: that takes a moment, so it is found out before anything is judged
        if let Some((_, seen, false, way)) = &self.landed
            && let (seen, way, Some(f)) = (seen.clone(), *way, self.u.eyes.latest())
        {
            let finger = std::mem::replace(&mut self.path, way);
            let r = self.turned_since(&seen, f);
            self.path = finger;
            if r?.1 {
                (self.landed, self.page_went) = (None, true);
                return Err(stale());
            }
        }
        self.as_judged()?;
        // what compares pictures and reads comes before the last look at the page, too
        if self.brings != Brings::Nothing {
            self.look_below();
        }
        if let Some(f) = &self.last {
            self.u.saw_page(f);
        }
        // that look can take seconds, and the call may be given up meanwhile. A picture that came since is read here and not by the
        // hands, which ask once more: so the page is looked at after the reading. If another picture came during that, both are done
        // again, but only once, as in a film there is always another one
        let landed = self.landed.clone();
        for _ in 0..2 {
            let first = self.u.eyes.latest().map(|f| f.id());
            if let Some(e) = self.u.refusal() {
                return Err(self.blame(e));
            }
            self.check()?;
            self.landed = landed.clone();
            self.still_there()?;
            if self.u.eyes.latest().map(|f| f.id()) == first {
                break;
            }
        }
        self.u.brings(self.brings);
        if self.brings != Brings::Nothing {
            self.lives.clear();
        }
        // not before: an action looks at the screen first, which would take the mark down again
        self.u.input_begins(self.may_open.then_some(self.opens));
        if self.moves {
            // now, as the action can look again before it is over
            self.u.acted_in_spotlight(false);
        }
        let had = std::mem::replace(&mut self.sent, true);
        self.prior = self.last.clone();
        let (hands, mut watch) = (self.hands.clone(), stalled::Midway::new(&*self.u.eyes, self.way.take(), self.pace.proof));
        let r = if long {
            std::thread::scope(|s| {
                let (tx, rx) = mpsc::channel();
                let h = &hands;
                s.spawn(move || {
                    let r = pipe::guarded(|| f(&**h));
                    let _ = tx.send(r.unwrap_or_else(|| Err(Error::new(Code::Internal, "The input failed"))));
                });
                loop {
                    match rx.recv_timeout(Duration::from_millis(10)) {
                        Ok(r) => return r,
                        Err(mpsc::RecvTimeoutError::Timeout) if self.check().is_err() || watch.broken() => hands.release_all(),
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Err(mpsc::RecvTimeoutError::Disconnected) => return Err(Error::new(Code::Internal, "The input failed")),
                    }
                }
            })
        } else {
            f(&*hands)
        };
        self.u.note_input();
        if long {
            self.u.has_brought(false);
        }
        self.acted_step = self.step;
        self.clock.input += self.core.trace.since(Stage::Input, t);
        if r.as_ref().is_err_and(|e| matches!(e.code, Code::UntypableText | Code::BadRequest | Code::NotPermitted)) {
            // refused by what was asked for, before anything left
            self.sent = had;
        }
        r.map_err(|e| self.blame_midway(e, &watch))?;
        self.sent_at = Some(Instant::now());
        if let Some(f) = self.u.eyes.latest().or_else(|| self.last.clone()) {
            self.acted = Some((f, Instant::now()));
        }
        self.cause = Cause::Other;
        Ok(())
    }

    /// An input at a place. Keeps track of the pointer, and moves AssistiveTouch's own button out of the way.
    pub(super) fn input_at(&mut self, s: Spot, long: bool, f: impl FnOnce(&dyn Hands, Point) -> Result<()> + Send) -> Result<()> {
        if self.holding {
            // a touch goes along, and may not get there
            self.reach(&[s.point()], s.size)?;
        }
        self.clear_button(s)?;
        let t = if self.holding { Touch::Over(s) } else { Touch::None };
        self.to_place(s, long, t, f)
    }

    /// Brings the pointer to a target, ready to press. The way there takes longer than a popup needs to come up, so
    /// the place is checked again on arrival. What follows has to be the press itself.
    /// If another page comes meanwhile, a target that was found by looking is looked for once more. Not where something else of
    /// this step was chosen on the page before: an area, a number among several, what `if` saw.
    pub(super) fn arrive(&mut self, t: &Target, most: Duration) -> Result<Spot> {
        /// Something that moves all the time over the whole screen can't be waited for: then the place itself decides.
        const ANEW: u32 = 3;
        let anew = if self.all_turns || self.conditional.is_some() || t.region.is_some() || t.nth.is_some() { 0 } else { ANEW };
        self.arrive_anew(t, most, anew)
    }

    /// The same for one of several places: if another page comes, the others are of the old one, and nothing is sent.
    pub(super) fn arrive_once(&mut self, t: &Target, most: Duration) -> Result<Spot> {
        self.arrive_anew(t, most, 0)
    }

    fn arrive_anew(&mut self, t: &Target, most: Duration, anew: u32) -> Result<Spot> {
        // looking for the target can take long, and the way there as well
        self.judged_on = self.conditional.take();
        let r = self.arrive_here(t, most, anew);
        self.judged_on = None;
        self.one_page = false;
        r
    }

    /// Another page came than the one that `if` or `until` looked at.
    /// Here a film counts, too: what `if` saw may have been in it.
    fn judged_elsewhere(&self, f: &Frame) -> bool {
        self.judged_on.as_ref().is_some_and(|j| j.id() != f.id() && turned(Thumb::of(&**j), &**f))
    }

    /// Whether another page came since `was`. A film or a game on a part of the page is no other page: where it moves by itself is
    /// found out from the pictures that come now, and the rest has to be as it was, with every word. In doubt it is another page.
    /// With the picture that was judged last.
    pub(super) fn turned_since(&mut self, was: &Frame, f: Frame) -> Result<(Frame, bool)> {
        if !turned(Thumb::of(&**was), &*f) {
            return Ok((f, false));
        }
        if !self.lives.is_empty() && !turned_beside(Thumb::of(&**was), &*f, &self.lives) && self.same_words(was, &f)? {
            return Ok((f, false));
        }
        self.lives.clear();
        let (mut last, from, mut found) = (f, Instant::now(), None);
        while from.elapsed() < 3 * LIVES {
            self.pump(Duration::from_millis(40))?;
            let f = self.now()?;
            // one that was taken before says nothing about what came after
            if f.id() == last.id() || f.at() < last.at() {
                continue;
            }
            let v = changes(Thumb::of(&*last), &*f, &self.path).unwrap_or_default();
            found.get_or_insert_with(|| Lives::new(Thumb::of(&*f))).saw(&v, (from.elapsed().as_millis() / LIVES.as_millis()) as usize);
            last = f;
        }
        self.lives = found.map(|l| l.found()).unwrap_or_default();
        let other = self.lives.is_empty() || turned_beside(Thumb::of(&**was), &*last, &self.lives) || !self.same_words(was, &last)?;
        Ok((last, other))
    }

    /// All words outside what moves by itself are the same at the same places, and there are some. Clocks may run, and our pointer may
    /// lie over one.
    fn same_words(&mut self, was: &Frame, now: &Frame) -> Result<bool> {
        let (w, h) = size_of(now);
        let (pt, wide) = (vision::point_scale(w, h), w.div_ceil(8) as usize);
        let (a, b) = (self.lines(was)?, self.lines(now)?);
        let lives = &self.lives;
        let out = |l: &&TextLine| {
            let c = l.bounds.center();
            c.1 > 0.05 * h as f32 && !crate::approval::is_clock(&l.text) && !lives.get((c.1 / 8.0) as usize * wide + (c.0 / 8.0) as usize).copied().unwrap_or(false)
        };
        let under = |l: &TextLine| self.path.places().into_iter().flatten().any(|p| l.bounds.grow(0.5 * DISC * pt).contains(p));
        let letters = |l: &TextLine| l.text.chars().filter(|c| !c.is_whitespace()).collect::<String>();
        let there = |l: &TextLine, v: &[TextLine]| v.iter().any(|o| (o.bounds.center().1 - l.bounds.center().1).abs() < 8.0 * pt && (o.bounds.x - l.bounds.x).abs() < 8.0 * pt && letters(o) == letters(l));
        let kept = a.iter().filter(out).filter(|l| there(l, &b)).count();
        Ok(kept > 0 && a.iter().filter(out).all(|l| there(l, &b) || under(l)) && b.iter().filter(out).all(|l| there(l, &a) || under(l)))
    }

    fn arrive_here(&mut self, t: &Target, most: Duration, anew: u32) -> Result<Spot> {
        let guard = self.guard.clone();
        let mut s = self.locate(t, most, true)?;
        let f = self.now()?;
        // nobody can tell any more which page these were for
        let loose = self.all_turns && (t.nth.is_some() || t.region.is_some() || self.basis.is_none());
        if loose || self.judged_elsewhere(&f) {
            self.page_went = true;
            return Err(other_page());
        }
        for n in 0..=anew {
            self.not_onto_blocked(s, t.text.as_deref())?;
            self.findable = n < anew && matches!(self.basis, Some(Basis::Seen(_)));
            self.one_page = anew == 0 && !self.all_turns && matches!(self.basis, Some(Basis::Seen(_)));
            self.turned = false;
            let r = self.arrive_at(s);
            self.findable = false;
            if self.turned && (std::mem::take(&mut self.one_page) || self.judged_on.is_some()) {
                self.turned = false;
                self.page_went = true;
                return Err(other_page());
            }
            if !std::mem::take(&mut self.turned) {
                r?;
                let living = self.all_turns || anew > 0 && n == anew;
                if n > 0 {
                    let what = t.text.as_ref().map_or("The target".into(), |t| format!("'{t}'"));
                    self.notes.push(format!("Another page came up while the pointer was on its way. {what} was looked for again and found on that page, so what follows was done there"));
                }
                if self.all_turns {
                    self.notes.push("The page changes as a whole all the time, so this was pressed without knowing that it is still the page on which `until` was looked at".into());
                }
                self.landed = self.last.clone().filter(|_| !self.holding).map(|f| (s, f, living, self.path));
                return Ok(s);
            }
            // on the page that is there now, and what `expect` waits for may be there, too
            self.guard = guard.clone();
            s = self.locate(t, most.min(Duration::from_millis(1000)), true).map_err(|e| if e.code == Code::TargetNotFound { stale() } else { e })?;
        }
        Err(stale())
    }

    /// Where a tap opens apps: the Home Screen, its folders, Spotlight, the App Library. Not onto the name or icon of a
    /// blocked one, before the finger goes down. What shows no name (the Dock, a widget, icons without names) is only known
    /// once the phone's log names the app, which `launched` waits for.
    fn not_onto_blocked(&mut self, s: Spot, label: Option<&str>) -> Result<()> {
        if !self.core.cfg.blocked.in_force() {
            return Ok(());
        }
        let f = self.now()?;
        let (x, y) = (s.p.0, s.p.1);
        let w = size_of(&f).0 as f32;
        // the icon stands above its name
        let icon = |r: &Rect| (x - r.center().0).abs() < 0.11 * w && y > r.y - 0.2 * w && y <= r.bottom();
        let spotlight = self.u.spotlight.load(Relaxed);
        let front = self.u.front.now();
        let grid = if spotlight { Vec::new() } else { self.app_grid(&f)? };
        let home = self.u.home_shows(&f)?;
        // nothing has to be proven for this: in doubt it counts as a place that opens apps
        let unknown = home.is_none() && front == FrontApp::Unknown && lock(&self.u.app).is_none();
        if !(spotlight || home == Some(true) || front == FrontApp::Nobody || unknown || grid.iter().any(|a| icon(&a.1))) {
            return Ok(());
        }
        let lines = self.lines(&f)?;
        // without a grid of icons it may be a list, where the whole row opens
        let row = |r: &Rect| (spotlight || grid.is_empty()) && y >= r.y - r.h / 2.0 && y <= r.bottom() + r.h / 2.0;
        let mut names: Vec<&str> = label.into_iter().collect();
        names.extend(lines.iter().filter(|l| icon(&l.bounds) || row(&l.bounds)).map(|l| l.text.as_str()));
        let apps = self.u.listed().unwrap_or_default();
        for n in names {
            if apps.is_empty() {
                self.core.app_refused(self.ask.client.id, self.u, n)?;
            }
            // a long name is cut off, and the reader slips
            let start = n.strip_suffix('\u{2026}').or_else(|| n.strip_suffix("...")).map(|p| p.trim().to_lowercase()).filter(|p| p.chars().count() >= 4);
            let close = |a: &str| same_name(a, n) || n.chars().count() >= 5 && vision::similarity(a, n) >= 0.88 || start.as_ref().is_some_and(|p| a.to_lowercase().starts_with(p));
            for a in apps.iter().filter(|a| close(&a.name)) {
                self.core.app_refused(self.ask.client.id, self.u, &a.bundle_id)?;
            }
        }
        // what opens now is not known yet
        self.launched = Some(self.u.front.mark());
        Ok(())
    }

    pub(super) fn arrive_at(&mut self, s: Spot) -> Result<()> {
        self.reach(&[s.point()], s.size)?;
        // reading takes a while, so before the place is checked for the last time
        self.look_first()?;
        let was = self.basis.clone();
        if self.clear_button(s)? {
            // the button was over it, so the picture it was chosen on doesn't fit any more
            let f = self.now()?;
            if let Some(Basis::Seen(b)) = was.filter(|_| self.findable || self.one_page)
                && turned_beside(Thumb::of(&*b), &*f, &self.lives)
            {
                self.turned = true;
                return Err(stale());
            }
            self.basis = Some(Basis::Seen(f));
        }
        if !self.aim(s)? {
            // perhaps because the app has ended, and then the recording ends, too
            self.app_still_shows()?;
            return Err(stale());
        }
        if self.u.eyes.recording().is_some() {
            // the app can have ended on the way, and that look takes a moment, so the place is checked once more after it. The
            // pointer stays where it is: another move would need another look
            self.app_still_shows()?;
            if !self.same_place(s)? {
                return Err(stale());
            }
        }
        Ok(())
    }

    /// Moves the pointer there and waits out its glide. False: the place changed since it was chosen.
    pub(super) fn aim(&mut self, s: Spot) -> Result<bool> {
        if self.holding {
            return Ok(true);
        }
        let near = 60.0 * self.last.as_ref().map_or(3.0, |f| vision::point_scale(size_of(f).0, size_of(f).1));
        self.away_clear = self.path.at().is_none_or(|q| (q.0 - s.p.0).hypot(q.1 - s.p.1) > near);
        self.heads_for(s);
        self.away = self.last.clone();
        self.only_point(s.point())?;
        self.prove_live(s)?;
        self.same_place(s)
    }

    /// The pointer goes there, and nothing else is done.
    pub(super) fn only_point(&mut self, p: Point) -> Result<()> {
        let had = self.sent;
        // only the press can open something, and a pointer that moves brings up no other screen
        let may_open = std::mem::take(&mut self.may_open);
        let brings = std::mem::replace(&mut self.brings, Brings::Nothing);
        let landed = self.landed.take();
        let r = self.send(false, move |h| h.point(p));
        (self.sent, self.may_open, self.brings, self.landed) = (had, may_open, brings, landed);
        // a pointer on its way is no input that the screen answers
        self.acted = None;
        r
    }

    /// This place is drawn anew all the time.
    pub(super) fn lives_at(&mut self, p: (f32, f32)) -> Result<bool> {
        let (mut last, from, mut n) = (self.now()?, Instant::now(), 0);
        while from.elapsed() < Duration::from_millis(1500) {
            self.pump(self.pace.still)?;
            let f = self.now()?;
            if f.id() != last.id() && disturbed(Thumb::of(&*last), &*f, p, &self.path) {
                n += 1;
                last = f;
            }
            // a page that slides in is at rest by then
            if n >= 4 && from.elapsed() >= Duration::from_millis(600) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether the place under the pointer is still the one that was chosen.
    pub(super) fn same_place(&mut self, s: Spot) -> Result<bool> {
        let p = s.point();
        let Some(basis) = self.basis.clone() else {
            let f = self.now()?;
            let other = self.judged_elsewhere(&f);
            self.turned |= other;
            return Ok(!other);
        };
        let sent = Instant::now();
        loop {
            let mut f = self.now()?;
            if self.judged_elsewhere(&f) {
                self.turned = true;
                return Ok(false);
            }
            let t = Instant::now();
            if (self.findable || self.one_page)
                && let Basis::Seen(b) = &basis
                && b.id() != f.id()
            {
                let other;
                (f, other) = self.turned_since(b, f)?;
                if other {
                    self.turned = true;
                    return Ok(false);
                }
            }
            let same = match &basis {
                Basis::Seen(b) if b.id() == f.id() => true,
                Basis::Seen(b) => !disturbed(Thumb::of(&**b), &*f, s.p, &self.path),
                Basis::Given(b) => b.size == size_of(&f) && !disturbed(b.thumb(), &*f, s.p, &self.path),
            };
            self.clock.vision += t.elapsed();
            // a picture is a little behind the phone, and may show our own pointer still arriving
            let arrived = f.at().elapsed() >= self.pace.still || sent.elapsed() >= self.pace.still * 3;
            if same || arrived {
                debug::note("aim", json!({ "at": p, "same": same, "picture_age_ms": f.at().elapsed().as_millis() as u64, "check_us": t.elapsed().as_micros() as u64, "waited_ms": sent.elapsed().as_millis() as u64 }));
                return Ok(same);
            }
            self.pump(self.pace.still)?;
        }
    }

    /// The press of an aimed pointer.
    pub(super) fn press_at(&mut self, s: Spot, long: bool, f: impl FnOnce(&dyn Hands, Point) -> Result<()> + Send) -> Result<()> {
        self.to_place(s, long, Touch::At(s), f)
    }

    /// Of an app's own row or icon, which was looked up among the installed ones.
    pub(super) fn press_app(&mut self, s: Spot) -> Result<()> {
        self.to_place(s, false, Touch::App, |h, p| h.tap(p, 1))
    }

    pub(super) fn to_place(&mut self, s: Spot, long: bool, t: Touch, f: impl FnOnce(&dyn Hands, Point) -> Result<()> + Send) -> Result<()> {
        self.path.go(s.p);
        let was = self.may_open;
        self.may_open |= self.on_search(s);
        let p = s.point();
        self.touch = t;
        let r = self.input(long, move |h| f(h, p));
        self.may_open = was;
        r?;
        self.cause = Cause::Tap(s.p);
        Ok(())
    }

    /// What a swipe sideways at this place led to. If another page came, or the list moved by more than the usual bit, nothing
    /// that was planned for this screen may follow.
    pub(super) fn after_a_swipe(&mut self, before: &Frame, p: (f32, f32)) -> Result<()> {
        self.cause = Cause::Tap(p);
        let size = size_of(before);
        let pt = vision::point_scale(size.0, size.1);
        // a row can stay lit for most of a second before its page comes
        let end = Instant::now() + Duration::from_millis(1200);
        let elsewhere = || Error::new(Code::StaleFrame, "The swipe was sent, and another page came, or most of the screen moved: it may have opened the row instead of showing its buttons. Nothing more was sent. Look before you go on. To turn pages, leave out `from`");
        let (mut row, mut open) = (false, false);
        while Instant::now() < end {
            self.pump(Duration::from_millis(50))?;
            let f = self.now()?;
            let v = changes(Thumb::of(&**before), &*f, &self.path);
            let far = |r: &Rect| (r.center().1 - p.1).abs() > 90.0 * pt;
            // another list is hardly more than its words: then it is many places instead of much area
            let page = v.as_ref().is_none_or(|v| {
                let off: Vec<_> = v.iter().filter(|r| far(r)).collect();
                off.len() >= 4 || off.iter().map(|r| r.area()).sum::<f32>() > 0.1 * (size.0 * size.1) as f32
            });
            row = v.is_some_and(|v| v.iter().any(|r| !far(r)));
            open = false;
            if page {
                // the finger's dip pushes a list by up to its slop, and at its top it springs back
                let d = self.went(before, &f, true, true)?.ok_or_else(elsewhere)?.abs();
                if d > SHIFTED {
                    self.settle_for(self.pace.launch)?;
                    let f = self.now()?;
                    let d = self.went(before, &f, true, true)?.ok_or_else(elsewhere)?.abs();
                    return Err(Error::new(Code::StaleFrame, format!("The swipe was sent, and the list moved by about {d:.0} points with it. Nothing more was sent. Look before you tap by position")));
                }
                // so much changed, and yet the lines are where they were: only good while a list comes to rest
                open = d < 1.0;
            }
        }
        if open {
            return Err(elsewhere());
        }
        self.notes.push(if row { "Something changed at that height: a row's buttons may be open. Look, and tap one by its name" } else { "Nothing changed after this swipe" }.into());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dip_is_small_and_over_before_the_finger_leaves() {
        for (size, pt) in [((750, 1334), 2.0), ((1284, 2778), 3.0), ((2778, 1284), 3.0)] {
            for (y, down) in [(0.5, true), (0.9, false)] {
                let (a, b) = ((0.85, y), (0.35, y));
                let v = dipped(a, b, size);
                assert_eq!((v[0], v.last().unwrap().0), (a, 0.35));
                assert!((v.last().unwrap().1 - y).abs() < 1e-9);
                let off: Vec<f64> = v.iter().map(|p| (p.1 - y) * size.1 as f64 / pt).collect();
                let most = off.iter().fold(0.0f64, |m, o| m.max(o.abs()));
                assert!((most - DIP).abs() < 0.2 && off.iter().all(|o| (*o >= -1e-6) == down || o.abs() < 1e-6), "{off:?}");
                // the last tenth of the way is as good as level
                assert!(off[off.len() - 3..].iter().all(|o| o.abs() < 1.1), "{off:?}");
                assert!(v.windows(2).all(|w| w[1].0 < w[0].0));
            }
        }
    }
}
