//! A PC with simulated phones, and a client that calls the observer the way the pipe does.
#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use observer::ending::Step;
use observer::{Bond, Config, Heat, Host, Link, Kept, Missing, Observer, Pace, Radio, Seen, Shows, Trusting, Wireless};
use phone::{Frame, Device, Eyes, Hands, Messages};
use pipe::{Answer, Client, News, Service};
use proto::approve::{Place, Question};
use proto::wire::Call;
use proto::*;
use serde_json::{Value, json};
use testkit::{Model, Sim};

pub struct Plug {
    pub sim: Sim,
    pub on_usb: bool,
    pub cable: bool,
    pub wireless: bool,
    /// Its services answer over Wi-Fi, so it was plugged in once.
    pub services: bool,
    /// What it is called while only Wi-Fi knows it.
    pub air_id: Option<String>,
    pub mode: UsbMode,
    pub trusted: bool,
    pub trusting: Trusting,
}

/// Runs right before a picture is taken from the simulated phone.
pub type Glance = Box<dyn FnMut(&Sim) + Send>;

/// The phone's pictures, with something happening at the very moment when one is asked for.
struct Watched(Sim, Arc<Mutex<Option<Glance>>>);

impl Eyes for Watched {
    fn wake(&self) -> Result<()> {
        self.0.wake()
    }
    fn state(&self) -> phone::VideoState {
        Eyes::state(&self.0)
    }
    fn latest(&self) -> Option<Frame> {
        // what runs there may look for itself, on the same thread, and gets the picture as it is
        thread_local!(static WITHIN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
        if !WITHIN.get() && let Some(g) = self.1.lock().unwrap().as_mut() {
            WITHIN.set(true);
            g(&self.0);
            WITHIN.set(false);
        }
        self.0.latest()
    }
    fn newer(&self, id: u64, wait: Duration) -> Option<Frame> {
        self.0.newer(id, wait)
    }
    fn recent(&self, id: u64) -> Option<Frame> {
        self.0.recent(id)
    }
    fn small(&self, after: u64) -> Vec<Arc<phone::Small>> {
        self.0.small(after)
    }
    fn record_start(&self, to: &std::path::Path, audio: bool) -> Result<()> {
        self.0.record_start(to, audio)
    }
    fn record_stop(&self) -> Result<(std::path::PathBuf, f64)> {
        self.0.record_stop()
    }
    fn recording(&self) -> Option<f64> {
        self.0.recording()
    }
    fn demo_bar(&self, on: bool) -> Result<()> {
        self.0.demo_bar(on)
    }
    fn stop(&self) {
        Eyes::stop(&self.0);
    }
}

pub struct Pc {
    pub glance: Arc<Mutex<Option<Glance>>>,
    pub phones: Mutex<Vec<Plug>>,
    /// Bond id to the index of its phone.
    pub bonds: Mutex<Vec<(String, usize)>>,
    pub links: Mutex<HashMap<String, Link>>,
    pub admin: AtomicBool,
    pub decline: AtomicBool,
    pub agreed: AtomicU32,
    pub left_over: AtomicBool,
    pub refuse_switch: AtomicBool,
    /// On Apple's driver without its filter, until the next switch.
    pub half: AtomicBool,
    pub user: Mutex<Option<String>>,
    pub radio: Mutex<Radio>,
    pub switches: AtomicU32,
    pub done: Mutex<Vec<String>>,
    pub swapped: Mutex<Option<bool>>,
    pub air: Mutex<Option<Wireless>>,
    pub kept: Mutex<HashMap<String, Kept>>,
    /// Nothing can be written down.
    pub unsaved: AtomicBool,
    /// Publishing the services again makes iOS take the mice.
    pub renews: AtomicBool,
    /// After the next new connection the phone stays away, or its app turns while it does (0: neither).
    pub stays_away: AtomicBool,
    pub turns_to: AtomicU8,
    /// What else happens on the screen meanwhile.
    pub meanwhile: Mutex<Option<fn(&mut testkit::Ui)>>,
    /// How long after that, in milliseconds.
    pub cure_ms: AtomicU32,
    /// Off USB for a moment.
    pub gap: AtomicBool,
    /// Apple's driver turns the phone into this PC's internet connection.
    pub hot_spot: AtomicBool,
    /// A file of the installation is gone.
    pub incomplete: AtomicBool,
    /// Instead of a new one.
    pub ios: Mutex<Option<String>>,
    /// How often the phone was asked whether it takes our pair record, and whether a new connection clears its question.
    pub trust_checks: AtomicU32,
    pub clears: AtomicBool,
    /// While setup waits for a phone to pair: whether its screen shows a code.
    pub window: Mutex<Option<Shows>>,
    /// Goes up each time the link was down, or was made anew.
    pub connections: AtomicU32,
    /// How often a phone paired anew, and how often an inbox was asked for.
    pub pairings: AtomicU32,
    pub inboxes: AtomicU32,
    /// Windows doesn't say how its radio stands.
    pub radio_silent: AtomicBool,
    /// How far ahead the clock is for a user's yes.
    pub later: Mutex<Duration>,
}

impl Plug {
    fn id(&self) -> String {
        self.air_id.clone().filter(|_| !self.cable).unwrap_or_else(|| self.sim.config().udid.clone())
    }
}

impl Pc {
    pub fn sim(&self, udid: &str) -> Sim {
        self.phones.lock().unwrap().iter().find(|p| p.id() == udid || p.sim.config().udid == udid).expect("a phone").sim.clone()
    }

