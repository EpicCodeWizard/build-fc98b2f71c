//! A finger that stays down while the caller looks at the picture and decides how to go on: wheels,
//! sliders, cards, rows that are carried.
//!
//! However it ends, the finger comes up, and neither as a tap nor in motion. `release_all`, the watchdog and
//! a failed report do that in place and at once; a [`Hold`] that is dropped
//! goes back to its start first.
//! All of this needs a phone that takes our mice: where it lost them, moves arrive with gaps. Only the
//! picture shows that (nothing followed), and then `lift_lost` is the end to use.

use phone::{Carried, Fingers, Grip, Hold, Out, Seen};

use super::*;

/// Less than this from its start the finger may still count as a tap, in points. Measured: 10.
const TAP: f64 = 12.0;
/// So far out and back, and it is none any more. What scrolls moves by the few points beyond the slop.
const RUB: f64 = 16.0;
/// Far enough from its start to be no tap even where moves get lost, in points. Measured.
const FAR: f64 = 150.0;
/// The edges of the screen have gestures of their own, in points.
const EDGE: f64 = 20.0;
/// A thing goes at most this much further than the finger, as long as its scale isn't known: Display Zoom and turned
/// or stretched controls. A guess with room.
const SCALE_MOST: f64 = 1.25;
/// Kept free before the watchdog, for a way back and a quiet end.
const END: Duration = Duration::from_millis(1500);
/// A quiet end in place takes no longer, whatever the link does.
const END_MOST: Duration = Duration::from_millis(500);
/// From press to press of a tap and the drag after it. Measured: 450 ms counts, 465 don't.
const TWICE: Duration = Duration::from_millis(400);

/// The held finger as the wire knows it, in the pointer's axes.
#[derive(Clone, Copy)]
pub(super) struct Held {
    id: u64,
    start: Point,
    /// The furthest it was from the start, in points.
    far: f64,
    /// Where it goes so as not to be a tap, and whether it comes back.
    out: Point,
    back: bool,
    /// It rests, and iOS has seen that.
    calm: bool,
    /// How long that takes.
    rest: Duration,
}

impl Held {
    pub(super) fn went(&mut self, at: Point, points: (f64, f64)) {
        self.far = self.far.max(apart(self.start, at, points));
        self.calm = false;
    }

    /// `by` points from `at` towards the start, so that a trembling finger never passes the place it was sent to.
    fn off(&self, at: Point, by: f64, points: (f64, f64)) -> Point {
        let to = if apart(at, self.start, points) > 0.0 { self.start } else { self.out };
        let far = apart(at, to, points);
        if far == 0.0 { at } else { along(at, to, by / far) }
    }
}

fn apart(a: Point, b: Point, points: (f64, f64)) -> f64 {
    ((a.0 - b.0) * points.0).hypot((a.1 - b.1) * points.1)
}

fn along(a: Point, b: Point, k: f64) -> Point {
    (a.0 + (b.0 - a.0) * k, a.1 + (b.1 - a.1) * k)
}

impl Inner {
    /// Before the button comes up without a call that could take care: no tap, no speed.
    pub(super) fn quiet(&self, w: &mut Wire) {
        let (Some(h), Some(at)) = (w.held.take(), w.at) else { return };
        if w.buttons == 0 || !self.sink.ready() {
            return;
        }
        let t = self.tuning();
        let (event, end) = (self.event(&t), Instant::now() + END_MOST);
        let (mut places, mut stay) = (Vec::new(), at);
        if h.far < TAP {
            // the short way out from where it is now
            const N: usize = 5;
            let to = if h.back { h.out } else { h.off_to_out(at) };
            places.extend((1..=N).map(|i| along(at, to, eased(i, N, false))));
            stay = to;
            if h.back {
                places.extend((1..=N).map(|i| along(to, h.start, eased(i, N, false))));
                stay = h.start;
            }
        }
        if !h.calm || !places.is_empty() {
            places.extend(tremble(&t, h.rest, event).into_iter().map(|by| h.off(stay, by, t.points)));
        }
        for p in places {
            let next = w.last.map_or_else(Instant::now, |l| l + event);
            if next > end {
                break;
            }
            std::thread::sleep(next.saturating_duration_since(Instant::now()));
            w.last = Some(Instant::now());
            w.at = Some(p);
            if self.sink.send(w.pointer()).is_err() {
                break;
            }
        }
        if let Some(l) = w.last {
            // the last report gets its own connection event
            std::thread::sleep((l + event).min(end).saturating_duration_since(Instant::now()));
        }
    }

