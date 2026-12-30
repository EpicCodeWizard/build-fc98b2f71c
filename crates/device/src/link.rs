//! Connections to one phone: usbmux, a cached lockdown session, service sockets, and trying again
//! when a capture restart drops them all.

use std::future::Future;
use std::net::SocketAddr;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use futures::FutureExt;
use idevice::lockdown::LockdownClient;
use idevice::usbmuxd::{Connection, UsbmuxdAddr, UsbmuxdConnection, UsbmuxdDevice};
use idevice::{Idevice, IdeviceError, ReadWrite};
use proto::{Code, Result};
use tracing::instrument::WithSubscriber;
use tracing::subscriber::NoSubscriber;
use usb::lockdown::wipe;

use crate::air::{Held, Wifi};
use crate::error::*;
use crate::guard::Guard;
use crate::records::{Record, Records};

pub(crate) const LABEL: &str = "iphone-mcp";
const LOCKDOWN: u16 = 62078;
/// lockdownd drops a session that is idle for long; a new one costs a few round trips.
const IDLE: Duration = Duration::from_secs(20);
const ANSWER: Duration = Duration::from_secs(10);
const AGAIN: Duration = Duration::from_millis(150);

pub(crate) fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        let mut b = tokio::runtime::Builder::new_multi_thread();
        b.worker_threads(2).thread_name("device").enable_all().build().expect("tokio")
    })
}

/// `idevice` writes whole messages, pair records included, to `tracing` at debug level. Nothing
/// listens inside.
pub(crate) fn quiet<F: Future>(f: F) -> impl Future<Output = F::Output> {
    f.with_subscriber(NoSubscriber::default())
}

/// Runs on the caller's thread, so callbacks need not be `Send`.
pub(crate) fn run<T>(f: impl Future<Output = Result<T>>) -> Result<T> {
    // `idevice` may still panic on an answer it does not expect
    let r = runtime()
        .block_on(AssertUnwindSafe(quiet(f)).catch_unwind())
        .unwrap_or_else(|_| Err(error(Code::Internal, "Talking to the iPhone failed unexpectedly.")));
    // state only: which phone and which record is nobody's business
    if matches!(&r, Err(e) if e.code == Code::NotTrusted) {
        tracing::info!("trust: the phone refused our pair records, or we have none");
    }
    r
}

pub(crate) async fn limit<T, E: Into<Fail>>(most: Duration, f: impl Future<Output = std::result::Result<T, E>>) -> std::result::Result<T, Fail> {
    match tokio::time::timeout(most, f).await {
        Ok(r) => r.map_err(Into::into),
        Err(_) => Err(timed_out()),
    }
}

/// `f`, or None once `stop` says so.
pub(crate) async fn unless<T>(stop: &dyn Fn() -> bool, f: impl Future<Output = T>) -> Option<T> {
    let mut f = std::pin::pin!(f);
    loop {
        if stop() {
            return None;
        }
        if let Ok(v) = tokio::time::timeout(Duration::from_millis(50), &mut f).await {
            return Some(v);
        }
    }
}

pub(crate) async fn mux(addr: SocketAddr) -> std::result::Result<UsbmuxdConnection, Fail> {
    match tokio::time::timeout(ANSWER, UsbmuxdAddr::TcpSocket(addr).connect(1)).await {
        Ok(Ok(c)) => Ok(c),
        _ => Err(mux_down()),
    }
}

pub(crate) async fn devices(addr: SocketAddr) -> std::result::Result<Vec<UsbmuxdDevice>, Fail> {
    let mut c = mux(addr).await?;
    let mut v = limit(ANSWER, c.get_devices()).await?;
    v.retain(|d| d.connection_type == Connection::Usb);
    Ok(v)
}

/// How to reach one phone.
#[derive(Clone)]
pub(crate) struct Route {
    pub addr: SocketAddr,
    pub udid: String,
}

impl Route {
    pub async fn id(&self) -> std::result::Result<u32, Fail> {
        let d = devices(self.addr).await?.into_iter().find(|d| d.udid == self.udid);
        d.map(|d| d.device_id).ok_or_else(|| IdeviceError::DeviceNotFound.into())
    }

