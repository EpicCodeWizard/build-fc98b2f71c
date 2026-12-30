//! The one HID server of this PC and the phones that listen to it. Every phone gets its own
//! [`Hand`]; a report goes to the phone it is for and to no other.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::{Duration, Instant};

use bt::hid::ble::{on_winrt, BleServer, GattEvent};
use bt::hid::error::BleHidError;
use bt::hid::usage::{REPORT_ID_KEYBOARD, REPORT_ID_MOUSE, REPORT_ID_UNICODE};
use bt::hid::{EncodedReport, GattConfig, Unicode};
use bt::link::ConnParams;
use proto::{Code, Error, Result};

use crate::{Characters, Hand, Sink, Tuning};

/// A report the Bluetooth stack does not take in this time failed. It stays in line, ahead of the
/// release that follows it.
const SEND_LIMIT: Duration = Duration::from_secs(2);
/// After our own try, the phone may still pair by itself.
const LATE_PAIR: Duration = Duration::from_secs(30);
/// A new phone may pair for this long after setup last waited for one.
const OPEN: Duration = Duration::from_secs(180);
/// The phone gives up a pairing after 30 s.
const LOOK_FOR_CODE: Duration = Duration::from_secs(25);

/// When this PC offers its keyboard for any character. The one switch for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Offer {
    /// From the start.
    Always,
    /// Only once a text needs it, until the phone is given back. With it iOS seems to keep its own keyboard on the screen in every
    /// text field (one phone, not settled), and most texts need nothing of it.
    Asked,
}
pub const CHARACTERS: Offer = Offer::Asked;

/// Whether the iPhone that is set up shows this code on its screen now. Only that tells it from any other device in
/// range: before the pairing all have random addresses, and a name is only claimed.
pub type Shows = Arc<dyn Fn(&str) -> bool + Send + Sync>;

struct Window {
    until: Instant,
    shows: Shows,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RadioEvent {
    /// A phone began to read the HID service: it is here and tries.
    Reading { device_id: String },
    /// The phone that is set up asks to pair and shows `code`: the user taps Pair on it.
    PairAsked { device_id: String, code: Option<String> },
    Paired { device_id: String },
    PairFailed { device_id: String, why: String },
    /// The phone listens to the keyboard and the pointer. Windows may restore this from memory:
    /// only the screen proves that input arrives.
    Subscribed { device_id: String },
    Lost { device_id: String },
    /// The phone answered a report with "no bond" (`bt::stale::Event::NoBond`).
    NoBond { device_id: String },
}

struct Shared {
    server: RwLock<Option<Arc<BleServer>>>,
    /// Counts the servers: a late event of an old one is not news.
    generation: AtomicU64,
    /// Held while the server goes up or down.
    turn: Mutex<()>,
    ready: Mutex<Vec<String>>,
    unicode: Mutex<Unicode>,
    /// Those that also subscribed to the report for characters.
    any: Mutex<Vec<String>>,
    fast: Mutex<HashMap<String, usize>>,
    window: Mutex<Option<Window>>,
    pairing: AtomicBool,
    events: Box<dyn Fn(RadioEvent) + Send + Sync>,
}

pub struct Radio {
    shared: Arc<Shared>,
}

/// The fast connection interval, held for one phone until dropped.
pub struct FastHold {
    shared: Arc<Shared>,
    device_id: String,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn no_radio(e: BleHidError) -> Error {
    let err = Error::new(Code::BluetoothUnavailable, format!("Bluetooth can't be used: {e}."));
    match e {
        BleHidError::NoAdapter => err.user("Turn on Bluetooth on this PC, or connect a USB Bluetooth adapter."),
        BleHidError::PeripheralUnsupported { .. } => err.user("Connect a USB Bluetooth adapter that supports the LE peripheral role."),
        _ => err,
    }
}

impl Radio {
    /// Turns Bluetooth on if it is off, publishes the HID service and advertises.
    /// `events` is called on the radio's own threads: don't block in it.
    pub fn start(events: impl Fn(RadioEvent) + Send + Sync + 'static) -> Result<Radio> {
        Radio::start_with(if CHARACTERS == Offer::Always { Unicode::Apart } else { Unicode::Off }, events)
    }

