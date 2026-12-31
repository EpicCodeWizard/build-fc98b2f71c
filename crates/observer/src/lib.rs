//! Everything between the pipe and one iPhone: which phones there are and what each still needs, who controls one,
//! and running a batch on it. Works against the `phone` traits and [`Host`]; `real` wires both to Windows.

mod address;
mod approval;
mod align;
pub mod awake;
mod banner;
pub mod blocked;
mod clients;
mod compare;
mod covers;
mod debug;
mod delta;
mod diagnose;
pub mod ending;
pub mod entries;
mod exec;
mod front;
mod guarded;
mod hold;
mod host;
mod join;
mod jobs;
mod lastphone;
mod lookout;
pub mod knowledge;
mod logbook;
mod memory;
mod motion;
mod onair;
mod once;
#[cfg(test)]
mod page;
mod paging;
mod pass;
mod pick;
mod plan;
mod question;
mod reading;
mod real;
mod screen;
mod searching;
mod services;
mod setup;
mod saved;
mod shots;
mod show;
mod stall;
mod switches;
mod task;
mod trace;
mod unit;
mod user;
mod wireless;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::{Relaxed, SeqCst}};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

pub use real::{whose_file, Windows, give_switches_back, jobs_file};
pub use switches::{give_all_back, within};

/// What phones see this PC as, which needn't be Windows' name for it.
pub fn bluetooth_name() -> Option<String> {
    bt::com::on_mta_thread(bt::adapter::local_name).flatten()
}

pub use host::{Bond, Heat, Host, Link, Kept, Missing, Radio, Seen, Shows, Trusting, Wireless};
use ending::Step;
use memory::{Memory, Sight};
use pipe::{Answer, Client, News, Status, Watch};
use proto::approve::{Place, Settled};
use proto::wire::{Asks, Call};
use proto::*;
use trace::Trace;
use unit::Unit;

/// How long the executor waits for the phone's screen. Guesses to be tuned on phones, except where noted.
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    /// A screen that held still this long is settled: 3 pictures at 60 a second (PRD 10.1).
    pub still: Duration,
    /// A picture this old with no newer one counts as two in a row.
    pub two_frames: Duration,
    /// When nothing changes after an input, apart from what lights up under the finger. iOS may start a transition only
    /// after such a pause (seen on one phone).
    pub no_reaction: Duration,
    /// The longest wait for a screen to settle (PRD 10.1).
    pub settle_most: Duration,
    /// Black for longer than a transition is a protected screen.
    pub black: Duration,
    /// For the screen to answer Home, Spotlight and the like before another way is tried. Only a key that does nothing takes
    /// this long. Measured on a fast phone: half the answers within 0.44 s, 95% within 0.92 s.
    pub system: Duration,
    /// For the phone to listen again after our services were published anew. It took about 1 s on one phone.
    pub reconnect: Duration,
    /// After that, for iOS to take the mice of a connection on which the wheel never worked yet.
    pub adopt: Duration,
    /// For the phone to be back, pointer and all, after a new connection for a turned app. Seen: 8 to 10 s with waits of our own in it.
    pub turn: Duration,
    /// For the other phones to be free before Bluetooth is connected again, which interrupts them.
    pub others: Duration,
    /// An app that opens shows nothing new for a moment between Spotlight and its own screen.
    pub launch: Duration,
    /// How long a label may take to show up before a line that merely has its words will do.
    pub better: Duration,
    /// An answer from Spotlight.
    pub spotlight: Duration,
    /// For a picture that shows our pointer after it was moved. Over 961 moves on a phone, with the PC at up to 100% load, the
    /// newest picture was there 159 ms after the move had ended at the latest: this is six times that.
    pub proof: Duration,
    /// After a tap that changed nothing but its own place: until then the next call still waits for its page.
    pub late: Duration,
    /// After AssistiveTouch was switched on and the pointer moved, before anything is clicked. Seen on one phone: the first
    /// click came twice, once as a plain mouse and once as a finger that jumped there. With 0.5 s 9 of 9 came once.
    pub switched: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        let ms = Duration::from_millis;
        Pace { still: ms(50), two_frames: ms(34), no_reaction: ms(350), settle_most: ms(2000), black: ms(700), system: ms(2000), reconnect: ms(8000), adopt: ms(8000), turn: ms(20_000), others: ms(20_000), launch: ms(150), better: ms(1000), spotlight: ms(2500), proof: ms(1000), late: ms(3000), switched: ms(500) }
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    /// A lease lapses after this long without use.
    pub lease: Duration,
    /// A phone in use that got no input for this long gets a small movement of the pointer, so that it doesn't lock.
    pub nudge: Duration,
    /// An agent that made no call for this long has handed its phone back.
    pub forgotten: Duration,
    /// How long `setup next` waits for the user.
    pub setup_wait: Duration,
    /// Waiting for the first picture of a capture that just started.
    pub first_picture: Duration,
    /// Longest edge of images for the agent.
    pub long_edge: u32,
    pub quality: u8,
    /// Encode and read each settled screen before anybody asks.
    pub early: bool,
    pub pace: Pace,
    /// The longest one call may take. None: by the client, see `budget`.
    pub call: Option<Duration>,
    /// Where the names of running copies and installs are kept, for when this process ends in the middle of one.
    pub jobs: Option<PathBuf>,
    /// Where it is kept which phone each program uses, for when this process ends and starts anew under them.
    pub whose: Option<PathBuf>,
    /// The activity log. None: in memory only.
    pub activity: Option<PathBuf>,
    /// Letting go of everything takes less than this, even when parts of it hang.
    pub ending: Duration,
    /// Send nothing to a phone that shows iOS's Trust question. `IPHONE_MCP_TRUST_GUARD=0` turns it off.
    pub trust_guard: bool,
    /// Renew the USB connection once when that question shows as capture starts, although the phone trusts this PC.
    /// `IPHONE_MCP_TRUST_RECONNECT=0` turns it off.
    pub trust_reconnect: bool,
    /// For tests only: whether which app is in front is read from the phone's log while no list of blocked apps is in use.
    /// The program's is always true, and there is no switch for it.
    pub front_log: bool,
    /// `home`, `open_app` and links go on during a recording, which then stands still for as long as they need. Off, and told
    /// to nobody, until recordings have been looked through for every way to a private screen.
    pub record_past_home: bool,
    /// The apps the AI gets nothing of. While it is in force, the phone's log is read for which app is in front.
    pub blocked: blocked::Blocked,
    /// What agents noted about apps.
    pub notes: knowledge::Notes,
    /// How long the user's yes for a blocked app holds.
    pub grant: Duration,
    /// Look for entries of AI apps that still start the version from before. Not in a test, whose PC may have some.
    pub entries: bool,
    /// How long the user has for a yes. None: the usual time.
    pub answer_within: Option<Duration>,
    /// The PC is a touch screen too, which iOS takes only with Zoom on: `setup` asks for that switch. Off until it was
    /// proven on a phone.
    pub touch: bool,
}

