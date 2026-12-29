//! One phone: its eyes, hands and services, who controls it, and the work done ahead of time while somebody does.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering::{Relaxed, SeqCst}};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use phone::{Device, Eyes, Facts, Frame, Hands, Messages, Point, VideoState};
use pipe::Client;
use proto::*;
use vision::{Reader, Rect, Stability, Template, TextLine, Thumb};

use crate::host::{Heat, Host};
use crate::memory::Map;
use crate::shots::Shots;
use crate::trace::{Stage, Trace};
use crate::awake::Awake;
use crate::{lock, Config};

/// How the app in front was turned when Bluetooth connected.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Bound {
    /// Seen, or taken for granted.
    #[default]
    Upright,
    /// Proven: turned the same way before and after.
    Turned,
    /// Turned when it was looked at some time after the phone connected, or it changed meanwhile.
    PerhapsTurned,
}

pub const ON_ITS_SIDE: &str = "turned on its side";
/// A forgotten recording fills the disk, and shows whatever the user does meanwhile.
const RECORD_MOST: Duration = Duration::from_secs(30 * 60);

/// The bond of a phone, and what it is reached through.
type Linked = (String, Arc<dyn Hands>, Arc<dyn Messages>);

struct Lease {
    client: u64,
    name: String,
    until: Instant,
    /// Calls that use it now. It can't lapse meanwhile.
    users: u32,
    /// It asked for text: images made ahead would be wasted.
    text: bool,
}

pub struct Unit {
    pub udid: String,
    pub cfg: Config,
    pub host: Arc<dyn Host>,
    pub eyes: Arc<dyn Eyes>,
    device: Arc<dyn Device>,
    reader: OnceLock<Reader>,
    pub shots: Shots,
    lease: Mutex<Option<Lease>>,
    /// Told when the lease changes.
    leased: Condvar,
    /// Held by the one call that moves the phone.
    turn: Mutex<bool>,
    turned: Condvar,
    preparing: AtomicBool,
    last_input: Mutex<Instant>,
    /// Which bond is this phone's, and what it is reached through.
    link: Mutex<Option<Linked>>,
    facts: Mutex<Option<(Instant, Facts)>>,
    apps: Mutex<Option<(Instant, Vec<AppInfo>)>>,
    pub templates: Mutex<HashMap<String, Template>>,
    /// AssistiveTouch's floating button, once seen.
    pub button: Mutex<Option<(Rect, Template)>>,
    pub awake: Awake,
    /// System functions (`home`, ...) that were seen working in this session.
    pub proven: Mutex<HashSet<&'static str>>,
    /// How often only a finger led to the Home Screen.
    pub gestures: AtomicU32,
    /// A key has led to the Home Screen: no finger is needed for that.
    pub key_home: AtomicBool,
    /// The screen on which the phone was last asked how it is turned.
    pub turn_of: Mutex<Option<Frame>>,
    /// Its answer while the picture stays upright: the content lies on its side. 0: it doesn't.
    pub lies: AtomicU8,
    /// Which connection, and how the app in front was turned when it was made.
    bound: Mutex<(u64, Bound)>,
    /// Something was typed into the app in front since it came up.
    pub typed: AtomicBool,
    /// Looks at whether Ctrl and Cmd are swapped, and what the last one said.
    pub swap_looks: AtomicU8,
    pub swap_seen: Mutex<Option<bool>>,
    /// The agent wants Apple's driver: no switching back on our own.
    pub keep_apple: AtomicBool,
    pub switching: Mutex<()>,
    /// File transfers and captures that a USB switch would break.
    pub transfers: AtomicU32,
    /// Where the last batch left the pointer, in native pixels.
    pub parked: Mutex<Option<(f32, f32)>>,
    /// The way it took there, which it may still be on.
    pub way: Mutex<crate::motion::Path>,
    /// The app our own actions left in front. None: something else, or not known.
    pub app: Mutex<Option<String>>,
    /// Spotlight is open for `open_app`: what it shows is nobody's business.
    pub private: AtomicBool,
    /// Spotlight was opened, by whatever way, and nothing has proven since that it is gone. Outlives the call.
    pub spotlight: AtomicBool,
    /// The screen before what may have opened it, and the inputs since.
    pub before_it: Mutex<crate::searching::Before>,
    /// What was typed into it. None: suggestions, or the user's last search.
    pub searched: Mutex<Option<crate::searching::Searched>>,
    /// Whose recording runs and since when, and what became of one that was ended without `stop`.
    pub record: Mutex<Option<(u64, Instant)>>,
    pub recorded: Mutex<Option<(PathBuf, f64, &'static str)>>,
    /// The app switcher was opened, and the Home Screen has not been proven since. Outlives the call.
    pub switcher: AtomicBool,
    /// The result `open_app` chose last, and its place. iOS 26 comes back to Spotlight on Home from an app that was opened
    /// there, with the same search in it.
    pub chosen: Mutex<Option<(String, Rect)>>,
    /// The apps on the Home Screen and where, from when the Home key proved it.
    pub home: Mutex<Option<Vec<(String, Rect)>>>,
    /// Or its look, where it shows no names.
    pub home_look: Mutex<Option<crate::exec::HomeLook>>,
    pub front: crate::front::Keeper,
    mouse: Mutex<(u64, Mouse)>,
    /// When the wheel last moved something.
    wheeled: Mutex<Option<Instant>>,
    /// The services were published anew for a suspect connection, and that didn't have to help yet.
    pub republished: AtomicBool,
    /// Mirroring was started again after the last lock.
    pub remirrored: AtomicBool,
    /// The one-time code that was typed last, which nothing may show.
    pub(crate) code: crate::exec::code::Kept,
    pub setup: Mutex<crate::setup::Progress>,
    /// Questions of iOS that were seen on the screen.
    pub(crate) asks: Mutex<crate::question::Asks>,
    /// Set once this is shared.
    pub(crate) me: OnceLock<std::sync::Weak<Unit>>,
}

/// Whether iOS has our mice. It can drop them in the middle of a session: taps still work, but the wheel is dead and
/// drags fall short.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Mouse {
    #[default]
    Unknown,
    Taken,
    Suspect,
}

