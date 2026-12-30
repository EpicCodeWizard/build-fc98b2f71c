//! A person's own input, one report after the other.

use phone::Live;

use super::*;

impl Live for Hand {
    fn live_to(&self, p: Point) -> Result<()> {
        real(&p)?;
        let op = self.inner.op()?;
        op.place(op.axes(p))?;
        op.done()
    }

    fn live_buttons(&self, p: Point, buttons: u8) -> Result<()> {
        real(&p)?;
        let op = self.inner.op()?;
        let (at, down) = { let w = lock(&self.inner.wire); (w.at, w.buttons) };
        let to = op.axes(p);
        if buttons & !down != 0 {
            // a press lands where the pointer was if it has not come to rest
            op.go(to)?;
            *lock(&self.inner.turns) = None;
        } else if at != Some(to) {
            op.place(to)?;
        }
        if buttons != down {
            op.button(buttons)?;
        }
        op.done()
    }

    fn live_wheel(&self, p: Point, dx_pt: f64, dy_pt: f64) -> Result<bool> {
        real(&p)?;
        real(&(dx_pt, dy_pt))?;
        let op = self.inner.op()?;
        let (at, down) = { let w = lock(&self.inner.wire); (w.at, w.buttons) };
        if down != 0 {
            // iOS takes no wheel while a finger is down
            op.done()?;
            return Ok(false);
        }
        let to = op.axes(p);
        if at != Some(to) {
            op.place(to)?;
        }
        let pt = |d: f64, sign: i32| (d * sign as f64).clamp(-WHEEL_MAX, WHEEL_MAX) as f32;
        let mut t = lock(&self.inner.turns);
        let (s, start) = t.get_or_insert_with(|| (IosScroller::new(op.t.wheel_speed as f32), Instant::now()));
        s.add(pt(dy_pt, op.t.wheel.0), pt(dx_pt, op.t.wheel.1));
        let r = s.next(start.elapsed().as_micros() as u64);
        let more = s.pending();
        drop(t);
        if let Some(r) = r {
            op.emit(|w| {
                w.last = Some(Instant::now());
                pointer::relative(true, 0, 0, 0, r.wheel, r.pan)
            })?;
        }
        op.done()?;
        Ok(more)
    }

    fn live_keys(&self, mods: u8, key: u8) -> Result<()> {
        let op = self.inner.op()?;
        let before = { let w = lock(&self.inner.wire); (w.mods, w.key) };
        let wanted = (op.t.bits(mods), key);
        // iOS ignores a shortcut whose keys all go down in one report
        if key != 0 && key != before.1 && wanted.0 != before.0 {
            op.hold(mods, 0)?;
            op.rest(op.t.chord_step)?;
        }
        if wanted != before {
            op.hold(mods, key)?;
        }
        op.done()
    }

    fn live_fingers(&self, at: [Option<Point>; 3]) -> Result<()> {
        let op = self.inner.op()?;
        let last = lock(&self.inner.wire).last;
        if let Some(t) = last {
            op.rest_until(t + op.event())?;
        }
        if at.iter().all(Option::is_none) { op.up()? } else { op.glass(at)? }
        op.done()
    }

    fn live_on(&self) {
        let mut w = lock(&self.inner.wire);
        let now = Some(Instant::now());
        // only what is down: a release that failed goes on being tried
        w.button_since = w.button_since.and(now);
        w.key_since = w.key_since.and(now);
    }
}