impl Config {
    /// Only in a debug build, which is what the tests are: nobody can turn it on in one that is given to users.
    pub(crate) fn past_home(&self) -> bool {
        cfg!(debug_assertions) && self.record_past_home
    }
}

impl Default for Config {
    fn default() -> Self {
        let on = |name: &str| std::env::var(name).map_or(true, |v| v.trim() != "0");
        Config {
            blocked: blocked::Blocked::ours(),
            notes: knowledge::Notes::ours(),
            grant: Duration::from_secs(30 * 60),
            answer_within: None,
            entries: true,
            front_log: true,
            touch: false,
            trust_guard: on("IPHONE_MCP_TRUST_GUARD"),
            trust_reconnect: on("IPHONE_MCP_TRUST_RECONNECT"),
            record_past_home: false,
            ending: ending::WITHIN,
            lease: Duration::from_secs(60),
            nudge: Duration::from_secs(20),
            forgotten: Duration::from_secs(15 * 60),
            jobs: None,
            whose: None,
            activity: None,
            call: std::env::var("IPHONE_MCP_CALL_SECONDS").ok().and_then(|v| v.trim().parse().ok()).filter(|s| (5..=3600).contains(s)).map(Duration::from_secs),
            setup_wait: Duration::from_secs(25),
            first_picture: Duration::from_secs(8),
            long_edge: vision::DEFAULT_LONG_EDGE,
            quality: vision::DEFAULT_QUALITY,
            early: true,
            pace: Pace::default(),
        }
    }
}

/// A panic elsewhere must not take the phone's release path with it.
pub(crate) fn lock<T: ?Sized>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

const FIRST_LOOK: Duration = Duration::from_secs(3);
/// A re-enumeration took 1.3 s on one phone.
pub(crate) const BACK: Duration = Duration::from_secs(4);

/// What a call can use besides its arguments.
pub(crate) struct Ask<'a> {
    pub client: &'a Client,
    pub progress: &'a dyn Fn(f64, f64, String),
    pub cancelled: &'a dyn Fn() -> bool,
    pub at: Instant,
    /// When its answer has to be on its way.
    pub until: Instant,
    /// Whether the program behind it can show the user a question, and the way to it.
    pub asks: Asks,
    pub show: &'a dyn Fn(News),
}

