//! Getting this PC trusted with one question on the phone's screen at most.
//!
//! The question outlives one tool call and one connection, so it is asked from a background task, and always as the
//! same host with the same keys until the user answered: another host would be another question. While Apple's software
//! serves the phone, that asks by itself as the phone attaches, so its pair record is waited for instead.
//!
//! The phone gives the same answer, `PairingDialogResponsePending`, to the host whose question it shows and to any
//! other. So once that came, nobody knows whose question it is, and nothing but the same request is ever sent.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use idevice::lockdown::LockdownClient;
use idevice::pairing_file::PairingFile;
use idevice::{Idevice, ReadWrite};
use plist::{Dictionary, Value};
use proto::{Code, Result};
use tokio::sync::watch;
use usb::lockdown::wipe;

use crate::error::*;
use crate::link::{limit, quiet, runtime, socket, Route, LABEL};
use crate::records::{Record, Records};
use crate::wire::{frame, read, write};

type Res<T> = std::result::Result<T, Fail>;

/// How long to wait for the user with nobody asking about it. The question may stay on the phone after that.
const MOST: Duration = Duration::from_secs(300);
/// How long a phone may be off USB before that ends it.
const GONE: Duration = Duration::from_secs(60);
/// Between two looks at the pair records.
const LOOK: Duration = Duration::from_millis(500);
/// A record that the phone refused is tried again, since Apple's software may write it before the user answered.
const REFUSED: Duration = Duration::from_secs(5);
/// Connections one question may take in the time of [`MOST`]. Each new one can put it on the screen again, if the phone took it down.
const CONNECTIONS: u32 = 4;
const ANSWER: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pairing {
    /// The phone trusts this PC.
    Paired,
    /// The phone shows its Trust question, and nobody answered yet.
    Pending,
    /// The same, but it is Apple's software that asks.
    Apple,
    /// The phone asks once it is unlocked.
    Locked,
    /// Don't Trust was tapped. Nothing is asked until [`crate::Phone::ask_again`].
    Denied,
}

/// What phones were asked so far. Every [`crate::Mux`] that may reach the same phone wants a clone of one of these, so
/// that they all go on with one question.
#[derive(Clone, Default)]
pub struct Asked(Arc<Mutex<HashMap<String, State>>>);

#[derive(Default)]
struct State {
    /// Who we are to this phone, from the first question to its answer.
    host: Option<Arc<Host>>,
    /// It was asked, and hasn't answered.
    open: bool,
    denied: bool,
    /// Connections it was asked on, and when the first was.
    tries: Option<(u32, Instant)>,
}

impl State {
    /// Whether it may be asked on one more connection now.
    fn may_try(&mut self) -> bool {
        let (n, since) = self.tries.filter(|t| t.1.elapsed() < MOST).unwrap_or((0, Instant::now()));
        self.tries = Some((n + 1, since));
        n < CONNECTIONS
    }
}

impl Asked {
    fn with<T>(&self, udid: &str, f: impl FnOnce(&mut State) -> T) -> T {
        f(self.0.lock().unwrap().entry(udid.into()).or_default())
    }

    pub(crate) fn open(&self, udid: &str) -> bool {
        self.with(udid, |s| s.open)
    }

    pub(crate) fn denied(&self, udid: &str) -> bool {
        self.with(udid, |s| s.denied)
    }

    pub(crate) fn clear(&self, udid: &str) {
        self.0.lock().unwrap().remove(udid);
    }
}

/// A made-up host: the request that introduces it, and the pair record it becomes once the phone agrees.
struct Host {
    /// Framed. It holds the record, so it is as secret.
    request: Vec<u8>,
    record: Record,
}

impl Drop for Host {
    fn drop(&mut self) {
        wipe(&mut self.request);
    }
}

#[derive(Clone)]
pub(crate) enum Step {
    Now(Pairing),
    Done(Result<Pairing>),
}

pub(crate) struct Job {
    step: watch::Receiver<Step>,
}

pub(crate) struct Ask {
    pub route: Route,
    pub records: Arc<dyn Records>,
    pub asked: Asked,
    /// Apple's software serves this phone: how long to wait for its record.
    pub apple: Option<Duration>,
    /// For the log.
    pub why: &'static str,
}

impl Job {
    pub fn start(a: Ask) -> Job {
        let (tx, step) = watch::channel(Step::Now(if a.apple.is_some() { Pairing::Apple } else { Pairing::Pending }));
        // a thread of its own, since making the keys keeps it busy. A panic inside only drops `tx`
        runtime().spawn_blocking(move || {
            runtime().block_on(async {
                let r = tokio::select! {
                    r = tokio::time::timeout(MOST, a.run(&tx)) => r,
                    // the phone was let go of, or forgotten
                    _ = tx.closed() => return,
                };
                let r = r.unwrap_or_else(|_| Err(error(Code::WaitTimeout, "Nobody answered the Trust question on the iPhone.")));
                tx.send_replace(Step::Done(r));
            })
        });
        Job { step }
    }

