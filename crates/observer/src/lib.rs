//! Everything between the pipe and one iPhone: which phones there are and what each still needs, who controls one,
//! and running a batch on it. Works against the `phone` traits and [`Host`]; `real` wires both to Windows.

mod address;
mod align;
mod awake;
mod banner;
mod debug;
mod diagnose;
pub mod ending;
mod exec;
mod front;
mod host;
mod join;
mod jobs;
mod memory;
mod motion;
#[cfg(test)]
mod page;
mod paging;
mod pick;
mod plan;
mod question;
mod reading;
mod real;
mod screen;
mod searching;
mod services;
mod setup;
mod shots;
mod trace;
mod unit;
mod wireless;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

pub use real::{Windows, jobs_file};
pub use host::{Bond, Heat, Host, Link, Kept, Radio, Seen, Trusting, Wireless};
use ending::Step;
use memory::{Memory, Sight};
use pipe::{Answer, Client, Status};
use proto::wire::Call;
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
    /// An app that opens shows nothing new for a moment between Spotlight and its own screen.
    pub launch: Duration,
    /// How long a label may take to show up before a line that merely has its words will do.
    pub better: Duration,
    /// An answer from Spotlight.
    pub spotlight: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        let ms = Duration::from_millis;
        Pace { still: ms(50), two_frames: ms(34), no_reaction: ms(350), settle_most: ms(2000), black: ms(700), system: ms(2000), reconnect: ms(8000), adopt: ms(8000), turn: ms(20_000), launch: ms(150), better: ms(1000), spotlight: ms(2500) }
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    /// A lease lapses after this long without use.
    pub lease: Duration,
    /// A leased phone that got no input for this long is kept awake.
    pub nudge: Duration,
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
    /// Letting go of everything takes less than this, even when parts of it hang.
    pub ending: Duration,
    /// Send nothing to a phone that shows iOS's Trust question. `IPHONE_MCP_TRUST_GUARD=0` turns it off.
    pub trust_guard: bool,
    /// Renew the USB connection once when that question shows as capture starts, although the phone trusts this PC.
    /// `IPHONE_MCP_TRUST_RECONNECT=0` turns it off.
    pub trust_reconnect: bool,
    /// Prove which app is in front with one line of the phone's log. Off until the user agreed to reading it:
    /// `IPHONE_MCP_FRONT_LOG=1`.
    pub front_log: bool,
}