/// Clients give up on a call after a time of their own, and then nobody learns what was done: some after 60 s, whatever
/// progress they hear of. Claude Code waits, and moves a call to the background after 120 s.
fn budget(client: &str) -> Duration {
    Duration::from_secs(if client.to_ascii_lowercase().starts_with("claude-code") { 110 } else { 50 })
}

struct Core {
    host: Arc<dyn Host>,
    cfg: Config,
    units: Mutex<HashMap<String, Arc<Unit>>>,
    clients: Mutex<HashMap<u64, Memory>>,
    here: Arc<clients::Here>,
    paused: Arc<AtomicBool>,
    /// Somebody looks at the live page.
    watched: AtomicBool,
    retired: Arc<AtomicBool>,
    /// Told to stop: nothing more goes to a phone.
    stopping: Arc<AtomicBool>,
    /// The step that runs is the last one.
    finishing: AtomicBool,
    /// Bluetooth is one for all phones.
    on_air: Arc<onair::OnAir>,
    /// The phones that the user paused alone, by id or name.
    paused_ones: Mutex<Vec<String>>,
    trace: Arc<Trace>,
    /// What waits for the user's yes.
    approvals: Arc<approval::Approvals>,
    /// The batches of the last ten minutes.
    runs: exec::resume::Runs,
    jobs: Arc<jobs::Jobs>,
    whose: lastphone::Whose,
    /// What the user said about a blocked app: to which client, for which bundle ID, until when it holds, and yes or no.
    grants: Mutex<Vec<guarded::Grant>>,
    /// The codes whose digits a client asked for, by a hash, and the user's answer.
    codes_asked: Mutex<Vec<(u64, u64, bool)>>,
    /// Wakes the housekeeper when a lease starts.
    tick: (Mutex<bool>, Condvar),
    /// Every phone's status line, refreshed by the housekeeper.
    status: Mutex<Vec<PhoneInfo>>,
    log: Arc<view::Log>,
    typed: logbook::Typed,
    /// The phone that the live page shows, and how far it is with that.
    page: Mutex<show::Page>,
    /// The same for the page that has control.
    yours: Mutex<show::Page>,
    own: user::Own,
}

pub struct Observer(Arc<Core>);

impl Observer {
    /// For tests: how often a step found another phone busy and waited on, every 20 ms.
    #[doc(hidden)]
    pub fn waits_for_others(&self) -> u64 {
        self.0.on_air.waits.load(Relaxed)
    }

    /// Returns at once: slow parts of the host start on their own.
    pub fn new(host: Arc<dyn Host>, cfg: Config) -> Observer {
        let log = view::Log::open(cfg.activity.clone());
        let approvals = Arc::new(approval::Approvals::new(cfg.answer_within));
        let here = Arc::<clients::Here>::default();
        let whose = lastphone::Whose::new(cfg.whose.clone());
        let mut jobs = jobs::Jobs::new(cfg.jobs.clone());
        jobs.here = here.clone();
        let mut runs = exec::resume::Runs::default();
        runs.here = here.clone();
        let core = Arc::new(Core {
            host,
            cfg,
            units: Mutex::default(),
            clients: Mutex::default(),
            here,
            paused: Arc::default(),
            watched: AtomicBool::new(false),
            retired: Arc::default(),
            stopping: Arc::default(),
            finishing: AtomicBool::new(false),
            on_air: Arc::default(),
            paused_ones: Mutex::default(),
            trace: Arc::default(),
            approvals,
            runs,
            jobs: Arc::new(jobs),
            whose,
            grants: Mutex::default(),
            codes_asked: Mutex::default(),
            tick: Default::default(),
            status: Mutex::default(),
            log,
            typed: Default::default(),
            page: Mutex::default(),
            yours: Mutex::default(),
            own: Default::default(),
        });
        let weak = Arc::downgrade(&core);
        let _ = std::thread::Builder::new().name("housekeeper".into()).spawn(move || housekeeper(weak));
        Observer(core)
    }

    /// For what runs in this process and shows the user the questions itself, such as the local page. It has to be sure that
    /// a person answered. Everybody else comes through the pipe.
    pub fn questions(&self) -> Watch {
        self.0.approvals.watch()
    }

    /// The user's answer from there. Err: why it changed nothing.
    pub fn answer_here(&self, id: u64, yes: bool, place: Place) -> std::result::Result<Settled, String> {
        self.0.approvals.answer(None, id, yes, place)
    }
}

impl Drop for Observer {
    fn drop(&mut self) {
        // the housekeeper holds no phone, but may be asleep
        self.0.poke();
        lock(&self.0.units).values().for_each(|u| {
            u.let_go();
            u.end_lease();
        });
    }
}

