//! The wheel as iOS takes it: distance comes from the time between reports, not from their value.
//!
//! Measured on iOS 26.4 (iPhone 14 Plus) with a relative mouse in its own HID service, wheel and
//! pan alike: a report on its own moves 3 pt whatever its value, and so does each of a row 140 ms or
//! more apart. Closer together they accelerate, and turning round keeps the acceleration unless
//! there is a pause. [`step`] is a model fitted to those totals; the ramp within a burst is known
//! from two totals at 15 ms and assumed to be the same at other spacings.

use crate::{Micros, Scroll};

/// What a report on its own moves, in points.
pub const UNIT_PT: f32 = 3.0;
/// At least this far apart every report moves exactly [`UNIT_PT`].
pub const APART: Micros = 150_000;
/// Closer than this is not measured, and about one connection event.
pub const CLOSEST: Micros = 15_000;

/// Points of the 2nd to 8th report of a burst together, by the time between reports.
const BURST: [(Micros, f32); 11] = [
    (15_000, 415.0), (20_000, 384.0), (30_000, 357.0), (45_000, 298.0), (60_000, 250.0), (80_000, 169.0), (100_000, 96.0),
    (110_000, 63.0), (120_000, 44.0), (130_000, 27.0), (140_000, 21.0),
];
/// How much further a burst goes with this value in each report, at 15 ms.
const VALUES: [(i8, f32); 4] = [(1, 1.0), (2, 1.475), (5, 2.32), (10, 3.564)];
/// Each report of a burst is this much of the way closer to full speed.
const RAMP: f32 = 0.745;
/// Full speed over the sum of the 2nd to 8th report, for that ramp.
const FULL: f32 = 1.0 / 4.451;

/// Points a report moves that comes `gap` after the one before, as the `n`th that is accelerated
/// (from 1).
pub fn step(value: i8, gap: Micros, n: u32) -> f32 {
    let last = BURST[BURST.len() - 1];
    if n == 0 || gap >= last.0 {
        return UNIT_PT;
    }
    let i = BURST.partition_point(|b| b.0 < gap);
    let sum = match i {
        0 => BURST[0].1,
        _ => {
            let (a, b) = (BURST[i - 1], BURST[i]);
            a.1 + (b.1 - a.1) * (gap - a.0) as f32 / (b.0 - a.0) as f32
        }
    };
    let gain = VALUES.iter().rev().find(|v| v.0 <= value.saturating_abs()).map_or(1.0, |v| v.1);
    (sum * gain * FULL * (1.0 - RAMP.powi(n.min(64) as i32))).max(UNIT_PT)
}

#[derive(Debug, Clone, Default)]
struct Axis {
    /// Still to go, in points, signed like the report's value.
    left: f32,
    last: Option<Micros>,
    dir: f32,
    /// Accelerated reports in the running burst.
    n: u32,
}

impl Axis {
    fn done(&self) -> bool {
        // half a unit either way would turn back for ever
        self.left.abs() <= UNIT_PT / 2.0 + 0.01
    }

    /// Value and time for the next report: the fastest that keeps to `speed` (points per second) and
    /// doesn't overshoot.
    fn plan(&self, speed: f32) -> (i8, Micros) {
        let Some(last) = self.last else { return (1, 0) };
        let slow = (1, last + APART);
        if self.dir != self.left.signum() {
            return slow;
        }
        let far = self.left.abs() + UNIT_PT / 2.0;
        let fits = |value, gap: Micros| {
            let pt = step(value, gap, self.n + 1);
            pt <= far && pt * 1e6 / gap as f32 <= speed
        };
        for (value, _) in VALUES.iter().rev() {
            if fits(*value, CLOSEST) {
                return (*value, last + CLOSEST);
            }
        }
        BURST.iter().map(|b| b.0).find(|gap| fits(1, *gap)).map_or(slow, |gap| (1, last + gap))
    }

    fn sent(&mut self, value: i8, now: Micros) -> i8 {
        let dir = self.left.signum();
        let gap = self.last.map_or(APART, |l| now.saturating_sub(l));
        self.n = if gap < BURST[BURST.len() - 1].0 { self.n + 1 } else { 0 };
        self.left -= dir * step(value, gap, self.n);
        (self.last, self.dir) = (Some(now), dir);
        value * dir as i8
    }
}

/// Distances in points in, reports and their times out. Ends within half a [`UNIT_PT`] by the
/// model; exact only as far as the phone follows that.
///
/// Ask [`next`](Self::next), send what it gives, and ask again at [`ready_at`](Self::ready_at),
/// until [`pending`](Self::pending) is false. Unlike with [`Scroller`](crate::Scroller) the time a
/// report goes out decides how far it moves: don't send it early.
#[derive(Debug, Clone)]
pub struct IosScroller {
    speed: f32,
    wheel: Axis,
    pan: Axis,
}

impl IosScroller {
    /// `speed` in points per second is never exceeded, except by the slowest there is: 20.
    pub fn new(speed: f32) -> Self {
        Self { speed, wheel: Axis::default(), pan: Axis::default() }
    }

    pub fn set_speed(&mut self, speed: f32) {
        self.speed = speed;
    }