    /// How often Bluetooth was connected again by the observer.
    pub fn renewed(&self) -> usize {
        self.done.lock().unwrap().iter().filter(|s| *s == "advertising").count()
    }

    fn log(&self, s: &str) {
        self.done.lock().unwrap().push(s.into());
    }

    pub fn change(&self, i: usize, f: impl FnOnce(&mut Plug)) {
        f(&mut self.phones.lock().unwrap()[i]);
    }
}

impl Host for Pc {
    fn scan(&self) -> Vec<Seen> {
        let mut v = self.phones.lock().unwrap();
        if let Some(w) = self.air.lock().unwrap().as_mut().filter(|w| w.locked) {
            // chosen on the phone again
            for p in v.iter_mut().filter(|p| p.sim.ui(|u| std::mem::take(&mut u.mirrored)) > 0) {
                (p.on_usb, p.wireless, w.locked) = (true, true, false);
            }
        }
        v.iter()
            .filter(|p| p.on_usb)
            .map(|p| {
                let c = p.sim.config();
                Seen { services: p.services && p.wireless, cable: p.cable, wireless: p.wireless, udid: p.id(), name: c.name.clone(), model: "iPhone".into(), ios: self.ios.lock().unwrap().clone().unwrap_or("26.4.2".into()), mode: p.cable.then_some(p.mode), trusted: Some(p.trusted) }
            })
            .collect()
    }
    fn coming_back(&self) -> bool {
        self.gap.load(Relaxed)
    }
    fn changed(&self, most: Duration) {
        std::thread::sleep(most.min(Duration::from_millis(20)));
    }
    fn in_use(&self) -> Option<String> {
        self.user.lock().unwrap().clone()
    }
    fn trust(&self, udid: &str) -> Result<()> {
        if self.scan().iter().any(|s| s.udid == udid && s.trusted == Some(true)) { Ok(()) } else { Err(Error::new(Code::NotTrusted, "Waiting for the user")) }
    }
    fn trusting(&self, udid: &str) -> Trusting {
        self.phones.lock().unwrap().iter().find(|p| p.id() == udid).map_or(Trusting::Asked, |p| p.trusting)
    }
    fn trusts_us(&self, udid: &str) -> Result<bool> {
        self.trust_checks.fetch_add(1, Relaxed);
        let phones = self.phones.lock().unwrap();
        let p = phones.iter().find(|p| p.id() == udid).expect("a phone");
        if Eyes::state(&p.sim) == phone::VideoState::Stopped {
            self.log("renewed");
            if self.clears.load(Relaxed) {
                p.sim.ui(|u| u.popup = None);
            }
        }
        Ok(p.trusted)
    }
    fn ask_trust_again(&self, _: &str) {
        self.log("ask trust again");
        self.change(0, |p| p.trusting = Trusting::Asked);
    }
    fn admin_ready(&self) -> bool {
        self.admin.load(Relaxed)
    }
    fn agree(&self) {
        self.agreed.fetch_add(1, Relaxed);
    }
    fn left_over(&self, _: &str) -> bool {
        self.left_over.load(Relaxed)
    }
    fn adopt(&self, _: &str) -> Result<()> {
        assert!(self.agreed.load(Relaxed) > 0, "nobody agreed");
        self.left_over.store(false, Relaxed);
        self.admin.store(true, Relaxed);
        Ok(())
    }
    fn on_phone_internet(&self, _: Duration) -> bool {
        self.hot_spot.load(Relaxed) && self.phones.lock().unwrap().iter().any(|p| p.on_usb && p.mode == UsbMode::Apple)
    }
    fn half_switched(&self, _: &str) -> bool {
        self.half.load(Relaxed)
    }
    fn set_mode(&self, udid: &str, mode: UsbMode) -> Result<()> {
        if self.decline.load(Relaxed) {
            return Err(Error::new(Code::AdminRequired, "The administrator prompt was declined"));
        }
        self.admin.store(true, Relaxed);
        self.switches.fetch_add(1, Relaxed);
        if self.refuse_switch.load(Relaxed) {
            return Err(Error::new(Code::UsbSwitchFailed, "the driver did not start"));
        }
        self.half.store(false, Relaxed);
        self.phones.lock().unwrap().iter_mut().filter(|p| p.sim.config().udid == udid).for_each(|p| p.mode = mode);
        Ok(())
    }
    fn eyes(&self, udid: &str) -> Arc<dyn Eyes> {
        Arc::new(Watched(self.sim(udid), self.glance.clone()))
    }
    fn device(&self, udid: &str) -> Arc<dyn Device> {
        Arc::new(self.sim(udid))
    }
    fn reader(&self, udid: &str) -> vision::Reader {
        vision::Reader::with_engine(Arc::new(self.sim(udid).ocr()))
    }
    fn heat(&self, _: &str, _: Heat) {}
    fn pc_name(&self) -> String {
        "DESK".into()
    }
    fn radio(&self) -> Radio {
        *self.radio.lock().unwrap()
    }
    fn radio_seen(&self) -> Option<Radio> {
        (!self.radio_silent.load(Relaxed)).then(|| self.radio())
    }
    fn advertise(&self, pairing: Option<Shows>) -> Result<()> {
        *self.window.lock().unwrap() = pairing;
        Ok(())
    }
    fn pairing_code(&self) -> Option<String> {
        None
    }
    fn bonds(&self) -> Vec<Bond> {
        let phones = self.phones.lock().unwrap();
        self.bonds.lock().unwrap().iter().map(|(id, i)| Bond { id: id.clone(), name: "iPhone".into(), listening: Hands::ready(&phones[*i].sim) }).collect()
    }
    fn hands(&self, bond: &str) -> Option<Arc<dyn Hands>> {
        let i = self.bonds.lock().unwrap().iter().find(|b| b.0 == bond).expect("a bond").1;
        Some(Arc::new(self.phones.lock().unwrap()[i].sim.clone()))
    }
    fn pairings(&self, _: &str) -> u64 {
        self.pairings.load(Relaxed).into()
    }
    fn inbox(&self, bond: &str) -> Arc<dyn Messages> {
        self.inboxes.fetch_add(1, Relaxed);
        let i = self.bonds.lock().unwrap().iter().find(|b| b.0 == bond).expect("a bond").1;
        Arc::new(self.phones.lock().unwrap()[i].sim.clone())
    }
    fn know_apps(&self, bond: &str, names: Vec<(String, String)>) {
        self.done.lock().unwrap().push(format!("know_apps {bond} {}", names.len()));
    }
    fn fast_link(&self, _: &str, on: bool) {
        self.log(if on { "fast" } else { "slow" });
    }
    fn connection(&self, _: &str) -> u64 {
        self.connections.load(Relaxed).into()
    }
    fn stale(&self, _: &str) -> Option<String> {
        None
    }
    fn restart_advertising(&self) -> Result<()> {
        self.log("advertising");
        if self.renews.load(Relaxed) {
            let ms = self.cure_ms.load(Relaxed);
            for p in self.phones.lock().unwrap().iter() {
                let sim = p.sim.clone();
                if ms == 0 {
                    sim.take_mice(true);
                } else {
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(ms as u64));
                        sim.take_mice(true);
                    });
                }
            }
        }
        if self.stays_away.load(Relaxed) {
            self.phones.lock().unwrap().iter().for_each(|p| p.sim.fault(testkit::Fault::BluetoothLost));
            return Ok(());
        }
        self.phones.lock().unwrap().iter().for_each(|p| {
            p.sim.sleep_pointer();
            p.sim.connect();
            if self.turns_to.load(Relaxed) != 0 {
                p.sim.ui(|u| u.says_turned = self.turns_to.load(Relaxed));
            }
            if let Some(f) = *self.meanwhile.lock().unwrap() {
                p.sim.ui(f);
            }
        });
        self.connections.fetch_add(1, Relaxed);
        Ok(())
    }
    fn restart_radio(&self) -> Result<()> {
        self.log("radio");
        Ok(())
    }
    fn forget(&self, udid: &str) -> Result<Vec<String>> {
        self.log("forget");
        let link = self.links.lock().unwrap().get(udid).cloned();
        self.bonds.lock().unwrap().retain(|b| link.as_ref().is_none_or(|l| l.bond != b.0));
        Ok(vec!["Old iPhone".into()])
    }
    fn wireless(&self) -> Option<Wireless> {
        self.air.lock().unwrap().clone()
    }
    fn start_wireless(&self, cabled: &[String]) -> Result<()> {
        self.log(&format!("start_wireless {}", cabled.join(",")));
        *self.air.lock().unwrap() = Some(Wireless { running: true, allowed: true, step: Some("Choose DESK under Screen Mirroring".into()), name: "DESK".into(), locked: false });
        Ok(())
    }
    fn pair_wireless(&self) {
        self.log("pair_wireless");
    }
    fn stop_wireless(&self) {
        self.log("stop_wireless");
        *self.air.lock().unwrap() = Some(Wireless { allowed: true, ..Wireless::default() });
    }
    fn kept(&self, udid: &str) -> Kept {
        self.kept.lock().unwrap().get(udid).cloned().unwrap_or_default()
    }
    fn keep(&self, udid: &str, k: Kept) -> bool {
        if self.unsaved.load(Relaxed) {
            return false;
        }
        self.kept.lock().unwrap().insert(udid.into(), k);
        true
    }
    fn by_wifi(&self, udid: &str) -> bool {
        self.phones.lock().unwrap().iter().any(|p| p.services && p.id() == udid)
    }
    fn same_phone(&self, id: &str, udid: &str) {
        self.phones.lock().unwrap().iter_mut().filter(|p| p.id() == id).for_each(|p| p.air_id = Some(udid.into()));
    }
    fn missing_file(&self) -> Option<Missing> {
        self.incomplete.load(Relaxed).then(|| Missing { what: "iphone-mcp is not installed completely: libusb0.dll not found".into(), step: "Install iphone-mcp again" })
    }
    fn learned(&self, _: &str, what: &str) {
        self.log(&format!("learned {what}"));
    }
    fn swapped(&self, _: &str) -> Option<bool> {
        *self.swapped.lock().unwrap()
    }
    fn set_swapped(&self, _: &str, yes: bool) {
        *self.swapped.lock().unwrap() = Some(yes);
    }
    fn key_as(&self, udid: &str, chord: &str, swapped: bool) -> Result<()> {
        self.sim(udid).key_as(chord, swapped)
    }
    fn now(&self) -> Instant {
        Instant::now() + *self.later.lock().unwrap()
    }
    fn one_time_code(&self, _: &str, body: &str) -> Option<String> {
        body.split(' ').find(|w| w.len() == 6 && w.bytes().all(|b| b.is_ascii_digit())).map(Into::into)
    }
    fn link(&self, udid: &str) -> Option<Link> {
        self.links.lock().unwrap().get(udid).cloned()
    }
    fn set_link(&self, udid: &str, link: Option<Link>) {
        let mut l = self.links.lock().unwrap();
        match link {
            Some(v) => l.insert(udid.into(), v),
            None => l.remove(udid),
        };
    }
    fn known(&self) -> Vec<String> {
        self.links.lock().unwrap().keys().cloned().collect()
    }
    fn shut_down(self: Arc<Self>) -> Vec<Step> {
        let (air, usb) = (self.clone(), self);
        vec![
            Step::new("bluetooth", 4, move || air.log("bluetooth down")).first(),
            Step::new("driver", 9, move || usb.log("shut_down"))
            .after(&["capture"]),
        ]
    }
}

