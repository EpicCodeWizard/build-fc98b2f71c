//! Which app is in front, as the phone's own log says it, and which apps run. Both are extras: Developer Mode off, another
//! iOS or no cable can take them away, and then everything goes by the picture and says what it can't prove.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use phone::{Front, FrontApp, Running};
use proto::Result;

use crate::lock;
use crate::unit::Unit;

/// A phone that doesn't offer it is asked again after this long.
const AGAIN: Duration = Duration::from_secs(600);
/// For the line about an app that was just opened. It comes when iOS's animation is over: 0.8 s in the one log that was
/// read, and a line on the one phone measured took about 2 s from the key. A guess, and time only ends the waiting.
const LINE: Duration = Duration::from_millis(5000);
/// How long the log is read when nobody has the phone any more. An agent can think for a few minutes between two calls.
pub(crate) const LINGER: Duration = Duration::from_secs(600);

#[derive(Default)]
struct Stream {
    open: Option<Arc<dyn Front>>,
    opening: bool,
    failed: Option<Instant>,
    began: Option<Instant>,
    /// Nobody has the phone any more, and until then the log is still read.
    until: Option<Instant>,
}

/// The phone's one stream of front apps, open while somebody controls the phone and for `LINGER` after that: whoever comes back then
/// needs no new one.
#[derive(Default)]
pub struct Keeper {
    stream: Mutex<Stream>,
    /// A line fitted an action of ours. Until then one that names another app says nothing about what an `open_app` led to.
    proven: AtomicBool,
    /// Openings in a row that the log said nothing about. A few, and nobody waits for it any more.
    silent: AtomicU32,
}

/// What the log says about an app that was opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    ThatApp,
    /// Its bundle ID.
    Another(String),
    /// It came, and by now another app is in front.
    Passed,
    Nothing,
}

/// What became of an app's process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fate {
    Gone,
    /// Gone, and there is a new one.
    Again,
    Still,
    Unknown,
}

impl Fate {
    pub fn of(old: &[u32], now: &Result<Running>) -> Fate {
        match now {
            Ok(Running::No) => Fate::Gone,
            // nothing is known about what ran before
            _ if old.is_empty() => Fate::Unknown,
            Ok(Running::Yes(v)) if v.iter().any(|p| old.contains(p)) => Fate::Still,
            Ok(Running::Yes(v)) if !v.is_empty() => Fate::Again,
            _ => Fate::Unknown,
        }
    }
}

impl Keeper {
    /// Opens the stream in the background. Nobody waits for it: a phone can take long to say that it has none.
    pub fn start(&self, me: Option<Arc<Unit>>) {
        let mut s = lock(&self.stream);
        let Some(me) = me.filter(|u| u.cfg.front_log || u.cfg.blocked.in_force()) else { return };
        if s.open.is_some() || s.opening || s.failed.is_some_and(|t| t.elapsed() < AGAIN) {
            return;
        }
        s.opening = true;
        drop(s);
        let u = me.clone();
        let spawned = std::thread::Builder::new().name("front".into()).spawn(move || {
            let r = pipe::guarded(|| u.usb()?.front()).and_then(|r| r.ok());
            let mut s = lock(&u.front.stream);
            // the phone was let go meanwhile
            let wanted = std::mem::take(&mut s.opening);
            s.failed = r.is_none().then(Instant::now);
            s.open = r.filter(|_| wanted);
            s.began = s.open.is_some().then(Instant::now);
        });
        if spawned.is_err() {
            lock(&me.front.stream).opening = false;
        }
    }

    /// Whether the log is being read, for what can't be done without it. One that wasn't there before is asked for again, as the
    /// cable may be in by now, and one that is just being opened is waited for.
    pub fn reads(&self, me: Option<Arc<Unit>>, cancelled: &dyn Fn() -> bool) -> bool {
        lock(&self.stream).failed = None;
        self.start(me);
        let end = Instant::now() + LINE;
        while lock(&self.stream).opening && Instant::now() < end && !cancelled() {
            std::thread::sleep(Duration::from_millis(20));
        }
        self.open().is_some()
    }