    /// The outcome, or where it stands after `most`. The flag says that the job is over.
    pub async fn wait(mut step: watch::Receiver<Step>, most: Duration) -> (Result<Pairing>, bool) {
        let ended = tokio::time::timeout(most, step.wait_for(|s| matches!(s, Step::Done(_)))).await;
        if let Ok(Err(_)) = ended {
            return (Err(error(Code::Internal, "Pairing with the iPhone failed unexpectedly.")), true);
        }
        drop(ended);
        let now = step.borrow().clone();
        match now {
            Step::Done(r) => (r, true),
            Step::Now(p) => (Ok(p), false),
        }
    }

    pub fn step(&self) -> watch::Receiver<Step> {
        self.step.clone()
    }
}

impl Ask {
    async fn run(&self, tx: &watch::Sender<Step>) -> Result<Pairing> {
        let mut files = Files::default();
        let apple = self.apple.filter(|_| !self.asked.open(&self.route.udid));
        if let Some(most) = apple {
            tracing::info!("trust: not asking, as Apple's service was running and serves this phone: it asks by itself. Waiting up to {} s for its pair record", most.as_secs());
            if self.apple_record(most, &mut files, tx).await? {
                tracing::info!("trust: the phone accepts a pair record that came while waiting for Apple's service");
                return Ok(Pairing::Paired);
            }
            tracing::warn!("trust: no pair record of Apple's that works came in {} s", most.as_secs());
        }
        self.question(&mut files, tx).await.map_err(Fail::error)
    }

    /// Waits for a record that works, for `most` of the time in which the user could have answered.
    async fn apple_record(&self, most: Duration, files: &mut Files, tx: &watch::Sender<Step>) -> Result<bool> {
        let (mut spent, mut on, mut looks, mut locked) = (Duration::ZERO, None, 0u32, false);
        loop {
            let t = Instant::now();
            let id = self.here().await.map_err(Fail::error)?;
            if on.replace(id).is_some_and(|b| b != id) {
                tracing::info!("trust: the phone reconnected, so Apple's service asks anew");
                (spent, looks) = (Duration::ZERO, 0);
            }
            if self.works(files).await {
                return Ok(true);
            }
            if looks.is_multiple_of(4) {
                // not known: count the time, or this could wait forever
                locked = self.locked().await.unwrap_or(locked);
                tx.send_replace(Step::Now(if locked { Pairing::Locked } else { Pairing::Apple }));
            }
            looks += 1;
            if spent >= most {
                return Ok(false);
            }
            tokio::time::sleep(LOOK).await;
            if !locked {
                spent += t.elapsed().min(LOOK * 4);
            }
        }
    }

