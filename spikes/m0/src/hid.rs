//! The Bluetooth side: one chosen phone, pointer and keys for the map under test, and ANCS.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bt::hid::ble::{BleServer, GattEvent, LinkInfo, Subscriber};
use bt::hid::{EncodedReport, GattConfig, PointerMap, Unicode};
use input::keys::{self, Stroke};
use input::pointer;

use crate::halt::{let_go, may_send, pause};
use crate::say;

/// iOS hides an idle pointer after about 2 s, and the next report only wakes it.
const WAKE_AFTER: Duration = Duration::from_millis(1500);
const WAKE_WAIT: Duration = Duration::from_millis(300);

struct Pointer {
    last: Option<Instant>,
    x: f64,
    y: f64,
    buttons: u8,
}

pub struct Hid {
    server: BleServer,
    pub map: PointerMap,
    client: Arc<Mutex<Option<String>>>,
    pointer: Mutex<Pointer>,
    /// Pointer at rest before the press.
    pub settle_ms: AtomicU32,
    /// Between the reports of a stroke with modifiers.
    pub chord_ms: AtomicU32,
    pub press_ms: AtomicU32,
    unicode: bool,
}

fn on_subscribers(subs: &[Subscriber], wanted: Option<&str>, client: &Mutex<Option<String>>) {
    for s in subs {
        say!("subscribed: {} to reports {:?}", s.device_id, s.reports);
    }
    let ready: Vec<&Subscriber> = subs.iter().filter(|s| s.reports.contains(&1) && s.reports.contains(&2)).collect();
    let pick = match (wanted, ready.as_slice()) {
        (Some(w), r) => r.iter().find(|s| s.device_id.eq_ignore_ascii_case(w)).map(|s| s.device_id.clone()),
        (None, [one]) => Some(one.device_id.clone()),
        (None, []) => None,
        (None, _) => {
            say!("more than one phone listens: restart with --client DEVICE-ID");
            None
        }
    };
    let mut c = client.lock().unwrap();
    if *c != pick {
        say!("input goes to: {}", pick.as_deref().unwrap_or("nobody"));
        *c = pick;
    }
}

/// One pairing at a time: iOS reads the service again while it waits.
fn pair(id: String, go: std::sync::mpsc::Sender<()>) {
    static BUSY: AtomicBool = AtomicBool::new(false);
    if BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        let _ = bt::com::init_mta();
        let t = Instant::now();
        let p = match bt::pair::Pairing::new(&id, |kind, code| {
            say!("0.3 pairing asked: kind {kind}, code {code:?}. Tap Pair on the phone");
            true
        }) {
            Ok(p) => p,
            Err(e) => {
                BUSY.store(false, Ordering::SeqCst);
                return say!("0.3 {e}");
            }
        };
        if !p.paired() {
            say!("0.3 inbound pairing handled here: {:?}", bt::pair::take_inbound());
            let r = p.start();
            say!("0.3 pairing from the PC: {r:?} after {:.1} s", t.elapsed().as_secs_f64());
        }
        drop(go);
        // the phone may still pair by itself: its request lands in the same handler
        for _ in 0..60 {
            if p.paired() {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        say!("0.3 paired with {id}: {} after {:.1} s", p.paired(), t.elapsed().as_secs_f64());
        BUSY.store(false, Ordering::SeqCst);
    });
}

