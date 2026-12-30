//! Real fingers for a moment. iOS takes this PC for a touch screen only with AssistiveTouch off and Zoom on, so both switches of
//! the user are borrowed over the cable: how they stood is on the disk before the first is touched, and they go back at once
//! after the gesture, when anything fails, when the program ends, and after a crash or a pulled cable as soon as the phone is
//! on the cable again.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::{Duration, Instant};

use phone::{Device, Hands, Point, Switch};
use proto::{Code, Error, Result};
use serde::{Deserialize, Serialize};
use vision::Rect;

use crate::host::Kept;
use crate::lock;
use crate::unit::Unit;

/// How the user's switches stood before this PC changed them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lent {
    pub assistive: bool,
    pub zoom: bool,
}

/// Between two reports of a finger.
pub(crate) const BEAT: Duration = Duration::from_millis(15);
/// After the phone listens to the touch screen, before the first finger. Seen on one phone: one that came earlier was lost.
pub(crate) const FIRST: Duration = Duration::from_millis(1500);

#[derive(Default)]
pub(crate) struct Touching {
    /// This process has the switches now, and gives them back itself.
    on: AtomicBool,
    turn: Mutex<()>,
    /// Zoom's window was looked for since this process began, and fingers land right.
    pub proven: AtomicBool,
    /// Somebody tries to give them back.
    pub mending: AtomicBool,
}

fn put(d: &dyn Device, was: Lent) -> Result<()> {
    // both are tried, whatever comes of the first
    let one = |s, was| if d.switch(s)? == Some(was) { Ok(()) } else { d.set_switch(s, was) };
    let (a, b) = (one(Switch::Zoom, was.zoom), one(Switch::AssistiveTouch, was.assistive));
    a.and(b)
}

/// Back to how the user had them. The note goes only once that is done.
pub(crate) fn back(k: &mut Kept, d: &dyn Device) -> Result<()> {
    if let Some(was) = k.lent {
        put(d, was)?;
        k.lent = None;
    }
    Ok(())
}

/// For the user, when that failed.
pub(crate) fn still_out(was: Lent) -> String {
    let (a, z) = (if was.assistive { "on" } else { "off" }, if was.zoom { "on" } else { "off" });
    format!("This PC had changed two settings of the iPhone for a gesture and could not put them back, which needs the cable. It does so by itself once the iPhone is on the cable and iphone-mcp runs. By hand: Settings > Accessibility > Touch > AssistiveTouch {a}, and Settings > Accessibility > Zoom {z}")
}

impl Unit {
    /// The user agreed, and fingers were seen to land where they should.
    pub(crate) fn may_touch(&self) -> Result<()> {
        let k = self.host.kept(&self.udid);
        let no = |why: &str| Err(Error { retryable: false, ..Error::new(Code::NotPermitted, format!("Nothing was sent: {why}")) });
        if !self.cfg.touch {
            return no("real fingers are turned off on this PC");
        }
        if !k.fingers {
            return no("two fingers need the user's yes once, as two settings of the iPhone change for a moment. Call `setup` with action `next`, with the iPhone on the cable, and ask them its question. With one finger, `drag` with `after_tap` zooms most maps");
        }
        if !k.straight {
            return no("it isn't proven that fingers land where they should on this iPhone. Call `setup` with action `next`, which tries it out");
        }
        Ok(())
    }

