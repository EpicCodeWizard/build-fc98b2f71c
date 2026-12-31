//! Whether the phone is on and unlocked. If it isn't, or nobody can tell, nothing goes to it and nothing of its screen goes
//! out. The phone's own notices stop at once, whichever way they go, as they don't say it. Its answer to a question comes
//! second: without one nothing counts as unlocked. The picture is only a sign that the display is on, never that it is off,
//! as an app can be black.
//!
//! Unlocked is not the same as past the lock screen: after Face ID it may still stand there, with the messages in full, until
//! the user swipes up. Not measured, so taken for true: after a stop the picture has to prove that something else shows.

use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use phone::{Device, Eyes, Frame, Notice, VideoState};
use proto::{Code, Error, Result};
use winbase::qpc::qpc;

use crate::lock;

/// How long an answer may take before that counts as none. A guess: it was not measured on a phone. With room for a slow PC,
/// as it costs time only where nobody answers: a phone that goes off is told by its notices and by the answer itself.
const ANSWER: Duration = Duration::from_millis(2000);
/// The same where a call begins. While capture switches on, the phone is off USB: 1.3 s both times it was seen. The rest is
/// room for its services to come back.
const AT_FIRST: Duration = Duration::from_secs(5);
/// Between two questions while the phone tells by itself, and while it doesn't.
const ROUND: Duration = Duration::from_millis(250);
const QUICK: Duration = Duration::from_millis(100);
/// Without notices an answer is good for this long.
const FRESH: Duration = Duration::from_millis(300);
/// After a stop the phone has to say `unlocked` for this long, so that the lock screen has gone from the picture. A guess.
const SURE: Duration = Duration::from_millis(300);
/// The news of an unlock can come after its last picture, and a still screen gives no other. So long after it a picture from before
/// counts, too, unless the display changed or the phone still said `locked` after that. A guess, longer than any animation.
const LATE: Duration = Duration::from_secs(1);
/// After the phone refused to tell by itself.
const AGAIN: Duration = Duration::from_secs(5);
/// Luma up to which a point counts as black. Video black is 16.
const DARK: u8 = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phone {
    /// On and unlocked.
    Open,
    /// Its display is off, or it is locked.
    Off,
    /// Nobody can tell. Treated like `Off`.
    Unknown,
}

pub fn refused(p: Phone) -> Error {
    let what = if p == Phone::Off { "The iPhone is locked or its display is off" } else { "It can't be told whether the iPhone is on and unlocked: its display went off or on, or it does not answer" };
    Error::new(Code::PhoneLocked, format!("{what}. Everything was let go, nothing more was sent, and nothing goes on by itself")).user("Unlock the iPhone, leave it on, and say when that is done")
}

/// Why it isn't known to be open, for the answer and for the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Why {
    /// The phone said that its lock or its display changed, and nothing has shown since that it is on.
    Changed,
    /// It says `unlocked`, and its picture is black.
    Dark,
    /// It says `unlocked`, and there is no picture yet that could show its lock screen.
    NoPicture,
    /// It says `unlocked`, and nothing proves that its lock screen has gone.
    LockScreen,
    NoAnswer,
    Locked,
}

struct State {
    phone: Phone,
    why: Option<Why>,
    /// Pictures from before this show nothing that may be given. None: it never stopped.
    since: Option<Instant>,
    /// When the question was asked that proved it last.
    proven: Option<(Instant, u64)>,
    /// The last notice. A picture from after it has to show that the display is on, or after `LATE` an older one.
    notice: Option<Instant>,
    /// The last notice of the display, and the last question it answered with `locked`: no picture from before counts, ever.
    display: Option<Instant>,
    said_locked: Option<Instant>,
    /// Since when it has said `unlocked` again.
    says_open: Option<Instant>,
    listening: bool,
    /// Since it has been telling by itself, a picture has shown that the display is on. From then on black is only an app.
    vouched: bool,
    /// It said once that it is locked, so it has a passcode, and `unlocked` means more than that it has none.
    locks: bool,
    /// What showed while it was open: the newest picture, and the last one after which it still said `unlocked`.
    newest: Option<Frame>,
    before: Option<Frame>,
    /// How often it stopped being open. What was going on then doesn't go on.
    left: u64,
    /// It gave no answer to the last question.
    mute: bool,
    /// Since when, and what it said last, for the log.
    silent: Option<Instant>,
    said: Option<Option<bool>>,
    asked: u64,
    answered: u64,
}

