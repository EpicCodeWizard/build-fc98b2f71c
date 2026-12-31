//! Scrolling with a finger, in points: what iOS keeps for itself at the start, and how to let go
//! without a fling. The pieces don't need to know the whole way, so they serve a planned stroke and
//! a caller that follows positions as they come.
//!
//! Measured on iOS 26.4 (iPhone 14 Plus): 74 of 74 scrolls of 1 to 400 pt ended within 1 pt.

use crate::Micros;

/// Before a scroll view moves, the finger has to go this far; from there the content follows it
/// one to one.
pub const SLOP_PT: f64 = 10.0;

/// Where the finger has to be for the content to be somewhere, both from where they started and
/// along one axis. The first move decides on which side the slop lies; it stays there until the
/// finger lifts, also when the content turns back.
#[derive(Debug, Clone, Copy)]
pub struct Slop {
    pt: f64,
    side: f64,
}

impl Slop {
    pub fn new(pt: f64) -> Self {
        Self { pt, side: 0.0 }
    }

    /// Content still at its start leaves the finger there. A live follower's first move is longer by
    /// the slop: ease into it over a few reports if that shows.
    pub fn finger(&mut self, content: f64) -> f64 {
        if self.side == 0.0 && content != 0.0 {
            self.side = content.signum();
        }
        content + self.side * self.pt
    }
}

/// Holding still before letting go. A finger that just stops reporting still flings, however long
/// it waits: iOS takes the speed from the last reports. So it goes on reporting, trembling by less
/// than shows.
#[derive(Debug, Clone, Copy)]
pub struct Still {
    /// How far every second report is off.
    pub tremble_pt: f64,
    /// 90 ms is exact, 45 to 60 borderline, 30 too short.
    pub time: Micros,
}

impl Default for Still {
    fn default() -> Self {
        Self { tremble_pt: 0.3, time: 90_000 }
    }
}

impl Still {
    /// Offsets from the resting place for the reports before the release, one per `event`.
    pub fn offsets(self, event: Micros) -> impl Iterator<Item = f64> {
        let n = self.time.div_ceil(event.max(1)).max(2);
        (1..=n).map(move |i| if i % 2 == 1 { self.tremble_pt } else { 0.0 })
    }
}

/// From rest to rest with the least jerk: the part of the way done after the part `t` of the time.
pub fn ease(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * t * (10.0 + t * (6.0 * t - 15.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_slop_stays_on_its_side() {
        let mut s = Slop::new(SLOP_PT);
        let finger: Vec<f64> = [0.0, -1.0, -50.0, 0.0, 20.0].map(|c| s.finger(c)).into();
        assert_eq!(finger, [0.0, -11.0, -60.0, -10.0, 10.0]);
        assert_eq!(Slop::new(SLOP_PT).finger(400.0), 410.0);
    }

    #[test]
    fn the_end_trembles_for_its_time_and_rests_in_place() {
        let s = Still::default();
        assert_eq!(s.offsets(15_000).collect::<Vec<_>>(), [0.3, 0.0, 0.3, 0.0, 0.3, 0.0]);
        assert_eq!(s.offsets(30_000).count(), 3);
        assert_eq!(s.offsets(500_000).count(), 2, "a slow link still shows no speed");
        assert!(s.offsets(0).count() > 0);
    }

    #[test]
    fn ease_starts_and_ends_at_rest() {
        assert_eq!((ease(-1.0), ease(0.0), ease(0.5), ease(1.0), ease(2.0)), (0.0, 0.0, 0.5, 1.0, 1.0));
        assert!(ease(0.01) < 1e-4 && 1.0 - ease(0.99) < 1e-4);
    }
}