impl Default for Config {
    fn default() -> Self {
        let on = |name: &str| std::env::var(name).map_or(true, |v| v.trim() != "0");
        Config {
            front_log: std::env::var("IPHONE_MCP_FRONT_LOG").is_ok_and(|v| v.trim() == "1"),
            trust_guard: on("IPHONE_MCP_TRUST_GUARD"),
            trust_reconnect: on("IPHONE_MCP_TRUST_RECONNECT"),
            ending: ending::WITHIN,
            lease: Duration::from_secs(60),
            nudge: Duration::from_secs(20),
            jobs: None,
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
    paused: AtomicBool,
    retired: AtomicBool,
    /// Told to stop: nothing more goes to a phone.
    stopping: AtomicBool,
    /// The step that runs is the last one.
    finishing: AtomicBool,
    trace: Arc<Trace>,
    /// The batches of the last ten minutes.
    runs: exec::resume::Runs,
    jobs: Arc<jobs::Jobs>,
    /// Wakes the housekeeper when a lease starts.
    tick: (Mutex<bool>, Condvar),
    /// Every phone's status line, refreshed by the housekeeper.
    status: Mutex<Vec<PhoneInfo>>,
}

pub struct Observer(Arc<Core>);

impl Observer {
    /// Returns at once: slow parts of the host start on their own.
    pub fn new(host: Arc<dyn Host>, cfg: Config) -> Observer {
        let jobs = cfg.jobs.clone();
        let core = Arc::new(Core {
            host,
            cfg,
            units: Mutex::default(),
            clients: Mutex::default(),
            paused: AtomicBool::new(false),
            retired: AtomicBool::new(false),
            stopping: AtomicBool::new(false),
            finishing: AtomicBool::new(false),
            trace: Arc::default(),
            runs: Default::default(),
            jobs: Arc::new(jobs::Jobs::new(jobs)),
            tick: Default::default(),
            status: Mutex::default(),
        });
        let weak = Arc::downgrade(&core);
        let _ = std::thread::Builder::new().name("housekeeper".into()).spawn(move || housekeeper(weak));
        Observer(core)
    }
}

impl Drop for Observer {
    fn drop(&mut self) {
        // the housekeeper holds no phone, but may be asleep
        self.0.poke();
        lock(&self.0.units).values().for_each(|u| u.let_go());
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
        });
        let due = units.iter().filter_map(|u| pipe::guarded(|| u.tend(c.paused.load(Relaxed) || c.stopping.load(Relaxed))).flatten()).min();
        if fresh <= Instant::now() {
            if let Some(s) = pipe::guarded(|| c.infos()) {
                *lock(&c.status) = s;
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
        lock(&self.units).entry(udid.into()).or_insert(u).clone()
    }

    fn infos(&self) -> Vec<PhoneInfo> {
        let seen = self.host.scan();
        let away = self.host.known().into_iter().filter(|k| seen.iter().all(|s| s.udid != *k));
        let ids: Vec<_> = seen.iter().map(|s| s.udid.clone()).chain(away).collect();
        ids.iter().map(|id| self.stand(&self.unit(id), &seen).info).collect()
    }

    /// The phone a call is about: the one named, the one selected, or the only one there is.
    fn choose(&self, client: u64, named: Option<&str>) -> Result<Arc<Unit>> {
        let all = self.infos();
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
        let ready: Vec<_> = all.iter().filter(|p| p.state == PhoneState::Ready).collect();
        let here: Vec<_> = all.iter().filter(|p| p.state != PhoneState::Unplugged).collect();
        let pick = if ready.is_empty() { here } else { ready };
        match pick[..] {
            [p] => Ok(self.unit(&p.id)),
            // its lock ended the mirroring, and it may be brought back
            [] if all.len() == 1 && self.host.wireless().is_some_and(|w| w.running && w.locked) => Ok(self.unit(&all[0].id)),
            [] => Err(Error::new(Code::NoPhone, "No iPhone is connected").user("Connect the iPhone to this PC with a data cable and unlock it")),
            _ => Err(Error::new(Code::BadRequest, "More than one phone is connected: ask the user which, and pass its id as `phone`").closest(pick.iter().map(|p| format!("{} ({})", p.id, p.name)).collect())),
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
        if self.paused.load(Relaxed) {
            return Err(paused());
        }
        if let Err(e) = self.screen_ready(u)
            && !self.remirror(u)? {
                return Err(e);
            }
        let hands = match u.hands() {
            Err(e) if e.code == Code::PhoneNotReady => return Err(self.stand(u, &self.host.scan()).error()),
            r => r?,
        };
        match self.heed_question(u, true, &|| self.paused.load(Relaxed)) {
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
        if let Some((line, run)) = lost {
            // first, so that it is read before anything is done
            match answer.body.get_mut("notes").and_then(|n| n.as_array_mut()) {
                Some(n) => n.insert(0, line.into()),
                None => {
                    let old = answer.body["note"].as_str().map(|n| format!("{line}. {n}"));
                    let key = if answer.body.get("completed").is_some() { ("notes", serde_json::json!([line])) } else { ("note", old.unwrap_or(line).into()) };
                    answer.body[key.0] = key.1;
                }
            }
            exec::resume::Runs::told(&run);
        }
        Ok(answer)
    }

    fn dispatch(self: &Arc<Self>, ask: &Ask, call: Call, id: u64) -> Result<Answer> {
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
        }
    }
}

pub(crate) fn paused() -> Error {
    Error::new(Code::ControlPaused, "The user paused control on this PC, and only they can end that: don't go on").user("To go on, run `iphone-mcp resume` in a terminal")
}

impl pipe::Service for Observer {
    fn call(&self, client: &Client, call: Call, progress: &dyn Fn(f64, f64, String), cancelled: &dyn Fn() -> bool) -> Result<Answer> {
        let at = Instant::now();
        let ask = Ask { client, progress, cancelled, at, until: at + self.0.cfg.call.unwrap_or_else(|| budget(&client.name)) };
        // a code that was asked for is what this call is about
        let asked = matches!(call, Call::Notifications { cmd: NotificationsCmd::Code { .. }, .. });
        let mut r = self.0.call(&ask, call);
        if !asked {
            let units: Vec<_> = lock(&self.0.units).values().cloned().collect();
            units.iter().for_each(|u| u.code.clean(&mut r));
        }
        r
    }

    fn client_gone(&self, client: &Client) {
        let units: Vec<_> = lock(&self.0.units).values().cloned().collect();
        units.iter().for_each(|u| {
            u.give_up(client.id);
            u.end_recording(Some(client.id));
        });
        lock(&self.0.clients).remove(&client.id);
    }

    fn retire(&self) {
        let first = !self.0.retired.swap(true, Relaxed);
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
                if u.eyes.recording().is_some() {
                    let _ = u.eyes.record_stop();
                }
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
    }

    fn stopping(&self) {
        self.0.stopping.store(true, Relaxed);
        lock(&self.0.units).values().for_each(|u| u.let_go());
    }

    fn paused(&self, on: bool) {
        self.0.paused.store(on, Relaxed);
        if on {
            lock(&self.0.units).values().for_each(|u| u.let_go());
        }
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