/// Lets leases lapse, keeps leased phones awake, and refreshes the status.
fn housekeeper(core: Weak<Core>) {
    let mut fresh = Instant::now();
    loop {
        let Some(c) = core.upgrade() else { return };
        if c.retired.load(Relaxed) {
            return;
        }
        let units: Vec<_> = lock(&c.units).values().cloned().collect();
        units.iter().for_each(|u| {
            let _ = pipe::guarded(|| u.end_recording(None));
            let _ = pipe::guarded(|| u.note_connect());
            let _ = pipe::guarded(|| c.not_on_video(u));
        });
        let due = units.iter().filter_map(|u| pipe::guarded(|| u.tend(c.approvals.waits(&u.udid), &|client| c.barred(client, u))).flatten()).min();
        if fresh <= Instant::now() {
            if let Some(s) = pipe::guarded(|| c.infos()) {
                *lock(&c.status) = s;
            }
            // a phone that was paused by its name can only be told once it has said it
            let ones = lock(&c.paused_ones).clone();
            if !ones.is_empty() {
                let _ = pipe::guarded(|| c.pause_only(&ones));
            }
            fresh = Instant::now() + Duration::from_secs(2);
        }
        drop(units);
        // how an app is turned when Bluetooth connects has to be asked at once
        let next = due.unwrap_or(fresh).min(fresh).min(Instant::now() + Duration::from_millis(250));
        let mut g = lock(&c.tick.0);
        if !*g {
            let wait = next.saturating_duration_since(Instant::now()).max(Duration::from_millis(2));
            // this keeps the observer alive for the wait, at most 2 s
            g = c.tick.1.wait_timeout(g, wait).unwrap_or_else(|e| e.into_inner()).0;
        }
        *g = false;
    }
}

impl Core {
    fn poke(&self) {
        *lock(&self.tick.0) = true;
        self.tick.1.notify_all();
    }

    fn memory<R>(&self, client: u64, f: impl FnOnce(&mut Memory) -> R) -> R {
        f(lock(&self.clients).entry(client).or_default())
    }

    fn sight<R>(&self, client: u64, udid: &str, f: impl FnOnce(&mut Sight) -> R) -> R {
        self.memory(client, |m| f(m.sights.entry(udid.into()).or_default()))
    }

    fn unit(&self, udid: &str) -> Arc<Unit> {
        if let Some(u) = lock(&self.units).get(udid) {
            return u.clone();
        }
        let u = Arc::new(Unit::new(udid, self.host.clone(), self.cfg.clone()));
        let _ = u.me.set(Arc::downgrade(&u));
        let (off, there, past) = (Arc::downgrade(&u), Arc::downgrade(&u), Arc::downgrade(&u));
        u.awake.wire(
            Box::new(move |until| {
                if let Some(u) = off.upgrade() {
                    u.phone_went_off(until);
                }
            }),
            Box::new(move || there.upgrade().and_then(|u| u.reachable())),
            Box::new(move |f, before| past.upgrade().is_some_and(|u| u.past_the_lock_screen(f, before))),
        );
        let _ = u.halt.set([self.paused.clone(), self.stopping.clone(), self.retired.clone()]);
        let _ = u.on_air.set(self.on_air.clone());
        u.paused_alone.store(self.is_among(&u, &lock(&self.paused_ones).clone()), Relaxed);
        lock(&self.units).entry(udid.into()).or_insert(u).clone()
    }

    fn infos(&self) -> Vec<PhoneInfo> {
        let seen = self.host.scan();
        let away = self.host.known().into_iter().filter(|k| seen.iter().all(|s| s.udid != *k));
        let ids: Vec<_> = seen.iter().map(|s| s.udid.clone()).chain(away).collect();
        ids.iter().map(|id| self.stand(&self.unit(id), &seen).info).collect()
    }

    /// The name of an iPhone, with its model and the end of its id if another one here is called the same.
    pub(crate) fn told_apart(&self, udid: &str, name: &str) -> String {
        let units: Vec<_> = lock(&self.units).values().cloned().collect();
        if !units.iter().any(|o| o.udid != udid && o.called().eq_ignore_ascii_case(name)) {
            return name.into();
        }
        let model = units.iter().find(|o| o.udid == udid).and_then(|u| u.known_facts()).map(|f| f.model);
        format!("{name} ({})", short(udid, model))
    }

    /// What it used before this process began.
    fn recall(&self, c: &Client) {
        if self.memory(c.id, |m| m.who.is_some()) {
            return;
        }
        let was = self.whose.of(c);
        self.memory(c.id, |m| {
            m.who = Some(c.clone());
            if let Some((last, selected)) = was {
                (m.last, m.selected) = (last, selected);
            }
        });
    }

