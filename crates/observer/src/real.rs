//! The PC itself: csmuxd and the USB driver, capture, lockdown services and the Bluetooth radio behind [`Host`].
//! Nothing here was run against a phone by the tests; it only connects the crates that were.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

use bt::inbox::{AncsInbox, InboxEvent};
use bt::links::Links;
use bt::stale::{Detector, Event};
use input::{FastHold, Hand, RadioEvent, Tuning};
use phone::{Battery, Device, Eyes, Facts, FileEntry, Hands, Messages, Storage};
use proto::*;
use setup::driver;
use setup::elevated::{Admin, Helper};
use winbase::setup::{net, pnp};

use crate::ending::Step;
use crate::host::{Bond, Heat, Host, Kept, Link, Missing, Radio, Seen, Shows, Trusting, Wireless};
use crate::{lock, once};

/// Apple's own usbmux service, there while its software runs.
const APPLE_MUX: ([u8; 4], u16) = ([127, 0, 0, 1], 27015);
/// How long Apple's software gets to have its Trust question answered before we ask ourselves. It asks when the phone
/// attaches. The user then has to hear of it from the agent, pick up the phone, unlock it, tap and type the passcode,
/// which takes most of a minute; asking on top of that would be the second question. Longer only costs time on PCs
/// where Apple's software doesn't ask. Time with the phone locked doesn't count.
const APPLE_ASKS: Duration = Duration::from_secs(90);
/// Between looks at USB when nothing announces a change.
const LOOK: Duration = Duration::from_secs(1);
/// A phone re-enumerates after a driver change, and csmuxd or Apple's service picks it up.
const SWITCHED: Duration = Duration::from_secs(20);
/// A picture has to come in this time after a camera changed its source.
const COMES: Duration = Duration::from_secs(15);
/// How long `trust` waits for the user in one call.
const TRUST_WAIT: Duration = Duration::from_millis(700);

// Limits of the steps at the end, in shares of `ending::WITHIN`
const NOTIFICATIONS: u32 = 3;
const HANDS: u32 = 2;
const BLUETOOTH: u32 = 4;
const WIRELESS: u32 = 3;
const CAMERAS: u32 = 2;
/// It gives its own device thread 10 s.
const CSMUXD: u32 = 11;
/// At least: it gets what the others leave.
const DRIVER: u32 = 9;

/// `USB\VID_05AC&PID_12A8\000081100000...` to `00008110-0000...`. Older phones have 40 digits and no dash.
fn udid_of(instance_id: &str) -> String {
    let s = instance_id.rsplit('\\').next().unwrap_or("");
    if s.len() == 24 && s.is_ascii() { format!("{}-{}", &s[..8], &s[8..]) } else { s.to_lowercase() }
}

/// What Bluetooth is now. The start of the radio only says how it was then.
/// Its state is there at once, or Windows' Bluetooth is stuck. Asked at every look.
const RADIO: Duration = Duration::from_secs(3);

fn radio_now(trouble: Option<Radio>, now: Option<bt::adapter::RadioState>) -> Radio {
    use bt::adapter::RadioState::{Absent, Disabled, Off};
    match now {
        Some(Off | Disabled) => Radio::Off,
        Some(Absent) => Radio::Missing,
        _ => trouble.unwrap_or(Radio::On),
    }
}

/// [`radio_now`] without its guess that all is well.
fn radio_seen(trouble: Option<Radio>, now: Option<bt::adapter::RadioState>) -> Option<Radio> {
    (trouble.is_some() || !matches!(now, None | Some(bt::adapter::RadioState::Unknown))).then(|| radio_now(trouble, now))
}

/// Told each change of the radio. True when it is back on after it was off: the services have to be published anew then.
fn back(was_off: &AtomicBool, on: bool) -> bool {
    was_off.swap(!on, Relaxed) && on
}

/// csmuxd for as long as this lives.
struct Muxd(Option<std::thread::JoinHandle<i32>>);

impl Muxd {
    fn start() -> std::result::Result<Muxd, String> {
        // the signed libusb0.dll that matches the driver goes next to our exe
        let r = setup::copy_libusb0_dll(&Default::default(), &winbase::setup::Log::new());
        if r.failed() {
            return Err(r.message().to_string());
        }
        Muxd::with(|| usb::csmuxd::run_muxd(Default::default())).map_err(|e| e.to_string())
    }

    fn with(run: impl FnOnce() -> i32 + Send + 'static) -> std::io::Result<Muxd> {
        // the one before was asked to quit, also when it had ended by itself
        logging::console::MUXD.run_again();
        Ok(Muxd(Some(std::thread::Builder::new().name("csmuxd".into()).spawn(run)?)))
    }

    fn runs(&self) -> bool {
        self.0.as_ref().is_some_and(|t| !t.is_finished())
    }
}

impl Drop for Muxd {
    fn drop(&mut self) {
        logging::console::MUXD.request_quit();
        if let Some(t) = self.0.take() {
            let _ = t.join();
        }
    }
}

/// One phone's services, over csmuxd or over Apple's service, whichever has it now.
struct Services {
    ours: device::Phone,
    apples: device::Phone,
    on_apple: AtomicBool,
}

impl Services {
    fn now(&self) -> &device::Phone {
        if self.on_apple.load(Relaxed) { &self.apples } else { &self.ours }
    }
}

#[rustfmt::skip]
impl Device for Services {
    fn facts(&self) -> Result<Facts> { self.now().facts() }
    fn locked(&self) -> Result<Option<bool>> { self.now().locked() }
    fn lock_notices(&self, on: &mut dyn FnMut(phone::Notice), stop: &dyn Fn() -> bool) -> Result<()> { self.now().lock_notices(on, stop) }
    fn battery(&self) -> Result<Battery> { self.now().battery() }
    fn storage(&self) -> Result<Storage> { self.now().storage() }
    fn orientation(&self) -> Result<u8> { self.now().orientation() }
    fn switch(&self, s: phone::Switch) -> Result<Option<bool>> { self.now().switch(s) }
    fn set_switch(&self, s: phone::Switch, on: bool) -> Result<()> { self.now().set_switch(s, on) }
    fn apps(&self, system: bool) -> Result<Vec<AppInfo>> { self.now().apps(system) }
    fn install(&self, ipa: &Path, progress: &dyn Fn(u32), stop: &dyn Fn() -> bool) -> Result<()> { self.now().install(ipa, progress, stop) }
    fn uninstall(&self, id: &str) -> Result<()> { self.now().uninstall(id) }
    fn syslog(&self, p: Option<&str>, c: Option<&str>, line: &mut dyn FnMut(String), stop: &dyn Fn() -> bool) -> Result<()> { self.now().syslog(p, c, line, stop) }
    fn crashes(&self) -> Result<Vec<FileEntry>> { self.now().crashes() }
    fn crash_pull(&self, name: &str, to: &Path) -> Result<u64> { self.now().crash_pull(name, to) }
    fn packets(&self, to: &Path, stop: &dyn Fn() -> bool) -> Result<u64> { self.now().packets(to, stop) }
    fn ls(&self, app: Option<&str>, path: &str) -> Result<Vec<FileEntry>> { self.now().ls(app, path) }
    fn pull(&self, app: Option<&str>, path: &str, to: &Path) -> Result<u64> { self.now().pull(app, path, to) }
    fn push(&self, app: Option<&str>, from: &Path, path: &str, stop: &dyn Fn() -> bool) -> Result<u64> { self.now().push(app, from, path, stop) }
    fn delete(&self, app: Option<&str>, path: &str) -> Result<()> { self.now().delete(app, path) }
    fn reboot(&self) -> Result<()> { self.now().reboot() }
    fn shut_down(&self) -> Result<()> { self.now().shut_down() }
    fn sleep(&self) -> Result<()> { self.now().sleep() }
    fn post(&self, name: &str) -> Result<()> { self.now().post(name) }
}

