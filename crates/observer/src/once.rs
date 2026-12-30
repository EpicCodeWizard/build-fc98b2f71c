//! Starting something of which there is one, and which says something while it goes down.

use std::sync::Mutex;

use crate::lock;

/// Starts it unless it is there. Of two at once the second waits, and finds it. `wanted` is asked again when it is up, which
/// can take long. `slot` is where it is kept, and `keep` hears how it went.
pub(crate) fn start<A, T, E>(starting: &Mutex<()>, state: &Mutex<A>, wanted: impl Fn() -> bool, slot: impl Fn(&mut A) -> &mut Option<T>, start: impl FnOnce() -> Result<T, E>, keep: impl FnOnce(&mut A, Option<E>)) {
    let _one = lock(starting);
    if !wanted() || slot(&mut lock(state)).is_some() {
        return;
    }
    let r = start();
    let mut s = lock(state);
    // it tells `state` that it goes down, so that has to be free by then
    let down = match r {
        Ok(t) if wanted() => {
            let old = slot(&mut s).replace(t);
            keep(&mut s, None);
            old
        }
        Ok(t) => Some(t),
        Err(e) => {
            keep(&mut s, Some(e));
            None
        }
    };
    drop(s);
    drop(down);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    use std::sync::mpsc::channel;
    use std::time::Duration;

    #[derive(Default)]
    struct Held {
        radio: Option<Fake>,
        lost: u32,
    }

    /// Says that its phones are gone when it goes down, like the real one.
    struct Fake(std::sync::Weak<Mutex<Held>>);

    impl Drop for Fake {
        fn drop(&mut self) {
            if let Some(h) = self.0.upgrade() {
                lock(&h).lost += 1;
            }
        }
    }

    #[test]
    fn two_at_once_start_one_and_nobody_hangs() {
        let (held, starts) = (Arc::new(Mutex::new(Held::default())), Arc::new(AtomicU32::new(0)));
        let (tx, rx) = channel();
        let one = Arc::new(Mutex::new(()));
        for _ in 0..2 {
            let (h, n, tx, one) = (held.clone(), starts.clone(), tx.clone(), one.clone());
            std::thread::spawn(move || {
                start(&one, &h, || true, |a| &mut a.radio, || {
                    n.fetch_add(1, Relaxed);
                    std::thread::sleep(Duration::from_millis(300));
                    Ok::<_, ()>(Fake(Arc::downgrade(&h)))
                }, |_, _| {});
                let _ = tx.send(());
            });
        }
        let done = (0..2).filter(|_| rx.recv_timeout(Duration::from_secs(10)).is_ok()).count();
        assert_eq!((done, starts.load(Relaxed)), (2, 1), "came back, starts");
        assert!(lock(&held).radio.is_some() && lock(&held).lost == 0);
    }
    #[test]
    fn one_that_nobody_wants_any_more_goes_down_again() {
        let held = Arc::new(Mutex::new(Held::default()));
        let wanted = AtomicU32::new(1);
        start(&Mutex::new(()), &held, || wanted.load(Relaxed) == 1, |a| &mut a.radio, || {
            wanted.store(0, Relaxed);
            Ok::<_, ()>(Fake(Arc::downgrade(&held)))
        }, |_, _| panic!("it isn't kept"));
        assert!(lock(&held).radio.is_none() && lock(&held).lost == 1);
    }
}
