//! Wheel and pan smoothing.
//!
//! Input goes into a backlog per axis. Each report takes a share of it, so uneven arrival evens
//! out; how much a report may take grows gradually and is tied to the speed of the fingers, so
//! the backlog of a stall is spread over the following reports. Nothing is thrown away except
//! sideways drift while an axis is locked: what comes out is what went in, to within one unit.

use crate::Micros;

/// Raw wheel delta of one notch of a classic mouse.
pub const NOTCH: i32 = 120;

/// A report takes 1/SHARE of the backlog.
const SHARE: f32 = 1.7;
/// Top speed while catching up, relative to the input's.
const CATCH_UP: f32 = 1.6;
/// However slow the input, a backlog shrinks by at least 1/DRAIN per report.
const DRAIN: f32 = 10.0;
/// Speed may grow by this factor from one report to the next.
const RAMP: f32 = 1.5;
/// Window of the input speed estimate.
const SPEED_US: f32 = 50_000.0;
/// Window of the axis comparison.
const RAIL_US: f32 = 80_000.0;
/// No input for this long ends a gesture.
const GESTURE_GAP: Micros = 150_000;
/// The connection interval the limits are written for. A slower link gets larger reports, so the
/// speed on screen stays the same.
const INTERVAL_US: f32 = 15_000.0;

#[derive(Debug, Clone, Copy)]
pub struct ScrollConfig {
    /// Raw delta per unit at multiplier 1; lower is faster.
    pub wheel_step: i32,
    pub pan_step: i32,
    /// Most units per 15 ms report, at multiplier 1.
    pub max_units: i32,
    /// Ignore sideways drift until the gesture is clearly diagonal or changes axis.
    pub axis_lock: bool,
    /// Least time between two reports: a little under the connection interval, so that a stack
    /// which takes reports faster than it sends them cannot drain the backlog in one go.
    pub gap: Micros,
}

impl Default for ScrollConfig {
    fn default() -> Self {
        Self { wheel_step: 80, pan_step: 80, max_units: 6, axis_lock: true, gap: 10_000 }
    }
}

/// The scroll fields of one pointer report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Scroll {
    pub wheel: i8,
    pub pan: i8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rail {
    Free,
    Wheel,
    Pan,
}

#[derive(Debug, Clone)]
struct Axis {
    /// Raw delta per unit at multiplier 1.
    step: i64,
    mult: i64,
    max_units: i64,
    /// Not yet released, in raw delta times multiplier.
    backlog: i64,
    /// Released and not yet a whole unit, same scale. May be up to half a unit in debt.
    rest: i64,
    /// What the last report took from the backlog.
    last_take: f32,
    /// Direction of the last unit sent.
    dir: i64,
    /// Leaky sum of the input over `SPEED_US`.
    flow: f32,
    flow_at: Micros,
}

impl Axis {
    fn new(step: i32, max_units: i32) -> Self {
        Self {
            step: step.max(1) as i64,
            mult: 1,
            max_units: max_units.clamp(1, 127) as i64,
            backlog: 0,
            rest: 0,
            last_take: 0.0,
            dir: 0,
            flow: 0.0,
            flow_at: 0,
        }
    }

    fn set_multiplier(&mut self, mult: i64) {
        if mult != self.mult {
            self.backlog = self.backlog * mult / self.mult;
            self.rest = self.rest * mult / self.mult;
            self.flow = self.flow * mult as f32 / self.mult as f32;
            self.last_take = self.last_take * mult as f32 / self.mult as f32;
            self.mult = mult;
        }
    }

    fn add(&mut self, raw: i32, now: Micros) {
        let v = raw as i64 * self.mult;
        self.backlog = self.backlog.saturating_add(v);
        self.flow = self.flow * decay(self.flow_at, now, SPEED_US) + v.abs() as f32;
        self.flow_at = now;
    }

