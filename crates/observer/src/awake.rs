//! Is the phone on and unlocked? The one place that answers it. Nothing of its screen leaves this PC otherwise: a lock
//! screen shows notifications, and the pictures of it look like any other.
//!
//! "Can't tell" counts as no.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use phone::Frame;
use proto::*;

use crate::lock;
use crate::unit::Unit;

/// So many times it was off are remembered: as long as pictures from then may still be around.
const KEEP: usize = 16;
/// A screen that stands still sends no picture. After so long without one, what is there is what shows now.
const STILL: Duration = Duration::from_millis(1500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phone {
    Open,
    /// The display is off, or it is locked.
    Off,
    /// It can't be asked.
    Unknown,
}

pub fn refused(p: Phone) -> Error {
    match p {
        Phone::Unknown => Error::new(Code::PhoneLocked, "It can't be told whether the phone is locked, so nothing of its screen is shown").user("Unlock the iPhone"),
        _ => Error::new(Code::PhoneLocked, "The phone is locked or its display is off, so nothing is sent and nothing of its screen is shown").user("Unlock the iPhone"),
    }
}

#[derive(Default)]
struct Heard {
    /// When it last said that it is open.
    open: Option<Instant>,
    off: Option<Phone>,
    /// From the last time it was known to be open until it was so again.
    times: VecDeque<(Option<Instant>, Instant)>,
}

#[derive(Default)]
pub struct Awake(Mutex<Heard>);

impl Awake {
    /// What the phone says at `at`. True when it went off just now.
    fn hear(&self, p: Phone, at: Instant) -> bool {
        let mut h = lock(&self.0);
        if p != Phone::Open {
            return h.off.replace(p).is_none();
        }
        if h.off.take().is_some() {
            if h.times.len() == KEEP {
                h.times.pop_front();
            }
            let since = h.open;
            h.times.push_back((since, at));
        }
        h.open = Some(at);
        false
    }

    /// Without asking the phone.
    pub fn is_off(&self) -> bool {
        lock(&self.0).off.is_some()
    }

    /// Whether a picture of that moment shows nothing of a lock screen, as far as is known now.
    pub fn was_open(&self, at: Instant) -> bool {
        let h = lock(&self.0);
        !(h.off.is_some() && h.open.is_none_or(|o| at > o)) && h.times.iter().all(|(from, to)| from.is_some_and(|f| at <= f) || at > *to)
    }
}

impl Unit {
    /// Asks the phone.
    fn phone_now(&self) -> Phone {
        let p = match self.says_locked(Duration::ZERO) {
            Some(false) => Phone::Open,
            Some(true) => Phone::Off,
            None => Phone::Unknown,
        };
        if self.awake.hear(p, Instant::now()) {
            self.forget_what_was_seen();
        }
        p
    }

    /// Before anything of the screen is looked at, and again just before an answer leaves.
    pub fn is_open(&self) -> Result<()> {
        match self.phone_now() {
            Phone::Open => Ok(()),
            Phone::Unknown => Err(self.no_word()),
            p => Err(refused(p)),
        }
    }

    /// `f`, or the first picture since the phone was unlocked.
    pub fn since_open(&self, mut f: Frame, cancelled: &dyn Fn() -> bool) -> Result<Frame> {
        let start = Instant::now();
        while !self.awake.was_open(f.at()) && start.elapsed() < STILL {
            if cancelled() {
                return Err(Error::new(Code::Cancelled, "Cancelled"));
            }
            if self.awake.is_off() {
                return Err(refused(Phone::Off));
            }
            f = self.eyes.newer(f.id(), Duration::from_millis(50)).unwrap_or(f);
        }
        Ok(f)
    }

    /// The phone went off: what is kept may be of its lock screen.
    pub fn forget_what_was_seen(&self) {
        self.shots.forget();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_counts_only_from_a_time_that_was_open_at_both_ends() {
        let t = Instant::now();
        let s = |n| t + Duration::from_secs(n);
        let a = Awake::default();
        assert!(a.was_open(t) && !a.is_off(), "nobody asked yet");
        assert!(!a.hear(Phone::Open, s(10)));
        assert!(a.hear(Phone::Off, s(20)) && !a.hear(Phone::Unknown, s(21)) && !a.hear(Phone::Off, s(22)), "once per change");
        // it may have locked at any moment since it was last asked
        assert!(a.is_off() && a.was_open(s(10)) && !a.was_open(s(11)) && !a.was_open(s(30)));
        assert!(!a.hear(Phone::Open, s(40)));
        assert!(!a.is_off() && a.was_open(s(9)) && !a.was_open(s(11)) && !a.was_open(s(40)) && a.was_open(s(41)));
        assert!(a.hear(Phone::Unknown, s(50)), "and again the next time");
    }

    #[test]
    fn a_phone_found_locked_has_no_picture_from_before() {
        let t = Instant::now();
        let a = Awake::default();
        assert!(a.hear(Phone::Off, t) && !a.was_open(t - Duration::from_secs(1)));
        a.hear(Phone::Open, t);
        assert!(!a.was_open(t - Duration::from_secs(1)) && a.was_open(t + Duration::from_secs(1)));
    }
}