/// What happens when the phone stops being open, with the time up to which it was proven to be.
type Hook = Box<dyn Fn(u64) + Send + Sync>;
/// Whether this picture shows something other than the lock screen. The other one: what showed last before the stop. None: there
/// was no stop, the phone is only new to us.
type Past = Box<dyn Fn(&Frame, Option<Option<&Frame>>) -> bool + Send + Sync>;
/// The phone's services, if it can be asked now: not without trust, and over Wi-Fi only a phone that offers them there.
type Reach = Box<dyn Fn() -> Option<Arc<dyn Device>> + Send + Sync>;

pub struct Awake {
    eyes: Arc<dyn Eyes>,
    reach: OnceLock<Reach>,
    past: OnceLock<Past>,
    st: Mutex<State>,
    told: Condvar,
    runs: AtomicBool,
    /// Nobody asks any more. The two threads hold it in turn, so neither would ever be the last.
    over: AtomicBool,
    hook: OnceLock<Hook>,
    /// An agent that forgot to hand the phone back must not keep its screen lit for hours.
    forgotten: Duration,
    /// Which client uses the phone, and its last call.
    kept: Mutex<Option<(u64, Instant)>>,
}

fn lit(f: &Frame) -> bool {
    let (p, w, h) = f.thumb();
    p.iter().filter(|v| **v > DARK).count() * 1000 >= w * h
}

impl Awake {
    pub(crate) fn new(eyes: Arc<dyn Eyes>, forgotten: Duration) -> Arc<Awake> {
        let st = State { phone: Phone::Unknown, why: None, since: None, proven: None, notice: None, display: None, said_locked: None, says_open: None, listening: false, vouched: false, locks: false, newest: None, before: None, left: 0, mute: false, silent: None, said: None, asked: 0, answered: 0 };
        Arc::new(Awake { eyes, reach: OnceLock::new(), past: OnceLock::new(), forgotten, st: Mutex::new(st), told: Condvar::new(), runs: AtomicBool::new(false), over: AtomicBool::new(false), hook: OnceLock::new(), kept: Mutex::default() })
    }

    /// `hook` runs on whatever thread noticed it, so it must not wait for a call.
    pub(crate) fn wire(&self, hook: Hook, reach: Reach, past: Past) {
        let _ = (self.hook.set(hook), self.reach.set(reach), self.past.set(past));
    }

    fn device(&self) -> Option<Arc<dyn Device>> {
        self.reach.get().and_then(|r| r())
    }

    /// The state now. Asks the phone unless it tells by itself.
    pub fn now(self: &Arc<Self>) -> Phone {
        self.ask(false)
    }

    /// Asked right before anything goes to the phone.
    pub fn may_send(self: &Arc<Self>) -> Result<()> {
        match self.ask(false) {
            Phone::Open => Ok(()),
            p => Err(refused(p)),
        }
    }

    /// Asked right before anything of this picture goes out.
    pub fn may_show(self: &Arc<Self>, f: &Frame) -> Result<()> {
        self.may_send()?;
        let s = lock(&self.st);
        // the first picture after unlocking can still be the lock screen
        if s.phone == Phone::Open && s.since.is_none_or(|t| f.at() >= t) { Ok(()) } else { Err(refused(if s.phone == Phone::Open { Phone::Unknown } else { s.phone })) }
    }

    /// The state, asked anew, and the QPC time up to which the phone was proven open. 0: never.
    pub fn proven_on(self: &Arc<Self>) -> (Phone, u64) {
        let p = self.ask(true);
        (p, lock(&self.st).proven.map_or(0, |p| p.1))
    }

    /// How long it has given no answer.
    fn silent_for(&self) -> Duration {
        lock(&self.st).silent.map_or(Duration::ZERO, |t| t.elapsed())
    }

    /// It is unlocked, but its lock screen may still stand there.
    pub fn lock_screen_stands(&self) -> bool {
        self.why() == Some(Why::LockScreen)
    }

