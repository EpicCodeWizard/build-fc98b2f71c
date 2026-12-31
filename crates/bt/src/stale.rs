//! Noticing that the phone dropped its half of the bond ("Forget This Device") while Windows kept
//! its own. Windows then keeps connecting with a dead key, and may go on accepting reports for a
//! phone that takes none: a sent report proves nothing.
//!
//! What counts, one [`Detector`] per phone:
//! - the phone answers that it has no bond (ATT 0x05 or 0x0F, see `nobond`);
//! - the phone is near and asked for a new classic pairing, or ANCS attempts that reached it
//!   failed, while no encrypted session came up.
//!
//! A verdict waits [`SETTLE`]: iOS shows its own pairing prompt for 30 s, and one the user accepts
//! repairs the bond. Clearing it earlier only makes a second prompt. Out of range, Bluetooth off
//! and notification sharing off never count.

use std::time::{Duration, Instant};

/// Evidence older than this says nothing about the phone now, and a session this recent says the
/// bond works.
pub const WINDOW: Duration = Duration::from_secs(90);
/// Longer than iOS's pairing prompt lives (30 s).
pub const SETTLE: Duration = Duration::from_secs(32);
/// ANCS failures that reached the phone, and the least time between the first and the last.
pub const FAILS: usize = 3;
pub const FAIL_SPAN: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// The phone answered that it has no bond with this PC.
    NoBond,
    /// An ANCS attempt reached the phone and failed ([`ancs_failure_counts`]).
    AncsFailed,
    /// The phone asked for a new classic pairing while Windows holds its keys (`authguard`).
    ClassicRequest,
    /// The phone read our HID service: it is here and tries.
    Trying,
    /// The bond works: ANCS subscribed, or the screen reacted to input. Not a sent report, and
    /// not a HID subscription, which Windows restores from memory.
    Session,
    /// The phone is on USB or on the air, with its Bluetooth on.
    Near(bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    NoBond,
    NoEncryptedLink,
    Unsubscribed,
}

impl Verdict {
    pub fn as_str(self) -> &'static str {
        match self {
            Verdict::NoBond => "the iPhone says it has no pairing with this PC",
            Verdict::NoEncryptedLink => "the iPhone is near and tried to connect, but no encrypted Bluetooth link came up",
            Verdict::Unsubscribed => "the iPhone is near, and notifications keep failing with no encrypted Bluetooth link",
        }
    }
}

/// An ANCS error that reached the phone and is not about notification sharing.
pub fn ancs_failure_counts(detail: &str) -> bool {
    let d = detail.to_ascii_lowercase();
    if d.contains("access denied") || d.contains("authorization") || d.contains("0x80650008") {
        return false;
    }
    d.contains("enable notifications") || d.contains("0x800704c7") || d.contains("operation was canceled") || d.contains("control point")
}

#[derive(Clone, Debug, Default)]
pub struct Detector {
    no_bond: Option<Instant>,
    fails: Vec<Instant>,
    classic: Option<Instant>,
    trying: Option<Instant>,
    session: Option<Instant>,
    near: bool,
}

impl Detector {
    pub fn note(&mut self, ev: Event, now: Instant) {
        self.prune(now);
        let recent = self.session.is_some_and(|t| now.saturating_duration_since(t) < WINDOW);
        match ev {
            Event::Session => {
                self.clear();
                self.session = Some(now);
            }
            // the phone's own word counts right after a session too: the user forgot this PC just now
            Event::NoBond => {
                self.no_bond.get_or_insert(now);
            }
            Event::Near(on) => {
                self.near = on;
                if !on {
                    self.fails.clear();
                    self.trying = None;
                }
            }
            _ if recent => {}
            Event::ClassicRequest => {
                self.classic.get_or_insert(now);
            }
            // away or with Bluetooth off every attempt fails
            Event::AncsFailed if self.near => self.fails.push(now),
            Event::Trying if self.near => {
                self.trying.get_or_insert(now);
            }
            Event::AncsFailed | Event::Trying => {}
        }
    }

    fn prune(&mut self, now: Instant) {
        let fresh = |t: &Instant| now.saturating_duration_since(*t) < WINDOW;
        self.fails.retain(fresh);
        for t in [&mut self.no_bond, &mut self.classic, &mut self.trying] {
            *t = t.filter(fresh);
        }
    }

    /// Evidence that may still add up: ask for the verdict again in a second or two.
    pub fn pending(&self) -> bool {
        self.no_bond.is_some() || !self.fails.is_empty() || self.classic.is_some() || self.trying.is_some()
    }

