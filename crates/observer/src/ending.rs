//! Letting go of everything at the end, when any part of it may hang.
//!
//! Every step runs on its own thread with a time limit. One that doesn't finish stays behind, the
//! rest still get their turn, and only those that need it are left out: the process ends soon, and
//! Windows closes whatever is still open.

use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

/// All steps together take less than this, whatever hangs.
pub const WITHIN: Duration = Duration::from_secs(44);
/// Steps say how many of these they may take: seconds, unless a test is in a hurry.
pub const SHARES: u32 = 44;

/// What releasing keys and buttons, and then ending capture, may take. The host has the others.
pub(crate) const INPUT: u32 = 2;
/// The phone gets 3.5 s to end its stream properly.
pub(crate) const CAPTURE: u32 = 8;

type Work = Box<dyn FnOnce() + Send>;

pub struct Step {
    name: &'static str,
    shares: u32,
    /// Takes whatever time is left instead.
    rest: bool,
    /// Before all steps that aren't, wherever it stands in the list.
    first: bool,
    after: &'static [&'static str],
    /// Side by side, so that one phone can't hold up another.
    work: Vec<Work>,
}

impl Step {
    pub fn new(name: &'static str, shares: u32, work: impl FnOnce() + Send + 'static) -> Step {
        Step::each(name, shares, vec![Box::new(work)])
    }

    pub fn each(name: &'static str, shares: u32, work: Vec<Work>) -> Step {
        Step { name, shares, rest: false, first: false, after: &[], work }
    }

    /// Only once these have finished. A step nobody listed doesn't count.
    pub fn after(mut self, names: &'static [&'static str]) -> Step {
        self.after = names;
        self
    }

    /// For what the user feels on the phone: keys, touches and the keyboard and pointer themselves. Nothing else that hangs
    /// or takes its time may hold it up.
    pub fn first(mut self) -> Step {
        self.first = true;
        self
    }

    pub fn with_the_rest(mut self) -> Step {
        self.rest = true;
        self
    }
}

/// Runs the steps in order. What it returns names those that didn't finish, and why.
pub(crate) fn run(mut steps: Vec<Step>, within: Duration) -> Vec<String> {
    let start = Instant::now();
    // otherwise in their order
    steps.sort_by_key(|s| !s.first);
    let (mut open, mut said) = (Vec::new(), Vec::new());
    for s in steps {
        if let Some(on) = s.after.iter().find(|a| open.contains(*a)) {
            tracing::warn!("ending: {} left out, as {on} did not finish", s.name);
            said.push(format!("{} (left out because of {on})", s.name));
            open.push(s.name);
            continue;
        }
        let left = within.saturating_sub(start.elapsed());
        let most = if s.rest { left } else { (within * s.shares / SHARES).min(left) };
        if !step(s.name, most, s.work) {
            said.push(format!("{} (over {:.1} s)", s.name, most.as_secs_f32()));
            open.push(s.name);
        }
    }
    said
}