    pub fn stop(&self) {
        let old = {
            let mut s = lock(&self.stream);
            (s.opening, s.until, s.began) = (false, None, None);
            s.open.take()
        };
        self.proven.store(false, Relaxed);
        self.silent.store(0, Relaxed);
        // closing talks to the phone
        drop(old);
    }

    /// Nobody has the phone, or somebody has it again. Looked at all the time.
    pub fn held(&self, held: bool) {
        let over = {
            let mut s = lock(&self.stream);
            if held || s.open.is_none() && !s.opening {
                s.until = None;
                return;
            }
            *s.until.get_or_insert_with(|| Instant::now() + LINGER) <= Instant::now()
        };
        if over {
            self.stop();
        }
    }

    fn open(&self) -> Option<Arc<dyn Front>> {
        lock(&self.stream).open.clone()
    }

    /// Whether the log is being read at all.
    pub fn is_open(&self) -> bool {
        self.open().is_some()
    }

    pub fn now(&self) -> FrontApp {
        self.open().map_or(FrontApp::Unknown, |f| f.now())
    }

    /// Whether the log has said anything since then, whatever it was about. It lived until that line and nobody knows about later:
    /// for a change at `t` ask since `t` and the longest time that a line takes. It never waits.
    #[allow(dead_code, reason = "the proof of blocked apps asks for it")]
    pub fn heard_since(&self, t: Instant) -> bool {
        self.open().and_then(|f| f.heard()).is_some_and(|h| h > t)
    }

    /// `heard_since`, and if nothing came, the phone is asked whether SpringBoard still is the process that the stream is about:
    /// a quiet phone writes nothing for a while. That can take a while. It proves the connection and SpringBoard, but not that
    /// this one stream still delivers.
    #[allow(dead_code, reason = "the proof of blocked apps asks for it")]
    pub fn alive_since(&self, t: Instant) -> bool {
        self.heard_since(t) || self.open().is_some_and(|f| f.sure() != FrontApp::Unknown)
    }

    /// The bundle ID of the app in front, once the log has proven to be right. Something of iOS may still cover the app.
    pub fn known(&self) -> Option<String> {
        match self.now() {
            FrontApp::App(id) if self.proven.load(Relaxed) => Some(id),
            _ => None,
        }
    }

    /// Taken before the press that opens an app, with what was in front then.
    pub fn mark(&self) -> Mark {
        Mark(self.open().map(|f| {
            // the number first: a change in between then counts as one that came after
            let at = f.mark();
            Point { at, before: f.sure(), front: f }
        }))
    }

    /// Waits until the log names an app, any app, since then: after a tap that may have opened one.
    pub fn any_since(&self, m: &Mark, most: Duration, cancelled: &dyn Fn() -> bool) {
        if let Some(p) = &m.0 {
            p.front.wait(p.at, most, &|a| matches!(a, FrontApp::App(_)), cancelled);
        }
    }

    /// What came to the front since then.
    pub fn since(&self, m: &Mark, want: &str, cancelled: &dyn Fn() -> bool) -> Said {
        let Some(Point { at, before, front: f }) = &m.0 else { return Said::Nothing };
        let that = |a: &FrontApp| matches!(a, FrontApp::App(id) if id == want);
        let most = if self.silent.load(Relaxed) < 3 { LINE } else { Duration::ZERO };
        if f.wait(*at, most, &that, cancelled).is_some() {
            self.proven.store(true, Relaxed);
            self.silent.store(0, Relaxed);
            // it may be gone again
            return match f.now() {
                FrontApp::App(id) if id != want => Said::Passed,
                _ => Said::ThatApp,
            };
        }
        // it was in front by the log while the Home Screen showed: the line about that is late or lost, and an app that
        // stays in front is no news. Nothing is wrong with the log, and nothing is proven
        if that(before) {
            return Said::Nothing;
        }
        // only what is in front now: a late line can be about the app before
        match (f.now(), f.wait(*at, Duration::ZERO, &|_| true, cancelled)) {
            (FrontApp::App(id), Some(_)) if self.proven.load(Relaxed) => Said::Another(id),
            _ => {
                self.silent.fetch_add(1, Relaxed);
                Said::Nothing
            }
        }
    }
}