    pub fn verdict(&mut self, now: Instant) -> Option<Verdict> {
        self.prune(now);
        let settled = |t: Option<Instant>| t.is_some_and(|t| now.saturating_duration_since(t) >= SETTLE);
        if settled(self.no_bond) {
            return Some(Verdict::NoBond);
        }
        if !self.near {
            return None;
        }
        if settled(self.trying) && (!self.fails.is_empty() || self.classic.is_some()) {
            return Some(Verdict::NoEncryptedLink);
        }
        let (first, last) = (self.fails.first()?, self.fails.last()?);
        (self.fails.len() >= FAILS && last.saturating_duration_since(*first) >= FAIL_SPAN && settled(Some(*first))).then_some(Verdict::Unsubscribed)
    }

    /// Starts over: the verdict was acted on.
    pub fn clear(&mut self) {
        *self = Detector { near: self.near, session: self.session, ..Detector::default() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    fn trying(t: Instant) -> Detector {
        let mut d = Detector::default();
        d.note(Event::Near(true), t);
        d.note(Event::Trying, t);
        d
    }

    #[test]
    fn the_phone_s_own_word_counts_after_its_prompt_is_over() {
        let t = Instant::now();
        let mut d = Detector::default();
        d.note(Event::Session, t);
        d.note(Event::NoBond, t + s(5));
        d.note(Event::NoBond, t + s(20));
        assert_eq!(d.verdict(t + s(36)), None);
        assert_eq!(d.verdict(t + s(5) + SETTLE), Some(Verdict::NoBond));
        // the user accepted the prompt
        d.note(Event::Session, t + s(30));
        assert_eq!(d.verdict(t + s(60)), None);
        assert!(!d.pending());
    }

    #[test]
    fn the_phone_tries_and_no_encrypted_link_comes_up() {
        let t = Instant::now();
        for ev in [Event::AncsFailed, Event::ClassicRequest] {
            let mut d = trying(t);
            d.note(ev, t + s(2));
            assert_eq!(d.verdict(t + s(20)), None);
            assert_eq!(d.verdict(t + SETTLE), Some(Verdict::NoEncryptedLink));
        }
        assert_eq!(trying(t).verdict(t + s(60)), None, "trying alone is not enough");
    }

    #[test]
    fn a_working_link_with_a_classic_request_never_fires() {
        let t = Instant::now();
        let mut d = trying(t);
        d.note(Event::AncsFailed, t + s(1));
        d.note(Event::Session, t + s(2));
        d.note(Event::ClassicRequest, t + s(9));
        d.note(Event::AncsFailed, t + s(10));
        for n in [20, 40, 60, 89] {
            assert_eq!(d.verdict(t + s(n)), None, "{n}");
        }
        assert!(!d.pending());
        // long after it, evidence counts again
        let later = t + s(2) + WINDOW;
        d.note(Event::Trying, later);
        d.note(Event::AncsFailed, later + s(1));
        assert_eq!(d.verdict(later + SETTLE), Some(Verdict::NoEncryptedLink));
    }

    #[test]
    fn out_of_range_or_bluetooth_off_never_fires() {
        let t = Instant::now();
        let mut d = Detector::default();
        for i in 0..10 {
            d.note(Event::AncsFailed, t + s(i * 5));
            d.note(Event::Trying, t + s(i * 5));
        }
        assert_eq!(d.verdict(t + s(60)), None);
        assert!(!d.pending());
        let mut d = trying(t);
        d.note(Event::AncsFailed, t + s(1));
        d.note(Event::Near(false), t + s(5));
        d.note(Event::Near(true), t + s(6));
        assert_eq!(d.verdict(t + s(40)), None);
    }

    #[test]
    fn ancs_failures_alone_need_three_over_ten_seconds() {
        let t = Instant::now();
        let mut d = Detector::default();
        d.note(Event::Near(true), t);
        for n in [0, 2, 4] {
            d.note(Event::AncsFailed, t + s(n));
        }
        assert_eq!(d.verdict(t + s(41)), None);
        d.note(Event::AncsFailed, t + s(12));
        assert_eq!(d.verdict(t + s(20)), None);
        assert_eq!(d.verdict(t + SETTLE), Some(Verdict::Unsubscribed));
    }

    #[test]
    fn old_evidence_expires() {
        let t = Instant::now();
        let mut d = trying(t);
        d.note(Event::ClassicRequest, t);
        d.note(Event::NoBond, t);
        assert_eq!(d.verdict(t + WINDOW), None);
        assert!(!d.pending());
    }

    #[test]
    fn which_ancs_errors_count() {
        assert!(ancs_failure_counts("windows error: The operation was canceled by the user. (0x800704C7) (0x800704C7)"));
        assert!(ancs_failure_counts("bluetooth error: failed to enable notifications (status GattCommunicationStatus(1))"));
        assert!(ancs_failure_counts("Control Point write failed: phone unreachable"));
        assert!(!ancs_failure_counts("ATT access denied enabling notifications (security error)"));
        assert!(!ancs_failure_counts("security error: x (0x80650008)"));
        assert!(!ancs_failure_counts("windows error: Element not found. (0x80070490)"));
    }
}
