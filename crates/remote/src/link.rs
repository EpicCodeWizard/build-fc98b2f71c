//! The link to the relay, as long as remote access is on: calls come in over it, answers go out.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use futures_util::{SinkExt, StreamExt};
use tokio::sync::{Semaphore, mpsc};
use tokio::task::{AbortHandle, JoinSet};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tokio_tungstenite::tungstenite::{Error as WsError, Message};

use crate::frame::{self, Hello, In};
use crate::keys;
use crate::net::{REACH, Relay, Wire};
use crate::store::{On, Settings, State, Store, now};

/// How soon `remote off`, a new key and the end of its time are noticed. A new call asks at once.
const LOOK: Duration = Duration::from_millis(500);
/// The relay pings every 30 s.
const SILENT: Duration = Duration::from_secs(75);
/// The relay takes one link per name in this time.
const APART: Duration = Duration::from_secs(10);
/// After so long a link counts as good, and the waits begin anew.
const GOOD: Duration = Duration::from_secs(60);
/// Calls per second, and at once after a pause. The relay has the same limits, unless it was taken over.
const RATE: f64 = 10.0;
const BURST: f64 = 30.0;
/// More waiting credit than this no honest relay gives.
const CREDIT: usize = 64 << 20;
/// Kept for `remote status`.
const KEPT: usize = 10;

pub struct Request {
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// Without a body: only the status.
pub struct Reply {
    pub status: u16,
    pub json: Option<Vec<u8>>,
}

impl Reply {
    fn plain(status: u16) -> Reply {
        Reply { status, json: None }
    }
}

/// Dropped when nobody waits for the answer any more.
pub type Answer = Arc<dyn Fn(Request) -> Answering + Send + Sync>;
pub type Answering = Pin<Box<dyn Future<Output = Reply> + Send>>;

/// What `remote status` shows, written down with each change.
pub struct Report {
    store: Store,
    state: Mutex<State>,
}

impl Report {
    pub fn new(store: Store) -> Arc<Report> {
        // which key the relay has is still true from the last time
        let state = State { pid: std::process::id(), connected: false, trouble: None, ..store.state() };
        store.tell(&state);
        Arc::new(Report { store, state: Mutex::new(state) })
    }

    fn change(&self, f: impl FnOnce(&mut State)) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let old = s.clone();
        f(&mut s);
        if *s != old {
            self.store.tell(&s);
        }
    }

    /// `what`: a tool's name, never what it was asked.
    pub fn called(&self, what: &str) {
        self.change(|s| {
            s.calls.push((now(), what.into()));
            let n = s.calls.len().saturating_sub(KEPT);
            s.calls.drain(..n);
        });
    }

    pub fn trouble(&self, why: Option<&str>) {
        self.change(|s| s.trouble = why.map(str::to_string));
    }
}

pub struct Link {
    pub store: Store,
    pub report: Arc<Report>,
    pub answer: Answer,
    /// False: the user turned the program off.
    pub allowed: Box<dyn Fn() -> bool + Send + Sync>,
    /// 1. Tests don't wait half a minute.
    pub pace: f64,
}

#[derive(Debug, PartialEq)]
enum End {
    /// The usual wait, but at least this one.
    Retry(Option<Duration>),
    /// With what the settings say now.
    Again,
    Stop(&'static str),
}

const REPLACED: &str = "Another PC took over this name. If that wasn't you, run `iphone-mcp remote off` there or ask who runs the relay";
const BLOCKED: &str = "Who runs the relay has blocked this name";
const GIVEN_UP: &str = "This name was given up at the relay";
const UNKNOWN: &str = "The relay doesn't know this name with this PC's key any more: ask who runs it";
const OLD: &str = "The relay speaks another version: update iphone-mcp";
const MISTAKE: &str = "The relay and this version of iphone-mcp don't understand each other: update iphone-mcp";

fn closed(f: Option<CloseFrame>) -> End {
    match f.map(|f| u16::from(f.code)) {
        Some(4000) => End::Stop(REPLACED),
        Some(4001) => End::Stop(BLOCKED),
        Some(4002) => End::Stop(GIVEN_UP),
        Some(4003) => End::Stop(MISTAKE),
        Some(4005) => End::Again,
        _ => End::Retry(None),
    }
}

fn refused(status: u16, after: Option<u64>) -> End {
    match status {
        400 => End::Stop(MISTAKE),
        401 => End::Stop(UNKNOWN),
        403 => End::Stop(BLOCKED),
        426 => End::Stop(OLD),
        429 => End::Retry(after.map(|s| Duration::from_secs(s.min(3600)))),
        _ => End::Retry(None),
    }
}

/// Random, so that all PCs don't come back at once after the relay was gone.
struct Waits(f64);

impl Waits {
    const FIRST: f64 = 30.0;
    const MOST: f64 = 300.0;