    /// Before anything is done there: this process can end in the middle of it.
    pub(crate) fn keep_whose(&self, client: u64) {
        let (who, last, selected) = self.memory(client, |m| (m.who.clone(), m.last.clone(), m.selected.clone()));
        if let Some(c) = who {
            self.whose.note(&c, last, selected);
        }
    }

    /// The phone a call is about: the one named, the one selected, or the only one there is.
    fn choose(&self, client: u64, named: Option<&str>) -> Result<Arc<Unit>> {
        let all = self.infos();
        let before = self.memory(client, |m| m.last.clone());
        let u = self.pick(client, named, &all)?;
        // what it knows, planned and was allowed is about the phone it used until now
        if let Some(old) = before.filter(|b| *b != u.udid && named.is_none() && self.memory(client, |m| m.selected.is_none())) {
            let name = |id: &str| all.iter().find(|p| p.id == id).map(|p| p.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| id.into());
            let detail = format!("Nothing was done: the iPhone used until now, {}, can't be used at the moment, and another one is connected. Ask the user which one is meant, and pass its id as `phone`", name(&old));
            return Err(Error::new(Code::BadRequest, detail).closest(vec![format!("{} ({})", u.udid, name(&u.udid))]));
        }
        self.memory(client, |m| m.last = Some(u.udid.clone()));
        self.keep_whose(client);
        // which one it was is said as soon as it could have been another
        MEANT.set(named_here(&all).then(|| u.udid.clone()));
        Ok(u)
    }

    fn pick(&self, client: u64, named: Option<&str>, all: &[PhoneInfo]) -> Result<Arc<Unit>> {
        let named = named.map(str::to_owned).or_else(|| self.memory(client, |m| m.selected.clone()));
        if let Some(n) = named {
            let hit = |p: &&PhoneInfo| p.id.eq_ignore_ascii_case(&n) || p.name.eq_ignore_ascii_case(&n);
            let hits: Vec<_> = all.iter().filter(hit).collect();
            return match hits[..] {
                [p] => Ok(self.unit(&p.id)),
                [] => Err(Error::new(Code::NoPhone, format!("No phone called '{n}'")).closest(all.iter().map(|p| p.id.clone()).collect())),
                _ => Err(Error::new(Code::BadRequest, format!("More than one phone is called '{n}': use its id")).closest(hits.iter().map(|p| p.id.clone()).collect())),
            };
        }
        // also when only one of them is ready: the user may mean the other
        let pick: Vec<_> = all.iter().filter(|p| p.state != PhoneState::Unplugged).collect();
        match pick[..] {
            [p] => Ok(self.unit(&p.id)),
            // its lock ended the mirroring: the user hears how to bring it back
            [] if all.len() == 1 && self.host.wireless().is_some_and(|w| w.running && w.locked) => Ok(self.unit(&all[0].id)),
            [] => Err(Error::new(Code::NoPhone, "No iPhone is connected").user("Connect the iPhone to this PC with a data cable and unlock it")),
            _ => Err(Error::new(Code::BadRequest, "More than one iPhone is connected, and none was named, so nothing was done: ask the user which, and pass its id as `phone`, or `select` it with `setup`").closest(pick.iter().map(|p| format!("{} ({})", p.id, p.name)).collect())),
        }
    }

    /// Refuses with what is missing, unless the phone's screen can be used now. Switches the USB driver when that
    /// needs nobody's yes.
    fn screen_ready(&self, u: &Arc<Unit>) -> Result<()> {
        let seen = self.host.scan();
        let s = self.stand(u, &seen);
        if s.info.state >= PhoneState::DriverReady {
            return Ok(());
        }
        if matches!(s.step, Some(setup::Step::Driver | setup::Step::AppleMode)) {
            if u.keep_apple.load(Relaxed) {
                return Err(Error::new(Code::WrongUsbMode, "The phone is in `apple` USB mode, so its screen is not available. Switch back with `device`, action `usb_mode`, mode `control`"));
            }
            if self.host.admin_ready() {
                return self.switch_mode(u, UsbMode::Control, false);
            }
        }
        Err(s.error())
    }

    /// The same for its screen and its input. The caller has the phone to itself.
    fn input_ready(&self, u: &Arc<Unit>) -> Result<Arc<dyn phone::Hands>> {
        if u.is_paused() {
            return Err(u.pause_said());
        }
        self.screen_ready(u)?;
        let hands = match u.hands() {
            Err(e) if e.code == Code::PhoneNotReady => return Err(self.stand(u, &self.host.scan()).error()),
            r => r?,
        };
        match self.heed_question(u, true, &|| u.is_paused()) {
            // the agent has to know, and what it planned was for another screen
            Ok(Some(done)) => Err(Error { retryable: true, ..Error::new(Code::PhoneNotReady, format!("{done}. Nothing of this batch was done: look at the screen, then send it again")) }),
            Ok(None) => Ok(hands),
            // no picture is for the caller to find out
            Err(e) if e.code == Code::PhoneNotReady => Err(e),
            Err(_) => Ok(hands),
        }
    }