    pub async fn open(&self, id: u32, port: u16) -> std::result::Result<Idevice, Fail> {
        limit(ANSWER, mux(self.addr).await?.connect_to_device(id, port, LABEL)).await
    }

    /// lockdown before any session.
    pub async fn stranger(&self) -> std::result::Result<LockdownClient, Fail> {
        let id = self.id().await?;
        Ok(LockdownClient::new(guarded(self.open(id, LOCKDOWN).await?)?))
    }
}

pub(crate) fn socket(d: Idevice) -> std::result::Result<Box<dyn ReadWrite>, Fail> {
    d.get_socket().ok_or_else(|| IdeviceError::NoEstablishedConnection.into())
}

fn guarded(d: Idevice) -> std::result::Result<Idevice, Fail> {
    Ok(Idevice::new(Box::new(Guard::new(socket(d)?)), LABEL))
}

/// Which way to the phone.
pub(crate) enum Way {
    Cable(u32),
    Air(Arc<airplay::lockdown::Link>),
}

struct Session {
    client: LockdownClient,
    /// None over Wi-Fi.
    cable: Option<(u32, Arc<Record>)>,
    used: Instant,
}

/// A stored pair record as it was read, wiped when dropped.
struct Refused(Vec<u8>);

impl Drop for Refused {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

/// The last look for the cable, so that calls over Wi-Fi need not wait for the next one.
#[derive(Default)]
struct Cable {
    missing: Option<Instant>,
    looking: bool,
}

pub(crate) struct Link {
    pub route: Route,
    pub records: Arc<dyn Records>,
    /// How long to keep trying to get a lost phone back.
    pub grace: Duration,
    air: Option<Wifi>,
    cable: Arc<std::sync::Mutex<Cable>>,
    session: tokio::sync::Mutex<Option<Session>>,
    /// The record that worked last.
    good: std::sync::Mutex<Option<Arc<Record>>>,
}

impl Link {
    pub fn new(route: Route, records: Arc<dyn Records>, grace: Duration, air: Option<Wifi>) -> Link {
        Link { route, records, grace, air, cable: Default::default(), session: Default::default(), good: Default::default() }
    }

    /// Drops the session and the record in memory.
    pub async fn reset(&self) {
        *self.session.lock().await = None;
        *self.good.lock().unwrap() = None;
    }

    pub fn wifi(&self) -> Option<&Wifi> {
        self.air.as_ref().filter(|a| a.is_on())
    }

    /// The cable if it is there, else Wi-Fi if that is on.
    pub async fn way(&self, cable_only: bool) -> std::result::Result<Way, Fail> {
        let Some(air) = self.wifi().filter(|_| !cable_only) else { return self.route.id().await.map(Way::Cable) };
        if !self.known_missing() {
            // csmuxd answers in no time, but Windows takes 2 s to say that nobody listens
            match tokio::time::timeout(Duration::from_millis(300), self.route.id()).await {
                Ok(Ok(id)) => return Ok(Way::Cable(id)),
                Ok(Err(Fail::Final(e))) => return Err(e.into()),
                _ => self.cable.lock().unwrap().missing = Some(Instant::now()),
            }
        }
        let l = air.link(&self.route.udid, &*self.records).await;
        if l.is_err() {
            self.cable.lock().unwrap().missing = None;
        }
        l.map(Way::Air)
    }

    /// The cable was missing a moment ago. Looks again in the background, for the next call.
    fn known_missing(&self) -> bool {
        let mut c = self.cable.lock().unwrap();
        let known = c.missing.is_some_and(|t| t.elapsed() < Duration::from_secs(5));
        if known && !c.looking {
            c.looking = true;
            let (route, cable) = (self.route.clone(), self.cable.clone());
            tokio::spawn(quiet(async move {
                let there = route.id().await.is_ok();
                *cable.lock().unwrap() = Cable { missing: (!there).then(Instant::now), looking: false };
            }));
        }
        known
    }

