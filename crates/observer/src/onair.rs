//! One Bluetooth keyboard and pointer for all iPhones of this PC. Each report goes to one of them, but publishing the services
//! anew, or taking the keyboard away, happens to all. So whoever needs that waits until nobody works on another phone, and
//! nothing begins there meanwhile.

use std::collections::HashMap;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use proto::{Code, Error, Result};

use crate::unit::Unit;
use crate::{Core, lock};

#[derive(Default)]
struct State {
    /// The phone it is done for, and by which attempt.
    owner: Option<(String, u64)>,
    count: u64,
    /// When it was done last, and for which phone.
    done: Option<(Instant, String)>,
}

#[derive(Default)]
pub struct OnAir {
    state: Mutex<State>,
    over: Condvar,
    /// How often somebody found another phone busy and waited on. Only tests ask.
    pub(crate) waits: AtomicU64,
}

/// Bluetooth is taken down for this phone's sake. Nothing begins on another one until this is dropped.
pub(crate) struct Alone {
    air: Arc<OnAir>,
    number: u64,
}

impl Drop for Alone {
    fn drop(&mut self) {
        let mut s = lock(&self.air.state);
        if let Some((udid, _)) = s.owner.take_if(|o| o.1 == self.number) {
            s.done = Some((Instant::now(), udid));
        }
        drop(s);
        self.air.over.notify_all();
    }
}

impl OnAir {
    /// Somebody takes it down for another phone now. Whoever begins has to have their turn before they ask: one of the two
    /// then sees the other.
    pub(crate) fn taken_from(&self, udid: &str) -> bool {
        lock(&self.state).owner.as_ref().is_some_and(|o| o.0 != udid)
    }

    pub(crate) fn wait(&self, most: Duration) {
        let s = lock(&self.state);
        if s.owner.is_some() {
            drop(self.over.wait_timeout(s, most));
        }
    }

    /// When it went down last, if that was for another phone's sake.
    pub(crate) fn last_for_another(&self, udid: &str) -> Option<Instant> {
        lock(&self.state).done.as_ref().filter(|d| d.1 != udid).map(|d| d.0)
    }

    fn begin(self: &Arc<Self>, udid: &str) -> Option<Alone> {
        let mut s = lock(&self.state);
        if s.owner.is_some() {
            return None;
        }
        s.count += 1;
        s.owner = Some((udid.into(), s.count));
        Some(Alone { air: self.clone(), number: s.count })
    }
}

impl Core {
    /// The other phones somebody works on: a call runs, or a finger was left down between two.
    fn at_work(&self, u: &Unit) -> Option<Arc<Unit>> {
        let units: HashMap<_, _> = lock(&self.units).clone();
        units.into_values().find(|o| o.udid != u.udid && (o.in_call() || o.held().is_some()))
    }

    /// Before Bluetooth goes down for all phones, for the sake of `u`. An error is one that can be tried again: nothing happened.
    pub(crate) fn alone_on_air(&self, u: &Unit, until: Instant, stopped: &dyn Fn() -> bool) -> Result<Alone> {
        let busy = |o: Option<String>| {
            let who = o.map_or("Another iPhone".into(), |n| format!("'{n}'"));
            let e = Error::new(Code::PhoneBusy, format!("Bluetooth has to be connected again for this iPhone, which interrupts every iPhone of this PC, and {who} is being used just now. Try again when it is free"));
            Error { retryable: true, ..e }
        };
        // two that need it at once: one gives way, or both would wait for each other
        let a = self.on_air.begin(&u.udid).ok_or_else(|| busy(None))?;
        let end = until.min(Instant::now() + self.cfg.pace.others);
        while let Some(o) = self.at_work(u) {
            if stopped() || self.stopping.load(Relaxed) {
                return Err(Error::new(Code::Cancelled, "Cancelled"));
            }
            if Instant::now() >= end {
                return Err(busy(Some(o.called())));
            }
            self.on_air.waits.fetch_add(1, Relaxed);
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(a)
    }

    /// Bluetooth went down for another phone's sake since this one was last used: waits until it is back. When that was, for
    /// whoever then wakes the pointer.
    pub(crate) fn came_back(&self, u: &Unit, stopped: &dyn Fn() -> bool) -> Option<Instant> {
        let at = self.on_air.last_for_another(&u.udid).filter(|at| *lock(&u.roused) != Some(*at))?;
        let end = at + self.cfg.pace.reconnect;
        while u.hands().is_err() && Instant::now() < end && !stopped() {
            self.host.changed(Duration::from_millis(50));
        }
        Some(at)
    }

    /// Taking the keyboard away takes it from every phone. None: no other one listens now.
    pub(crate) fn listens_too(&self, u: &Unit) -> Option<String> {
        let bonds = self.host.bonds();
        let other = |id: &String| *id != u.udid && self.host.link(id).is_some_and(|l| l.verified && bonds.iter().any(|b| b.id == l.bond && b.listening));
        self.host.known().into_iter().find(other).map(|id| self.unit(&id).called())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_at_a_time_and_its_end_is_known() {
        let air = Arc::<OnAir>::default();
        let a = air.begin("a").unwrap();
        assert!(air.begin("b").is_none() && air.begin("a").is_none());
        assert!(air.taken_from("b") && !air.taken_from("a"));
        assert!(air.last_for_another("b").is_none());
        drop(a);
        assert!(!air.taken_from("b"));
        assert!(air.last_for_another("b").is_some());
        assert!(air.last_for_another("a").is_none(), "it waited for itself");
        drop(air.begin("b").unwrap());
    }
}
