//! One phone: its eyes, hands and services, who controls it, and the work done ahead of time while somebody does.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering::{Relaxed, SeqCst}};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use phone::{Curtain, Device, Eyes, Facts, Frame, Hands, Messages, Point, Private, Recorded, VideoState};
use pipe::Client;
use proto::*;
use vision::{Reader, Rect, Stability, Template, TextLine, Thumb};

use crate::compare::{Photo, TIME};
use crate::host::{Heat, Host};
use crate::memory::Map;
use crate::shots::Shots;
use crate::trace::{Stage, Trace};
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

/// A tap that had changed nothing but its own place when its batch was answered.
pub struct Coming {
    /// The screen of that answer.
    pub base: Frame,
    pub at: (f32, f32),
    pub until: Instant,
}

/// The bond of a phone, and what it is reached through.
type Linked = (String, Arc<dyn Hands>, Arc<dyn Messages>, u64);

struct Lease {
    /// No two have the same: a call of an earlier one says nothing about this one.
    number: u64,
    client: u64,
    name: String,
    until: Instant,
    /// Calls that use it now. It can't lapse meanwhile.
    users: u32,
    /// It asked for text: images made ahead would be wasted.
    text: bool,
}

#[derive(Clone)]
pub struct Recording {
    pub client: u64,
    pub name: String,
}

/// Where it lies is told to the client that started it, and to nobody else.
pub struct Ended {
    /// To be told in the next batch of its client, too.
    pub news: bool,
    /// None: it ended while it was being started.
    pub of: Option<Recording>,
    pub what: Result<Recorded>,
}

/// The hands let go of a finger after 10 s.
const HELD: Duration = Duration::from_millis(10_500);

/// A finger that `press` left down.
#[derive(Clone, Copy)]
pub(crate) struct Finger {
    pub from: Point,
    since: Instant,
    /// It has gone sideways: a row that went with it runs its action by where the finger ends, however it goes on.
    pub aside: bool,
}