pub struct Rig {
    pub pc: Arc<Pc>,
    pub sim: Sim,
    pub obs: Arc<Observer>,
    pub me: Client,
    pub user: User,
}

/// Who sits at the PC and answers what needs a yes. In most tests they agree to everything, and what they were asked is kept.
#[derive(Clone, Default)]
pub struct User {
    asked: Arc<Mutex<Vec<Question>>>,
}

impl User {
    pub fn asked(&self) -> Vec<Question> {
        self.asked.lock().unwrap().clone()
    }

    /// `says` is told every question once, a moment after it came up. None: silence. It holds until the observer is gone.
    pub fn sits_at(&self, obs: &Arc<Observer>, says: impl Fn(&Question) -> Option<bool> + Send + 'static) {
        let (w, obs, asked) = (obs.questions(), Arc::downgrade(obs), self.asked.clone());
        let test = std::thread::current().name().unwrap_or_default().to_owned();
        std::thread::spawn(move || {
            let mut seen = Vec::new();
            loop {
                let news = w.next(Duration::from_millis(100));
                let Some(obs) = obs.upgrade() else { return };
                let Ok(News::Open(open)) = news else { continue };
                for q in open {
                    if seen.contains(&q.id) {
                        continue;
                    }
                    seen.push(q.id);
                    note(&test, &q);
                    asked.lock().unwrap().push(q.clone());
                    if let Some(yes) = says(&q) {
                        // it may be over by now
                        let _ = obs.answer_here(q.id, yes, Place::Page);
                    }
                }
            }
        });
    }
}

