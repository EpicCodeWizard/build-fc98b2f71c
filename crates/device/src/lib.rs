//! What an attached iPhone answers over USB: facts, apps, logs, files, crash reports, power,
//! packets. [`Mux`] lists and watches phones on csmuxd, [`Phone`] is one of them and implements
//! [`phone::Device`]. With [`Wifi`] on, a phone without a cable is reached over the network.
//!
//! Every call blocks and may run at the same time as others. Not from inside a tokio task (use
//! `spawn_blocking`), and not from inside a callback of another call here. Callbacks run on the
//! calling thread, with `tracing` switched off.

mod afc;
mod air;
mod crash;
mod error;
mod files;
mod front;
mod guard;
mod home;
mod inspect;
mod link;
mod model;
mod overview;
mod pair;
mod pcap;
mod records;
mod running;
mod steps;
mod syslog;
mod trace;
mod wire;

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufWriter, Read, Seek, Write};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt;
use idevice::IdeviceError;
use idevice::diagnostics_relay::DiagnosticsRelayClient;
use idevice::house_arrest::HouseArrestClient;
use idevice::installation_proxy::InstallationProxyClient;
use idevice::lockdown::LockdownClient;
use idevice::notification_proxy::NotificationProxyClient;
use idevice::springboardservices::SpringBoardServicesClient;
use idevice::syslog_relay::SyslogRelayClient;
use idevice::usbmuxd::{Connection, UsbmuxdListenEvent};
use phone::{Battery, Facts, FileEntry, Storage, Switch};
use plist::{Dictionary, Value};
use proto::{AppInfo, Code, Result};
use tokio::io::AsyncReadExt;

use afc::{device_path, Afc, Stat};
pub use air::Wifi;
use airplay::lockdown::{DOMAIN, SWITCH};
use error::*;
pub use files::is_photo_path;
pub use front::FrontCounts;
use files::{copy, NewFile};
pub use home::{HomeScreen, Icon};
use link::{limit, once, quiet, run, runtime, socket, unless, Link, Route, Way};
pub use pair::{Asked, Pairing};
pub use overview::About;
pub use records::{OnThisPc, Records};

/// Between two looks at whether the phone knows this PC.
const AGAIN: Duration = Duration::from_millis(1200);
const ANSWER: Duration = Duration::from_secs(15);
/// Unpacking and checking a big app takes the phone minutes.
const INSTALL: Duration = Duration::from_secs(600);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Over {
    Cable,
    Wifi,
}

/// A phone that can be reached.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attached {
    pub udid: String,
    /// Changes with every replug. 0 over Wi-Fi.
    pub id: u32,
    pub over: Over,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Attached(Attached),
    /// Unplugged, or the USB link went away: a capture restart sends this, then `Attached`.
    /// The two ways are told apart: a phone may still be there over the other one.
    Detached(Attached),
}

/// What the phone thinks of the PC on its cable. None: it doesn't say.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HostState {
    pub attached: Option<bool>,
    pub trusted: Option<bool>,
    /// A PC that the phone doesn't trust left its id there. Which one is never read out.
    pub untrusted_host: bool,
}

/// The usbmux service phones are reached through.
#[derive(Clone)]
pub struct Mux {
    addr: SocketAddr,
    records: Arc<dyn Records>,
    grace: Duration,
    wifi: Option<Wifi>,
    apple: Option<Duration>,
    asked: Asked,
}

impl Default for Mux {
    /// csmuxd on this PC, with this Windows user's pair records.
    fn default() -> Mux {
        Mux::new(SocketAddr::from(([127, 0, 0, 1], usb::csmuxd::PORT)), Arc::new(OnThisPc))
    }
}

impl Mux {
    pub fn new(addr: SocketAddr, records: Arc<dyn Records>) -> Mux {
        Mux { addr, records, grace: Duration::from_secs(4), wifi: None, apple: None, asked: Asked::default() }
    }

    /// How long calls wait for a phone that is gone before they fail. Default 4 s, enough for a
    /// capture restart.
    pub fn grace(mut self, d: Duration) -> Mux {
        self.grace = d;
        self
    }

    /// Uses Wi-Fi for phones without a cable, while `w` is turned on. The cable goes first, and
    /// new calls go back to it once it is in again.
    pub fn wifi(mut self, w: Wifi) -> Mux {
        self.wifi = Some(w);
        self
    }

    /// This is the usbmux of Apple's software, which asks for trust by itself when a phone attaches. [`Phone::pair`]
    /// waits `most` for its pair record before it asks a question of its own.
    pub fn apple(mut self, most: Duration) -> Mux {
        self.apple = Some(most);
        self
    }

    /// Goes on with the questions of another Mux to the same phones.
    pub fn asked(mut self, a: Asked) -> Mux {
        self.asked = a;
        self
    }

    /// With Wi-Fi on, phones that this PC has a record for are looked for there too, which takes
    /// about 2 s if there are any without a cable.
    pub fn phones(&self) -> Result<Vec<Attached>> {
        run(async {
            let wifi = self.wifi.as_ref().filter(|w| w.is_on());
            let by_cable = match link::devices(self.addr).await {
                Ok(v) => v,
                // over Wi-Fi nobody needs csmuxd
                Err(_) if wifi.is_some() => Vec::new(),
                Err(e) => return Err(e.error()),
            };
            let mut v: Vec<Attached> = by_cable.into_iter().map(|d| Attached { udid: d.udid, id: d.device_id, over: Over::Cable }).collect();
            if let Some(w) = wifi {
                let rest: Vec<String> = self.records.known().into_iter().filter(|u| !v.iter().any(|a| a.udid == *u)).collect();
                v.extend(on_air(w, &*self.records, &rest).await);
            }
            Ok(v)
        })
    }