    /// A failure of `l` means looking for the phone again.
    async fn heard<T>(&self, l: &Arc<airplay::lockdown::Link>, r: Result<T>) -> std::result::Result<T, Fail> {
        let r = r.map_err(crate::air::fail);
        if let (Err(Fail::Lost(_)), Some(air)) = (&r, &self.air) {
            air.drop_link(&self.route.udid, l).await;
        }
        r
    }

    async fn new_session(&self, cable_only: bool) -> std::result::Result<Session, Fail> {
        let id = match self.way(cable_only).await? {
            Way::Cable(id) => id,
            Way::Air(l) => {
                let (s, session_id) = self.heard(&l, l.session().await).await?;
                let client = LockdownClient { idevice: Idevice::new(Box::new(Guard::new(Box::new(s))), LABEL), session_id };
                return Ok(Session { client, cable: None, used: Instant::now() });
            }
        };
        let known = self.good.lock().unwrap().clone();
        // read from disk only when the known one is missing or no longer good
        let stored = std::iter::once_with(|| self.records.load(&self.route.udid)).flatten().filter_map(|b| {
            let r = Record::parse(b.clone()).map(Arc::new);
            if r.is_none() {
                wipe(&mut { b });
                return None;
            }
            r.map(|r| (r, Some(Refused(b))))
        });
        let mut refused = Vec::new();
        for (record, raw) in known.map(|r| (r, None)).into_iter().chain(stored) {
            let mut l = LockdownClient::new(guarded(self.route.open(id, LOCKDOWN).await?)?);
            match record.login(&mut l).await {
                Ok(()) => {
                    *self.good.lock().unwrap() = Some(record.clone());
                    refused.iter().for_each(|r: &Refused| self.records.dead(&self.route.udid, &r.0));
                    let client = LockdownClient { idevice: guarded(l.idevice)?, session_id: l.session_id };
                    return Ok(Session { client, cable: Some((id, record)), used: Instant::now() });
                }
                Err(Fail::Final(e)) if e.code == Code::NotTrusted => refused.extend(raw),
                Err(e) => return Err(e),
            }
        }
        *self.good.lock().unwrap() = None;
        Err(not_trusted().into())
    }

    async fn in_session<T>(&self, cable_only: bool, mut f: impl AsyncFnMut(&mut LockdownClient) -> std::result::Result<T, IdeviceError>) -> std::result::Result<(T, Option<(u32, Arc<Record>)>), Fail> {
        // taken out while in use: a session that failed or was cut off mid-answer is never used again
        let mut slot = self.session.lock().await;
        if let Some(mut s) = slot.take().filter(|s| s.used.elapsed() < IDLE && (s.cable.is_some() || !cable_only && self.wifi().is_some() && self.known_missing())) {
            match limit(Duration::from_secs(3), f(&mut s.client)).await {
                Ok(v) => return Ok(keep(&mut slot, s, v)),
                Err(Fail::Final(e)) if !e.retryable => return Err(e.into()),
                Err(_) => {}
            }
        }
        let mut s = self.new_session(cable_only).await?;
        let v = limit(ANSWER, f(&mut s.client)).await?;
        Ok(keep(&mut slot, s, v))
    }

    /// One question to lockdown that may be asked twice.
    pub async fn lockdown<T>(&self, mut f: impl AsyncFnMut(&mut LockdownClient) -> std::result::Result<T, IdeviceError>) -> Result<T> {
        self.settle(async || self.in_session(false, &mut f).await).await.map(|v| v.0)
    }

    /// The same, but never over Wi-Fi.
    pub async fn lockdown_by_cable<T>(&self, mut f: impl AsyncFnMut(&mut LockdownClient) -> std::result::Result<T, IdeviceError>) -> Result<T> {
        self.settle(async || self.in_session(true, &mut f).await).await.map(|v| v.0)
    }

