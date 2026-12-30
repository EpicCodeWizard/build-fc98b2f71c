//! Whether the picture still follows the phone. A still screen and a picture that stands still look the same, but our own
//! pointer moves before every press, and a live picture shows that.

use std::sync::atomic::{AtomicBool, AtomicUsize};

use phone::{Eyes, Typing};

use super::*;

/// A picture this new needs no proof of its own.
const FRESH: Duration = Duration::from_secs(1);
/// How often the pointer is moved once more before the picture counts as standing still: a move can get lost on the way.
const AGAIN: usize = 2;
/// The way of the pointer when nothing else moves it, in points: more than half of its disc, and close enough to count as one
/// place with where it was.
const ASIDE: f32 = 12.0;
/// Closer than this it may as well stay, in points.
const SAME: f32 = 4.0;

/// So much of a way has to be missing in the picture before a drag counts as unseen, in points.
const UNSEEN: f64 = 16.0;
/// From the call until the finger is down, at the most: later than it says, it only moves later.
const DOWN: Duration = Duration::from_millis(500);

/// A finger on its way, from the plan of the drag.
#[derive(Clone, Copy)]
pub(super) struct Moving {
    far: f64,
    hold: Duration,
    took: Duration,
}

impl Moving {
    pub fn new(way: &[Point], size: (u32, u32), hold: Duration, took: Duration) -> Moving {
        let pt = vision::point_scale(size.0, size.1) as f64;
        let leg = |w: &[Point]| ((w[1].0 - w[0].0) * size.0 as f64).hypot((w[1].1 - w[0].1) * size.1 as f64) / pt;
        Moving { far: way.windows(2).map(leg).sum(), hold, took }
    }

    /// The part of the way that is done so long after the call: slow at both ends.
    fn done(&self, t: Duration) -> f64 {
        let k = (t.saturating_sub(self.hold + DOWN).as_secs_f64() / self.took.as_secs_f64().max(1e-3)).min(1.0);
        k * k * k * (10.0 - 15.0 * k + 6.0 * k * k)
    }
}

/// Looks at the picture while a long input runs. The finger or the letters show on it by themselves.
pub(super) struct Midway<'a> {
    eyes: &'a dyn Eyes,
    moving: Option<Moving>,
    proof: Duration,
    start: Instant,
    /// The newest picture, and how long after the start it came.
    seen: (u64, Duration),
    broken: Option<Broken>,
}

#[derive(Clone, Copy)]
struct Broken {
    lost: bool,
    done: Option<f64>,
}

impl<'a> Midway<'a> {
    pub fn new(eyes: &'a dyn Eyes, moving: Option<Moving>, proof: Duration) -> Midway<'a> {
        Midway { eyes, moving, proof, start: Instant::now(), seen: (0, Duration::ZERO), broken: None }
    }

    pub fn broken(&mut self) -> bool {
        if self.broken.is_none() {
            let done = self.moving.map(|m| m.done(self.start.elapsed()));
            let lost = self.eyes.state() == VideoState::Lost;
            if lost || self.unseen() {
                self.broken = Some(Broken { lost, done });
            }
        }
        self.broken.is_some()
    }

    fn unseen(&mut self) -> bool {
        let Some(m) = self.moving else { return false };
        while let Some(f) = self.eyes.newer(self.seen.0, Duration::ZERO) {
            self.seen = (f.id(), f.at().saturating_duration_since(self.start));
        }
        let now = self.start.elapsed();
        if now - self.seen.1 < self.proof || (m.done(now) - m.done(self.seen.1)) * m.far < UNSEEN {
            return false;
        }
        // none at all while the pictures are only late
        self.eyes.state() == VideoState::Live && self.eyes.latest().is_some_and(|f| f.id() <= self.seen.0)
    }
}

const OUT: &str = "characters went out for certain";

/// It tells by itself how far a text got.
pub(super) fn is_midway(e: &Error) -> bool {
    matches!(e.code, Code::CaptureLost | Code::PictureStalled) && e.detail.contains(OUT)
}

impl Exec<'_> {
    /// Why an input failed: the picture went away under it, or whatever else.
    pub(super) fn blame_midway(&self, e: Error, w: &Midway) -> Error {
        let Some(b) = w.broken.filter(|_| self.check().is_ok()) else { return self.blame(e) };
        let mut why = if b.lost { capture_lost() } else { self.u.picture_stalled() };
        why.retryable = false;
        if let Some(k) = b.done {
            why.detail = format!("The finger was let go after about {:.0}% of its way, as the picture stopped. {}", k * 100.0, why.detail);
        }
        why
    }

