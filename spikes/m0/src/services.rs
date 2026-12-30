//! csmuxd and lockdown services, through `idevice`.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use idevice::pairing_file::PairingFile;
use idevice::services::lockdown::LockdownClient;
use idevice::services::syslog_relay::SyslogRelayClient;
use idevice::usbmuxd::{UsbmuxdAddr, UsbmuxdDevice};
use idevice::{Idevice, IdeviceError};

use crate::say;

const LABEL: &str = "iphone-mcp";
const LOCKDOWN: u16 = 62078;

/// `USB\VID_05AC&PID_12A8\000081100000...` -> `00008110-0000...`
pub fn udid_of(instance_id: &str) -> String {
    let s = instance_id.rsplit('\\').next().unwrap_or("").to_string();
    if s.len() == 24 { format!("{}-{}", &s[..8], &s[8..]) } else { s }
}

/// csmuxd for as long as this lives.
pub struct Muxd(Option<std::thread::JoinHandle<i32>>);

impl Muxd {
    /// None when libusb0.dll cannot be put next to the exe (the signed copy that matches the driver).
    pub fn start() -> Option<Muxd> {
        let r = setup::copy_libusb0_dll(&Default::default(), &winbase::setup::Log::new());
        if r.failed() {
            say!("libusb0.dll: {}", r.message());
            return None;
        }
        Some(Muxd(Some(std::thread::spawn(|| usb::csmuxd::run_muxd(Default::default())))))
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

fn addr() -> UsbmuxdAddr {
    UsbmuxdAddr::TcpSocket(SocketAddr::from(([127, 0, 0, 1], usb::csmuxd::PORT)))
}

async fn device() -> Result<UsbmuxdDevice, IdeviceError> {
    addr().connect(1).await?.get_devices().await?.into_iter().next().ok_or(IdeviceError::DeviceNotFound)
}

async fn wait_device(most: Duration) -> Result<UsbmuxdDevice, IdeviceError> {
    let end = Instant::now() + most;
    loop {
        match device().await {
            Ok(d) => return Ok(d),
            Err(e) if Instant::now() > end => return Err(e),
            Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    }
}

async fn open(id: u32, port: u16) -> Result<Idevice, IdeviceError> {
    addr().connect(2).await?.connect_to_device(id, port, LABEL).await
}

async fn paired(id: u32, rec: &PairingFile) -> Result<LockdownClient, IdeviceError> {
    let mut l = LockdownClient::new(open(id, LOCKDOWN).await?);
    l.start_session(rec).await?;
    Ok(l)
}

async fn service(id: u32, l: &mut LockdownClient, rec: &PairingFile, name: &str) -> Result<Idevice, IdeviceError> {
    let (port, tls) = l.start_service(name).await?;
    let mut s = open(id, port).await?;
    if tls {
        s.start_session(rec, false).await?;
    }
    Ok(s)
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("tokio")
}

/// Ours, or Apple's when `apple_too`.
fn record(udid: &str, apple_too: bool) -> Option<(PairingFile, &'static str)> {
    let parse = |b: Vec<u8>| PairingFile::from_bytes(&b).ok();
    if let Some(r) = usb::lockdown::store::load(udid).and_then(parse) {
        return Some((r, "our own pair record"));
    }
    let apple = apple_too.then(|| std::fs::read(usb::lockdown::pair_record_path(udid)).ok()).flatten();
    apple.and_then(parse).map(|r| (r, "Apple's pair record"))
}

/// Check 0.2. Always pairs as a new host, so the phone must show its Trust prompt.
pub fn trust() -> i32 {
    runtime().block_on(async {
        let dev = match wait_device(Duration::from_secs(10)).await {
            Ok(d) => d,
            Err(e) => {
                say!("0.2 FAIL: csmuxd lists no phone ({e}); {}", usb::csmuxd::attach_error());
                return 1;
            }
        };
        say!("Tap Trust on the phone and enter the passcode (waiting up to 90 s)");
        let host = uuid::Uuid::new_v4().to_string().to_uppercase();
        let buid = uuid::Uuid::new_v4().to_string().to_uppercase();
        let end = Instant::now() + Duration::from_secs(90);
        let t = Instant::now();
        let rec = loop {
            let left = end.saturating_duration_since(Instant::now());
            let once = async {
                let mut l = LockdownClient::new(open(dev.device_id, LOCKDOWN).await?);
                l.pair(host.clone(), buid.clone(), Some(LABEL)).await
            };
            match tokio::time::timeout(left, once).await {
                Ok(Ok(r)) => break r,
                Ok(Err(IdeviceError::PasswordProtected)) => say!("the phone is locked: unlock it"),
                Ok(Err(IdeviceError::UserDeniedPairing)) => {
                    say!("0.2: Don't Trust was tapped");
                    return 3;
                }
                Ok(Err(e)) => say!("pair: {e}"),
                Err(_) => {
                    say!("0.2 FAIL: no answer to the Trust prompt in 90 s");
                    return 1;
                }
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        };
        say!("paired after {:.1} s", t.elapsed().as_secs_f64());
        match rec.clone().serialize().map_err(|e| e.to_string()).and_then(|b| usb::lockdown::store::save(&dev.udid, &b)) {
            Ok(()) => say!("pair record saved, encrypted for this Windows user"),
            Err(e) => say!("pair record NOT saved: {e}"),
        }
        let (ok, bad) = probe(dev.device_id, &rec).await;
        say!("0.2 {}: services opened {ok}, failed {bad}", if bad == 0 { "PASS" } else { "FAIL" });
        (bad > 0) as i32
    })
}

/// A paired session, a few values, and one connection to each of a few services.
async fn probe(id: u32, rec: &PairingFile) -> (u32, u32) {
    let mut l = match paired(id, rec).await {
        Ok(l) => l,
        Err(e) => {
            say!("StartSession: {e}");
            return (0, 1);
        }
    };
    for k in ["ProductType", "ProductVersion"] {
        say!("{k}: {:?}", l.get_value(Some(k), None).await.ok().and_then(|v| v.into_string()));
    }
    let bat = l.get_value(Some("BatteryCurrentCapacity"), Some("com.apple.mobile.battery")).await;
    say!("battery: {:?}", bat.ok().and_then(|v| v.as_unsigned_integer()));
    let (mut ok, mut bad) = (0, 0);
    for name in ["com.apple.afc", "com.apple.mobile.installation_proxy", "com.apple.springboardservices", "com.apple.syslog_relay", "com.apple.mobile.diagnostics_relay"] {
        match service(id, &mut l, rec, name).await {
            Ok(_) => ok += 1,
            Err(e) => {
                bad += 1;
                say!("{name}: {e}");
            }
        }
    }
    (ok, bad)
}

/// Steady service traffic beside the capture: the system log, and a fresh lockdown session every 5 s.
pub struct Load {
    rt: Option<tokio::runtime::Runtime>,
    pub ok: Arc<AtomicU64>,
    pub failed: Arc<AtomicU64>,
    pub log_bytes: Arc<AtomicU64>,
    pub log_restarts: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
}

impl Load {
    pub fn start() -> Result<Load, String> {
        let rt = runtime();
        let mut l = Load { rt: None, ok: Default::default(), failed: Default::default(), log_bytes: Default::default(), log_restarts: Default::default(), stop: Default::default() };
        let (dev, rec) = rt.block_on(async {
            let d = wait_device(Duration::from_secs(10)).await.map_err(|e| format!("csmuxd: {e}"))?;
            let (r, which) = record(&d.udid, true).ok_or("no pair record: run `m0 trust` first")?;
            say!("services use {which}");
            Ok::<_, String>((d, r))
        })?;
        let (ok, failed, stop, r) = (l.ok.clone(), l.failed.clone(), l.stop.clone(), rec.clone());
        rt.spawn(async move {
            while !stop.load(Ordering::Relaxed) {
                let one = async {
                    // csmuxd gives the phone a new id only when it restarts, but ask every time
                    let id = device().await?.device_id;
                    let mut c = paired(id, &r).await?;
                    c.get_value(Some("BatteryCurrentCapacity"), Some("com.apple.mobile.battery")).await
                };
                match tokio::time::timeout(Duration::from_secs(10), one).await {
                    Ok(Ok(_)) => ok.fetch_add(1, Ordering::Relaxed),
                    other => {
                        let why = other.map_or("timed out".into(), |r| r.err().map(|e| e.to_string()).unwrap_or_default());
                        say!("lockdown query failed: {why}");
                        failed.fetch_add(1, Ordering::Relaxed)
                    }
                };
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        });
        let (bytes, restarts, stop) = (l.log_bytes.clone(), l.log_restarts.clone(), l.stop.clone());
        rt.spawn(async move {
            let _ = dev;
            while !stop.load(Ordering::Relaxed) {
                let r: Result<(), IdeviceError> = async {
                    let id = device().await?.device_id;
                    let mut c = paired(id, &rec).await?;
                    let mut log = SyslogRelayClient::new(service(id, &mut c, &rec, "com.apple.syslog_relay").await?);
                    loop {
                        // counted, never printed: log lines are private
                        bytes.fetch_add(log.next().await?.len() as u64, Ordering::Relaxed);
                    }
                }
                .await;
                if let Err(e) = r {
                    say!("system log stream ended: {e}");
                }
                restarts.fetch_add(1, Ordering::Relaxed);
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
        l.rt = Some(rt);
        Ok(l)
    }

    pub fn text(&self) -> String {
        let n = |a: &AtomicU64| a.load(Ordering::Relaxed);
        format!("lockdown ok {} failed {}, system log {} KB, log restarts {}", n(&self.ok), n(&self.failed), n(&self.log_bytes) / 1024, n(&self.log_restarts))
    }
}

impl Drop for Load {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(rt) = self.rt.take() {
            rt.shutdown_timeout(Duration::from_secs(1));
        }
    }
}
