//! Scrolling by the wheel, measured in the pictures.

use super::*;

/// Drags that scroll stay between these parts of the screen: past them iOS has Home, Control Center and
/// Notification Center gestures, and apps have their bars.
const EDGE: (f32, f32) = (0.12, 0.86);

/// How near a scroll gets to what was asked, in points. The wheel's smallest step is 3.
pub(super) const EXACT: f64 = 2.0;

/// A step shorter than this that moves nothing says nothing, in points.
const TELLING: f64 = 8.0;

/// The longest single turn of the wheel, as a part of the screen.
const STRIDE: f64 = 0.5;

/// So many times in a row neither way, and the mice are gone: single turns get lost at the start of a session. Each time is
/// a turn forward and two back, from a list at rest. At the top of a list only the one forward counts, as back there is no
/// room: two rounds gave up with four turns lost, where the seventh turn is the third one forward.
const DEAD: u32 = 3;

/// With so many lines a picture has text enough to measure by.
const READABLE: usize = 6;

/// A turn that tells the end of a list from a dead wheel, in points.
const CHECK: f64 = 60.0;

/// After the last turn against an edge iOS holds the list past it for 250 ms, dead still, and only then lets it spring back:
/// on a phone it was in its place after 0.62 to 0.82 s (43 times). Until then it swallows a turn the other way (95 of 95),
/// and from 1 s on it takes it (28 of 28, and 83 of 83 before). The picture alone can't tell, as it stands still.
const PAST_EDGE: Duration = Duration::from_millis(1000);

pub(super) const STUCK: &str = "it scrolls neither way: it fits the screen, or iOS does not take this PC's mouse (`diagnose` tells). `drag` moves things with a finger";
/// The wheel moved a page not long ago, so this can just as well be the end of a list: a step back that would
/// prove it can still get lost.
const UNPROVEN: &str = "it is not certain that this is the end: the page moved a moment ago and now moves neither way. Look at the image. If more should follow, scroll again; if nothing scrolls any more, `diagnose` tells whether iOS dropped this PC's mouse";
/// So long ago at most.
const LATELY: Duration = Duration::from_secs(20);

/// What a scroll step did.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Moved {
    No,
    Yes,
    /// Less far than asked: the list ends here.
    ToTheEnd,
    /// Neither forward nor back: a page that fits the screen, or a wheel that iOS doesn't take.
    Stuck,
}

/// The same sideways: only a few things stand side by side, and one of them has to stay in view to measure by.
const STRIDE_ASIDE: f64 = 0.3;