    /// Calls `on` on a thread of its own for every phone that is there now, comes or goes, until
    /// the result is dropped.
    pub fn watch(&self, mut on: impl FnMut(Event) + Send + 'static) -> Watch {
        let (tx, rx) = std::sync::mpsc::channel();
        let _ = std::thread::Builder::new().name("usbmux-watch".into()).spawn(move || rx.into_iter().for_each(&mut on));
        let mut tasks = vec![runtime().spawn(quiet(watch(self.addr, tx.clone())))];
        if let Some(w) = self.wifi.clone() {
            tasks.push(runtime().spawn(quiet(watch_air(w, self.records.clone(), tx))));
        }
        Watch(tasks)
    }

    /// Doesn't touch the phone.
    pub fn phone(&self, udid: &str) -> Phone {
        let route = Route { addr: self.addr, udid: udid.to_owned() };
        Phone { link: Arc::new(Link::new(route, self.records.clone(), self.grace, self.wifi.clone())), front: Default::default(), pairing: Mutex::default(), apple: self.apple, asked: self.asked.clone(), board: Default::default() }
    }
}

/// Stops watching when dropped.
pub struct Watch(Vec<tokio::task::JoinHandle<()>>);

impl Drop for Watch {
    fn drop(&mut self) {
        self.0.iter().for_each(|t| t.abort());
    }
}

/// Those of `udids` that answer over Wi-Fi.
async fn on_air(w: &Wifi, records: &dyn Records, udids: &[String]) -> Vec<Attached> {
    let all = udids.iter().map(async |u| w.answers(u, records).await.then(|| Attached { udid: u.clone(), id: 0, over: Over::Wifi }));
    futures::future::join_all(all).await.into_iter().flatten().collect()
}

async fn watch_air(w: Wifi, records: Arc<dyn Records>, tx: std::sync::mpsc::Sender<Event>) {
    /// A phone with its screen off answers now and then.
    const MISSES: u32 = 4;
    let mut here: HashMap<String, u32> = HashMap::new();
    loop {
        let on = w.is_on();
        let found = if on { on_air(&w, &*records, &records.known()).await } else { Vec::new() };
        for a in &found {
            if here.insert(a.udid.clone(), 0).is_none() {
                let _ = tx.send(Event::Attached(a.clone()));
            }
        }
        here.retain(|u, misses| {
            if !found.iter().any(|a| a.udid == *u) {
                *misses += 1;
            }
            let stays = on && *misses < MISSES;
            if !stays {
                let _ = tx.send(Event::Detached(Attached { udid: u.clone(), id: 0, over: Over::Wifi }));
            }
            stays
        });
        // looks at the switch often, at the network seldom
        for _ in 0..30 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            if w.is_on() != on {
                break;
            }
        }
    }
}