    /// A finger that rests for long goes on telling where it is, or the pointer falls asleep under it.
    pub(super) fn heartbeat(&self) {
        let mut w = lock(&self.wire);
        let (Some(h), Some(at), Some(last)) = (w.held, w.at, w.last) else { return };
        let t = self.tuning();
        let every = t.wake_after / 2;
        if last.elapsed() < every {
            return self.arm(last + every);
        }
        for p in [h.off(at, t.tremble, t.points), at] {
            w.at = Some(p);
            w.last = Some(Instant::now());
            if self.sink.send(w.pointer()).is_err() {
                w.unsure = true;
                drop(w);
                return self.release_all();
            }
            std::thread::sleep(self.event(&t));
        }
        self.arm(Instant::now() + every);
    }
}

impl Held {
    /// Aside from where the finger is, not from where it began: a slider keeps the value it has.
    fn off_to_out(&self, at: Point) -> Point {
        let p = (at.0 + self.out.0 - self.start.0, at.1 + self.out.1 - self.start.1);
        (p.0.clamp(0.0, 1.0), p.1.clamp(0.0, 1.0))
    }
}

impl Op<'_> {
    fn held(&self) -> Result<Held> {
        lock(&self.i.wire).held.ok_or_else(gone)
    }

    /// Presses, and from here on the finger comes up quietly whatever happens.
    fn grip(&self, id: u64, start: Point, out: Point, back: bool, rest: Option<Duration>) -> Result<()> {
        lock(&self.i.wire).held = Some(Held { id, start, far: 0.0, out, back, calm: true, rest: rest.unwrap_or(self.t.still) });
        let r = self.button(LEFT);
        if r.is_ok() {
            self.i.arm(Instant::now() + self.t.wake_after / 2);
        }
        r
    }

    /// Eased from rest to rest, with a tremble at the end, so that a release has no speed at any time after.
    fn glide(&self, path: &Path, took: Duration) -> Result<()> {
        let event = self.event();
        let n = (took.as_micros() / event.as_micros()).max(2) as usize;
        let mut beat = Beat::new((took / n as u32).max(event));
        for i in 1..=n {
            beat.wait(self)?;
            self.place(path.at(eased(i, n, false)))?;
        }
        self.tremble(path.at(1.0))
    }

    fn tremble(&self, at: Point) -> Result<()> {
        let h = self.held()?;
        let mut beat = Beat::new(self.event());
        for by in tremble(&self.t, h.rest, beat.every) {
            beat.wait(self)?;
            self.place(h.off(at, by, self.t.points))?;
        }
        beat.wait(self)?;
        if let Some(h) = &mut lock(&self.i.wire).held {
            h.calm = true;
        }
        Ok(())
    }

    /// Up, by whatever way makes it no tap.
    fn let_go(&self) -> Result<()> {
        let h = self.held()?;
        if h.far < TAP {
            let at = lock(&self.i.wire).at.unwrap_or(h.start);
            let path = if h.back { vec![at, h.out, h.start] } else { vec![at, h.off_to_out(at)] };
            self.glide(&Path::new(path, self.t.aspect()).ok_or_else(gone)?, self.t.scroll_time[1].1)?;
        } else if !h.calm {
            self.tremble(lock(&self.i.wire).at.unwrap_or(h.start))?;
        }
        self.button(0)
    }
}

fn gone() -> Error {
    Error::new(Code::Cancelled, "The finger was lifted already: it was stopped, or down for too long.")
}

/// The picture as the finger sees it: its size in points, and how it is turned.
#[derive(Clone, Copy)]
struct Glass {
    size: [f64; 2],
    turns: u8,
}

impl Glass {
    fn of(op: &Op) -> Glass {
        let (w, h) = op.t.points;
        let turns = op.i.rotation.load(Ordering::Relaxed);
        Glass { size: if turns % 2 == 1 { [h, w] } else { [w, h] }, turns: if op.t.axes_turn { 0 } else { turns } }
    }

    fn pt(&self, p: Point) -> [f64; 2] {
        [p.0 * self.size[0], p.1 * self.size[1]]
    }

    fn axes(&self, p: [f64; 2]) -> Point {
        unturn((p[0] / self.size[0], p[1] / self.size[1]), self.turns)
    }

    /// Nearest to an edge, less than nothing outside.
    fn margin(&self, p: [f64; 2]) -> f64 {
        p[0].min(p[1]).min(self.size[0] - p[0]).min(self.size[1] - p[1])
    }

    fn start(&self, p: Point) -> Result<[f64; 2]> {
        real(&p)?;
        let at = self.pt(p);
        if self.margin(at) < EDGE {
            return Err(bad(format!("Within {EDGE} points of an edge iOS may take the finger for a gesture of its own, so nothing was pressed.")));
        }
        Ok(at)
    }