/// Keeps a lease from lapsing during a call, and renews it after.
pub struct Held<'a>(&'a Unit, u64);

impl Drop for Held<'_> {
    fn drop(&mut self) {
        if let Some(l) = lock(&self.0.lease).as_mut().filter(|l| l.client == self.1) {
            l.users -= 1;
            l.until = Instant::now() + self.0.cfg.lease;
        }
        self.0.leased.notify_all();
    }
}

pub struct Turn<'a>(&'a Unit);

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.0.host.heat(&self.0.udid, Heat::Warm);
        *lock(&self.0.turn) = false;
        self.0.turned.notify_all();
    }
}

impl Unit {
    pub fn new(udid: &str, host: Arc<dyn Host>, cfg: Config) -> Unit {
        Unit {
            udid: udid.into(),
            eyes: host.eyes(udid),
            device: host.device(udid),
            reader: OnceLock::new(),
            shots: Shots::new(cfg.long_edge, cfg.quality),
            host,
            cfg,
            lease: Mutex::default(),
            leased: Condvar::new(),
            turn: Mutex::new(false),
            turned: Condvar::new(),
            preparing: AtomicBool::new(false),
            last_input: Mutex::new(Instant::now()),
            link: Mutex::default(),
            facts: Mutex::default(),
            apps: Mutex::default(),
            templates: Mutex::default(),
            button: Mutex::default(),
            awake: Awake::default(),
            proven: Mutex::default(),
            gestures: AtomicU32::new(0),
            key_home: AtomicBool::new(false),
            turn_of: Mutex::default(),
            bound: Mutex::default(),
            lies: AtomicU8::new(0),
            typed: AtomicBool::new(false),
            swap_looks: AtomicU8::new(0),
            swap_seen: Mutex::default(),
            keep_apple: AtomicBool::new(false),
            switching: Mutex::new(()),
            transfers: AtomicU32::new(0),
            parked: Mutex::default(),
            way: Mutex::default(),
            app: Mutex::default(),
            private: AtomicBool::new(false),
            record: Mutex::default(),
            recorded: Mutex::default(),
            switcher: AtomicBool::new(false),
            spotlight: AtomicBool::new(false),
            before_it: Mutex::default(),
            searched: Mutex::new(None),
            chosen: Mutex::default(),
            home: Mutex::default(),
            home_look: Mutex::default(),
            front: crate::front::Keeper::default(),
            mouse: Mutex::default(),
            wheeled: Mutex::default(),
            republished: AtomicBool::new(false),
            remirrored: AtomicBool::new(false),
            code: Default::default(),
            setup: Mutex::default(),
            asks: Mutex::default(),
            me: OnceLock::new(),
        }
    }