/// One line per question in the output of the tests, to count those that nobody needs. All of it comes from simulated pages.
fn note(test: &str, q: &Question) {
    println!("QUESTION\t{test}\t{:?}\t{}\t{}", q.act, q.app.as_deref().unwrap_or("-"), q.what.chars().take(60).collect::<String>());
}

pub fn client(id: u64, name: &str) -> Client {
    Client { id, name: name.into(), pid: 1 }
}

/// Everything set up: phone `n` is `SIM-n`, and paired as `bond-n`.
pub fn pc(sims: Vec<Sim>) -> Arc<Pc> {
    let bonds = (0..sims.len()).map(|i| (format!("bond-{i}"), i)).collect();
    let links = sims.iter().enumerate().map(|(i, s)| (s.config().udid.clone(), Link { bond: format!("bond-{i}"), verified: true })).collect();
    Arc::new(Pc {
        glance: Arc::default(),
        phones: Mutex::new(sims.into_iter().map(|sim| Plug { sim, on_usb: true, cable: true, wireless: false, services: false, air_id: None, mode: UsbMode::Control, trusted: true, trusting: Trusting::Asked }).collect()),
        bonds: Mutex::new(bonds),
        links: Mutex::new(links),
        admin: AtomicBool::new(false),
        decline: AtomicBool::new(false),
        agreed: AtomicU32::new(0),
        left_over: AtomicBool::new(false),
        refuse_switch: AtomicBool::new(false),
        half: AtomicBool::new(false),
        user: Mutex::default(),
        radio: Mutex::new(Radio::On),
        radio_silent: AtomicBool::new(false),
        switches: AtomicU32::new(0),
        done: Mutex::default(),
        swapped: Mutex::default(),
        air: Mutex::default(),
        kept: Mutex::default(),
        unsaved: false.into(),
        renews: AtomicBool::new(true),
        stays_away: AtomicBool::new(false),
        turns_to: AtomicU8::new(0),
        meanwhile: Mutex::default(),
        cure_ms: AtomicU32::new(0),
        gap: AtomicBool::new(false),
        hot_spot: AtomicBool::new(false),
        incomplete: AtomicBool::new(false),
        ios: Mutex::default(),
        trust_checks: AtomicU32::new(0),
        clears: AtomicBool::new(true),
        window: Mutex::default(),
        connections: AtomicU32::new(1),
        pairings: AtomicU32::new(0),
        inboxes: AtomicU32::new(0),
        later: Mutex::default(),
    })
}