pub struct Unit {
    pub udid: String,
    pub cfg: Config,
    pub host: Arc<dyn Host>,
    pub eyes: Arc<dyn Eyes>,
    device: Arc<dyn Device>,
    pub awake: Arc<crate::awake::Awake>,
    pub(crate) brought: Mutex<crate::covers::Brought>,
    /// Blocked apps that whoever has the phone may use, by bundle ID.
    pub(crate) allowed: Mutex<Vec<String>>,
    /// Its name when it was last seen: unplugged it is still told by that.
    pub(crate) called: Mutex<String>,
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
    /// The last list that was read, kept without an end: for what is blocked.
    listed: Mutex<Option<Vec<AppInfo>>>,
    /// Each with the client that saved it.
    pub templates: Mutex<HashMap<String, (u64, Template)>>,
    /// AssistiveTouch's floating button, once seen.
    pub button: Mutex<Option<(Rect, Template)>>,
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
    /// The page of the last tap, which may still be coming.
    pub coming: Mutex<Option<Coming>>,
    /// The app our own actions left in front. None: something else, or not known.
    pub app: Mutex<Option<String>>,
    /// Spotlight is open for `open_app`: what it shows is nobody's business.
    pub private: Curtain,
    /// Something private may be on the screen, so a recording stands still. Set before the input that can bring it up, and
    /// unlike `private` it lasts until a Home Screen or an opened app is proven.
    masked: Curtain,
    /// Counts the recordings that are looked after in `lookout`.
    pub lookout: AtomicU64,
    /// QPC up to which nothing came up during a recording that an input of ours can have led to.
    pub app_sure: AtomicU64,
    /// When it was last asked, a QPC, and no blocked app was in front of a recording.
    pub unbarred: AtomicU64,
    /// When the time of this recording is up, a QPC.
    pub ends_at: AtomicU64,
    /// The phone's log is read for a recording.
    pub log_for_record: AtomicBool,
    /// The Home Screen has ended the recording, and nobody was told yet.
    pub home_ended: AtomicBool,
    /// Spotlight was opened, by whatever way, and nothing has proven since that it is gone. Outlives the call.
    pub spotlight: Curtain,
    /// What was typed there is a link that `open_url` would not open.
    pub bad_link: AtomicBool,
    /// The screen before what may have opened it, and the inputs since.
    pub before_it: Mutex<crate::searching::Before>,
    /// What was typed into it. None: suggestions, or the user's last search.
    pub searched: Mutex<Option<crate::searching::Searched>>,
    /// Where its field was when our own search stood in it.
    pub field: Mutex<Option<crate::searching::Field>>,
    /// How it looks, for the times that it comes up without being asked for.
    pub ground: Mutex<Option<crate::searching::Ground>>,
    /// The recording that runs, or ended by itself.
    pub record: Mutex<Option<Recording>>,
    /// One that was ended without `stop`.
    pub recorded: Mutex<Option<Ended>>,
    /// Held while one ends, so that nobody finds it gone and its result not there yet. `cut_recording` alone ends it first and
    /// takes this afterwards, as it waits for nobody.
    pub ends: Mutex<()>,
    /// The app switcher was opened, and the Home Screen has not been proven since. Outlives the call.
    pub switcher: Curtain,
    /// The status bar in the picture is Apple's demo one.
    pub demo: AtomicBool,
    /// Presses of the last half minute that send, buy or delete: the label, the app, and when.
    pub outward: Mutex<Vec<(String, Option<String>, Instant)>>,
    /// The result `open_app` chose last, and its place. iOS 26 comes back to Spotlight on Home from an app that was opened
    /// there, with the same search in it.
    pub chosen: Mutex<Option<(String, Rect)>>,
    /// The apps on the Home Screen and where, from when the Home key proved it.
    pub home: Mutex<Option<Vec<(String, Rect)>>>,
    /// Or its look, where it shows no names.
    pub home_look: Mutex<Option<crate::exec::HomeLook>>,
    pub front: crate::front::Keeper,
    /// Something was typed since the app in front was opened.
    pub wrote: AtomicBool,
    /// How often it was found locked or off.
    pub locks: std::sync::atomic::AtomicU64,
    /// Open while an input that was looked at goes out.
    pub(crate) pass: Arc<crate::pass::Pass>,
    /// Whether the picture still follows the phone.
    pub(crate) stall: crate::stall::Stall,
    mouse: Mutex<(u64, Mouse)>,
    /// When the wheel last moved something.
    wheeled: Mutex<Option<Instant>>,
    /// The services were published anew for a suspect connection, and that didn't have to help yet.
    pub republished: AtomicBool,
    /// The one-time code that was typed last, which nothing may show.
    pub(crate) code: crate::exec::code::Kept,
    pub(crate) typing: crate::services::logs::Typing,
    pub setup: Mutex<crate::setup::Progress>,
    /// Questions of iOS that were seen on the screen.
    pub(crate) asks: Mutex<crate::question::Asks>,
    /// Set once this is shared.
    pub(crate) me: OnceLock<std::sync::Weak<Unit>>,
    /// Paused, stopping, retired: those of the whole program.
    pub(crate) halt: OnceLock<[Arc<AtomicBool>; 3]>,
    /// The user paused this phone alone.
    pub(crate) paused_alone: AtomicBool,
    /// What Bluetooth does for all phones at once.
    pub(crate) on_air: OnceLock<Arc<crate::onair::OnAir>>,
    /// Since when it is known to be back after Bluetooth went down for another phone's sake.
    pub(crate) roused: Mutex<Option<Instant>>,
    /// Where the finger went down that `press` keeps there, from one call to the next.
    held: Mutex<Option<Finger>>,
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

static LEASES: AtomicU64 = AtomicU64::new(0);

impl Drop for Held<'_> {
    fn drop(&mut self) {
        if let Some(l) = lock(&self.0.lease).as_mut().filter(|l| l.number == self.1) {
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

/// Why a recording ends when the phone does.
pub const WENT_OFF: &str = "The iPhone was locked or its display went off";
/// Why a recording ends when another client gets the phone.
const TAKEN: &str = "Another client took over the phone after yours had not used it for a while, so the recording ended there";

impl Drop for Unit {
    fn drop(&mut self) {
        self.awake.end();
    }
}

impl Unit {
    pub fn new(udid: &str, host: Arc<dyn Host>, cfg: Config) -> Unit {
        let (eyes, device) = (host.eyes(udid), host.device(udid));
        let spotlight = Curtain::default();
        spotlight.store(host.kept(udid).private, SeqCst);
        Unit {
            udid: udid.into(),
            awake: crate::awake::Awake::new(eyes.clone(), cfg.forgotten),
            brought: Default::default(),
            allowed: Default::default(),
            called: Mutex::default(),
            eyes,
            device,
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
            listed: Mutex::default(),
            templates: Mutex::default(),
            button: Mutex::default(),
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
            coming: Mutex::default(),
            app: Mutex::default(),
            private: Curtain::default(),
            masked: Curtain::default(),
            lookout: AtomicU64::new(0),
            app_sure: AtomicU64::new(0),
            unbarred: AtomicU64::new(0),
            ends_at: AtomicU64::new(u64::MAX),
            log_for_record: AtomicBool::new(false),
            home_ended: AtomicBool::new(false),
            outward: Mutex::default(),
            demo: AtomicBool::new(false),
            record: Mutex::default(),
            recorded: Mutex::default(),
            ends: Mutex::default(),
            switcher: Curtain::default(),
            spotlight,
            bad_link: AtomicBool::new(false),
            before_it: Mutex::default(),
            searched: Mutex::new(None),
            field: Mutex::new(None),
            ground: Mutex::new(None),
            chosen: Mutex::default(),
            home: Mutex::default(),
            home_look: Mutex::default(),
            front: crate::front::Keeper::default(),
            wrote: AtomicBool::new(false),
            locks: std::sync::atomic::AtomicU64::new(0),
            pass: Arc::default(),
            stall: Default::default(),
            mouse: Mutex::default(),
            wheeled: Mutex::default(),
            republished: AtomicBool::new(false),
            code: Default::default(),
            typing: Default::default(),
            setup: Mutex::default(),
            asks: Mutex::default(),
            me: OnceLock::new(),
            halt: OnceLock::new(),
            paused_alone: AtomicBool::new(false),
            on_air: OnceLock::new(),
            roused: Mutex::default(),
            held: Mutex::default(),
        }
    }

    // leases

    pub fn controlled_by(&self) -> Option<String> {
        lock(&self.lease).as_ref().filter(|l| l.users > 0 || l.until > Instant::now()).map(|l| l.name.clone())
    }

    /// The first action takes the phone, later ones renew it.
    pub fn take(self: &Arc<Self>, c: &Client, text: bool, trace: &Arc<Trace>) -> Result<Held<'_>> {
        let mut l = lock(&self.lease);
        let (number, new) = match l.as_mut() {
            Some(l) if l.client == c.id => {
                (l.users, l.text) = (l.users + 1, text);
                (l.number, false)
            }
            Some(l) if l.users > 0 || l.until > Instant::now() => {
                return Err(Error::new(Code::PhoneBusy, format!("{} is controlling this phone", l.name)));
            }
            _ => {
                let number = LEASES.fetch_add(1, Relaxed);
                *l = Some(Lease { number, client: c.id, name: c.name.clone(), until: Instant::now() + self.cfg.lease, users: 1, text });
                (number, true)
            }
        };
        drop(l);
        // whoever had the phone before lost it, and what comes now is none of its video
        if new && lock(&self.record).as_ref().is_some_and(|r| r.client != c.id) {
            self.stop_recording(TAKEN);
            if let Some(e) = &mut *lock(&self.recorded) {
                e.news = true;
            }
        }
        if new {
            self.warm(true);
        }
        self.prepare_ahead(trace);
        Ok(Held(self, number))
    }

    pub fn warm(&self, on: bool) {
        self.host.heat(&self.udid, if on { Heat::Warm } else { Heat::Cold });
        if let Some((bond, ..)) = lock(&self.link).as_ref() {
            self.host.fast_link(bond, on);
        }
    }

    /// Whether this app is blocked for whoever has the phone.
    pub(crate) fn blocks(&self, id: &str) -> bool {
        self.cfg.blocked.in_force() && self.cfg.blocked.holds(id, "") && !lock(&self.allowed).iter().any(|a| a.eq_ignore_ascii_case(id))
    }

    /// The client that has the phone now.
    pub(crate) fn holder(&self) -> Option<u64> {
        lock(&self.lease).as_ref().filter(|l| l.users > 0 || l.until > Instant::now()).map(|l| l.client)
    }

    /// Takes the phone from this client, whether or not its calls are over.
    pub fn give_up(&self, client: u64) {
        self.awake.hand_back(client);
        let mut l = lock(&self.lease);
        if l.as_ref().is_some_and(|l| l.client == client) {
            *l = None;
            drop(l);
            // whoever has the phone next may open anything. The log is still read for a while, see `Keeper::held`
            *lock(&self.app) = None;
            self.brings_no_more();
            self.let_go();
            self.warm(false);
        }
    }

    /// Lets a lapsed lease go and keeps a leased phone awake. Returns when to look again.
    /// `waits`: a question about this phone waits for the user, who may be on the way to the PC.
    /// `barred`: whether an app is in front that this client may have nothing to do with.
    pub fn tend(&self, waits: bool, barred: &dyn Fn(u64) -> Result<()>) -> Option<Instant> {
        let due = self.tend_lease(waits, barred);
        let held = self.holder().is_some() || self.eyes.recording().is_some();
        self.front.held(held);
        due
    }

    fn tend_lease(&self, waits: bool, barred: &dyn Fn(u64) -> Result<()>) -> Option<Instant> {
        let mut l = lock(&self.lease);
        let now = Instant::now();
        let Some(lease) = l.as_ref() else {
            drop(l);
            return self.keep_on(now, waits, 0, barred);
        };
        let lapsed = lease.users == 0 && lease.until <= now;
        if lapsed && !waits {
            *l = None;
            drop(l);
            // a recording goes on without a call for longer than that. Else the log is still read for a while, see `Keeper::held`
            if self.eyes.recording().is_none() {
                self.leave_app();
            }
            self.let_go();
            self.warm(false);
            return self.keep_on(now, waits, 0, barred);
        }
        let client = lease.client;
        // anybody else can still take the phone once it lapsed
        let until = if lease.users == 0 && !lapsed { lease.until } else { now + self.cfg.lease };
        drop(l);
        Some(self.keep_on(now, waits, client, barred).map_or(until, |d| until.min(d)))
    }

    /// Whoever has the phone next may open anything.
    pub(crate) fn leave_app(&self) {
        *lock(&self.app) = None;
        self.brings_no_more();
    }

    /// Between two calls: from the first action until the phone is handed back, and while a question waits. Returns when the next
    /// small movement is due.
    /// `client`: who holds the phone. 0 is nobody, whose yes for a blocked app doesn't exist.
    fn keep_on(&self, now: Instant, waits: bool, client: u64, barred: &dyn Fn(u64) -> Result<()>) -> Option<Instant> {
        if !waits && !self.awake.keeps() {
            return None;
        }
        let due = *lock(&self.last_input) + self.cfg.nudge;
        if due > now {
            return Some(due);
        }
        // a call that is running does it itself, during its waits
        if let Some(_turn) = self.try_turn() {
            self.stay_awake(&|| barred(client));
        }
        Some(now + self.cfg.nudge)
    }

    /// Why the phone is left to go to sleep by itself. The one place that decides it, for whoever wants to keep it awake: first
    /// whether control was paused or stopped, then whether the phone is on and unlocked, then whether the user has it in hand, and
    /// last whether a blocked app is in front.
    pub(crate) fn lets_sleep(&self, barred: &dyn Fn() -> Result<()>) -> Option<Error> {
        self.halted().or_else(|| self.refusal()).or_else(|| barred().err())
    }

    /// The small movement of the pointer that keeps iOS from locking, if it is due: by a pixel, and nothing is pressed.
    pub(crate) fn stay_awake(&self, barred: &dyn Fn() -> Result<()>) {
        if self.idle() < self.cfg.nudge {
            return;
        }
        *lock(&self.last_input) = Instant::now();
        if self.lets_sleep(barred).is_none()
            && let Ok(h) = self.hands()
        {
            let _ = h.nudge();
        }
    }

    /// The name of this phone, for a question to the user: with several phones it has to say which.
    pub(crate) fn called(&self) -> String {
        let known = self.known_facts().map(|f| f.name).filter(|n| !n.is_empty());
        known.or_else(|| self.host.scan().into_iter().find(|s| s.udid == self.udid).map(|s| s.name).filter(|n| !n.is_empty())).unwrap_or_else(|| "iPhone".into())
    }

    /// How long the phone has got no input.
    pub fn idle(&self) -> Duration {
        lock(&self.last_input).elapsed()
    }

    pub fn note_input(&self) {
        *lock(&self.last_input) = Instant::now();
        lock(&self.before_it).done = true;
    }

    pub(crate) fn last_input(&self) -> Instant {
        *lock(&self.last_input)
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
        let free = !std::mem::replace(&mut *lock(&self.turn), true);
        // first the turn, then the look: see `OnAir::taken_from`
        free.then(|| Turn(self)).filter(|_| !self.off_air())
    }

    /// Bluetooth is taken down for another phone's sake. Not for whoever has a finger down here: that is waited for, and they have
    /// to be able to lift it.
    fn off_air(&self) -> bool {
        self.held().is_none() && self.on_air.get().is_some_and(|a| a.taken_from(&self.udid))
    }

    /// Waits for this client's own earlier call.
    pub fn my_turn(&self, cancelled: &dyn Fn() -> bool) -> Result<Turn<'_>> {
        loop {
            let t = self.next_turn(cancelled)?;
            if !self.off_air() {
                return Ok(t);
            }
            drop(t);
            if let Some(a) = self.on_air.get() {
                a.wait(Duration::from_millis(20));
            }
        }
    }

    fn next_turn(&self, cancelled: &dyn Fn() -> bool) -> Result<Turn<'_>> {
        let mut t = lock(&self.turn);
        while *t || self.off_air() {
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

    /// Gives back a turn that was kept past the call that took it.
    pub(crate) fn turn_back(&self) {
        drop(Turn(self));
    }

    /// No agent has the phone any more, whatever its calls still do.
    pub(crate) fn take_from_all(&self) {
        *lock(&self.lease) = None;
        self.awake.hand_back_all();
        // whoever has the phone next may open anything
        self.brings_no_more();
        self.front.stop();
        self.let_go();
    }

    /// Everything that was known about what shows, as if this program had just started. What may be private counts as open
    /// until something else is proven.
    pub(crate) fn forget_the_screen(&self) {
        self.spotlight_opens();
        *lock(&self.before_it) = Default::default();
        *lock(&self.app) = None;
        *lock(&self.chosen) = None;
        *lock(&self.parked) = None;
        *lock(&self.way) = Default::default();
        *lock(&self.turn_of) = None;
        self.lies.store(0, Relaxed);
        self.typed.store(true, Relaxed);
        self.private.store(false, Relaxed);
        // `field` stays: it can only speak against a proof here, as for one of ours the search before it has set it anew. The
        // user may have left Spotlight open where it was
        self.brings_no_more();
        self.forget_what_was_seen();
    }

    /// Without asking the phone: the control asks it all the time.
    fn shut_or_trust(&self) -> Option<Error> {
        if self.awake.is_off() {
            return Some(crate::awake::refused(crate::awake::Phone::Unknown));
        }
        self.trust_refusal()
    }

    /// The same hands as everybody's, for the user's own input: it needs no question, as it is the user's yes, and goes on
    /// while agents are paused. `[theirs, stopping, retired]`.
    pub(crate) fn users_hands(self: &Arc<Self>, [on, stopping, retired]: [Arc<AtomicBool>; 3]) -> Result<Arc<dyn Hands>> {
        let h = self.linked(|h, _| h.clone()).filter(|h| h.ready());
        let h = h.ok_or_else(|| Error::new(Code::PhoneNotReady, "The iPhone doesn't listen to this PC's keyboard and pointer").user("Check that Bluetooth is on in the iPhone's Settings. If this iPhone was never set up here, ask an AI to set it up"))?;
        let u = Arc::downgrade(self);
        let halted = move || (!on.load(SeqCst) || stopping.load(SeqCst) || retired.load(SeqCst)).then(|| Error::new(Code::Cancelled, "Your control of the iPhone has ended"));
        Ok(crate::question::for_the_user(h, Arc::new(move || u.upgrade().and_then(|u| u.shut_or_trust()).or_else(&halted))))
    }

    /// At the end of the program: the next one can't know what this one has left open.
    pub fn keep_private(&self) {
        let private = self.private.load(Relaxed) || self.spotlight.load(Relaxed) || self.switcher.load(SeqCst);
        let k = self.host.kept(&self.udid);
        if k.private != private {
            self.host.keep(&self.udid, crate::host::Kept { private, ..k });
        }
    }

    /// Nobody controls it any more. The work done ahead ends with that, and holds the phone's pictures until then.
    pub(crate) fn end_lease(&self) {
        *lock(&self.lease) = None;
    }

    /// Every key and button up, now.
    pub fn let_go(&self) {
        self.holds(None);
        if let Some((_, h, ..)) = lock(&self.link).as_ref() {
            h.release_all();
        }
    }

    pub(crate) fn holds(&self, at: Option<Point>) {
        *lock(&self.held) = at.map(|from| Finger { from, since: Instant::now(), aside: false });
    }

    pub(crate) fn held(&self) -> Option<Finger> {
        lock(&self.held).filter(|h| h.since.elapsed() < HELD)
    }

    pub(crate) fn went_aside(&self) {
        if let Some(h) = &mut *lock(&self.held) {
            h.aside = true;
        }
    }

    // the Bluetooth side

    /// The bond of this phone, looked up again when the pairing changed.
    fn linked<R>(&self, f: impl FnOnce(&Arc<dyn Hands>, &Arc<dyn Messages>) -> R) -> Option<R> {
        let bond = self.host.link(&self.udid).filter(|l| l.verified).map(|l| l.bond);
        // the same phone paired anew keeps its bond's id
        let pairings = bond.as_deref().map_or(0, |b| self.host.pairings(b));
        let mut l = lock(&self.link);
        let mut anew = false;
        if l.as_ref().map(|l| &l.0) != bond.as_ref() {
            anew = true;
            if let Some((_, h, ..)) = l.take() {
                h.release_all();
            }
            *l = bond.and_then(|b| Some((b.clone(), self.host.hands(&b)?, self.host.inbox(&b), pairings)));
        }
        if let Some(l) = l.as_mut().filter(|l| l.3 != pairings) {
            (l.2, l.3) = (self.host.inbox(&l.0), pairings);
            anew = true;
        }
        // another inbox knows no app by name, and the list that is held isn't read again for a while
        if anew
            && let (Some(l), Some(v)) = (l.as_ref(), lock(&self.listed).as_ref())
        {
            self.host.know_apps(&l.0, v.iter().map(|a| (a.bundle_id.clone(), a.name.clone())).collect());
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

    /// A blocked app is in front of a recording. No name: the user may have opened it.
    pub(crate) fn blocked_app_came(self: &Arc<Self>) {
        let from = self.app_sure.load(SeqCst).min(before_the_log(self.unbarred.load(SeqCst)));
        let u = self.clone();
        let _ = std::thread::Builder::new().name("cut".into()).spawn(move || u.cut_recording(from, "An app came to the front that is blocked on this PC. It is cut from before that"));
    }

    /// A step of ours has just brought up Spotlight or the app switcher, which it wasn't known for. Whoever noticed goes on at once, as
    /// closing the file may take a moment.
    pub(crate) fn led_out(&self) {
        if self.eyes.recording().is_none() {
            return;
        }
        self.home_ended.store(true, SeqCst);
        let from = self.app_sure.load(SeqCst);
        if let Some(u) = self.me.get().and_then(|w| w.upgrade()) {
            let _ = std::thread::Builder::new().name("cut".into()).spawn(move || u.cut_recording(from, crate::lookout::LED_OUT));
        }
    }

    /// How far a recording is surely fine: no input of ours led out of the app, and the phone's log, which is late, has named no
    /// blocked one. The recorder keeps what came later in memory. A phone without that log is recorded as well: then only what
    /// a look would refuse is known.
    pub(crate) fn fine_until(&self) -> u64 {
        // also while something private shows: what came right before that is as unsure as ever
        let app = if self.cfg.past_home() && lock(&self.app).is_none() { u64::MAX } else { self.app_sure.load(SeqCst) };
        if !self.cfg.blocked.in_force() {
            return app;
        }
        let asked = self.unbarred.load(SeqCst);
        app.min(if self.front.is_open() { before_the_log(asked) } else { asked })
    }

    /// Whether the phone's log is read whenever somebody controls the phone, and while it is recorded.
    pub(crate) fn wants_log(&self) -> bool {
        self.cfg.front_log || self.cfg.blocked.in_force()
    }

    /// Before `record_stop` takes the file: nobody may have looked yet what the last input led to, and the phone's log tells of a
    /// blocked app only later. Waits until it is known for all that came up to `at`, or cuts.
    pub(crate) fn judge_recording(&self, at: u64) {
        let end = Instant::now() + JUDGED;
        while self.eyes.recording().is_some() && self.may_record() && self.fine_until() < at {
            if Instant::now() > end {
                self.cut_recording(self.fine_until(), "It couldn't be told what came last");
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The display went off, the phone was locked, or nobody can tell. Runs on whatever thread noticed it.
    pub(crate) fn phone_went_off(self: &Arc<Self>, until: u64) {
        self.let_go();
        self.forget_what_was_seen();
        self.brings_no_more();
        *lock(&self.app) = None;
        let u = self.clone();
        // closing the file may take a moment
        let _ = std::thread::Builder::new().name("cut".into()).spawn(move || {
            u.cut_recording(until.min(u.fine_until()), WENT_OFF);
        });
    }

    /// Ends a recording that nobody will, as its client has left, and takes in one that ended by itself.
    pub fn end_recording(&self, gone: Option<u64>) {
        let _e = lock(&self.ends);
        let of = {
            let mut r = lock(&self.record);
            let left = r.as_ref().is_some_and(|r| gone == Some(r.client));
            if !left && (r.is_none() || self.eyes.recording().is_some()) {
                return;
            }
            r.take()
        };
        self.keep_recording(of, "The client that started it has left", self.fine_until());
    }

    /// `why` unless it ended by itself.
    pub fn stop_recording(&self, why: &str) {
        let _e = lock(&self.ends);
        let of = lock(&self.record).take();
        self.keep_recording(of, why, self.fine_until());
    }

    /// The time it was given is over, and the last moment is judged as for `record_stop`.
    pub(crate) fn time_is_up(self: &Arc<Self>, seconds: u32) {
        let (u, at) = (self.clone(), self.ends_at.load(SeqCst));
        let run = move || {
            u.judge_recording(at);
            let _e = lock(&u.ends);
            // cut meanwhile, or the next one
            if u.eyes.recording().is_none() || u.ends_at.load(SeqCst) != at {
                return;
            }
            let of = lock(&u.record).take();
            u.keep_recording(of, &format!("It had run for {seconds} s, its limit"), at);
        };
        let _ = std::thread::Builder::new().name("time-is-up".into()).spawn(run);
    }

    /// `until`: what came after that isn't kept.
    fn keep_recording(&self, of: Option<Recording>, why: &str, until: u64) {
        // Nobody waits here until the last seconds are judged, so without a word on them they go. One that a full disk or its
        // size has ended is closed already, and a cut would delete all of it
        let now = capture::qpc::qpc().min(self.ends_at.load(SeqCst));
        let until = until.min(now);
        let lost = now.saturating_sub(until) as f64 / capture::qpc::us_to_ticks(1e6) as f64;
        let ended = if self.eyes.recording().is_some() { self.eyes.record_end_before(until) } else { self.eyes.record_end() };
        let what = match ended {
            Ok(mut done) => {
                let why = done.ended.get_or_insert_with(|| if lost < 0.1 { why.into() } else { format!("{why}. The last {lost:.1} s are left out, as it wasn't known yet whether they show something private") });
                tracing::info!("a recording was ended after {:.0} s: {why}", done.seconds);
                Ok(done)
            }
            Err(e) if e.code == Code::BadRequest => {
                // `cut_recording` is closing it, and has to know whose it is
                if let Some(of) = of {
                    lock(&self.record).get_or_insert(of);
                }
                return;
            }
            Err(e) => {
                tracing::warn!("a recording was lost: {}", e.detail);
                Err(e)
            }
        };
        *lock(&self.recorded) = Some(Ended { news: false, of, what });
    }

    /// Ends a recording at once and takes out what came from shortly before `from` on, a QPC, however long ago that is and
    /// whatever is on the disk already. For a phone that was locked or went dark: `from` is when it was last known to be on.
    /// From any thread; waits for no batch. Does nothing without a recording.
    pub fn cut_recording(&self, from: u64, why: &'static str) {
        // Whatever ends it, the phone's log may not have told yet of a blocked app that showed right before. And it may have shown a
        // little before that, as with every private screen
        let from = from.min(self.fine_until()).saturating_sub(capture::qpc::us_to_ticks(400_000.0) as u64);
        let ran = self.eyes.recording();
        let end = match self.eyes.record_end_before(from) {
            Err(e) if e.code == Code::BadRequest => return,
            Ok(done) => {
                let gone = ran.map_or(0.0, |r| r - done.seconds);
                let ended = if gone < 0.1 { why.into() } else { format!("{why}. It had run for {:.1} s, and the last {gone:.1} s are not in the file", done.seconds + gone) };
                Ok(Recorded { ended: Some(ended), ..done })
            }
            Err(e) => Err(Error::new(e.code, format!("{why}. No recording is left: {}", e.detail))),
        };
        tracing::info!("a recording was cut: {why}");
        let _e = lock(&self.ends);
        let of = lock(&self.record).take();
        *lock(&self.recorded) = Some(Ended { news: false, of, what: end });
    }

    /// The next input can bring up Spotlight or the app switcher.
    pub fn hide(&self) {
        self.masked.store(true, SeqCst);
        self.private.store(true, Relaxed);
    }

    /// The same where the agent asked for that screen, and may see it. A recording may not.
    pub fn mask(&self) {
        self.masked.store(true, SeqCst);
    }

    /// The Home Screen is proven to show, though what comes next may still be private.
    pub fn unmask(&self) {
        self.masked.store(false, SeqCst);
    }

    pub fn masked(&self) -> bool {
        self.masked.load(SeqCst)
    }

    /// The newest time in which something private may have shown. The recorder asks for every picture.
    pub fn last_private(&self) -> Option<Private> {
        Curtain::newest(&[&self.masked, &self.private, &self.switcher, &self.spotlight])
    }

    pub fn may_record(&self) -> bool {
        self.last_private().is_none_or(|p| p.until.is_some())
    }

    /// How many private times there were, for who has to know that none came in between.
    pub fn privates(&self) -> u64 {
        self.last_private().map_or(0, |p| p.count)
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
        // no service to ask is taken for upright, as before a first cable. One that can't tell is not
        let turned = self.usb().is_ok_and(|d| d.orientation().map_or(true, |q| q % 2 == 1));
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

    /// The same for a thread of its own.
    pub(crate) fn reachable(&self) -> Option<Arc<dyn Device>> {
        self.usb().is_ok().then(|| self.device.clone())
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
        if self.cfg.blocked.in_force() {
            self.cfg.blocked.saw(v.iter().map(|a| (a.bundle_id.as_str(), a.name.as_str())));
        }
        if let Some((bond, ..)) = lock(&self.link).as_ref() {
            self.host.know_apps(bond, v.iter().map(|a| (a.bundle_id.clone(), a.name.clone())).collect());
        }
        *a = Some((Instant::now(), v.clone()));
        *lock(&self.listed) = Some(v.clone());
        Ok(v)
    }

    /// The list of apps as far as it is known at all. None: it was never read, and what is blocked can't be told.
    pub fn listed(&self) -> Option<Vec<AppInfo>> {
        self.apps().ok().or_else(|| lock(&self.listed).clone())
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
            Some(m) => Error::new(Code::CaptureLost, format!("The phone's screen can't be captured: {}", m.what)).user(m.step),
            None => or,
        }
    }

    /// The picture of this moment, starting capture when it is off and waiting while the pictures are behind.
    pub fn picture(&self, cancelled: &dyn Fn() -> bool) -> Result<Frame> {
        self.renew_stalled_picture()?;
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

    /// Before a call that only looks: a page that the last tap may have opened gets the rest of its time, and stands still then.
    /// Waits only once, and not at all when nothing was left open.
    pub fn let_it_come(&self, cancelled: &dyn Fn() -> bool) {
        let Some(c) = lock(&self.coming).take() else { return };
        let (way, pace) = (*lock(&self.way), &self.cfg.pace);
        let came = |f: &Frame| {
            let p = f.planes();
            let pt = vision::point_scale(p.width, p.height);
            let elsewhere = |r: &Rect| r.w.max(r.h) >= 40.0 * pt && !crate::motion::touched(r, c.at, pt) && !crate::motion::in_row(r, c.at, pt);
            crate::motion::changes(Thumb::of(&*c.base), &**f, &way).is_none_or(|v| v.iter().any(elsewhere))
        };
        let (mut last, mut since, mut moved) = (c.base.clone(), None::<Instant>, Instant::now());
        while !cancelled() && self.eyes.state() == VideoState::Live {
            let now = Instant::now();
            match since {
                None if now >= c.until => return,
                // no picture for a while only means rest when none is on its way
                Some(_) if now - moved >= pace.still * 2 && self.eyes.latest().is_some_and(|f| f.id() == last.id()) => {
                    return;
                }
                // it never comes to rest, and by now anything may show
                Some(t) if now - t >= pace.settle_most => return,
                _ => {}
            }
            let Some(f) = self.eyes.newer(last.id(), pace.still) else { continue };
            if !crate::motion::at_rest(&*last, &*f, &way) {
                moved = Instant::now();
            }
            if since.is_none() && came(&f) {
                (since, moved) = (Some(Instant::now()), Instant::now());
            }
            last = f;
        }
    }

    /// The same for a touch, asked every time: how much of the picture changed tells nothing about turning. A page can look
    /// alike, and the picture of the turned one can still be on its way.
    pub fn ask_turn(&self, f: &Frame) -> Result<()> {
        let p = f.planes();
        let Some(d) = self.usb().ok().filter(|_| p.width <= p.height) else {
            self.lying(f);
            return Ok(());
        };
        let q = d.orientation()? % 4;
        // in the same order as above
        let mut of = lock(&self.turn_of);
        self.lies.store(if q % 2 == 1 { q } else { 0 }, Relaxed);
        *of = Some(f.clone());
        Ok(())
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

    /// A picture to keep, with what it was taken on.
    pub fn photo(&self, f: &Frame) -> Result<Photo> {
        let mut p = Photo::of(&f.planes())?;
        let [y, mo, d, h, mi, s] = winbase::local_now();
        p.facts.push((TIME.into(), format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}")));
        if let Some(i) = self.known_facts() {
            let all = [("Model", Some(i.model)), ("iOS", Some(i.ios)), ("Language", i.language)];
            p.facts.extend(all.into_iter().filter_map(|(k, v)| Some((k.to_owned(), v.filter(|v| !v.is_empty())?))));
        }
        Ok(p)
    }

    /// Whether the phone itself says it is locked. None: it can't be asked.
    pub fn says_locked(&self, old: Duration) -> Option<bool> {
        match self.facts(old) {
            Err(e) if e.code == Code::PhoneLocked => Some(true),
            f => f.ok()?.locked,
        }
    }

    /// It doesn't say whether it is locked. Never told as "locked": the user would go and unlock an open phone.
    pub fn no_word(&self) -> Error {
        const SO: &str = "so nothing more was sent and nothing of its screen is shown";
        // no entry at all is another matter: it leaves USB for a second when capture starts
        if self.host.scan().iter().any(|s| s.udid == self.udid && s.wireless && !s.cable && !s.services) {
            let e = Error::new(Code::LockUnknown, format!("This iPhone is connected over Wi-Fi only, and there it doesn't tell this PC whether it is locked, {SO}"));
            // that doesn't change by itself
            return Error { retryable: false, ..e }.user("Plug the iPhone into this PC with a data cable, and tap Trust if it asks");
        }
        Error::new(Code::LockUnknown, format!("The iPhone doesn't answer yet whether it is locked, {SO}. That is usual for a moment after it was connected: try again. If it stays, `diagnose` says more"))
    }

    /// Nothing of the screen may be read or kept now, as far as is known without asking the phone.
    pub fn veiled(&self) -> bool {
        self.awake.is_off() || self.switcher.load(SeqCst)
    }

    /// Asked by a look that doesn't belong to the running batch, which may be passing through a private screen.
    pub fn may_show(&self) -> Result<()> {
        self.may_look()?;
        self.not_passing()
    }

    /// Asked before any picture, text or recording leaves.
    pub fn may_look(&self) -> Result<()> {
        self.no_switcher()?;
        self.is_open()
    }

    /// `may_show` for the live page, which asks for the lock in its own way.
    pub(crate) fn may_show_unlocked(&self) -> Result<()> {
        self.no_switcher()?;
        self.not_passing()
    }

    pub(crate) fn no_switcher(&self) -> Result<()> {
        if self.switcher.load(SeqCst) {
            return Err(Error::new(Code::ProtectedScreen, "The app switcher may be open. It shows the user's other apps, so no picture or text of it is given: send `home`"));
        }
        Ok(())
    }

    fn not_passing(&self) -> Result<()> {
        if self.private.load(Relaxed) {
            return Err(Error::new(Code::ProtectedScreen, "An action is passing through a screen with private things on it. Look again when it is done"));
        }
        Ok(())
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

/// So long `record_stop` waits for a word on the last pictures: 2.9 s for the log, and the looks at it.
const JUDGED: Duration = Duration::from_secs(5);

/// A line of the phone's log comes 0.8 to 2.3 s after the change that it tells of: what it says at `at` can have been so before.
fn before_the_log(at: u64) -> u64 {
    at.saturating_sub(capture::qpc::us_to_ticks(2_900_000.0) as u64)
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
