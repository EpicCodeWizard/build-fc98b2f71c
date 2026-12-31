//! Which app is in front, from the one line that SpringBoard logs at each change:
//! `Front display did change: <SBApplication: 0x302872df0; com.apple.mobilecal>`, or `(null)` for none. Seen in reports
//! from iOS 13 to 26.5. It has no app name and no language in it.
//!
//! Only SpringBoard's lines come to the PC, and nothing of them leaves [`line`] but the state: they may name other apps.
//! What isn't known is `Unknown`, never `Nobody`.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use phone::FrontApp;
use proto::{Error, Result};
use tokio::sync::watch;

use crate::error::*;
use crate::link::{quiet, run, runtime, Link};
use crate::trace::{parse, processes, Feed, Parsed};

const SPRINGBOARD: &str = "SpringBoard";
const LINE: &str = "Front display did change";
/// After this long without any line, look whether SpringBoard is still the same: the stream of a dead one stays silent.
const SILENT: Duration = Duration::from_secs(10);
const OPENS: Duration = Duration::from_secs(12);
/// States that are kept, for one that was over before anybody asked.
const KEPT: usize = 32;

/// None: a line about something else.
pub(crate) fn line(message: &str) -> Option<FrontApp> {
    let rest = message.split_once(LINE)?.1.trim_start_matches(':').trim();
    if rest == "(null)" {
        return Some(FrontApp::Nobody);
    }
    let id = rest.strip_prefix("<SBApplication:").and_then(|r| r.split_once(';')).map(|r| r.1.trim_start());
    // after the id there may be more some day
    let id = id.and_then(|r| r.split([';', '>', ' ']).next()).filter(|i| rest.ends_with('>') && is_bundle_id(i));
    Some(id.map_or(FrontApp::Unknown, |i| FrontApp::App(i.into())))
}

pub(crate) fn is_bundle_id(s: &str) -> bool {
    s.len() <= 255 && s.contains('.') && s.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
}

/// How the stream did. Numbers only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrontCounts {
    /// Of SpringBoard.
    pub lines: u64,
    /// Of other processes, dropped here: 0 if the phone filters as it was asked to.
    pub foreign: u64,
    /// Records in an unknown form, and lines about the front that say nothing we know.
    pub unreadable: u64,
    pub breaks: u64,
    /// SpringBoard writes the same state twice at times: once is a change.
    pub repeats: u64,
    /// From the phone writing the last change to it being here, in ms, by the two clocks as they are.
    pub took: Option<i64>,
}

#[derive(Default)]
struct State {
    counts: FrontCounts,
    next_took: Option<i64>,
    /// The last one is now. Numbered from 1.
    seen: VecDeque<(u64, FrontApp, Instant)>,
    changes: u64,
    /// SpringBoard's process while the stream is open.
    pid: Option<u32>,
    /// When its last line came.
    heard: Option<Instant>,
    /// Why the first try to open it failed.
    failed: Option<Error>,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    news: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn count(&self, f: impl FnOnce(&mut FrontCounts)) {
        f(&mut self.lock().counts);
    }

    /// When the phone wrote the line that comes next.
    fn told(&self, at: u64) {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as i64;
        self.lock().next_took = Some(now - at as i64);
    }

    fn put(&self, a: FrontApp) {
        let mut s = self.lock();
        // a late repeat must not prove what somebody did after the first
        if a != FrontApp::Unknown && s.seen.back().is_some_and(|l| l.1 == a) {
            s.counts.repeats += 1;
            s.next_took = None;
            return;
        }
        s.counts.took = s.next_took.take();
        s.changes += 1;
        let n = s.changes;
        s.seen.push_back((n, a, Instant::now()));
        if s.seen.len() > KEPT {
            s.seen.pop_front();
        }
        self.news.notify_all();
    }
}

pub(crate) struct Watch {
    sh: Arc<Shared>,
    link: Arc<Link>,
    /// Dropping it ends the thread.
    _stop: watch::Sender<()>,
}

/// The one stream of a phone, for as long as anybody holds it.
#[derive(Default)]
pub(crate) struct Slot(Mutex<Weak<Watch>>);