    /// Our own question, asked until it is answered. A connection that drops doesn't end it.
    async fn question(&self, files: &mut Files, tx: &watch::Sender<Step>) -> Res<Pairing> {
        let udid = &self.route.udid;
        let (mut conn, mut said) = (None::<Box<dyn ReadWrite>>, false);
        loop {
            if self.works(files).await {
                tracing::info!("trust: the phone accepts a pair record that came in the meantime, so our question is over");
                self.asked.clear(udid);
                return Ok(Pairing::Paired);
            }
            let known = self.asked.with(udid, |s| s.host.clone());
            if conn.is_none() {
                self.here().await?;
                let open = self.asked.open(udid);
                if let Some(h) = known.as_ref().filter(|_| open) {
                    // the answer may have come while nobody was connected
                    match self.accepts(&h.record).await {
                        Ok(true) => {
                            tracing::info!("trust: the question was answered while the phone was not connected");
                            return self.save(h, None);
                        }
                        Ok(false) => {}
                        Err(Fail::Lost(_)) => {
                            tokio::time::sleep(LOOK).await;
                            continue;
                        }
                        Err(e) => return Err(e),
                    }
                }
                if !self.asked.with(udid, State::may_try) {
                    let e = error(Code::DeviceError, "The iPhone keeps disconnecting, so it can't be asked to trust this PC.");
                    return Err(Fail::Final(e.user("Check the cable, or use another one.")));
                }
                match quiet(self.connect()).await {
                    Ok(s) => conn = Some(s),
                    Err(Fail::Lost(_)) => {
                        tokio::time::sleep(LOOK).await;
                        continue;
                    }
                    Err(e) => return Err(e),
                }
                if open {
                    tracing::info!("trust: a question was already open, so going on with it as the same host");
                }
            }
            let host = match known {
                Some(h) => h,
                None => match quiet(Host::make(&self.route)).await {
                    Ok(h) => {
                        let h = Arc::new(h);
                        self.asked.with(udid, |s| s.host = Some(h.clone()));
                        h
                    }
                    Err(Fail::Lost(_)) => {
                        conn = None;
                        tokio::time::sleep(LOOK).await;
                        continue;
                    }
                    Err(e) => return Err(e),
                },
            };
            if !std::mem::replace(&mut said, true) && !self.asked.open(udid) {
                tracing::warn!("trust: asking the phone to trust this PC, because {}", self.why);
            }
            let Some(s) = conn.as_mut() else { continue };
            let wait = match quiet(send(s, &host.request)).await {
                Ok(Answer::Yes(bag)) => return self.save(&host, bag),
                Ok(Answer::Pending) => {
                    if !self.asked.with(udid, |s| std::mem::replace(&mut s.open, true)) && self.apple.is_some() {
                        tracing::info!("trust: the phone shows a question. Perhaps a question was already open, that of Apple's service: watching for its pair record too");
                    }
                    tx.send_replace(Step::Now(Pairing::Pending));
                    // where it may be Apple's question, time for its record to be written before we ask on
                    Duration::from_secs(if self.apple.is_some() { 5 } else { 1 })
                }
                Ok(Answer::Locked) => {
                    tx.send_replace(Step::Now(Pairing::Locked));
                    Duration::from_secs(2)
                }
                Ok(Answer::No) => {
                    self.asked.with(udid, |s| *s = State { denied: true, ..State::default() });
                    return Ok(Pairing::Denied);
                }
                Err(Fail::Lost(_)) => {
                    conn = None;
                    Duration::from_secs(1)
                }
                Err(e) => return Err(e),
            };
            let end = Instant::now() + wait;
            while Instant::now() < end && !files.changed(self) {
                tokio::time::sleep(LOOK.min(wait)).await;
            }
        }
    }

    fn save(&self, h: &Host, bag: Option<Vec<u8>>) -> Res<Pairing> {
        let mut r = Record(h.record.0.clone());
        r.0.escrow_bag = bag;
        let mut b = r.0.clone().serialize().map_err(|_| garbled())?;
        let saved = self.records.save(&self.route.udid, &b);
        wipe(&mut b);
        self.asked.clear(&self.route.udid);
        saved.map_err(|e| error(Code::Internal, format!("The iPhone trusts this PC now, but its pair record could not be saved: {e}.")))?;
        Ok(Pairing::Paired)
    }

    /// The phone's id on USB, waiting for one that is coming back.
    async fn here(&self) -> Res<u32> {
        let end = Instant::now() + GONE;
        loop {
            match quiet(self.route.id()).await {
                Err(Fail::Lost(_)) if Instant::now() < end => tokio::time::sleep(LOOK).await,
                r => return r,
            }
        }
    }

    async fn connect(&self) -> Res<Box<dyn ReadWrite>> {
        socket(self.route.stranger().await?.idevice)
    }

    /// None: the phone doesn't say.
    async fn locked(&self) -> Option<bool> {
        quiet(async {
            let mut l = self.route.stranger().await.ok()?;
            limit(ANSWER, l.get_value(Some("PasswordProtected"), None)).await.ok()?.as_boolean()
        })
        .await
    }

    /// Whether the phone lets the holder of this record in. Puts nothing on its screen.
    async fn accepts(&self, r: &Record) -> Res<bool> {
        quiet(async {
            let mut l = self.route.stranger().await?;
            match r.login(&mut l).await {
                Ok(()) => Ok(true),
                Err(Fail::Final(e)) if e.code == Code::NotTrusted => Ok(false),
                Err(e) => Err(e),
            }
        })
        .await
    }

    /// One of the stored records does. Those that can't be read or are not for this phone don't count.
    async fn works(&self, files: &mut Files) -> bool {
        for b in self.records.load(&self.route.udid) {
            let id = hash(&b);
            files.seen.insert(id);
            let Some(r) = Record::parse(b) else {
                if files.odd.insert(id) {
                    tracing::info!("trust: a pair record is damaged or not complete yet, so it is left aside");
                }
                continue;
            };
            if files.refused.get(&id).is_some_and(|t| t.elapsed() < REFUSED) {
                continue;
            }
            match self.accepts(&r).await {
                Ok(true) => return true,
                Ok(false) => drop(files.refused.insert(id, Instant::now())),
                Err(_) => {}
            }
        }
        false
    }
}

/// The pair records looked at so far, by a hash that lives as long as the question.
#[derive(Default)]
struct Files {
    seen: std::collections::HashSet<u64>,
    odd: std::collections::HashSet<u64>,
    refused: HashMap<u64, Instant>,
}