    fn why(&self) -> Option<Why> {
        let s = lock(&self.st);
        s.why.filter(|_| s.phone != Phone::Open)
    }

    /// It doesn't say whether it is locked: another reason than a display that went off.
    pub fn is_mute(&self) -> bool {
        lock(&self.st).mute
    }

    /// Grows each time the phone stops being open.
    pub fn left(&self) -> u64 {
        lock(&self.st).left
    }

    fn ask(self: &Arc<Self>, anew: bool) -> Phone {
        self.start();
        let mut s = lock(&self.st);
        if !anew && s.phone == Phone::Open && (s.listening || s.proven.is_some_and(|p| p.0.elapsed() < FRESH)) {
            return s.phone;
        }
        s.asked += 1;
        let (mine, end) = (s.asked, Instant::now() + ANSWER);
        self.told.notify_all();
        while s.answered < mine {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                (s.mute, s.why) = (true, Some(Why::NoAnswer));
                // also when whoever asks the phone never comes back: `until_open` counts from here, and would wait for ever
                s.silent.get_or_insert(end - ANSWER);
                tracing::info!("lock state: no answer after {} ms", ANSWER.as_millis());
                self.leave(s, Phone::Unknown);
                return Phone::Unknown;
            }
            s = self.told.wait_timeout(s, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        s.phone
    }

    /// Runs the hook only for a phone that was open, and never with the lock held.
    fn leave(&self, mut s: std::sync::MutexGuard<'_, State>, to: Phone) {
        let was = std::mem::replace(&mut s.phone, to);
        // that one can be of the lock screen already
        s.newest = None;
        let until = s.proven.map_or(0, |p| p.1);
        if was != Phone::Open {
            return;
        }
        s.left += 1;
        drop(s);
        if let Some(h) = self.hook.get() {
            h(until);
        }
    }

    fn heard(&self, n: Notice) {
        let mut s = lock(&self.st);
        // a question is due in any case
        s.asked += 1;
        s.vouched = false;
        self.told.notify_all();
        if n == Notice::Listening {
            s.listening = true;
        } else {
            let now = Some(Instant::now());
            (s.notice, s.says_open, s.why) = (now, None, Some(Why::Changed));
            if n == Notice::Display {
                s.display = now;
            }
            tracing::info!("lock state: the phone said that its {} changed", if n == Notice::Lock { "lock" } else { "display" });
            self.leave(s, Phone::Unknown);
        }
    }

    /// One question, and what follows from it.
    fn look(&self) {
        let (mine, at, ticks) = (lock(&self.st).asked, Instant::now(), qpc());
        let (says, error) = match self.device().map(|d| d.locked()) {
            Some(Ok(v)) => (v, None),
            // a service that failed says so, which is less than the phone's own word
            Some(Err(e)) if e.code == Code::PhoneLocked => (Some(true), None),
            Some(Err(e)) => (None, Some(e.code)),
            None => (None, None),
        };
        let video = self.eyes.state();
        let f = if video == VideoState::Live { self.eyes.latest() } else { None };
        let dark = matches!(video, VideoState::Black | VideoState::NoSignal);
        let shown = f.as_ref().filter(|f| lit(f)).map(|f| f.at());
        let (closed, never, before) = {
            let s = lock(&self.st);
            (s.phone != Phone::Open, s.left == 0 && s.notice.is_none(), s.before.clone())
        };
        // reading takes a while, so only when it decides something, and without the lock
        let past = !closed || says != Some(false) || shown.is_some() && f.as_ref().is_some_and(|f| self.past.get().is_none_or(|p| p(f, (!never).then_some(before.as_ref()))));
        let mut s = lock(&self.st);
        if s.notice.is_some_and(|n| n >= at) {
            // it changed while it was asked
            s.asked += 1;
            return;
        }
        if s.said != Some(says) {
            let what = match (says, &error) {
                (Some(true), _) => "locked".to_owned(),
                (Some(false), _) => "unlocked".to_owned(),
                (None, Some(e)) => format!("error {e:?}"),
                (None, None) => "nothing: it can't be reached".to_owned(),
            };
            tracing::info!("lock state: asked, answered {what} after {} ms", at.elapsed().as_millis());
            s.said = Some(says);
        }
        s.mute = says.is_none();
        if s.mute && s.silent.get_or_insert(at).elapsed() < ANSWER {
            // an error, or a phone that is off USB for a moment, is no answer. Whoever waits goes on waiting, and it is asked again
            drop(s);
            std::thread::sleep(QUICK);
            return;
        }
        s.answered = s.answered.max(mine);
        if says.is_some() {
            s.silent = None;
        }
        if says == Some(true) {
            (s.locks, s.said_locked) = (true, Some(at));
        }
        let shut = s.display.max(s.said_locked);
        let counts = |t: Instant, n: Instant| t > n || at.saturating_duration_since(n) >= LATE && shut.is_none_or(|x| t > x);
        let why = match says {
            Some(true) => Some(Why::Locked),
            None => Some(Why::NoAnswer),
            _ if s.notice.is_some_and(|n| shown.is_none_or(|t| !counts(t, n))) => Some(Why::Changed),
            _ if s.notice.is_none() && dark && !s.locks && !s.vouched => Some(Why::Dark),
            // a black screen on a phone that is new to us is an app that hides, as was found out above
            _ if !past && !(never && dark) => Some(if shown.is_some() { Why::LockScreen } else { Why::NoPicture }),
            _ => None,
        };
        let to = match why {
            None => Phone::Open,
            Some(Why::Locked) => Phone::Off,
            _ => Phone::Unknown,
        };
        if s.why != why {
            tracing::info!("lock state: {to:?}{}", why.map(|w| format!(", because {w:?}")).unwrap_or_default());
            s.why = why;
        }
        if to == Phone::Open && s.phone == Phone::Open && s.notice.is_none() {
            // it was open when this question was asked, so what showed before that was no lock screen
            let (old, f) = (s.newest.take(), f.clone().filter(|_| shown.is_some()));
            if let Some(n) = [f.as_ref(), old.as_ref()].into_iter().flatten().find(|n| n.at() < at) {
                s.before = Some(n.clone());
            }
            s.newest = f;
        }
        s.vouched |= to == Phone::Open && s.listening && shown.is_some();
        if to != Phone::Open {
            if to == Phone::Off {
                s.says_open = None;
                // that it was unlocked has to show
                s.notice.get_or_insert(at);
            }
            self.leave(s, to);
        } else if s.notice.is_none() {
            (s.phone, s.proven) = (to, Some((at, ticks)));
        } else {
            let first = *s.says_open.get_or_insert(at);
            if at.duration_since(first) >= SURE {
                // a picture from before that has stood still since is the one of now
                s.since = Some(shown.map_or(first, |t| t.min(first)));
                (s.phone, s.proven, s.notice, s.says_open) = (to, Some((at, ticks)), None, None);
            }
        }
        self.told.notify_all();
    }

    fn in_use(&self) -> bool {
        self.eyes.state() != VideoState::Stopped || self.keeps()
    }

    fn start(self: &Arc<Self>) {
        if self.runs.swap(true, SeqCst) {
            return;
        }
        let me = Arc::downgrade(self);
        let asks = std::thread::Builder::new().name("awake".into()).spawn(move || asker(me));
        let me = Arc::downgrade(self);
        let hears = std::thread::Builder::new().name("notices".into()).spawn(move || listener(me));
        if asks.is_err() || hears.is_err() {
            tracing::error!("the phone's lock state can't be watched");
        }
    }

    /// Its phone's unit is gone: both threads end, and let go of the phone and its pictures.
    pub(crate) fn end(&self) {
        self.over.store(true, SeqCst);
        // whoever is about to wait has looked at `over` before
        drop(lock(&self.st));
        self.told.notify_all();
    }

    // keeping it awake

    /// A call of this client. From its first action on the phone is kept on.
    pub(crate) fn used_by(&self, client: u64, acts: bool) {
        let mut k = lock(&self.kept);
        if acts || k.is_some_and(|k| k.0 == client) {
            *k = Some((client, Instant::now()));
        }
    }

    /// iOS locks by its own setting from now on.
    pub(crate) fn hand_back(&self, client: u64) {
        lock(&self.kept).take_if(|k| k.0 == client);
    }

    /// Whoever had it: the user takes the phone themselves.
    pub(crate) fn hand_back_all(&self) {
        *lock(&self.kept) = None;
    }

    pub(crate) fn keeps(&self) -> bool {
        lock(&self.kept).is_some_and(|k| k.1.elapsed() < self.forgotten)
    }
}

fn asker(me: Weak<Awake>) {
    loop {
        let Some(a) = me.upgrade().filter(|a| !a.over.load(SeqCst)) else { return };
        let used = a.in_use();
        {
            let s = lock(&a.st);
            if s.answered >= s.asked && !a.over.load(SeqCst) {
                let wait = if !used { Duration::from_secs(1) } else if s.listening { ROUND } else { QUICK };
                let _ = a.told.wait_timeout(s, wait);
            }
        }
        let wanted = {
            let s = lock(&a.st);
            s.answered < s.asked
        };
        if (wanted || used) && pipe::guarded(|| a.look()).is_none() {
            std::thread::sleep(QUICK);
        }
    }
}

fn listener(me: Weak<Awake>) {
    loop {
        let Some(a) = me.upgrade().filter(|a| !a.over.load(SeqCst)) else { return };
        if let Some(d) = a.device().filter(|_| a.in_use()) {
            let stop = || a.over.load(SeqCst) || !a.in_use();
            let r = pipe::guarded(|| d.lock_notices(&mut |n| a.heard(n), &stop));
            {
                let mut s = lock(&a.st);
                (s.listening, s.vouched) = (false, false);
            }
            if !matches!(r, Some(Ok(()))) {
                std::thread::sleep(AGAIN);
            }
        }
        drop(a);
        std::thread::sleep(QUICK);
    }
}

impl Awake {
    /// Without asking the phone. While nobody has asked it yet: no.
    pub fn is_off(&self) -> bool {
        let s = lock(&self.st);
        s.phone != Phone::Open && s.answered + s.left > 0
    }