/// `next` waits this long for the user. Whatever returns at once has to be back well before, on any PC.
pub const WAIT: Duration = Duration::from_secs(12);

/// The phone runs in real time, and this PC may not: only how long the tests are willing to wait is generous.
pub fn quick() -> Config {
    let slow = Duration::from_secs(60);
    let pace = Pace { reconnect: slow, ..Pace::default() };
    // nothing blocked and no notes, unless a test is about them: what this PC's user keeps is not theirs
    Config { blocked: observer::blocked::Blocked::none(), notes: observer::knowledge::Notes::none(), entries: false, front_log: false, call: Some(2 * slow), setup_wait: Duration::from_millis(1500), first_picture: slow, pace, ..Config::default() }
}

pub fn waiting() -> Config {
    Config { setup_wait: WAIT, ..quick() }
}

pub fn rig_with(cfg: testkit::Config, observer: Config) -> Rig {
    let sim = Sim::new(cfg);
    let pc = pc(vec![sim.clone()]);
    let obs = Arc::new(Observer::new(pc.clone(), observer));
    let user = User::default();
    user.sits_at(&obs, |_| Some(true));
    Rig { pc, sim, obs, me: client(1, "tester"), user }
}

/// Nobody is at the PC, and no terminal or page is open.
pub fn rig_alone(observer: Config) -> Rig {
    rig_alone_with(testkit::Config { model: Model::PLUS, ..Default::default() }, observer)
}