    /// Adds to the way still to go. Positive is a positive wheel and pan value.
    pub fn add(&mut self, wheel_pt: f32, pan_pt: f32) {
        for (axis, pt) in [(&mut self.wheel, wheel_pt), (&mut self.pan, pan_pt)] {
            if pt.is_finite() {
                axis.left += pt;
            }
        }
    }

    pub fn pending(&self) -> bool {
        !(self.wheel.done() && self.pan.done())
    }

    /// When the next report is due; it may lie in the past.
    pub fn ready_at(&self) -> Micros {
        self.due().1
    }

    /// The report to send now, one axis at a time. None: none is left or due.
    pub fn next(&mut self, now: Micros) -> Option<Scroll> {
        let (value, at) = self.due();
        if !self.pending() || now < at {
            return None;
        }
        Some(if self.wheel.done() { Scroll { wheel: 0, pan: self.pan.sent(value, now) } } else { Scroll { wheel: self.wheel.sent(value, now), pan: 0 } })
    }

    /// Forgets the rest. What was sent still counts for the next burst.
    pub fn stop(&mut self) {
        (self.wheel.left, self.pan.left) = (0.0, 0.0);
    }

    fn due(&self) -> (i8, Micros) {
        if self.wheel.done() { self.pan.plan(self.speed) } else { self.wheel.plan(self.speed) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn burst(n: u32, value: i8, gap: Micros) -> f32 {
        (0..n).map(|i| step(value, gap, i)).sum()
    }

    #[test]
    fn the_model_gives_the_measured_totals() {
        let near = |got: f32, want: f32, by: f32| assert!((got / want - 1.0).abs() < by, "{got} for {want}");
        for (gap, want) in [(15, 418.0), (20, 387.0), (30, 360.0), (45, 301.0), (60, 253.0), (80, 172.0), (100, 99.0), (110, 66.0), (120, 47.0), (130, 30.0), (140, 24.0)] {
            near(burst(8, 1, gap * 1000), want, 0.07);
        }
        for (value, want) in [(1, 418.0), (2, 615.0), (5, 966.0), (10, 1482.0)] {
            near(burst(8, value, 15_000), want, 0.01);
        }
        near(burst(10, 1, 15_000), 589.0, 0.01);
        assert_eq!(burst(8, 1, 150_000), 24.0);
        assert_eq!(burst(1, 30, 15_000), 3.0);
    }

    /// Runs to the end; `late` delays each report. (points by the model, micros, reports)
    fn run(s: &mut IosScroller, mut now: Micros, late: impl Fn(usize) -> Micros) -> (f32, Micros, Vec<(Micros, Scroll)>) {
        let (start, mut pt, mut n, mut out) = (now, 0.0, 0, Vec::<(Micros, Scroll)>::new());
        while s.pending() {
            assert!(out.len() < 10_000, "never ends");
            now = now.max(s.ready_at()) + late(out.len());
            let r = s.next(now).expect("due");
            let gap = out.last().map_or(APART, |l| now - l.0);
            n = if gap < 140_000 { n + 1 } else { 0 };
            let v = r.wheel + r.pan;
            pt += v.signum() as f32 * step(v, gap, n);
            out.push((now, r));
        }
        (pt, now - start, out)
    }

    #[test]
    fn distances_come_out_to_half_a_unit() {
        for want in [3.0, -9.0, 30.0, -100.0, 417.0, 1234.5, -9000.0] {
            for speed in [10.0, 300.0, 2_000.0, 50_000.0] {
                let mut s = IosScroller::new(speed);
                s.add(want, 0.0);
                let (pt, took, out) = run(&mut s, 7, |i| (i as u64 * 7919) % 9_000);
                assert!((pt - want).abs() <= 1.51, "{pt} for {want} at {speed}");
                assert!(out.windows(2).all(|w| w[1].0 - w[0].0 >= CLOSEST));
                if speed >= 300.0 && want.abs() > 1000.0 {
                    let real = want.abs() / (took as f32 / 1e6);
                    assert!(real <= speed * 1.05 && real > speed.min(2_000.0) * 0.3, "{real} for {speed}");
                }
            }
        }
    }

    #[test]
    fn turning_round_waits() {
        let mut s = IosScroller::new(2_000.0);
        s.add(200.0, 0.0);
        let (_, _, out) = run(&mut s, 0, |_| 0);
        let last = out.last().unwrap().0;
        s.add(-9.0, 0.0);
        assert_eq!(s.ready_at(), last + APART);
        assert_eq!(s.next(last + 149_000), None);
        assert_eq!(s.next(last + APART), Some(Scroll { wheel: -1, pan: 0 }));
    }

    #[test]
    fn both_axes_and_stop() {
        let mut s = IosScroller::new(1_000.0);
        assert!(!s.pending() && s.next(0).is_none());
        s.add(6.0, -6.0);
        s.add(f32::NAN, 0.0);
        let (_, _, out) = run(&mut s, 0, |_| 0);
        assert_eq!(out.iter().map(|r| (r.1.wheel, r.1.pan)).collect::<Vec<_>>(), [(1, 0), (1, 0), (0, -1), (0, -1)]);
        s.add(500.0, 0.0);
        s.stop();
        assert!(!s.pending());
    }
}
