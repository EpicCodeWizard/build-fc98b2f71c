//! Pictures as they come in, and when the screen has come to rest.

use super::*;

/// How much of the picture changed, 0 to 1.
pub(crate) fn share(a: &Frame, b: &Frame) -> f32 {
    if size_of(a) != size_of(b) {
        return 1.0;
    }
    vision::changed_boxes(Thumb::of(&**a), Thumb::of(&**b)).iter().map(Rect::area).sum::<f32>() / (size_of(b).0 * size_of(b).1) as f32
}

/// The same lines but for a few, such as a widget's.
pub(crate) fn alike(a: &[TextLine], b: &[TextLine]) -> bool {
    let words = |v: &[TextLine]| v.iter().map(|l| l.text.clone()).collect::<HashSet<_>>();
    let (a, b) = (words(a), words(b));
    a.is_empty() && b.is_empty() || !a.is_empty() && a.intersection(&b).count() * 5 >= a.union(&b).count() * 4
}

/// What the screen calls itself: the line in the middle of the bar at the top, or a large one below it.
pub(super) fn heading(lines: &[TextLine], f: &Frame) -> Option<String> {
    let (w, h) = (size_of(f).0 as f32, size_of(f).1 as f32);
    let top = |l: &&TextLine| l.bounds.y > h * 0.05 && l.bounds.y < h * 0.2;
    let middle = lines.iter().filter(top).find(|l| (l.bounds.center().0 - w / 2.0).abs() < w * 0.04);
    let large = || lines.iter().filter(top).max_by(|a, b| a.bounds.h.total_cmp(&b.bounds.h));
    middle.or_else(large).map(|l| l.text.clone())
}

pub(super) fn is_locked(lines: &[TextLine], f: &Frame) -> bool {
    vision::is_lock_screen(lines, f.planes().height)
}

/// What a note calls the thing that was tapped.
fn on(label: &str) -> String {
    if label.is_empty() { String::new() } else { format!(" on '{label}'") }
}

/// Said where a tap changed nothing but its own place.
pub(super) const COMING: &str = "Only what was tapped looks different so far. If it opens a page, that may still be coming";

