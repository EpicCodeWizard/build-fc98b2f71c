//! When the turns of the wheel go out. iOS takes the time between two of them for how fast the wheel turns, so the time
//! that sending takes must not add to it.

use std::time::{Duration, Instant};

use proto::Result;

pub(crate) trait Clock {
    fn now(&self) -> Instant;
    /// Fails when the call was aborted.
    fn until(&self, t: Instant) -> Result<()>;
}

/// Sends so many turns so far apart, burst by burst, with `pause` between two bursts. Counted from when a turn went out,
/// not from when `send` came back, but never sooner than `least` after that. A late one shifts all that follow: closer
/// together they would count as a faster wheel. Gives the times asked for and the real ones.
pub(crate) fn turns(clock: &impl Clock, bursts: &[(u32, Duration)], pause: Duration, least: Duration, mut send: impl FnMut(usize) -> Result<()>) -> Result<Vec<(Duration, Duration)>> {
    let (mut due, mut last, mut gaps) = (clock.now(), None, Vec::new());
    for (k, (n, gap)) in bursts.iter().enumerate() {
        for i in 0..*n {
            clock.until(due)?;
            let out = clock.now();
            if let Some((before, asked)) = last {
                gaps.push((asked, out - before));
            }
            send(k)?;
            let next = if i + 1 < *n { *gap } else { pause };
            due = (out + next).max(clock.now() + least);
            last = Some((out, next));
        }
    }
    Ok(gaps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// Its time only passes when somebody waits or sends. Every wait ends a little late, as Windows' do.
    struct Fake {
        t: Cell<Instant>,
        seed: Cell<u32>,
        late: u32,
    }

    impl Fake {
        fn up_to(&self, ms: u32) -> Duration {
            self.seed.set(self.seed.get().wrapping_mul(1_103_515_245).wrapping_add(12_345));
            Duration::from_micros(((self.seed.get() >> 8) % (ms * 1000 + 1)) as u64)
        }
        fn pass(&self, d: Duration) {
            self.t.set(self.t.get() + d);
        }
    }

    impl Clock for Fake {
        fn now(&self) -> Instant {
            self.t.get()
        }
        fn until(&self, t: Instant) -> Result<()> {
            if t > self.now() {
                self.t.set(t);
                self.pass(self.up_to(self.late));
            }
            Ok(())
        }
    }

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn the_time_to_send_does_not_add_to_the_gaps() {
        for seed in 0..200 {
            let c = Fake { t: Cell::new(Instant::now()), seed: Cell::new(seed), late: 2 };
            let bursts = [(3, MS * 80), (3, MS * 60), (4, MS * 45), (5, MS * 15), (1, MS * 15)];
            let v = turns(&c, &bursts, MS * 200, MS * 15, |_| {
                c.pass(c.up_to(36));
                Ok(())
            })
            .unwrap();
            assert_eq!(v.len(), 15);
            for (asked, real) in v {
                assert!(real >= asked, "{asked:?} became {real:?}: closer together is a faster wheel");
                // 36 to send, 15 until the next one may go, 2 late
                assert!(real <= asked.max(MS * 51) + MS * 2, "{asked:?} became {real:?}");
            }
        }
    }

    #[test]
    fn a_late_turn_shifts_the_rest() {
        let c = Fake { t: Cell::new(Instant::now()), seed: Cell::new(1), late: 0 };
        let n = Cell::new(0);
        let v = turns(&c, &[(5, MS * 60)], MS * 200, MS * 15, |_| {
            n.set(n.get() + 1);
            c.pass(if n.get() == 2 { MS * 300 } else { MS * 20 });
            Ok(())
        })
        .unwrap();
        assert_eq!(v.iter().map(|g| g.1.as_millis()).collect::<Vec<_>>(), [60, 315, 60, 60]);
    }

    #[test]
    fn nothing_more_goes_out_after_a_failure() {
        let c = Fake { t: Cell::new(Instant::now()), seed: Cell::new(1), late: 0 };
        let n = Cell::new(0);
        let r = turns(&c, &[(5, MS * 60)], MS * 200, MS * 15, |_| {
            n.set(n.get() + 1);
            if n.get() == 3 { Err(proto::Error::new(proto::Code::PhoneNotReady, "gone")) } else { Ok(()) }
        });
        assert!(r.is_err() && n.get() == 3);
    }
}
