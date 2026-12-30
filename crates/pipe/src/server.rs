//! The observer's end. A thread reads each client; calls run on pooled threads.

use std::cell::Cell;
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use proto::wire::{self, Asks, Call, FromObserver, Image, Reply, ToObserver};
use proto::{Code, Error, MAX_BATCH_MS};

use crate::frame::{Reader, Writer};
use crate::ring::Ring;
use crate::section::{LEN, Section};
use crate::service::{Answer, Client, News, Service};
use crate::win::{Event, IoError, Pipe, Security};

const HELLO: Duration = Duration::from_secs(5);
const MAX_CLIENTS: usize = 64;
/// When all those places are taken, so many more are let in to say the user's word, and no call of theirs runs.
const MAX_LATE: usize = 16;
/// For so long, or they would take these places, too.
const LATE: Duration = Duration::from_secs(15);
const MAX_CALLS: usize = 16;
const IDLE_WORKERS: usize = 4;
/// How long a client may leave its images uncopied before we give up on it.
const COPY_OUT: Duration = Duration::from_secs(5);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

thread_local!(static GUARDED: Cell<bool> = const { Cell::new(false) });

/// Runs `f`, turning a panic into `None`. A panic outside this ends the observer (its panic hook
/// asks [`is_guarded`]), because nobody knows what state that thread left behind.
pub fn guarded<T>(f: impl FnOnce() -> T) -> Option<T> {
    let before = GUARDED.replace(true);
    let r = catch_unwind(AssertUnwindSafe(f)).ok();
    GUARDED.set(before);
    r
}

pub fn is_guarded() -> bool {
    GUARDED.get()
}

/// A client's name as the user reads it: on one line, with single blanks, and nothing in it that can't be seen or turns the text around.
fn tidy(name: &str) -> String {
    let unseen = |c: char| c.is_control() && !c.is_whitespace() || matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}');
    let s: String = name.chars().filter(|c| !unseen(*c)).take(1000).collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(80).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_name_is_tidy_and_keeps_its_start() {
        assert_eq!(super::tidy("claude-code"), "claude-code");
        assert_eq!(super::tidy(" from afar:\u{202e} a\n\t  b\u{200b}c "), "from afar: a bc");
        let long = super::tidy(&format!("from afar: x{}y", " ".repeat(500)));
        assert_eq!(long, "from afar: x y");
        assert_eq!(super::tidy(&"M\u{fc}ller ".repeat(50)).chars().count(), 80);
    }
}

struct Out {
    writer: Writer,
    section: Section,
    ring: Ring,
}

struct Peer {
    client: Client,
    pipe: Arc<Pipe>,
    gone: AtomicBool,
    out: Mutex<Out>,
    calls: Mutex<HashMap<u64, Arc<AtomicBool>>>,
}

impl Peer {
    fn send(&self, m: &FromObserver) -> Result<(), IoError> {
        lock(&self.out).writer.send(m)
    }

    fn refuse(&self, id: u64, e: Error) {
        let _ = self.send(&FromObserver::Reply { id, result: Err(e) });
    }

    /// Images first, then the message that names them, under one lock: the client frees replies
    /// in the order it reads them.
    fn reply(&self, id: u64, result: proto::Result<Answer>) {
        let mut out = lock(&self.out);
        let out = &mut *out;
        let result = result.and_then(|a| {
            let images = match a.images.is_empty() {
                true => Vec::new(),
                false => self.place(out, &a.images)?,
            };
            Ok(Reply { body: a.body, images })
        });
        let had_images = matches!(&result, Ok(r) if !r.images.is_empty());
        if let Err(IoError::Os(e)) = out.writer.send(&FromObserver::Reply { id, result }) {
            if had_images {
                // the client will never count these: start again with a new connection
                self.pipe.close();
                return;
            }
            let _ = out.writer.send(&FromObserver::Reply { id, result: Err(Error::new(Code::Internal, e)) });
        }
    }

    fn place(&self, out: &mut Out, images: &[Image<Arc<[u8]>>]) -> proto::Result<Vec<Image<wire::Span>>> {
        let internal = |e: String| Error::new(Code::Internal, e);
        let lens: Vec<u64> = images.iter().map(|i| i.data.len() as u64).collect();
        if !out.ring.can_hold(&lens) {
            return Err(internal("the images are too large to return: ask for fewer, or a smaller area".into()));
        }
        let until = Instant::now() + COPY_OUT;
        let at = loop {
            out.ring.consumed(out.section.counter().load(Ordering::Acquire));
            if let Some(at) = out.ring.place(&lens) {
                break at;
            }
            if self.gone.load(Ordering::Relaxed) || Instant::now() > until {
                self.pipe.close();
                return Err(internal("the client stopped reading images".into()));
            }
            std::thread::sleep(Duration::from_micros(200));
        };
        let spans: Result<Vec<_>, String> = images
            .iter()
            .zip(at)
            .map(|(i, at)| Ok(Image { mime: i.mime.clone(), width: i.width, height: i.height, data: out.section.write(at, &i.data)? }))
            .collect();
        spans.map_err(|e| {
            self.pipe.close();
            internal(e)
        })
    }
}