/// False when it panicked too: nobody knows what it still holds.
fn step(name: &'static str, most: Duration, work: Vec<Work>) -> bool {
    tracing::info!("ending: {name}");
    let t = Instant::now();
    let (tx, rx) = channel();
    let n = work.len();
    for w in work {
        let tx = tx.clone();
        let run = move || {
            let ok = pipe::guarded(w).is_some();
            // also when nobody waits any more: it tells a slow step from a stuck one
            if t.elapsed() > most {
                tracing::warn!("ending: {name} finished late, after {} ms", t.elapsed().as_millis());
            }
            let _ = tx.send(ok);
        };
        let _ = std::thread::Builder::new().name(format!("end-{name}")).spawn(run);
    }
    drop(tx);
    for _ in 0..n {
        let r = rx.recv_timeout(most.saturating_sub(t.elapsed()));
        if r != Ok(true) {
            let why = if r == Err(RecvTimeoutError::Timeout) { "is stuck" } else { "failed" };
            tracing::error!("ending: {name} {why} after {} ms, going on without it", t.elapsed().as_millis());
            return false;
        }
    }
    tracing::info!("ending: {name} done in {} ms", t.elapsed().as_millis());
    true
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    /// What a busy PC may add.
    const LATE: Duration = Duration::from_secs(3);

    type Seen = Arc<Mutex<Vec<&'static str>>>;

    fn note(seen: &Seen, name: &'static str) -> impl FnOnce() + Send + 'static {
        let s = seen.clone();
        move || s.lock().unwrap().push(name)
    }

    fn hang() {
        std::thread::sleep(Duration::from_secs(600));
    }

    /// Input, capture, two independent ones, csmuxd after capture, the driver after both.
    fn all(seen: &Seen, stuck: &'static str) -> Vec<Step> {
        let one = |name: &'static str, shares| if name == stuck { Step::new(name, shares, hang) } else { Step::new(name, shares, note(seen, name)) };
        vec![
            one("input", 4),
            one("capture", 8),
            one("notifications", 4),
            one("bluetooth", 4),
            one("csmuxd", 8).after(&["capture"]),
            one("driver", 4).after(&["capture", "csmuxd"]).with_the_rest(),
        ]
    }

    #[test]
    fn a_stuck_step_holds_up_only_what_needs_it() {
        // a share of this has to be enough for a thread to get its turn on a busy PC
        let within = Duration::from_secs(12);
        for (stuck, ran, open) in [
            ("", vec!["input", "capture", "notifications", "bluetooth", "csmuxd", "driver"], vec![]),
            ("input", vec!["capture", "notifications", "bluetooth", "csmuxd", "driver"], vec!["input (over"]),
            ("capture", vec!["input", "notifications", "bluetooth"], vec!["capture (over", "csmuxd (left out because of capture)", "driver (left out because of capture)"]),
            ("bluetooth", vec!["input", "capture", "notifications", "csmuxd", "driver"], vec!["bluetooth (over"]),
            ("csmuxd", vec!["input", "capture", "notifications", "bluetooth"], vec!["csmuxd (over", "driver (left out because of csmuxd)"]),
            ("driver", vec!["input", "capture", "notifications", "bluetooth", "csmuxd"], vec!["driver (over"]),
        ] {
            let seen = Seen::default();
            let t = Instant::now();
            let said = run(all(&seen, stuck), within);
            assert!(t.elapsed() < within + LATE, "{stuck}: {:?}", t.elapsed());
            let seen = seen.lock().unwrap().clone();
            let sorted = |v: &[&'static str]| { let mut v = v.to_vec(); v.sort(); v };
            assert_eq!(sorted(&seen), sorted(&ran), "{stuck}");
            // what needs another comes after it, the rest in any order
            let at = |n| seen.iter().position(|s| *s == n);
            for (first, then) in [("capture", "csmuxd"), ("csmuxd", "driver")] {
                assert!(at(then).is_none() || at(first) < at(then), "{seen:?}");
            }
            assert_eq!(said.len(), open.len(), "{said:?}");
            assert!(said.iter().zip(open).all(|(s, o)| s.starts_with(o)), "{said:?}");
        }
    }

    #[test]
    fn what_comes_first_waits_for_nothing_else() {
        let seen = Seen::default();
        let steps = vec![
            Step::new("capture", 20, hang),
            Step::new("notifications", 2, note(&seen, "notifications")),
            Step::new("input", 4, note(&seen, "input")).first(),
            Step::new("bluetooth", 4, note(&seen, "bluetooth")).first(),
        ];
        let t = std::thread::spawn(move || run(steps, Duration::from_secs(12)));
        while seen.lock().unwrap().len() < 2 {
            assert!(!t.is_finished());
            std::thread::sleep(Duration::from_millis(1));
        }
        // capture has its time still to come
        assert!(!t.is_finished());
        assert_eq!(*seen.lock().unwrap(), ["input", "bluetooth"]);
        assert_eq!(t.join().unwrap().len(), 1);
    }

    #[test]
    fn everything_stuck_still_ends_in_time() {
        let within = Duration::from_millis(600);
        let t = Instant::now();
        let said = run((0..8).map(|_| Step::new("x", 20, hang)).collect(), within);
        assert_eq!(said.len(), 8);
        assert!(t.elapsed() < within + LATE, "{:?}", t.elapsed());
    }

    #[test]
    fn one_stuck_phone_leaves_the_others_their_turn_and_a_panic_is_not_an_end() {
        let seen = Seen::default();
        let two = Step::each("input", 10, vec![Box::new(hang), Box::new(note(&seen, "second"))]);
        assert_eq!(run(vec![two], Duration::from_secs(8)).len(), 1);
        assert_eq!(*seen.lock().unwrap(), ["second"]);
        let said = run(vec![Step::new("capture", 10, || panic!("on purpose")), Step::new("driver", 10, note(&seen, "driver")).after(&["capture"])], Duration::from_secs(8));
        assert_eq!((said.len(), seen.lock().unwrap().len()), (2, 1));
    }
}
