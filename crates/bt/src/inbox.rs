//! The phone's notifications over ANCS and its player over AMS: the last few hundred notifications, in memory only and
//! never logged. One thread connects, subscribes and reconnects for as long as the [`AncsInbox`] lives.
//!
//! **What reaches this PC.** iOS shares the notifications of every app or of none. The phone is asked for a notification's
//! app, and for its title and text only if somebody named that app: by [`Messages::read`], `next`, `code` or `allow`.
//! Ten minutes after the last of these the app's texts are dropped here and no longer asked for.
//!
//! **While Share System Notifications is off** the pairing, keyboard, mice, picture and everything over USB work as
//! always. iOS refuses the subscription, and no notification or app name reaches this PC. So `read`, `next`, `arrives`,
//! `code`, `press` and `clear` end at once with `notifications_off` and what the user can do about it; [`Messages::state`]
//! is `Off`; and [`Messages::calling`] is None: nobody tells us about a call, so nothing can stop for one. The driver
//! asks again by itself, every 2 s for a minute and then every 15 s, without a question on the phone, and goes on as soon
//! as the user turned the switch on. Whether iOS then offers its player is unknown; the driver looks for it either way.

mod driver;
mod kept;
mod radio;
#[cfg(test)]
mod sim;

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use phone::{AppCount, Arrived, Cleared, Clearing, Messages, NotificationOverview, OneTimeCode, Play, PlayOutcome, Playing, Pressed, ReadOut, Stopped};
use proto::{Code, Error, Notification, Result, Tri};
use tokio::sync::mpsc;
use windows::core::HSTRING;

use crate::ams::player::Wish;
use crate::ancs::error::AppError;
use crate::ancs::wire::Depth;
use driver::{Cmd, Driver};
pub use kept::INCOMING_CALL;
use kept::{Entry, Kept};
use radio::{Bluetooth, Radio};

/// Cleared in one go at most.
const CLEAR_MOST: usize = 50;
/// How often a wait looks whether it was cancelled.
const CANCEL_LOOK: Duration = Duration::from_millis(50);

#[derive(Clone, Copy, Debug)]
struct Times {
    /// A fetch without an answer is given up after this long.
    answer: Duration,
    /// How long the phone may take to read out what is there.
    read: Duration,
    /// How long it may take to accept an action.
    act: Duration,
    /// How long it may take to say that a notification is gone.
    gone: Duration,
    /// How long an app may be read after it was named.
    grant: Duration,
    /// Older codes are no longer good, or for something else.
    code: Duration,
    /// Without a word for this long after the subscription, the phone told all it shows. A guess.
    quiet: Duration,
    /// How long a call may ring before it counts as over, though iOS didn't say so.
    rings: Duration,
    /// Between looks for grants that are over.
    sweep: Duration,
}