    /// Types a text as long as the picture follows it. `of`: how many characters went out before, and how many there are in all.
    /// Letters show by themselves. Where they don't, as with no field to take them, the pointer moves a little and shows
    /// whether the picture is alive.
    pub(super) fn type_out(&mut self, text: &str, of: (usize, usize)) -> Result<()> {
        let (eyes, proof, text, units) = (self.u.eyes.clone(), self.pace.proof, text.to_owned(), self.units);
        let (out, unseen) = (AtomicUsize::new(0), AtomicBool::new(false));
        let r = {
            let (out, unseen) = (&out, &unseen);
            let mut since = Instant::now();
            let mut asked = 0;
            self.input(true, move |h| {
                let watch = &mut |n| {
                    out.store(n, SeqCst);
                    if since.elapsed() < proof && asked == 0 {
                        return Ok(Typing::GoOn);
                    }
                    let live = || eyes.state() != VideoState::Live || eyes.latest().is_none_or(|f| f.at() >= since);
                    // one that was asked for may take its time
                    let end = since + proof;
                    while !live() && Instant::now() < end {
                        eyes.newer(eyes.latest().map_or(0, |f| f.id()), Duration::from_millis(20));
                    }
                    if live() {
                        (since, asked) = (Instant::now(), 0);
                        return Ok(Typing::GoOn);
                    }
                    if asked == AGAIN {
                        unseen.store(true, SeqCst);
                        return Err(Error::new(Code::PictureStalled, ""));
                    }
                    (since, asked) = (Instant::now(), asked + 1);
                    Ok(Typing::ShowPointer)
                };
                // all of the text one way: two would mix up what an input method makes of it
                if units { h.try_unicode_watched(&text, watch) } else { h.text_watched(&text, watch) }
            })
        };
        r.map_err(|e| {
            let e = if unseen.load(SeqCst) && e.code == Code::PictureStalled { self.u.picture_stalled() } else { e };
            if !matches!(e.code, Code::CaptureLost | Code::PictureStalled) || !self.sent {
                return e;
            }
            let detail = format!("{} of {} {OUT}, and then the picture stopped. {}", of.0 + out.load(SeqCst), of.1, e.detail);
            Error { detail, retryable: false, ..e }
        })
    }

    /// The pointer is about to go there. If that is another place, a picture is owed from now on.
    pub(super) fn heads_for(&mut self, s: Spot) {
        let pt = vision::point_scale(s.size.0, s.size.1);
        if self.path.at().is_none_or(|p| (p.0 - s.p.0).hypot(p.1 - s.p.1) > SAME * pt) {
            self.owed = Some(Instant::now());
        }
        self.path.go(s.p);
    }

    /// With the pointer at `s`: a picture has come since it went there, or since it was moved a little. An error otherwise,
    /// and nothing may be sent any more.
    pub(super) fn prove_live(&mut self, s: Spot) -> Result<()> {
        if self.holding {
            // it would drag along what is held
            return Ok(());
        }
        let t = Instant::now();
        let mut live = match self.owed.take() {
            // a move that got lost shows soon, and the next one gets longer
            Some(since) => self.moved_since(since, self.pace.proof / 2)?,
            None => self.fresh()?,
        };
        let mut again = 0;
        while !live && again < AGAIN {
            again += 1;
            let since = Instant::now();
            self.wiggle(s)?;
            live = self.moved_since(since, self.pace.proof)?;
        }
        debug::note("live", json!({ "live": live, "again": again, "ms": t.elapsed().as_millis() as u64 }));
        if !live {
            return Err(self.u.picture_stalled());
        }
        self.u.stall.over();
        Ok(())
    }

    /// The same before Return, which can send something and needs no pointer. That stays where it is, or comes in at the edge.
    pub(super) fn prove_live_for_return(&mut self) -> Result<()> {
        if self.holding || self.fresh()? {
            return Ok(());
        }
        let size = size_of(&self.now()?);
        let edge = || (size.0 as f32 * 0.985, size.1 as f32 * 0.55);
        let s = Spot { p: self.path.at().unwrap_or_else(edge), size };
        self.prove_live(s)?;
        // that took a moment, in which a recorded app can have ended, and Return would go to the Home Screen
        self.app_still_shows()
    }

    fn fresh(&mut self) -> Result<bool> {
        Ok(self.now()?.at().elapsed() < FRESH || self.u.eyes.state() == VideoState::Black)
    }

    /// A picture from after `since`. Pictures that are only late are waited for, however slow this PC is: `now` does that.
    fn moved_since(&mut self, since: Instant, most: Duration) -> Result<bool> {
        let end = Instant::now() + most;
        loop {
            // before the look, so that the last one comes after the end
            let over = Instant::now() >= end;
            // a black one is judged by `now` alone: a protected screen shows no pointer
            if self.now()?.at() >= since || self.u.eyes.state() == VideoState::Black {
                return Ok(true);
            }
            if over {
                return Ok(false);
            }
            self.pump(Duration::from_millis(20))?;
        }
    }

    /// Aside and back, towards the middle of the screen.
    fn wiggle(&mut self, s: Spot) -> Result<()> {
        let by = ASIDE * vision::point_scale(s.size.0, s.size.1);
        let x = if s.p.0 > s.size.0 as f32 * 0.5 { s.p.0 - by } else { s.p.0 + by };
        self.only_point(Spot { p: (x, s.p.1), ..s }.point())?;
        self.only_point(s.point())
    }
}