    /// `by` points along one axis, on the side with more room.
    fn aside(&self, at: [f64; 2], axis: usize, by: f64) -> [f64; 2] {
        let mut p = at;
        p[axis] = if at[axis] > self.size[axis] / 2.0 { (at[axis] - by).max(STROKE_END) } else { (at[axis] + by).min(self.size[axis] - STROKE_END) };
        p
    }
}

/// A finger that is down.
struct Down {
    i: Arc<Inner>,
    t: Arc<Tuning>,
    id: u64,
    epoch: u64,
    since: Instant,
    glass: Glass,
    grip: Grip,
    start: [f64; 2],
    /// From the start, in points of the picture.
    off: [f64; 2],
    slop: f64,
    /// The side the first move went to: the slop lies there until the finger lifts.
    side: f64,
    /// Points the thing goes for one of the finger's.
    scale: f64,
    /// Finger and thing at the first look and at the last.
    looks: Option<[(f64, f64); 2]>,
    scaled: bool,
    open: bool,
}

impl Down {
    fn new(i: &Arc<Inner>, p: Point, grip: Grip) -> Result<Down> {
        let (axis, slop) = (grip.axis as usize, grip.slop.unwrap_or(i.tuning().slop));
        if !(slop.is_finite() && (0.0..=50.0).contains(&slop) && grip.speed.is_finite() && grip.speed >= 20.0) {
            return Err(bad("Such a grip makes no sense."));
        }
        let op = i.op()?;
        let glass = Glass::of(&op);
        let start = match glass.start(p) {
            Ok(s) => s,
            Err(e) => return op.done().and(Err(e)),
        };
        let (out, back) = match grip.out {
            Out::Rub => (glass.aside(start, axis, RUB), true),
            Out::Aside => (glass.aside(start, 1 - axis, FAR), false),
        };
        let id = i.holds.fetch_add(1, Ordering::Relaxed);
        op.lift()?;
        op.go(glass.axes(start))?;
        op.grip(id, glass.axes(start), glass.axes(out), back, grip.rest)?;
        let (t, epoch) = (op.t.clone(), op.epoch);
        op.done()?;
        Ok(Down { i: i.clone(), t, id, epoch, since: Instant::now(), glass, grip, start, off: [0.0; 2], slop, side: 0.0, scale: 1.0, looks: None, scaled: false, open: true })
    }

    fn op(&self) -> Result<Op<'_>> {
        let op = Op { i: &self.i, t: self.t.clone(), epoch: self.epoch, _line: lock(&self.i.ops), done: false };
        let ours = lock(&self.i.wire).held.is_some_and(|h| h.id == self.id);
        if let Err(e) = op.check().and(if ours { Ok(()) } else { Err(gone()) }) {
            // what is down now, if anything, is another call's
            return op.done().and(Err(e));
        }
        Ok(op)
    }

    fn axis(&self) -> usize {
        self.grip.axis as usize
    }

    fn offset(&mut self, to: [f64; 2]) -> Result<()> {
        real(&(to[0], to[1]))?;
        let place = |o: [f64; 2]| [self.start[0] + o[0], self.start[1] + o[1]];
        // a hair for the sums
        if self.glass.margin(place(to)) < STROKE_END - 1e-6 {
            return Err(bad("There is no room for that on the screen: the finger didn't move."));
        }
        let far = (to[0] - self.off[0]).hypot(to[1] - self.off[1]);
        let took = self.t.time_of(far).max(Duration::from_secs_f64((far / self.grip.speed).min(60.0)));
        if took + self.grip.rest.unwrap_or(self.t.still) * 2 > self.left() {
            return Err(Error::new(Code::WaitTimeout, "The finger can't stay down long enough for that: it didn't move."));
        }
        let path = Path::new([self.off, to].map(|o| self.glass.axes(place(o))).into(), self.t.aspect()).ok_or_else(gone)?;
        let op = self.op()?;
        op.glide(&path, took)?;
        op.done()?;
        if self.side == 0.0 && to[self.axis()] != 0.0 {
            self.side = to[self.axis()].signum();
        }
        self.off = to;
        Ok(())
    }

    fn end(mut self: Box<Self>, how: impl FnOnce(&Op) -> Result<()>) -> Result<()> {
        self.open = false;
        let op = self.op()?;
        how(&op)?;
        op.done()
    }

    fn undo(&mut self) -> Result<()> {
        self.open = false;
        let (glass, start, off) = (self.glass, self.start, self.off);
        let op = self.op()?;
        if off != [0.0; 2] {
            let now = lock(&op.i.wire).at.ok_or_else(gone)?;
            op.glide(&Path::new(vec![now, glass.axes(start)], op.t.aspect()).ok_or_else(gone)?, op.t.time_of(off[0].hypot(off[1])).min(END / 2))?;
        }
        op.let_go()?;
        op.done()
    }
}