    fn call(self: &Arc<Self>, ask: &Ask, call: Call) -> Result<Answer> {
        if self.retired.load(Relaxed) || self.stopping.load(Relaxed) || self.finishing.load(Relaxed) {
            return Err(Error::new(Code::ObserverUnavailable, "The observer is shutting down"));
        }
        // right after the start nobody has looked at USB yet
        self.host.first_look(FIRST_LOOK);
        let end = Instant::now() + BACK;
        while self.host.coming_back() && Instant::now() < end && !(ask.cancelled)() {
            self.host.changed(Duration::from_millis(50));
        }
        let id = ask.client.id;
        if let Some(what) = call.planned() {
            return Err(Error::not_built(&what));
        }
        let looks = matches!(call, Call::Batch(_) | Call::Screen(_));
        let lost = if looks { self.runs.cut_off(ask.client) } else { None };
        let mut answer = self.dispatch(ask, call, id)?;
        if looks && let Some(line) = self.untrue_bar(id) {
            say_first(&mut answer.body, line);
        }
        if let Some((line, run)) = lost {
            // first, so that it is read before anything is done
            say_first(&mut answer.body, line);
            exec::resume::Runs::told(&run);
        }
        Ok(answer)
    }

    /// Once per client, when the picture it gets has Apple's demo status bar.
    fn untrue_bar(&self, client: u64) -> Option<String> {
        let udid = self.memory(client, |m| m.last.clone())?;
        if !self.unit(&udid).demo.load(Relaxed) || self.memory(client, |m| std::mem::replace(&mut m.told_demo, true)) {
            return None;
        }
        Some("Demo status bar: the clock, battery and signal in the picture are not real. `device` with do `info` has the real time and charge".into())
    }

    fn dispatch(self: &Arc<Self>, ask: &Ask, call: Call, id: u64) -> Result<Answer> {
        if self.paused.load(Relaxed) && hold::held_back(&call) {
            return Err(paused());
        }
        if !lock(&self.paused_ones).is_empty() && hold::held_back(&call) {
            let u = match hold::named(&call) {
                // an old batch goes on where it was, which is looked at there
                None if matches!(&call, Call::Batch(a) if a.resume.is_some()) => None,
                n => self.choose(id, n).ok(),
            };
            let ones = lock(&self.paused_ones).clone();
            if let Some(u) = u.filter(|u| self.is_among(u, &ones)) {
                u.paused_alone.store(true, Relaxed);
                return Err(u.pause_said());
            }
        }
        match call {
            Call::Phones(a) => {
                if let Some(v) = a.default_view {
                    self.memory(id, |m| m.default_view = v);
                }
                // whether a phone is locked is worth asking again
                std::thread::scope(|s| {
                    for p in self.host.scan().into_iter().filter(|p| p.trusted == Some(true)) {
                        s.spawn(move || self.unit(&p.udid).facts(Duration::ZERO));
                    }
                });
                let phones = self.infos();
                let note = phones.is_empty().then_some("No iPhone is known. Call `setup` with action `next`");
                Answer::json(&serde_json::json!({ "phones": phones, "note": note }))
            }
            Call::Setup(a) => Answer::json(&self.setup(ask, a)?),
            Call::Batch(a) => self.batch(ask, a),
            Call::Screen(a) => self.screen(ask, a),
            Call::Apps { phone, cmd } => self.apps(ask, phone.as_deref(), cmd),
            Call::Notifications { phone, cmd } => self.notifications(ask, phone.as_deref(), cmd),
            Call::Device { cmd: DeviceCmd::LastBatch, .. } => Answer::json(&self.runs.last(ask.client)),
            Call::Device { cmd: DeviceCmd::Jobs, .. } => Answer::json(&self.jobs.list(ask.client)),
            Call::Device { phone, cmd } => self.device(ask, phone.as_deref(), cmd),
            Call::Logs { phone, cmd } => self.logs(ask, phone.as_deref(), cmd),
            Call::Files { phone, cmd } => self.files(ask, phone.as_deref(), cmd),
            Call::Record { phone, cmd } => self.record(ask, phone.as_deref(), cmd),
            Call::Media { .. } | Call::Scripts { .. } => Err(Error::not_built("This")),
            Call::Diagnose { phone } => Answer::json(&self.diagnose(ask, phone.as_deref())?),
            Call::CheckUp { phone } => Answer::json(&self.check_up(id, &phone)?),
        }
    }
}