    /// The screen that a call ended with. The thread that asks can miss it when the pictures are behind, and a lock right after
    /// the call would be compared with something older, such as an app that was still opening. The same condition as there: it
    /// showed before a question that was answered with `unlocked`, and nothing has been heard since.
    pub(crate) fn showed(&self, f: &Frame) {
        let mut s = lock(&self.st);
        if s.phone == Phone::Open && s.notice.is_none() && s.proven.is_some_and(|p| f.at() < p.0) && s.since.is_none_or(|t| f.at() >= t) && s.before.as_ref().is_none_or(|b| b.at() < f.at()) && lit(f) {
            s.before = Some(f.clone());
        }
    }

    /// Whether a picture of that moment shows nothing of a lock screen, as far as is known now.
    pub fn was_open(&self, at: Instant) -> bool {
        let s = lock(&self.st);
        s.phone == Phone::Open && s.since.is_none_or(|t| at >= t)
    }
}

impl Awake {
    /// The phone itself says that it is unlocked, and at most a picture is missing that could show its lock screen: enough to
    /// start the pictures, and not to show one.
    pub(crate) fn may_start(self: &Arc<Self>) -> Phone {
        match self.now() {
            Phone::Unknown if self.why() == Some(Why::NoPicture) => Phone::Open,
            p => p,
        }
    }
}

impl crate::unit::Unit {
    /// Before anything goes to the phone or of its screen to the agent.
    pub fn is_open(&self) -> Result<()> {
        match self.awake.may_send() {
            // a call that begins with this finds capture off, or only starting
            Err(_) if self.awake.why() == Some(Why::NoPicture) => self.until_open(&|| false),
            r => r.map_err(|e| self.why_shut(e)),
        }
    }

