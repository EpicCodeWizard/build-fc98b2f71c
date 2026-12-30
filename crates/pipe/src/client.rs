//! The shim's end.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use proto::approve::{Place, Question, Settled};
use proto::wire::{self, Asks, Call, FromObserver, Image, ToObserver};
use proto::{Activity, Code, Error};

use crate::frame::{Reader, Writer};
use crate::section::Section;
use crate::service::Answer;
use crate::win::{self, IoError, OpenError, Pipe};

/// Who is calling.
#[derive(Clone, Debug)]
pub struct Hello {
    pub client: String,
    pub build: u64,
}

pub enum Event {
    Progress { done: f64, total: f64, note: String },
    /// Show this to the user, and answer with [`Connection::answer`].
    Ask(Question),
    /// A question of this connection is over, whoever answered it.
    Settled { id: u64, how: Settled, by: Option<Place> },
    Done(proto::Result<Answer>),
    /// The observer went away. The call may have run in part.
    Lost,
}

/// Of the questions that wait for the user, whoever's calls they are about.
#[derive(Clone, Debug, PartialEq)]
pub enum Told {
    Open(Vec<Question>),
    Settled { id: u64, how: Settled, by: Option<Place> },
    NotTaken { id: u64, why: String },
}

/// Gets every event of one call, on the reader thread: it must not block.
pub type Sink = Box<dyn FnMut(Event) + Send>;

struct Shared {
    pipe: Arc<Pipe>,
    open: AtomicBool,
    waiting: Mutex<HashMap<u64, Sink>>,
    writer: Mutex<Writer>,
    next: AtomicU64,
    /// Told when the observer confirms what the user decided.
    decided: Mutex<Option<Sender<()>>>,
    watcher: Mutex<Option<Sender<Activity>>>,
    page: Mutex<Option<Sender<proto::Result<String>>>>,
    /// And of the questions, for who shows them.
    told: Mutex<Option<Sender<Told>>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A handshaken connection. Closes on drop.
pub struct Connection {
    shared: Arc<Shared>,
    pub version: u32,
    pub build: u64,
    pub pid: u32,
}

#[derive(Debug)]
pub enum ConnectError {
    /// No observer is running.
    Missing,
    /// This process holds the pipe and doesn't answer.
    Stuck(u32),
    Other(String),
}

const HANDSHAKE: Duration = Duration::from_secs(5);

impl Connection {
    pub fn open(name: &str, hello: &Hello) -> Result<Connection, ConnectError> {
        let other = ConnectError::Other;
        let until = Instant::now() + Duration::from_secs(1);
        let pipe = loop {
            match Pipe::open(name) {
                Ok(p) => break Arc::new(p),
                Err(OpenError::Missing) => return Err(ConnectError::Missing),
                Err(OpenError::Busy) if Instant::now() < until => std::thread::sleep(Duration::from_millis(2)),
                Err(OpenError::Busy) => return Err(other("the background process is not answering".into())),
                Err(OpenError::Other(e)) => return Err(other(e)),
            }
        };
        if !pipe.made_by_this_user() {
            return Err(other("another user's process holds iphone-mcp's pipe".into()));
        }
        let mut writer = Writer::new(pipe.clone()).map_err(other)?;
        writer
            .send(&ToObserver::Hello { version: wire::VERSION, build: hello.build, client: hello.client.clone(), pid: std::process::id() })
            .map_err(|e| other(e.to_string()))?;
        let mut reader = Reader::new(pipe.clone()).map_err(other)?;
        let (version, build, section, len) = match reader.next(Some(HANDSHAKE)) {
            Ok(FromObserver::Welcome { version, build, section, section_len }) => (version, build, section, section_len),
            Ok(_) => return Err(other("the background process did not say hello".into())),
            // also one that hangs up without a word: it is there, and hears nobody
            Err(_) => return Err(ConnectError::Stuck(pipe.server_pid())),
        };
        // an older or newer observer may lay its memory out differently
        let section = (version == wire::VERSION).then(|| Section::open(&section, len)).transpose().map_err(other)?;
        let pid = pipe.server_pid();
        let shared = Arc::new(Shared { pipe, open: AtomicBool::new(true), waiting: Mutex::default(), writer: Mutex::new(writer), next: AtomicU64::new(1), decided: Mutex::new(None), told: Mutex::new(None), watcher: Mutex::new(None), page: Mutex::new(None) });
        let s = shared.clone();
        std::thread::Builder::new().name("replies".into()).spawn(move || s.read(reader, section)).map_err(|e| other(e.to_string()))?;
        Ok(Connection { shared, version, build, pid })
    }

