//! Input: where a finger goes, and that what it is meant for is still there.

use super::*;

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

pub(super) fn stale() -> Error {
    Error::new(Code::StaleFrame, "The screen changed at that spot since it was looked at, so nothing was pressed. Look at the new image")
}

/// So close to the side, as a part of the width, a finger that came sideways must not end by itself: a row of a list
/// carries out what lies behind it there, such as Delete. On a phone 428 points wide, after half the width, it did at 0.2
/// and nearer, and at 0.25 never (0 of 20). That is close, and a narrower phone may count points: hence the margin.
pub(super) const ROW_END: f64 = 0.35;

/// Refuses a way sideways that ends where rows carry out their action, unless that was agreed to.
pub(super) fn row_safe(a: Point, b: Point, size: (u32, u32), confirm: bool) -> Result<()> {
    let (dx, dy) = ((b.0 - a.0) * size.0 as f64, (b.1 - a.1) * size.1 as f64);
    // slanted ways count: the list decides at the start of one which it is
    let sideways = dx.abs() > dy.abs() * 0.5;
    // from the very edge it is the way back
    let back = dx > 0.0 && a.0 < 0.03;
    // a hair of rounding is no way into it
    let end = if dx < 0.0 { b.0 } else { 1.0 - b.0 };
    if confirm || !sideways || back || end >= ROW_END - 0.002 {
        return Ok(());
    }
    Err(Error::new(Code::NotPermitted, "Nothing was sent: a finger that ends so near the side of the screen can run a list row's action at once, such as Delete or Archive. To only show a row's actions, use `swipe` with the row as `from` and no `distance`, then tap one. For a slider, repeat with `confirm: true`. On anything that could delete or archive, ask the user first"))
}

impl Exec<'_> {
    /// Where a drag goes. A short one is exact only when iOS took the mice, which a scroll that moved something has shown.
    /// Without that it is refused: a detour would run a slider through other values. Nothing is turned here to find out, as a
    /// wheel over a picker changes its value (measured: 12 of 18).
    pub(super) fn drag_goal(&mut self, from: &Target, to: &Target, find: Duration) -> Result<Spot> {
        let b = self.locate(to, find, false)?;
        if self.u.mouse() == Mouse::Taken {
            return Ok(b);
        }
        let a = self.locate(from, find, false)?;
        let far = (b.p.0 - a.p.0).hypot(b.p.1 - a.p.1) / vision::point_scale(a.size.0, a.size.1);
        if far >= NO_TAP {
            return Ok(b);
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
        // before it goes out: whatever happens to this call, it is known then
        lock(&self.live.0).step(self.step, State::Running, true);
        self.send(long, f)
    }

    pub(super) fn send(&mut self, long: bool, f: impl FnOnce(&dyn Hands) -> Result<()> + Send) -> Result<()> {
        self.check()?;
        self.sending = true;
        let r = self.send_now(long, f);
        self.sending = false;
        r
    }

    fn send_now(&mut self, long: bool, f: impl FnOnce(&dyn Hands) -> Result<()> + Send) -> Result<()> {
        let t = Instant::now();
        if !self.touched {
            self.core.trace.add(Stage::FirstInput, self.ask.at.elapsed());
        }
        self.touched = true;
        // not before: an action looks at the screen first, which would take the mark down again
        self.u.input_begins(self.may_open.then_some(self.opens));
        let had = std::mem::replace(&mut self.sent, true);
        self.prior = self.last.clone();
        let hands = self.hands.clone();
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
                        Err(mpsc::RecvTimeoutError::Timeout) if self.check().is_err() => hands.release_all(),
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Err(mpsc::RecvTimeoutError::Disconnected) => return Err(Error::new(Code::Internal, "The input failed")),
                    }
                }
            })
        } else {
            f(&*hands)
        };
        self.u.note_input();
        self.clock.input += self.core.trace.since(Stage::Input, t);
        if r.as_ref().is_err_and(|e| matches!(e.code, Code::UntypableText | Code::BadRequest | Code::NotPermitted | Code::PhoneNotReady)) {
            // refused before anything left
            self.sent = had;
        }
        r.map_err(|e| self.blame(e))?;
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
        self.press_at(s, long, f)
    }

    /// Brings the pointer to a target, ready to press. The way there takes longer than a popup needs to come up, so
    /// the place is checked again on arrival. What follows has to be the press itself.
    pub(super) fn arrive(&mut self, t: &Target, most: Duration) -> Result<Spot> {
        let s = self.locate(t, most, true)?;
        self.arrive_at(s)?;
        Ok(s)
    }

    pub(super) fn arrive_at(&mut self, s: Spot) -> Result<()> {
        self.reach(&[s.point()], s.size)?;
        // reading takes a while, so before the place is checked for the last time
        self.look_first()?;
        if self.clear_button(s)? {
            // the button was over it, so the picture it was chosen on doesn't fit any more
            self.basis = Some(Basis::Seen(self.now()?));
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
        self.path.go(s.p);
        let (p, had) = (s.point(), self.sent);
        let r = self.send(false, move |h| h.point(p));
        self.sent = had;
        r?;
        // a pointer on its way is no input that the screen answers
        self.acted = None;
        self.same_place(s)
    }

    /// Whether the place under the pointer is still the one that was chosen.
    fn same_place(&mut self, s: Spot) -> Result<bool> {
        let p = s.point();
        let Some(basis) = self.basis.clone() else { return Ok(true) };
        let sent = Instant::now();
        loop {
            let f = self.now()?;
            let t = Instant::now();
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
        self.path.go(s.p);
        let was = self.may_open;
        self.may_open |= self.on_search(s);
        let p = s.point();
        let r = self.input(long, move |h| f(h, p));
        self.may_open = was;
        r?;
        self.cause = Cause::Tap(s.p);
        Ok(())
    }

    /// What a swipe sideways at this place led to. A row with nothing behind it takes one for a tap, as on a phone 2 times
    /// of 2, and opens its page: then nothing that was planned for this screen may follow.
    pub(super) fn after_a_swipe(&mut self, before: &Frame, p: (f32, f32)) -> Result<()> {
        self.cause = Cause::Tap(p);
        let size = size_of(before);
        let pt = vision::point_scale(size.0, size.1);
        // a row can stay lit for most of a second before its page comes
        let end = Instant::now() + Duration::from_millis(1200);
        let mut row = false;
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
            if page {
                return Err(Error::new(Code::StaleFrame, "The swipe was sent, and another page came, or most of the screen moved: it may have opened the row instead of showing its buttons. Nothing more was sent. Look before you go on. To turn pages, leave out `from`"));
            }
            row = v.is_some_and(|v| v.iter().any(|r| !far(r)));
        }
        self.notes.push(if row { "Something changed at that height: a row's buttons may be open. Look, and tap one by its name" } else { "Nothing changed after this swipe" }.into());
        Ok(())
    }
}
