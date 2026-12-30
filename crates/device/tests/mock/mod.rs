//! An iPhone behind a usbmux socket, as far as this crate can tell.
// each test file uses another part of it
#![allow(dead_code)]

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering::SeqCst};
use std::sync::{Arc, Mutex, OnceLock};

use device::{Mux, Records};
use idevice::ReadWrite;
use plist::{Dictionary, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, watch};
use tokio_rustls::rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio_rustls::rustls::{crypto::ring, ServerConfig};
use tokio_rustls::TlsAcceptor;

pub const UDID: &str = "00008110-000000000000001E";
type Sock = Box<dyn ReadWrite>;
type Io<T> = std::io::Result<T>;

macro_rules! dict {
    ($($k:literal : $v:expr),* $(,)?) => {{
        #[allow(unused_mut)]
        let mut d = Dictionary::new();
        $(d.insert($k.into(), Value::from($v));)*
        d
    }};
}
#[allow(unused_imports)]
pub(crate) use dict;

struct Identity {
    tls: Arc<ServerConfig>,
    record: Vec<u8>,
}

/// One made-up certificate for the phone and for the host.
#[allow(deprecated)]
fn identity() -> &'static Identity {
    static I: OnceLock<Identity> = OnceLock::new();
    I.get_or_init(|| {
        // over Wi-Fi only RSA counts as proof, as with a real phone
        let key = rcgen::KeyPair::from_pem(include_str!("../../../airplay/tests/data/test_only_rsa.pem")).unwrap();
        let c = rcgen::CertificateParams::new(["Device".to_string()]).unwrap().self_signed(&key).unwrap();
        let (key, pem) = (PrivateKeyDer::from(PrivatePkcs8KeyDer::from(key.serialize_der())), key.serialize_pem());
        let tls = ServerConfig::builder_with_provider(Arc::new(ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![c.der().clone()], key)
            .unwrap();
        let (cert, key) = (Value::Data(c.pem().into_bytes()), Value::Data(pem.into_bytes()));
        let d = dict! {
            "DeviceCertificate": cert.clone(), "HostCertificate": cert.clone(), "RootCertificate": cert,
            "HostPrivateKey": key.clone(), "RootPrivateKey": key,
            "SystemBUID": "BUID", "HostID": "KNOWN-HOST",
        };
        let mut record = Vec::new();
        Value::Dictionary(d).to_writer_xml(&mut record).unwrap();
        Identity { tls: Arc::new(tls), record }
    })
}

#[derive(Default)]
pub struct Memory(pub Mutex<Vec<Vec<u8>>>, pub Mutex<Vec<Vec<u8>>>);

impl Records for Memory {
    fn load(&self, _: &str) -> Vec<Vec<u8>> {
        self.0.lock().unwrap().clone()
    }
    fn known(&self) -> Vec<String> {
        vec![UDID.into()]
    }
    fn save(&self, _: &str, r: &[u8]) -> Result<(), String> {
        self.0.lock().unwrap().insert(0, r.to_vec());
        Ok(())
    }
    fn dead(&self, _: &str, r: &[u8]) {
        self.1.lock().unwrap().push(r.to_vec());
    }
    fn forget(&self, _: &str) -> bool {
        !std::mem::take(&mut *self.0.lock().unwrap()).is_empty()
    }
}

/// The phone's Trust question.
#[derive(Default)]
pub struct Screen {
    /// Off: nothing ever shows, and nobody answers.
    pub on: bool,
    pub locked: bool,
    /// Whose question shows.
    pub open: Option<String>,
    /// How many ever showed.
    pub shown: u32,
    /// Hosts that got an answer, and which.
    pub answers: BTreeMap<String, bool>,
}

impl Screen {
    fn pair(&mut self, host: &str) -> &'static str {
        match self.answers.get(host) {
            _ if self.locked => "PasswordProtected",
            Some(true) => "",
            Some(false) => "UserDeniedPairing",
            None => {
                if self.on && self.open.is_none() {
                    self.open = Some(host.into());
                    self.shown += 1;
                }
                "PairingDialogResponsePending"
            }
        }
    }
}

/// A pair record that phones which trust `host` accept.
pub fn record(host: &str) -> Vec<u8> {
    let mut d: Dictionary = plist::from_bytes(&identity().record).unwrap();
    d.insert("HostID".into(), host.into());
    let mut b = Vec::new();
    Value::Dictionary(d).to_writer_xml(&mut b).unwrap();
    b
}

/// `host`, with a host key that belongs to another certificate.
pub fn mismatched(host: &str) -> Vec<u8> {
    let key = include_str!("../../../airplay/tests/data/test_only_rsa_2.pem");
    let mut d: Dictionary = plist::from_bytes(&record(host)).unwrap();
    d.insert("HostPrivateKey".into(), Value::Data(key.into()));
    let mut b = Vec::new();
    Value::Dictionary(d).to_writer_xml(&mut b).unwrap();
    b
}