impl Exec<'_> {
    /// Where the wheel turns: in the middle of the content, and not over something that would take it for itself, like
    /// AssistiveTouch's button. Over a large title iOS ignores it while the list is at its top, so never near an edge.
    pub(super) fn wheel_spot(&mut self, f: &Frame, lines: &[TextLine], at: Option<Spot>) -> Spot {
        let size = size_of(f);
        let (w, h) = (size.0 as f32, size.1 as f32);
        let t = Instant::now();
        let busy: Vec<Rect> = vision::elements(&f.planes(), lines)
            .into_iter()
            .filter(|e| matches!(e.kind, vision::ElementKind::Switch | vision::ElementKind::Field | vision::ElementKind::Button))
            .map(|e| e.bounds.grow(FINGER * 0.5 * vision::point_scale(size.0, size.1)))
            .chain(lock(&self.u.button).as_ref().map(|b| b.0))
            .collect();
        self.clock.vision += t.elapsed();
        // the list that was pointed at, else the middle of the screen; beside it only as far as needed
        let c = at.map_or((w * 0.5, h * 0.5), |s| s.p);
        for step in 0..6 {
            for side in [1.0, -1.0] {
                for across in [0.0, -0.15, 0.15, -0.25] {
                    let p = (c.0 + w * across, c.1 + h * 0.04 * step as f32 * side);
                    if p.0 > w * 0.05 && p.0 < w * 0.95 && p.1 < h * 0.95 && p.1 > 0.0 && !busy.iter().any(|b| b.contains(p)) {
                        return Spot { p, size };
                    }
                }
            }
        }
        Spot { p: c, size }
    }

    /// How far the content went from `a` to `b`, in points along the way asked for. None: no line of text tells.
    pub(super) fn went(&mut self, a: &Frame, b: &Frame, upright: bool, forward: bool) -> Result<Option<f64>> {
        if a.id() == b.id() || at_rest(&**a, &**b, &self.path) {
            return Ok(Some(0.0));
        }
        let (la, lb) = (self.lines(a)?, self.lines(b)?);
        let pt = vision::point_scale(size_of(b).0, size_of(b).1);
        if !upright {
            let changed = changes(Thumb::of(&**a), &**b, &self.path).unwrap_or_default();
            let (sa, sb) = (in_rows(&la, &changed), in_rows(&lb, &changed));
            return Ok(scrolled(&sa, &sb, false).map(|d| (d / pt) as f64 * if forward { 1.0 } else { -1.0 }));
        }
        Ok(scrolled(&la, &lb, upright).map(|d| (d / pt) as f64 * if forward { 1.0 } else { -1.0 }))
    }

    /// Scrolls by `amount` of the screen, to within `near` points. Only the wheel is used: a drag begins with a press,
    /// and one that loses its way to the phone is a tap on whatever lies there. Each step is measured in the pictures,
    /// and what is missing or too much is made up for.
    pub(super) fn scroll(&mut self, d: Direction, amount: f64, at: Option<Spot>, near: f64) -> Result<Moved> {
        let upright = matches!(d, Direction::Up | Direction::Down);
        let forward = matches!(d, Direction::Down | Direction::Right);
        let (mut done, mut goal) = (0.0, None);
        self.rolled = None;
        let (mut any, mut renewed) = (false, false);
        // whether some of the way is only what the wheel should have done
        let mut blind = false;
        let (mut dead, mut since) = (0, None::<Instant>);
        // it did on this connection: then it's more likely that this page doesn't scroll
        let worked = self.u.mouse() == Mouse::Taken;
        // how it was before this scroll. What follows can take longer than that by itself
        self.wheel_worked = self.u.wheel_worked(LATELY);
        let mut moved = Moved::Yes;
        // a page can refuse to rest where it was asked to: with its large title half folded away it snaps to either side
        let (mut nearest, mut in_vain) = (f64::MAX, 0);
        for turn in 0..60 {
            if turn > 0 {
                self.may_go_on()?;
            }
            self.settle()?;
            let before = self.now()?;
            let size = size_of(&before);
            let span = (if upright { size.1 } else { size.0 } as f32 / vision::point_scale(size.0, size.1)) as f64;
            let goal: f64 = *goal.get_or_insert(amount * span);
            if let Some(seen) = self.rolled.take() {
                // the page can move on by itself, after a rest: it snaps, or springs back
                done += self.went(&seen, &before, upright, forward)?.unwrap_or(0.0);
            }
            let left = goal - done;
            // in the end on the nearer side
            if left.abs() <= near || in_vain > 2 || in_vain == 2 && left.abs() <= nearest + TELLING {
                break;
            }
            // more than this, and too few lines are in both pictures to measure by
            let stride = if upright { STRIDE } else { STRIDE_ASIDE } * span;
            let step = left.clamp(-stride, stride);
            let lines = self.lines(&before)?;
            let s = self.wheel_spot(&before, &lines, at);
            if at.is_some() && !any {
                // the list that was pointed at has to be the one that is still there
                self.basis = Some(Basis::Seen(before.clone()));
                if !self.aim(s)? {
                    return Err(stale());
                }
            }
            let went = self.roll(s, upright, forward, step)?;
            if debug::on() {
                let ms = |d: Duration| (d.as_secs_f64() * 10_000.0).round() / 10.0;
                let gaps: Vec<_> = self.hands.gaps().into_iter().map(|(a, r)| [ms(a), ms(r)]).collect();
                debug::note("roll", json!({ "asked_pt": step, "went_pt": went, "from": s.point(), "upright": upright, "gaps_ms_asked_real": gaps }));
            }
            match went {
                Some(w) if w.abs() < 1.0 => {
                    // a picture that stands still says the same as a list that does
                    self.prove_live(s)?;
                    // a step back that finds no room leaves it where it is, and a last bit this small shows in no picture
                    // Nor is there more to try where it went too far from here before
                    if step < 0.0 || any && (step < TELLING || in_vain > 0) {
                        break;
                    }
                    if step < CHECK {
                        let more = self.roll(s, upright, forward, CHECK)?;
                        if !upright && more.is_none() {
                            blind = true;
                            break;
                        }
                        if let Some(w) = more.filter(|w| *w >= 1.0) {
                            // too little for this page, but there is more of it
                            self.u.note_mouse(Mouse::Taken);
                            (any, done, dead) = (true, done + w, 0);
                            in_vain += 1;
                            continue;
                        }
                    }
                    // the end of the list, a turn that got lost, or iOS has dropped the mice. The way back has room, as the
                    // content just came from there
                    let base = self.rest_at_edge()?;
                    if let Some(seen) = self.rolled.take() {
                        done += self.went(&seen, &base, upright, forward)?.unwrap_or(0.0);
                    }
                    let back = self.step_back(s, upright, forward, &base)?;
                    blind |= back.is_none();
                    if blind && !upright {
                        break;
                    }
                    let back = back.unwrap_or(CHECK);
                    debug::note("wheel_check", json!({ "dead": back.abs() < 1.0, "back_pt": back }));
                    if back.abs() >= 1.0 {
                        self.u.note_mouse(Mouse::Taken);
                        dead = 0;
                        // and further than it was, if there is any further
                        self.roll(s, upright, forward, back + CHECK)?;
                        // past the edge it would look like more
                        let now = self.rest_at_edge()?;
                        self.rolled = None;
                        // what can't be measured is no proof of an end
                        let more = self.went(&base, &now, upright, forward)?;
                        blind |= more.is_none();
                        let more = more.unwrap_or(0.0);
                        done += more;
                        if blind {
                            break;
                        }
                        // in the same place again. Short of it, a turn got lost
                        if more.abs() <= 6.0 {
                            moved = if any { Moved::ToTheEnd } else { Moved::No };
                            break;
                        }
                        any = true;
                        continue;
                    }
                    dead += 1;
                    if dead < DEAD || !worked && since.is_some_and(|t| t.elapsed() < self.pace.adopt) {
                        continue;
                    }
                    if since.is_none() && self.renew_mouse()? {
                        // it can take a while until iOS listens to the new ones
                        (since, dead) = (Some(Instant::now()), 0);
                        renewed = true;
                        continue;
                    }
                    moved = Moved::Stuck;
                    break;
                }
                Some(w) => {
                    self.u.note_mouse(Mouse::Taken);
                    (any, done, dead) = (true, done + w, 0);
                    let off = (goal - done).abs();
                    if off > nearest - 0.5 {
                        in_vain += 1;
                    }
                    nearest = nearest.min(off);
                }
                None if !upright => {
                    blind = true;
                    break;
                }
                None => {
                    let after = self.now()?;
                    let mut far = None;
                    if lines.len() >= READABLE && self.lines(&after)?.len() >= READABLE {
                        // text in both and none of it the same: it went so far that rows may have gone by unseen
                        // back until something is known again
                        for _ in 0..5 {
                            self.may_go_on()?;
                            self.roll(s, upright, forward, -0.3 * span * step.signum())?;
                            let now = self.now()?;
                            if let Some(w) = self.went(&before, &now, upright, forward)? {
                                far = Some(w);
                                break;
                            }
                        }
                    }
                    // without text the wheel's own reckoning has to do, and that proves nothing
                    blind |= far.is_none();
                    (any, done) = (true, done + far.unwrap_or(step));
                }
            }
        }
        if let Some(goal) = goal {
            debug::note("scrolled", json!({ "asked_pt": goal, "went_pt": done, "end": moved != Moved::Yes, "renewed": renewed }));
            let off = (goal - done).abs();
            if blind {
                self.notes.push(if upright {
                    "How far it scrolled could not be measured, or whether it did: too little text stayed in view. Look at the image".into()
                } else {
                    format!("Not sure how far it scrolled: no text in the row that moved could be read before and after, so nothing more was turned. {goal:.0} points were asked for. Look at the image")
                });
            } else if moved == Moved::Yes && (off > near.max(TELLING) || off > near && off > goal * 0.25) {
                self.notes.push(format!("Scrolled {done:.0} of {goal:.0} points: the page did not come to rest nearer to that"));
            }
        }
        Ok(moved)
    }

    /// The picture once a list that was pushed against its edge has sprung back.
    pub(super) fn rest_at_edge(&mut self) -> Result<Frame> {
        while !self.u.idle_for(PAST_EDGE) {
            self.pump(Duration::from_millis(20))?;
        }
        self.settle_for(self.pace.launch)?;
        self.now()
    }

    /// One turn back from a list at rest, whose picture is `base`, and how far that went. Once in 28 a phone took only a part
    /// of it, so one that falls short is made up for before it says anything.
    fn step_back(&mut self, s: Spot, upright: bool, forward: bool, base: &Frame) -> Result<Option<f64>> {
        let Some(back) = self.roll(s, upright, forward, -CHECK)?.map(|b| -b) else { return Ok(None) };
        if back >= CHECK * 0.5 {
            return Ok(Some(back));
        }
        self.rest_at_edge()?;
        self.roll(s, upright, forward, back - CHECK)?;
        let now = self.now()?;
        self.rolled = None;
        Ok(self.went(base, &now, upright, forward)?.map(|b| -b))
    }

    /// Why nothing moves, as far as that is known.
    pub(super) fn stuck(&self) -> &'static str {
        if self.wheel_worked { UNPROVEN } else { STUCK }
    }

    /// One turn of the wheel by so many points along the direction, and how far the content went. None: it can't be told.
    pub(super) fn roll(&mut self, s: Spot, upright: bool, forward: bool, step: f64) -> Result<Option<f64>> {
        self.app_still_shows()?;
        let before = self.now()?;
        let signed = if forward { step } else { -step };
        let p = s.point();
        self.path.go(s.p);
        // AssistiveTouch's button is not cleared away for this: that would be a drag
        self.brings = Brings::Rows;
        let r = self.input(true, move |h| if upright { h.roll(p, 0.0, signed) } else { h.roll(p, signed, 0.0) });
        self.brings = Brings::Screen;
        r?;
        self.cause = Cause::Other;
        // iOS counts turns closer than this as one that gets faster
        self.settle_for(self.pace.launch)?;
        // on the Home Screen this may have opened Spotlight. If not, its text is needed again to measure by
        let (after, part) = self.whether_it_opened()?;
        if matches!(part, Part::Nothing) {
            // there is nothing to scroll for in there
            return Err(Error::new(Code::ProtectedScreen, HIDDEN));
        }
        self.rolled = Some(after.clone());
        let went = self.went(&before, &after, upright, forward)?;
        // a line or two can stand in any two screens
        let common = {
            let (a, b) = (self.lines(&before)?, self.lines(&after)?);
            let n = b.iter().filter(|l| l.text.chars().count() >= 3 && a.iter().any(|o| o.text == l.text)).count();
            n >= 3 && n * 4 >= b.len()
        };
        self.u.byhand.scrolled(&after, common && went.is_some_and(|w| w.abs() >= 1.0));
        self.u.not_by_hand(&after, self.ask.cancelled)?;
        Ok(went)
    }

    pub(super) fn scroll_to(&mut self, t: &Target, asked: Option<Direction>, most: u32) -> Result<()> {
        // an app comes back where it was left, so without a direction it's down to the end and then all the way up
        let mut d = asked.unwrap_or(Direction::Down);
        let mut both = asked.is_none();
        let (mut end, mut n) = (false, 0);
        // the screen before the last step tells where the bars are, and so how far a step may go
        let (mut before, mut amount) = (None::<Frame>, STRIDE);
        loop {
            self.may_go_on()?;
            self.settle()?;
            let f = self.now()?;
            if let Some(b) = before.replace(f.clone())
                && size_of(&b) == size_of(&f)
                && !matches!(d, Direction::Left | Direction::Right)
            {
                let (was, lines, (w, h)) = (self.lines(&b)?, self.lines(&f)?, size_of(&f));
                let (size, pt) = ((w as f32, h as f32), vision::point_scale(w, h));
                let zone = crate::join::readable(&was, &lines, size, pt);
                amount = if zone == (0.0, size.1) { STRIDE } else { (crate::join::stride(zone, &lines, pt) / size.1) as f64 };
            }
            let miss = match self.look(t, &f)? {
                // the words in another line are no row to stop at
                Look::One(r, false) => pick::brief(self.lines(&f)?.iter().filter(|l| r.iou(&l.bounds) > 0.0).map(|l| l.text.clone()).collect()),
                Look::One(r, true) => {
                    let h = size_of(&f).1 as f32;
                    // half under a bar: one small step more
                    let on = if r.y < h * EDGE.0 { Direction::Up } else { Direction::Down };
                    let hidden = r.y < h * EDGE.0 || r.bottom() > h * 0.95;
                    // there is no more in the direction it was scrolled to the end
                    if hidden && matches!(d, Direction::Up | Direction::Down) && !(end && on == d) {
                        self.scroll(on, 0.2, None, 20.0)?;
                    }
                    return Ok(());
                }
                Look::Many(_) => return self.locate(t, Duration::ZERO, false).map(drop),
                Look::Locked => return Err(locked()),
                Look::None(c) => c,
            };
            let what = t.text.as_deref().unwrap_or("the image");
            // the page's own heading comes first: the list may be another one than the agent thinks
            let miss = pick::brief(heading(&self.lines(&f)?, &f).into_iter().chain(miss).collect());
            if end && both {
                (d, both, end, n) = (Direction::Up, false, false, 0);
            }
            if end {
                let ends = if asked.is_none() { "both of its ends" } else { "its end" };
                return Err(Error::new(Code::TargetNotFound, format!("'{what}' is not in this list: it was scrolled to {ends}")).closest(miss).next("it isn't in this list under that name: look with `screen`, then try other words or another page."));
            }
            if n == most {
                return Err(Error::new(Code::TargetNotFound, format!("'{what}' did not show up after {most} scrolls")).closest(miss).next("look with `screen`, and `scroll_to` again from there only if the list goes on."));
            }
            // what a step is off by, the next one looks at anyway
            n += 1;
            end = match self.scroll(d, amount, None, 80.0)? {
                Moved::Yes => false,
                Moved::No | Moved::ToTheEnd => true,
                Moved::Stuck => return Err(Error::new(Code::TargetNotFound, format!("'{what}' was not found, and {}", self.stuck())).closest(miss)),
            };
        }
    }
}