    async fn dial(&self, name: &str, cable_only: bool) -> std::result::Result<Idevice, Fail> {
        if !cable_only && self.wifi().is_some() {
            if let Way::Air(l) = self.way(false).await? {
                let s = self.heard(&l, l.service(name).await).await?;
                return Ok(Idevice::new(Box::new(Held { s, _link: l }), LABEL));
            }
        }
        let ((port, tls), cable) = self.in_session(cable_only, async |l| l.start_service(name).await).await.map_err(|f| match f {
            // iOS versions differ in what they offer: say what is missing, not that something broke
            Fail::Final(e) if e == no_service() => Fail::Final(refused(format!("This iPhone does not offer {}. Its iOS version may be too old or too new for it.", plain(name)))),
            f => f,
        })?;
        // the cable went just now, and the port is one over Wi-Fi
        let (id, record) = cable.ok_or(IdeviceError::NoEstablishedConnection)?;
        let mut d = self.route.open(id, port).await?;
        if tls {
            limit(ANSWER, d.start_session(&record.0, false)).await?;
        }
        Ok(d)
    }

    /// An open connection to a service, waiting for a phone that is just coming back.
    pub async fn service(&self, name: &str) -> Result<Idevice> {
        self.settle(async || self.dial(name, false).await).await
    }

    pub async fn service_by_cable(&self, name: &str) -> Result<Idevice> {
        self.settle(async || self.dial(name, true).await).await
    }

    /// The same for services that speak in property lists.
    pub async fn plists(&self, name: &str) -> Result<Idevice> {
        guarded(self.service(name).await?).map_err(Fail::error)
    }

    async fn settle<T>(&self, mut f: impl AsyncFnMut() -> std::result::Result<T, Fail>) -> Result<T> {
        let end = Instant::now() + self.grace;
        loop {
            match f().await {
                Ok(v) => return Ok(v),
                Err(Fail::Lost(e)) if Instant::now() < end => drop(e),
                Err(e) => return Err(e.error()),
            }
            tokio::time::sleep(AGAIN).await;
        }
    }

    /// Runs `f`, which opens its own connection, again when that drops halfway. Only for what may
    /// be done twice.
    pub async fn again<T>(&self, mut f: impl AsyncFnMut() -> std::result::Result<T, Fail>) -> Result<T> {
        let mut quick = 0;
        for _ in 0..50 {
            let t = Instant::now();
            match f().await {
                Ok(v) => return Ok(v),
                Err(Fail::Lost(e)) => {
                    // a long run that ends is a new drop, a short one the same trouble again
                    quick = if t.elapsed() > Duration::from_secs(5) { 0 } else { quick + 1 };
                    if quick > 5 {
                        // it opened each time, so the phone is there and it is the service that hangs up
                        return Err(if e == dropped() { refused("The iPhone ends the connection whenever it is asked this. Its iOS version may not offer it.") } else { e });
                    }
                }
                Err(e) => return Err(e.error()),
            }
            tokio::time::sleep(AGAIN).await;
        }
        Err(error(Code::DeviceError, "The connection to the iPhone keeps dropping."))
    }
}

/// A service in words for people.
fn plain(name: &str) -> &'static str {
    match name.trim_start_matches("com.apple.") {
        "afc" | "mobile.house_arrest" => "its files",
        "crashreportcopymobile" | "crashreportmover" => "its crash reports",
        "os_trace_relay" => "its list of processes and its log",
        "syslog_relay" => "its log",
        "pcapd" => "its network packets",
        "springboardservices" => "its Home Screen and orientation",
        "mobile.installation_proxy" => "its list of apps",
        "mobile.diagnostics_relay" => "its battery numbers, restarting and sleeping",
        "mobile.notification_proxy" => "system notifications",
        _ => "that service",
    }
}

/// For what must not be done twice: a drop or silence leaves it open whether the phone did it.
pub(crate) fn once(f: Fail) -> proto::Error {
    match f {
        Fail::Lost(_) => refused("The connection dropped before the iPhone answered. Check whether it was done before trying again."),
        Fail::Final(e) if e.retryable => refused(format!("{} Check whether it was done before trying again.", e.detail)),
        Fail::Final(e) => e,
    }
}

fn keep<T>(slot: &mut Option<Session>, mut s: Session, v: T) -> (T, Option<(u32, Arc<Record>)>) {
    s.used = Instant::now();
    let r = (v, s.cable.clone());
    *slot = Some(s);
    r
}
