//! The times in which something private may have been on the screen: what came in them gets into no recording and no file.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

/// A time in which something private may have been on the screen, in QPC ticks as pictures are stamped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Private {
    pub from: u64,
    /// None: it lasts.
    pub until: Option<u64>,
    /// Counts them, so that nobody misses one that was over before he looked.
    pub count: u64,
}

impl Private {
    /// What came at `at` may show it. So may everything older: whoever is late with a picture can't tell the times before
    /// this one apart, and in doubt it stays out.
    pub fn covers(&self, at: u64) -> bool {
        self.until.is_none_or(|u| at <= u)
    }
}

/// The newest private time so far. Asked for every picture, so it has to be quick.
pub type LastPrivate = Arc<dyn Fn() -> Option<Private> + Send + Sync>;

/// A flag that remembers when it was up. Used like an `AtomicBool`; the order is always the strictest.
#[derive(Default)]
pub struct Curtain(Mutex<Option<Private>>);

impl Curtain {
    pub fn last(&self) -> Option<Private> {
        *self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn load(&self, _: Ordering) -> bool {
        self.last().is_some_and(|p| p.until.is_none())
    }

    pub fn store(&self, up: bool, _: Ordering) {
        let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        // read under the lock: whoever sees the flag down finds the time, too
        let now = capture::qpc::qpc();
        match &mut *g {
            Some(p) if p.until.is_none() => p.until = (!up).then_some(now),
            p if up => *p = Some(Private { from: now, until: None, count: p.map_or(0, |p| p.count) + 1 }),
            _ => {}
        }
    }

    /// The newest time in which any of them was up. Those that overlap are one.
    pub fn newest(all: &[&Curtain]) -> Option<Private> {
        let mut v: Vec<Private> = all.iter().filter_map(|c| c.last()).collect();
        let count = v.iter().map(|p| p.count).sum();
        let end = |p: &Private| p.until.unwrap_or(u64::MAX);
        v.sort_by_key(|p| std::cmp::Reverse(end(p)));
        let first = *v.first()?;
        let from = v.iter().fold(first.from, |from, p| if end(p) >= from { from.min(p.from) } else { from });
        Some(Private { from, until: first.until, count })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Ordering::SeqCst;

    #[test]
    fn a_curtain_knows_its_times() {
        let (a, b) = (Curtain::default(), Curtain::default());
        assert!(!a.load(SeqCst) && Curtain::newest(&[&a, &b]).is_none());
        a.store(false, SeqCst);
        assert!(a.last().is_none(), "it was never up");
        a.store(true, SeqCst);
        let up = a.last().unwrap();
        a.store(true, SeqCst);
        assert!(a.load(SeqCst) && a.last() == Some(up) && up.covers(u64::MAX));
        b.store(true, SeqCst);
        a.store(false, SeqCst);
        a.store(false, SeqCst);
        let p = Curtain::newest(&[&a, &b]).unwrap();
        assert!(p.from == up.from && p.until.is_none() && p.count == 2, "one is still up: {p:?}");
        b.store(false, SeqCst);
        let p = Curtain::newest(&[&a, &b]).unwrap();
        let end = b.last().unwrap().until.unwrap();
        assert!(p.from == up.from && p.until == Some(end) && p.covers(end) && !p.covers(end + 1));
        // a later one stands alone, and is another
        std::thread::sleep(std::time::Duration::from_millis(1));
        a.store(true, SeqCst);
        a.store(false, SeqCst);
        let q = Curtain::newest(&[&a, &b]).unwrap();
        assert!(q.from > end && q.count == 3, "{q:?}");
    }
}