pub(crate) fn paused() -> Error {
    Error::new(Code::ControlPaused, "The user paused control on this PC, and only they can end that: don't go on").user("To go on, run `iphone-mcp resume` in a terminal")
}

impl Core {
    /// One line, without waiting for anything.
    fn write_down(&self, client: &str, phone: Option<&Unit>, action: String, target: String, result: String, took: Duration) {
        let ms = took.as_millis() as u64;
        let phone = phone.filter(|_| named_here(&lock(&self.status))).map(|u| short(&u.udid, u.known_facts().map(|f| f.model))).unwrap_or_default();
        self.log.add(Activity { phone, at: view::activity::now().saturating_sub(ms), client: client.into(), action, target, result, ms });
    }

    /// What the user did.
    fn by_user(&self, what: &str) {
        self.write_down("you", None, what.into(), String::new(), "done".into(), Duration::ZERO);
    }
}

thread_local! {
    /// The phone that the call on this thread is about, while several are here.
    static MEANT: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// More than one iPhone is connected.
fn named_here(all: &[PhoneInfo]) -> bool {
    all.iter().filter(|p| p.state != PhoneState::Unplugged).count() > 1
}

/// For the log, which holds nothing personal: the model and the end of the id, never the name.
fn short(udid: &str, model: Option<String>) -> String {
    let tail: String = udid.chars().skip(udid.chars().count().saturating_sub(4)).collect();
    format!("{} ...{tail}", model.filter(|m| !m.is_empty()).unwrap_or_else(|| "iPhone".into()))
}

/// Says in an answer which phone it is about.
fn say_which(r: &mut Result<Answer>, name: &str) {
    match r {
        Ok(a) => {
            if let Some(o) = a.body.as_object_mut() {
                o.insert("on_phone".into(), name.into());
            }
        }
        Err(e) => e.detail = format!("{} (on '{name}')", e.detail.trim_end_matches('.')),
    }
}

/// A line of an answer that is read before the others.
fn say_first(body: &mut serde_json::Value, line: String) {
    match body.get_mut("notes").and_then(|n| n.as_array_mut()) {
        Some(n) => n.insert(0, line.into()),
        None => {
            let old = body["note"].as_str().map(|n| format!("{line}. {n}"));
            let key = if body.get("completed").is_some() { ("notes", serde_json::json!([line])) } else { ("note", old.unwrap_or(line).into()) };
            body[key.0] = key.1;
        }
    }
}

impl pipe::Service for Observer {
    fn call(&self, client: &Client, call: Call, progress: &dyn Fn(f64, f64, String), cancelled: &dyn Fn() -> bool) -> Result<Answer> {
        self.call_asking(client, call, Asks::No, &|_| (), progress, cancelled)
    }

    fn call_asking(&self, client: &Client, call: Call, asks: Asks, show: &dyn Fn(News), progress: &dyn Fn(f64, f64, String), cancelled: &dyn Fn() -> bool) -> Result<Answer> {
        self.0.here.came(client);
        self.0.recall(client);
        MEANT.set(None);
        let at = Instant::now();
        // the user may take the phone in the middle of it, also of one that only waits for something
        let cancelled: &dyn Fn() -> bool = &|| cancelled() || self.0.own.is_on();
        let ask = Ask { client, asks, show, progress, cancelled, at, until: at + self.0.cfg.call.unwrap_or_else(|| budget(&client.name)) };
        // a code that was asked for is what this call is about
        let asked = matches!(call, Call::Notifications { cmd: NotificationsCmd::Code { .. }, .. });
        let using = || {
            let units: Vec<_> = lock(&self.0.units).values().cloned().collect();
            units.iter().for_each(|u| u.awake.used_by(client.id, false));
        };
        using();
        // the steps of a batch have lines of their own, unless it comes to none
        let (steps, line) = (matches!(call, Call::Batch(_)), logbook::call(&call));
        let mut r = self.0.own.before(&call).and_then(|n| {
            let r = self.0.call(&ask, call);
            self.0.own.after(n, r)
        });
        // a long one counts from its end
        using();
        self.0.own.name_the_pause(&mut r);
        let meant = MEANT.take().map(|id| self.0.unit(&id));
        if let Some((action, target)) = line
            && !(steps && r.is_ok())
        {
            self.0.write_down(&client.name, meant.as_deref(), action, target, r.as_ref().map_or_else(logbook::failed, |_| "done".into()), at.elapsed());
        }
        if !asked {
            let units: Vec<_> = lock(&self.0.units).values().cloned().collect();
            units.iter().for_each(|u| u.code.clean(&mut r));
        }
        if let Some(u) = meant {
            say_which(&mut r, &self.0.told_apart(&u.udid, &u.called()));
        }
        r
    }

    fn watch(&self) -> Option<Watch> {
        Some(self.0.approvals.watch())
    }

    fn answer(&self, from: &Client, id: u64, yes: bool, place: Place) -> std::result::Result<Settled, String> {
        self.0.approvals.answer(Some(from), id, yes, place)
    }

    fn not_shown(&self, from: &Client, id: u64) {
        self.0.approvals.not_shown(from, id);
    }

    fn client_gone(&self, client: &Client) {
        self.0.approvals.client_gone(client.id);
        let units: Vec<_> = lock(&self.0.units).values().cloned().collect();
        units.iter().for_each(|u| {
            u.give_up(client.id);
            u.end_recording(Some(client.id));
        });
        lock(&self.0.clients).remove(&client.id);
        lock(&self.0.grants).retain(|g| g.client != client.id);
        lock(&self.0.codes_asked).retain(|c| c.0 != client.id);
        self.0.here.left(client.id);
    }

    fn retire(&self) {
        let first = !self.0.retired.swap(true, Relaxed);
        self.0.approvals.withdraw_all();
        let units: Vec<_> = lock(&self.0.units).values().cloned().collect();
        type Work = Box<dyn FnOnce() + Send>;
        let each = |f: fn(&Unit)| units.iter().cloned().map(|u| Box::new(move || f(&u)) as Work).collect();
        let mut steps = vec![
            Step::new("jobs", ending::INPUT, {
                let jobs = self.0.jobs.clone();
                move || jobs.cut()
            }),
            // whatever else hangs, no key or button stays down
            Step::each("input", ending::INPUT, each(Unit::let_go)).first(),
            Step::each("capture", ending::CAPTURE, each(|u| {
                u.keep_private();
                let _ = u.eyes.record_end();
                u.eyes.stop();
            })),
        ];
        if first {
            steps.extend(self.0.host.clone().shut_down());
        }
        let open = ending::run(steps, self.0.cfg.ending);
        if !open.is_empty() {
            tracing::error!("ending: not finished: {}", open.join(", "));
        }
        self.0.poke();
    }

    fn finishing(&self) {
        self.0.finishing.store(true, Relaxed);
        self.0.by_user("stop after this step");
    }

    fn stopping(&self) {
        self.0.stopping.store(true, Relaxed);
        self.0.approvals.withdraw_all();
        lock(&self.0.units).values().for_each(|u| u.let_go());
        self.0.by_user("stop");
    }

    fn paused(&self, on: bool) {
        let before = self.0.paused.swap(on, Relaxed);
        if on {
            lock(&self.0.units).values().for_each(|u| u.brings_no_more());
        }
        if on {
            self.0.approvals.withdraw_all();
            let units: Vec<_> = lock(&self.0.units).values().cloned().collect();
            units.iter().for_each(|u| u.let_go());
            // what the user does with the phone from here on is not for the video. What there is stays a whole file
            for u in units.into_iter().filter(|u| u.eyes.recording().is_some()) {
                let end = move || u.stop_recording(hold::ENDED);
                // closing the file may take a moment, and whoever paused waits for this
                let _ = std::thread::Builder::new().name("end-recording".into()).spawn(end);
            }
        }
        if !on {
            self.0.own.paused_so.store(false, SeqCst);
        }
        if before != on {
            self.0.by_user(if on { "pause" } else { "resume" });
        }
    }

    fn paused_phones(&self, phones: Vec<String>) {
        let before = lock(&self.0.paused_ones).clone();
        self.0.pause_only(&phones);
        if before != phones {
            self.0.by_user(if phones.len() < before.len() { "resume one iPhone" } else { "pause one iPhone" });
        }
    }

    fn paused_for_user(&self) {
        self.0.own.paused_so.store(true, SeqCst);
    }

    fn watch_activity(&self) -> Option<std::sync::mpsc::Receiver<Activity>> {
        Some(self.0.log.watch())
    }

    fn status(&self) -> Status {
        let mut phones = lock(&self.0.status).clone();
        let units: Vec<_> = lock(&self.0.units).values().cloned().collect();
        for p in &mut phones {
            p.controlled_by = units.iter().find(|u| u.udid == p.id).and_then(|u| u.controlled_by());
        }
        let busy = self.0.jobs.busy() || units.iter().any(|u| u.in_call() || u.eyes.recording().is_some() || u.transfers.load(Relaxed) > 0);
        Status { phones, paused: self.0.paused.load(Relaxed), busy }
    }
}