#[rustfmt::skip]
impl phone::Inspect for Services {
    fn overview(&self) -> Result<phone::Overview> { self.now().overview() }
    fn battery_health(&self) -> Result<phone::BatteryHealth> { self.now().battery_health() }
    fn running(&self, id: &str) -> Result<phone::Running> { self.now().running(id) }
    fn running_apps(&self) -> Result<Vec<phone::RunningApp>> { self.now().running_apps() }
    fn app_sizes(&self, most: Duration) -> Result<phone::AppSizes> { self.now().app_sizes(most) }
    fn one_app(&self, id: &str) -> Result<Option<phone::OneApp>> { self.now().one_app(id) }
    fn places(&self) -> Result<Vec<(String, phone::Place)>> { self.now().places() }
    fn front(&self) -> Result<Arc<dyn phone::Front>> { self.now().front() }
    fn log_steps(&self, filter: phone::LogFilter) -> Result<Box<dyn phone::StepLog>> { self.now().log_steps(filter) }
    fn list(&self, ask: &phone::FileAsk) -> Result<phone::Listing> { self.now().list(ask) }
    fn pull_some(&self, ask: &phone::FileAsk, to: &Path, how: &phone::PullHow, stop: &dyn Fn() -> bool) -> Result<phone::Pulled> { self.now().pull_some(ask, to, how, stop) }
    fn crash_short(&self, ask: &phone::CrashAsk, stop: &dyn Fn() -> bool) -> Result<Vec<phone::CrashShort>> { self.now().crash_short(ask, stop) }
}

/// Offers mirroring over Wi-Fi. Off unless this is set to 1: it was never tried with a phone.
const WIRELESS_ENV: &str = "IPHONE_MCP_WIRELESS";
const SHUT: &str = " If the iPhone says that it can't connect, or it is another iPhone than last time: call `setup` with action `wireless` and `confirm: true`, and a new one can pair for 5 minutes.";

/// Where the names of running copies and installs are kept.
pub fn jobs_file() -> Option<PathBuf> {
    beside_links("jobs.json")
}

/// Where it is kept which phone each program uses.
pub fn whose_file() -> Option<PathBuf> {
    beside_links("last-phones.json")
}

fn beside_links(name: &str) -> Option<PathBuf> {
    Some(winbase::setup::sys::local_app_data()?.join("iphone-mcp").join(name))
}

