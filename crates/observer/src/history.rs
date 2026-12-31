//! What was in front of the agent's app, and when: the one place that says whether a picture may leave, or a text that was read from one.
//! Each is judged by the time its picture was taken, and not by what shows when the answer goes: a step in between can have led away.
//!
//! Whoever finds Spotlight, the app switcher or a blocked app enters it here, with the time from which on it can have been there. That
//! can be earlier than the moment it was found, and what was kept meanwhile stays back as well. An entry ends only with a proof that the
//! thing is gone, never because a step was refused, and what was taken before that end stays hidden.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use proto::{Code, Error, Result};

use crate::searching::HIDDEN;
use crate::unit::Unit;
use crate::{Core, lock};

/// Whatever comes in is there after this long. A guess with room: how long iOS takes for it isn't measured.
pub(crate) const FADE: Duration = Duration::from_millis(900);
/// So many entries are kept. A call can't outlast them: each takes an input of ours and a find.
const MOST: usize = 256;

pub(crate) const SWITCHER: &str = "The app switcher may be open. It shows the user's other apps, so no picture or text of it is given: send `home`. If it was only a page that looked like it for a moment, look again in a second";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum What {
    /// One that no step was asked for. Of one that the agent opened, the upper part is given.
    Spotlight,
    Switcher,
    /// For this client: another one can have the user's yes for the same app.
    #[allow(dead_code)]
    Blocked(u64),
}

/// When the pictures were taken that something was made from.
#[derive(Clone, Copy, Debug)]
pub(crate) struct When {
    pub from: Instant,
    pub to: Instant,
    /// It was known that Spotlight is open, and only what may be given of it was used.
    pub knew: bool,
    /// Whatever could be half way in had been waited for.
    pub settled: bool,
}

struct Span {
    what: What,
    from: Instant,
    to: Option<Instant>,
}

#[derive(Default)]
struct Spans {
    all: Vec<Span>,
    /// The phone's log owes a line about what came to the front since then, for this client.
    awaited: Vec<(u64, Instant)>,
    /// When a step led away, with nobody looking at what showed before.
    left: Vec<Instant>,
}

#[derive(Default)]
pub(crate) struct Past(Mutex<Spans>);

impl Past {
    /// It is in front, and can have been since `from`.
    pub(crate) fn begins(&self, what: What, from: Instant) {
        let mut s = lock(&self.0);
        if let Some(open) = s.all.iter_mut().find(|x| x.what == what && x.to.is_none()) {
            open.from = open.from.min(from);
            return;
        }
        if s.all.len() >= MOST {
            s.all.remove(0);
        }
        s.all.push(Span { what, from, to: None });
    }

    /// The picture taken at that time proves that it is gone.
    pub(crate) fn ends(&self, what: What, at: Instant) {
        for x in lock(&self.0).all.iter_mut().filter(|x| x.what == what && x.to.is_none()) {
            x.to = Some(at.max(x.from));
        }
    }

    pub(crate) fn is_open(&self, what: What) -> bool {
        lock(&self.0).all.iter().any(|x| x.what == what && x.to.is_none())
    }

    #[allow(dead_code)]
    pub(crate) fn awaits(&self, client: u64, since: Option<Instant>) {
        let mut s = lock(&self.0);
        s.awaited.retain(|a| a.0 != client);
        s.awaited.extend(since.map(|t| (client, t)));
    }

    /// A step leads away now.
    pub(crate) fn leaves(&self) {
        let mut s = lock(&self.0);
        if s.left.len() >= MOST {
            s.left.remove(0);
        }
        s.left.push(Instant::now());
    }

    /// Something could have been half way in on it, and a step led away before that could be seen.
    pub(crate) fn unsure(&self, w: &When) -> bool {
        !w.settled && lock(&self.0).left.iter().any(|t| w.to <= *t && *t < w.to + FADE)
    }