impl Hid {
    pub fn start(map: PointerMap, wanted: Option<String>) -> Result<Hid, String> {
        let info = bt::hid::ble::on_winrt(bt::hid::ble::get_adapter_info).map_err(|e| e.to_string())?;
        bt::hid::ble::require_peripheral_capable(&info).map_err(|e| e.to_string())?;
        let unicode = match std::env::var("M0_UNICODE") {
            Ok(v) => Unicode::parse(&v).ok_or("M0_UNICODE: off, apart or keyboard")?,
            Err(_) => Unicode::Off,
        };
        say!("characters (report 5): {unicode:?}");
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let server = BleServer::start(GattConfig { pointer: map, split: std::env::var_os("M0_COMBINED").is_none(), unicode, ..GattConfig::default() }, tx).map_err(|e| e.to_string())?;
        say!("advertising as a keyboard and pointer ({map:?}). The phone shows this PC as {:?}", std::env::var("COMPUTERNAME").unwrap_or_default());
        let client = Arc::new(Mutex::new(None));
        let c = client.clone();
        std::thread::spawn(move || {
            while let Some(e) = rx.blocking_recv() {
                match e {
                    GattEvent::Reading { device_id, go } => pair(device_id, go),
                    GattEvent::Subscribers(s) => on_subscribers(&s, wanted.as_deref(), &c),
                    GattEvent::Link(LinkInfo::Params { interval_us, latency, timeout_ms }) => {
                        say!("link: interval {:.2} ms, latency {latency}, timeout {timeout_ms} ms", interval_us as f64 / 1000.0)
                    }
                    GattEvent::Link(LinkInfo::Requested { ok, detail }) => say!("fast link: ok={ok} {detail}"),
                    // the server is gone; Windows can keep the sender, so the channel never closes
                    GattEvent::Ended => break,
                }
            }
        });
        Ok(Hid { server, map, client, unicode: unicode != Unicode::Off, pointer: Mutex::new(Pointer { last: None, x: 0.5, y: 0.5, buttons: 0 }), settle_ms: AtomicU32::new(120), chord_ms: AtomicU32::new(30), press_ms: AtomicU32::new(50) })
    }

    pub fn client(&self) -> Option<String> {
        self.client.lock().unwrap().clone()
    }

    /// The only way out.
    fn send(&self, r: EncodedReport) -> Result<(), String> {
        may_send()?;
        let c = self.client().ok_or("no phone is subscribed yet: pair it first")?;
        let d = self.server.notify(&c, r).map_err(|e| e.to_string())?;
        if d.ok { Ok(()) } else { Err(format!("report not delivered: {}", d.status)) }
    }

    fn put(&self, p: &mut Pointer, x: f64, y: f64, wheel: i8) -> Result<(), String> {
        (p.x, p.y, p.last) = (x, y, Some(Instant::now()));
        let own = self.map == PointerMap::Absolute;
        self.send(pointer::absolute(if own { p.buttons } else { 0 }, x, y, wheel, 0))
    }

    /// Pointer to a fraction of the screen, in the pointer's own axes. Wakes an idle one first.
    pub fn at(&self, x: f64, y: f64) -> Result<(), String> {
        if self.map == PointerMap::Relative {
            return Err("this map has no absolute position: use `rel`".into());
        }
        let mut p = self.pointer.lock().unwrap();
        if p.last.is_none_or(|t| t.elapsed() > WAKE_AFTER) {
            self.put(&mut p, x, y, 0)?;
            pause(WAKE_WAIT);
        }
        self.put(&mut p, x, y, 0)
    }

    pub fn buttons(&self, b: u8) -> Result<(), String> {
        let mut p = self.pointer.lock().unwrap();
        p.buttons = b;
        match self.map {
            PointerMap::Absolute => {
                let (x, y) = (p.x, p.y);
                self.put(&mut p, x, y, 0)
            }
            m => self.send(pointer::relative(m == PointerMap::AbsolutePlusRelative, b, 0, 0, 0, 0)),
        }
    }

    pub fn rel(&self, dx: i16, dy: i16) -> Result<(), String> {
        let b = self.pointer.lock().unwrap().buttons;
        self.send(pointer::relative(self.map == PointerMap::AbsolutePlusRelative, b, dx, dy, 0, 0))
    }

    pub fn wheel(&self, n: i8) -> Result<(), String> {
        let mut p = self.pointer.lock().unwrap();
        match self.map {
            PointerMap::Relative => self.send(pointer::relative(false, 0, 0, 0, n, 0)),
            _ => {
                let (x, y) = (p.x, p.y);
                self.put(&mut p, x, y, n)
            }
        }
    }

    /// `n` wheel/pan reports, one every `ms` (0: back to back). `rel`: on the relative mouse.
    /// Wheel reports of the relative mouse at given times: `ms,wheel,pan` each.
    pub fn wheels(&self, at: &[(f64, i8, i8)]) -> Result<(), String> {
        let t = Instant::now();
        for &(ms, wheel, pan) in at {
            if let Some(d) = Duration::from_secs_f64(ms / 1000.0).checked_sub(t.elapsed()) {
                pause(d);
            }
            self.send(pointer::relative(true, 0, 0, 0, wheel, pan))?;
        }
        Ok(())
    }