impl Slot {
    pub fn get(&self, link: &Arc<Link>) -> Result<Arc<Watch>> {
        // held while it opens, so that there is never a second one
        let mut slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(w) = slot.upgrade() {
            return Ok(w);
        }
        let w = Arc::new(Watch::open(link.clone())?);
        *slot = Arc::downgrade(&w);
        Ok(w)
    }

    pub fn counts(&self) -> Option<FrontCounts> {
        let w = self.0.lock().unwrap_or_else(|e| e.into_inner()).upgrade()?;
        Some(w.counts())
    }
}

async fn springboard(link: &Link) -> std::result::Result<u32, Fail> {
    let mut v = processes(link).await?.into_iter().filter(|p| p.name == SPRINGBOARD);
    v.next().map(|p| p.pid).ok_or_else(|| refused("This iPhone does not say which app is in front.").into())
}

impl Watch {
    fn open(link: Arc<Link>) -> Result<Watch> {
        let sh = Arc::new(Shared::default());
        let (stop, stopped) = watch::channel(());
        let (l, s) = (link.clone(), sh.clone());
        std::thread::Builder::new()
            .name("front-app".into())
            .spawn(move || runtime().block_on(quiet(follow(l, s, stopped))))
            .map_err(|_| error(proto::Code::Internal, "Could not start watching the iPhone's front app."))?;
        let w = Watch { sh, link, _stop: stop };
        let end = Instant::now() + OPENS;
        let mut g = w.sh.lock();
        while g.pid.is_none() && g.failed.is_none() && Instant::now() < end {
            g = w.sh.news.wait_timeout(g, Duration::from_millis(100)).unwrap_or_else(|e| e.into_inner()).0;
        }
        let (open, failed) = (g.pid.is_some(), g.failed.take());
        drop(g);
        match failed {
            Some(e) => Err(e),
            None if open => Ok(w),
            None => Err(timed_out().error()),
        }
    }
}

async fn follow(link: Arc<Link>, sh: Arc<Shared>, mut stop: watch::Receiver<()>) {
    let mut pause = Duration::from_millis(300);
    loop {
        let t = Instant::now();
        let r = tokio::select! {
            r = stream(&link, &sh) => r,
            _ = stop.changed() => return,
        };
        {
            let mut s = sh.lock();
            let was_open = s.pid.take().is_some();
            // whoever opened this is still waiting, and gets the reason
            if !was_open && s.changes == 0 {
                s.failed = r.err().map(Fail::error);
                sh.news.notify_all();
                return;
            }
        }
        sh.count(|c| c.breaks += 1);
        sh.put(FrontApp::Unknown);
        pause = if t.elapsed() > SILENT { Duration::from_millis(300) } else { (pause * 2).min(Duration::from_secs(30)) };
        tokio::select! {
            _ = tokio::time::sleep(pause) => {}
            _ = stop.changed() => return,
        }
    }
}

/// Until the stream breaks or SpringBoard starts again.
async fn stream(link: &Link, sh: &Shared) -> std::result::Result<(), Fail> {
    let pid = springboard(link).await?;
    let mut feed = Feed::open(link, Some(pid), false).await?;
    sh.lock().pid = Some(pid);
    // also wakes whoever waits for the opening
    sh.put(FrontApp::Unknown);
    loop {
        match tokio::time::timeout(SILENT, feed.next()).await {
            Ok(Some(b)) => match parse(&b) {
                Parsed::Log(r) if r.pid != pid => sh.count(|c| c.foreign += 1),
                Parsed::Log(r) => {
                    let a = line(&r.message);
                    sh.count(|c| {
                        c.lines += 1;
                        c.unreadable += u64::from(a == Some(FrontApp::Unknown));
                    });
                    if let Some(a) = a {
                        sh.told(r.at);
                        sh.put(a);
                    }
                    // after `put`: whoever sees that it was heard has to find its change as well
                    sh.lock().heard = Some(Instant::now());
                }
                Parsed::Bad => sh.count(|c| c.unreadable += 1),
                Parsed::Other => {}
            },
            Ok(None) => return Ok(()),
            Err(_) => {
                if springboard(link).await? != pid {
                    return Ok(());
                }
            }
        }
    }
}