    // leases

    pub fn controlled_by(&self) -> Option<String> {
        lock(&self.lease).as_ref().filter(|l| l.users > 0 || l.until > Instant::now()).map(|l| l.name.clone())
    }

    /// The first action takes the phone, later ones renew it.
    pub fn take(self: &Arc<Self>, c: &Client, text: bool, trace: &Arc<Trace>) -> Result<Held<'_>> {
        let mut l = lock(&self.lease);
        let new = match l.as_mut() {
            Some(l) if l.client == c.id => {
                (l.users, l.text) = (l.users + 1, text);
                false
            }
            Some(l) if l.users > 0 || l.until > Instant::now() => {
                return Err(Error::new(Code::PhoneBusy, format!("{} is controlling this phone", l.name)));
            }
            _ => {
                *l = Some(Lease { client: c.id, name: c.name.clone(), until: Instant::now() + self.cfg.lease, users: 1, text });
                true
            }
        };
        drop(l);
        if new {
            self.warm(true);
        }
        self.prepare_ahead(trace);
        Ok(Held(self, c.id))
    }

    pub fn warm(&self, on: bool) {
        self.host.heat(&self.udid, if on { Heat::Warm } else { Heat::Cold });
        if let Some((bond, ..)) = lock(&self.link).as_ref() {
            self.host.fast_link(bond, on);
        }
    }

    /// Takes the phone from this client, whether or not its calls are over.
    pub fn give_up(&self, client: u64) {
        let mut l = lock(&self.lease);
        if l.as_ref().is_some_and(|l| l.client == client) {
            *l = None;
            drop(l);
            // whoever has the phone next may open anything
            *lock(&self.app) = None;
            self.front.stop();
            self.let_go();
            self.warm(false);
        }
    }

    /// Lets a lapsed lease go and keeps a leased phone awake. Returns when to look again.
    pub fn tend(&self, paused: bool) -> Option<Instant> {
        let mut l = lock(&self.lease);
        let lease = l.as_ref()?;
        let now = Instant::now();
        if lease.users == 0 && lease.until <= now {
            *l = None;
            drop(l);
            // whoever has the phone next may open anything
            *lock(&self.app) = None;
            self.front.stop();
            self.let_go();
            self.warm(false);
            return None;
        }
        let until = if lease.users == 0 { lease.until } else { now + self.cfg.lease };
        drop(l);
        let mut due = *lock(&self.last_input) + self.cfg.nudge;
        if due <= now {
            // a call that is running does it itself, during its waits
            if let Some(_turn) = self.try_turn() {
                if let (false, Ok(h)) = (paused, self.hands()) {
                    let _ = h.nudge();
                }
                *lock(&self.last_input) = now;
            }
            due = now + self.cfg.nudge;
        }
        Some(until.min(due))
    }

    /// How long the phone has got no input.
    pub fn idle(&self) -> Duration {
        lock(&self.last_input).elapsed()
    }

    pub fn note_input(&self) {
        *lock(&self.last_input) = Instant::now();
        lock(&self.before_it).done = true;
    }

    /// Nothing was sent for this long.
    pub fn idle_for(&self, d: Duration) -> bool {
        lock(&self.last_input).elapsed() >= d
    }

    /// A call is moving the phone now.
    pub fn in_call(&self) -> bool {
        *lock(&self.turn)
    }

    pub(crate) fn try_turn(&self) -> Option<Turn<'_>> {
        let mut t = lock(&self.turn);
        (!std::mem::replace(&mut *t, true)).then(|| Turn(self))
    }

    /// Waits for this client's own earlier call.
    pub fn my_turn(&self, cancelled: &dyn Fn() -> bool) -> Result<Turn<'_>> {
        let mut t = lock(&self.turn);
        while *t {
            if cancelled() {
                return Err(Error::new(Code::Cancelled, "Cancelled before it started"));
            }
            t = self.turned.wait_timeout(t, Duration::from_millis(20)).unwrap_or_else(|e| e.into_inner()).0;
        }
        *t = true;
        drop(t);
        self.host.heat(&self.udid, Heat::Hot);
        Ok(Turn(self))
    }

    /// Every key and button up, now.
    pub fn let_go(&self) {
        if let Some((_, h, _)) = lock(&self.link).as_ref() {
            h.release_all();
        }
    }

    // the Bluetooth side

    /// The bond of this phone, looked up again when the pairing changed.
    fn linked<R>(&self, f: impl FnOnce(&Arc<dyn Hands>, &Arc<dyn Messages>) -> R) -> Option<R> {
        let bond = self.host.link(&self.udid).filter(|l| l.verified).map(|l| l.bond);
        let mut l = lock(&self.link);
        if l.as_ref().map(|l| &l.0) != bond.as_ref() {
            if let Some((_, h, _)) = l.take() {
                h.release_all();
            }
            *l = bond.and_then(|b| Some((b.clone(), self.host.hands(&b)?, self.host.inbox(&b))));
        }
        l.as_ref().map(|l| f(&l.1, &l.2))
    }

    /// Only of a phone whose link is verified.
    pub fn hands(&self) -> Result<Arc<dyn Hands>> {
        let h = self.linked(|h, _| h.clone());
        match h {
            Some(h) if h.ready() => Ok(self.careful(h)),
            Some(_) => Err(Error::new(Code::BondStale, "The phone is paired but not listening to this PC").user("Check that Bluetooth is on in the iPhone's Settings")),
            None => Err(Error::new(Code::PhoneNotReady, "This phone is not set up for input yet: call `setup`")),
        }
    }

    /// Whether this is the Home Screen, where that is known by its look and not by names. None: it isn't.
    pub(crate) fn looks_like_home(&self, f: &Frame) -> Option<bool> {
        lock(&self.home_look).as_ref().map(|l| l.is(Thumb::of(&**f)))
    }

    /// Whether the Home Screen shows, by the names on its first page and their places, or Spotlight with its last search: an
    /// app that ends soon after it was opened gives way to that. The other pages of the Home Screen share the dock. None: it
    /// can't be told, as iOS shows no picture, too few names are there, or none are known.
    pub fn home_shows(&self, f: &Frame) -> Result<Option<bool>> {
        let (home, look) = (lock(&self.home).clone().unwrap_or_default(), self.looks_like_home(f));
        if home.is_empty() && look.is_none() {
            return Ok(None);
        }
        if self.eyes.state() == VideoState::Black {
            return Ok(None);
        }
        let lines = self.read(f)?;
        let shows = |n: &str, r: &Rect| lines.iter().any(|l| l.bounds.iou(r) > 0.5 && (l.text == n || vision::similarity(&l.text, n) > 0.75));
        if lock(&self.chosen).clone().is_some_and(|(n, r)| shows(&n, &r)) {
            return Ok(Some(true));
        }
        if look.is_some() {
            return Ok(look);
        }
        let there = home.iter().filter(|(n, r)| shows(n, r)).count();
        Ok(match there {
            0 | 1 => Some(false),
            n if n * 5 >= home.len() * 3 => Some(true),
            _ => None,
        })
    }

    /// Ends the recording for a reason that `record` with `stop` tells.
    pub fn stop_recording(&self, why: &'static str) {
        *lock(&self.record) = None;
        if let Ok((file, s)) = self.eyes.record_stop() {
            tracing::info!("a recording was ended after {s:.0} s: {why}");
            *lock(&self.recorded) = Some((file, s, why));
        }
    }

    /// Ends a recording that nobody will: its client has left, or it runs for too long.
    pub fn end_recording(&self, gone: Option<u64>) {
        let mut r = lock(&self.record);
        let why = match *r {
            Some((c, _)) if gone == Some(c) => "The client that started it has left",
            Some((_, t)) if t.elapsed() > RECORD_MOST => "It had run for 30 minutes, the most there is",
            _ => return,
        };
        *r = None;
        if let Ok((file, s)) = self.eyes.record_stop() {
            tracing::info!("a recording was ended after {s:.0} s: {why}");
            *lock(&self.recorded) = Some((file, s, why));
        }
    }

    /// A call is coming in, as far as anybody tells us: a phone that doesn't share its notifications doesn't.
    pub fn ringing(&self) -> bool {
        self.linked(|_, i| i.clone()).is_some_and(|i| i.calling() == Some(true))
    }

    /// The newest notification. Just after connecting the phone still tells what it has, so that is waited for a moment. None:
    /// it can't be told.
    pub fn arrived(&self) -> Option<phone::Arrived> {
        let i = self.inbox().ok()?;
        let end = Instant::now() + Duration::from_millis(500);
        loop {
            match i.arrived() {
                None if i.state() == Tri::On && Instant::now() < end => std::thread::sleep(Duration::from_millis(10)),
                a => return a,
            }
        }
    }

    pub fn inbox(&self) -> Result<Arc<dyn Messages>> {
        self.linked(|_, i| i.clone()).ok_or_else(|| Error::new(Code::PhoneNotReady, "This phone is not paired yet: call `setup`"))
    }

    /// Another number after each time the link was down.
    pub fn connection(&self) -> u64 {
        lock(&self.link).as_ref().map_or(0, |l| self.host.connection(&l.0))
    }

    /// Quarter turns of the app in front, by the phone's own word. None: it doesn't say.
    pub fn quarter(&self) -> Option<u8> {
        self.usb().and_then(|d| d.orientation()).ok().map(|q| q % 4)
    }

    /// Once for each connection that the phone made by itself: whether the app in front is turned. It may have turned since,
    /// so this is no proof.
    pub fn note_connect(&self) {
        let now = self.connection();
        if now == 0 || lock(&self.bound).0 == now {
            return;
        }
        let turned = self.quarter().is_some_and(|q| q % 2 == 1);
        // unless a call connected on its own meanwhile, which knows better
        let mut b = lock(&self.bound);
        if b.0 != now && self.connection() == now {
            *b = (now, if turned { Bound::PerhapsTurned } else { Bound::Upright });
        }
    }

    /// For a connection that was just made, with the app turned like this before and after. None: it wasn't the same, or
    /// can't be told.
    pub fn bind(&self, quarter: Option<u8>) {
        let b = match quarter {
            Some(q) if q % 2 == 1 => Bound::Turned,
            Some(_) => Bound::Upright,
            None => Bound::PerhapsTurned,
        };
        *lock(&self.bound) = (self.connection(), b);
    }

    /// How the app in front was turned when Bluetooth connected.
    pub fn bound(&self) -> Bound {
        let b = *lock(&self.bound);
        // as most connections are made
        if b.0 == self.connection() { b.1 } else { Bound::Upright }
    }

    /// iOS keeps a touch within the size that the app in front had when Bluetooth connected, upright or turned, while the
    /// pointer itself goes everywhere. Measured both ways: of 926 points, every touch beyond 428 landed at 428.
    pub fn cut(&self, p: Point, size: (u32, u32)) -> bool {
        let (w, h, lies) = (size.0 as f64, size.1 as f64, self.lies.load(Relaxed));
        let turned = w > h || lies != 0;
        // a connection too many costs seconds, a touch elsewhere can cost more
        match self.bound() {
            Bound::Turned if turned => return false,
            Bound::Upright if !turned => return false,
            _ => {}
        }
        // the app's own long side, from where its content begins
        match lies {
            _ if w > h => p.0 * w > h,
            // turned the other way it begins at the bottom of the picture. Nobody has measured that, so no place counts as safe
            1 => true,
            _ => p.1 * h > w,
        }
    }

    pub fn connection_now(&self) -> u64 {
        self.connection()
    }

    pub fn mouse(&self) -> Mouse {
        let now = self.connection();
        let m = *lock(&self.mouse);
        if m.0 == now { m.1 } else { Mouse::Unknown }
    }

    /// The wheel moved a page in the last while.
    pub fn wheel_worked(&self, within: Duration) -> bool {
        lock(&self.wheeled).is_some_and(|t| t.elapsed() < within)
    }

    pub fn note_mouse(&self, m: Mouse) {
        *lock(&self.mouse) = (self.connection(), m);
        if m == Mouse::Taken {
            *lock(&self.wheeled) = Some(Instant::now());
            self.republished.store(false, Relaxed);
        }
    }

    /// AssistiveTouch's button is at `r` in a picture of this size.
    pub fn saw_button(&self, r: Rect, look: Template, size: (u32, u32)) {
        *lock(&self.button) = Some((r, look));
        let (w, h) = (size.0 as f32, size.1 as f32);
        let mut k = self.host.kept(&self.udid);
        k.button = Some(([r.x / w, r.y / h, r.w / w, r.h / h], size));
        self.host.keep(&self.udid, k);
    }

    // USB

    /// The services of a phone on the cable, or of one that answers over Wi-Fi. That takes having been plugged in once.
    pub fn usb(&self) -> Result<&dyn Device> {
        if self.host.scan().iter().any(|s| s.udid == self.udid && (s.cable || s.services)) || self.host.by_wifi(&self.udid) {
            return Ok(&*self.device);
        }
        Err(Error::new(Code::DeviceError, "This needs the phone's services, which don't answer without the USB cable").user("Plug the iPhone into this PC once with a data cable, and tap Trust"))
    }

    /// At most `old`. Zero asks the phone.
    pub fn facts(&self, old: Duration) -> Result<Facts> {
        let mut f = lock(&self.facts);
        if let Some((_, v)) = f.as_ref().filter(|(t, _)| t.elapsed() < old) {
            return Ok(v.clone());
        }
        let v = self.usb()?.facts()?;
        *f = Some((Instant::now(), v.clone()));
        Ok(v)
    }

    /// What was last read, without asking the phone.
    pub fn known_facts(&self) -> Option<Facts> {
        lock(&self.facts).as_ref().map(|f| f.1.clone())
    }

    pub fn apps(&self) -> Result<Vec<AppInfo>> {
        let mut a = lock(&self.apps);
        if let Some((_, v)) = a.as_ref().filter(|(t, _)| t.elapsed() < Duration::from_secs(600)) {
            return Ok(v.clone());
        }
        let v = self.usb()?.apps(true)?;
        if let Some((bond, ..)) = lock(&self.link).as_ref() {
            self.host.know_apps(bond, v.iter().map(|a| (a.bundle_id.clone(), a.name.clone())).collect());
        }
        *a = Some((Instant::now(), v.clone()));
        Ok(v)
    }

    pub fn forget_apps(&self) {
        *lock(&self.apps) = None;
    }

    pub fn wake(&self) -> Result<()> {
        let off = self.eyes.state() == VideoState::Stopped;
        self.eyes.wake()?;
        if off {
            lock(&self.asks).started();
        }
        Ok(())
    }

    fn no_picture(&self, or: Error) -> Error {
        let cabled = self.host.scan().iter().any(|s| s.udid == self.udid && !s.wireless);
        match self.host.missing_file().filter(|_| cabled) {
            Some(f) => Error::new(Code::CaptureLost, format!("iphone-mcp is not installed completely, so the phone's screen can't be captured: {f}")).user("Install iphone-mcp again"),
            None => or,
        }
    }

    /// The picture of this moment, starting capture when it is off and waiting while the pictures are behind.
    pub fn picture(&self, cancelled: &dyn Fn() -> bool) -> Result<Frame> {
        self.wake().map_err(|e| if e.code == Code::CaptureLost { self.no_picture(e) } else { e })?;
        self.reader();
        let end = Instant::now() + self.cfg.first_picture;
        loop {
            let st = self.eyes.state();
            if st == VideoState::Lost {
                return Err(self.no_picture(capture_lost()));
            }
            if let Some(f) = self.eyes.latest() {
                return Ok(f);
            }
            if cancelled() {
                return Err(Error::new(Code::Cancelled, "Cancelled"));
            }
            if Instant::now() > end {
                return Err(self.no_picture(capture_lost()));
            }
            // only waits: a picture that comes while others are still on their way is an old one
            let _ = self.eyes.newer(0, Duration::from_millis(20));
        }
    }

    /// Quarter turns from portrait to this picture.
    pub fn turns(&self, f: &Frame) -> u8 {
        let p = f.planes();
        if p.width <= p.height { 0 } else { self.usb().and_then(|d| d.orientation()).ok().filter(|q| q % 2 == 1).unwrap_or(1) }
    }

    /// What to tell about a phone that is turned while its picture stays upright. Measured on one: the phone says so, not a
    /// word is read, and presses arrive at their place only as far down as the picture is wide. It is asked once for each
    /// new screen, as turning changes all of it.
    pub fn lying(&self, f: &Frame) -> Option<String> {
        let p = f.planes();
        if p.width > p.height {
            self.lies.store(0, Relaxed);
            return None;
        }
        let mut of = lock(&self.turn_of);
        if of.as_ref().is_none_or(|o| crate::exec::share(o, f) >= 0.3) {
            let q = self.usb().and_then(|d| d.orientation()).map_or(0, |q| q % 4);
            self.lies.store(if q % 2 == 1 { q } else { 0 }, Relaxed);
            *of = Some(f.clone());
        }
        let side = match self.lies.load(Relaxed) {
            0 => return None,
            3 => ", its top on the right",
            _ => "",
        };
        Some(format!("The phone is {ON_ITS_SIDE}, and this image is not: what it shows lies sideways{side}. Its text is not read, and scrolling and swiping go other ways than asked. The first press in its lower part takes a few seconds longer: Bluetooth is connected again for it. The user can turn the phone upright, or `home` leaves this app"))
    }

    /// A press there would not be sure to arrive.
    pub fn beyond(&self, p: Point, size: (u32, u32)) -> Result<()> {
        if !self.cut(p, size) {
            return Ok(());
        }
        Err(Error::new(Code::NotPermitted, "Nothing was pressed: the phone is turned on its side while its picture is not, and presses in this part of it were seen to land elsewhere").user("Turn the iPhone upright, with rotation locked in Control Center"))
    }

    /// Of an image nobody was sent yet: the whole picture at the default size.
    pub fn default_map(&self, f: &Frame) -> Map {
        let p = f.planes();
        let (w, h) = vision::fit(p.width, p.height, self.cfg.long_edge);
        Map::new(Rect::new(0.0, 0.0, p.width as f32, p.height as f32), w, h)
    }

    /// Whether the phone itself says it is locked. None: it can't be asked.
    pub fn says_locked(&self, old: Duration) -> Option<bool> {
        match self.facts(old) {
            Err(e) if e.code == Code::PhoneLocked => Some(true),
            f => f.ok()?.locked,
        }
    }

    /// Why there is no picture of a phone that doesn't say whether it is locked.
    pub fn no_word(&self) -> Error {
        let (why, help) = match self.usb() {
            Err(_) => ("this iPhone is connected over Wi-Fi only, and doesn't tell this PC there whether it is locked", "Plug the iPhone into this PC with a data cable, and tap Trust if it asks"),
            Ok(_) => ("the iPhone doesn't answer whether it is locked", "Unlock the iPhone. If that doesn't help, unplug the cable and plug it in again"),
        };
        Error::new(Code::PhoneLocked, format!("No picture: {why}. Its lock screen could show private things, so nothing of the screen is shown and nothing is sent")).user(help)
    }

    /// Nothing of the screen may be read or kept now, as far as is known without asking the phone.
    pub fn veiled(&self) -> bool {
        self.awake.is_off() || self.switcher.load(SeqCst)
    }

    /// Asked by a look that doesn't belong to the running batch, which may be passing through a private screen.
    pub fn may_show(&self) -> Result<()> {
        self.may_look()?;
        if self.private.load(Relaxed) {
            return Err(Error::new(Code::ProtectedScreen, "An action is passing through a screen with private things on it. Look again when it is done"));
        }
        Ok(())
    }

    /// Asked before any picture, text or recording leaves.
    pub fn may_look(&self) -> Result<()> {
        if self.switcher.load(SeqCst) {
            return Err(Error::new(Code::ProtectedScreen, "The app switcher may be open. It shows the user's other apps, so no picture or text of it is given: send `home`"));
        }
        self.is_open()
    }

    /// Made when it is first needed: by then the phone's language is known.
    pub fn reader(&self) -> &Reader {
        self.reader.get_or_init(|| self.host.reader(&self.udid))
    }

    /// All text of a picture.
    pub fn read(&self, f: &Frame) -> Result<Arc<Vec<TextLine>>> {
        let lines = self.reader().read(f).map_err(unreadable)?;
        self.note_question(f, &lines);
        Ok(lines)
    }

    fn note_question(&self, f: &Frame, lines: &[TextLine]) {
        // most reads are of a picture that was read before
        if lock(&self.asks).knows(f.id()) {
            return;
        }
        let p = f.planes();
        let q = crate::question::question(lines, (p.width as f32, p.height as f32));
        lock(&self.asks).saw(f, q);
    }

    // early work

    /// While the phone is leased: each time its screen settles, encode it and read its text at once.
    fn prepare_ahead(self: &Arc<Self>, trace: &Arc<Trace>) {
        if !self.cfg.early || self.preparing.swap(true, Relaxed) {
            return;
        }
        let (u, trace) = (self.clone(), trace.clone());
        let spawned = std::thread::Builder::new().name("prepare".into()).spawn(move || {
            // work done ahead is only a convenience
            let _ = pipe::guarded(|| u.prepare(&trace));
            u.preparing.store(false, Relaxed);
        });
        if spawned.is_err() {
            self.preparing.store(false, Relaxed);
        }
    }

    fn prepare(&self, trace: &Trace) {
        let still = self.cfg.pace.still;
        let mut stab = Stability::new();
        let mut last: Option<Frame> = None;
        let mut done: Option<Frame> = None;
        loop {
            let text = match lock(&self.lease).as_ref() {
                Some(l) => l.text,
                None => return,
            };
            let pending = last.as_ref().is_some_and(|l| done.as_ref().is_none_or(|d| d.id() != l.id()));
            let next = match &last {
                Some(l) => self.eyes.newer(l.id(), if pending { still } else { Duration::from_millis(250) }),
                None => self.eyes.latest().or_else(|| self.eyes.newer(0, Duration::from_millis(250))),
            };
            let quiet = next.is_none();
            if let Some(f) = next {
                stab.push(Thumb::of(&*f), f.at());
                last = Some(f);
            }
            let Some(f) = last.clone().filter(|l| done.as_ref().is_none_or(|d| d.id() != l.id())) else { continue };
            let settled = stab.still_for(Instant::now()) >= still;
            // a spinner or a caret sends pictures of a settled screen: once is enough until they pause
            let news = done.as_ref().is_none_or(|d| !vision::still(Thumb::of(&**d), Thumb::of(&*f)));
            if !settled || !(quiet || news) || self.eyes.state() == VideoState::Black || self.private.load(Relaxed) || self.veiled() {
                continue;
            }
            if !text {
                let t = Instant::now();
                let _ = self.shots.whole(&f);
                trace.since(Stage::Encode, t);
            }
            let t = Instant::now();
            if let Ok(Some(lines)) = self.reader().read_unless(&f, &|| self.private.load(Relaxed) || self.veiled() || self.eyes.latest().is_none_or(|n| n.id() != f.id())) {
                trace.since(Stage::Read, t);
                self.note_question(&f, &lines);
            }
            done = Some(f);
        }
    }
}

pub fn unreadable(e: String) -> Error {
    Error::new(Code::Internal, format!("Text on the screen can't be read: {e}"))
}

pub fn capture_lost() -> Error {
    Error::new(Code::CaptureLost, "The phone's picture is not arriving: call `diagnose`")
}

pub fn locked() -> Error {
    Error::new(Code::PhoneLocked, "The phone is locked").user("Unlock the iPhone")
}

pub fn protected() -> Error {
    Error::new(Code::ProtectedScreen, "The picture is black: the app hides its screen from capture, or the display is off").user("Look at the iPhone: wake it, or do this step by hand")
}