    /// Fingers instead of the pointer, from here until [`Unit::touch_off`]. The phone listens to them a moment later. On an error
    /// everything is as before, or noted.
    pub(crate) fn touch_on(&self) -> Result<()> {
        let _one = lock(&self.touching.turn);
        if self.touching.on.load(SeqCst) {
            return Ok(());
        }
        let no = |why: &str| Err(Error { retryable: false, ..Error::new(Code::NotPermitted, format!("Nothing was sent: {why}")) });
        let d = self.usb()?;
        let mut k = self.host.kept(&self.udid);
        // of a time before this one: what stands on the phone now is not the user's
        back(&mut k, d)?;
        let (Some(assistive), Some(zoom)) = (d.switch(Switch::AssistiveTouch)?, d.switch(Switch::Zoom)?) else {
            return no("this iPhone doesn't say how its AssistiveTouch and Zoom settings stand, so this PC doesn't change them, and without that there are no real fingers");
        };
        let was = Lent { assistive, zoom };
        k.lent = Some(was);
        if !self.host.keep(&self.udid, k) {
            return no("this PC could not write down how the iPhone's settings stand, so it didn't change them");
        }
        self.touching.on.store(true, SeqCst);
        self.release_link();
        let r = d.set_switch(Switch::AssistiveTouch, false).and_then(|()| d.set_switch(Switch::Zoom, true)).and_then(|()| self.host.touch_screen(true));
        if let Err(e) = r {
            let after = self.off(true);
            return Err(match after {
                Ok(()) => e,
                Err(b) => Error { detail: format!("{}. {}", e.detail, b.detail), ..e },
            });
        }
        Ok(())
    }

    /// The pointer again, and the user's switches as they were. Safe to call when nothing was borrowed.
    pub(crate) fn touch_off(&self) -> Result<()> {
        let _one = lock(&self.touching.turn);
        self.off(true)
    }

    /// At the end of the program, whose radio goes by itself.
    pub(crate) fn touch_ends(&self) {
        let _one = lock(&self.touching.turn);
        if let Err(e) = self.off(false) {
            tracing::warn!("{}", e.detail);
        }
    }

    fn off(&self, radio: bool) -> Result<()> {
        let mine = self.touching.on.swap(false, SeqCst);
        if mine {
            self.release_link();
        }
        let mut k = self.host.kept(&self.udid);
        let Some(was) = k.lent else { return Ok(()) };
        let r = self.usb().and_then(|d| back(&mut k, d));
        // the pointer comes back whatever became of the switches
        let air = if mine && radio { self.host.touch_screen(false) } else { Ok(()) };
        if let Err(e) = r {
            tracing::warn!("the switches were not given back: {}", e.detail);
            return Err(Error::new(Code::DeviceError, still_out(was)));
        }
        if !self.host.keep(&self.udid, k) {
            // done, and the next look finds nothing left to do
            tracing::warn!("the note about the switches stays");
        }
        air
    }

    pub(crate) fn touches(&self) -> bool {
        self.touching.on.load(SeqCst)
    }

    /// Something is still out that this process has no gesture for.
    pub(crate) fn owes_switches(&self) -> bool {
        !self.touches() && self.host.kept(&self.udid).lent.is_some()
    }

    /// Waits until the phone listens to the fingers, or to the pointer again.
    pub(crate) fn listens(&self, fingers: bool, hands: &dyn Hands, most: Duration, check: &dyn Fn() -> Result<()>) -> Result<()> {
        let end = Instant::now() + most;
        while !(hands.ready() && hands.touches() == fingers) {
            check()?;
            if Instant::now() > end {
                return Err(Error::new(Code::BondStale, format!("The iPhone did not listen to this PC again within {} s", most.as_secs())));
            }
            self.host.changed(Duration::from_millis(50));
        }
        Ok(())
    }
}

/// A finger that pushes the Home Screen's page aside and brings it back, so that nothing changes.
const PUSH: f64 = 48.0;
/// At which heights: Zoom's window covers about a third of the screen, somewhere.
const HEIGHTS: [f64; 6] = [0.14, 0.26, 0.38, 0.5, 0.62, 0.74];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Lands {
    Right,
    /// By about half: Zoom's window lies there.
    Bent,
    Unclear,
}

/// How a page followed a finger that went `PUSH` points. iOS takes the first 10 for itself.
fn judge(followed: f32) -> Lands {
    match followed {
        f if (32.0..=56.0).contains(&f) => Lands::Right,
        f if (8.0..=28.0).contains(&f) => Lands::Bent,
        _ => Lands::Unclear,
    }
}