pub fn rig_alone_with(cfg: testkit::Config, observer: Config) -> Rig {
    let sim = Sim::new(cfg);
    let pc = pc(vec![sim.clone()]);
    let obs = Arc::new(Observer::new(pc.clone(), observer));
    Rig { pc, sim, obs, me: client(1, "tester"), user: User::default() }
}

pub fn rig() -> Rig {
    rig_on(Model::PLUS)
}

pub fn rig_on(model: Model) -> Rig {
    rig_with(testkit::Config { model, ..Default::default() }, quick())
}

impl Rig {
    pub fn call(&self, c: Call) -> Result<Answer> {
        self.call_as(&self.me, c, &|| false)
    }

    pub fn call_as(&self, who: &Client, c: Call, cancelled: &dyn Fn() -> bool) -> Result<Answer> {
        self.obs.call(who, c, &|_, _, _| {}, cancelled)
    }

    #[track_caller]
    pub fn batch(&self, actions: Value) -> (BatchResult, Answer) {
        self.batch_observe(actions, "image")
    }

    #[track_caller]
    pub fn batch_observe(&self, actions: Value, observe: &str) -> (BatchResult, Answer) {
        let a = self.call(batch(actions, observe)).unwrap_or_else(|e| panic!("{e:?}"));
        (serde_json::from_value(a.body.clone()).unwrap(), a)
    }

    /// The batch has to work.
    #[track_caller]
    pub fn good(&self, actions: Value) -> BatchResult {
        let (r, _) = self.batch(actions);
        assert!(r.ok, "{r:?}");
        r
    }