    /// The same, offering characters too or not. `Apart` was right in 465 of 465 texts on a phone, with the pairing it had.
    pub fn start_with(unicode: Unicode, events: impl Fn(RadioEvent) + Send + Sync + 'static) -> Result<Radio> {
        let radio = Radio { shared: Arc::new(Shared::new(unicode, Box::new(events))) };
        radio.publish(true)?;
        Ok(radio)
    }

    /// Only while setup waits for the user to pair a phone. Ends by itself after 3 minutes, and with the first pairing.
    pub fn allow_pairing(&self, shows: Option<Shows>) {
        self.shared.open(shows, OPEN);
    }

    /// Off: no phone hears the keyboard and pointer, and none can connect.
    pub fn publish(&self, on: bool) -> Result<()> {
        publish(&self.shared, on)
    }

    pub fn offers_characters(&self) -> bool {
        *lock(&self.shared.unicode) != Unicode::Off
    }

    /// Adds the service for any character, or takes it away. Every phone connects again for it, and none has to pair. Nothing
    /// may be held down. If it can't be published with it, everything is back as it was, and that is an error.
    pub fn offer_characters(&self, on: bool) -> Result<()> {
        if on == self.offers_characters() {
            return Ok(());
        }
        let set = |on: bool| *lock(&self.shared.unicode) = if on { Unicode::Apart } else { Unicode::Off };
        self.publish(false)?;
        set(on);
        self.publish(true).inspect_err(|_| {
            if on {
                set(false);
                let _ = self.publish(true);
            }
        })
    }

    /// Device ids of the phones that listen now.
    pub fn phones(&self) -> Vec<String> {
        lock(&self.shared.ready).clone()
    }

    pub fn link(&self, device_id: &str) -> Option<ConnParams> {
        self.shared.server()?.link_params(device_id)
    }

    /// Hold this while a client has a lease on the phone.
    pub fn hold_fast(&self, device_id: &str) -> FastHold {
        *lock(&self.shared.fast).entry(device_id.into()).or_insert(0) += 1;
        if let Some(s) = self.shared.server() {
            s.hold_fast(device_id, true);
        }
        FastHold { shared: self.shared.clone(), device_id: device_id.into() }
    }

    pub fn sink(&self, device_id: &str) -> Arc<dyn Sink> {
        Arc::new(PhoneSink { shared: self.shared.clone(), device_id: device_id.into() })
    }

    pub fn hand(&self, device_id: &str, tuning: Tuning) -> Hand {
        Hand::new(self.sink(device_id), tuning)
    }
}

impl Drop for Radio {
    fn drop(&mut self) {
        let _ = publish(&self.shared, false);
    }
}

impl Drop for FastHold {
    fn drop(&mut self) {
        // held across the call, so a new hold can't slip in before the old one's end
        let mut f = lock(&self.shared.fast);
        if let Some(n) = f.get_mut(&self.device_id) {
            *n -= 1;
            if *n == 0 {
                f.remove(&self.device_id);
                if let Some(s) = self.shared.server() {
                    s.hold_fast(&self.device_id, false);
                }
            }
        }
    }
}

impl Shared {
    fn new(unicode: Unicode, events: Box<dyn Fn(RadioEvent) + Send + Sync>) -> Shared {
        Shared {
            unicode: Mutex::new(unicode),
            any: Mutex::default(),
            server: RwLock::new(None),
            generation: AtomicU64::new(0),
            turn: Mutex::new(()),
            ready: Mutex::default(),
            fast: Mutex::default(),
            window: Mutex::default(),
            pairing: AtomicBool::new(false),
            events,
        }
    }

    fn open(&self, shows: Option<Shows>, most: Duration) {
        let until = Instant::now() + most;
        bt::authguard::flow(shows.as_ref().map(|_| until));
        *lock(&self.window) = shows.map(|shows| Window { until, shows });
    }