pub struct Phone {
    pub addr: SocketAddr,
    pub id: AtomicU32,
    pub attached: AtomicBool,
    pub trusts: Mutex<HashSet<String>>,
    /// What the next Pair requests are answered with, "" for yes. Empty: pending.
    pub pair: Mutex<VecDeque<&'static str>>,
    /// Error for every StartService.
    pub refuse: Mutex<Option<&'static str>>,
    /// lockdown answers with these bytes instead.
    pub junk: Mutex<Option<Vec<u8>>>,
    pub hang: AtomicBool,
    pub sessions: AtomicU32,
    /// None is a folder.
    pub files: Mutex<BTreeMap<String, Option<Vec<u8>>>>,
    /// Everything drops after this many more file blocks.
    pub blocks: AtomicI64,
    pub asked: Mutex<Vec<String>>,
    pub records: Arc<Memory>,
    /// Pair requests with no answer queued in `pair` go to the Trust question on the screen.
    pub screen: Mutex<Screen>,
    /// Services this iOS version doesn't have, and ones that hang up as soon as they are asked.
    pub absent: Mutex<Vec<&'static str>>,
    pub rude: Mutex<Vec<&'static str>>,
    /// Keys and domains that lockdown has no value for.
    pub without: Mutex<Vec<&'static str>>,
    /// A domain that lockdown never answers about.
    pub mute: Mutex<Option<&'static str>>,
    pub processes: Mutex<Vec<(u32, &'static str)>>,
    /// What goes to open log streams: the process, None for all, and the bytes.
    log: broadcast::Sender<(Option<u32>, Vec<u8>)>,
    /// When files were made, in seconds. Others at the default time.
    pub made: Mutex<BTreeMap<String, i64>>,
    /// Not 0: files that are written get this time, each one second later than the one before.
    pub clock: std::sync::atomic::AtomicI64,
    /// This file says it has so many bytes more than arrive.
    pub short: Mutex<Option<(&'static str, usize)>>,
    /// This file gets longer with every read.
    pub grows: Mutex<Option<&'static str>>,
    /// The phone thinks this long about the size of each group of apps, in ms.
    pub slow: AtomicU32,
    /// And so long about its storage, in ms.
    pub slow_disk: AtomicU32,
    /// What happens right after the next answer about the phone itself.
    pub then: Mutex<Option<Then>>,
    pub battery: Mutex<Option<Dictionary>>,
    /// The id that an untrusted PC left.
    pub untrusted: Mutex<String>,
    cut: watch::Sender<u32>,
    /// lockdownd on the network.
    pub air: SocketAddr,
    /// The phone's setting. Off, it hangs up on everybody.
    pub wifi: AtomicBool,
    /// The AssistiveTouch and Zoom switches as they are given out: nothing, a number or a boolean. Written ones become
    /// numbers. Other values there are only given out.
    pub access: Mutex<Dictionary>,
    /// The switch is taken and stays as it was, or is refused with this.
    pub deaf: AtomicBool,
    pub forbids: Mutex<Option<&'static str>>,
    /// The cable goes as soon as the switch was taken.
    pub cut_after: AtomicBool,
    pub hearts: AtomicU32,
    /// Logins over Wi-Fi.
    pub air_sessions: AtomicU32,
    cut_air: watch::Sender<u32>,
    _rt: Mutex<Option<tokio::runtime::Runtime>>,
}

#[derive(Clone, Copy, Debug)]
pub enum Then {
    Distrusts,
    Leaves,
}

pub fn phone() -> Arc<Phone> {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let l = rt.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
    let air = rt.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
    let files = [("/", None), ("/DCIM", None), ("/DCIM/a.jpg", Some(vec![7; 3 << 20])), ("/DCIM/empty", Some(vec![])), ("/x.ips", Some(b"crash".to_vec())), ("/Retired", None), ("/Retired/y.ips", Some(b"old".to_vec())), ("/Documents", None), ("/Documents/n.txt", Some(b"note".to_vec()))];
    let p = Arc::new(Phone {
        addr: l.local_addr().unwrap(),
        id: 3.into(),
        attached: true.into(),
        trusts: Mutex::new(["KNOWN-HOST".to_string()].into()),
        pair: Mutex::default(),
        refuse: Mutex::default(),
        junk: Mutex::default(),
        hang: false.into(),
        sessions: 0.into(),
        files: Mutex::new(files.into_iter().map(|(k, v)| (k.to_string(), v)).collect()),
        blocks: i64::MAX.into(),
        asked: Mutex::default(),
        records: Arc::new(Memory(Mutex::new(vec![identity().record.clone()]), Mutex::default())),
        screen: Mutex::default(),
        untrusted: Mutex::default(),
        absent: Mutex::default(),
        rude: Mutex::default(),
        without: Mutex::default(),
        mute: Mutex::default(),
        processes: Mutex::new(vec![(1, "launchd"), (58, "SpringBoard"), (77, "a")]),
        log: broadcast::channel(4096).0,
        made: Mutex::default(),
        clock: Default::default(),
        short: Mutex::default(),
        grows: Mutex::default(),
        slow: 0.into(),
        slow_disk: Default::default(),
        then: Mutex::default(),
        battery: Mutex::default(),
        cut: watch::channel(0).0,
        air: air.local_addr().unwrap(),
        wifi: false.into(),
        access: Mutex::default(),
        deaf: false.into(),
        forbids: Mutex::default(),
        cut_after: false.into(),
        hearts: 0.into(),
        air_sessions: 0.into(),
        cut_air: watch::channel(0).0,
        _rt: Mutex::default(),
    });
    let q = p.clone();
    rt.spawn(async move {
        while let Ok((s, _)) = l.accept().await {
            let q = q.clone();
            tokio::spawn(async move {
                let mut cut = q.cut.subscribe();
                tokio::select! { _ = q.serve(s) => {}, _ = cut.changed() => {} }
            });
        }
    });
    let q = p.clone();
    rt.spawn(async move {
        while let Ok((s, _)) = air.accept().await {
            if q.wifi.load(SeqCst) {
                q.clone().on_air(async move |p| p.lockdown(Box::new(s), true).await);
            }
        }
    });
    *p._rt.lock().unwrap() = Some(rt);
    p
}

impl Phone {
    pub fn mux(self: &Arc<Self>) -> Mux {
        Mux::new(self.addr, self.records.clone())
    }

    /// A line in the phone's log, for the streams that are open and take this process.
    pub fn log(&self, pid: u32, level: u8, path: &str, message: &str) {
        let _ = self.log.send((Some(pid), Self::record(pid, level, path, message)));
    }

    /// The same from a phone that sends every process's lines, whatever was asked for.
    pub fn log_unfiltered(&self, pid: u32, path: &str, message: &str) {
        self.log_bytes(&Self::record(pid, 0, path, message));
    }

    fn record(pid: u32, level: u8, path: &str, message: &str) -> Vec<u8> {
        let mut b = vec![0; 129];
        (b[0], b[1], b[68]) = (2, 8, level);
        b[5..9].copy_from_slice(&129u32.to_le_bytes());
        b[9..13].copy_from_slice(&pid.to_le_bytes());
        b[37..39].copy_from_slice(&(path.len() as u16 + 1).to_le_bytes());
        b[107..109].copy_from_slice(&1u16.to_le_bytes());
        b[109..113].copy_from_slice(&(message.len() as u32 + 1).to_le_bytes());
        for s in [path, "", message] {
            b.extend_from_slice(s.as_bytes());
            b.push(0);
        }
        let mut m = vec![2];
        m.extend_from_slice(&(b.len() as u32).to_le_bytes());
        m.extend_from_slice(&b);
        m
    }

    pub fn front(&self, what: &str) {
        self.log(58, 0, "/System/Library/CoreServices/SpringBoard.app/SpringBoard", &format!("Front display did change: {what}"));
    }

    /// Anything, to every stream.
    pub fn log_bytes(&self, b: &[u8]) {
        let _ = self.log.send((None, b.to_vec()));
    }

    /// Log streams that are open.
    pub fn streams(&self) -> usize {
        self.log.receiver_count()
    }

    pub fn file(&self, path: &str, made: i64, body: &[u8]) {
        self.files.lock().unwrap().insert(path.into(), Some(body.to_vec()));
        self.made.lock().unwrap().insert(path.into(), made);
    }

    /// The user answers what shows. Whose question it was.
    pub fn tap(&self, trust: bool) -> String {
        let mut s = self.screen.lock().unwrap();
        let host = s.open.take().expect("a question to answer");
        s.answers.insert(host.clone(), trust);
        if trust {
            self.trusts.lock().unwrap().insert(host.clone());
        }
        host
    }

    /// Apple's software asks. It writes its record when it is told to, not here.
    pub fn apple_asks(&self) {
        self.screen.lock().unwrap().pair("APPLE");
    }

    pub fn shown(&self) -> u32 {
        self.screen.lock().unwrap().shown
    }

    /// Who sent Pair requests, each once.
    pub fn askers(&self) -> Vec<String> {
        let mut v: Vec<String> = self.asked.lock().unwrap().iter().filter_map(|a| a.strip_prefix("pair ").map(str::to_owned)).collect();
        v.dedup();
        v
    }

    /// Pulls the cable.
    pub fn unplug(&self) {
        self.attached.store(false, SeqCst);
        self.drop_all();
    }

    /// Out of reach of the Wi-Fi.
    pub fn leave(&self) {
        self.wifi.store(false, SeqCst);
        self.cut_air.send_modify(|n| *n += 1);
    }

    fn on_air<F: std::future::Future<Output = Io<()>> + Send>(self: Arc<Self>, f: impl FnOnce(Arc<Self>) -> F + Send + 'static) {
        tokio::spawn(async move {
            let mut cut = self.cut_air.subscribe();
            tokio::select! { _ = f(self.clone()) => {}, _ = cut.changed() => {} }
        });
    }

    /// Drops every connection, as a capture restart does. The phone comes back under a new id.
    pub fn drop_all(&self) {
        self.id.fetch_add(1, SeqCst);
        self.cut.send_modify(|n| *n += 1);
    }

    fn told(&self, what: impl Into<String>) {
        self.asked.lock().unwrap().push(what.into());
    }

    fn device(&self) -> Dictionary {
        let id = self.id.load(SeqCst);
        dict! { "DeviceID": id, "MessageType": "Attached", "Properties": dict! { "ConnectionType": "USB", "DeviceID": id, "SerialNumber": UDID } }
    }

    async fn serve(self: &Arc<Self>, mut s: TcpStream) -> Io<()> {
        loop {
            let mut h = [0; 16];
            s.read_exact(&mut h).await?;
            let mut b = vec![0; u32::from_le_bytes(h[..4].try_into().unwrap()) as usize - 16];
            s.read_exact(&mut b).await?;
            let r: Dictionary = plist::from_bytes(&b).unwrap();
            let here = self.attached.load(SeqCst);
            match r["MessageType"].as_string().unwrap() {
                "ListDevices" => {
                    let l = if here { vec![Value::Dictionary(self.device())] } else { vec![] };
                    mux_send(&mut s, dict! { "DeviceList": Value::Array(l) }).await?;
                }
                "Listen" => {
                    mux_send(&mut s, dict! { "MessageType": "Result", "Number": 0 }).await?;
                    if here {
                        mux_send(&mut s, self.device()).await?;
                    }
                    let id = self.id.load(SeqCst);
                    while self.attached.load(SeqCst) == here {
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    }
                    if here {
                        mux_send(&mut s, dict! { "MessageType": "Detached", "DeviceID": id }).await?;
                    } else {
                        mux_send(&mut s, self.device()).await?;
                    }
                    std::future::pending::<()>().await;
                }
                "Connect" => {
                    let ok = here && r["DeviceID"].as_unsigned_integer() == Some(self.id.load(SeqCst).into());
                    mux_send(&mut s, dict! { "MessageType": "Result", "Number": if ok { 0 } else { 2 } }).await?;
                    if !ok {
                        return Ok(());
                    }
                    let port = (r["PortNumber"].as_unsigned_integer().unwrap() as u16).swap_bytes();
                    return if port == 62078 { self.lockdown(Box::new(s), false).await } else { self.service(port, s, port as usize - 1000 != SYSLOG).await };
                }
                _ => return Ok(()),
            }
        }
    }

    async fn lockdown(self: &Arc<Self>, mut s: Sock, air: bool) -> Io<()> {
        loop {
            let r = recv(&mut s).await?;
            if self.hang.load(SeqCst) {
                std::future::pending::<()>().await;
            }
            let junk = self.junk.lock().unwrap().clone();
            if let Some(j) = junk {
                s.write_all(&j).await?;
                return s.flush().await;
            }
            let no = |e: &str| dict! { "Error": e };
            match r["Request"].as_string().unwrap() {
                "GetValue" => {
                    let k = r.get("Key").and_then(Value::as_string);
                    let domain = r.get("Domain").and_then(Value::as_string);
                    let mute = *self.mute.lock().unwrap();
                    if mute.is_some() && mute == domain {
                        std::future::pending::<()>().await;
                    }
                    let without = self.without.lock().unwrap().clone();
                    let v = match (domain, k) {
                        (Some(d), _) if without.contains(&d) => None,
                        (None, Some("DevicePublicKey")) => Some(Value::Data(include_bytes!("device_public_key.pem").to_vec())),
                        (None, k) => {
                            let mut d = dict! {
                                "TimeZone": "Europe/Berlin", "Uses24HourClock": true,
                                "DeviceName": "Test phone", "ProductType": "iPhone14,8", "ProductVersion": "26.4.2", "UniqueDeviceID": UDID,
                                "BluetoothAddress": "aa:bb:cc:dd:ee:ff", "HostAttached": true, "UntrustedHostBUID": self.untrusted.lock().unwrap().clone(), "PasswordProtected": self.screen.lock().unwrap().locked, "WiFiAddress": "aa:bb:cc:dd:ee:f0",
                                "TimeIntervalSince1970": 1_700_000_000.5, "TimeZoneOffsetFromUTC": 7200.0,
                            };
                            without.iter().for_each(|k| drop(d.remove(k)));
                            match k {
                                Some(k) => d.get(k).cloned(),
                                None => Some(Value::Dictionary(d)),
                            }
                        }
                        (Some("com.apple.international"), Some(_)) => Some("en-GB".into()),
                        (Some("com.apple.international"), None) => Some(Value::Dictionary(dict! { "Language": "en-GB", "Locale": "de_DE" })),
                        (Some("com.apple.mobile.battery"), _) => Some(Value::Dictionary(dict! { "BatteryCurrentCapacity": 81, "BatteryIsCharging": true, "ExternalConnected": true, "FullyCharged": false })),
                        (Some("com.apple.disk_usage"), _) if self.slow_disk.load(SeqCst) > 0 => {
                            tokio::time::sleep(std::time::Duration::from_millis(self.slow_disk.load(SeqCst).into())).await;
                            None
                        }
                        (Some("com.apple.disk_usage"), _) => Some(Value::Dictionary(dict! { "TotalDiskCapacity": 128_000_000_000i64, "TotalDataCapacity": 120_184_197_120i64, "AmountDataAvailable": 5_000_000_000i64, "TotalDataAvailable": 100_030_000_000i64 })),
                        (Some("com.apple.mobile.wireless_lockdown"), _) => self.wifi.load(SeqCst).then_some(true.into()),
                        (Some("com.apple.Accessibility"), Some(k)) => self.access.lock().unwrap().get(k).cloned(),
                        (Some("com.apple.Accessibility"), None) => Some(Value::Dictionary(self.access.lock().unwrap().clone())),
                        _ => None,
                    };
                    let mut d = v.map_or_else(|| no("MissingValue"), |v| dict! { "Value": v });
                    d.insert("Request".into(), "GetValue".into());
                    send(&mut s, d).await?;
                    if domain.is_none() && k.is_none() {
                        match self.then.lock().unwrap().take() {
                            Some(Then::Distrusts) => {
                                self.trusts.lock().unwrap().clear();
                                self.drop_all();
                            }
                            Some(Then::Leaves) => self.unplug(),
                            None => {}
                        }
                    }
                }
                "SetValue" if r["Domain"].as_string() == Some("com.apple.Accessibility") => {
                    // no other setting of the phone, and never over Wi-Fi
                    let k = r["Key"].as_string().unwrap();
                    assert!(!air && ["AssistiveTouchEnabledByiTunes", "ZoomTouchEnabledByiTunes"].contains(&k));
                    let on = r["Value"].as_boolean().unwrap();
                    self.told(format!("switch {k} {on}"));
                    let no_way = *self.forbids.lock().unwrap();
                    if let Some(e) = no_way {
                        send(&mut s, no(e)).await?;
                        continue;
                    }
                    if !self.deaf.load(SeqCst) {
                        self.access.lock().unwrap().insert(k.into(), Value::Integer((on as i64).into()));
                    }
                    if self.cut_after.swap(false, SeqCst) {
                        self.unplug();
                    }
                    send(&mut s, dict! { "Request": "SetValue" }).await?;
                }
                "SetValue" => {
                    assert!(!air && r["Domain"].as_string() == Some("com.apple.mobile.wireless_lockdown") && r["Key"].as_string() == Some("EnableWifiConnections"));
                    self.wifi.store(r["Value"].as_boolean().unwrap(), SeqCst);
                    send(&mut s, dict! { "Request": "SetValue" }).await?;
                }
                "Pair" => {
                    let a = self.pair.lock().unwrap().pop_front();
                    let rec = r["PairRecord"].as_dictionary().unwrap();
                    let a = a.unwrap_or_else(|| self.screen.lock().unwrap().pair(rec["HostID"].as_string().unwrap()));
                    self.told(format!("pair {}", rec["HostID"].as_string().unwrap()));
                    if a.is_empty() {
                        self.trusts.lock().unwrap().insert(rec["HostID"].as_string().unwrap().into());
                    }
                    send(&mut s, if a.is_empty() { dict! { "EscrowBag": Value::Data(vec![1; 32]) } } else { no(a) }).await?;
                }
                "StartSession" => {
                    if !self.trusts.lock().unwrap().contains(r["HostID"].as_string().unwrap()) {
                        send(&mut s, no("InvalidHostID")).await?;
                        continue;
                    }
                    if air { &self.air_sessions } else { &self.sessions }.fetch_add(1, SeqCst);
                    send(&mut s, dict! { "SessionID": "S", "EnableSessionSSL": true }).await?;
                    if r["HostID"].as_string() == Some("NO-TLS") {
                        // another phone's record: the keys don't fit
                        s.write_all(&[0x15, 3, 3, 0, 2, 2, 40]).await?;
                        s.flush().await?;
                        std::future::pending::<()>().await;
                    }
                    s = tls(s).await?;
                }
                "StartService" => {
                    let e = *self.refuse.lock().unwrap();
                    if air {
                        let name = r["Service"].as_string().unwrap().to_owned();
                        if name == "com.apple.pcapd" {
                            send(&mut s, no("InvalidService")).await?;
                            continue;
                        }
                        let l = TcpListener::bind("127.0.0.1:0").await?;
                        send(&mut s, dict! { "Port": l.local_addr()?.port(), "EnableServiceSSL": true }).await?;
                        let n = SERVICES.iter().position(|s| *s == name).unwrap();
                        self.clone().on_air(async move |p| p.service(1000 + n as u16, l.accept().await?.0, true).await);
                        continue;
                    }
                    let port = SERVICES.iter().position(|n| *n == r["Service"].as_string().unwrap());
                    let absent = self.absent.lock().unwrap().contains(&r["Service"].as_string().unwrap());
                    send(&mut s, match (e, port) {
                        (Some(e), _) => no(e),
                        _ if absent => no("InvalidService"),
                        (_, None) => no("InvalidService"),
                        // the log goes without TLS, to cover both
                        (_, Some(p)) => dict! { "Port": 1000 + p as i64, "EnableServiceSSL": p != SYSLOG },
                    })
                    .await?;
                }
                _ => send(&mut s, no("InvalidRequest")).await?,
            }
        }
    }

    async fn service(&self, port: u16, s: TcpStream, secure: bool) -> Io<()> {
        let n = port as usize - 1000;
        let mut s: Sock = if secure { tls(Box::new(s)).await? } else { Box::new(s) };
        if self.rude.lock().unwrap().contains(&SERVICES[n]) {
            return Ok(());
        }
        match SERVICES[n] {
            "com.apple.os_trace_relay" => {
                let r = recv(&mut s).await?;
                let mut log = self.log.subscribe();
                let what = r["Request"].as_string().unwrap().to_owned();
                let pid = r.get("Pid").and_then(Value::as_signed_integer).unwrap_or(-1);
                if what == "PidList" {
                    let all = self.processes.lock().unwrap().iter().map(|(p, n)| (p.to_string(), Value::Dictionary(dict! { "ProcessName": *n }))).collect::<Dictionary>();
                    s.write_u8(1).await?;
                    return send(&mut s, dict! { "Status": "RequestSuccessful", "Payload": all }).await;
                }
                self.told(format!("{what} {pid} {} {}", r["MessageFilter"].as_signed_integer().unwrap(), r["StreamFlags"].as_signed_integer().unwrap()));
                s.write_u8(1).await?;
                send(&mut s, dict! { "Status": "RequestSuccessful" }).await?;
                // the client says nothing more, so what comes from it is its end
                let (mut from, mut to) = tokio::io::split(s);
                let mut one = [0; 1];
                let mut gone = std::pin::pin!(from.read(&mut one));
                loop {
                    let (of, b) = tokio::select! {
                        _ = &mut gone => return Ok(()),
                        l = log.recv() => match l { Ok(l) => l, Err(_) => return Ok(()) },
                    };
                    if pid == -1 || of.is_none_or(|p| i64::from(p) == pid) {
                        to.write_all(&b).await?;
                        to.flush().await?;
                    }
                }
            }
            "com.apple.afc" | "com.apple.crashreportcopymobile" => self.afc(s).await,
            "com.apple.mobile.heartbeat" => {
                self.hearts.fetch_add(1, SeqCst);
                loop {
                    send(&mut s, dict! { "Command": "Marco", "Interval": 1 }).await?;
                    assert_eq!(recv(&mut s).await?["Command"].as_string(), Some("Polo"));
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            }
            "com.apple.crashreportmover" => {
                s.write_all(b"ping").await?;
                s.flush().await
            }
            "com.apple.mobile.house_arrest" => {
                let r = recv(&mut s).await?;
                if r["Identifier"].as_string() != Some("com.x.shares") {
                    return send(&mut s, dict! { "Error": "InstallationLookupFailed" }).await;
                }
                send(&mut s, dict! { "Status": "Complete" }).await?;
                self.afc(s).await
            }
            "com.apple.syslog_relay" => {
                for i in 0u32.. {
                    s.write_all(format!("Dec 27 10:00:00 iPhone SpringBoard(X)[58] <Notice>: line {i}\n\0Dec 27 10:00:00 iPhone other[9] <Notice>: line {i}\n\0").as_bytes()).await?;
                    tokio::time::sleep(std::time::Duration::from_millis(2)).await;
                }
                Ok(())
            }
            "com.apple.pcapd" => loop {
                let mut p = vec![0; 95 + 20];
                p[3] = 95;
                p[8] = 20;
                p[20] = 14;
                send_value(&mut s, Value::Data(p)).await?;
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            },
            _ => loop {
                let r = recv(&mut s).await?;
                let what = r.get("Command").or(r.get("command")).or(r.get("Request")).unwrap().as_string().unwrap().to_string();
                let of = ["ApplicationIdentifier", "Name", "PackagePath"].iter().find_map(|k| r.get(k)).and_then(Value::as_string).unwrap_or("");
                self.told(format!("{what} {of}").trim());
                match &*what {
                    "getInterfaceOrientation" => send(&mut s, dict! { "interfaceOrientation": 3 }).await?,
                    "getIconPNGData" => send(&mut s, dict! { "pngData": Value::Data(b"\x89PNG".to_vec()) }).await?,
                    "Browse" => {
                        let app = |id: &str, t: &str, hidden: bool| {
                            let tags = Value::Array(if hidden { vec!["hidden".into()] } else { vec![] });
                            Value::Dictionary(dict! { "CFBundleIdentifier": id, "CFBundleDisplayName": id.to_uppercase(), "CFBundleShortVersionString": "1.2", "ApplicationType": t, "CFBundleExecutable": id.rsplit('.').next().unwrap(), "UIFileSharingEnabled": t == "User", "SBAppTags": tags })
                        };
                        let any = r["ClientOptions"].as_dictionary().unwrap()["ApplicationType"].as_string() == Some("Any");
                        send(&mut s, dict! { "Status": "BrowsingApplications", "CurrentList": Value::Array(vec![app("com.x.b", "User", false), app("com.x.a", "User", false)]) }).await?;
                        if any {
                            send(&mut s, dict! { "Status": "BrowsingApplications", "CurrentList": Value::Array(vec![app("com.apple.s", "System", false), app("com.apple.h", "System", true)]) }).await?;
                        }
                        send(&mut s, dict! { "Status": "Complete" }).await?;
                    }
                    "Lookup" => {
                        tokio::time::sleep(std::time::Duration::from_millis(self.slow.load(SeqCst).into())).await;
                        let ids = r["ClientOptions"].as_dictionary().unwrap()["BundleIDs"].as_array().unwrap();
                        self.told(format!("Lookup {}", ids.iter().map(|i| i.as_string().unwrap()).collect::<Vec<_>>().join(" ")));
                        let one = |id: &Value| {
                            let tags = Value::Array(if id.as_string() == Some("com.apple.h") { vec!["hidden".into()] } else { vec![] });
                            let id = id.as_string().unwrap().to_owned();
                            let n = 1000 * i64::from(*id.as_bytes().last().unwrap());
                            (id.clone(), Value::Dictionary(dict! { "CFBundleIdentifier": id, "CFBundleShortVersionString": "1.2", "ApplicationType": "User", "UIFileSharingEnabled": true, "SBAppTags": tags, "StaticDiskUsage": n, "DynamicDiskUsage": 7 }))
                        };
                        send(&mut s, dict! { "LookupResult": ids.iter().filter(|i| !i.as_string().is_some_and(|i| i.starts_with("not.") || i == "com.x.none")).map(one).collect::<Dictionary>() }).await?;
                    }
                    "IORegistry" => {
                        let b = self.battery.lock().unwrap().clone().filter(|_| r["EntryClass"].as_string() == Some("IOPMPowerSource"));
                        send(&mut s, dict! { "Status": "Success", "Diagnostics": b.map_or_else(Dictionary::new, |b| dict! { "IORegistry": b }) }).await?;
                    }
                    "Install" | "Uninstall" => {
                        send(&mut s, dict! { "Status": "Working", "PercentComplete": 50 }).await?;
                        send(&mut s, dict! { "Status": "Complete" }).await?;
                    }
                    "ObserveNotification" => send(&mut s, dict! { "Command": "RelayNotification", "Name": of }).await?,
                    "PostNotification" => {}
                    "Shutdown" if r.contains_key("Command") => send(&mut s, dict! { "Command": "ProxyDeath" }).await?,
                    // the cable is out before the phone answers
                    "Sleep" => return Ok(()),
                    _ => send(&mut s, dict! { "Status": "Success" }).await?,
                }
            },
        }
    }

    async fn afc(&self, mut s: Sock) -> Io<()> {
        let mut open: Vec<(String, usize)> = Vec::new();
        loop {
            let mut h = [0; 40];
            s.read_exact(&mut h).await?;
            let n = |i: usize| u64::from_le_bytes(h[i * 8..i * 8 + 8].try_into().unwrap());
            let (args, op, number) = (n(2) as usize - 40, n(4), n(3));
            let mut b = vec![0; n(1) as usize - 40];
            s.read_exact(&mut b).await?;
            let data = b.split_off(args);
            let path = || String::from_utf8(b.clone()).unwrap();
            let file = || u64::from_le_bytes(b[..8].try_into().unwrap()) as usize - 1;
            let status = |c: u64| (1, c.to_le_bytes().to_vec(), vec![]);
            let mut last = false;
            let (op, args, data): (u64, Vec<u8>, Vec<u8>) = {
                let mut f = self.files.lock().unwrap();
                match op {
                    3 => {
                        let p = path();
                        let pre = format!("{}/", p.trim_end_matches('/'));
                        match f.get(&p) {
                            Some(None) => {
                                let mut v = b".\0..\0".to_vec();
                                for k in f.keys().filter_map(|k| k.strip_prefix(&pre)).filter(|k| !k.is_empty() && !k.contains('/')) {
                                    v.extend_from_slice(k.as_bytes());
                                    v.push(0);
                                }
                                (2, vec![], v)
                            }
                            Some(_) => status(7),
                            None => status(8),
                        }
                    }
                    10 => match f.get(&path()) {
                        Some(e) => {
                            let kind = if e.is_some() { "S_IFREG" } else { "S_IFDIR" };
                            let more = self.short.lock().unwrap().filter(|s| s.0 == path()).map_or(0, |s| s.1);
                            let len = e.as_ref().map_or(64, Vec::len) + more;
                            let made = self.made.lock().unwrap().get(&path()).copied().unwrap_or(1_700_000_000);
                            (2, vec![], format!("st_size\0{len}\0st_ifmt\0{kind}\0st_mtime\0{made}000000000\0st_birthtime\0{made}000000000\0").into_bytes())
                        }
                        None => status(8),
                    },
                    11 => {
                        let has = !self.without.lock().unwrap().contains(&"FSTotalBytes");
                        let mut all = vec!["Model", "iPhone14,8"];
                        if has {
                            all.extend(["FSTotalBytes", "127000000000", "FSFreeBytes", "4000000000", "FSBlockSize", "4096"]);
                        }
                        (2, vec![], format!("{}\0", all.join("\0")).into_bytes())
                    }
                    8 => match f.remove(&path()) {
                        Some(_) => status(0),
                        None => status(8),
                    },
                    9 => {
                        f.insert(format!("/{}", path().trim_start_matches('/')), None);
                        status(0)
                    }
                    13 => {
                        let mode = b[0];
                        let p = format!("/{}", String::from_utf8(b[8..].to_vec()).unwrap().trim_start_matches('/'));
                        if mode == 3 {
                            f.insert(p.clone(), Some(vec![]));
                            if self.clock.load(SeqCst) != 0 {
                                self.made.lock().unwrap().insert(p.clone(), self.clock.fetch_add(1, SeqCst));
                            }
                        }
                        open.push((p, 0));
                        (14, (open.len() as u64).to_le_bytes().to_vec(), vec![])
                    }
                    15 | 16 => {
                        last = self.blocks.fetch_sub(1, SeqCst) == 0;
                        let (p, at) = &mut open[file()];
                        let c = f.get_mut(p).unwrap().as_mut().unwrap();
                        if op == 16 {
                            c.extend_from_slice(&data);
                            status(0)
                        } else {
                            let want = u64::from_le_bytes(b[8..16].try_into().unwrap()) as usize;
                            let v = c[*at..(*at + want).min(c.len())].to_vec();
                            *at += v.len();
                            if self.grows.lock().unwrap().is_some_and(|g| g == p.as_str()) && !v.is_empty() {
                                c.insert(0, 0);
                                *at += 1;
                            }
                            (2, vec![], v)
                        }
                    }
                    20 => status(0),
                    _ => status(15),
                }
            };
            if last {
                self.drop_all();
                std::future::pending::<()>().await;
            }
            let this = 40 + args.len();
            let mut m = b"CFA6LPAA".to_vec();
            for n in [(this + data.len()) as u64, this as u64, number, op] {
                m.extend_from_slice(&n.to_le_bytes());
            }
            m.extend_from_slice(&args);
            m.extend_from_slice(&data);
            s.write_all(&m).await?;
            s.flush().await?;
        }
    }
}

const SYSLOG: usize = 1;
const SERVICES: &[&str] = &[
    "com.apple.afc",
    "com.apple.syslog_relay",
    "com.apple.crashreportcopymobile",
    "com.apple.crashreportmover",
    "com.apple.mobile.house_arrest",
    "com.apple.mobile.installation_proxy",
    "com.apple.springboardservices",
    "com.apple.mobile.diagnostics_relay",
    "com.apple.mobile.notification_proxy",
    "com.apple.pcapd",
    "com.apple.mobile.heartbeat",
    "com.apple.os_trace_relay",
];

async fn tls(s: Sock) -> Io<Sock> {
    Ok(Box::new(TlsAcceptor::from(identity().tls.clone()).accept(s).await?))
}

async fn recv(s: &mut Sock) -> Io<Dictionary> {
    let mut b = vec![0; s.read_u32().await? as usize];
    s.read_exact(&mut b).await?;
    Ok(plist::from_bytes(&b).unwrap())
}

async fn send(s: &mut Sock, d: Dictionary) -> Io<()> {
    send_value(s, Value::Dictionary(d)).await
}

async fn send_value(s: &mut Sock, v: Value) -> Io<()> {
    let mut b = Vec::new();
    v.to_writer_binary(&mut b).unwrap();
    s.write_u32(b.len() as u32).await?;
    s.write_all(&b).await?;
    s.flush().await
}

async fn mux_send(s: &mut TcpStream, d: Dictionary) -> Io<()> {
    let mut b = Vec::new();
    Value::Dictionary(d).to_writer_xml(&mut b).unwrap();
    let mut m = Vec::new();
    for n in [b.len() as u32 + 16, 1, 8, 1] {
        m.extend_from_slice(&n.to_le_bytes());
    }
    m.extend_from_slice(&b);
    s.write_all(&m).await
}
