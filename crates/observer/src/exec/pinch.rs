//! Two fingers: apart, together and around each other. Each stroke is measured in the picture, and the next one does the rest.

use super::*;
use crate::touch::{BEAT, FIRST};
use vision::Grown;

/// The fingers stay this far from the sides, where iOS has gestures of its own, and from top and bottom, in points.
const SIDE: f64 = 26.0;
const ENDS: f64 = 70.0;
/// Closer to their middle they are hard to tell apart, and further out nobody's hand goes.
const NEAR: f64 = 36.0;
const FAR: f64 = 170.0;
const STROKES: usize = 5;
/// Further from where it was meant to be, the point that stayed is another one.
const BESIDE: f32 = 45.0;

/// The way of two fingers around `c`, all in points, and what of `scale` and `degrees` it does. None: no room there.
fn stroke(c: (f64, f64), size: (f64, f64), scale: f64, degrees: f64) -> Option<(Vec<Vec<Point>>, (f64, f64))> {
    let turn = degrees.clamp(-90.0, 90.0);
    let room = |a: f64| {
        let (x, y) = (a.to_radians().cos().abs(), a.to_radians().sin().abs());
        let (w, h) = ((c.0 - SIDE).min(size.0 - SIDE - c.0), (c.1 - ENDS).min(size.1 - ENDS - c.1));
        (w / x.max(1e-6)).min(h / y.max(1e-6)).min(FAR)
    };
    // the start that leaves the most room all along
    let (a, r) = (0..12).map(|i| i as f64 * 15.0).map(|a| (a, (0..=6).map(|k| room(a + turn * k as f64 / 6.0)).fold(FAR, f64::min))).fold((0.0, 0.0), |b, n| if n.1 > b.1 + 0.5 { n } else { b });
    if r < NEAR * 1.3 {
        return None;
    }
    let most = r / NEAR;
    let k = scale.clamp(1.0 / most, most);
    // a turn alone in the middle of the room
    let far = if k == 1.0 { r.min(110.0) } else { r };
    let (from, to) = if k >= 1.0 { (far / k, far) } else { (far, far * k) };
    let steps = 32;
    let at = |i: i32| {
        let f = i.clamp(0, steps) as f64 / steps as f64;
        let (r, a) = (from * (to / from).powf(f), (a + turn * f).to_radians());
        let (x, y) = (r * a.cos(), r * a.sin());
        vec![((c.0 + x) / size.0, (c.1 + y) / size.1), ((c.0 - x) / size.0, (c.1 - y) / size.1)]
    };
    // they rest before they lift, so that nothing goes on by itself
    Some(((-2..=steps + 9).map(at).collect(), (k, turn)))
}

/// How much of the way was done, both parts counted as they were asked for.
fn share(asked: (f64, f64), got: (f64, f64)) -> f64 {
    let (a, b) = (asked.0.ln() / 0.7, asked.1 / 45.0);
    let (x, y) = (got.0.ln() / 0.7, got.1 / 45.0);
    (a * x + b * y) / (a * a + b * b)
}

fn close(left: (f64, f64)) -> bool {
    left.0.ln().abs() < 0.08 && left.1.abs() < 5.0
}

fn in_words(asked: (f64, f64), got: (f64, f64)) -> String {
    let mut v = Vec::new();
    if asked.0 != 1.0 || (got.0 - 1.0).abs() > 0.05 {
        v.push(format!("{:.2} times its size", got.0));
    }
    if asked.1 != 0.0 || got.1.abs() > 4.0 {
        v.push(format!("turned by {:.0} degrees", got.1));
    }
    v.join(" and ")
}