    /// None: nothing may pair now.
    fn window(&self) -> Option<Shows> {
        lock(&self.window).as_ref().filter(|w| Instant::now() < w.until).map(|w| w.shows.clone())
    }

    /// Whether a device that wants to pair is the phone that is set up. One that shows no code can't prove it.
    fn vouched(&self, kind: u32, code: Option<&str>, most: Duration) -> bool {
        let Some(code) = code.filter(|_| kind == bt::pair::COMPARE) else { return false };
        let end = Instant::now() + most;
        while let Some(shows) = self.window() {
            if shows(code) {
                return true;
            }
            if Instant::now() > end {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        false
    }

    fn server(&self) -> Option<Arc<BleServer>> {
        self.server.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn put_server(&self, s: Option<Arc<BleServer>>) -> Option<Arc<BleServer>> {
        std::mem::replace(&mut *self.server.write().unwrap_or_else(|e| e.into_inner()), s)
    }

    /// Tells what changed since the last list.
    fn now_ready(&self, ids: Vec<String>) {
        let before = std::mem::replace(&mut *lock(&self.ready), ids.clone());
        for id in before.iter().filter(|id| !ids.contains(id)) {
            (self.events)(RadioEvent::Lost { device_id: id.clone() });
        }
        for id in ids.into_iter().filter(|id| !before.contains(id)) {
            (self.events)(RadioEvent::Subscribed { device_id: id });
        }
    }
}

fn publish(shared: &Arc<Shared>, on: bool) -> Result<()> {
    let _turn = lock(&shared.turn);
    if !on {
        shared.generation.fetch_add(1, Ordering::SeqCst);
        // waits for the server's thread, outside the lock
        drop(shared.put_server(None));
        lock(&shared.any).clear();
        shared.now_ready(Vec::new());
        return Ok(());
    }
    if shared.server().is_some() {
        return Ok(());
    }
    on_winrt(|| {
        bt::adapter::turn_on_if_off("input");
        bt::hid::ble::require_peripheral_capable(&bt::hid::ble::get_adapter_info()?)
    })
    .map_err(no_radio)?;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mine = shared.generation.fetch_add(1, Ordering::SeqCst) + 1;
    let unicode = *lock(&shared.unicode);
    let server = Arc::new(BleServer::start(GattConfig { fast_link: false, unicode, ..GattConfig::default() }, tx).map_err(no_radio)?);
    shared.put_server(Some(server.clone()));
    for id in lock(&shared.fast).keys() {
        server.hold_fast(id, true);
    }
    let sh = shared.clone();
    std::thread::Builder::new()
        .name("input-radio".into())
        .spawn(move || {
            // ends when the server is gone
            while let Some(e) = rx.blocking_recv() {
                if sh.generation.load(Ordering::SeqCst) != mine {
                    continue;
                }
                match e {
                    GattEvent::Reading { device_id, go } => {
                        (sh.events)(RadioEvent::Reading { device_id: device_id.clone() });
                        pair(&sh, device_id, go);
                    }
                    GattEvent::Subscribers(subs) => {
                        *lock(&sh.any) = subs.iter().filter(|s| s.reports.contains(&REPORT_ID_UNICODE)).map(|s| s.device_id.clone()).collect();
                        let ready = subs.into_iter().filter(|s| [REPORT_ID_KEYBOARD, REPORT_ID_MOUSE].iter().all(|r| s.reports.contains(r)));
                        sh.now_ready(ready.map(|s| s.device_id).collect());
                    }
                    GattEvent::Link(l) => tracing::debug!("{l:?}"),
                }
            }
        })
        .map(drop)
        .map_err(|e| Error::new(Code::Internal, format!("The radio's thread didn't start: {e}.")))
}

/// Pairs a phone that reads the HID service, holding its read until that ended: iOS would start its
/// own pairing right after, and the two collide. Dropping `go` answers the read.
fn pair(shared: &Arc<Shared>, device_id: String, go: Sender<()>) {
    if shared.window().is_none() || shared.pairing.swap(true, Ordering::SeqCst) {
        return;
    }
    // also after a panic: the next phone must be able to pair
    struct Busy(Arc<Shared>);
    impl Drop for Busy {
        fn drop(&mut self) {
            self.0.pairing.store(false, Ordering::SeqCst);
        }
    }
    let busy = Busy(shared.clone());
    let _ = std::thread::Builder::new().name("input-pair".into()).spawn(move || {
        let sh = &busy.0;
        let _ = bt::com::init_mta();
        match pair_now(sh, &device_id, go) {
            Ok(false) => {}
            Ok(true) => {
                sh.open(None, OPEN);
                (sh.events)(RadioEvent::Paired { device_id })
            }
            Err(why) => (sh.events)(RadioEvent::PairFailed { device_id, why }),
        }
    });
}

/// `Ok(false)`: it was paired before.
fn pair_now(sh: &Arc<Shared>, device_id: &str, go: Sender<()>) -> std::result::Result<bool, String> {
    let Some(_one) = bt::pair::exclusive() else { return Err("another pairing or removal is running".into()) };
    let (s, id, refused) = (sh.clone(), device_id.to_string(), Arc::new(AtomicBool::new(false)));
    let no = refused.clone();
    let p = bt::pair::Pairing::new(device_id, move |kind, code| {
        let ours = s.vouched(kind, code.as_deref(), LOOK_FOR_CODE);
        if ours {
            (s.events)(RadioEvent::PairAsked { device_id: id.clone(), code });
        } else {
            no.store(true, Ordering::SeqCst);
        }
        ours
    })?;
    if p.paired() {
        return Ok(false);
    }
    if let Err(e) = bt::pair::take_inbound() {
        tracing::warn!("{e}");
    }
    let r = p.start();
    drop(go);
    if refused.load(Ordering::SeqCst) {
        tracing::info!("a device wanted to pair, and the iPhone that is set up did not show its code: refused");
        return Err("the iPhone that is set up did not show the code of this pairing".into());
    }
    let end = Instant::now() + LATE_PAIR;
    while !p.paired() {
        if Instant::now() > end || sh.window().is_none() {
            return Err(r.err().unwrap_or_else(|| "the pairing did not hold".into()));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Ok(true)
}

struct PhoneSink {
    shared: Arc<Shared>,
    device_id: String,
}

/// The status of a report the phone refused for want of a bond, as `BleServer` words it.
fn no_bond(status: &str) -> bool {
    status.contains("protocol error 0x05") || status.contains("protocol error 0x0f")
}

impl Sink for PhoneSink {
    fn send(&self, r: EncodedReport) -> Result<()> {
        let not_ready = |m: String| Error::new(Code::PhoneNotReady, m);
        let server = self.shared.server().ok_or_else(|| not_ready("The keyboard is detached. Attach it first.".into()))?;
        let d = server.notify_within(&self.device_id, r, SEND_LIMIT).map_err(|e| not_ready(format!("The phone didn't take the input: {e}.")))?;
        if d.ok {
            return Ok(());
        }
        if no_bond(&d.status) {
            (self.shared.events)(RadioEvent::NoBond { device_id: self.device_id.clone() });
            return Err(Error::new(Code::BondStale, "The phone no longer has its Bluetooth pairing with this PC."));
        }
        Err(not_ready(format!("The phone didn't take the input: {}.", d.status)))
    }

    fn ready(&self) -> bool {
        lock(&self.shared.ready).contains(&self.device_id)
    }

    fn characters(&self) -> Characters {
        match *lock(&self.shared.unicode) {
            Unicode::Off => Characters::Off,
            _ if lock(&self.shared.any).contains(&self.device_id) => Characters::Taken,
            _ => Characters::NotTaken,
        }
    }

    fn interval(&self) -> Option<Duration> {
        let p = self.shared.server()?.link_params(&self.device_id)?;
        Some(Duration::from_micros(p.interval_us() as u64)).filter(|d| !d.is_zero())
    }

    fn attach(&self, on: bool) -> Result<()> {
        publish(&self.shared, on)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_tell_only_what_changed() {
        let seen: Arc<Mutex<Vec<String>>> = Arc::default();
        let s = seen.clone();
        let shared = Shared::new(Unicode::Off, Box::new(move |e| {
            lock(&s).push(match e {
                RadioEvent::Subscribed { device_id } => format!("+{device_id}"),
                RadioEvent::Lost { device_id } => format!("-{device_id}"),
                e => format!("{e:?}"),
            })
        }));
        let v = |ids: &[&str]| ids.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        for ids in [v(&["a"]), v(&["a"]), v(&["a", "b"]), v(&["b"]), v(&[])] {
            shared.now_ready(ids);
        }
        assert_eq!(*lock(&seen), ["+a", "+b", "-a", "-b"]);
    }

    #[test]
    fn only_the_phone_that_shows_the_code_may_pair_and_not_for_long() {
        let sh = Shared::new(Unicode::Off, Box::new(|_| {}));
        let soon = Duration::from_millis(150);
        let shows: Shows = Arc::new(|c| c == "123456");
        assert!(!sh.vouched(bt::pair::COMPARE, Some("123456"), soon), "setup doesn't wait");
        sh.open(Some(shows.clone()), Duration::from_secs(60));
        assert!(sh.window().is_some() && sh.vouched(bt::pair::COMPARE, Some("123456"), soon));
        // a stranger in range: another code, or none to compare
        assert!(!sh.vouched(bt::pair::COMPARE, Some("654321"), soon));
        assert!(!sh.vouched(1, None, soon) && !sh.vouched(2, Some("123456"), soon) && !sh.vouched(bt::pair::COMPARE, None, soon));
        // the user walked away, or took the phone back
        sh.open(Some(shows.clone()), Duration::ZERO);
        assert!(sh.window().is_none() && !sh.vouched(bt::pair::COMPARE, Some("123456"), soon));
        sh.open(Some(shows), Duration::from_secs(60));
        sh.open(None, OPEN);
        assert!(sh.window().is_none());
        // the code comes up on the phone a moment later
        let t = Instant::now();
        sh.open(Some(Arc::new(move |_| t.elapsed() > Duration::from_millis(120))), Duration::from_secs(60));
        assert!(sh.vouched(bt::pair::COMPARE, Some("1"), Duration::from_secs(20)));
    }

    #[test]
    fn without_a_server_nothing_is_ready() {
        let radio = Radio { shared: Arc::new(Shared::new(Unicode::Apart, Box::new(|_| {}))) };
        let (a, b) = (radio.hold_fast("a"), radio.hold_fast("a"));
        drop(a);
        assert_eq!(lock(&radio.shared.fast)["a"], 1);
        drop(b);
        assert!(lock(&radio.shared.fast).is_empty());
        let sink = radio.sink("a");
        assert!(!sink.ready() && sink.interval().is_none());
        assert_eq!(sink.characters(), Characters::NotTaken);
        lock(&radio.shared.any).push("a".into());
        assert_eq!(sink.characters(), Characters::Taken);
        assert_eq!(sink.send(EncodedReport::new(1, vec![0; 8])).unwrap_err().code, Code::PhoneNotReady);
        assert!(no_bond("ProtocolError (protocol error 0x0f)") && !no_bond("ProtocolError (protocol error 0x08)"));
    }

    /// Needs a Bluetooth radio with the LE peripheral role and a paired phone nearby:
    /// `cargo test -p input --lib -- --ignored --nocapture the_phone_reconnects`
    #[test]
    #[ignore]
    fn the_phone_reconnects_after_detach_and_attach() {
        let radio = Radio::start(|e| println!("{e:?}")).unwrap();
        let wait = || {
            let t = Instant::now();
            while radio.phones().is_empty() {
                assert!(t.elapsed() < Duration::from_secs(20), "no phone came");
                std::thread::sleep(Duration::from_millis(5));
            }
            t.elapsed()
        };
        println!("first: {:?}", wait());
        radio.publish(false).unwrap();
        assert!(radio.phones().is_empty());
        radio.publish(true).unwrap();
        println!("after attach: {:?}", wait());
    }
}
