//! BLE peripheral (WinRT): adapter check, GATT HID server, bonded targets. windows-rs only offers
//! blocking `.join()`, so WinRT work runs on dedicated MTA threads ([`crate::com`]).

pub mod gatt;
pub mod link;
pub mod targets;

use std::sync::mpsc as std_mpsc;
use std::thread::JoinHandle;

use tokio::sync::mpsc::UnboundedSender;
pub use crate::adapter::AdapterInfo;
pub use gatt::{Delivery, GattServer};
pub use targets::Target;

use crate::hid::error::{BleHidError, Result};
use crate::hid::{EncodedReport, GattConfig};

/// One phone listening to our reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subscriber {
    /// Windows device id of the LE link.
    pub device_id: String,
    pub reports: Vec<u8>,
}

#[derive(Debug, Clone)]
pub enum GattEvent {
    /// This device began reading the HID service. Its read is answered once `go` is dropped, so an
    /// unpaired one can be paired first (`pair::accept`): iOS starts its own pairing right after,
    /// and the two collide.
    Reading { device_id: String, go: std_mpsc::Sender<()> },
    /// Everyone subscribed right now.
    Subscribers(Vec<Subscriber>),
    Link(LinkInfo),
    /// The server is gone and nothing more counts. The channel alone doesn't tell: Windows can keep a handler, and the sender
    /// in it, for as long as this process lives.
    Ended,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkInfo {
    /// The parameters in force (read after a request, and on every change).
    Params { interval_us: u32, latency: u16, timeout_ms: u32 },
    /// Outcome of the fast-interval request.
    Requested { ok: bool, detail: String },
}

/// Runs a blocking WinRT closure on a fresh MTA thread.
pub fn on_winrt<T, F>(f: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T> + Send + 'static,
{
    crate::com::on_mta_thread(f)
        .ok_or_else(|| BleHidError::Gatt("Windows gave no answer about Bluetooth".into()))?
}

/// The default adapter; [`BleHidError::NoAdapter`] when there is none. Blocking WinRT; call on
/// an MTA thread ([`on_winrt`]).
pub fn get_adapter_info() -> Result<AdapterInfo> {
    crate::adapter::adapter_info()?.ok_or(BleHidError::NoAdapter)
}

/// Present, powered and peripheral-capable, or a specific error.
pub fn require_peripheral_capable(info: &AdapterInfo) -> Result<()> {
    if !info.powered_on {
        return Err(BleHidError::NoAdapter);
    }
    if !info.low_energy_supported || !info.peripheral_supported {
        return Err(BleHidError::PeripheralUnsupported { adapter: info.name.clone() });
    }
    Ok(())
}

enum BleCommand {
    Notify { client: String, report: EncodedReport, done: std_mpsc::Sender<Result<Delivery>> },
    Stop,
}

type Done = std_mpsc::Sender<Result<Delivery>>;

/// A line of reports for each phone, on a thread of its own: a phone that doesn't take its reports holds up nobody else's,
/// above all not the one that lets go of a key.
struct Lanes<F> {
    send: std::sync::Arc<F>,
    all: std::collections::HashMap<String, std_mpsc::Sender<(EncodedReport, Done)>>,
}

impl<F: Fn(&str, &EncodedReport) -> Result<Delivery> + Send + Sync + 'static> Lanes<F> {
    fn new(send: F) -> Self {
        Self { send: std::sync::Arc::new(send), all: Default::default() }
    }

    /// Never waits. The reports of one phone stay in their order.
    fn send(&mut self, client: String, report: EncodedReport, done: Done) {
        let mut job = (report, done);
        if let Some(lane) = self.all.get(&client) {
            match lane.send(job) {
                Ok(()) => return,
                Err(e) => job = e.0,
            }
        }
        let (tx, rx) = std_mpsc::channel::<(EncodedReport, Done)>();
        let (send, id) = (self.send.clone(), client.clone());
        let run = move || {
            while let Ok((r, done)) = rx.recv() {
                let _ = done.send(send(&id, &r));
            }
        };
        // without a thread `done` is dropped, which the caller hears as a failure
        if std::thread::Builder::new().name("hid-phone".into()).spawn(run).is_ok() {
            let _ = tx.send(job);
            self.all.insert(client, tx);
        }
    }
}

/// The GATT peripheral on its own MTA thread; the reports of each phone go out in their order.
pub struct BleServer {
    cmd_tx: std_mpsc::Sender<BleCommand>,
    thread: Option<JoinHandle<()>>,
    link: Option<(std_mpsc::Sender<link::LinkCmd>, link::Params)>,
    events: UnboundedSender<GattEvent>,
}

/// A call to the Bluetooth stack can stay away for good, and `setup` with `repair` with it.
const STARTS: std::time::Duration = std::time::Duration::from_secs(30);
const STOPS: std::time::Duration = std::time::Duration::from_secs(10);

fn ready_within<T>(rx: &std_mpsc::Receiver<Result<T>>, limit: std::time::Duration) -> Result<T> {
    match rx.recv_timeout(limit) {
        Ok(r) => r,
        Err(std_mpsc::RecvTimeoutError::Timeout) => Err(BleHidError::Gatt(format!("the Bluetooth stack did not answer in {} s: turn Bluetooth off and on in Windows", limit.as_secs()))),
        Err(std_mpsc::RecvTimeoutError::Disconnected) => Err(BleHidError::Gatt("BLE thread died at startup".into())),
    }
}

impl BleServer {
    /// Blocks until the GATT server is up or failed.
    pub fn start(config: GattConfig, events: UnboundedSender<GattEvent>) -> Result<Self> {
        let (cmd_tx, cmd_rx) = std_mpsc::channel::<BleCommand>();
        let (ready_tx, ready_rx) = std_mpsc::channel::<Result<_>>();
        let last = events.clone();
        let thread = std::thread::Builder::new()
            .name("hid-ble".into())
            .spawn(move || {
                let _ = crate::com::init_mta();
                let tuner = link::LinkTuner::start(config.fast_link, events.clone()).ok();
                let link_tx = tuner.as_ref().map(|t| t.sender());
                let link = tuner.as_ref().map(|t| (t.sender(), t.params()));
                let server = match GattServer::start(&config, events, link_tx) {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                let _ = ready_tx.send(Ok(link));
                let server = std::sync::Arc::new(server);
                let s = server.clone();
                let mut lanes = Lanes::new(move |client: &str, r: &EncodedReport| {
                    let _ = crate::com::init_mta();
                    s.notify(client, r)
                });
                while let Ok(BleCommand::Notify { client, report, done }) = cmd_rx.recv() {
                    lanes.send(client, report, done);
                }
                drop(lanes);
                server.stop();
                if let Some(t) = tuner {
                    t.stop();
                }
            })
            .map_err(|e| BleHidError::Gatt(format!("spawn BLE thread: {e}")))?;
        // left behind if WinRT never returns: should it still come up, it finds nobody to talk to and stops
        match ready_within(&ready_rx, STARTS) {
            Ok(link) => Ok(Self { cmd_tx, thread: Some(thread), link, events: last }),
            Err(e) => {
                if thread.is_finished() {
                    let _ = thread.join();
                }
                Err(e)
            }
        }
    }

    /// Sends one report to one phone and waits until the stack took it.
    pub fn notify(&self, client: &str, report: EncodedReport) -> Result<Delivery> {
        self.notify_within(client, report, std::time::Duration::MAX)
    }

    /// Gives up waiting after `limit`; the report stays in line, ahead of every later one.
    pub fn notify_within(&self, client: &str, report: EncodedReport, limit: std::time::Duration) -> Result<Delivery> {
        let gone = || BleHidError::Gatt("BLE thread is gone".into());
        let (done, rx) = std_mpsc::channel();
        self.cmd_tx
            .send(BleCommand::Notify { client: client.into(), report, done })
            .map_err(|_| gone())?;
        match rx.recv_timeout(limit) {
            Ok(r) => r,
            Err(std_mpsc::RecvTimeoutError::Timeout) => Err(BleHidError::Gatt(format!("no answer from the Bluetooth stack in {limit:?}"))),
            Err(std_mpsc::RecvTimeoutError::Disconnected) => Err(gone()),
        }
    }

    /// Holds the fastest connection interval for one phone, or lets it go. Kept while it is away.
    /// With `GattConfig::fast_link` every phone has it all the time.
    pub fn hold_fast(&self, client: &str, on: bool) {
        if let Some((tx, _)) = &self.link {
            let _ = tx.send(link::LinkCmd::Fast(client.into(), on));
        }
    }

    /// The link parameters last seen for a subscribed phone.
    pub fn link_params(&self, client: &str) -> Option<crate::link::ConnParams> {
        self.link.as_ref()?.1.lock().unwrap_or_else(|e| e.into_inner()).get(client).copied()
    }
}

impl Drop for BleServer {
    fn drop(&mut self) {
        if let Some(t) = self.thread.take() {
            let _ = self.cmd_tx.send(BleCommand::Stop);
            let end = std::time::Instant::now() + STOPS;
            while !t.is_finished() && std::time::Instant::now() < end {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            if t.is_finished() {
                let _ = t.join();
            }
        }
        let _ = self.events.send(GattEvent::Ended);
    }
}

#[cfg(test)]
mod start_tests {
    use super::*;