    /// Input speed per report of `interval` microseconds.
    fn speed(&self, now: Micros, interval: f32) -> f32 {
        self.flow * decay(self.flow_at, now, SPEED_US) * interval / SPEED_US
    }

    fn next(&mut self, now: Micros, interval: f32) -> i8 {
        let sign = self.backlog.signum();
        let owed = self.backlog.abs();
        if self.last_take * (sign as f32) <= 0.0 {
            self.last_take = 0.0;
        }
        let whole = (self.step * self.mult) as f32;
        let slower = (interval / INTERVAL_US).max(1.0);
        let most = whole * self.max_units as f32 * slower;
        let owed_f = owed as f32;
        let calm = (self.speed(now, interval) * CATCH_UP).max(owed_f / DRAIN * slower).max(self.step as f32);
        let ramp = (self.last_take.abs() * RAMP).max(whole);
        // the floor finishes a gesture's tail instead of halving it for ever
        let want = (owed_f / SHARE).max(self.step as f32 * 0.5);
        let take = (want.min(calm).min(ramp).min(most).ceil() as i64).min(owed) * sign;
        self.backlog -= take;
        self.last_take = take as f32;
        self.rest += take;
        self.units(((self.max_units * self.mult) as f32 * slower) as i64)
    }

    /// Rounds to the nearest unit, so a small gesture answers half a unit in. Turning round needs
    /// a full unit, or a resting finger would flicker between two positions.
    fn units(&mut self, most: i64) -> i8 {
        let dir = self.rest.signum();
        let bias = if dir == self.dir || self.dir == 0 { self.step / 2 } else { 0 };
        let n = ((self.rest.abs() + bias) / self.step).min(most.min(127));
        if n != 0 {
            self.dir = dir;
            self.rest -= n * dir * self.step;
        }
        (n * dir) as i8
    }

    /// Whether another call to `next` has anything to do.
    fn pending(&self) -> bool {
        let bias = if self.rest.signum() == self.dir || self.dir == 0 { self.step / 2 } else { 0 };
        self.backlog != 0 || self.rest.abs() + bias >= self.step
    }

    fn stop(&mut self) {
        self.backlog = 0;
        self.rest = 0;
        self.last_take = 0.0;
        self.dir = 0;
        self.flow = 0.0;
    }

    fn drop_crumbs(&mut self) {
        if (self.backlog + self.rest).abs() < self.step {
            self.stop();
        }
    }
}

/// `1 / (1 + dt/tau)`: close enough to an exponential, without the call.
fn decay(from: Micros, now: Micros, tau: f32) -> f32 {
    1.0 / (1.0 + now.saturating_sub(from) as f32 / tau)
}

/// Raw wheel and pan deltas in, at most one [`Scroll`] per connection event out.
#[derive(Debug, Clone)]
pub struct Scroller {
    wheel: Axis,
    pan: Axis,
    axis_lock: bool,
    gap: Micros,
    rail: Rail,
    /// Recent movement per axis, for the lock.
    pull: [f32; 2],
    pull_at: Micros,
    asked_at: Option<Micros>,
    last_gap: f32,
    /// Smoothed time between reports.
    interval: f32,
}

impl Scroller {
    pub fn new(cfg: ScrollConfig) -> Self {
        Self {
            wheel: Axis::new(cfg.wheel_step, cfg.max_units),
            pan: Axis::new(cfg.pan_step, cfg.max_units),
            axis_lock: cfg.axis_lock,
            gap: cfg.gap,
            rail: Rail::Free,
            pull: [0.0; 2],
            pull_at: 0,
            asked_at: None,
            last_gap: INTERVAL_US,
            interval: INTERVAL_US,
        }
    }

    /// Fine units per whole unit, once the phone has switched its resolution multiplier on.
    /// 1 is the safe value: a phone that ignores the feature scrolls a whole notch per unit.
    pub fn set_multiplier(&mut self, wheel: u8, pan: u8) {
        self.wheel.set_multiplier(wheel.max(1) as i64);
        self.pan.set_multiplier(pan.max(1) as i64);
    }