    /// `chance` from 0 to 1.
    fn next(&mut self, chance: f64) -> Duration {
        let w = Duration::from_secs_f64(self.0 * chance.clamp(0.0, 1.0));
        self.0 = (self.0 * 2.0).min(Waits::MOST);
        w
    }
}

fn chance() -> f64 {
    let mut b = [0u8; 4];
    // without random bytes the longest wait is the kindest
    if getrandom::fill(&mut b).is_err() { 1.0 } else { u32::from_be_bytes(b) as f64 / u32::MAX as f64 }
}

/// The settings, read again when the file was written.
struct Kept<'a> {
    store: &'a Store,
    seen: Option<(SystemTime, u64)>,
    settings: Option<Settings>,
}

impl Kept<'_> {
    fn look(&mut self) -> Option<&Settings> {
        let m = std::fs::metadata(self.store.keys_file()).ok().and_then(|m| Some((m.modified().ok()?, m.len())));
        if m.is_none() || m != self.seen {
            self.settings = self.store.settings().ok().flatten();
            // unreadable for a moment, such as while it is replaced: look again
            self.seen = m.filter(|_| self.settings.is_some());
        }
        self.settings.as_ref()
    }
}

struct Limit {
    left: f64,
    at: Instant,
}

impl Limit {
    fn take(&mut self) -> bool {
        self.left = (self.left + self.at.elapsed().as_secs_f64() * RATE).min(BURST);
        self.at = Instant::now();
        let ok = self.left >= 1.0;
        if ok {
            self.left -= 1.0;
        }
        ok
    }
}

enum Call {
    /// Its request isn't complete.
    Coming(Request),
    Running(AbortHandle, Arc<Semaphore>),
}

impl Link {
    fn on(&self) -> Option<On> {
        (self.allowed)().then(|| self.store.on()).flatten()
    }

    /// Returns when remote access is off, or was turned off. Its time is counted here too, whatever becomes of the clock.
    async fn off(&self) {
        let mut mine: Option<(On, Instant)> = None;
        while let Some(on) = self.on() {
            match &mine {
                Some((m, end)) if *m == on => {
                    if Instant::now() >= *end {
                        return;
                    }
                }
                _ => mine = Some((on.clone(), Instant::now() + Duration::from_secs(on.until.saturating_sub(now())))),
            }
            tokio::time::sleep(LOOK).await;
        }
    }

    /// Until remote access goes off, or the relay says that there is no use in going on.
    pub async fn run(&self) {
        tokio::select! {
            () = self.off() => {}
            why = self.keep_linked() => {
                self.report.trouble(Some(why));
                let _ = self.store.turn_off();
            }
        }
        // here, or `remote on` would find this one
        self.report.change(|s| s.connected = false);
        if self.on().is_none() {
            let _ = self.store.turn_off();
        }
    }