    pub fn stream(&self, rel: bool, wheel: i8, pan: i8, n: u32, ms: f64) -> Result<(), String> {
        let t = Instant::now();
        for i in 0..n {
            let due = Duration::from_secs_f64(ms * i as f64 / 1000.0);
            if let Some(d) = due.checked_sub(t.elapsed()) {
                pause(d);
            }
            if rel {
                self.send(pointer::relative(true, 0, 0, 0, wheel, pan))?;
            } else {
                let (x, y) = { let mut p = self.pointer.lock().unwrap(); p.last = Some(Instant::now()); (p.x, p.y) };
                self.send(pointer::absolute(0, x, y, wheel, pan))?;
            }
        }
        Ok(())
    }

    /// `n` steps on the relative mouse, each `ms` after the one before went out: the product's pacing.
    pub fn burst(&self, wheel: i8, pan: i8, n: u32, ms: f64) -> Result<(), String> {
        for i in 0..n {
            if i > 0 {
                pause(Duration::from_secs_f64(ms / 1000.0));
            }
            self.send(pointer::relative(true, 0, 0, 0, wheel, pan))?;
        }
        Ok(())
    }

    /// `n` steps on a fixed schedule: step i is due `i * ms` after the first was handed over, and at least one
    /// connection interval after the one before was.
    pub fn sched(&self, wheel: i8, pan: i8, n: u32, ms: f64) -> Result<(), String> {
        let first = Instant::now();
        let mut last = first;
        for i in 0..n {
            if i > 0 {
                let due = (first + Duration::from_secs_f64(ms * i as f64 / 1000.0)).max(last + Duration::from_millis(15));
                pause(due.saturating_duration_since(Instant::now()));
            }
            last = Instant::now();
            self.send(pointer::relative(true, 0, 0, 0, wheel, pan))?;
        }
        Ok(())
    }

    pub fn click(&self) -> Result<(), String> {
        self.buttons(pointer::LEFT)?;
        pause(Duration::from_millis(self.press_ms.load(Ordering::Relaxed) as u64));
        self.buttons(0)
    }

    pub fn tap(&self, x: f64, y: f64) -> Result<(), String> {
        self.at(x, y)?;
        pause(Duration::from_millis(self.settle_ms.load(Ordering::Relaxed) as u64));
        self.click()
    }

    /// A drag at an even speed, held at its end for `hold` before the release.
    pub fn drag(&self, a: (f64, f64), b: (f64, f64), ms: u64, hold: u64) -> Result<(), String> {
        self.at(a.0, a.1)?;
        pause(Duration::from_millis(self.settle_ms.load(Ordering::Relaxed) as u64));
        self.buttons(pointer::LEFT)?;
        let (t, total) = (Instant::now(), Duration::from_millis(ms.max(1)));
        loop {
            // one report per connection event
            pause(Duration::from_millis(15));
            let k = (t.elapsed().as_secs_f64() / total.as_secs_f64()).min(1.0);
            self.put(&mut self.pointer.lock().unwrap(), a.0 + (b.0 - a.0) * k, a.1 + (b.1 - a.1) * k, 0)?;
            if k >= 1.0 {
                break;
            }
        }
        pause(Duration::from_millis(hold));
        self.buttons(0)
    }

    pub fn click_with(&self, button: u8, x: f64, y: f64) -> Result<(), String> {
        self.at(x, y)?;
        pause(Duration::from_millis(self.settle_ms.load(Ordering::Relaxed) as u64));
        self.buttons(button)?;
        pause(Duration::from_millis(self.press_ms.load(Ordering::Relaxed) as u64));
        self.buttons(0)
    }