    /// The same, asked of the phone itself: the last word before an answer leaves.
    pub fn is_open_now(&self) -> Result<()> {
        match self.awake.proven_on().0 {
            Phone::Open => Ok(()),
            p => Err(self.why_shut(refused(p))),
        }
    }

    pub(crate) fn why_shut(&self, e: Error) -> Error {
        if self.awake.is_mute() {
            self.no_word()
        } else if self.awake.lock_screen_stands() {
            Error::new(Code::PhoneLocked, "The iPhone is unlocked, but it can't be told whether its lock screen has gone, which shows private messages. Nothing was sent, and nothing of the screen is given").user("Swipe up on the iPhone, and open the Home Screen or the app that was open before")
        } else {
            let so = "so nothing more was sent and nothing of its screen is given";
            match self.awake.why() {
                Some(Why::Changed) => Error::new(Code::PhoneLocked, format!("The iPhone's display went off or on, or it was locked, and nothing shows since then that it is on and unlocked, {so}, and nothing goes on by itself")).user("Unlock the iPhone, leave it on, and say when that is done"),
                Some(Why::Dark) => Error::new(Code::PhoneLocked, format!("The iPhone's picture is black: its display is off, or an app hides its screen. Which one can't be told, {so}")).user("Turn the iPhone's display on, unlock it, and open the Home Screen"),
                Some(Why::NoPicture) => Error::new(Code::LockUnknown, format!("There is no picture of the iPhone yet, and it can't be told whether its lock screen shows, {so}: try again")),
                _ => e,
            }
        }
    }