    pub fn is_open(&self) -> bool {
        self.shared.open.load(Ordering::SeqCst)
    }

    /// Sends a call; `sink` gets progress and then one `Done` or `Lost`. Err: nothing was sent.
    pub fn start(&self, call: Call, sink: Sink) -> Result<u64, String> {
        self.start_asking(call, Asks::No, sink)
    }

    /// The same for a program that can show its user a question.
    pub fn start_asking(&self, call: Call, asks: Asks, sink: Sink) -> Result<u64, String> {
        let s = &self.shared;
        let id = s.next.fetch_add(1, Ordering::Relaxed);
        lock(&s.waiting).insert(id, sink);
        // the reader empties `waiting` after it closes `open`: check after inserting
        let sent = match self.is_open() {
            true => lock(&s.writer).send(&ToObserver::Call { id, call, asks }).map_err(|e| e.to_string()),
            false => Err("the connection closed".into()),
        };
        match sent {
            Ok(()) => Ok(id),
            // the reader may have told the sink already: then that stands
            Err(e) => match lock(&s.waiting).remove(&id) {
                Some(_) => Err(e),
                None => Ok(id),
            },
        }
    }

    /// Stops a call between two actions. Its sink still gets the result.
    pub fn cancel(&self, id: u64) {
        if lock(&self.shared.waiting).contains_key(&id) {
            let _ = lock(&self.shared.writer).send(&ToObserver::Cancel { id });
        }
    }

    /// Follows the questions that wait for the user, from those that are open now on. With `watch` until the connection closes,
    /// else what is open now comes once. Answers to [`Connection::answer`] come here, too.
    pub fn questions(&self, watch: bool) -> Result<Receiver<Told>, String> {
        let (tx, rx) = channel();
        *lock(&self.shared.told) = Some(tx);
        lock(&self.shared.writer).send(&ToObserver::Questions { watch }).map_err(|e| e.to_string())?;
        Ok(rx)
    }

    /// What the user chose. Never what an agent says.
    pub fn answer(&self, id: u64, yes: bool, place: Place) -> Result<(), String> {
        lock(&self.shared.writer).send(&ToObserver::Answer { id, yes, place }).map_err(|e| e.to_string())
    }

    /// The question could not be shown after all.
    pub fn not_shown(&self, id: u64) {
        let _ = lock(&self.shared.writer).send(&ToObserver::NotShown { id });
    }

    /// Runs a call and waits for it.
    pub fn call(&self, call: Call) -> proto::Result<Answer> {
        let gone = || Error::new(Code::ObserverUnavailable, "the background process stopped during the call");
        let (tx, rx) = channel();
        let sink = Box::new(move |e| {
            if matches!(e, Event::Done(_) | Event::Lost) {
                let _ = tx.send(e);
            }
        });
        self.start(call, sink).map_err(|e| Error::new(Code::ObserverUnavailable, e))?;
        match rx.recv() {
            Ok(Event::Done(r)) => r,
            _ => Err(gone()),
        }
    }

    /// Asks an older observer to finish its batch and exit.
    pub fn retire(&self) {
        let _ = lock(&self.shared.writer).send(&ToObserver::Retire);
    }