    /// The batch has to fail at `index` with `code`.
    #[track_caller]
    pub fn fails(&self, actions: Value, index: usize, code: Code) -> (Error, Answer) {
        let (r, a) = self.batch(actions.clone());
        let f = r.failed.unwrap_or_else(|| panic!("it worked: {actions}"));
        assert_eq!((f.index, f.error.code, r.completed), (index, code, index), "{f:?}");
        assert!(!self.sim.held(), "a finger is still down");
        (f.error, a)
    }

    #[track_caller]
    pub fn screen(&self, args: Value) -> Result<(View, Answer)> {
        let a = self.call(Call::Screen(serde_json::from_value(args).unwrap()))?;
        Ok((serde_json::from_value(a.body.clone()).unwrap(), a))
    }

    /// Calls `next` as an agent does, until it says something that `f` accepts.
    pub fn next_until(&self, f: impl Fn(&SetupResult) -> bool) -> SetupResult {
        let mut last = None;
        for _ in 0..30 {
            let s = self.setup(json!({ "action": "next" })).unwrap();
            if f(&s) {
                return s;
            }
            last = Some(s);
        }
        panic!("{last:?}");
    }

    pub fn setup(&self, args: Value) -> Result<SetupResult> {
        let a = self.call(Call::Setup(serde_json::from_value(args).unwrap()))?;
        Ok(serde_json::from_value(a.body).unwrap())
    }

    /// Where the phone shows `text` now, in pixels of the default image.
    pub fn at(&self, text: &str) -> [f32; 2] {
        let (v, _) = self.screen(json!({ "find": text })).unwrap();
        let [x, y, w, h] = v.lines.first().unwrap_or_else(|| panic!("no {text}")).bounds;
        [x + w / 2.0, y + h / 2.0]
    }

    pub fn stack(&self) -> Vec<&'static str> {
        self.sim.ui(|u| u.stack.clone())
    }
}

pub fn batch(actions: Value, observe: &str) -> Call {
    Call::Batch(BatchArgs { phone: None, actions: serde_json::from_value(actions).unwrap(), observe: serde_json::from_value(json!(observe)).unwrap(), ..BatchArgs::default() })
}

/// The same, written as an agent writes it.
pub fn flat(actions: Value) -> Call {
    let actions = actions.as_array().unwrap().iter().map(|a| proto::item::action(a.clone()).unwrap_or_else(|e| panic!("{a}: {}", e.detail))).collect();
    Call::Batch(BatchArgs { actions, ..BatchArgs::default() })
}

/// Until `f` holds. A minute is for a PC that is busy with everything else.
pub fn eventually(f: impl Fn() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(60);
    while Instant::now() < end {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    false
}

/// Words a picture was drawn with, straight from the phone.
/// Why a place was refused as changed: where two pictures of the simulated phone differ, and both as files to look at.
pub fn what_changed(shown: &Frame, now: &Frame) -> String {
    let boxes: Vec<_> = vision::changed_boxes(vision::Thumb::of(&**shown), vision::Thumb::of(&**now)).iter().map(|r| [r.x, r.y, r.w, r.h].map(|v| v.round())).collect();
    let files: Vec<_> = [shown, now]
        .iter()
        .map(|f| {
            let p = f.planes();
            let to = std::env::temp_dir().join(format!("iphone-mcp-changed-{}-{}.pgm", std::process::id(), f.id()));
            let mut v = format!("P5 {} {} 255\n", p.width, p.height).into_bytes();
            (0..p.height as usize).for_each(|y| v.extend(&p.y[y * p.stride_y..][..p.width as usize]));
            std::fs::write(&to, v).map(|()| to.display().to_string()).unwrap_or_else(|e| e.to_string())
        })
        .collect();
    format!("frames {} and {}, {:?} apart, differ in {boxes:?}: {files:?}", shown.id(), now.id(), now.at().saturating_duration_since(shown.at()))
}

pub fn drawn(sim: &Sim) -> Vec<String> {
    let f = sim.latest().unwrap();
    vision::Ocr::read(&sim.ocr(), &(*f).planes(), None).into_iter().map(|l| l.text).collect()
}