    #[test]
    fn a_phone_that_hangs_holds_up_no_other_one() {
        use std::sync::{Arc, Mutex};
        let (free, held) = std_mpsc::channel::<()>();
        let (held, seen) = (Mutex::new(held), Arc::new(Mutex::new(Vec::new())));
        let log = seen.clone();
        let mut l = Lanes::new(move |client: &str, r: &EncodedReport| {
            if client == "a" && r.payload == [0] {
                let _ = held.lock().unwrap().recv();
            }
            log.lock().unwrap().push((client.to_owned(), r.payload[0]));
            Ok(Delivery { ok: true, status: String::new() })
        });
        let mut send = |client: &str, n: u8| {
            let (tx, rx) = std_mpsc::channel();
            l.send(client.into(), EncodedReport { report_id: 1, payload: vec![n] }, tx);
            rx
        };
        let a: Vec<_> = (0..5).map(|n| send("a", n)).collect();
        for n in 0..5 {
            assert!(send("b", n).recv_timeout(std::time::Duration::from_secs(20)).unwrap().unwrap().ok);
        }
        assert!(a.iter().all(|r| r.try_recv().is_err()));
        assert!(seen.lock().unwrap().iter().all(|s| s.0 == "b"), "each report goes to its own phone only");
        free.send(()).unwrap();
        for r in &a {
            assert!(r.recv_timeout(std::time::Duration::from_secs(20)).unwrap().unwrap().ok);
        }
        let seen = seen.lock().unwrap();
        for c in ["a", "b"] {
            assert_eq!(seen.iter().filter(|s| s.0 == c).map(|s| s.1).collect::<Vec<_>>(), [0, 1, 2, 3, 4], "in their order");
        }
    }

    #[test]
    fn a_start_that_never_answers_is_given_up() {
        let (tx, rx) = std_mpsc::channel::<Result<()>>();
        let e = ready_within(&rx, std::time::Duration::from_millis(20)).unwrap_err();
        assert!(e.to_string().contains("did not answer"), "{e}");
        tx.send(Ok(())).unwrap();
        ready_within(&rx, STARTS).unwrap();
        drop(tx);
        assert!(ready_within(&rx, STARTS).unwrap_err().to_string().contains("died"));
    }

    #[test]
    fn a_server_that_goes_says_so() {
        let (cmd_tx, cmd_rx) = std_mpsc::channel();
        let (events, mut heard) = tokio::sync::mpsc::unbounded_channel();
        // stands for the handler Windows keeps
        let _kept = events.clone();
        let thread = std::thread::spawn(move || while let Ok(BleCommand::Notify { .. }) = cmd_rx.recv() {});
        drop(BleServer { cmd_tx, thread: Some(thread), link: None, events });
        assert!(matches!(heard.try_recv(), Ok(GattEvent::Ended)));
    }
}