impl Hold for Down {
    fn finger(&self) -> (f64, f64) {
        (self.off[0], self.off[1])
    }

    fn left(&self) -> Duration {
        (self.t.max_hold.saturating_sub(END)).saturating_sub(self.since.elapsed())
    }

    fn room(&self) -> (f64, f64) {
        let (a, at) = (self.axis(), self.start[self.axis()] + self.off[self.axis()]);
        ((at - STROKE_END).max(0.0), (self.glass.size[a] - STROKE_END - at).max(0.0))
    }

    fn by(&mut self, dx_pt: f64, dy_pt: f64) -> Result<()> {
        self.offset([self.off[0] + dx_pt, self.off[1] + dy_pt])
    }

    fn to(&mut self, p: Point) -> Result<()> {
        let p = self.glass.pt(p);
        self.offset([p[0] - self.start[0], p[1] - self.start[1]])
    }

    fn content(&mut self, pt: f64) -> Result<()> {
        let mut off = self.off;
        let side = if self.side == 0.0 && pt != 0.0 { pt.signum() } else { self.side };
        off[self.axis()] = pt / self.scale + side * self.slop;
        self.offset(off)
    }

    fn approach(&mut self, pt: f64) -> Result<bool> {
        if self.scaled {
            return self.content(pt).map(|()| true);
        }
        let now = self.looks.map_or(0.0, |l| l[1].1);
        self.content(now + (pt - now) / SCALE_MOST)?;
        Ok(false)
    }

    fn followed(&mut self, content_pt: f64) -> bool {
        let f = self.off[self.axis()];
        if !content_pt.is_finite() || content_pt.abs() < 1.0 || content_pt.signum() != self.side {
            return false;
        }
        let first = self.looks.map_or((f, content_pt), |l| l[0]);
        if (f - first.0).abs() >= 20.0 {
            let k = (content_pt - first.1) / (f - first.0);
            if (0.5..=2.0).contains(&k) {
                (self.scale, self.scaled) = (k, true);
            }
        }
        self.slop = (f.abs() - content_pt.abs() / self.scale).clamp(0.0, 50.0);
        self.looks = Some([first, (f, content_pt)]);
        true
    }

    fn wait(&self, d: Duration) -> Result<()> {
        if d > self.left() {
            return Err(Error::new(Code::WaitTimeout, "The finger can't stay down that long."));
        }
        let op = self.op()?;
        op.rest(d)?;
        op.done()
    }

    fn lift(self: Box<Self>) -> Result<()> {
        self.end(|op| op.let_go())
    }

    fn lift_still(self: Box<Self>) -> Result<()> {
        self.end(|op| op.button(0))
    }

    fn lift_lost(self: Box<Self>) -> Result<()> {
        let (a, at) = (self.axis(), [self.start[0] + self.off[0], self.start[1] + self.off[1]]);
        let aside = if self.grip.out == Out::Aside { 1 - a } else { a };
        let to = self.glass.axes(self.glass.aside(at, aside, FAR));
        let took = self.t.time_of(FAR);
        self.end(|op| {
            let at = lock(&op.i.wire).at.ok_or_else(gone)?;
            op.glide(&Path::new(vec![at, to], op.t.aspect()).ok_or_else(gone)?, took)?;
            op.button(0)
        })
    }

    fn back(mut self: Box<Self>) -> Result<()> {
        self.undo()
    }
}

impl Drop for Down {
    fn drop(&mut self) {
        if self.open {
            if let Err(e) = self.undo() {
                tracing::debug!("a held finger ended early: {:?}", e.code);
            }
        }
    }
}

impl Fingers for Hand {
    fn hold(&self, p: Point, grip: Grip) -> Result<Box<dyn Hold>> {
        Ok(Box::new(Down::new(&self.inner, p, grip)?))
    }

    fn rows(&self, p: Point, row_pt: f64, rows: i32, most: u32) -> Result<i32> {
        if !(8.0..=200.0).contains(&row_pt) || rows == 0 || most == 0 {
            return Err(bad("Rows need a height of 8 to 200 points and a number."));
        }
        let mut h = Box::new(Down::new(&self.inner, p, Grip::wheel())?);
        // the finger goes the other way
        let (up, down) = h.room();
        let fit = ((if rows > 0 { up } else { down } - h.slop) / row_pt + 1e-6).max(0.0) as u32;
        let n = rows.unsigned_abs().min(most).min(fit);
        if n == 0 {
            h.back()?;
            return Err(bad("There is no room to turn the wheel by a row from there. It didn't move."));
        }
        let n = n as i32 * rows.signum();
        h.content(-f64::from(n) * row_pt)?;
        h.lift()?;
        Ok(n)
    }