impl Files {
    /// There is one that wasn't looked at.
    fn changed(&self, a: &Ask) -> bool {
        let mut new = false;
        for mut b in a.records.load(&a.route.udid) {
            new |= !self.seen.contains(&hash(&b));
            wipe(&mut b);
        }
        new
    }
}

fn hash(b: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    b.hash(&mut h);
    h.finish()
}

impl Host {
    /// `idevice` makes the keys and the certificates, but only inside a request that it sends right away, and new ones
    /// for every request. So it gets to talk to us instead of the phone, and we keep the request.
    async fn make(route: &Route) -> Res<Host> {
        let id = || uuid::Uuid::new_v4().to_string().to_uppercase();
        let mut l = route.stranger().await?;
        let key = limit(ANSWER, l.get_value(Some("DevicePublicKey"), None)).await?;
        let wifi = limit(ANSWER, l.get_value(Some("WiFiAddress"), None)).await.ok();
        let (ours, theirs) = tokio::io::duplex(64 << 10);
        let mut fake = LockdownClient::new(Idevice::new(Box::new(ours), LABEL));
        let phone = async {
            let mut s = theirs;
            loop {
                let mut request = read(&mut s).await?;
                let d: Dictionary = plist::from_bytes(&request).map_err(|_| garbled())?;
                let mut a = Dictionary::new();
                match (d.get("Request").and_then(Value::as_string), d.get("Key").and_then(Value::as_string)) {
                    (Some("Pair"), _) => {
                        write(&mut s, &frame(&a)?).await?;
                        let n = (request.len() as u32).to_be_bytes();
                        let framed = [&n[..], &request].concat();
                        wipe(&mut request);
                        return Ok::<_, Fail>(framed);
                    }
                    (_, Some("DevicePublicKey")) => drop(a.insert("Value".into(), key.clone())),
                    (_, Some("WiFiAddress")) if wifi.is_some() => drop(a.insert("Value".into(), wifi.clone().unwrap_or(false.into()))),
                    _ => drop(a.insert("Error".into(), "GetProhibited".into())),
                }
                write(&mut s, &frame(&a)?).await?;
            }
        };
        let (record, request) = tokio::join!(fake.pair_once(id(), id(), Some(LABEL)), phone);
        let record: PairingFile = record?;
        Ok(Host { request: request?, record: Record(record) })
    }
}

enum Answer {
    Yes(Option<Vec<u8>>),
    Pending,
    Locked,
    No,
}

async fn send(s: &mut Box<dyn ReadWrite>, request: &[u8]) -> Res<Answer> {
    limit(ANSWER, async {
        write(s, request).await?;
        answer(&read(s).await?)
    })
    .await
}

fn answer(b: &[u8]) -> Res<Answer> {
    let d: Dictionary = plist::from_bytes(b).map_err(|_| garbled())?;
    match d.get("Error").map(|e| e.as_string().unwrap_or_default()) {
        None => Ok(Answer::Yes(d.get("EscrowBag").and_then(Value::as_data).map(<[u8]>::to_vec))),
        Some("PairingDialogResponsePending") => Ok(Answer::Pending),
        Some("PasswordProtected") => Ok(Answer::Locked),
        Some("UserDeniedPairing") => Ok(Answer::No),
        Some(e) => {
            let e: String = e.chars().filter(char::is_ascii_alphanumeric).take(40).collect();
            Err(refused(format!("The iPhone reported an error: {e}.")).into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fuzz::{bytes, Rng};

    #[test]
    fn answers() {
        let with = |k: &str, v: Value| {
            let mut d = Dictionary::new();
            d.insert(k.into(), v);
            frame(&d).ok().unwrap()[4..].to_vec()
        };
        assert!(matches!(answer(&with("EscrowBag", Value::Data(vec![1]))), Ok(Answer::Yes(Some(b))) if b == [1]));
        assert!(matches!(answer(&with("Error", "PairingDialogResponsePending".into())), Ok(Answer::Pending)));
        assert!(matches!(answer(&with("Error", "PasswordProtected".into())), Ok(Answer::Locked)));
        assert!(matches!(answer(&with("Error", "UserDeniedPairing".into())), Ok(Answer::No)));
        // never a yes
        assert!(answer(&with("Error", 5.into())).is_err());
        let good = with("Error", "InvalidPairRecord".into());
        let mut r = Rng(7);
        for i in 0..5000 {
            let b = if i % 2 == 0 { bytes(&mut r, 200) } else { good[..r.next() as usize % good.len()].to_vec() };
            assert!(answer(&b).is_err());
        }
    }
}