    /// Raw vertical delta, 120 per notch, any size.
    pub fn wheel(&mut self, raw: i32, now: Micros) {
        if self.admit(Rail::Wheel, raw, now) {
            self.wheel.add(raw, now);
        }
    }

    /// Raw horizontal delta, 120 per notch, any size.
    pub fn pan(&mut self, raw: i32, now: Micros) {
        if self.admit(Rail::Pan, raw, now) {
            self.pan.add(raw, now);
        }
    }

    /// Whether a delta on `axis` counts, or is drift beside the locked axis.
    fn admit(&mut self, axis: Rail, raw: i32, now: Micros) -> bool {
        if raw == 0 {
            return false;
        }
        if !self.axis_lock {
            return true;
        }
        if now.saturating_sub(self.pull_at) > GESTURE_GAP {
            self.pull = [0.0; 2];
            self.rail = Rail::Free;
        }
        let d = decay(self.pull_at, now, RAIL_US);
        self.pull_at = now;
        self.pull = self.pull.map(|p| p * d);
        self.pull[(axis == Rail::Pan) as usize] += raw.unsigned_abs() as f32;
        let [w, p] = self.pull;
        let rail = match self.rail {
            Rail::Wheel if p <= w * 0.6 => Rail::Wheel,
            Rail::Pan if w <= p * 0.6 => Rail::Pan,
            // the axis changed or the gesture is diagonal
            _ if p < w * 0.25 => Rail::Wheel,
            _ if w < p * 0.25 => Rail::Pan,
            _ => Rail::Free,
        };
        if rail != self.rail {
            match rail {
                Rail::Wheel => self.pan.drop_crumbs(),
                Rail::Pan => self.wheel.drop_crumbs(),
                Rail::Free => {}
            }
            self.rail = rail;
        }
        self.rail == Rail::Free || self.rail == axis
    }

    /// The scroll for the report about to go out; `None` when there is nothing to say or the last
    /// answer is less than a gap old. Call once per connection event while
    /// [`pending`](Self::pending).
    pub fn next(&mut self, now: Micros) -> Option<Scroll> {
        if self.asked_at.is_some_and(|at| now.saturating_sub(at) < self.gap) {
            return None;
        }
        if let Some(at) = self.asked_at.replace(now) {
            let dt = now.saturating_sub(at) as f32;
            // one long gap is a stall or a pause; two in a row are a slower link
            let sample = dt.min(self.last_gap).clamp(5_000.0, 200_000.0);
            self.interval += (sample - self.interval) * 0.2;
            self.last_gap = dt;
        }
        let s = Scroll { wheel: self.wheel.next(now, self.interval), pan: self.pan.next(now, self.interval) };
        (s != Scroll::default()).then_some(s)
    }

    pub fn pending(&self) -> bool {
        self.wheel.pending() || self.pan.pending()
    }

    /// Takes back a report the link refused, so its distance is not lost.
    pub fn put_back(&mut self, s: Scroll) {
        self.wheel.backlog += s.wheel as i64 * self.wheel.step;
        self.pan.backlog += s.pan as i64 * self.pan.step;
    }