    async fn keep_linked(&self) -> &'static str {
        let mut waits = Waits(Waits::FIRST);
        loop {
            let start = Instant::now();
            let end = self.once().await;
            self.report.change(|s| s.connected = false);
            if start.elapsed() >= GOOD {
                waits = Waits(Waits::FIRST);
            }
            let wait = match end {
                End::Stop(why) => return why,
                End::Again => Duration::ZERO,
                End::Retry(least) => waits.next(chance()).max(least.unwrap_or_default()),
            };
            let wait = wait.max(APART.saturating_sub(start.elapsed()));
            tokio::time::sleep(wait.mul_f64(self.pace)).await;
        }
    }

    async fn once(&self) -> End {
        let mut kept = Kept { store: &self.store, seen: None, settings: None };
        let Some(s) = kept.look().cloned() else { return End::Stop("The keys on this PC can't be read") };
        let Ok(relay) = Relay::parse(&s.relay) else { return End::Stop("The relay's address on this PC is damaged") };
        match connect(&relay, &s).await {
            Ok(ws) => self.serve(ws, kept, &s).await,
            Err((end, why)) => {
                self.report.trouble(Some(why));
                end
            }
        }
    }

    async fn serve(&self, ws: WebSocketStream<Box<dyn Wire>>, mut kept: Kept<'_>, with: &Settings) -> End {
        let (mut sink, mut stream) = ws.split();
        // written by a task of its own, so that reading never waits for writing. Both sets end with this function
        let (out, mut lines) = mpsc::channel::<Vec<u8>>(16);
        let mut writer = JoinSet::new();
        writer.spawn(async move {
            while let Some(m) = lines.recv().await {
                if sink.send(Message::Binary(m.into())).await.is_err() {
                    break;
                }
            }
        });
        let mut tasks = JoinSet::new();
        let mut calls: HashMap<u64, Call> = HashMap::new();
        let mut hello: Option<Hello> = None;
        let mut limit = Limit { left: BURST, at: Instant::now() };
        let mut heard = tokio::time::Instant::now();
        let mut key = KeyChange { client: with.client, sent: None, not_before: Instant::now(), number: 0 };
        let mut look = tokio::time::interval(LOOK);
        loop {
            let m = tokio::select! {
                m = stream.next() => m,
                _ = writer.join_next() => return End::Retry(None),
                Some(done) = tasks.join_next_with_id() => {
                    let (task, panicked) = match done {
                        Ok((t, ())) => (t, false),
                        Err(e) => (e.id(), e.is_panic()),
                    };
                    let id = calls.iter().find(|(_, c)| matches!(c, Call::Running(h, _) if h.id() == task)).map(|(id, _)| *id);
                    if let Some(id) = id {
                        calls.remove(&id);
                        if panicked && out.send(frame::fail(id)).await.is_err() {
                            return End::Retry(None);
                        }
                    }
                    continue;
                }
                _ = look.tick() => {
                    let Some(s) = kept.look() else { continue };
                    if (&s.relay, &s.name, &s.pc_key) != (&with.relay, &with.name, &with.pc_key) {
                        return End::Again;
                    }
                    if key.client != s.client {
                        // nobody who used the old one gets anything more
                        key = KeyChange { client: s.client, sent: None, not_before: Instant::now(), number: key.number };
                        tasks.abort_all();
                        calls.clear();
                    }
                    let known = self.report.state.lock().unwrap_or_else(|e| e.into_inner()).confirmed.or(s.registered);
                    if hello.is_some() && known != Some(key.client) && key.sent.is_none() && Instant::now() >= key.not_before {
                        key.number += 1;
                        key.sent = Some(key.number);
                        if out.send(frame::client_key(key.number, &key.client)).await.is_err() {
                            return End::Retry(None);
                        }
                    }
                    continue;
                }
                () = tokio::time::sleep_until(heard + SILENT) => return End::Retry(None),
                () = tokio::time::sleep_until(heard + REACH), if hello.is_none() => return End::Retry(None),
            };
            heard = tokio::time::Instant::now();
            let m = match m {
                Some(Ok(Message::Binary(b))) => b,
                Some(Ok(Message::Close(f))) => return closed(f),
                Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => continue,
                Some(Ok(Message::Text(_)) | Err(_)) | None => return End::Retry(None),
            };
            let (id, what) = match frame::read(&m) {
                Ok(Some(x)) => x,
                Ok(None) => continue,
                Err(_) => return End::Retry(None),
            };
            let h = match (hello, &what) {
                (None, In::Hello(h)) if h.protocol == 1 => {
                    hello = Some(*h);
                    self.report.change(|s| (s.connected, s.trouble) = (true, None));
                    continue;
                }
                (None, In::Hello(_)) => return End::Stop(OLD),
                (None, _) => return End::Retry(None),
                (Some(h), _) => h,
            };
            let mut early = None;
            match what {
                In::Open(headers) => {
                    let key = headers.iter().filter(|(n, _)| *n == "authorization").map(|(_, v)| *v).collect::<Vec<_>>();
                    // asked anew for every call: a new key and an `off` hold at once
                    let ours = kept.look().map(|s| s.client);
                    let good = matches!((key.as_slice(), ours), ([k], Some(c)) if keys::opens(k, &c));
                    if calls.contains_key(&id) {
                        return End::Retry(None);
                    }
                    early = if self.on().is_none() {
                        Some(503)
                    } else if !good {
                        Some(401)
                    } else if calls.len() >= h.calls || !limit.take() {
                        Some(429)
                    } else {
                        // the key goes no further
                        let headers = headers.iter().filter(|(n, _)| *n != "authorization").map(|(n, v)| (n.to_string(), v.to_string())).collect();
                        calls.insert(id, Call::Coming(Request { headers, body: Vec::new() }));
                        None
                    };
                }
                In::Body(b) => {
                    if let Some(Call::Coming(r)) = calls.get_mut(&id) {
                        if r.body.len() + b.len() > h.request {
                            calls.remove(&id);
                            early = Some(400);
                        } else {
                            r.body.extend_from_slice(b);
                        }
                    }
                }
                In::End => match calls.remove(&id) {
                    Some(Call::Coming(r)) => {
                        let credit = Arc::new(Semaphore::new(h.window));
                        let t = tasks.spawn(one(id, h, (self.answer)(r), credit.clone(), out.clone()));
                        calls.insert(id, Call::Running(t, credit));
                    }
                    Some(running) => {
                        calls.insert(id, running);
                    }
                    // answered already, or cancelled
                    None => {}
                },
                In::Cancel => {
                    if let Some(Call::Running(t, _)) = calls.remove(&id) {
                        t.abort();
                    }
                }
                In::Credit(n) => {
                    if let Some(Call::Running(_, c)) = calls.get(&id)
                        && c.available_permits() + n as usize <= CREDIT
                    {
                        c.add_permits(n as usize);
                    }
                }
                In::Done(r) if key.sent == Some(id) => {
                    key.sent = None;
                    match r {
                        0 => self.report.change(|s| (s.confirmed, s.trouble) = (Some(key.client), None)),
                        1 => {
                            key.not_before = Instant::now() + Duration::from_secs(3600);
                            self.report.trouble(Some("The old key is dead, but the relay takes no more new keys today: the new one works from tomorrow on"));
                        }
                        _ => {
                            key.not_before = Instant::now() + Duration::from_secs(60);
                            self.report.trouble(Some("The old key is dead, but the relay could not save the new one yet"));
                        }
                    }
                }
                In::Done(_) | In::Hello(_) => {}
            }
            if let Some(status) = early {
                for m in [frame::head(id, status, false), frame::end(id)] {
                    if out.send(m).await.is_err() {
                        return End::Retry(None);
                    }
                }
            }
        }
    }
}