fn load<T: serde::de::DeserializeOwned + Default>(name: &str) -> T {
    beside_links(name).and_then(|f| std::fs::read(f).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn tunings() -> HashMap<String, Tuning> {
    let (mut all, mut old) = (HashMap::new(), false);
    for (udid, v) in load::<HashMap<String, serde_json::Value>>("tuning.json") {
        let (t, dropped) = Tuning::from_saved(&v);
        if let Some(names) = dropped {
            tracing::info!("tuning.json was in an older format. Back to the built-in value: {}", if names.is_empty() { "nothing".into() } else { names.join(", ") });
            old = true;
        }
        all.insert(udid, t);
    }
    if old {
        save_tunings(&all);
    }
    all
}

fn save_tunings(all: &HashMap<String, Tuning>) {
    save("tuning.json", &all.iter().map(|(u, t)| (u, t.to_saved())).collect::<HashMap<_, _>>());
}

fn save(name: &str, v: &impl serde::Serialize) -> bool {
    let saved = beside_links(name).is_some_and(|f| save_to(&f, v));
    if !saved {
        tracing::warn!("{name} was not saved");
    }
    saved
}

/// True once it is on the disk, not only on its way there.
fn save_to(f: &Path, v: &impl serde::Serialize) -> bool {
    use std::io::Write;
    let Ok(j) = serde_json::to_vec_pretty(v) else { return false };
    let tmp = f.with_extension("tmp");
    let done = (|| {
        f.parent().map_or(Ok(()), std::fs::create_dir_all)?;
        let mut o = std::fs::File::create(&tmp)?;
        o.write_all(&j)?;
        o.sync_all()?;
        drop(o);
        std::fs::rename(&tmp, f)
    })();
    done.is_ok()
}

const PHONES: &str = "phones.json";
/// Of an uninstall, for the phone's settings: csmuxd needs a moment to find the phone.
const GIVING_BACK: Duration = Duration::from_secs(15);
const GRACE: Duration = Duration::from_secs(5);

/// Turns off what this PC turned on on its phones, without the background process, which has to have ended. For the uninstall,
/// while the driver is still the one that a phone was used with. Never longer than 20 s. What to tell the user.
pub fn give_switches_back() -> Vec<String> {
    let kept: HashMap<String, Kept> = load(PHONES);
    let mut now = kept.clone();
    let work = move || {
        let on_ours = driver::present_phones().iter().any(|(d, _)| driver::bound(d));
        let muxd = on_ours.then(Muxd::start).and_then(|m| m.inspect_err(|e| tracing::warn!("csmuxd: {e}")).ok());
        let mux = if on_ours { device::Mux::default() } else { device::Mux::new(APPLE_MUX.into(), Arc::new(device::OnThisPc)) };
        let end = Instant::now() + Duration::from_secs(8);
        let said = crate::switches::give_all_back(&mut now, &|udid| {
            while !mux.phones().is_ok_and(|all| all.iter().any(|p| p.udid == udid)) {
                if Instant::now() > end {
                    return None;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            Some(Arc::new(mux.phone(udid)))
        });
        // the driver goes next, so nothing of ours may hold the phone any more
        drop(muxd);
        save(PHONES, &now);
        said
    };
    crate::switches::within(GIVING_BACK, GRACE, &kept, work, || logging::console::MUXD.request_quit())
}

/// The receiver went away before the camera did.
struct Gone;

impl capture::ingest::IngestSource for Gone {
    fn open(&mut self, _: &capture::options::Options, _: &mut dyn capture::ingest::FrameSink) -> std::result::Result<(), String> {
        Err("mirroring over Wi-Fi ended".into())
    }
    fn run(&mut self, _: &AtomicBool, _: &mut dyn capture::ingest::FrameSink) -> std::result::Result<(), String> {
        Ok(())
    }
    fn status_fn(&self) -> capture::ingest::StatusFn {
        Box::new(String::new)
    }
}

/// What is known of a phone on USB.
struct Plugged {
    instance: String,
    seen: Seen,
    /// When trust was last asked for, while it isn't there.
    asked: Option<Instant>,
    /// How often in a row it said that it doesn't know this PC.
    refused: u8,
}

#[derive(Default)]
struct Air {
    radio: Option<Arc<input::Radio>>,
    /// Why there is no radio.
    trouble: Option<Radio>,
    /// Bonds that are not known to listen, from pairing and from saved links.
    paired: Vec<String>,
    code: Option<String>,
    /// How often each bond came to listen.
    connects: HashMap<String, u64>,
    /// How often each bond was paired anew.
    pairings: HashMap<String, u64>,
    hands: HashMap<String, Arc<Hand>>,
    inboxes: HashMap<String, Arc<AncsInbox>>,
    fast: HashMap<String, FastHold>,
    signs: HashMap<String, Detector>,
    guards: HashMap<String, bt::authguard::AuthGuard>,
}

pub struct Windows {
    me: Weak<Windows>,
    helper: Helper,
    muxd: Mutex<Option<Muxd>>,
    /// Another program had csmuxd's port.
    foreign: AtomicBool,
    services: Mutex<HashMap<String, Arc<Services>>>,
    cameras: Mutex<HashMap<String, Arc<eyes::Camera>>>,
    /// Phones whose camera takes its pictures from the receiver.
    on_air: Mutex<HashSet<String>>,
    /// A camera is changing its source.
    aiming: AtomicBool,
    /// Device services over Wi-Fi, on only while the user wants wireless.
    wifi: device::Wifi,
    /// What phones were asked about trust, whichever driver they were on.
    asked: device::Asked,
    trusting: Mutex<HashMap<String, Trusting>>,
    /// Phones whose services answer that way now.
    by_wifi: Mutex<HashSet<String>>,
    kept: Mutex<HashMap<String, Kept>>,
    /// On while it lives.
    receiver: Mutex<Option<Arc<airplay::Receiver>>>,
    /// AirPlay ids of phones that are known by UDID.
    aliases: Mutex<HashMap<String, String>>,
    plugged: Mutex<Vec<Plugged>>,
    /// Phones the admin helper switched, and so returns when we end.
    owned: Mutex<Vec<String>>,
    links: Links,
    /// By UDID, as lockdown names them (`en-US`).
    languages: Mutex<HashMap<String, String>>,
    /// What was learned about each phone's input, by UDID.
    tunings: Mutex<HashMap<String, Tuning>>,
    air: Mutex<Air>,
    radio_asker: bt::com::Asker,
    /// Held while Bluetooth comes up.
    starting: Mutex<()>,
    /// Whether the radio's switch is watched already, and was last seen off.
    watching: AtomicBool,
    was_off: AtomicBool,
    news: (Mutex<u64>, Condvar),
    over: AtomicBool,
    /// USB was read once, and what was known of Bluetooth came up.
    usb_read: AtomicBool,
    air_read: AtomicBool,
    looked: AtomicBool,
    /// When a phone went off USB, until one came back.
    left: Mutex<Option<Instant>>,
    /// When one came last.
    arrived: Mutex<Option<Instant>>,
}

/// Builds before 28 December 2026 could store the phone's passcode. Nothing of that may stay.
fn forget_passcodes() {
    let Some(d) = beside_links("passcode") else { return };
    match std::fs::remove_dir_all(&d) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => tracing::warn!("a folder of an older version could not be deleted: {e}"),
        _ => {}
    }
}

/// Where running recordings are noted.
const UNFINISHED: &str = "unfinished";

/// Recordings that ran when the PC went down. Nobody checked their last seconds.
fn clear_unfinished() {
    let Some(d) = beside_links(UNFINISHED) else { return };
    // a disk may take seconds to wake up
    let _ = std::thread::Builder::new().name("unfinished".into()).spawn(move || {
        let n = winbase::place::clear_left(&d).len();
        if n > 0 {
            tracing::info!("{n} unfinished recordings were deleted, from before the PC went down");
        }
    });
}

impl Windows {
    /// Returns at once. USB, csmuxd and Bluetooth come up on threads of their own.
    pub fn start() -> Arc<Windows> {
        forget_passcodes();
        clear_unfinished();
        let w = Arc::new_cyclic(|me| Windows {
            me: me.clone(),
            helper: Helper::new(),
            muxd: Mutex::default(),
            foreign: AtomicBool::new(false),
            services: Mutex::default(),
            cameras: Mutex::default(),
            on_air: Mutex::default(),
            aiming: AtomicBool::new(false),
            wifi: device::Wifi::default(),
            asked: device::Asked::default(),
            trusting: Mutex::default(),
            by_wifi: Mutex::default(),
            kept: Mutex::new(load("phones.json")),
            receiver: Mutex::default(),
            aliases: Mutex::new(load("wireless.json")),
            plugged: Mutex::default(),
            owned: Mutex::default(),
            links: Links::open(),
            languages: Mutex::default(),
            tunings: Mutex::new(tunings()),
            air: Mutex::default(),
            radio_asker: bt::com::Asker::new(),
            starting: Mutex::default(),
            watching: AtomicBool::new(false),
            was_off: AtomicBool::new(false),
            news: Default::default(),
            over: AtomicBool::new(false),
            usb_read: AtomicBool::new(false),
            air_read: AtomicBool::new(false),
            looked: AtomicBool::new(false),
            left: Mutex::default(),
            arrived: Mutex::default(),
        });
        let me = Arc::downgrade(&w);
        let _ = std::thread::Builder::new().name("usb-watch".into()).spawn(move || {
            let mut looks = 0u32;
            while let Some(w) = me.upgrade().filter(|w| !w.over.load(Relaxed)) {
                let _ = pipe::guarded(|| w.look());
                w.usb_read.store(true, Relaxed);
                // it closes by itself when nobody mirrors for long, and then the cable is used again
                if lock(&w.receiver).as_ref().is_some_and(|r| r.status().state == airplay::State::Off) {
                    let _ = pipe::guarded(|| w.stop_wireless());
                }
                w.tell();
                w.aim();
                looks += 1;
                if looks.is_multiple_of(10) {
                    let _ = pipe::guarded(|| w.drop_dead_links());
                    let _ = pipe::guarded(|| w.reach());
                }
                w.changed(LOOK);
            }
        });
        // a phone that was paired before finds this PC by itself; a new user is asked first
        if !w.links.all().is_empty() {
            let me = Arc::downgrade(&w);
            let _ = std::thread::Builder::new().name("bt-start".into()).spawn(move || {
                let _ = pipe::guarded(|| me.upgrade().map(|w| w.air_up()));
                me.upgrade().inspect(|w| w.air_read.store(true, Relaxed));
            });
        } else {
            w.air_read.store(true, Relaxed);
        }
        w
    }

    fn tell(&self) {
        *lock(&self.news.0) += 1;
        self.news.1.notify_all();
    }

    fn services(&self, udid: &str) -> Arc<Services> {
        let make = || {
            let apples = device::Mux::new(APPLE_MUX.into(), Arc::new(device::OnThisPc)).wifi(self.wifi.clone()).asked(self.asked.clone()).apple(APPLE_ASKS);
            Arc::new(Services { ours: device::Mux::default().wifi(self.wifi.clone()).asked(self.asked.clone()).phone(udid), apples: apples.phone(udid), on_apple: AtomicBool::new(false) })
        };
        lock(&self.services).entry(udid.into()).or_insert_with(make).clone()
    }

    /// Reads USB, keeps csmuxd up while a phone is on our driver, and asks each new phone who it is.
    fn look(&self) {
        let found: Vec<_> = driver::present_phones()
            .into_iter()
            .map(|(d, _)| {
                let mode = if driver::bound(&d) {
                    Some(UsbMode::Control)
                } else if d.service.is_empty() || !pnp::status(&d.instance_id).ok() {
                    None
                } else {
                    Some(UsbMode::Apple)
                };
                (d.instance_id, mode)
            })
            .collect();
        if found.iter().any(|f| f.1 == Some(UsbMode::Control)) {
            self.muxd_up();
        } else {
            // csmuxd serves nobody now, whoever runs it
            self.foreign.store(false, Relaxed);
        }
        let (before, asks) = {
            let mut v = lock(&self.plugged);
            let before: Vec<_> = v.iter().map(|p| p.seen.clone()).collect();
            let n = v.len();
            v.retain(|p| found.iter().any(|f| f.0 == p.instance));
            if v.len() < n {
                *lock(&self.left) = Some(Instant::now());
            } else if found.len() > v.len() {
                (*lock(&self.left), *lock(&self.arrived)) = (None, Some(Instant::now()));
            }
            for (instance, mode) in found {
                let i = v.iter().position(|p| p.instance == instance).unwrap_or_else(|| {
                    v.push(Plugged { seen: Seen { udid: udid_of(&instance), cable: true, ..Seen::default() }, instance, asked: None, refused: 0 });
                    v.len() - 1
                });
                if v[i].seen.mode != mode {
                    (v[i].seen.mode, v[i].asked, v[i].refused) = (mode, None, 0);
                }
            }
            // a phone that told us everything isn't asked again until it moves
            let due = |p: &Plugged| p.seen.mode.is_some() && (p.seen.trusted != Some(true) || p.seen.name.is_empty()) && p.asked.is_none_or(|t| t.elapsed() > if p.seen.trusted.is_none() { Duration::from_millis(500) } else { Duration::from_secs(3) });
            let asks: Vec<_> = v.iter_mut().filter(|p| due(p)).map(|p| { p.asked = Some(Instant::now()); (p.seen.udid.clone(), p.seen.mode) }).collect();
            (before, asks)
        };
        for s in &self.scan() {
            self.services(&s.udid).on_apple.store(s.mode == Some(UsbMode::Apple), Relaxed);
        }
        for (udid, mode) in asks {
            let s = self.services(&udid);
            if mode == Some(UsbMode::Apple) && !setup::apple::usbmux_running() {
                // nobody can ask it now, so trust can't be what is waited for: it goes on once our driver has the phone
                if let Some(p) = lock(&self.plugged).iter_mut().find(|p| p.seen.udid == udid && p.seen.trusted == Some(false)) {
                    tracing::info!("trust: Apple's service stopped running, so nobody asks this phone for now");
                    p.seen.trusted = None;
                }
                continue;
            }
            let who = s.now().basics().ok();
            let trusted = s.now().trusted().ok();
            if let Some(p) = lock(&self.plugged).iter_mut().find(|p| p.seen.udid == udid) {
                if let Some(f) = who {
                    (p.seen.name, p.seen.model, p.seen.ios) = (f.name, f.model, f.ios);
                }
                // one refusal may be a connection that was just coming up
                p.refused = if trusted == Some(false) { p.refused.saturating_add(1) } else { 0 };
                p.seen.trusted = match trusted {
                    Some(false) if p.refused < 2 => p.seen.trusted,
                    Some(t) => Some(t),
                    None => p.seen.trusted,
                };
            }
            if trusted == Some(true) {
                lock(&self.trusting).remove(&udid);
                match s.now().host_state() {
                    Ok(h) => tracing::info!("trust: the phone accepts our pair record. It says: host attached {:?}, trusted host attached {:?}, an untrusted host left its id: {}", h.attached, h.trusted, h.untrusted_host),
                    Err(e) => tracing::info!("trust: the phone accepts our pair record, but doesn't say more: {}", e.detail),
                }
                if let Some(l) = s.now().facts().ok().and_then(|f| f.language) {
                    lock(&self.languages).insert(udid.clone(), l);
                }
                self.guard(&udid);
            }
        }
        let after: Vec<_> = lock(&self.plugged).iter().map(|p| p.seen.clone()).collect();
        {
            let mut air = lock(&self.air);
            for l in self.links.all() {
                let near = after.iter().any(|s| s.udid == l.udid);
                air.signs.entry(l.device_id.clone()).or_default().note(Event::Near(near), Instant::now());
            }
        }
        if before != after {
            let states: Vec<_> = after.iter().map(|s| format!("driver {:?}, trusted {:?}", s.mode, s.trusted)).collect();
            tracing::info!("usb: {} phone(s) [{}], Apple's service {}", after.len(), states.join("; "), if setup::apple::usbmux_running() { "runs" } else { "does not run" });
            self.tell();
        }
    }

    /// Answers the pairing request of the phone's classic half, so Windows shows no question of its own.
    fn guard(&self, udid: &str) {
        let Some(l) = self.links.of_phone(udid) else { return };
        if lock(&self.air).guards.contains_key(udid) {
            return;
        }
        let addr = self.services(udid).facts().ok().and_then(|f| f.bluetooth_address).and_then(|a| bt::addr::BtAddr::parse(&a));
        let Some(addr) = addr else { return };
        let (me, id) = (self.me.clone(), l.device_id.clone());
        let g = bt::authguard::AuthGuard::start(addr.0, &l.device_id, move || {
            if let Some(w) = me.upgrade() {
                w.sign(&id, Event::ClassicRequest);
            }
        });
        if let Ok(g) = g {
            lock(&self.air).guards.insert(udid.into(), g);
        }
    }

    /// The user removed a phone in Windows' own settings: it has to pair again, not just to listen.
    fn drop_dead_links(&self) {
        let Some(r) = lock(&self.air).radio.clone() else { return };
        let here: Vec<_> = r.phones().iter().map(|id| self.canonical(id)).collect();
        for l in self.links.all().into_iter().filter(|l| !here.contains(&l.device_id)) {
            let id = l.device_id.clone();
            if bt::com::on_mta_thread(move || bt::bond::is_bonded(&id)).flatten() == Some(false) {
                self.set_link(&l.udid, None);
            }
        }
    }

    fn muxd_up(&self) {
        let mut m = lock(&self.muxd);
        if self.over.load(Relaxed) || m.as_ref().is_some_and(Muxd::runs) {
            return;
        }
        *m = None;
        // whoever holds the port serves the phone, and it isn't us
        let taken = std::net::TcpListener::bind(("127.0.0.1", usb::csmuxd::PORT)).is_err();
        self.foreign.store(taken, Relaxed);
        if taken {
            return;
        }
        match Muxd::start() {
            Ok(x) => *m = Some(x),
            Err(e) => tracing::warn!("csmuxd did not start: {e}"),
        }
    }

    fn instance(&self, udid: &str) -> Result<String> {
        lock(&self.plugged).iter().find(|p| p.seen.udid == udid).map(|p| p.instance.clone()).ok_or_else(|| Error::new(Code::NoPhone, "The iPhone is not on USB").user("Connect the iPhone to this PC"))
    }

    // Wi-Fi

    /// The phone that mirrors now, and its id here.
    fn mirroring(&self) -> Option<(Arc<airplay::Receiver>, airplay::Phone, String)> {
        let r = lock(&self.receiver).clone()?;
        let s = r.status();
        // a lock ends mirroring
        if !matches!(s.state, airplay::State::Live | airplay::State::Still | airplay::State::Stalled) {
            return None;
        }
        let p = s.phone?;
        let id = lock(&self.aliases).get(&p.id).cloned().unwrap_or_else(|| format!("wifi-{}", p.id));
        Some((r, p, id))
    }

    fn air_source(r: &Arc<airplay::Receiver>) -> eyes::Source {
        let r = Arc::downgrade(r);
        eyes::Source::Wireless(eyes::Wireless::new(move || match r.upgrade() {
            Some(r) => Box::new(r.source()),
            None => Box::new(Gone),
        }))
    }

    /// Points each camera at what its phone sends now: the receiver while it mirrors, else the cable. A change waits
    /// for a picture and goes back without one, so it runs on a thread of its own.
    fn aim(&self) {
        let now = self.mirroring();
        let wanted = |udid: &String| now.as_ref().is_some_and(|m| m.2 == *udid);
        let cabled = |udid: &String| lock(&self.plugged).iter().any(|p| p.seen.udid == *udid && p.seen.mode == Some(UsbMode::Control));
        let receiving = lock(&self.receiver).is_some();
        let on_air = lock(&self.on_air).clone();
        let off: Vec<_> = lock(&self.cameras)
            .iter()
            .filter(|(u, _)| wanted(u) != on_air.contains(*u))
            // a phone that is silent stays with the receiver until the user goes back to the cable
            .filter(|(u, _)| wanted(u) || !receiving && cabled(u))
            .map(|(u, c)| (u.clone(), c.clone()))
            .collect();
        if off.is_empty() || self.aiming.swap(true, Relaxed) {
            return;
        }
        let me = self.me.clone();
        let spawned = std::thread::Builder::new().name("camera-switch".into()).spawn(move || {
            let Some(w) = me.upgrade() else { return };
            let _ = pipe::guarded(|| {
                for (udid, c) in off {
                    match &now {
                        Some((r, _, id)) if *id == udid => match c.switch(Windows::air_source(r), COMES) {
                            Ok(()) => drop(lock(&w.on_air).insert(udid)),
                            Err(e) => {
                                tracing::warn!("no picture over Wi-Fi, back to the cable: {}", e.detail);
                                w.stop_wireless();
                            }
                        },
                        _ => match c.switch(eyes::Source::Usb(udid.clone()), COMES) {
                            Ok(()) => drop(lock(&w.on_air).remove(&udid)),
                            Err(e) => tracing::warn!("no picture over the cable: {}", e.detail),
                        },
                    }
                }
            });
            w.aiming.store(false, Relaxed);
            w.tell();
        });
        if spawned.is_err() {
            self.aiming.store(false, Relaxed);
        }
    }

    /// Which phone answers over Wi-Fi without its cable. Asks the network, so not often.
    fn reach(&self) {
        // the lock ended mirroring: what was found before still tells when it is unlocked
        if lock(&self.receiver).as_ref().is_some_and(|r| r.status().state == airplay::State::Locked) {
            return;
        }
        let far = self.mirroring().map(|m| m.2).filter(|id| self.wifi.is_on() && !id.starts_with("wifi-"));
        let far = far.filter(|id| matches!(self.services(id).ours.over(), Ok(device::Over::Wifi)));
        *lock(&self.by_wifi) = far.into_iter().collect();
    }

    /// The hand in use for a phone, if there is one.
    fn hand_of(&self, udid: &str) -> Option<Arc<Hand>> {
        let bond = self.links.of_phone(udid)?.device_id;
        lock(&self.air).hands.iter().find(|(id, _)| self.canonical(id) == bond).map(|(_, h)| h.clone())
    }

    /// What is saved for this phone. The hands may use more than that, which nobody has proven yet.
    fn saved(&self, udid: &str, now: &Tuning) -> Tuning {
        lock(&self.tunings).get(udid).cloned().unwrap_or_else(|| now.with_built_in_ways())
    }

    fn save_tuning(&self, udid: &str, t: Tuning) {
        let mut all = lock(&self.tunings);
        all.insert(udid.into(), t);
        save_tunings(&all);
    }

    // Bluetooth

    fn sign(&self, id: &str, e: Event) {
        lock(&self.air).signs.entry(self.canonical(id)).or_default().note(e, Instant::now());
        self.tell();
    }

    /// Windows' id for a bond changes with the PC's radio; the link's id names the phone.
    fn canonical(&self, id: &str) -> String {
        self.links.of_device(id).map_or_else(|| id.into(), |l| l.device_id)
    }

    fn air_up(&self) {
        if self.over.load(Relaxed) {
            return;
        }
        let me = self.me.clone();
        let start = || {
            let r = input::Radio::start(move |e| {
                if let Some(w) = me.upgrade() {
                    w.on_radio(e);
                }
            });
            r.map(Arc::new).map_err(|e| {
                tracing::warn!("Bluetooth did not start: {}", e.detail);
                match bt::hid::ble::on_winrt(bt::hid::ble::get_adapter_info) {
                    Err(bt::hid::error::BleHidError::NoAdapter) => Radio::Missing,
                    Ok(a) if a.powered_on && !a.peripheral_supported => Radio::NoPeripheral,
                    _ => Radio::Off,
                }
            })
        };
        once::start(&self.starting, &self.air, || !self.over.load(Relaxed), |a| &mut a.radio, start, |a, trouble| a.trouble = trouble);
        self.watch_radio();
        self.tell();
    }

    /// Bluetooth can be turned off in Windows at any time, and back on.
    fn watch_radio(&self) {
        if lock(&self.air).radio.is_none() || self.watching.swap(true, Relaxed) {
            return;
        }
        let me = self.me.clone();
        let watched = bt::com::on_mta_thread(move || {
            let changed = move |on| {
                if let Some(w) = me.upgrade() {
                    w.radio_switched(on);
                }
            };
            // for as long as the process lives
            bt::adapter::subscribe_radio_state(changed).map(|s| s.map(std::mem::forget))
        });
        if !matches!(watched, Some(Ok(Some(())))) {
            tracing::warn!("Bluetooth's switch can't be watched");
        }
    }

    fn radio_switched(&self, on: bool) {
        if back(&self.was_off, on) {
            let Some(r) = lock(&self.air).radio.clone() else { return };
            // not on the thread that Windows tells it on: publishing waits for the server
            std::thread::spawn(move || {
                if let Err(e) = r.publish(false).and_then(|()| r.publish(true)) {
                    tracing::warn!("Bluetooth is back on, but the services weren't published: {}", e.detail);
                }
            });
        }
        self.tell();
    }

    fn on_radio(&self, e: RadioEvent) {
        let now = Instant::now();
        let mut gone = None;
        {
            let mut air = lock(&self.air);
            let note = |air: &mut Air, id: &str, e| air.signs.entry(self.canonical(id)).or_default().note(e, now);
            match e {
                RadioEvent::Reading { device_id } => note(&mut air, &device_id, Event::Trying),
                RadioEvent::NoBond { device_id } => note(&mut air, &device_id, Event::NoBond),
                RadioEvent::PairAsked { code, .. } => air.code = code,
                RadioEvent::PairFailed { .. } => air.code = None,
                RadioEvent::Paired { device_id } => {
                    air.code = None;
                    let id = self.canonical(&device_id);
                    air.signs.remove(&id);
                    // its inbox gave up on the old bond, and starts again with the new one
                    gone = air.inboxes.remove(&id);
                    *air.pairings.entry(id.clone()).or_default() += 1;
                    // the phone paired anew: the pointer has to prove again whose bond this is
                    let _ = self.links.paired(&device_id);
                    if let Some(g) = self.links.of_device(&device_id).and_then(|l| air.guards.get(&l.udid)) {
                        g.hold(false);
                    }
                    let id = self.canonical(&device_id);
                    if !air.paired.contains(&id) {
                        air.paired.push(id);
                    }
                }
                RadioEvent::Subscribed { device_id } => *air.connects.entry(self.canonical(&device_id)).or_default() += 1,
                RadioEvent::Lost { .. } => {}
            }
        }
        // ends a thread, so outside the lock
        drop(gone);
        self.tell();
    }
}

impl Windows {
    /// Changes the driver and waits until Windows shows it.
    fn switch(&self, udid: &str, mode: UsbMode) -> Result<()> {
        let instance = self.instance(udid)?;
        if pnp::device(&instance).is_some_and(|d| driver::shared_with_wsl(&d)) {
            return Err(Error::new(Code::PhoneInUse, "This phone is shared with WSL through usbipd").user("Run `usbipd unbind` for the iPhone, then try again"));
        }
        lock(&self.owned).retain(|o| o != udid);
        match mode {
            UsbMode::Control => {
                self.helper.bind(&instance)?;
                lock(&self.owned).push(udid.into());
            }
            UsbMode::Apple => {
                // csmuxd's open handle would block the switch
                usb::csmuxd::set_wsl_hold(Some(udid.into()));
                let r = self.helper.release(&instance);
                usb::csmuxd::set_wsl_hold(None);
                r?;
            }
        }
        let end = Instant::now() + SWITCHED;
        loop {
            self.look();
            let there = self.scan().iter().any(|s| s.udid == udid && s.mode == Some(mode));
            let half = there && mode == UsbMode::Apple && driver::half_switched(&instance);
            if there && !half {
                return Ok(());
            }
            if Instant::now() > end && half {
                return Err(Error::new(Code::UsbSwitchFailed, "The phone is on Apple's driver, but a part of it is missing, so iTunes and Apple Devices may not see the phone").user("Unplug the iPhone, plug it in again, and switch once more"));
            }
            if Instant::now() > end {
                return Err(Error::new(Code::UsbSwitchFailed, "The phone did not come back after the driver change").user("Unplug the iPhone and plug it in again"));
            }
            self.changed(Duration::from_millis(200));
        }
    }
}

impl Host for Windows {
    fn scan(&self) -> Vec<Seen> {
        let mut v: Vec<Seen> = lock(&self.plugged).iter().map(|p| p.seen.clone()).collect();
        if let Some((_, p, id)) = self.mirroring() {
            match v.iter_mut().find(|s| s.udid == id) {
                Some(s) => s.wireless = true,
                None => v.push(Seen { services: lock(&self.by_wifi).contains(&id), udid: id, name: p.name, model: p.model, ios: p.ios, wireless: true, ..Seen::default() }),
            }
        }
        v
    }

    fn by_wifi(&self, udid: &str) -> bool {
        lock(&self.by_wifi).contains(udid)
    }

    fn wireless(&self) -> Option<Wireless> {
        let r = lock(&self.receiver).clone();
        if r.is_none() && std::env::var(WIRELESS_ENV).as_deref() != Ok("1") {
            return None;
        }
        let allowed = std::env::current_exe().is_ok_and(|e| airplay::firewall::allowed(&e, false));
        let status = r.as_ref().map(|r| r.status());
        Some(Wireless {
            running: r.is_some(),
            allowed,
            locked: status.as_ref().is_some_and(|s| s.state == airplay::State::Locked),
            name: status.as_ref().map(|s| s.name.clone()).unwrap_or_default(),
            step: status.and_then(|s| {
                let shut = !s.open && matches!(s.state, airplay::State::Waiting | airplay::State::Lost(_));
                Some(s.user_action()? + if shut { SHUT } else { "" })
            }),
        })
    }

    fn start_wireless(&self, cabled: &[String]) -> Result<()> {
        if !self.wireless().is_some_and(|w| w.allowed) {
            self.helper.allow_wireless()?;
        }
        for udid in cabled {
            // without it the screen still works, only the services need the cable
            if let Err(e) = self.services(udid).now().allow_wifi(true) {
                tracing::warn!("device services stay on the cable: {}", e.detail);
            }
        }
        let r = airplay::Receiver::start(airplay::Config::default())?;
        *lock(&self.receiver) = Some(Arc::new(r));
        self.wifi.turn(true);
        self.tell();
        Ok(())
    }

    fn pair_wireless(&self) {
        if let Some(r) = &*lock(&self.receiver) {
            r.pair();
        }
    }

    fn stop_wireless(&self) {
        let r = lock(&self.receiver).take();
        if let Some(r) = &r {
            // the phone would go on mirroring to nobody, and the cable stays silent meanwhile
            r.hang_up();
        }
        self.wifi.turn(false);
        lock(&self.by_wifi).clear();
        drop(r);
        self.tell();
    }

    fn kept(&self, udid: &str) -> Kept {
        lock(&self.kept).get(udid).cloned().unwrap_or_default()
    }

    fn keep(&self, udid: &str, k: Kept) -> bool {
        let mut all = lock(&self.kept);
        if all.get(udid) == Some(&k) {
            return true;
        }
        let mut new = all.clone();
        new.insert(udid.into(), k);
        let saved = save(PHONES, &new);
        if saved {
            *all = new;
        }
        saved
    }

    fn pairings(&self, bond: &str) -> u64 {
        lock(&self.air).pairings.get(bond).copied().unwrap_or(0)
    }

    fn connection(&self, bond: &str) -> u64 {
        lock(&self.air).connects.get(bond).copied().unwrap_or(0)
    }

    fn same_phone(&self, id: &str, udid: &str) {
        if let Some(air) = id.strip_prefix("wifi-") {
            {
                let mut all = lock(&self.aliases);
                all.insert(air.into(), udid.into());
                save("wireless.json", &*all);
            }
            // the receiver has one reader at a time: the camera of the phone's old id makes room
            let old = lock(&self.cameras).remove(id);
            if let Some(c) = old {
                c.stop();
            }
            lock(&self.on_air).remove(id);
            self.aim();
        }
        self.tell();
    }

    fn first_look(&self, most: Duration) {
        let end = Instant::now() + most;
        let done = || {
            let seen = self.scan();
            let asked = seen.iter().all(|s| s.trusted.is_some() || s.mode != Some(UsbMode::Control));
            // a phone that is here and paired takes about a second to listen
            let listening = self.links.all().iter().all(|l| !seen.iter().any(|s| s.udid == l.udid) || self.bonds().iter().any(|b| b.id == l.device_id && b.listening));
            self.usb_read.load(Relaxed) && self.air_read.load(Relaxed) && asked && listening
        };
        if self.looked.load(Relaxed) {
            return;
        }
        while !done() && Instant::now() < end {
            self.changed(Duration::from_millis(50));
        }
        self.looked.store(true, Relaxed);
    }

    fn coming_back(&self) -> bool {
        // its mode and its trust are read again before it can be used
        let asked = lock(&self.plugged).iter().all(|p| p.seen.mode.is_some() && p.seen.trusted.is_some());
        lock(&self.left).is_some_and(|t| t.elapsed() < crate::BACK) || !asked && self.looked.load(Relaxed) && lock(&self.arrived).is_some_and(|t| t.elapsed() < crate::BACK)
    }

    fn changed(&self, most: Duration) {
        let g = lock(&self.news.0);
        let n = *g;
        let _ = self.news.1.wait_timeout_while(g, most, |v| *v == n);
    }

    fn in_use(&self) -> Option<String> {
        self.foreign.load(Relaxed).then(|| "Another program that mirrors iPhones".into())
    }

    fn trust(&self, udid: &str) -> Result<()> {
        tracing::debug!("trust: setup wants this phone to trust the PC");
        let waiting = |what: &str| Err(Error::new(Code::NotTrusted, what.to_owned()));
        let now = self.services(udid).now().pair(TRUST_WAIT)?;
        let stands = match now {
            device::Pairing::Apple => Trusting::Apple,
            device::Pairing::Locked => Trusting::Locked,
            device::Pairing::Denied => Trusting::Denied,
            device::Pairing::Paired | device::Pairing::Pending => Trusting::Asked,
        };
        lock(&self.trusting).insert(udid.into(), stands);
        let r = match now {
            device::Pairing::Paired => Ok(()),
            device::Pairing::Pending => waiting("The phone shows its Trust question"),
            device::Pairing::Apple => waiting("Apple's software asks on the phone"),
            device::Pairing::Denied => waiting("Don't Trust was tapped on the phone"),
            device::Pairing::Locked => Err(crate::unit::locked()),
        };
        if r.is_ok() {
            if let Some(p) = lock(&self.plugged).iter_mut().find(|p| p.seen.udid == udid) {
                p.seen.trusted = Some(true);
            }
            self.tell();
        }
        r
    }

    fn trusting(&self, udid: &str) -> Trusting {
        lock(&self.trusting).get(udid).copied().unwrap_or_default()
    }

    fn trusts_us(&self, udid: &str) -> Result<bool> {
        self.services(udid).now().trusted()
    }

    fn ask_trust_again(&self, udid: &str) {
        self.services(udid).now().ask_again();
        lock(&self.trusting).remove(udid);
    }

    fn admin_ready(&self) -> bool {
        self.helper.admin() == Admin::Granted
    }

    fn admin_declined(&self) -> bool {
        self.helper.admin() == Admin::Declined
    }

    fn agree(&self) {
        self.helper.agree();
    }

    fn left_over(&self, udid: &str) -> bool {
        let ours = lock(&self.plugged).iter().any(|p| p.seen.udid == udid && p.seen.mode == Some(UsbMode::Control));
        ours && !lock(&self.owned).iter().any(|o| o == udid)
    }

    fn adopt(&self, udid: &str) -> Result<()> {
        // nothing changes on a phone that is on our driver already
        self.helper.bind(&self.instance(udid)?)?;
        lock(&self.owned).push(udid.into());
        Ok(())
    }

    fn on_phone_internet(&self, most: Duration) -> bool {
        let end = Instant::now() + most;
        loop {
            match net::through_phone() {
                Ok(Some(_)) => return true,
                Ok(None) => {}
                Err(e) => tracing::warn!("network: {e}"),
            }
            if Instant::now() >= end {
                return false;
            }
            std::thread::sleep(Duration::from_millis(300));
        }
    }

    fn adapter_off(&self) -> Option<&'static str> {
        net::turned_off().then_some(net::TURNED_OFF)
    }

    fn half_switched(&self, udid: &str) -> bool {
        self.instance(udid).is_ok_and(|i| driver::half_switched(&i))
    }

    fn set_mode(&self, udid: &str, mode: UsbMode) -> Result<()> {
        self.switch(udid, mode)
    }

    fn eyes(&self, udid: &str) -> Arc<dyn Eyes> {
        let mut all = lock(&self.cameras);
        if let Some(c) = all.get(udid) {
            return c.clone();
        }
        let source = match self.mirroring().filter(|m| m.2 == udid) {
            Some((r, ..)) => {
                lock(&self.on_air).insert(udid.into());
                Windows::air_source(&r)
            }
            None => eyes::Source::Usb(udid.into()),
        };
        let c = Arc::new(eyes::Camera::new(eyes::Config { source, notes: beside_links(UNFINISHED), ..eyes::Config::default() }));
        all.insert(udid.into(), c.clone());
        c
    }

    fn device(&self, udid: &str) -> Arc<dyn Device> {
        self.services(udid)
    }

    fn reader(&self, udid: &str) -> vision::Reader {
        let own = lock(&self.languages).get(udid).cloned();
        let all: Vec<&str> = own.iter().map(String::as_str).chain(["en-US"]).collect();
        vision::Reader::start(&all)
    }

    fn reads(&self, language: &str) -> bool {
        use windows::Globalization::Language;
        use windows::Media::Ocr::OcrEngine;
        let can = |l: &str| Language::CreateLanguage(&l.replace('_', "-").into()).and_then(|l| OcrEngine::IsLanguageSupported(&l));
        // no answer is no reason to warn
        bt::com::on_mta_thread({ let l = language.to_owned(); move || can(&l).unwrap_or(true) }).unwrap_or(true)
    }

    fn heat(&self, udid: &str, heat: Heat) {
        let c = lock(&self.cameras).get(udid).cloned();
        if let Some(c) = c {
            c.set_heat(match heat {
                Heat::Cold => eyes::Heat::Cold,
                Heat::Warm => eyes::Heat::Warm,
                Heat::Hot => eyes::Heat::Hot,
            });
        }
    }

    fn pc_name(&self) -> String {
        bt::com::on_mta_thread(bt::adapter::local_name).flatten().or_else(|| std::env::var("COMPUTERNAME").ok()).unwrap_or_else(|| "this PC".into())
    }

    fn radio(&self) -> Radio {
        // a radio that nobody needed yet is not a problem: setup starts it
        let (trouble, started) = {
            let air = lock(&self.air);
            (air.trouble, air.radio.is_some())
        };
        let now = started.then(|| self.radio_asker.ask(RADIO, bt::adapter::radio_state)?.ok()).flatten();
        radio_now(trouble, now)
    }

    fn radio_seen(&self) -> Option<Radio> {
        // asking starts nothing, so it's done for a radio that nobody needed yet, too
        let now = self.radio_asker.ask(RADIO, bt::adapter::radio_state).and_then(|r| r.ok());
        radio_seen(lock(&self.air).trouble, now)
    }

    fn advertise(&self, pairing: Option<Shows>) -> Result<()> {
        if pairing.is_some() {
            self.air_up();
        }
        match &lock(&self.air).radio {
            Some(r) => r.allow_pairing(pairing),
            None if pairing.is_some() => return Err(Error::new(Code::BluetoothUnavailable, "Bluetooth is not available on this PC").user("Turn on Bluetooth on this PC")),
            None => {}
        }
        Ok(())
    }

    fn pairing_code(&self) -> Option<String> {
        lock(&self.air).code.clone()
    }

    fn bonds(&self) -> Vec<Bond> {
        let (now, mut quiet) = {
            let air = lock(&self.air);
            (air.radio.as_ref().map(|r| r.phones()).unwrap_or_default(), air.paired.clone())
        };
        let mut v: Vec<Bond> = now.iter().map(|id| Bond { id: self.canonical(id), name: String::new(), listening: true }).collect();
        quiet.extend(self.links.all().into_iter().map(|l| l.device_id));
        for id in quiet {
            if !v.iter().any(|b| b.id == id) {
                v.push(Bond { id, name: String::new(), listening: false });
            }
        }
        v
    }

    fn hands(&self, bond: &str) -> Option<Arc<dyn Hands>> {
        let mut air = lock(&self.air);
        let radio = air.radio.clone()?;
        // the id the radio uses now, which is not the saved one after a change of adapter
        let id = radio.phones().into_iter().find(|id| self.canonical(id) == bond).unwrap_or_else(|| bond.into());
        let known = self.links.of_device(&id).and_then(|l| lock(&self.tunings).get(&l.udid).cloned());
        Some(air.hands.entry(id.clone()).or_insert_with(|| Arc::new(radio.hand(&id, known.unwrap_or_default()))).clone())
    }

    fn inbox(&self, bond: &str) -> Arc<dyn Messages> {
        let make = || {
            let (me, id) = (self.me.clone(), bond.to_owned());
            Arc::new(AncsInbox::start(bond, move |e| {
                let Some(w) = me.upgrade() else { return };
                match e {
                    InboxEvent::Subscribed => w.sign(&id, Event::Session),
                    InboxEvent::Failed => w.sign(&id, Event::AncsFailed),
                    InboxEvent::NoBond => w.sign(&id, Event::NoBond),
                    InboxEvent::SharingOff | InboxEvent::Lost => w.tell(),
                }
            }))
        };
        lock(&self.air).inboxes.entry(bond.into()).or_insert_with(make).clone()
    }

    fn fast_link(&self, bond: &str, on: bool) {
        let mut air = lock(&self.air);
        let old = if on {
            let Some(r) = air.radio.clone() else { return };
            let id = r.phones().into_iter().find(|id| self.canonical(id) == bond);
            id.and_then(|id| air.fast.insert(bond.into(), r.hold_fast(&id)))
        } else {
            air.fast.remove(bond)
        };
        drop(air);
        drop(old);
    }

    fn stale(&self, bond: &str) -> Option<String> {
        let mut air = lock(&self.air);
        let v = air.signs.get_mut(bond)?.verdict(Instant::now())?;
        // nothing pairs on records that are dead: the repair makes new ones
        if let Some(g) = self.links.of_device(bond).and_then(|l| air.guards.get(&l.udid)) {
            g.hold(true);
        }
        Some(v.as_str().into())
    }

    fn restart_advertising(&self) -> Result<()> {
        self.air_up();
        let r = lock(&self.air).radio.clone();
        let r = r.ok_or_else(|| Error::new(Code::BluetoothUnavailable, "Bluetooth is not available on this PC"))?;
        r.publish(false)?;
        r.publish(true)
    }

    fn restart_radio(&self) -> Result<()> {
        let old = lock(&self.air).radio.clone();
        if let Some(r) = &old {
            r.publish(false)?;
        }
        let done = bt::com::on_mta_thread(bt::adapter::restart_radio).unwrap_or_else(|| Err("Windows gave no answer. Turn Bluetooth off and on in the PC's Settings, or restart the PC".into()));
        done.map_err(|e| Error::new(Code::BluetoothUnavailable, format!("Bluetooth could not be restarted: {e}")))?;
        match old {
            Some(r) => r.publish(true),
            None => {
                self.air_up();
                Ok(())
            },
        }
    }

    fn forget(&self, udid: &str) -> Result<Vec<String>> {
        let link = self.links.of_phone(udid);
        let classic = self.services(udid).facts().ok().and_then(|f| f.bluetooth_address).and_then(|a| bt::addr::BtAddr::parse(&a)).map(|a| a.0);
        let bond = link.map(|l| l.device_id);
        let (hand, inbox, guard) = {
            let mut air = lock(&self.air);
            let b = bond.clone().unwrap_or_default();
            air.fast.remove(&b);
            air.signs.remove(&b);
            air.paired.retain(|p| *p != b);
            (air.hands.remove(&b), air.inboxes.remove(&b), air.guards.remove(udid))
        };
        // their threads end outside the lock
        drop((hand, inbox, guard));
        // finds pairings with the same name, which are only reported: two phones can share one
        let names = self.scan().into_iter().filter(|s| s.udid == udid && !s.name.is_empty()).map(|s| s.name).collect();
        let airs: Vec<String> = {
            let mut all = lock(&self.aliases);
            let airs = all.iter().filter(|(_, u)| *u == udid).map(|(a, _)| a.clone()).chain(udid.strip_prefix("wifi-").map(str::to_owned)).collect();
            all.retain(|_, u| u != udid);
            save("wireless.json", &*all);
            airs
        };
        let receiver = lock(&self.receiver).clone();
        for air in airs {
            match &receiver {
                Some(r) => r.forget_phone(&air),
                None => airplay::forget_phone(None, &air).unwrap_or_else(|e| tracing::warn!("the phone's pairing over Wi-Fi stays: {e}")),
            }
        }
        let phone = bt::bond::Selected { device_id: bond, classic, names };
        let r = bt::bond::forget(&phone, &self.links.others(udid));
        if r.errors.is_empty() { Ok(r.left.into_iter().map(|l| l.1).collect()) } else { Err(Error::new(Code::BondStale, format!("Windows kept a record of the phone: {}", r.errors.join("; "))).user("Remove the iPhone in Windows' Bluetooth settings")) }
    }

    fn missing_file(&self) -> Option<Missing> {
        const AGAIN: &str = "Install iphone-mcp again";
        if driver::libusb_dir().is_none() {
            return Some(Missing { what: "iphone-mcp is not installed completely: the driver package libusb-win32 1.4.0.2 is not next to it".into(), step: AGAIN });
        }
        let _ = setup::copy_libusb0_dll(&Default::default(), &winbase::setup::Log::new());
        let e = usb::libusb0::load().err()?;
        if winbase::dll::has_runtime() {
            return Some(Missing { what: format!("iphone-mcp is not installed completely: {e}"), step: AGAIN });
        }
        let what = "Windows on this PC lacks Microsoft's Visual C++ runtime (VCRUNTIME140.dll), and libusb0.dll can't be loaded without it".into();
        Some(Missing { what, step: "Install Microsoft's \"Visual C++ v14 Redistributable\" for x64 from https://aka.ms/vs/17/release/vc_redist.x64.exe, then try again" })
    }

    fn fit(&self, udid: &str, width: u32, height: u32) {
        if lock(&self.tunings).contains_key(udid) {
            return;
        }
        // before the pointer test nobody knows whose hand it is, and the defaults have to do
        if let Some(h) = self.hand_of(udid) {
            let t = Tuning { swap_ctrl_cmd: h.tuning().swap_ctrl_cmd, ..Tuning::for_screen(width, height) };
            h.set_tuning(t.clone());
            self.save_tuning(udid, t);
        }
    }

    fn learned(&self, udid: &str, what: &str) {
        let Some(now) = self.hand_of(udid).map(|h| h.tuning()) else { return };
        let mut t = self.saved(udid, &now);
        match what {
            "home" => t.home = now.home,
            "spotlight" => t.spotlight = now.spotlight,
            _ => return,
        }
        self.save_tuning(udid, t);
    }

    fn swapped(&self, udid: &str) -> Option<bool> {
        self.hand_of(udid)?.tuning().swap_ctrl_cmd
    }

    fn set_swapped(&self, udid: &str, yes: bool) {
        if let Some(h) = self.hand_of(udid) {
            h.set_tuning(Tuning { swap_ctrl_cmd: Some(yes), ..h.tuning() });
            let t = Tuning { swap_ctrl_cmd: Some(yes), ..self.saved(udid, &h.tuning()) };
            self.save_tuning(udid, t);
        }
    }

    fn key_as(&self, udid: &str, chord: &str, swapped: bool) -> Result<()> {
        self.hand_of(udid).map_or_else(|| Err(Error::new(Code::PhoneNotReady, "The phone is not paired")), |h| h.key_as(chord, swapped))
    }

    fn know_apps(&self, bond: &str, names: Vec<(String, String)>) {
        if let Some(i) = lock(&self.air).inboxes.get(bond) {
            i.know_apps(names);
        }
    }

    fn one_time_code(&self, title: &str, body: &str) -> Option<String> {
        bt::code::find(title, body)
    }

    fn link(&self, udid: &str) -> Option<Link> {
        self.links.of_phone(udid).map(|l| Link { bond: l.device_id, verified: l.verified })
    }

    fn set_link(&self, udid: &str, link: Option<Link>) {
        let r = match &link {
            Some(l) => self.links.set(udid, &l.bond, l.verified),
            None => self.links.remove(udid),
        };
        if let Err(e) = r {
            tracing::warn!("the link of a phone was not saved: {e}");
        }
        if let Some(l) = link.filter(|l| l.verified) {
            // the pointer moved, so the bond works
            self.sign(&l.bond, Event::Session);
            self.guard(udid);
        }
        self.tell();
    }

    fn known(&self) -> Vec<String> {
        self.links.all().into_iter().map(|l| l.udid).collect()
    }

    fn shut_down(self: Arc<Self>) -> Vec<Step> {
        if self.over.swap(true, Relaxed) {
            return Vec::new();
        }
        let step = |name, shares, f: fn(&Windows)| {
            let w = self.clone();
            Step::new(name, shares, move || f(&w))
        };
        // taken out first and dropped with no lock held, as their threads report to `self`
        vec![
            // right after the keys: with the keyboard gone the phone lets go of whatever is left, and has its own back. Capture
            // takes 2.5 s to end, and up to its limit when it hangs
            step("bluetooth", BLUETOOTH, |w| {
                let radio = lock(&w.air).radio.take();
                // others may hold it still
                if let Some(r) = radio {
                    let _ = r.publish(false);
                }
            })
            .first(),
            step("hands", HANDS, |w| {
                let v = std::mem::take(&mut lock(&w.air).hands);
                drop(v);
            })
            .first(),
            step("notifications", NOTIFICATIONS, |w| {
                let air = std::mem::take(&mut *lock(&w.air));
                drop(air);
            }),
            step("wireless", WIRELESS, Windows::stop_wireless),
            step("cameras", CAMERAS, |w| {
                let v: Vec<_> = lock(&w.cameras).values().cloned().collect();
                v.iter().for_each(|c| c.stop());
            })
            .after(&["capture"]),
            // its handle has to be gone before Apple's driver can take the phone
            step("csmuxd", CSMUXD, |w| {
                let m = lock(&w.muxd).take();
                drop(m);
            })
            .after(&["capture", "cameras"]),
            // the phone stays on our driver, plugged in or not. On Apple's it is a network adapter too, and Windows may take
            // its internet for this PC's with nobody there to notice
            step("driver", DRIVER, |w| {
                if lock(&w.plugged).iter().any(|p| p.seen.mode == Some(UsbMode::Control)) {
                    tracing::info!("the phone stays on our driver until the user wants it back");
                }
                w.helper.apple_back();
                w.tell();
            })
            .after(&["capture", "cameras", "csmuxd"])
            .with_the_rest(),
        ]
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_not_saved_is_said() {
        let d = std::env::temp_dir().join(format!("iphone-mcp-save-{}", std::process::id()));
        let f = d.join("phones.json");
        assert!(save_to(&f, &1) && save_to(&f, &2));
        assert_eq!(std::fs::read(&f).unwrap(), b"2");
        // a file stands where the folder has to be
        assert!(!save_to(&f.join("phones.json"), &3));
        assert_eq!(std::fs::read(&f).unwrap(), b"2");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn csmuxd_can_start_again() {
        let quit = || logging::console::MUXD.quit() as i32;
        let ended = Muxd::with(quit).unwrap();
        while ended.runs() {
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(ended);
        let (tx, rx) = std::sync::mpsc::channel();
        let again = Muxd::with(move || {
            let _ = tx.send(quit());
            while quit() == 0 {
                std::thread::sleep(Duration::from_millis(5));
            }
            0
        });
        assert_eq!(rx.recv(), Ok(0), "it was told to quit before it began");
        // and still ends when it is asked to
        drop(again);
    }

    #[test]
    fn a_radio_switched_off_is_said_to_be_off_and_published_anew_when_back() {
        use bt::adapter::RadioState;
        assert_eq!(radio_now(None, Some(RadioState::Off)), Radio::Off);
        assert_eq!(radio_now(None, Some(RadioState::Absent)), Radio::Missing);
        assert_eq!(radio_now(None, Some(RadioState::On)), Radio::On);
        assert_eq!(radio_now(Some(Radio::NoPeripheral), None), Radio::NoPeripheral);
        // for the check-up no answer is no answer
        assert_eq!((radio_seen(None, None), radio_seen(None, Some(RadioState::Unknown))), (None, None));
        assert_eq!((radio_seen(None, Some(RadioState::On)), radio_seen(None, Some(RadioState::Off))), (Some(Radio::On), Some(Radio::Off)));
        assert_eq!(radio_seen(Some(Radio::NoPeripheral), None), Some(Radio::NoPeripheral));
        let was_off = AtomicBool::new(false);
        let told: Vec<_> = [true, false, false, true, true].map(|on| back(&was_off, on)).into();
        assert_eq!(told, [false, false, false, true, false]);
    }

    #[test]
    fn the_last_steps_fit_the_time_there_is() {
        use crate::ending::{CAPTURE, INPUT, SHARES};
        assert_eq!(INPUT + CAPTURE + NOTIFICATIONS + HANDS + BLUETOOTH + WIRELESS + CAMERAS + CSMUXD + DRIVER, SHARES);
    }

    #[test]
    fn a_udid_comes_from_the_usb_serial() {
        assert_eq!(udid_of(r"USB\VID_05AC&PID_12A8\0000811000012345000A001E"), "00008110-00012345000A001E");
        assert_eq!(udid_of(r"USB\VID_05AC&PID_12A8\ABCDEF0123456789ABCDEF0123456789ABCDEF01"), "abcdef0123456789abcdef0123456789abcdef01");
        assert_eq!(udid_of(""), "");
    }
}