struct Point {
    at: u64,
    before: FrontApp,
    front: Arc<dyn Front>,
}

pub struct Mark(Option<Point>);

#[cfg(test)]
mod tests {
    use super::*;
    use proto::{Code, Error};

    #[test]
    fn a_process_is_gone_only_when_the_phone_says_so() {
        let yes = |v: &[u32]| Ok(Running::Yes(v.to_vec()));
        assert_eq!(Fate::of(&[5], &Ok(Running::No)), Fate::Gone);
        assert_eq!(Fate::of(&[], &Ok(Running::No)), Fate::Gone);
        assert_eq!(Fate::of(&[5, 6], &yes(&[6])), Fate::Still);
        assert_eq!(Fate::of(&[5], &yes(&[9])), Fate::Again);
        for r in [yes(&[]), Ok(Running::Unsure("a twin")), Err(Error::new(Code::DeviceError, "x"))] {
            assert_eq!(Fate::of(&[5], &r), Fate::Unknown);
        }
        // it ran, but not as what
        assert_eq!(Fate::of(&[], &yes(&[9])), Fate::Unknown);
    }

    /// A log that says what the test tells it to.
    struct Told(Mutex<Vec<FrontApp>>);

    impl Front for Told {
        fn now(&self) -> FrontApp {
            lock(&self.0).last().cloned().unwrap_or_default()
        }
        fn sure(&self) -> FrontApp {
            self.now()
        }
        fn mark(&self) -> u64 {
            lock(&self.0).len() as u64
        }
        fn wait(&self, mark: u64, _: Duration, pass: &dyn Fn(&FrontApp) -> bool, _: &dyn Fn() -> bool) -> Option<FrontApp> {
            lock(&self.0).iter().skip(mark as usize).find(|a| pass(a)).cloned()
        }
    }

    #[test]
    fn only_what_came_after_the_press_is_a_proof() {
        let app = |s: &str| FrontApp::App(s.into());
        let told = Arc::new(Told(Mutex::default()));
        let k = Keeper::default();
        assert_eq!(k.since(&k.mark(), "a.b", &|| false), Said::Nothing);
        lock(&k.stream).open = Some(told.clone());
        // what stands in front before the press, the lines after it, and what that says about a.b
        let says = |before: FrontApp, after: &[FrontApp]| {
            *lock(&told.0) = vec![before];
            let m = k.mark();
            lock(&told.0).extend(after.iter().cloned());
            k.since(&m, "a.b", &|| false)
        };
        // another app proves nothing until a line has fitted once
        assert_eq!(says(FrontApp::Nobody, &[app("c.d")]), Said::Nothing);
        assert_eq!(says(FrontApp::Nobody, &[app("a.b")]), Said::ThatApp);
        assert_eq!(k.silent.load(Relaxed), 0);
        assert_eq!(says(FrontApp::Nobody, &[app("c.d")]), Said::Another("c.d".into()));
        assert_eq!(says(FrontApp::Nobody, &[app("a.b"), app("c.d")]), Said::Passed);
        // in front already: no news, no proof, and nothing against the log, however often
        for _ in 0..5 {
            assert_eq!(says(app("a.b"), &[]), Said::Nothing);
        }
        assert_eq!(k.silent.load(Relaxed), 0);
        // a late line about the app before
        assert_eq!(says(app("c.d"), &[]), Said::Nothing);
        assert_eq!(says(app("e.f"), &[app("c.d"), FrontApp::Nobody]), Said::Nothing);
        assert_eq!(k.silent.load(Relaxed), 2);
    }
}