impl Watch {
    pub fn counts(&self) -> FrontCounts {
        self.sh.lock().counts
    }
}

impl phone::Front for Watch {
    fn now(&self) -> FrontApp {
        self.sh.lock().seen.back().map(|s| s.1.clone()).unwrap_or_default()
    }

    fn sure(&self) -> FrontApp {
        let pid = self.sh.lock().pid;
        let alive = run(async { springboard(&self.link).await.map_err(Fail::error) });
        let s = self.sh.lock();
        // it may have changed meanwhile: then the newer state is as good
        if pid.is_none() || alive.ok() != pid || s.pid != pid {
            return FrontApp::Unknown;
        }
        s.seen.back().map(|s| s.1.clone()).unwrap_or_default()
    }

    fn heard(&self) -> Option<Instant> {
        self.sh.lock().heard
    }

    fn told(&self, mark: u64) -> Vec<(u64, Instant, FrontApp)> {
        self.sh.lock().seen.iter().filter(|x| x.0 > mark).map(|x| (x.0, x.2, x.1.clone())).collect()
    }

    fn mark(&self) -> u64 {
        self.sh.lock().changes
    }

    fn wait(&self, mark: u64, most: Duration, pass: &dyn Fn(&FrontApp) -> bool, cancelled: &dyn Fn() -> bool) -> Option<FrontApp> {
        let end = Instant::now() + most;
        let mut next = mark;
        let mut s = self.sh.lock();
        loop {
            let new: Vec<_> = s.seen.iter().filter(|x| x.0 > next).cloned().collect();
            drop(s);
            for (n, a, _) in new {
                next = n;
                if pass(&a) {
                    return Some(a);
                }
            }
            if Instant::now() >= end || cancelled() {
                return None;
            }
            s = self.sh.lock();
            if s.changes == next {
                let left = end.saturating_duration_since(Instant::now());
                s = self.sh.news.wait_timeout(s, left.min(Duration::from_millis(50))).unwrap_or_else(|e| e.into_inner()).0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fuzz::{bytes, Rng};

    #[test]
    fn lines() {
        let app = |s: &str| Some(FrontApp::App(s.into()));
        assert_eq!(line("Front display did change: <SBApplication: 0x302872df0; com.apple.mobilecal>"), app("com.apple.mobilecal"));
        assert_eq!(line("Front display did change: <SBApplication: 0x1; org.x-y.my_app; more: 1>"), app("org.x-y.my_app"));
        assert_eq!(line("Front display did change: (null)"), Some(FrontApp::Nobody));
        assert_eq!(line("Front display will change"), None);
        // it is about the front, and can't be read: that is no "nobody"
        for odd in ["", ": ", ": <private>", ": null", ": <SBApplication: 0x1>", ": <SBApplication: 0x1; >", ": <SBApplication: 0x1; Calendar>", ": <SBApplication: 0x1; com.apple", ": <Other: 0x1; com.apple.x>", ": <SBApplication: 0x1; com..x>"] {
            assert_eq!(line(&format!("Front display did change{odd}")), Some(FrontApp::Unknown), "{odd}");
        }
    }

    #[test]
    fn random_lines_name_no_app() {
        let mut r = Rng(12);
        let good = "Front display did change: <SBApplication: 0x302872df0; com.apple.mobilecal>";
        for i in 0..20_000 {
            let mut b = if i % 2 == 0 { good.as_bytes().to_vec() } else { bytes(&mut r, 90) };
            for _ in 0..3 {
                if !b.is_empty() {
                    let at = r.next() as usize % b.len();
                    b[at] = r.next() as u8;
                }
            }
            if let Some(FrontApp::App(id)) = line(&String::from_utf8_lossy(&b)) {
                assert!(is_bundle_id(&id));
            }
        }
        for i in 0..good.len() {
            assert!(!matches!(line(&good[..i]), Some(FrontApp::App(_) | FrontApp::Nobody)), "{i}");
        }
    }
}