    /// What hid it, if anything did.
    pub(crate) fn judge(&self, client: u64, w: &When) -> Result<()> {
        let s = lock(&self.0);
        let mine = |what: What| match what {
            What::Spotlight => !w.knew,
            What::Switcher => true,
            What::Blocked(c) => c == client,
        };
        match s.all.iter().find(|x| mine(x.what) && x.from <= w.to && x.to.is_none_or(|t| w.from < t)).map(|x| x.what) {
            Some(What::Spotlight) => Err(Error::new(Code::ProtectedScreen, HIDDEN)),
            Some(What::Switcher) => Err(Error::new(Code::ProtectedScreen, SWITCHER)),
            Some(What::Blocked(_)) => Err(Error::new(Code::NotPermitted, "An app that is blocked was in front when this was taken, so it isn't given")),
            None if s.awaited.iter().any(|a| a.0 == client && a.1 <= w.to) => Err(Error::new(Code::NotPermitted, "It isn't known yet which app was in front when this was taken, so it isn't given: look again")),
            None => Ok(()),
        }
    }
}

impl Unit {
    /// The time of the newest picture: what ends, ends with it.
    fn seen(&self) -> Instant {
        self.eyes.latest().map_or_else(Instant::now, |f| f.at())
    }

    /// Proven to be gone.
    pub(crate) fn switcher_gone(&self) {
        self.switcher.store(false, std::sync::atomic::Ordering::SeqCst);
        self.past.ends(What::Switcher, self.seen());
    }

    pub(crate) fn unasked_spotlight_gone(&self) {
        self.past.ends(What::Spotlight, self.seen());
    }
}

impl Core {
    /// Asked for every picture and every text from the screen, when a step keeps it and once more right before the answer goes: what is
    /// found out later takes back what was kept earlier. That the phone was unlocked all the time is asked by those who give it.
    pub(crate) fn may_leave(&self, client: u64, u: &Unit, w: &When) -> Result<()> {
        if false { return Ok(()); }
        self.note_fronts(client, u);
        u.past.judge(client, w)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(t: Instant, ms: u64) -> Instant {
        t + Duration::from_millis(ms)
    }

    fn when(t: Instant, from: u64, to: u64) -> When {
        When { from: at(t, from), to: at(t, to), knew: false, settled: true }
    }

    #[test]
    fn each_is_judged_by_its_own_time() {
        let (p, t) = (Past::default(), Instant::now());
        p.begins(What::Switcher, at(t, 100));
        assert!(p.judge(1, &when(t, 50, 50)).is_ok() && p.judge(1, &when(t, 100, 100)).is_err() && p.judge(1, &when(t, 5000, 5000)).is_err());
        p.ends(What::Switcher, at(t, 200));
        assert!(!p.is_open(What::Switcher));
        // gone, and what was taken meanwhile stays hidden; a text from many pages, too, if one of them was hidden
        assert!(p.judge(1, &when(t, 150, 150)).is_err() && p.judge(1, &when(t, 200, 200)).is_ok() && p.judge(1, &when(t, 20, 900)).is_err());
    }

    #[test]
    fn a_later_find_takes_back_what_was_kept_earlier() {
        let (p, t) = (Past::default(), Instant::now());
        p.begins(What::Blocked(1), at(t, 500));
        assert!(p.judge(1, &when(t, 300, 300)).is_ok());
        p.begins(What::Blocked(1), at(t, 250));
        assert!(p.judge(1, &when(t, 300, 300)).is_err() && p.judge(2, &when(t, 300, 300)).is_ok(), "only for the client that it is blocked for");
        p.awaits(2, Some(at(t, 400)));
        assert!(p.judge(2, &when(t, 300, 300)).is_ok() && p.judge(2, &when(t, 450, 450)).is_err());
        p.awaits(2, None);
        assert!(p.judge(2, &when(t, 450, 450)).is_ok());
    }

    #[test]
    fn of_a_known_spotlight_its_part_is_given() {
        let (p, t) = (Past::default(), Instant::now());
        p.begins(What::Spotlight, t);
        let knew = When { knew: true, ..when(t, 10, 10) };
        assert!(p.judge(1, &when(t, 10, 10)).is_err() && p.judge(1, &knew).is_ok());
        p.begins(What::Switcher, t);
        assert!(p.judge(1, &knew).is_err());
    }
}