    /// Whether this picture is proven to show something else than the lock screen. Its big clock is on it in every language
    /// with these digits, but the reader can miss it, so that alone is enough only for a phone that nobody saw locked.
    pub(crate) fn past_the_lock_screen(&self, f: &Frame, before: Option<Option<&Frame>>) -> bool {
        let Ok(lines) = self.read(f) else { return false };
        let height = f.planes().height;
        if vision::big_clock(&lines, height) || vision::is_lock_screen(&lines, height) {
            return false;
        }
        let Some(before) = before else { return true };
        before.is_some_and(|b| crate::exec::share(b, f) < 0.3)
            // the log's front app is no proof: the lock screen may lie over it
            || self.home_shows(f).is_ok_and(|h| h == Some(true))
    }

    /// The phone went off: what is kept may be of its lock screen.
    pub fn forget_what_was_seen(&self) {
        self.shots.forget();
        crate::lock(&self.coming).take();
        // a yes for a task ends with it
        self.locks.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    /// Before a batch looks at anything. The sign that the display is on again can only come from a running capture, and that
    /// takes a while to start.
    pub fn until_open(&self, cancelled: &dyn Fn() -> bool) -> Result<()> {
        self.wake()?;
        let start = Instant::now();
        loop {
            // the phone itself: with its notices alone it takes a while until its silence shows, and the user may have
            // unlocked it a moment ago
            let p = self.awake.proven_on().0;
            let wait = if self.eyes.state() == VideoState::Starting { self.cfg.first_picture } else if self.awake.is_mute() { start.elapsed() + AT_FIRST.saturating_sub(self.awake.silent_for()) } else { SURE * 8 };
            match p {
                Phone::Open => return Ok(()),
                // a phone on Wi-Fi alone doesn't come round
                Phone::Unknown if start.elapsed() < wait && !(self.awake.is_mute() && !self.no_word().retryable) => {}
                p => return Err(self.why_shut(refused(p))),
            }
            if cancelled() {
                return Err(Error::new(Code::Cancelled, "Cancelled"));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// `f`, or the first picture since the phone was unlocked. Moves nothing on the phone: a screen that has stood still
    /// since before the phone said so is the one of now, and counts.
    pub fn since_open(&self, mut f: Frame, cancelled: &dyn Fn() -> bool) -> Result<Frame> {
        let end = Instant::now() + Duration::from_millis(1500);
        if self.is_open().is_err() {
            self.until_open(cancelled)?;
        }
        while !self.awake.was_open(f.at()) {
            if cancelled() {
                return Err(Error::new(Code::Cancelled, "Cancelled"));
            }
            if self.awake.is_off() {
                return Err(refused(self.awake.now()));
            }
            if Instant::now() > end {
                return Err(Error { retryable: true, ..Error::new(Code::PhoneLocked, "The phone was unlocked just now, and there is no picture since then: look again") });
            }
            f = self.eyes.newer(f.id(), Duration::from_millis(50)).unwrap_or(f);
        }
        Ok(f)
    }
}