impl Exec<'_> {
    pub(super) fn pinch(&mut self, target: &Target, scale: f64, degrees: f64, find: Duration) -> Result<()> {
        self.u.may_touch()?;
        if self.holding {
            return Err(Error::new(Code::BadRequest, "A finger is down since `press`: `release` it first"));
        }
        let r = self.two_fingers(target, scale, degrees, find);
        if r.is_ok() && self.pinch_follows {
            return r;
        }
        let back = self.fingers_off(r.is_ok());
        match (r, back) {
            (Err(e), Err(b)) => Err(Error { detail: format!("{}. {}", e.detail, b.detail), ..e }),
            (Err(e), _) => Err(e),
            (Ok(()), Err(b)) => {
                // what was asked for is done
                self.notes.push(b.detail);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn two_fingers(&mut self, target: &Target, scale: f64, degrees: f64, find: Duration) -> Result<()> {
        let s = self.locate(target, find, false)?;
        let f = self.now()?;
        self.u.ask_turn(&f)?;
        if self.u.lies.load(Relaxed) != 0 || self.u.turns(&f) != 0 || s.size.0 > s.size.1 {
            return Err(nothing("Two fingers work only on an upright screen for now, and this app is turned".into()));
        }
        let pt = vision::point_scale(s.size.0, s.size.1) as f64;
        let size = (s.size.0 as f64 / pt, s.size.1 as f64 / pt);
        let c = (s.p.0 as f64 / pt, s.p.1 as f64 / pt);
        if stroke(c, size, scale, degrees).is_none() {
            return Err(nothing(format!("Two fingers need room around their middle: at least {:.0} points to each side", NEAR * 1.3 + SIDE)));
        }
        self.clear_button(s)?;
        self.fingers_on()?;
        self.settle()?;
        if !self.same_place(s)? {
            return Err(stale());
        }
        let asked = (scale, degrees);
        let (mut got, mut again) = ((1.0, 0.0), true);
        for n in 0..STROKES {
            let left = (scale / got.0, degrees - got.1);
            if n > 0 && close(left) {
                break;
            }
            let Some((way, does)) = stroke(c, size, left.0, left.1) else { break };
            let before = self.now()?;
            self.touch = Touch::Drag(s);
            self.may_open = false;
            self.input(true, |h| h.play(&way, BEAT))?;
            self.cause = Cause::Text;
            self.settle()?;
            self.still_readable()?;
            let after = self.now()?;
            let Some(g) = self.measured(&before, &after, does, s) else {
                self.notes.push("Two fingers were sent, and this PC could not measure what came of them: look at the image".into());
                return Ok(());
            };
            let did = (g.scale as f64, g.degrees as f64);
            let part = share(does, did);
            if n == 0 && part < 0.1 && std::mem::take(&mut again) {
                // the first touch of a new connection can get lost
                continue;
            }
            got = (got.0 * did.0, got.1 + did.1);
            self.beside(&g, does, s);
            if part < 0.25 {
                break;
            }
        }
        let all = share(asked, got);
        if all < 0.25 {
            return Err(unproven(format!("Two fingers were sent and hardly anything followed: what is there has {} now. This app may not enlarge or turn here, or is at its limit", in_words(asked, got))));
        }
        let left = (scale / got.0, degrees - got.1);
        let less = if left.0.ln().abs() > 0.2 || left.1.abs() > 12.0 { ". That is not what was asked for: the app may have a limit there" } else { "" };
        self.notes.push(format!("Measured: what is there has {} now{less}", in_words(asked, got)));
        Ok(())
    }

    fn measured(&mut self, a: &Frame, b: &Frame, does: (f64, f64), s: Spot) -> Option<Grown> {
        let t = Instant::now();
        let (w, h) = (s.size.0 as f32, s.size.1 as f32);
        // without the bars of iOS
        let area = Rect::new(0.02 * w, 0.07 * h, 0.96 * w, 0.87 * h);
        let g = vision::grown(&a.planes(), &b.planes(), area, (does.0 as f32, does.1 as f32), s.p);
        self.clock.vision += t.elapsed();
        g
    }

    /// Under Zoom's window the fingers land elsewhere, and what they enlarge does so about another point. Some apps do that by
    /// themselves, so it is said, and only without a proof of this process fingers have to be proven anew.
    fn beside(&mut self, g: &Grown, does: (f64, f64), s: Spot) {
        let Some(at) = g.about().filter(|_| does.0.ln().abs() > 0.2 || does.1.abs() > 15.0) else { return };
        let pt = vision::point_scale(s.size.0, s.size.1);
        if (at.0 - s.p.0).hypot(at.1 - s.p.1) <= BESIDE * pt || self.told_beside {
            return;
        }
        self.told_beside = true;
        self.notes.push("It changed about another point than the one asked for. Some apps do that by themselves: look at the image".into());
        if !self.u.touching.proven.load(Relaxed) {
            let k = self.u.host.kept(&self.u.udid);
            self.u.host.keep(&self.u.udid, crate::host::Kept { straight: false, ..k });
        }
    }

    fn fingers_on(&mut self) -> Result<()> {
        if self.u.touches() {
            return Ok(());
        }
        if self.u.eyes.recording().is_some() {
            return Err(nothing("Two fingers take some seconds to get ready, which would show in the recording that is running: stop it first".into()));
        }
        if lock(&self.core.units).values().any(|o| o.udid != self.u.udid && o.in_call()) {
            return Err(Error { retryable: true, ..nothing("Two fingers would interrupt another iPhone that is being used through this PC just now: try again when it is done".into()) });
        }
        self.check()?;
        let t = Instant::now();
        self.hands.release_all();
        self.u.touch_on()?;
        self.u.listens(true, &*self.hands, self.pace.reconnect, &|| self.check())?;
        self.core.trace.since(Stage::Renew, t);
        self.rest_for(FIRST)
    }

    /// `go_on`: more is to come, so the pointer has to be back.
    pub(super) fn fingers_off(&mut self, go_on: bool) -> Result<()> {
        if !self.u.touches() {
            return Ok(());
        }
        self.hands.release_all();
        let r = self.u.touch_off();
        self.u.note_mouse(Mouse::Unknown);
        if !go_on || r.is_err() {
            return r;
        }
        self.u.listens(false, &*self.hands, self.pace.reconnect, &|| self.check())?;
        self.u.warm(true);
        if !self.see_pointer(Instant::now() + self.pace.reconnect)? {
            return Err(Error::new(Code::BondStale, "The iPhone's settings are as before, but the pointer was not seen to be back yet"));
        }
        self.rest_for(self.pace.switched)
    }

    /// `pump` comes back with every new picture.
    fn rest_for(&mut self, d: Duration) -> Result<()> {
        let end = Instant::now() + d;
        while Instant::now() < end {
            self.pump(end.saturating_duration_since(Instant::now()))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (f64, f64) = (428.0, 926.0);

    fn at(v: &[Point]) -> ((f64, f64), f64, f64) {
        let p = |i: usize| (v[i].0 * SIZE.0, v[i].1 * SIZE.1);
        let (a, b) = (p(0), p(1));
        (((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0), (a.0 - b.0).hypot(a.1 - b.1), (a.1 - b.1).atan2(a.0 - b.0).to_degrees())
    }

    #[test]
    fn a_stroke_stays_on_the_screen_and_does_what_it_says() {
        for c in [(214.0, 463.0), (110.0, 300.0), (330.0, 760.0)] {
            for (scale, degrees) in [(2.0, 0.0), (0.4, 0.0), (1.0, 45.0), (1.5, -80.0), (9.0, 0.0), (1.0, 170.0)] {
                let (way, (k, turn)) = stroke(c, SIZE, scale, degrees).unwrap();
                let (first, last) = (at(&way[0]), at(way.last().unwrap()));
                assert!((last.1 / first.1 - k).abs() < 0.01, "{scale} {degrees}");
                assert!(((last.2 - first.2 - turn + 540.0).rem_euclid(360.0) - 180.0).abs() < 0.1);
                assert!((k.ln() * scale.ln() > 0.0 || scale == 1.0 && k == 1.0) && turn * degrees >= 0.0);
                for v in &way {
                    let (m, apart, _) = at(v);
                    assert!((m.0 - c.0).hypot(m.1 - c.1) < 0.01 && apart >= 2.0 * NEAR - 0.1);
                    assert!(v.iter().all(|p| p.0 * SIZE.0 >= SIDE - 0.1 && p.0 * SIZE.0 <= SIZE.0 - SIDE + 0.1 && p.1 * SIZE.1 >= ENDS - 0.1 && p.1 * SIZE.1 <= SIZE.1 - ENDS + 0.1));
                }
            }
        }
        assert!(stroke((20.0, 463.0), SIZE, 2.0, 0.0).is_none(), "no room beside the edge");
    }

    #[test]
    fn what_was_done_counts_only_in_the_direction_asked_for() {
        assert!((share((2.0, 0.0), (2.0, 0.0)) - 1.0).abs() < 1e-9 && share((2.0, 0.0), (0.7, 0.0)) < 0.0);
        assert!(share((2.0, 45.0), (2.0, 0.0)) < 0.6 && share((1.0, -30.0), (1.0, -29.0)) > 0.9);
    }
}