/// Whether fingers land where they should, on the Home Screen, which has to show. Closes Zoom's window if it is there.
pub(crate) fn straight(u: &Unit, h: &dyn Hands, check: &dyn Fn() -> Result<()>) -> Result<()> {
    for tries in 0.. {
        let mut seen = Vec::new();
        for y in HEIGHTS {
            let mut s = Lands::Unclear;
            // one can be lost, and a widget can change on its own
            for _ in 0..3 {
                check()?;
                s = push(u, h, y)?;
                if s != Lands::Unclear {
                    break;
                }
            }
            seen.push(s);
            if s != Lands::Right {
                break;
            }
        }
        tracing::info!("fingers land: {seen:?}");
        match seen.last() {
            Some(Lands::Right) => return Ok(()),
            Some(Lands::Bent) if tries < 2 => {
                check()?;
                // Zoom's own gesture: twice with three fingers, quickly
                let three = vec![vec![(0.3, 0.6), (0.5, 0.58), (0.7, 0.6)]; 4];
                h.play(&three, BEAT)?;
                std::thread::sleep(Duration::from_millis(60));
                h.play(&three, BEAT)?;
                std::thread::sleep(Duration::from_millis(1200));
            }
            Some(Lands::Bent) => return Err(Error::new(Code::NotConfirmed, "Zoom's window lies over a part of the iPhone's screen and could not be closed, so fingers would land beside their place there")),
            _ => return Err(Error::new(Code::NotConfirmed, "The iPhone's Home Screen did not follow a finger, so nothing proves where fingers land")),
        }
    }
    unreachable!()
}

fn push(u: &Unit, h: &dyn Hands, y: f64) -> Result<Lands> {
    let before = u.picture(&|| false)?;
    let p = before.planes();
    let pt = vision::point_scale(p.width, p.height);
    let far = PUSH * pt as f64 / p.width as f64;
    let at = |k: f64| -> Vec<Point> { vec![(0.62 - far * k, y)] };
    let steps = |back: bool| (0..=10).map(move |i| if back { 1.0 - i as f64 / 10.0 } else { i as f64 / 10.0 });
    let mut way: Vec<_> = steps(false).map(at).collect();
    way.extend(std::iter::repeat_n(at(1.0), 34));
    way.extend(steps(true).map(at));
    let began = Instant::now();
    let held = std::thread::scope(|s| {
        let t = s.spawn(|| h.play(&way, BEAT));
        // the finger rests out there from 165 to 675 ms, and the picture is a little behind
        let mut f = None;
        while !t.is_finished() {
            std::thread::sleep(Duration::from_millis(10));
            if (450..640).contains(&began.elapsed().as_millis()) {
                f = u.eyes.latest();
            }
        }
        t.join().unwrap_or_else(|_| Err(Error::new(Code::Internal, "The finger failed")))?;
        Ok::<_, Error>(f)
    })?;
    // the page is at rest again
    std::thread::sleep(Duration::from_millis(400));
    let Some(f) = held.filter(|f| f.id() != before.id() && f.planes().width == p.width) else { return Ok(Lands::Unclear) };
    let (w, ht) = (p.width as f32, p.height as f32);
    let area = Rect::new(0.02 * w, 0.07 * ht, 0.96 * w, 0.72 * ht);
    let moved = vision::grown(&p, &f.planes(), area, (1.0, 0.0), (0.5 * w, 0.5 * ht));
    let right = moved.filter(|g| (g.scale - 1.0).abs() < 0.04 && g.degrees.abs() < 2.0 && g.shift.1.abs() < 6.0 * pt);
    Ok(right.map_or(Lands::Unclear, |g| judge(-g.shift.0 / pt)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_is_told_by_half_the_way() {
        // measured: under the window a finger goes half as far, and iOS keeps the first 10 points or gives them back
        for slop in [0.0, 10.0] {
            assert_eq!(judge(PUSH as f32 - slop), Lands::Right);
            assert_eq!(judge(PUSH as f32 / 2.0 - slop), Lands::Bent);
        }
        for f in [-48.0, 0.0, 5.0, 30.0, 90.0] {
            assert_eq!(judge(f), Lands::Unclear);
        }
    }
}