async fn watch(addr: SocketAddr, tx: std::sync::mpsc::Sender<Event>) {
    let mut here: HashMap<u64, Attached> = HashMap::new();
    loop {
        if let Ok(mut c) = link::mux(addr).await {
            if let Ok(mut events) = c.listen().await {
                while let Some(Ok(e)) = events.next().await {
                    let e = match e {
                        UsbmuxdListenEvent::Connected(d) if d.connection_type == Connection::Usb => {
                            let a = Attached { udid: d.udid, id: d.device_id, over: Over::Cable };
                            if here.insert(a.id.into(), a.clone()).as_ref() == Some(&a) {
                                continue;
                            }
                            Event::Attached(a)
                        }
                        UsbmuxdListenEvent::Disconnected(id) => match here.remove(&id) {
                            Some(a) => Event::Detached(a),
                            None => continue,
                        },
                        _ => continue,
                    };
                    let _ = tx.send(e);
                }
            }
        }
        for (_, a) in here.drain() {
            let _ = tx.send(Event::Detached(a));
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}

/// The switches that iOS has for computers, under Settings > Accessibility. iOS 11 and newer, by reports of others.
const ACCESSIBILITY: &str = "com.apple.Accessibility";

fn key(s: Switch) -> &'static str {
    match s {
        Switch::AssistiveTouch => "AssistiveTouchEnabledByiTunes",
        Switch::Zoom => "ZoomTouchEnabledByiTunes",
    }
}

async fn read_switch(l: &mut LockdownClient, s: Switch) -> std::result::Result<Option<bool>, IdeviceError> {
    // it comes as a number from some versions
    let on = |v: Value| v.as_boolean().or_else(|| v.as_signed_integer().filter(|n| matches!(n, 0 | 1)).map(|n| n == 1));
    Ok(told(l.get_value(Some(key(s)), Some(ACCESSIBILITY)).await)?.and_then(on))
}

/// None: no such value, a success without one, or not for us.
fn told(r: std::result::Result<Value, IdeviceError>) -> std::result::Result<Option<Value>, IdeviceError> {
    match r {
        Ok(v) => Ok(Some(v)),
        Err(IdeviceError::UnknownErrorType(e)) if e == "MissingValue" => Ok(None),
        Err(IdeviceError::UnexpectedResponse(_) | IdeviceError::GetProhibited) => Ok(None),
        Err(e) => Err(e),
    }
}

/// What the phone tells about Zoom besides its switch: names and values. Nobody has said which there are.
async fn read_zoom(l: &mut LockdownClient) -> std::result::Result<Vec<(String, Value)>, IdeviceError> {
    let all = told(l.get_value(None, Some(ACCESSIBILITY)).await)?.and_then(|v| v.into_dictionary()).unwrap_or_default();
    Ok(all.into_iter().filter(|(k, _)| k.to_ascii_lowercase().contains("zoom") && k != key(Switch::Zoom)).collect())
}

/// How far Zoom enlarges, if one of those values says it.
fn level(v: &[(String, Value)]) -> Option<f64> {
    let is = |k: &str| ["factor", "scale", "level", "magnif"].iter().any(|w| k.to_ascii_lowercase().contains(w));
    v.iter().filter(|(k, _)| is(k)).filter_map(|(_, v)| v.as_real().or_else(|| v.as_signed_integer().map(|n| n as f64))).reduce(f64::max)
}

/// One phone, attached or not. It finds its way back after a replug or a capture restart.
pub struct Phone {
    link: Arc<Link>,
    front: front::Slot,
    pairing: Mutex<Option<pair::Job>>,
    apple: Option<Duration>,
    asked: Asked,
    /// Kept open for `orientation`, which is asked before every touch. Opening it takes about 0.1 s.
    board: tokio::sync::Mutex<Option<SpringBoardServicesClient>>,
}

impl Phone {
    pub fn udid(&self) -> &str {
        &self.link.route.udid
    }

    /// Reads three values of lockdown, and changes none.
    pub fn host_state(&self) -> Result<HostState> {
        run(self.link.lockdown_by_cable(async |l| {
            let mut v = [const { None }; 3];
            for (v, k) in v.iter_mut().zip(["HostAttached", "TrustedHostAttached", "UntrustedHostBUID"]) {
                *v = match l.get_value(Some(k), None).await {
                    Ok(x) => Some(x),
                    // no such value, or not for us
                    Err(idevice::IdeviceError::UnknownErrorType(_) | idevice::IdeviceError::GetProhibited | idevice::IdeviceError::UnexpectedResponse(_)) => None,
                    Err(e) => return Err(e),
                };
            }
            let [attached, trusted, buid] = v;
            let yes = |v: Option<Value>| v.and_then(|v| v.as_boolean());
            Ok(HostState { attached: yes(attached), trusted: yes(trusted), untrusted_host: buid.is_some_and(|b| b.as_string().is_some_and(|s| !s.is_empty())) })
        }))
    }

    /// The way a call would take now.
    pub fn over(&self) -> Result<Over> {
        run(async {
            Ok(match self.link.way(false).await.map_err(Fail::error)? {
                Way::Cable(_) => Over::Cable,
                Way::Air(_) => Over::Wifi,
            })
        })
    }

    /// Lets this PC's records be used over Wi-Fi, or no longer. This changes a setting on the
    /// phone, for all computers it trusts, so only do it when the user asked for wireless. Needs
    /// the cable.
    pub fn allow_wifi(&self, on: bool) -> Result<()> {
        let now = run(self.link.lockdown_by_cable(async |l| {
            l.set_value(SWITCH, Value::Boolean(on), Some(DOMAIN)).await?;
            l.get_value(Some(SWITCH), Some(DOMAIN)).await
        }))?;
        if now.as_boolean() != Some(on) {
            return Err(refused("The iPhone did not take the setting for connections over Wi-Fi."));
        }
        Ok(())
    }

    /// What [`Phone::allow_wifi`] sets. Never set counts as no.
    pub fn wifi_allowed(&self) -> Result<bool> {
        let v = run(self.link.lockdown(async |l| match l.get_value(Some(SWITCH), Some(DOMAIN)).await {
            Err(idevice::IdeviceError::UnknownErrorType(e)) if e == "MissingValue" => Ok(Value::Boolean(false)),
            // a success without a value
            Err(idevice::IdeviceError::UnexpectedResponse(_)) => Ok(Value::Boolean(false)),
            r => r,
        }))?;
        Ok(v.as_boolean().unwrap_or(false))
    }

    /// One of the phone's own switches, as it says itself. None: it doesn't say, which is not the same as off.
    pub fn switch(&self, s: Switch) -> Result<Option<bool>> {
        run(self.link.lockdown(async |l| read_switch(l, s).await))
    }

    /// Turns this switch on or off, and nothing else. Needs the cable. Off also ends what the user turned on by hand, so
    /// read it first and only undo what was done here. Err after the phone took it and then said something else: read it
    /// again before anything more. Zoom isn't turned on if the phone says that it stands above 1x.
    pub fn set_switch(&self, s: Switch, on: bool) -> Result<()> {
        if s == Switch::Zoom && on {
            if let Some(x) = level(&self.zoom_values()?).filter(|x| *x > 1.0) {
                return Err(refused(format!("Zoom on this iPhone is set to {x} times, so turning it on would enlarge the screen.")));
            }
        }
        let now = run(self.link.lockdown_by_cable(async |l| {
            l.set_value(key(s), Value::Boolean(on), Some(ACCESSIBILITY)).await?;
            read_switch(l, s).await
        }))?;
        if now != Some(on) {
            return Err(refused(format!("The iPhone did not take the setting for {s:?}.")));
        }
        Ok(())
    }

    /// Names and values that the phone tells about Zoom besides its switch. Only read.
    pub fn zoom_values(&self) -> Result<Vec<(String, Value)>> {
        run(self.link.lockdown(read_zoom))
    }

    /// Name, model and iOS version, which a phone tells even a PC it doesn't trust, on the cable.
    pub fn basics(&self) -> Result<Facts> {
        if matches!(self.link.wifi().map(|_| self.over()), Some(Ok(Over::Wifi))) {
            let f = phone::Device::facts(self)?;
            return Ok(Facts { name: f.name, model: f.model, ios: f.ios, udid: f.udid, ..Facts::default() });
        }
        run(self.link.again(async || {
            let mut l = self.link.route.stranger().await?;
            let mut v = [const { String::new() }; 3];
            for (v, k) in v.iter_mut().zip(["DeviceName", "ProductType", "ProductVersion"]) {
                *v = limit(ANSWER, l.get_value(Some(k), None)).await?.into_string().unwrap_or_default();
            }
            let [name, model, ios] = v;
            Ok(Facts { name, model: model::name(&model).into(), ios, udid: self.udid().into(), ..Facts::default() })
        }))
    }

    /// Whether the phone accepts a pair record we have, asked now.
    pub fn trusted(&self) -> Result<bool> {
        let r = run(async {
            self.link.reset().await;
            self.link.lockdown(async |l| l.get_value(Some("ProductVersion"), None).await).await
        });
        match r {
            Ok(_) => Ok(true),
            Err(e) if e.code == Code::NotTrusted => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// The phone itself said twice, on one and the same attachment, that it doesn't know this PC. A capture restart
    /// makes the phone come back as new, and what it says meanwhile is no reason to put a question on its screen.
    fn refused_twice(&self) -> Result<bool> {
        let attached = || run(async { self.link.route.id().await.map_err(Fail::error) });
        let id = attached()?;
        if self.trusted()? {
            return Ok(false);
        }
        std::thread::sleep(AGAIN);
        if self.trusted()? {
            return Ok(false);
        }
        if attached()? != id {
            return Err(proto::Error { retryable: true, ..error(Code::DeviceError, "The iPhone just reconnected.") });
        }
        Ok(true)
    }

    /// Gets this PC trusted, waiting up to `wait` for the user. `Pending` and `Locked` keep going
    /// in the background: call again to wait on. The user gets one question at most, see [`Pairing`], and a pair record
    /// that Apple's software writes meanwhile ends the wait too. A phone that trusts us already isn't asked. Needs
    /// the cable otherwise: a phone can't start to trust a PC over Wi-Fi.
    pub fn pair(&self, wait: Duration) -> Result<Pairing> {
        let idle = self.pairing.lock().unwrap().is_none();
        if idle && !self.refused_twice()? {
            self.asked.clear(self.udid());
            return Ok(Pairing::Paired);
        }
        if idle && self.asked.denied(self.udid()) {
            tracing::debug!("trust: not asking, as Don't Trust was tapped");
            return Ok(Pairing::Denied);
        }
        if idle && self.link.wifi().is_some() {
            run(async { self.link.way(true).await.map_err(Fail::error) })?;
        }
        let start = || {
            let known = self.link.records.load(self.udid()).into_iter().filter_map(records::Record::parse).count();
            let why = if known == 0 { "there is no pair record" } else { "the phone refused every pair record, twice on one connection" };
            pair::Job::start(pair::Ask { route: self.link.route.clone(), records: self.link.records.clone(), asked: self.asked.clone(), apple: self.apple, why })
        };
        let step = {
            let mut job = self.pairing.lock().unwrap();
            job.get_or_insert_with(start).step()
        };
        let mut over = false;
        let r = run(async {
            let (r, done) = pair::Job::wait(step, wait).await;
            over = done;
            r
        });
        if over {
            *self.pairing.lock().unwrap() = None;
            match &r {
                Ok(p) => tracing::info!("trust: the question ended with {p:?}"),
                Err(e) => tracing::info!("trust: the question ended with an error, {:?}", e.code),
            }
        }
        r
    }

    /// The user tapped Don't Trust and changed their mind: the next [`Phone::pair`] may ask once more.
    pub fn ask_again(&self) {
        if self.asked.denied(self.udid()) {
            tracing::info!("trust: the user wants to be asked again");
            self.asked.clear(self.udid());
        }
    }

    /// Deletes our own pair record. One that Apple's software keeps stays.
    pub fn forget(&self) -> bool {
        *self.pairing.lock().unwrap() = None;
        self.asked.clear(self.udid());
        let gone = self.link.records.forget(self.udid());
        if let Some(w) = self.link.wifi() {
            w.forget(self.udid());
        }
        let _ = run(async {
            self.link.reset().await;
            Ok(())
        });
        gone
    }

    pub fn home_screen(&self) -> Result<HomeScreen> {
        run(self.link.again(async || {
            let mut s = self.springboard().await?;
            let v = limit(ANSWER, s.get_icon_state(Some("2"))).await?;
            home::layout(&v).ok_or_else(garbled)
        }))
    }

    /// An app's icon as PNG.
    pub fn app_icon(&self, bundle_id: &str) -> Result<Vec<u8>> {
        run(self.link.again(async || {
            let mut s = self.springboard().await?;
            limit(ANSWER, s.get_icon_pngdata(bundle_id.into())).await
        }))
    }

    /// Passes the names of these Darwin notifications as the phone posts them, until `stop`
    /// returns true.
    pub fn observe(&self, names: &[&str], on: &mut dyn FnMut(&str), stop: &dyn Fn() -> bool) -> Result<()> {
        run(self.link.again(async || {
            let mut s = NotificationProxyClient::new(self.link.plists("com.apple.mobile.notification_proxy").await?);
            limit(ANSWER, s.observe_notifications(names)).await?;
            while let Some(n) = unless(stop, s.receive_notification()).await {
                on(&n?);
            }
            Ok(())
        }))
    }

    /// The names behind `lock_notices`. None: listening from now on, again after each break.
    pub fn lock_names(&self, on: &mut dyn FnMut(Option<&str>), stop: &dyn Fn() -> bool) -> Result<()> {
        run(self.link.again(async || {
            let mut s = NotificationProxyClient::new(self.link.plists("com.apple.mobile.notification_proxy").await?);
            limit(ANSWER, s.observe_notifications(&LOCK_NOTICES.map(|n| n.0))).await?;
            on(None);
            while let Some(n) = unless(stop, s.receive_notification()).await {
                on(Some(&n?));
            }
            Ok(())
        }))
    }

    async fn springboard(&self) -> Result<SpringBoardServicesClient> {
        self.link.plists("com.apple.springboardservices").await.map(SpringBoardServicesClient::new)
    }

    async fn installer(&self) -> Result<InstallationProxyClient> {
        self.link.plists("com.apple.mobile.installation_proxy").await.map(InstallationProxyClient::new)
    }

    /// The media folder, or an app's shared documents.
    async fn files(&self, app: Option<&str>) -> std::result::Result<Afc, Fail> {
        let Some(app) = app else {
            return Afc::new(self.link.service("com.apple.afc").await?);
        };
        let h = HouseArrestClient::new(self.link.plists("com.apple.mobile.house_arrest").await?);
        match limit(ANSWER, h.vend_documents(app)).await {
            Ok(c) => Afc::new(c.idevice),
            Err(Fail::Final(e)) if e.code == Code::DeviceError && !e.retryable => Err(bad(format!("That app is not installed under exactly this bundle ID, or it does not share its files. {EXACT}")).into()),
            Err(e) => Err(e),
        }
    }

    async fn crash_files(&self) -> std::result::Result<Afc, Fail> {
        Afc::new(self.link.service("com.apple.crashreportcopymobile").await?)
    }

    async fn fetch(&self, path: &str, to: &Path, open: impl AsyncFn() -> std::result::Result<Afc, Fail>) -> Result<u64> {
        self.link.again(async || copy(&mut open().await?, path, to).await.map(|c| c.1)).await
    }

    /// What apps say about themselves: what [`app`] needs, and `more`.
    async fn browse(&self, system: bool, more: &[&str]) -> Result<Vec<Value>> {
        let want = ["CFBundleIdentifier", "CFBundleDisplayName", "CFBundleName", "CFBundleShortVersionString", "CFBundleVersion", "ApplicationType", "UIFileSharingEnabled", "SBAppTags", "CFBundleExecutable"];
        let mut o = Dictionary::new();
        o.insert("ApplicationType".into(), if system { "Any" } else { "User" }.into());
        o.insert("ReturnAttributes".into(), Value::Array(want.iter().chain(more).map(|s| Value::from(*s)).collect()));
        self.link
            .again(async || {
                let mut i = self.installer().await?;
                limit(Duration::from_secs(30), i.browse(Some(Value::Dictionary(o.clone())))).await
            })
            .await
    }

    /// Crash reports, newest first, with the folder they are in.
    async fn crash_list(&self) -> Result<Vec<(String, Stat)>> {
        // has the phone move fresh reports to where they can be read; the old ones do without
        if let Ok(d) = self.link.service("com.apple.crashreportmover").await {
            if let Ok(mut s) = socket(d) {
                let _ = tokio::time::timeout(Duration::from_secs(5), s.read_exact(&mut [0; 4])).await;
            }
        }
        let mut all = self
            .link
            .again(async || {
                let mut a = self.crash_files().await?;
                let (mut all, mut dirs) = (Vec::new(), vec![String::new()]);
                while let Some(dir) = dirs.pop() {
                    for (name, s) in a.list(&device_path(&dir)?).await? {
                        let name = format!("{dir}{name}");
                        if s.file {
                            all.push((name, s));
                        } else if s.dir && dir.matches('/').count() < 2 {
                            dirs.push(name + "/");
                        }
                    }
                }
                Ok(all)
            })
            .await?;
        all.sort_by_key(|(_, s)| std::cmp::Reverse(s.modified));
        Ok(all)
    }

    /// A request the phone acts on once. A drop before the answer is not hidden.
    async fn power(&self, f: impl AsyncFnOnce(&mut DiagnosticsRelayClient) -> std::result::Result<(), idevice::IdeviceError>) -> Result<()> {
        let mut d = DiagnosticsRelayClient::new(self.link.plists("com.apple.mobile.diagnostics_relay").await?);
        limit(ANSWER, f(&mut d)).await.map_err(once)
    }
}

/// A name from the phone, made safe for Windows.
fn windows_name(s: &str) -> String {
    let s: String = s.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect();
    let s = s.trim_end_matches([' ', '.']);
    // Windows allows 255, and a copy on its way has a longer name
    let s = match s.rsplit_once('.') {
        _ if s.chars().count() <= 200 => s.to_owned(),
        Some((a, b)) if b.chars().count() < 20 => a.chars().take(180).chain(['.']).chain(b.chars()).collect(),
        _ => s.chars().take(200).collect(),
    };
    let s = s.as_str();
    let stem = s.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let port = |p: &str| stem.strip_prefix(p).is_some_and(|n| n.chars().count() == 1 && "123456789¹²³".contains(n));
    if s.is_empty() || matches!(&*stem, "CON" | "PRN" | "AUX" | "NUL") || port("COM") || port("LPT") {
        return format!("_{s}");
    }
    s.to_owned()
}

/// A path under an app's documents, whether or not the caller named that folder.
fn app_path(app: Option<&str>, path: &str) -> Result<String> {
    let p = device_path(path)?;
    Ok(match app {
        Some(_) if p != "/Documents" && !p.starts_with("/Documents/") => format!("/Documents{}", p.trim_end_matches('/')),
        _ => p,
    })
}

fn entry(name: String, s: Stat) -> FileEntry {
    FileEntry { name, dir: s.dir, size: s.size, modified: s.modified.map(stamp) }
}

/// From nanoseconds since 1970.
fn stamp(n: i64) -> String {
    chrono::DateTime::from_timestamp_nanos(n).format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn int(d: &Dictionary, k: &str) -> Option<u64> {
    d.get(k)?.as_unsigned_integer()
}

fn text(d: &Dictionary, k: &str) -> Option<String> {
    d.get(k)?.as_string().map(str::to_owned)
}

fn facts(d: &Dictionary, language: Option<String>) -> Facts {
    let time = d.get("TimeIntervalSince1970").and_then(|v| v.as_real().or_else(|| v.as_signed_integer().map(|i| i as f64)));
    let east = d.get("TimeZoneOffsetFromUTC").and_then(|v| v.as_real().or_else(|| v.as_signed_integer().map(|i| i as f64)));
    let time = time.and_then(|t| {
        let zone = chrono::FixedOffset::east_opt(east.unwrap_or(0.0) as i32)?;
        Some(chrono::DateTime::from_timestamp(t as i64, 0)?.with_timezone(&zone).format("%Y-%m-%dT%H:%M:%S%:z").to_string())
    });
    Facts {
        name: text(d, "DeviceName").unwrap_or_default(),
        model: text(d, "ProductType").map(|p| model::name(&p).to_owned()).unwrap_or_default(),
        ios: text(d, "ProductVersion").unwrap_or_default(),
        udid: text(d, "UniqueDeviceID").unwrap_or_default(),
        bluetooth_address: text(d, "BluetoothAddress"),
        language,
        locked: d.get("PasswordProtected").and_then(Value::as_boolean),
        time,
    }
}

fn app(v: &Value) -> Option<AppInfo> {
    let d = v.as_dictionary()?;
    let hidden = d.get("SBAppTags").and_then(Value::as_array).is_some_and(|t| t.iter().any(|t| t.as_string() == Some("hidden")));
    if hidden {
        return None;
    }
    let bundle_id = text(d, "CFBundleIdentifier")?;
    Some(AppInfo {
        name: text(d, "CFBundleDisplayName").or_else(|| text(d, "CFBundleName")).filter(|n| !n.is_empty()).unwrap_or_else(|| bundle_id.clone()),
        version: text(d, "CFBundleShortVersionString").or_else(|| text(d, "CFBundleVersion")).unwrap_or_default(),
        system: text(d, "ApplicationType").is_some_and(|t| t != "User"),
        file_sharing: d.get("UIFileSharingEnabled").is_some_and(|v| v.as_boolean() == Some(true) || v.as_string().is_some_and(|s| s.eq_ignore_ascii_case("yes") || s == "true")),
        executable: text(d, "CFBundleExecutable").unwrap_or_default(),
        bundle_id,
    })
}

/// The names of iOS for a lock and a display that changed. Whether a phone passes each of them to a PC was not measured.
pub const LOCK_NOTICES: [(&str, phone::Notice); 5] = [
    ("com.apple.springboard.lockstate", phone::Notice::Lock),
    ("com.apple.springboard.lockcomplete", phone::Notice::Lock),
    ("com.apple.mobile.keybagd.lock_status", phone::Notice::Lock),
    ("com.apple.springboard.hasBlankedScreen", phone::Notice::Display),
    ("com.apple.iokit.hid.displayStatus", phone::Notice::Display),
];

impl phone::Device for Phone {
    fn locked(&self) -> Result<Option<bool>> {
        // the session stays open between two questions
        run(self.link.lockdown(async |l| l.get_value(Some("PasswordProtected"), None).await)).map(|v| v.as_boolean())
    }

    fn lock_notices(&self, on: &mut dyn FnMut(phone::Notice), stop: &dyn Fn() -> bool) -> Result<()> {
        let mut tell = |n: Option<&str>| match n {
            None => on(phone::Notice::Listening),
            Some(n) => LOCK_NOTICES.iter().filter(|l| l.0 == n).for_each(|l| on(l.1)),
        };
        self.lock_names(&mut tell, stop)
    }

    fn switch(&self, s: Switch) -> Result<Option<bool>> {
        Phone::switch(self, s)
    }

    fn set_switch(&self, s: Switch, on: bool) -> Result<()> {
        Phone::set_switch(self, s, on)
    }

    fn facts(&self) -> Result<Facts> {
        let (all, language) = run(self.link.lockdown(async |l| {
            let all = l.get_value(None, None).await?;
            Ok((all, l.get_value(Some("Language"), Some("com.apple.international")).await.ok()))
        }))?;
        let mut f = facts(all.as_dictionary().ok_or_else(|| garbled().error())?, language.and_then(Value::into_string));
        f.udid = self.udid().into();
        Ok(f)
    }

    fn battery(&self) -> Result<Battery> {
        let v = run(self.link.lockdown(async |l| l.get_value(None, Some("com.apple.mobile.battery")).await))?;
        let d = v.as_dictionary().ok_or_else(|| garbled().error())?;
        let percent = int(d, "BatteryCurrentCapacity").ok_or_else(|| garbled().error())?;
        Ok(Battery { percent: percent.min(100) as u32, charging: d.get("BatteryIsCharging").and_then(Value::as_boolean).unwrap_or(false) })
    }

    fn storage(&self) -> Result<Storage> {
        match run(self.room())? {
            (Some(total), Some(free)) => Ok(Storage { total, free }),
            _ => Err(refused("The iPhone did not say how much room it has.")),
        }
    }

    fn orientation(&self) -> Result<u8> {
        run(async {
            // taken out while in use: one that failed, or was cut off, is never asked again
            let mut kept = self.board.lock().await;
            let mut got = None;
            if let Some(mut s) = kept.take() {
                got = limit(Duration::from_secs(1), s.get_interface_orientation()).await.ok().map(|o| (s, o));
            }
            let (s, o) = match got {
                Some(v) => v,
                None => {
                    self.link
                        .again(async || {
                            let mut s = self.springboard().await?;
                            let o = limit(ANSWER, s.get_interface_orientation()).await?;
                            Ok((s, o))
                        })
                        .await?
                }
            };
            *kept = Some(s);
            // not "upright": where a tap can go hangs on it
            overview::turns(o).ok_or_else(|| error(Code::DeviceError, "The iPhone does not say which way its screen is turned"))
        })
    }

    /// `system` adds Apple's apps to the user's. Apps without an icon are left out.
    fn apps(&self, system: bool) -> Result<Vec<AppInfo>> {
        let v = run(self.browse(system, &[]))?;
        let mut v: Vec<AppInfo> = v.iter().filter_map(app).collect();
        v.sort_by_cached_key(|a| a.name.to_lowercase());
        Ok(v)
    }

    fn install(&self, ipa: &Path, progress: &dyn Fn(u32), stop: &dyn Fn() -> bool) -> Result<()> {
        let mut f = open_local(ipa)?;
        let mut magic = [0; 4];
        if f.read_exact(&mut magic).is_err() || &magic != b"PK\x03\x04" {
            return Err(bad("That file is not an .ipa app package."));
        }
        let size = f.metadata().map(|m| m.len()).unwrap_or(0).max(1);
        let remote = format!("PublicStaging/{}.ipa", uuid::Uuid::new_v4());
        let staged = format!("/{remote}");
        run(async {
            let sent = self
                .link
                .again(async || {
                    f.rewind().map_err(|e| local("read the file", e))?;
                    let mut a = self.files(None).await?;
                    if a.stat("/PublicStaging").await?.is_none() {
                        a.mkdir("/PublicStaging").await?;
                    }
                    let mut n = 0;
                    a.write(&staged, |b| {
                        if stop() {
                            return Err(stopped("The app was not installed"));
                        }
                        let got = f.read(b).map_err(|e| local("read the file", e))?;
                        n += got as u64;
                        progress((n * 50 / size).min(50) as u32);
                        Ok(got)
                    })
                    .await
                })
                .await;
            let done = match sent {
                // the last chance: the phone finishes what it has begun
                Ok(_) if stop() => Err(stopped("The app was not installed")),
                Ok(_) => match self.installer().await {
                    Ok(mut i) => {
                        let on = |(p, ()): (u64, ())| {
                            progress(50 + (p.min(100) / 2) as u32);
                            std::future::ready(())
                        };
                        limit(INSTALL, i.install_with_callback(remote.as_str(), None, on, ())).await.map_err(once)
                    }
                    Err(e) => Err(e),
                },
                Err(e) => Err(e),
            };
            // the phone copied what it needs, and a failed upload is no use either
            if let Ok(mut a) = self.files(None).await {
                let _ = a.remove(&staged).await;
            }
            done
        })?;
        progress(100);
        Ok(())
    }

    fn uninstall(&self, bundle_id: &str) -> Result<()> {
        // the phone reports success for an app it doesn't have
        if self.look_up_one(bundle_id)?.is_none() {
            return Err(bad(format!("There is no app with exactly this bundle ID on the iPhone. {EXACT}")));
        }
        run(async {
            let mut i = self.installer().await?;
            limit(Duration::from_secs(120), i.uninstall(bundle_id, None)).await.map_err(once)
        })
    }

    fn syslog(&self, process: Option<&str>, contains: Option<&str>, line: &mut dyn FnMut(String), stop: &dyn Fn() -> bool) -> Result<()> {
        run(self.link.again(async || {
            let mut s = SyslogRelayClient::new(self.link.service("com.apple.syslog_relay").await?);
            while let Some(raw) = unless(stop, s.next()).await {
                let raw = match raw {
                    Ok(r) => r,
                    // its way to say that the connection closed
                    Err(idevice::IdeviceError::UnexpectedResponse(_)) => return Err(idevice::IdeviceError::NoEstablishedConnection.into()),
                    Err(e) => return Err(e.into()),
                };
                if let Some(l) = syslog::pass(&raw, process, contains) {
                    line(l);
                }
            }
            Ok(())
        }))
    }

    /// Newest first. Names may have a folder in front, and work in `crash_pull` as they are.
    fn crashes(&self) -> Result<Vec<FileEntry>> {
        Ok(run(self.crash_list())?.into_iter().map(|(n, s)| entry(n, s)).collect())
    }

    fn crash_pull(&self, name: &str, to: &Path) -> Result<u64> {
        let path = device_path(name)?;
        run(self.fetch(&path, to, async || self.crash_files().await))
    }

    /// Returns the number of packets. Only over the cable.
    fn packets(&self, to: &Path, stop: &dyn Fn() -> bool) -> Result<u64> {
        let out = NewFile::create(to, "iphone.pcap")?;
        let disk = |e| local("write the file", e);
        let mut n = 0;
        {
            let mut w = BufWriter::new(&out.f);
            pcap::file_header(&mut w).map_err(disk)?;
            run(self.link.again(async || {
                let d = self.link.service_by_cable("com.apple.pcapd").await.map_err(|e| match e.code {
                    Code::NoPhone | Code::PhoneNotReady if self.link.wifi().is_some() => refused("iOS does not allow packet capture over Wi-Fi.").user("Connect the iPhone with a cable."),
                    _ => e,
                })?;
                let mut s = socket(d)?;
                while let Some(b) = unless(stop, frame(&mut s)).await {
                    // what isn't a packet is skipped
                    if let Some(p) = plist::from_bytes::<Value>(&b?).ok().as_ref().and_then(Value::as_data).and_then(pcap::packet) {
                        pcap::record(&mut w, &p).map_err(disk)?;
                        n += 1;
                    }
                }
                Ok(())
            }))?;
            w.flush().map_err(disk)?;
        }
        out.keep(None)?;
        Ok(n)
    }

    fn ls(&self, app: Option<&str>, path: &str) -> Result<Vec<FileEntry>> {
        let path = app_path(app, path)?;
        let v = run(self.link.again(async || {
            let mut a = self.files(app).await?;
            match a.stat(&path).await? {
                Some(s) if s.file => Err(bad("That is a file, not a folder.").into()),
                Some(_) => a.list(&path).await,
                None => Err(bad("There is no such folder on the iPhone.").into()),
            }
        }))?;
        Ok(v.into_iter().map(|(n, s)| entry(n, s)).collect())
    }

    /// Refuses to replace a file on this PC. `to` may be a folder.
    fn pull(&self, app: Option<&str>, path: &str, to: &Path) -> Result<u64> {
        let path = app_path(app, path)?;
        run(self.fetch(&path, to, async || self.files(app).await))
    }

    /// Refuses to replace a file on the phone. `path` may be a folder there.
    fn push(&self, app: Option<&str>, from: &Path, path: &str, stop: &dyn Fn() -> bool) -> Result<u64> {
        let mut f = open_local(from)?;
        let mut path = app_path(app, path)?;
        let name = from.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let (mut mine, mut half) = (false, false);
        let r = run(self.link.again(async || {
            f.rewind().map_err(|e| local("read the file", e))?;
            let mut a = self.files(app).await?;
            if !mine {
                let mut there = a.stat(&path).await?;
                if there.as_ref().is_some_and(|s| s.dir) {
                    path = format!("{}/{name}", path.trim_end_matches('/'));
                    there = a.stat(&path).await?;
                }
                if there.is_some() {
                    return Err(bad("There is already a file with that name on the iPhone. Delete it first, or choose another name.").into());
                }
                mine = true;
            }
            half = true;
            let r = a
                .write(&path, |b| {
                    if stop() {
                        return Err(stopped("The file was not copied"));
                    }
                    f.read(b).map_err(|e| local("read the file", e))
                })
                .await;
            if let Err(Fail::Final(_)) = r {
                half = a.remove(&path).await.is_err();
            }
            r
        }));
        r.map_err(|mut e| {
            // on a new connection, as the old one may be gone
            let gone = || run(async { self.files(app).await.map_err(Fail::error)?.remove(&path).await.map_err(Fail::error) });
            if half && gone().is_err() {
                e.detail = format!("{} A part of the file may be left on the iPhone as {path}: it is not the whole file, so delete it.", e.detail);
            }
            e
        })
    }

    /// A file, or an empty folder.
    fn delete(&self, app: Option<&str>, path: &str) -> Result<()> {
        let path = app_path(app, path)?;
        if path == "/" || (app.is_some() && path == "/Documents") {
            return Err(bad("That is the whole folder. Name a file in it."));
        }
        run(async {
            let mut a = self.link.again(async || self.files(app).await).await?;
            a.remove(&path).await.map_err(once)
        })
    }

    fn reboot(&self) -> Result<()> {
        run(self.power(async |d| d.restart().await))
    }

    fn shut_down(&self) -> Result<()> {
        run(self.power(async |d| d.shutdown().await))
    }

    fn sleep(&self) -> Result<()> {
        run(self.power(async |d| d.sleep().await))
    }

    fn post(&self, name: &str) -> Result<()> {
        if name.trim().is_empty() {
            return Err(bad("Give the name of the notification."));
        }
        run(async {
            let mut s = NotificationProxyClient::new(self.link.plists("com.apple.mobile.notification_proxy").await?);
            limit(ANSWER, s.post_notification(name)).await.map_err(once)?;
            // it answers this only after it handled the post
            let _ = tokio::time::timeout(Duration::from_secs(3), s.shutdown()).await;
            Ok(())
        })
    }
}

/// The user's word came in the middle, or nobody waits any more.
fn stopped(what: &str) -> proto::Error {
    error(Code::Cancelled, format!("{what}: it was stopped in the middle."))
}

fn open_local(p: &Path) -> Result<File> {
    let open = |e| place("open the file", e);
    if winbase::place::may_send(p).map_err(open)?.is_dir() {
        return Err(bad("That is a folder on this PC, not a file."));
    }
    winbase::place::open_to_send(p).map_err(open)
}

/// A length, then that many bytes.
async fn frame(s: &mut Box<dyn idevice::ReadWrite>) -> std::result::Result<Vec<u8>, Fail> {
    let n = s.read_u32().await?;
    if n > 1 << 20 {
        return Err(garbled());
    }
    let mut b = vec![0; n as usize];
    s.read_exact(&mut b).await?;
    Ok(b)
}

#[cfg(test)]
mod fuzz {
    pub struct Rng(pub u64);
    impl Rng {
        pub fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        }
    }
    pub fn bytes(r: &mut Rng, most: u64) -> Vec<u8> {
        (0..r.next() % most).map(|_| r.next() as u8).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_for_windows() {
        for (a, b) in [("a.ips", "a.ips"), ("a:b?.txt", "a_b_.txt"), ("..", "_"), ("con.txt", "_con.txt"), ("COM1", "_COM1"), ("COMB", "COMB"), ("x. ", "x"), ("", "_")] {
            assert_eq!(windows_name(a), b);
        }
        let long = windows_name(&format!("{}.heic", "\u{e9}".repeat(300)));
        assert!(long.chars().count() < 200 && long.ends_with(".heic"));
    }

    #[test]
    fn app_documents() {
        assert_eq!(app_path(Some("x"), "").unwrap(), "/Documents");
        assert_eq!(app_path(Some("x"), "a/b").unwrap(), "/Documents/a/b");
        assert_eq!(app_path(Some("x"), "/Documents/a").unwrap(), "/Documents/a");
        assert_eq!(app_path(None, "DCIM").unwrap(), "/DCIM");
        assert!(app_path(Some("x"), "../Library").is_err());
    }

    #[test]
    fn odd_values_are_no_panic() {
        let mut d = Dictionary::new();
        d.insert("TimeIntervalSince1970".into(), Value::Real(f64::INFINITY));
        d.insert("TimeZoneOffsetFromUTC".into(), Value::Real(-1e300));
        d.insert("DeviceName".into(), Value::Boolean(true));
        let f = facts(&d, None);
        assert!(f.time.is_none() && f.name.is_empty());
        assert!(app(&Value::Dictionary(d)).is_none());
        entry(String::new(), Stat { modified: Some(i64::MIN), ..Stat::default() });
    }
}