impl Default for Times {
    fn default() -> Times {
        let s = Duration::from_secs;
        Times { answer: s(5), read: s(8), act: s(10), gone: s(5), grant: s(600), code: s(300), rings: s(60), quiet: Duration::from_millis(500), sweep: s(15) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InboxEvent {
    Subscribed,
    /// Share System Notifications is off on the phone. The bond is fine.
    SharingOff,
    /// The phone says it has no bond with this PC. Every further try would show a pairing prompt
    /// on it, so none is made until [`Messages::retry`].
    NoBond,
    /// An attempt reached the phone and failed for another reason (`stale::Event::AncsFailed`).
    Failed,
    Lost,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    /// Look for the phone's player too. Off: it has never run against a phone.
    pub media: bool,
}

struct Shared {
    kept: Mutex<Kept>,
    news: Condvar,
}

impl Shared {
    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Forgets the apps whose time is over, and names them.
    fn sweep(&self) -> Vec<String> {
        let mut k = self.kept();
        let over = k.expired(Instant::now());
        over.iter().for_each(|w| k.revoke(w));
        over
    }

    /// Until `f` has something, the time is over or it is cancelled.
    fn until<T>(&self, end: Instant, cancelled: &dyn Fn() -> bool, mut f: impl FnMut(&mut Kept) -> Option<T>) -> Option<T> {
        let mut k = self.kept();
        loop {
            if let Some(t) = f(&mut k) {
                return Some(t);
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() || cancelled() {
                return None;
            }
            k = self.news.wait_timeout(k, left.min(CANCEL_LOOK)).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
}

enum Act {
    /// The phone said no: it was not done.
    Refused(String),
    /// It may have been done.
    Unknown,
}

pub struct AncsInbox {
    shared: Arc<Shared>,
    tx: mpsc::UnboundedSender<Cmd>,
    thread: Option<JoinHandle<()>>,
    options: Options,
    times: Times,
}

impl AncsInbox {
    /// Subscribes over the bonded LE link (`device_id`) and keeps reconnecting until dropped. iOS
    /// may ask the user to allow it. `events` is called on the inbox's thread: don't block in it.
    pub fn start(device_id: &str, events: impl Fn(InboxEvent) + Send + Sync + 'static) -> AncsInbox {
        AncsInbox::start_with(device_id, Options::default(), events)
    }

    pub fn start_with(device_id: &str, options: Options, events: impl Fn(InboxEvent) + Send + Sync + 'static) -> AncsInbox {
        let id = device_id.to_string();
        let radio = move || {
            crate::com::ensure_mta();
            Bluetooth(HSTRING::from(id))
        };
        AncsInbox::over(radio, options, Times::default(), events)
    }

    fn over<R: Radio>(radio: impl FnOnce() -> R + Send + 'static, options: Options, times: Times, events: impl Fn(InboxEvent) + Send + Sync + 'static) -> AncsInbox {
        let shared = Arc::new(Shared { kept: Mutex::default(), news: Condvar::new() });
        let (tx, cmds) = mpsc::unbounded_channel();
        let sh = shared.clone();
        let thread = std::thread::Builder::new()
            .name("bt-ancs".into())
            .spawn(move || {
                let radio = radio();
                if let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() {
                    rt.block_on(Driver { radio, shared: sh, cmds, events: Box::new(events), media: options.media, times, told: None }.run());
                }
            })
            .ok();
        AncsInbox { shared, tx, thread, options, times }
    }

    fn media(&self) -> Result<()> {
        if self.options.media {
            return Ok(());
        }
        Err(Error::new(Code::NotPermitted, "The phone's player can't be used yet: this part has not been tested with an iPhone. Use the screen instead"))
    }

    /// Notifications reach this PC.
    fn open(&self) -> Result<()> {
        let k = self.shared.kept();
        match (k.sharing, k.connected) {
            (Tri::Off, _) => Err(sharing_off_error()),
            (_, true) => Ok(()),
            _ => Err(Error::new(Code::DeviceError, "The phone's notifications are not connected now")),
        }
    }

    fn want(&self, who: &str, depth: Depth, most: Option<Duration>) -> std_mpsc::Receiver<bool> {
        let (done, rx) = std_mpsc::channel();
        let depth = self.shared.kept().grant(who, depth, most, Instant::now());
        let _ = self.tx.send(Cmd::Want { who: who.into(), depth, done });
        rx
    }

    /// Has the phone read out this much of what is there of the app, and gives the app as [`Entry::of`] takes it.
    fn fetch(&self, app: &str, depth: Depth, cancelled: &dyn Fn() -> bool) -> Result<String> {
        self.open()?;
        let who = self.shared.kept().resolve(app)?;
        if answer(&self.want(&who, depth, Some(self.times.grant)), cancelled) != Some(true) {
            self.open()?;
            return Err(late(cancelled, "The phone's notifications are not connected now"));
        }
        // while it settles, some of the app may not have come yet
        let end = Instant::now() + self.times.read;
        self.shared.until(end, cancelled, |k| (!k.connected || !k.settling && !k.live().any(|e| e.of(&who) && (e.depth < depth || e.changing) && !e.unread)).then_some(()));
        self.open()?;
        // a name can turn out to be that of two apps
        self.shared.kept().resolve(app)
    }

    fn act(&self, session: u64, id: u32, uid: u32, positive: bool) -> std::result::Result<(), Act> {
        let (done, rx) = std_mpsc::channel();
        let _ = self.tx.send(Cmd::Act { session, id, uid, positive, done });
        match rx.recv_timeout(self.times.act) {
            Ok(Ok(())) => Ok(()),
            // no answer to a write is no refusal
            Ok(Err(why)) if driver::classify(&AppError::Other(why.clone())) == driver::End::NoAnswer => Err(Act::Unknown),
            Ok(Err(why)) => Err(Act::Refused(why)),
            Err(_) => Err(Act::Unknown),
        }
    }

    /// The phone says within some seconds that this one is gone.
    fn gone(&self, session: u64, uid: u32) -> bool {
        let end = Instant::now() + self.times.gone;
        let r = self.shared.until(end, &|| false, |k| {
            if k.session != session || !k.connected {
                return Some(false);
            }
            (!k.live().any(|e| e.uid == uid)).then_some(true)
        });
        r == Some(true)
    }
}

/// The label that takes this one away, if it can be told from the other button.
fn clears(e: &Entry) -> Option<&str> {
    e.n.negative.as_deref().filter(|l| e.n.positive.as_deref() != Some(l))
}

fn rings(k: &Kept, most: Duration) -> bool {
    k.live().any(|e| e.call() && e.at.is_some_and(|t| t.elapsed() < most))
}

/// None: cancelled, or nobody will answer any more.
fn answer<T>(rx: &std_mpsc::Receiver<T>, cancelled: &dyn Fn() -> bool) -> Option<T> {
    loop {
        match rx.recv_timeout(CANCEL_LOOK) {
            Ok(t) => return Some(t),
            Err(std_mpsc::RecvTimeoutError::Timeout) if !cancelled() => {}
            Err(_) => return None,
        }
    }
}

fn late(cancelled: &dyn Fn() -> bool, what: &str) -> Error {
    if cancelled() { Error::new(Code::Cancelled, "Cancelled") } else { Error::new(Code::WaitTimeout, what) }
}

fn not_confirmed() -> Error {
    Error::new(Code::NotConfirmed, "It was sent, but the phone didn't show that it was done. Look before you send it again")
}

impl Drop for AncsInbox {
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Messages for AncsInbox {
    fn state(&self) -> Tri {
        self.shared.kept().sharing
    }

    fn retry(&self) {
        let _ = self.tx.send(Cmd::Retry);
    }

    fn know_apps(&self, names: Vec<(String, String)>) {
        let _ = self.tx.send(Cmd::Know(names));
    }

    fn overview(&self) -> Result<NotificationOverview> {
        self.open()?;
        // right after connecting the phone tells one after the other
        let end = Instant::now() + self.times.read;
        self.shared.until(end, &|| false, |k| (!k.settling).then_some(()));
        let k = self.shared.kept();
        let mut apps: Vec<AppCount> = Vec::new();
        for e in k.live() {
            match apps.iter_mut().find(|a| a.app_id == e.n.app_id) {
                Some(a) => a.count += 1,
                None => apps.push(AppCount { app_id: e.n.app_id.clone(), app: e.n.app.clone(), count: 1 }),
            }
        }
        Ok(NotificationOverview { apps, complete: !k.settling })
    }

    fn read(&self, app: &str, cancelled: &dyn Fn() -> bool) -> Result<ReadOut> {
        let who = self.fetch(app, Depth::Text, cancelled)?;
        let k = self.shared.kept();
        let (mut v, less): (Vec<&Entry>, Vec<&Entry>) = k.live().filter(|e| e.of(&who)).partition(|e| e.depth == Depth::Text && !e.changing);
        // of the old ones the dates are known only now
        v.sort_by_key(|e| (std::cmp::Reverse(e.seq), std::cmp::Reverse(e.n.date.clone())));
        Ok(ReadOut { unread: less.len(), notifications: v.into_iter().map(|e| e.n.clone()).collect() })
    }

    fn next(&self, app: &str, pass: &dyn Fn(&Notification) -> bool, most: Duration, cancelled: &dyn Fn() -> bool) -> Result<Notification> {
        self.open()?;
        let end = Instant::now() + most;
        let mut seen = self.shared.kept().last_seq;
        let who = self.fetch(app, Depth::Text, cancelled)?;
        let n = self.shared.until(end, cancelled, |k| {
            // a long wait keeps its app open
            k.grant(&who, Depth::Text, Some(self.times.grant), Instant::now());
            let new = k.all.iter().rev().filter(|e| e.seq > seen && e.of(&who)).find(|e| e.depth == Depth::Text && pass(&e.n)).map(|e| e.n.clone());
            seen = k.last_seq;
            new
        });
        n.ok_or_else(|| late(cancelled, "No matching notification arrived in time"))
    }

    fn arrived(&self) -> Option<Arrived> {
        let k = self.shared.kept();
        (k.connected && k.sharing == Tri::On && !k.telling).then(|| Arrived { number: k.number, ago: k.number_at.map(|t| t.elapsed()) })
    }

    fn arrives(&self, app: &str, since: Option<u64>, most: Duration, cancelled: &dyn Fn() -> bool) -> Result<()> {
        self.open()?;
        let (who, since) = {
            let k = self.shared.kept();
            (k.resolve(app)?, since.unwrap_or(k.number))
        };
        let came = self.shared.until(Instant::now() + most, cancelled, |k| k.came(&who, since).then_some(()));
        came.ok_or_else(|| late(cancelled, "No notification of that app arrived in time"))
    }

    fn code(&self, app: &str, most: Duration, cancelled: &dyn Fn() -> bool) -> Result<OneTimeCode> {
        self.open()?;
        let end = Instant::now() + most;
        let who = self.fetch(app, Depth::Text, cancelled)?;
        let found = self.shared.until(end, cancelled, |k| {
            k.grant(&who, Depth::Text, Some(self.times.grant), Instant::now());
            // one that is gone from the phone counts: iOS takes it away once the user saw it
            let of = |e: &Entry| {
                let age = e.at?.elapsed();
                let code = crate::code::find(&e.n.title, &format!("{} {}", e.n.subtitle, e.n.message))?;
                (age <= self.times.code).then(|| (e.n.title.clone(), OneTimeCode { code, app: e.n.app.clone(), app_id: e.n.app_id.clone(), age }))
            };
            let mut all: Vec<_> = k.all.iter().filter(|e| e.of(&who) && e.depth == Depth::Text).filter_map(of).collect();
            all.sort_by_key(|c| c.1.age);
            // the same sender again is a new code for the old one
            let mut senders: Vec<&String> = all.iter().map(|c| &c.0).collect();
            senders.sort();
            senders.dedup();
            let several = senders.len() > 1 && all.iter().any(|c| c.1.code != all[0].1.code);
            let n = senders.len();
            all.into_iter().next().map(|c| if several { Err(n) } else { Ok(c.1) })
        });
        match found {
            Some(Ok(c)) => Ok(c),
            Some(Err(n)) => Err(Error::new(Code::AmbiguousTarget, format!("There are codes from {n} different senders in that app. Ask the user which one is meant"))),
            None => Err(late(cancelled, "No one-time code of that app arrived in time")),
        }
    }

    fn allow(&self, app: &str) -> Result<()> {
        let who = self.shared.kept().resolve(app)?;
        self.want(&who, Depth::Text, None);
        Ok(())
    }

    fn forget(&self, app: &str) -> Result<()> {
        let all = {
            let mut k = self.shared.kept();
            let who = k.resolve(app)?;
            let all = k.aliases(&who);
            all.iter().for_each(|w| k.revoke(w));
            all
        };
        let (done, rx) = std_mpsc::channel();
        let _ = self.tx.send(Cmd::Revoke(all, done));
        // a busy driver learns it later. What still comes until then is dropped
        let _ = rx.recv_timeout(Duration::from_secs(1));
        Ok(())
    }

    fn calling(&self) -> Option<bool> {
        let k = self.shared.kept();
        (k.connected && k.sharing == Tri::On).then(|| rings(&k, self.times.rings))
    }

    fn known(&self, id: u32) -> Option<Notification> {
        self.shared.kept().all.iter().find(|e| e.n.id == id).map(|e| e.n.clone())
    }

    fn press(&self, id: u32, label: &str, confirm: bool) -> Result<Pressed> {
        self.open()?;
        let (session, uid, positive) = {
            let k = self.shared.kept();
            let e = k.all.iter().find(|e| e.n.id == id);
            let is = |l: Option<&String>| l.is_some_and(|l| l == label);
            let of = |f: fn(&Notification) -> &Option<String>| is(e.and_then(|e| f(&e.n).as_ref()));
            let positive = match (of(|n| &n.positive), of(|n| &n.negative)) {
                (true, true) => return Err(Error::new(Code::NotPermitted, "Both buttons of this notification have that label, so what it would do can't be told")),
                (false, false) if e.is_some_and(|e| e.depth > Depth::App) => {
                    return Err(Error::new(Code::BadRequest, "This notification has no button with exactly that label. List it again and use one of its labels"));
                }
                (p, _) => p,
            };
            let (session, uid) = k.actionable(id, positive)?;
            if !confirm {
                let app = e.map(|e| e.n.app.as_str()).unwrap_or_default();
                return Err(Error::new(Code::NotPermitted, format!("This presses '{label}' on a notification of {app}: ask the user first, then call again with `confirm: true`")));
            }
            (session, uid, positive)
        };
        match self.act(session, id, uid, positive) {
            Err(Act::Refused(why)) => Err(Error { retryable: false, ..Error::new(Code::DeviceError, format!("The phone did not do it: {why}")) }),
            Err(Act::Unknown) => Err(not_confirmed()),
            Ok(()) if positive => Ok(Pressed::Sent),
            Ok(()) if self.gone(session, uid) => Ok(Pressed::Gone),
            Ok(()) => Err(not_confirmed()),
        }
    }

    fn clearing(&self, app: &str, cancelled: &dyn Fn() -> bool) -> Result<Clearing> {
        let who = self.fetch(app, Depth::Labels, cancelled)?;
        let k = self.shared.kept();
        let mut c = Clearing { app: app.trim().into(), labels: Vec::new(), without: 0 };
        for e in k.live().filter(|e| e.of(&who) && !e.call()) {
            c.app.clone_from(&e.n.app);
            match clears(e) {
                Some(l) => match c.labels.iter_mut().find(|x| x.0 == l) {
                    Some(x) => x.1.push(e.n.id),
                    None => c.labels.push((l.into(), vec![e.n.id])),
                },
                None => c.without += 1,
            }
        }
        Ok(c)
    }

    fn clear(&self, app: &str, label: &str, ids: &[u32], confirm: bool, cancelled: &dyn Fn() -> bool) -> Result<Cleared> {
        let there = self.clearing(app, cancelled)?;
        if !there.labels.iter().any(|l| l.0 == label) {
            let e = Error::new(Code::BadRequest, format!("No notification of {} can be cleared with a button of exactly that label", there.app));
            return Err(e.closest(there.labels.into_iter().map(|l| l.0).collect()));
        }
        if !confirm {
            return Err(Error::new(Code::NotPermitted, format!("This presses '{label}' on {} of {}'s notifications and can't be undone: ask the user first, then call again with `confirm: true`", ids.len(), there.app)));
        }
        let (who, session) = {
            let k = self.shared.kept();
            (k.resolve(app)?, k.session)
        };
        let mut c = Cleared::default();
        for (i, &id) in ids.iter().enumerate() {
            let mut uid = 0;
            let stop = {
                let k = self.shared.kept();
                if cancelled() {
                    Some(Stopped::Cancelled)
                } else if session != k.session || !k.connected {
                    Some(Stopped::Lost)
                } else if rings(&k, self.times.rings) {
                    Some(Stopped::Call)
                } else if i == CLEAR_MOST {
                    Some(Stopped::Enough)
                } else {
                    // the yes was for what it said then
                    let Some(e) = k.as_named(id).filter(|e| e.of(&who) && !e.call() && clears(e) == Some(label)) else {
                        c.vanished += 1;
                        continue;
                    };
                    uid = e.uid;
                    None
                }
            };
            if stop.is_some() {
                c.stopped = stop;
                break;
            }
            match self.act(session, id, uid, false) {
                Ok(()) if self.gone(session, uid) => c.cleared += 1,
                Err(Act::Refused(_)) => c.refused += 1,
                Ok(()) | Err(Act::Unknown) => {
                    c.not_confirmed += 1;
                    let k = self.shared.kept();
                    c.stopped = Some(if k.session != session || !k.connected { Stopped::Lost } else { Stopped::NotConfirmed });
                    break;
                }
            }
        }
        c.left = self.shared.kept().live().filter(|e| e.of(&who) && !e.call() && clears(e) == Some(label)).count();
        Ok(c)
    }

    fn playing(&self, cancelled: &dyn Fn() -> bool) -> Result<Playing> {
        self.media()?;
        let (done, rx) = std_mpsc::channel();
        let _ = self.tx.send(Cmd::Look(done));
        answer(&rx, cancelled).unwrap_or_else(|| Err(Error::new(Code::DeviceError, "The phone did not answer")))
    }

    fn player(&self, what: Play, app: Option<&str>, confirm: bool, cancelled: &dyn Fn() -> bool) -> Result<PlayOutcome> {
        self.media()?;
        if self.calling() == Some(true) {
            return Err(Error::new(Code::Interrupted, "A call is coming in, so nothing was sent to the player"));
        }
        if cancelled() {
            return Err(Error::new(Code::Cancelled, "Cancelled, and nothing was sent"));
        }
        let (stop, (done, rx)) = (Arc::new(AtomicBool::new(false)), std_mpsc::channel());
        let _ = self.tx.send(Cmd::Wish(Wish { what, app: app.map(Into::into), confirm }, stop.clone(), done));
        let r = answer(&rx, cancelled);
        stop.store(true, Relaxed);
        r.unwrap_or_else(|| Err(not_confirmed()))
    }
}

pub fn sharing_off_error() -> Error {
    Error::new(Code::NotificationsOff, "The phone doesn't share its notifications with this PC, so there are no notifications, no one-time codes and no warning of a call. Everything else works")
        .user("On the iPhone, open Settings > Bluetooth, tap (i) next to this PC, and turn on Share System Notifications.")
}