type Job = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct Workers {
    idle: Mutex<Vec<Sender<Job>>>,
}

impl Workers {
    fn run(self: &Arc<Self>, mut job: Job) {
        while let Some(w) = lock(&self.idle).pop() {
            match w.send(job) {
                Ok(()) => return,
                Err(e) => job = e.0,
            }
        }
        let me = self.clone();
        let _ = std::thread::Builder::new().name("call".into()).spawn(move || {
            let (tx, rx) = channel::<Job>();
            loop {
                job();
                {
                    let mut idle = lock(&me.idle);
                    if idle.len() >= IDLE_WORKERS {
                        return;
                    }
                    idle.push(tx.clone());
                }
                match rx.recv() {
                    Ok(j) => job = j,
                    Err(_) => return,
                }
            }
        });
    }
}

struct Inner {
    build: u64,
    name: String,
    security: Security,
    service: Mutex<Option<Arc<dyn Service>>>,
    service_set: Condvar,
    clients: Mutex<HashMap<u64, Arc<Peer>>>,
    next: AtomicU64,
    late: AtomicU64,
    /// When the last client left.
    alone_since: Mutex<Instant>,
    draining: AtomicBool,
    stopped: AtomicBool,
    running: Mutex<usize>,
    done: Condvar,
    workers: Arc<Workers>,
    on_retire: Box<dyn Fn() + Send + Sync>,
    on_decided: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    on_view: Mutex<Option<Page>>,
}

/// Opens the live page and gives its address.
type Page = Arc<dyn Fn(bool) -> proto::Result<String> + Send + Sync>;

pub struct Server {
    inner: Arc<Inner>,
}

/// Free again when dropped, also if its thread never came to be.
struct LatePlace(Arc<Inner>);