/// A new client key on its way to the relay.
struct KeyChange {
    client: keys::Hash,
    /// The number of the message that isn't answered yet.
    sent: Option<u64>,
    not_before: Instant,
    number: u64,
}

const TOO_BIG: &str = r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32603,"message":"The answer is too big for remote access: ask for less, such as `screen` with `detail: text`. What was asked for may have happened"}}"#;

/// One call, from its complete request to the end of its answer.
async fn one(id: u64, h: Hello, answer: Answering, credit: Arc<Semaphore>, out: mpsc::Sender<Vec<u8>>) {
    // the relay ends it before that
    let Ok(mut r) = tokio::time::timeout(Duration::from_secs(h.seconds + 5), answer).await else {
        let _ = out.send(frame::fail(id)).await;
        return;
    };
    if ![200, 202, 400, 401, 404, 405, 429, 500, 503].contains(&r.status) {
        r = Reply::plain(500);
    }
    if r.json.as_ref().is_some_and(|b| b.len().div_ceil(h.piece) * frame::cost(0) + b.len() > h.answer) {
        r = Reply { status: 500, json: Some(TOO_BIG.into()) };
    }
    if out.send(frame::head(id, r.status, r.json.is_some())).await.is_err() {
        return;
    }
    for p in r.json.iter().flat_map(|b| b.chunks(h.piece.min(h.window))) {
        let Ok(c) = credit.acquire_many(frame::cost(p.len()) as u32).await else { return };
        c.forget();
        if out.send(frame::body(id, p)).await.is_err() {
            return;
        }
    }
    let _ = out.send(frame::end(id)).await;
}

/// Removes the name at the relay for good, over a link of its own: the other one has to be off. Ok too if the relay doesn't
/// know the name any more. Err: it is still there.
pub async fn give_up(s: &Settings) -> Result<(), String> {
    /// A new link is taken only some seconds after the last one.
    const PATIENCE: Duration = Duration::from_secs(40);
    const ID: u64 = 1;
    let relay = Relay::parse(&s.relay)?;
    let start = Instant::now();
    let mut ws = loop {
        match connect(&relay, s).await {
            Ok(ws) => break ws,
            Err((End::Stop(why), _)) if why == UNKNOWN => return Ok(()),
            Err((End::Retry(after), why)) => {
                let wait = after.unwrap_or(Duration::from_secs(3)).max(Duration::from_secs(1));
                if start.elapsed() + wait > PATIENCE {
                    return Err(why.into());
                }
                tokio::time::sleep(wait).await;
            }
            Err((_, why)) => return Err(why.into()),
        }
    };
    let ask = async {
        while let Some(m) = ws.next().await {
            match m.map_err(|e| e.to_string())? {
                Message::Binary(b) => match frame::read(&b)? {
                    Some((_, In::Hello(h))) if h.protocol == 1 => ws.send(Message::Binary(frame::give_up(ID).into())).await.map_err(|e| e.to_string())?,
                    Some((_, In::Hello(_))) => return Err(OLD.to_string()),
                    Some((ID, In::Done(0))) => return Ok(()),
                    Some((ID, In::Done(_))) => return Err("The relay could not save it: try again later".to_string()),
                    _ => {}
                },
                Message::Close(f) => {
                    return match closed(f) {
                        End::Stop(why) if why == GIVEN_UP => Ok(()),
                        End::Stop(why) => Err(why.into()),
                        _ => Err("The relay closed the connection before it answered".into()),
                    };
                }
                _ => {}
            }
        }
        Err("The relay closed the connection before it answered".into())
    };
    tokio::time::timeout(REACH, ask).await.map_err(|_| "The relay did not answer".to_string())?
}