    /// Raw keyboard reports `MODS:USAGE` in hex, one every `ms`.
    pub fn raw(&self, ms: u64, reports: &[&str]) -> Result<(), String> {
        for r in reports {
            // sixteen hex digits: the whole report
            if r.len() == 16 {
                let b = (0..8).map(|i| u8::from_str_radix(&r[i * 2..i * 2 + 2], 16)).collect::<Result<Vec<u8>, _>>().map_err(|e| e.to_string())?;
                self.send(EncodedReport::new(1, b))?;
                pause(Duration::from_millis(ms));
                continue;
            }
            let (m, u) = r.split_once(':').ok_or("MODS:USAGE")?;
            let hex = |v: &str| u8::from_str_radix(v, 16).map_err(|e| e.to_string());
            self.send(Stroke { mods: hex(m)?, usage: hex(u)? }.down())?;
            pause(Duration::from_millis(ms));
        }
        self.send(keys::up())
    }

    /// A key while the Globe key (a consumer usage) is held.
    pub fn globe(&self, s: Stroke) -> Result<(), String> {
        let globe = |u: u16| self.send(EncodedReport::new(3, u.to_le_bytes().to_vec())).map(|()| pause(Duration::from_millis(40)));
        globe(0x029D)?;
        self.send(s.down())?;
        pause(Duration::from_millis(60));
        self.send(keys::up())?;
        globe(0)
    }

    /// Press at the first `x,y`, then one report per `step` ms for each next point, then release `up` ms after the
    /// last was taken.
    pub fn follow(&self, step: f64, up: f64, pts: &[(f64, f64)]) -> Result<(), String> {
        self.at(pts[0].0, pts[0].1)?;
        pause(Duration::from_millis(self.settle_ms.load(Ordering::Relaxed) as u64));
        self.buttons(pointer::LEFT)?;
        let mut last = Instant::now();
        for q in &pts[1..] {
            if let Some(d) = Duration::from_secs_f64(step / 1000.0).checked_sub(last.elapsed()) {
                pause(d);
            }
            last = Instant::now();
            self.put(&mut self.pointer.lock().unwrap(), q.0, q.1, 0)?;
        }
        pause(Duration::from_secs_f64(up / 1000.0));
        self.buttons(0)
    }

    /// Relative move on the relative mouse.
    pub fn rmove(&self, dx: i16, dy: i16) -> Result<(), String> {
        self.send(pointer::relative(true, 0, dx, dy, 0, 0))
    }

    /// Press, follow a path at one report per `step` ms, rest, release. `ease`: 0 linear, 1 minimum
    /// jerk, 2 ease in only. `jit`: units the pointer trembles by while resting, so its speed reads 0.
    #[allow(clippy::too_many_arguments)]
    pub fn path(&self, a: (f64, f64), b: (f64, f64), ms: f64, rest: f64, ease: u8, jit: f64, step: f64) -> Result<(), String> {
        self.at(a.0, a.1)?;
        pause(Duration::from_millis(self.settle_ms.load(Ordering::Relaxed) as u64));
        self.buttons(pointer::LEFT)?;
        // paced from the previous delivery: after a stall the rest is late, never bunched up
        let mut last = Instant::now();
        let mut i = 0u32;
        loop {
            i += 1;
            if let Some(d) = Duration::from_secs_f64(step / 1000.0).checked_sub(last.elapsed()) {
                pause(d);
            }
            last = Instant::now();
            let at = step * i as f64;
            if at > ms + rest {
                break;
            }
            let k = (at / ms).min(1.0);
            let k = match ease {
                1 => k * k * k * (10.0 - 15.0 * k + 6.0 * k * k),
                2 => k * k,
                _ => k,
            };
            let j = if at > ms { jit * (i % 2) as f64 / 32767.0 } else { 0.0 };
            if at > ms && jit == 0.0 {
                continue;
            }
            self.put(&mut self.pointer.lock().unwrap(), a.0 + (b.0 - a.0) * k, a.1 + (b.1 - a.1) * k + j, 0)?;
        }
        self.buttons(0)
    }

    /// One consumer key (0x0223: Home).
    pub fn consumer(&self, usage: u16) -> Result<(), String> {
        let send = |u: u16| self.send(EncodedReport::new(3, u.to_le_bytes().to_vec()));
        send(usage)?;
        pause(Duration::from_millis(60));
        send(0)
    }