    /// Ends it. What runs may finish in `finish`; then it is cut off, with everything let go. False: it still runs after
    /// `most`, as one from before `Stop` was known can that finishes a long batch.
    pub fn end(&self, finish: Duration, most: Duration) -> bool {
        self.retire();
        if !finish.is_zero() && self.wait_exit(finish) {
            return true;
        }
        let _ = lock(&self.shared.writer).send(&ToObserver::Stop);
        self.wait_exit(most)
    }

    /// Ends it after the step that runs, or after `STEP` at the latest. False: as for [`Connection::end`].
    pub fn end_after_step(&self, most: Duration) -> bool {
        self.retire();
        let _ = lock(&self.shared.writer).send(&ToObserver::Finish);
        self.wait_exit(STEP) || self.end(Duration::ZERO, most)
    }

    /// What the user decided has been written down. True once the observer confirms that it is in force and that all input is
    /// let go of. False: it didn't within `most`.
    pub fn decided(&self, most: Duration) -> bool {
        let (tx, rx) = channel();
        *lock(&self.shared.decided) = Some(tx);
        let sent = lock(&self.shared.writer).send(&ToObserver::Decided).is_ok();
        sent && rx.recv_timeout(most).is_ok()
    }

    /// What agents do, the last few lines first. Ends with the connection, or when the receiver doesn't keep up.
    pub fn watch(&self) -> Result<Receiver<Activity>, String> {
        let (tx, rx) = channel();
        *lock(&self.shared.watcher) = Some(tx);
        lock(&self.shared.writer).send(&ToObserver::Watch).map_err(|e| e.to_string())?;
        // the reader may have ended before the sender was there
        if self.is_open() { Ok(rx) } else { Err("the connection closed".into()) }
    }

    /// Opens the live page and gives its address. For the user's own command only.
    pub fn view(&self, control: bool, most: Duration) -> proto::Result<String> {
        let no = |d: &str| Error::new(Code::ObserverUnavailable, d);
        let (tx, rx) = channel();
        *lock(&self.shared.page) = Some(tx);
        lock(&self.shared.writer).send(&ToObserver::View { control }).map_err(|e| no(&e.to_string()))?;
        rx.recv_timeout(most).map_err(|_| no("the background process does not answer"))?
    }

    /// [`Connection::end`] now. One that hangs is ended by force: Bluetooth goes with it, and with that every key and touch.
    pub fn end_surely(&self, most: Duration) -> Result<(), String> {
        if self.end(Duration::ZERO, most) { Ok(()) } else { win::end_process(self.pid) }
    }

    /// Waits until the observer's process has ended.
    pub fn wait_exit(&self, timeout: Duration) -> bool {
        match win::open_process(self.pid) {
            Ok(p) => win::wait_exit(&p, Some(timeout)),
            // it is gone already
            Err(_) => true,
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.shared.pipe.close();
    }
}

impl Shared {
    fn tell(&self, t: Told) {
        if let Some(s) = lock(&self.told).as_ref() {
            let _ = s.send(t);
        }
    }