const AWAY: &str = "The relay can't be reached: this PC may be offline. It is tried again by itself";

async fn connect(relay: &Relay, s: &Settings) -> Result<WebSocketStream<Box<dyn Wire>>, (End, &'static str)> {
    let away = (End::Retry(None), AWAY);
    let mistake = || (End::Stop(MISTAKE), MISTAKE);
    let mut r = relay.link().into_client_request().map_err(|_| mistake())?;
    let mut key = HeaderValue::try_from(format!("Bearer {}", s.pc_key)).map_err(|_| mistake())?;
    key.set_sensitive(true);
    r.headers_mut().insert("authorization", key);
    r.headers_mut().insert("x-relay-protocol", HeaderValue::from_static("1"));
    r.headers_mut().insert("x-relay-name", HeaderValue::try_from(&s.name).map_err(|_| mistake())?);
    let config = WebSocketConfig::default()
        .read_buffer_size(8 << 10)
        .write_buffer_size(0)
        .max_write_buffer_size(1 << 20)
        .max_message_size(Some(frame::MESSAGE))
        .max_frame_size(Some(frame::MESSAGE));
    let go = async {
        let stream = relay.open().await.map_err(|_| None)?;
        tokio_tungstenite::client_async_with_config(r, stream, Some(config)).await.map_err(Some)
    };
    match tokio::time::timeout(REACH + REACH, go).await {
        Ok(Ok((ws, _))) => Ok(ws),
        Ok(Err(Some(WsError::Http(r)))) => {
            let after = r.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse().ok());
            let end = refused(r.status().as_u16(), after);
            let why = match end {
                End::Stop(why) => why,
                _ => "The relay takes no connection now. It is tried again by itself",
            };
            Err((end, why))
        }
        _ => Err(away),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

    #[test]
    fn what_each_end_leads_to() {
        let c = |n: u16| closed(Some(CloseFrame { code: CloseCode::from(n), reason: "".into() }));
        for (n, stops) in [(1001, false), (1002, false), (1009, false), (4000, true), (4001, true), (4002, true), (4003, true), (4004, false), (4999, false)] {
            assert_eq!(matches!(c(n), End::Stop(_)), stops, "{n}");
        }
        assert_eq!((c(4005), closed(None)), (End::Again, End::Retry(None)));
        for (n, stops) in [(400, true), (401, true), (403, true), (426, true), (429, false), (500, false), (502, false), (503, false)] {
            assert_eq!(matches!(refused(n, None), End::Stop(_)), stops, "{n}");
        }
        assert_eq!(refused(429, Some(40)), End::Retry(Some(Duration::from_secs(40))));
        assert_eq!(refused(429, Some(u64::MAX)), End::Retry(Some(Duration::from_secs(3600))));
    }

    #[test]
    fn waits_double_up_to_five_minutes() {
        let mut w = Waits(Waits::FIRST);
        let v: Vec<_> = (0..6).map(|_| w.next(1.0).as_secs()).collect();
        assert_eq!(v, [30, 60, 120, 240, 300, 300]);
        assert_eq!(Waits(30.0).next(0.0), Duration::ZERO);
        let all: Vec<_> = (0..200).map(|_| chance()).collect();
        assert!(all.iter().all(|c| (0.0..=1.0).contains(c)) && all.iter().any(|c| *c < 0.3) && all.iter().any(|c| *c > 0.7));
    }

    #[test]
    fn a_flood_is_cut_to_the_rate() {
        let mut l = Limit { left: BURST, at: Instant::now() };
        let n = (0..1000).filter(|_| l.take()).count();
        assert!((30..=32).contains(&n), "{n}");
        l.at -= Duration::from_millis(500);
        assert!((5..=7).contains(&(0..100).filter(|_| l.take()).count()));
    }
}