    pub fn stroke(&self, s: Stroke) -> Result<(), String> {
        if s.mods == 0 {
            self.send(s.down())?;
            return self.send(keys::up());
        }
        // iOS ignores a shortcut whose keys all go down and up in one report
        let step = |r| self.send(r).map(|()| pause(Duration::from_millis(self.chord_ms.load(Ordering::Relaxed) as u64)));
        step(Stroke { usage: 0, ..s }.down())?;
        step(s.down())?;
        step(Stroke { usage: 0, ..s }.down())?;
        self.send(keys::up())
    }

    pub fn text(&self, s: &str) -> Result<f64, String> {
        if let Some(c) = s.chars().find(|c| keys::us_char(*c).is_none()) {
            return Err(format!("no key for {c:?}"));
        }
        let t = Instant::now();
        for st in s.chars().filter_map(keys::us_char) {
            self.stroke(st)?;
        }
        Ok(s.chars().count() as f64 / t.elapsed().as_secs_f64())
    }

    /// A text as characters of the HID Unicode page, one unit every `ms`, each after the last was taken.
    /// Stops at the first that fails and sends nothing twice. Says how many, never what.
    pub fn uni(&self, ms: f64, text: &str) -> Result<String, String> {
        let u = input::any::Units::of(text).map_err(|bad| format!("{} characters can't be sent", bad.len()))?;
        let (t, mut last, mut done, mut n) = (Instant::now(), None::<Instant>, 0, 0);
        for (v, after) in u.reports() {
            if let Some(l) = last {
                pause(Duration::from_secs_f64(ms / 1000.0).saturating_sub(l.elapsed()));
            }
            last = Some(Instant::now());
            if let Err(e) = self.send(input::any::unit(v)) {
                let _ = self.send(input::any::unit(0));
                return Err(format!("{e}; {} of {} characters were taken", u.whole(done), u.chars()));
            }
            (done, n) = (after, n + 1);
        }
        Ok(format!("{} characters in {n} reports, {:.0} ms", u.chars(), t.elapsed().as_secs_f64() * 1000.0))
    }

    /// Also after a halt: button, keys, a held consumer key (Globe) and a character.
    pub fn release_all(&self) {
        if self.client().is_some() {
            let_go(|| {
                let _ = self.buttons(0);
                let _ = self.send(keys::up());
                let _ = self.send(EncodedReport::new(3, vec![0, 0]));
                if self.unicode {
                    let _ = self.send(input::any::unit(0));
                }
            });
        }
    }
}

impl Drop for Hid {
    fn drop(&mut self) {
        self.release_all();
    }
}

/// Subscribes to the phone's notifications over the bonded link, retrying for a minute because the
/// user may still be answering iOS's prompt. Counts events and prints no content.
pub fn ancs(device_id: String) {
    std::thread::spawn(move || {
        let _ = bt::com::init_mta();
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio");
        rt.block_on(async {
            use bt::ancs::gatt::{AncsClient, Source};
            let end = Instant::now() + Duration::from_secs(60);
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            let (changed, _keep) = tokio::sync::mpsc::unbounded_channel();
            let mut last = String::new();
            let _client = loop {
                let r = match bt::devices::open_le(&windows::core::HSTRING::from(device_id.as_str())) {
                    Ok(d) => AncsClient::discover_and_subscribe(d, None, None, tx.clone(), changed.clone(), Duration::from_secs(10)).await.map_err(|e| e.to_string()),
                    Err(e) => Err(e.to_string()),
                };
                match r {
                    Ok(c) => break c,
                    Err(e) => {
                        if e != last {
                            say!("ANCS: {e}");
                            last = e;
                        }
                        if Instant::now() > end {
                            return say!("0.3 ANCS result: not available ({last})");
                        }
                        tokio::time::sleep(Duration::from_secs(2)).await;
                    }
                }
            };
            say!("0.3 ANCS result: subscribed. Send the phone a notification to see an event");
            while let Some(n) = rx.recv().await {
                if n.source == Source::NotificationSource && n.bytes.len() == 8 {
                    let what = ["added", "modified", "removed"].get(n.bytes[0] as usize).unwrap_or(&"?");
                    say!("ANCS event: {what}, category {}, pre-existing {}", n.bytes[2], n.bytes[1] & 4 != 0);
                }
            }
        });
    });
}