    /// Drops what has not gone out: a click, a key or the end of the session ends the scroll.
    pub fn stop(&mut self) {
        self.wheel.stop();
        self.pan.stop();
        self.rail = Rail::Free;
        self.pull = [0.0; 2];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drain(s: &mut Scroller, now: &mut Micros) -> Vec<Scroll> {
        let mut out = Vec::new();
        for _ in 0..10_000 {
            if !s.pending() {
                return out;
            }
            *now += 15_000;
            out.extend(s.next(*now));
        }
        panic!("never settles");
    }

    #[test]
    fn a_notch_answers_in_the_first_report() {
        let mut s = Scroller::new(ScrollConfig::default());
        s.wheel(NOTCH, 0);
        assert_eq!(s.next(1_000), Some(Scroll { wheel: 1, pan: 0 }));
        let mut now = 1_000;
        let rest: i32 = drain(&mut s, &mut now).iter().map(|r| r.wheel as i32).sum();
        assert!(rest <= 1);
    }

    #[test]
    fn nothing_in_nothing_out() {
        let mut s = Scroller::new(ScrollConfig::default());
        assert!(!s.pending());
        assert_eq!(s.next(0), None);
        s.wheel(0, 5);
        assert!(!s.pending());
    }

    #[test]
    fn a_backlog_is_spread_and_keeps_its_distance() {
        let mut s = Scroller::new(ScrollConfig::default());
        s.wheel(-80 * 40, 0);
        let mut now = 0;
        let out = drain(&mut s, &mut now);
        assert_eq!(out.iter().map(|r| r.wheel as i32).sum::<i32>(), -40);
        assert!(out.iter().all(|r| (-6..=0).contains(&r.wheel)));
        assert!(out[0].wheel >= -1, "{out:?}");
    }

    #[test]
    fn opposite_input_cancels_what_is_still_waiting() {
        let mut s = Scroller::new(ScrollConfig::default());
        s.wheel(800, 0);
        s.next(1_000);
        s.wheel(-800, 2_000);
        let mut now = 2_000;
        let after: i32 = drain(&mut s, &mut now).iter().map(|r| r.wheel as i32).sum();
        assert_eq!(after, -1, "only what already went out is taken back");
    }

    #[test]
    fn a_resting_finger_does_not_flicker() {
        let mut s = Scroller::new(ScrollConfig { axis_lock: false, ..Default::default() });
        let mut sent = 0;
        for i in 0..400u64 {
            s.wheel(if i % 2 == 0 { 45 } else { -45 }, i * 15_000);
            sent += s.next(i * 15_000).is_some() as u32;
        }
        assert!(sent <= 2, "{sent}");
    }

    #[test]
    fn drift_is_ignored_and_a_new_axis_takes_over() {
        let mut s = Scroller::new(ScrollConfig { wheel_step: 10, pan_step: 10, ..Default::default() });
        let mut now = 0;
        let mut total = (0, 0);
        let mut run = |s: &mut Scroller, w: i32, p: i32| {
            total = (0, 0);
            for _ in 0..60 {
                now += 8_000;
                s.wheel(w, now);
                s.pan(p, now);
                if let Some(r) = s.next(now) {
                    total = (total.0 + r.wheel as i32, total.1 + r.pan as i32);
                }
            }
            total
        };
        let (_, pan) = run(&mut s, 20, 4);
        assert_eq!(pan, 0);
        // turned sideways without lifting
        let (_, pan) = run(&mut s, 3, 20);
        assert!(pan > 80, "{pan}");
        // on purpose diagonal
        let (w, p) = run(&mut s, 20, 18);
        assert!(w > 80 && p > 80, "{w} {p}");
    }

    #[test]
    fn a_refused_report_is_scrolled_later() {
        let mut s = Scroller::new(ScrollConfig::default());
        s.wheel(800, 0);
        let mut now = 20_000;
        let lost = s.next(now).unwrap();
        s.put_back(lost);
        assert_eq!(drain(&mut s, &mut now).iter().map(|r| r.wheel as i32).sum::<i32>(), 10);
    }

    #[test]
    fn stop_forgets() {
        let mut s = Scroller::new(ScrollConfig::default());
        s.wheel(5_000, 0);
        s.stop();
        assert!(!s.pending());
        assert_eq!(s.next(10), None);
    }

    #[test]
    fn the_multiplier_rescales_what_is_waiting() {
        let mut s = Scroller::new(ScrollConfig::default());
        s.wheel(80 * 5, 0);
        s.set_multiplier(8, 8);
        let mut now = 0;
        assert_eq!(drain(&mut s, &mut now).iter().map(|r| r.wheel as i32).sum::<i32>(), 40);
    }
}