    fn read(self: Arc<Self>, mut reader: Reader, section: Option<Section>) {
        while let Ok(m) = reader.next::<FromObserver>(None) {
            match m {
                FromObserver::Progress { id, done, total, note } => {
                    if let Some(s) = lock(&self.waiting).get_mut(&id) {
                        s(Event::Progress { done, total, note });
                    }
                }
                FromObserver::Reply { id, result } => {
                    let result = result.and_then(|r| {
                        let images = copy_out(section.as_ref(), r.images)?;
                        Ok(Answer { body: r.body, images })
                    });
                    let sink = lock(&self.waiting).remove(&id);
                    if let Some(mut s) = sink {
                        s(Event::Done(result));
                    }
                }
                FromObserver::Decided => {
                    if let Some(t) = lock(&self.decided).take() {
                        let _ = t.send(());
                    }
                }
                FromObserver::Activity(a) => {
                    let mut w = lock(&self.watcher);
                    if w.as_ref().is_some_and(|w| w.send(a).is_err()) {
                        *w = None;
                    }
                }
                FromObserver::View { address } => {
                    if let Some(t) = lock(&self.page).take() {
                        let _ = t.send(address);
                    }
                }
                FromObserver::Ask { call, question } => {
                    if let Some(s) = lock(&self.waiting).get_mut(&call) {
                        s(Event::Ask(question));
                    }
                }
                FromObserver::Settled { id, how, by } => {
                    // which call it was about nobody needs to know: ids are unique
                    lock(&self.waiting).values_mut().for_each(|s| s(Event::Settled { id, how, by }));
                    self.tell(Told::Settled { id, how, by });
                }
                FromObserver::Questions { open } => self.tell(Told::Open(open)),
                FromObserver::NotTaken { id, why } => self.tell(Told::NotTaken { id, why }),
                FromObserver::Welcome { .. } => {}
            }
        }
        self.open.store(false, Ordering::SeqCst);
        *lock(&self.decided) = None;
        *lock(&self.watcher) = None;
        *lock(&self.page) = None;
        *lock(&self.told) = None;
        self.pipe.close();
        let left: Vec<Sink> = lock(&self.waiting).drain().map(|(_, s)| s).collect();
        for mut s in left {
            s(Event::Lost);
        }
    }
}

fn copy_out(section: Option<&Section>, images: Vec<Image<wire::Span>>) -> proto::Result<Vec<Image<Arc<[u8]>>>> {
    if images.is_empty() {
        return Ok(Vec::new());
    }
    let section = section.ok_or_else(|| Error::new(Code::Internal, "no shared memory for images"))?;
    let out: Result<Vec<_>, String> =
        images.into_iter().map(|i| Ok(Image { mime: i.mime, width: i.width, height: i.height, data: section.read(i.data)?.into() })).collect();
    // counted even if one was bad, or the observer would wait for it
    section.copied_one();
    out.map_err(|e| Error::new(Code::Internal, e))
}

/// Waits: how long to give a starting observer, then a retiring one.
#[derive(Clone, Copy, Debug)]
pub struct Patience {
    pub start: Duration,
    pub retire: Duration,
}

impl Default for Patience {
    fn default() -> Patience {
        Patience { start: Duration::from_secs(5), retire: Duration::from_secs(30) }
    }
}

/// So long may a step go on after `stop --finish`.
pub const STEP: Duration = Duration::from_secs(10);

/// For an update, a release of the driver or an uninstall: a batch that is nearly done may finish, a long one may not go on
/// pressing.
pub const FINISH: Duration = Duration::from_secs(10);

/// Connects, starting an observer with `start` when there is none and replacing an older build.
/// Any number of callers may race: the observer's mutex leaves one, and all of them find it.
pub fn connect_or_start(name: &str, hello: &Hello, patience: Patience, start: &dyn Fn() -> proto::Result<()>) -> proto::Result<Connection> {
    let unavailable = |d: String| Error::new(Code::ObserverUnavailable, d);
    let mut last = String::from("it did not open its pipe");
    let mut retired = false;
    for _ in 0..2 {
        let mut until = Instant::now() + patience.start;
        let mut started = false;
        while Instant::now() < until {
            match Connection::open(name, hello) {
                Ok(c) if c.build < hello.build && !retired => {
                    if !c.end(FINISH, patience.retire) {
                        return Err(unavailable("an older iphone-mcp is still finishing its work: try again in a moment".into()));
                    }
                    retired = true;
                    until = Instant::now() + patience.start;
                }
                Ok(c) if c.version != wire::VERSION => {
                    let mut e = unavailable("another version of iphone-mcp is running".into());
                    e.retryable = false;
                    return Err(e.user("Restart this MCP client, so it uses the installed iphone-mcp."));
                }
                Ok(c) => return Ok(c),
                Err(ConnectError::Missing) => {
                    if !started {
                        start()?;
                        started = true;
                    }
                    std::thread::sleep(Duration::from_millis(3));
                }
                Err(ConnectError::Stuck(_)) => {
                    last = "it does not answer".into();
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(ConnectError::Other(e)) => {
                    last = e;
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        }
    }
    Err(unavailable(format!("the background process did not answer: {last}")))
}