impl Drop for LatePlace {
    fn drop(&mut self) {
        self.0.late.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Server {
    /// Takes the name and starts answering at once: calls wait for [`Server::set_service`].
    /// `on_retire` runs, on its own thread, when a newer build asked us to go and the last call
    /// has ended.
    pub fn open(name: &str, build: u64, on_retire: impl Fn() + Send + Sync + 'static) -> Result<Server, String> {
        let security = Security::this_session()?;
        let first = Pipe::serve(name, &security, true, windows::Win32::System::Pipes::PIPE_UNLIMITED_INSTANCES)?;
        let inner = Arc::new(Inner {
            build,
            name: name.into(),
            security,
            service: Mutex::new(None),
            service_set: Condvar::new(),
            clients: Mutex::default(),
            next: AtomicU64::new(1),
            late: AtomicU64::new(0),
            alone_since: Mutex::new(Instant::now()),
            draining: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
            running: Mutex::new(0),
            done: Condvar::new(),
            workers: Arc::default(),
            on_retire: Box::new(on_retire),
            on_decided: Mutex::new(None),
            on_view: Mutex::new(None),
        });
        let i = inner.clone();
        let ev = Event::new()?;
        std::thread::Builder::new().name("pipe".into()).spawn(move || i.accept(first, ev)).map_err(|e| e.to_string())?;
        Ok(Server { inner })
    }

    pub fn set_service(&self, s: Arc<dyn Service>) {
        *lock(&self.inner.service) = Some(s);
        self.inner.service_set.notify_all();
    }

    /// Runs when the user paused or resumed control. Set it before the service: nobody is told that it is in force earlier.
    pub fn when_decided(&self, f: impl Fn() + Send + Sync + 'static) {
        *lock(&self.inner.on_decided) = Some(Arc::new(f));
    }

    /// Runs when the user asked for the live page. Set it before the service.
    pub fn when_viewed(&self, f: impl Fn(bool) -> proto::Result<String> + Send + Sync + 'static) {
        *lock(&self.inner.on_view) = Some(Arc::new(f));
    }

    /// The user's stop, from somewhere else than the pipe: as `ToObserver::Stop`.
    pub fn stop_now(&self) -> impl Fn() + Send + Sync + use<> {
        let i = self.inner.clone();
        move || {
            i.stop_calls();
            i.retire();
        }
    }

    /// How long there has been no client. None while one is connected.
    pub fn alone_for(&self) -> Option<Duration> {
        lock(&self.inner.clients).is_empty().then(|| lock(&self.inner.alone_since).elapsed())
    }

    pub fn clients(&self) -> Vec<Client> {
        lock(&self.inner.clients).values().map(|p| p.client.clone()).collect()
    }

    /// Refuses new calls, cancels running ones and waits for them, at most `wait`. The pipe stays
    /// open until the process ends, so nobody starts a second observer meanwhile.
    pub fn stop(&self, wait: Duration) {
        self.inner.draining.store(true, Ordering::SeqCst);
        self.inner.stop_calls();
        self.inner.wait_idle(wait);
    }
}

impl Inner {
    fn accept(self: Arc<Self>, first: Pipe, ev: Event) {
        let mut cur = first;
        loop {
            if cur.accept(&ev, None).is_err() {
                cur.disconnect();
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
            // the next instance first, so a client never finds the name missing
            let next = loop {
                match Pipe::serve(&self.name, &self.security, false, windows::Win32::System::Pipes::PIPE_UNLIMITED_INSTANCES) {
                    Ok(p) => break p,
                    Err(_) => std::thread::sleep(Duration::from_millis(100)),
                }
            };
            let pipe = Arc::new(std::mem::replace(&mut cur, next));
            let late = lock(&self.clients).len() >= MAX_CLIENTS;
            if late && self.late.fetch_add(1, Ordering::SeqCst) >= MAX_LATE as u64 {
                self.late.fetch_sub(1, Ordering::SeqCst);
                continue;
            }
            let place = late.then(|| LatePlace(self.clone()));
            let me = self.clone();
            let _ = std::thread::Builder::new().name("client".into()).spawn(move || {
                let _ = me.serve(pipe, place.is_some());
                drop(place);
            });
        }
    }

    /// Running calls end now, and nothing they hold stays down: that waits for none of them.
    fn stop_calls(&self) {
        if self.stopped.swap(true, Ordering::SeqCst) {
            return;
        }
        // whoever is about to wait has seen it, or gets woken
        drop(lock(&self.running));
        self.done.notify_all();
        self.service_set.notify_all();
        if let Some(s) = lock(&self.service).clone() {
            // it may hang on Bluetooth
            let _ = std::thread::Builder::new().name("let go".into()).spawn(move || guarded(|| s.stopping()));
        }
    }

    fn wait_idle(&self, wait: Duration) -> bool {
        let g = lock(&self.running);
        let (g, _) = self.done.wait_timeout_while(g, wait, |n| *n > 0).unwrap_or_else(|e| e.into_inner());
        *g == 0
    }

    /// `late`: the user's `stop`, `pause` and answers are heard, and nothing else.
    fn serve(self: &Arc<Self>, pipe: Arc<Pipe>, late: bool) -> Result<(), String> {
        let mut reader = Reader::new(pipe.clone())?;
        let ToObserver::Hello { version, build, client, pid: _ } = reader.next(Some(HELLO)).map_err(|e| e.to_string())? else {
            return Err("no hello".into());
        };
        let (section, name) = Section::create(&self.security)?;
        let ring = Ring::new(section.capacity());
        let mut writer = Writer::new(pipe.clone())?;
        writer
            .send(&FromObserver::Welcome { version: wire::VERSION, build: self.build, section: name, section_len: LEN })
            .map_err(|e| e.to_string())?;
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let peer = Arc::new(Peer {
            // the pid the system reports, not the one the client claims
            client: Client { id, name: tidy(&client), pid: pipe.client_pid() },
            pipe,
            gone: AtomicBool::new(false),
            out: Mutex::new(Out { writer, section, ring }),
            calls: Mutex::default(),
        });
        if !late {
            lock(&self.clients).insert(id, peer.clone());
        }
        let end = Instant::now() + LATE;
        while let Ok(m) = reader.next::<ToObserver>(late.then(|| end.saturating_duration_since(Instant::now()))) {
            match m {
                ToObserver::Call { id, .. } if late => peer.refuse(id, Error::new(Code::ObserverUnavailable, format!("{MAX_CLIENTS} programs use iphone-mcp already: close some of them"))),
                ToObserver::Watch | ToObserver::View { .. } if late => {}
                ToObserver::Call { id, call, asks } if version == wire::VERSION => self.start(&peer, id, call, asks),
                ToObserver::Call { id, .. } => peer.refuse(id, Error::new(Code::ObserverUnavailable, "different versions of iphone-mcp are running")),
                ToObserver::Cancel { id } => {
                    if let Some(c) = lock(&peer.calls).get(&id) {
                        c.store(true, Ordering::SeqCst);
                    }
                }
                ToObserver::Retire if build >= self.build => self.retire(),
                ToObserver::Finish if build >= self.build => {
                    if let Some(s) = lock(&self.service).clone() {
                        guarded(|| s.finishing());
                    }
                    self.retire();
                }
                ToObserver::Stop if build >= self.build => {
                    self.stop_calls();
                    self.retire();
                }
                // letting go may hang on Bluetooth, and a `Stop` that comes after it has to be heard all the same
                ToObserver::Decided => {
                    let (me, peer) = (self.clone(), peer.clone());
                    let _ = std::thread::Builder::new().name("decided".into()).spawn(move || me.decided(&peer));
                }
                ToObserver::Watch => {
                    let (me, peer) = (self.clone(), peer.clone());
                    let _ = std::thread::Builder::new().name("watch".into()).spawn(move || me.watch_activity(&peer));
                }
                ToObserver::View { control } => {
                    let (me, peer) = (self.clone(), peer.clone());
                    let _ = std::thread::Builder::new().name("view".into()).spawn(move || {
                        let address = match me.soon(&peer, &me.on_view) {
                            Some(_) if control && me.from_an_agent(&peer.client) => Err(Error::new(Code::NotPermitted, "This was started by a program that an AI works in, or it can't be told who started it, so it opens no page with control").user("Open a terminal yourself, from the Start menu, and run `iphone-mcp view --control` there")),
                            Some(f) => guarded(|| f(control)).unwrap_or_else(|| Err(Error::new(Code::Internal, "the page could not be opened"))),
                            None => return,
                        };
                        let _ = peer.send(&FromObserver::View { address });
                    });
                }
                ToObserver::Retire | ToObserver::Stop | ToObserver::Finish | ToObserver::Hello { .. } => {}
                ToObserver::Questions { watch } if version == wire::VERSION => {
                    let (me, peer) = (self.clone(), peer.clone());
                    let _ = std::thread::Builder::new().name("questions".into()).spawn(move || guarded(|| me.questions(&peer, watch)));
                }
                ToObserver::Answer { id, yes, place } if version == wire::VERSION => {
                    let s = lock(&self.service).clone();
                    let r = s.and_then(|s| guarded(|| s.answer(&peer.client, id, yes, place))).unwrap_or_else(|| Err("The background process is still starting, or failed: nothing was allowed".into()));
                    let _ = peer.send(&match r {
                        Ok(how) => FromObserver::Settled { id, how, by: Some(place) },
                        Err(why) => FromObserver::NotTaken { id, why },
                    });
                }
                ToObserver::NotShown { id } if version == wire::VERSION => {
                    if let Some(s) = lock(&self.service).clone() {
                        guarded(|| s.not_shown(&peer.client, id));
                    }
                }
                ToObserver::Answer { id, .. } => {
                    let _ = peer.send(&FromObserver::NotTaken { id, why: "Different versions of iphone-mcp are running".into() });
                }
                ToObserver::Questions { .. } | ToObserver::NotShown { .. } => {}
            }
        }
        peer.gone.store(true, Ordering::SeqCst);
        if late {
            return Ok(());
        }
        // the service first: until it has let go, this client still counts
        self.gone(&peer.client);
        let mut clients = lock(&self.clients);
        clients.remove(&id);
        if clients.is_empty() {
            *lock(&self.alone_since) = Instant::now();
        }
        Ok(())
    }

    /// Tells what waits for the user, once or until the client is gone.
    fn questions(&self, peer: &Peer, on: bool) {
        let watch = lock(&self.service).clone().and_then(|s| s.watch());
        let Some(w) = watch else {
            let _ = peer.send(&FromObserver::Questions { open: Vec::new() });
            return;
        };
        while !peer.gone.load(Ordering::Relaxed) && !self.stopped.load(Ordering::Relaxed) {
            let m = match w.next(Duration::from_millis(200)) {
                Ok(News::Open(open)) => FromObserver::Questions { open },
                Ok(News::Settled { id, how, by }) => FromObserver::Settled { id, how, by },
                Ok(News::Ask(_)) | Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            if peer.send(&m).is_err() || !on {
                return;
            }
        }
    }

    /// What is set while the process still starts. None: nobody waits for it any more.
    fn soon<T: Clone>(&self, peer: &Peer, of: &Mutex<Option<T>>) -> Option<T> {
        loop {
            if let Some(f) = lock(of).clone() {
                return Some(f);
            }
            if peer.gone.load(Ordering::Relaxed) || self.stopped.load(Ordering::Relaxed) {
                return None;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Whether one of the programs that use this phone started it, as far as Windows can tell.
    fn from_an_agent(&self, c: &Client) -> bool {
        let others: Vec<u32> = lock(&self.clients).values().map(|p| p.client.pid).filter(|p| *p != c.pid).collect();
        others.into_iter().any(|p| crate::family::from_agent_of(c.pid, p) != Some(false))
    }

    /// On a thread of its own: a client that doesn't read holds up nobody but itself.
    fn watch_activity(&self, peer: &Peer) {
        let Some(lines) = self.soon(peer, &self.service).and_then(|s| s.watch_activity()) else { return };
        while !peer.gone.load(Ordering::Relaxed) {
            match lines.recv_timeout(Duration::from_secs(1)) {
                Ok(a) => {
                    if peer.send(&FromObserver::Activity(a)).is_err() {
                        return;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    fn decided(&self, peer: &Peer) {
        let Some(f) = self.soon(peer, &self.on_decided) else { return };
        if guarded(|| f()).is_some() {
            let _ = peer.send(&FromObserver::Decided);
        }
    }

    fn gone(&self, c: &Client) {
        let s = lock(&self.service).clone();
        if let Some(s) = s {
            guarded(|| s.client_gone(c));
        }
    }

    fn start(self: &Arc<Self>, peer: &Arc<Peer>, id: u64, call: Call, asks: Asks) {
        if self.draining.load(Ordering::SeqCst) {
            return peer.refuse(id, Error::new(Code::ObserverUnavailable, "the background process is restarting"));
        }
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut calls = lock(&peer.calls);
            if calls.len() >= MAX_CALLS || calls.contains_key(&id) {
                drop(calls);
                return peer.refuse(id, Error::new(Code::BadRequest, "too many calls at once"));
            }
            calls.insert(id, cancel.clone());
        }
        *lock(&self.running) += 1;
        let (me, peer) = (self.clone(), peer.clone());
        self.workers.run(Box::new(move || {
            let result = me.run(&peer, id, call, asks, &cancel);
            peer.reply(id, result);
            let last = {
                let mut calls = lock(&peer.calls);
                calls.remove(&id);
                calls.is_empty()
            };
            // a call that outlived its client may have taken the lease again
            if last && peer.gone.load(Ordering::SeqCst) {
                me.gone(&peer.client);
            }
            *lock(&me.running) -= 1;
            me.done.notify_all();
        }));
    }

    fn run(&self, peer: &Peer, id: u64, call: Call, asks: Asks, cancel: &AtomicBool) -> proto::Result<Answer> {
        let cancelled = || cancel.load(Ordering::Relaxed) || peer.gone.load(Ordering::Relaxed) || self.stopped.load(Ordering::Relaxed);
        let service = {
            let mut g = lock(&self.service);
            loop {
                if let Some(s) = &*g {
                    break s.clone();
                }
                if cancelled() {
                    return Err(Error::new(Code::Cancelled, "cancelled"));
                }
                g = self.service_set.wait_timeout(g, Duration::from_millis(50)).unwrap_or_else(|e| e.into_inner()).0;
            }
        };
        if cancelled() {
            return Err(Error::new(Code::Cancelled, "cancelled"));
        }
        let progress = |done: f64, total: f64, note: String| {
            let _ = peer.send(&FromObserver::Progress { id, done, total, note });
        };
        let show = |n: News| {
            let _ = match n {
                News::Ask(question) => peer.send(&FromObserver::Ask { call: id, question }),
                News::Settled { id, how, by } => peer.send(&FromObserver::Settled { id, how, by }),
                News::Open(_) => Ok(()),
            };
        };
        guarded(|| service.call_asking(&peer.client, call, asks, &show, &progress, &cancelled)).unwrap_or_else(|| {
            // it may have died with a finger down
            guarded(|| service.client_gone(&peer.client));
            Err(Error::new(Code::Internal, "this call failed inside iphone-mcp; all input was released"))
        })
    }

    fn retire(self: &Arc<Self>) {
        if self.draining.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = self.clone();
        let _ = std::thread::Builder::new().name("retire".into()).spawn(move || {
            let g = lock(&me.running);
            let most = Duration::from_millis(MAX_BATCH_MS + 5_000);
            let (g, _) = me.done.wait_timeout_while(g, most, |n| *n > 0 && !me.stopped.load(Ordering::SeqCst)).unwrap_or_else(|e| e.into_inner());
            let busy = *g > 0;
            drop(g);
            if busy {
                me.stop_calls();
                me.wait_idle(Duration::from_secs(5));
            }
            (me.on_retire)();
        });
    }
}