impl Exec<'_> {
    pub(super) fn feed(&mut self, f: Frame) {
        match &self.last {
            Some(l) if l.id() == f.id() => return,
            Some(l) if !differs(&**l, &*f, &self.path) => {}
            Some(l) => {
                self.restless = f.at();
                if !at_rest(&**l, &*f, &self.path) {
                    self.moved = f.at();
                }
            }
            // the first picture of a call: it may be old, and then nothing moved since
            None => (self.restless, self.moved) = (f.at(), f.at()),
        }
        self.last = Some(f);
    }

    /// The next picture, waiting up to `most`. False when none came.
    pub(super) fn pump(&mut self, most: Duration) -> Result<bool> {
        self.check()?;
        self.keep_going();
        let after = self.last.as_ref().map_or(0, |f| f.id());
        let t = Instant::now();
        let f = self.u.eyes.newer(after, most.min(Duration::from_millis(50)));
        self.clock.wait += t.elapsed();
        if self.u.eyes.state() == VideoState::Lost {
            return Err(capture_lost());
        }
        let came = f.map(|f| self.feed(f)).is_some();
        Ok(came)
    }

    /// What the phone shows at this moment. Waits while the pictures are behind, however slow this PC is: a picture that
    /// is late, or none at all, says nothing. Whoever concludes that something did not happen asks this first.
    pub(super) fn now(&mut self) -> Result<Frame> {
        self.check()?;
        match self.u.eyes.state() {
            VideoState::Lost => return Err(capture_lost()),
            VideoState::Black => {
                if self.black_since.get_or_insert_with(Instant::now).elapsed() > self.pace.black {
                    return Err(protected());
                }
            }
            _ => self.black_since = None,
        }
        let f = match self.u.eyes.latest() {
            Some(f) => f,
            None => self.u.picture(self.ask.cancelled)?,
        };
        let f = self.u.since_open(f, self.ask.cancelled)?;
        // also what somebody else found first
        if self.u.unasked_cover(&f)? | self.u.is_news() {
            self.u.no_switcher()?;
            if !self.leaving {
                return Err(Error::new(Code::ProtectedScreen, crate::searching::HIDDEN));
            }
        }
        self.feed(f.clone());
        if size_of(&f) != self.rotated_for {
            self.rotated_for = size_of(&f);
            self.u.host.fit(&self.u.udid, self.rotated_for.0, self.rotated_for.1);
            self.hands.set_rotation(self.u.turns(&f));
        }
        Ok(f)
    }

    /// Asked before a step keeps a picture, or what was read from one: waits until nothing on it can be half way in, and until cards are
    /// told from the app switcher. `since`: for something from more than one picture.
    pub(super) fn may_keep(&self, f: &Frame, since: Option<Instant>) -> Result<When> {
        if !(false) { self.u.last_look(Some(f), self.ask.cancelled)?; }
        let w = When { from: since.unwrap_or(f.at()).min(f.at()), to: f.at(), knew: self.u.spotlight.load(SeqCst), settled: true };
        self.core.may_leave(self.ask.client.id, self.u, &w)?;
        Ok(w)
    }

    /// The same for what comes of a wait or a check, which waits for nothing more.
    pub(super) fn made_now(&self) -> When {
        let t = self.last.as_ref().map_or_else(Instant::now, |f| f.at());
        When { from: t, to: t, knew: self.u.spotlight.load(SeqCst), settled: false }
    }

    /// The same, but never a black one: that nothing is on it says nothing.
    pub(super) fn visible(&mut self) -> Result<Frame> {
        loop {
            let f = self.now()?;
            if self.u.eyes.state() != VideoState::Black {
                return Ok(f);
            }
            // `now` gives up on it after a while
            self.pump(Duration::from_millis(50))?;
        }
    }

    /// The screen answered the last input: something changed that is more than the thing touched lighting up.
    pub(super) fn answered(&self, base: &Frame) -> bool {
        let Some(now) = self.last.as_ref().filter(|l| l.id() > base.id()) else { return false };
        let Some(v) = changes(Thumb::of(&**base), &**now, &self.path) else { return true };
        self.is_answer(&v, base, now)
    }

    /// These changes since `base` are more than the thing touched lighting up.
    pub(super) fn is_answer(&self, v: &[Rect], base: &Frame, now: &Frame) -> bool {
        let pt = vision::point_scale(size_of(now).0, size_of(now).1);
        match self.cause {
            Cause::Text => !v.is_empty(),
            Cause::Other => !v.is_empty() && !at_rest(&**base, &**now, &self.path),
            // carets and clocks elsewhere are smaller than this, and a row or button that lights up isn't taller
            Cause::Tap(_) => v.iter().any(|r| r.w.max(r.h) >= 40.0 * pt && !self.is_touched(r, now)),
        }
    }

    /// The place looks different, apart from `pressed` in it: that can light up, and our pointer lies there. Words that were not
    /// read in one picture are no proof that something is gone.
    pub(super) fn looks_other(&self, was: &Frame, now: &Frame, place: Rect, pressed: Rect) -> bool {
        if size_of(was) != size_of(now) {
            return true;
        }
        let pressed = pressed.grow(12.0 * vision::point_scale(size_of(now).0, size_of(now).1));
        // the caret of a field is far smaller than this, and the title of another question larger
        let rest = |r: &Rect| {
            let r = r.intersect(&place);
            r.area() - r.intersect(&pressed).area()
        };
        vision::changed_boxes(Thumb::of(&**was), Thumb::of(&**now)).iter().map(rest).sum::<f32>() > 0.02 * rest(&place)
    }

    /// Where the finger is, and no taller than a row or a button.
    pub(super) fn is_touched(&self, r: &Rect, f: &Frame) -> bool {
        let pt = vision::point_scale(size_of(f).0, size_of(f).1);
        matches!(self.cause, Cause::Tap(p) if crate::motion::touched(r, p, pt))
    }

    /// How long after a tap at `p` its page may still come: longer while the row stays lit, and not at all once something
    /// else changed. A small button that lights up can't be told from a box that was ticked.
    pub(super) fn unanswered(&self, before: &Frame, now: &Frame, p: (f32, f32)) -> Duration {
        let Some(v) = changes(Thumb::of(&**before), &**now, &self.path) else { return Duration::ZERO };
        let pt = vision::point_scale(size_of(now).0, size_of(now).1);
        let wide = v.iter().fold(Rect::default(), |a, b| a.union(b)).w > size_of(now).0 as f32 * 0.5;
        match v.is_empty() {
            true => self.pace.better,
            _ if wide && v.iter().all(|r| crate::motion::in_row(r, p, pt)) => self.pace.settle_most,
            _ if v.iter().all(|r| crate::motion::touched(r, p, pt)) => self.pace.better,
            _ => Duration::ZERO,
        }
    }

    /// How long the screen may take to start answering. On a phone an app was busy with its next page for 0.75 s after a tap,
    /// and all that time the old one stood there, tapped row and all.
    fn patience(&self, base: &Frame) -> Duration {
        let (Cause::Tap(p), Some(now)) = (self.cause, &self.last) else { return self.pace.no_reaction };
        // `base` can show the row lit already, or the new page
        self.unanswered(self.prior.as_ref().unwrap_or(base), now, p).max(self.pace.no_reaction)
    }

    /// After an input: until the screen starts to answer, or it's clear that it won't. Gives the time that settling counts
    /// from: that of the input, or of an answer that came late.
    pub(super) fn reaction(&mut self) -> Result<Option<Instant>> {
        let Some((base, since)) = self.acted.take() else { return Ok(None) };
        self.may_come = None;
        let t = Instant::now();
        let mut sure = false;
        let mut late = false;
        while !self.answered(&base) {
            let left = self.patience(&base).saturating_sub(since.elapsed());
            sure &= left.is_zero();
            late = matches!(self.cause, Cause::Tap(_)) && since.elapsed() >= self.pace.no_reaction;
            if left.is_zero() && !sure {
                sure = true;
                match self.now() {
                    Err(e) if e.code != Code::ProtectedScreen => return Err(e),
                    _ => continue,
                }
            }
            if left.is_zero() {
                // not even a highlight: the tap went nowhere, or the thing doesn't do anything
                // `base` may be late enough to show the effect already, so the picture from before the tap counts too
                let same = |a: &Frame| self.last.as_ref().is_some_and(|l| !differs(&**a, &**l, &self.path));
                let nothing = same(&base) && self.prior.as_ref().is_some_and(same) && self.changed_below() != Some(true);
                // parking the pointer is looked at again after the last input, which counts once
                if nothing && self.idle.last() != Some(&self.acted_step) {
                    self.idle.push(self.acted_step);
                    if let Cause::Tap(p) = self.cause
                        && self.pointer_came(&base, p)
                    {
                        self.silent.push(self.acted_step);
                    }
                }
                if let (Cause::Tap(p), Some(l)) = (self.cause, self.label.take()) {
                    let waited = self.patience(&base) > self.pace.no_reaction;
                    if nothing && self.changed_below().is_none() {
                        self.below = Some(Below { p, label: l, step: self.acted_step, away: self.away.clone().filter(|_| self.away_clear) });
                    } else if nothing {
                        self.notes.push(format!("Nothing on the screen changed after the tap{}", on(&l)));
                    }
                    // what follows in the batch answers it. Only at its end somebody has to know
                    self.may_come = (nothing || waited).then_some((p, since, !nothing));
                }
                late = false;
                break;
            }
            self.pump(left)?;
        }
        self.label = None;
        self.core.trace.since(Stage::React, t);
        Ok(Some(if late { Instant::now() } else { since }))
    }

    /// The place that was tapped looks different. None: our pointer lies over it. A tick is no larger than that, and two pictures
    /// with the pointer differ by themselves while it comes to rest, so only what is larger tells anything then.
    fn changed_below(&self) -> Option<bool> {
        let (Cause::Tap(p), Some(now)) = (self.cause, &self.last) else { return Some(false) };
        let away = self.away.as_ref().filter(|a| self.away_clear && size_of(a) == size_of(now))?;
        let pt = vision::point_scale(size_of(now).0, size_of(now).1);
        // changes come in blocks of 8 pixels
        let most = if self.path.covers(p, pt) { DISC * pt + 24.0 } else { 0.0 };
        let changed = vision::changed_boxes(Thumb::of(&**away), Thumb::of(&**now)).iter().any(|r| crate::motion::touched(r, p, pt) && r.w.max(r.h) > most);
        if changed { Some(true) } else { (most == 0.0).then_some(false) }
    }

    /// Whether a tap changed what lay below our pointer, now that the pointer is elsewhere, or may never be. True: it did, and
    /// nothing else on the screen.
    pub(super) fn look_below(&mut self) -> bool {
        let Some(u) = self.below.take() else { return false };
        let answered = |x: &mut Self| {
            x.idle.retain(|s| *s != u.step);
            x.silent.retain(|s| *s != u.step);
        };
        if let (Some(away), Some(now)) = (&u.away, self.last.clone())
            && size_of(away) == size_of(&now)
        {
            let pt = vision::point_scale(size_of(&now).0, size_of(&now).1);
            // the picture can be older than the pointer's way to the next place
            let still = vision::find_pointer(&away.planes(), &now.planes(), Some((u.p, 30.0 * pt))).is_some_and(|d| (d.center.0 - u.p.0).hypot(d.center.1 - u.p.1) < 3.0 * pt);
            if !self.path.covers(u.p, pt) && !still {
                let here = |r: &Rect| crate::motion::touched(r, u.p, pt);
                if changes(Thumb::of(&**away), &*now, &self.path).is_none_or(|v| v.iter().any(|r| !here(r))) {
                    // something else came after the time for it was over
                    answered(self);
                    return false;
                }
                if vision::changed_boxes(Thumb::of(&**away), Thumb::of(&*now)).iter().any(here) {
                    answered(self);
                    return true;
                }
                self.notes.push(format!("Nothing on the screen changed after the tap{}", on(&u.label)));
                return false;
            }
        }
        self.notes.push(format!("Nothing else on the screen changed after the tap{}. The pointer lies over that place, so look whether it did", on(&u.label)));
        false
    }

    /// Some picture since shows a change where the pointer was sent: the capture is alive, and our input arrives.
    fn pointer_came(&self, base: &Frame, p: (f32, f32)) -> bool {
        let Some(away) = &self.away else { return false };
        let here = |f: &Frame| {
            let pt = vision::point_scale(size_of(f).0, size_of(f).1);
            size_of(f) == size_of(away) && vision::changed_boxes(Thumb::of(&**away), Thumb::of(&**f)).iter().any(|r| r.grow(10.0 * pt).contains(p))
        };
        [self.prior.as_ref(), Some(base), self.last.as_ref()].into_iter().flatten().any(here)
    }

    /// Until the screen changed and then held still. Spinners and carets don't hold it up for long.
    pub(super) fn settle(&mut self) -> Result<()> {
        self.settle_for(self.pace.still)
    }

    pub(super) fn settle_for(&mut self, rest: Duration) -> Result<()> {
        let since = self.reaction()?.unwrap_or_else(Instant::now);
        match self.now() {
            Err(e) if e.code != Code::ProtectedScreen => return Err(e),
            _ => {}
        }
        let t = Instant::now();
        loop {
            let still = self.moved.elapsed() >= rest;
            let quiet = self.restless.elapsed() >= self.pace.still || since.elapsed() >= self.pace.no_reaction;
            let most = since.elapsed() >= self.pace.settle_most;
            if still && quiet || most {
                // no picture for a while only means rest when none is on its way
                let id = self.last.as_ref().map(|f| f.id());
                match self.now() {
                    Err(e) if e.code != Code::ProtectedScreen => return Err(e),
                    Ok(f) if !most && Some(f.id()) != id => continue,
                    _ => break,
                }
            }
            self.pump(Duration::from_millis(10))?;
        }
        self.core.trace.since(Stage::Settle, t);
        Ok(())
    }

    /// The text of this picture, as actions and answers may use it: of an open Spotlight only what `spotlight_part` leaves.
    pub(super) fn lines(&mut self, f: &Frame) -> Result<Arc<Vec<TextLine>>> {
        let all = self.all_lines(f)?;
        Ok(match self.spotlight_part(f)? {
            Part::All => all,
            Part::Upper(r) => Arc::new(all.iter().filter(|l| l.bounds.bottom() <= r.bottom()).cloned().collect()),
            Part::Nothing => Arc::default(),
        })
    }

    /// All of it, for finding out where the phone is. None of this may get into an answer.
    pub(super) fn all_lines(&mut self, f: &Frame) -> Result<Arc<Vec<TextLine>>> {
        let t = Instant::now();
        let r = self.u.read(f);
        self.clock.vision += self.core.trace.since(Stage::Read, t);
        r
    }

    pub(super) fn encode<R>(&mut self, f: impl FnOnce(&Unit) -> Result<R>) -> Result<R> {
        let t = Instant::now();
        let r = f(self.u);
        self.clock.encode += self.core.trace.since(Stage::Encode, t);
        r
    }
}