    fn tap_then_drag(&self, p: Point, path: &[Point], hold: Duration, took: Duration) -> Result<()> {
        path.iter().try_for_each(real)?;
        let op = self.inner.op()?;
        let glass = Glass::of(&op);
        let refuse = |op: Op, e: Error| op.done().and(Err(e));
        let start = match glass.start(p) {
            Ok(s) => s,
            Err(e) => return refuse(op, e),
        };
        let all: Vec<Point> = [glass.axes(start)].into_iter().chain(path.iter().map(|p| op.axes(*p))).collect();
        if all.iter().all(|q| apart(all[0], *q, op.t.points) < TAP) {
            return refuse(op, bad(format!("A way under {TAP} points is no drag. Nothing was pressed.")));
        }
        if path.iter().any(|p| glass.margin(glass.pt(*p)) < STROKE_END) {
            return refuse(op, bad("The way leaves the screen. Nothing was pressed."));
        }
        if hold.saturating_add(took) > op.t.max_hold.saturating_sub(END) {
            return refuse(op, bad("The finger can't stay down that long. Nothing was pressed."));
        }
        let late = |op: Op| -> Result<()> {
            // a held finger is let go of quietly here
            drop(op);
            let mut e = Error::new(Code::PhoneBusy, "Bluetooth was too slow for a tap and a drag that count as one. The place was tapped; nothing was dragged. Look before trying again.");
            e.retryable = false;
            Err(e)
        };
        let way = Path::new(all.clone(), op.t.aspect()).ok_or_else(|| bad("A drag needs a path."))?;
        op.lift()?;
        op.go(all[0])?;
        let first = Instant::now();
        op.button(LEFT)?;
        op.rest(op.t.press)?;
        op.button(0)?;
        op.rest(op.t.tap_gap)?;
        if first.elapsed() + op.event() > TWICE {
            return late(op);
        }
        let id = op.i.holds.fetch_add(1, Ordering::Relaxed);
        op.grip(id, all[0], glass.axes(glass.aside(start, 1, RUB)), true, None)?;
        if first.elapsed() > TWICE {
            return late(op);
        }
        op.rest(hold)?;
        op.glide(&way, took)?;
        op.button(0)?;
        op.done()
    }

    fn carry(&self, p: Point, to: Point, most: Duration, rest: Duration, seen: &mut dyn FnMut() -> Result<Seen>) -> Result<Carried> {
        let mut h = self.hold(p, Grip::carried())?;
        let start = Instant::now();
        loop {
            match seen()? {
                Seen::Lifted => break,
                Seen::Menu => return h.lift_still().map(|()| Carried::Menu),
                Seen::NotYet if start.elapsed() >= most.min(self.inner.tuning().max_hold / 2) => return h.lift().map(|()| Carried::NotLifted),
                Seen::NotYet => h.wait(ABORT_LOOK * 2)?,
            }
        }
        h.to(to)?;
        h.wait(rest)?;
        h.lift()?;
        Ok(Carried::Dropped)
    }

    fn characters(&self) -> Characters {
        self.inner.sink.characters()
    }

    fn try_unicode(&self, s: &str) -> Result<()> {
        self.try_unicode_watched(s, &mut |_| Ok(Typing::GoOn))
    }

    fn try_unicode_watched(&self, s: &str, watch: &mut dyn FnMut(usize) -> Result<Typing>) -> Result<()> {
        if self.characters() != Characters::Taken {
            return Err(Error::new(Code::UntypableText, "The phone doesn't listen to our report for characters. Nothing was typed."));
        }
        let units = Units::of(s).map_err(|bad| untypable(&bad, ""))?;
        let op = self.inner.op()?;
        op.type_units(&units, watch)?;
        op.done()
    }

    fn unicode_proven(&self) -> Option<bool> {
        self.tuning().unicode
    }

    fn unicode_works(&self, ios: &str, yes: bool) {
        self.set_tuning(Tuning { unicode: Some(yes), unicode_ios: ios.into(), ..self.tuning() });
    }

    fn on_ios(&self, ios: &str) {
        let t = self.tuning();
        if t.unicode.is_some() && t.unicode_ios != ios {
            self.set_tuning(Tuning { unicode: None, unicode_ios: String::new(), ..t });
        }
    }
}
