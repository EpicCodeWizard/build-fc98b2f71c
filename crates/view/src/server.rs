//! The page's server, on 127.0.0.1 only, and only from `iphone-mcp view` until nobody has looked for a while.
//!
//! Any website the user visits can send requests to this PC, so every request has to name our own address as its host, one that
//! a page sent has to come from our own page, and each needs a cookie. The cookie's value leaves once, for a key that works
//! once and that only the terminal gets. A cookie goes to every port of a host, so its path, which nobody knows, keeps it from
//! other programs on this PC.

use std::io::Write;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use proto::Activity;
use proto::approve::Question;

use crate::front;
use crate::http::{self, Request, answer};
use crate::input::{self, Input, Queue};
use crate::ws::{self, Got, Out, Socket};
use crate::{Buttons, Hands, Hidden, Look, Shown, Source, State, lock};

const COOKIE: &str = "iphone_mcp_view";
/// Only of a browser that was opened with `view --control`.
const CONTROL: &str = "iphone_mcp_control";
const HTML: &str = include_str!("page/index.html");
const CSS: &str = include_str!("page/page.css");
const JS: &str = include_str!("page/page.js");
const HANDS: &str = include_str!("page/hands.js");

#[derive(Clone, Debug)]
pub struct Limits {
    /// Pages that look at the same time.
    pub viewers: usize,
    /// Connections besides those.
    pub connections: usize,
    /// It ends when nobody has looked for so long.
    pub unseen: Duration,
    /// Pages that are gone for less than this were only loaded again.
    pub linger: Duration,
    /// Between two pictures.
    pub every: Duration,
    /// A key from the terminal has to be used by then.
    pub key: Duration,
    /// The same for the key of a control page.
    pub control_key: Duration,
    /// Without a sign of life from the page for so long, everything is let go of.
    pub silent: Duration,
    /// How long ago Windows saw a key, the mouse or a touch. A press counts only if that was just now.
    pub idle: fn() -> Option<Duration>,
    /// Whether the window in front belongs to one of these programs, those of the browser that holds the connection.
    pub front: fn(&[u32]) -> bool,
    /// For a request to arrive, and for a page to take what it is sent.
    pub patience: Duration,
}

impl Default for Limits {
    fn default() -> Limits {
        let s = Duration::from_secs;
        Limits { viewers: 4, connections: 16, unseen: s(600), linger: s(5), every: Duration::from_millis(80), key: s(120), control_key: s(30), silent: s(1), idle: input::idle, front: front::is_in_front, patience: s(5) }
    }
}

/// So long may one look wait for a picture, and so late may the end of a server be noticed.
const LOOK: Duration = Duration::from_millis(250);
/// A page that hears nothing for a few of these says so.
const BEAT: Duration = Duration::from_secs(1);
/// Activity shows this late at most.
const GLANCE: Duration = Duration::from_millis(100);
const MOST_KEYS: usize = 8;
/// Between two pictures while the user has control.
const QUICK: Duration = Duration::from_millis(33);
/// So long ago a press may have been seen by Windows.
const REAL: Duration = Duration::from_secs(1);
/// Bytes of a word to the agent.
const SAID: usize = 500;
/// Between two looks at whether control may go on.
const TICK: Duration = Duration::from_millis(100);

/// What all pages show now.
#[derive(Default)]
struct Now {
    /// Grows with each change.
    n: u64,
    /// Grows with each look. Whoever comes in later than the last page left must not get what was there then.
    looks: u64,
    state: State,
    client: Option<String>,
    hidden: Option<Hidden>,
    picture: Option<Shown>,
    /// For the page that has control, and for nobody else.
    yours: Option<Shown>,
    why: Option<Hidden>,
    /// Counted for itself, as they change nothing of the picture.
    asked: u64,
    questions: Vec<Question>,
}

struct Running {
    source: Arc<dyn Source>,
    buttons: Arc<dyn Buttons>,
    limits: Limits,
    at: SocketAddr,
    /// `/<id>/`
    base: String,
    cookie: String,
    /// For the buttons: in the page, and in no other.
    token: String,
    /// The second value: it opens a control page.
    keys: Mutex<Vec<(String, bool, Instant)>>,
    control: Mutex<Control>,
    /// A control page has the phone now.
    held: AtomicBool,
    now: Mutex<Now>,
    news: Condvar,
    viewers: AtomicUsize,
    connections: AtomicUsize,
    /// The last time somebody looked, or asked for a key.
    used: Mutex<Instant>,
    closing: AtomicBool,
}

/// Of the control page. A new key ends what an earlier one opened.
#[derive(Default)]
struct Control {
    cookie: String,
    /// In the page itself. None until it was fetched, which goes once: a page that is loaded again has none.
    token: Option<String>,
    fetched: bool,
}

/// One for the whole process. Listens only while the page is wanted.
pub struct View {
    source: Arc<dyn Source>,
    buttons: Arc<dyn Buttons>,
    limits: Limits,
    running: Mutex<Option<Arc<Running>>>,
}

/// 128 random bits from Windows.
fn key() -> Result<String, String> {
    use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
    let mut b = [0u8; 16];
    // SAFETY: fills the buffer it is given.
    unsafe { BCryptGenRandom(None, &mut b, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.ok().map_err(|e| format!("Windows gives no random numbers: {e}"))?;
    Ok(b.iter().map(|b| format!("{b:02x}")).collect())
}

/// Takes as long wherever they differ.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (a, b)| d | (a ^ b)) == 0
}

impl View {
    pub fn new(source: Arc<dyn Source>, buttons: Arc<dyn Buttons>, limits: Limits) -> View {
        View { source, buttons, limits, running: Mutex::new(None) }
    }

    /// The page's address, with a key that works once. Starts the server if it doesn't run.
    pub fn open(&self) -> Result<String, String> {
        self.address(false)
    }

    /// For the user's own command, which opens it in the browser and shows it to nobody: whoever has it can use the phone.
    pub fn open_control(&self) -> Result<String, String> {
        self.address(true)
    }

    fn address(&self, control: bool) -> Result<String, String> {
        let mut r = lock(&self.running);
        let one = key()?;
        if let Some(r) = r.as_ref()
            && r.admit(&one, control)
        {
            return Ok(r.address(&one));
        }
        let new = Running::start(self.source.clone(), self.buttons.clone(), self.limits.clone())?;
        new.admit(&one, control);
        let a = new.address(&one);
        *r = Some(new);
        Ok(a)
    }

    /// Ends all pages, after telling them.
    pub fn close(&self) {
        if let Some(r) = lock(&self.running).take() {
            r.close();
            let end = Instant::now() + Duration::from_secs(1);
            while r.viewers.load(SeqCst) > 0 && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    pub fn viewers(&self) -> usize {
        lock(&self.running).as_ref().map_or(0, |r| r.viewers.load(SeqCst))
    }

    pub fn is_open(&self) -> bool {
        lock(&self.running).as_ref().is_some_and(|r| !r.closing.load(SeqCst))
    }
}

impl Drop for View {
    fn drop(&mut self) {
        self.close();
    }
}

/// One of so many places, given back on drop.
struct Place<'a>(&'a AtomicUsize);

impl<'a> Place<'a> {
    fn take(of: &'a AtomicUsize, most: usize) -> Option<Place<'a>> {
        of.fetch_update(SeqCst, SeqCst, |n| (n < most).then_some(n + 1)).ok().map(|_| Place(of))
    }
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, SeqCst);
    }
}

impl Running {
    fn start(source: Arc<dyn Source>, buttons: Arc<dyn Buttons>, limits: Limits) -> Result<Arc<Running>, String> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|e| format!("no port of this PC could be opened: {e}"))?;
        let r = Arc::new(Running {
            source,
            buttons,
            limits,
            at: listener.local_addr().map_err(|e| e.to_string())?,
            base: format!("/{}/", key()?),
            cookie: key()?,
            token: key()?,
            keys: Mutex::default(),
            control: Mutex::default(),
            held: AtomicBool::new(false),
            now: Mutex::default(),
            news: Condvar::new(),
            viewers: AtomicUsize::new(0),
            connections: AtomicUsize::new(0),
            used: Mutex::new(Instant::now()),
            closing: AtomicBool::new(false),
        });
        let thread = |name: &str, f: Box<dyn FnOnce() + Send>| std::thread::Builder::new().name(name.into()).spawn(f).map(drop).map_err(|e| e.to_string());
        let (a, l) = (r.clone(), r.clone());
        thread("view", Box::new(move || a.accept(&listener)))?;
        thread("view pictures", Box::new(move || {
            // whatever breaks here, no old picture may stay on the page
            let _ = pipe::guarded(|| l.look());
            let _ = pipe::guarded(|| l.source.watched(false));
            l.close();
        }))?;
        tracing::info!("the live view is open");
        Ok(r)
    }

    /// False: it has ended.
    fn admit(&self, one: &str, control: bool) -> bool {
        let mut k = lock(&self.keys);
        if self.closing.load(SeqCst) {
            return false;
        }
        k.retain(|k| k.2 > Instant::now());
        if k.len() == MOST_KEYS {
            k.remove(0);
        }
        k.push((one.into(), control, Instant::now() + if control { self.limits.control_key } else { self.limits.key }));
        *lock(&self.used) = Instant::now();
        true
    }

    fn address(&self, one: &str) -> String {
        format!("http://{}{}open?k={one}", self.at, self.base)
    }

    fn close(&self) {
        if self.closing.swap(true, SeqCst) {
            return;
        }
        {
            let mut n = lock(&self.now);
            (n.n, n.state, n.picture, n.yours) = (n.n + 1, self.ended(), None, None);
            (n.asked, n.questions) = (n.asked + 1, Vec::new());
        }
        lock(&self.keys).clear();
        self.news.notify_all();
        // wakes `accept`
        let _ = TcpStream::connect_timeout(&self.at, Duration::from_secs(1));
        tracing::info!("the live view is closed");
    }

    fn ended(&self) -> State {
        if self.buttons.is_off() { State::Dropped } else { State::Stopped }
    }

    fn accept(self: Arc<Self>, l: &TcpListener) {
        loop {
            let s = l.accept();
            if self.closing.load(SeqCst) {
                return;
            }
            let Ok((s, from)) = s else {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            };
            if !from.ip().is_loopback() || self.connections.load(SeqCst) >= self.limits.connections {
                continue;
            }
            let me = self.clone();
            self.connections.fetch_add(1, SeqCst);
            let run = move || {
                let _one = Place(&me.connections);
                let _ = pipe::guarded(|| me.serve(s));
            };
            if std::thread::Builder::new().name("view page".into()).spawn(run).is_err() {
                self.connections.fetch_sub(1, SeqCst);
            }
        }
    }

    /// Looks at the phone while somebody looks at the page.
    fn look(&self) {
        let (mut after, mut yours, mut watched) = (0, 0, false);
        while !self.closing.load(SeqCst) {
            if self.viewers.load(SeqCst) == 0 {
                let alone = lock(&self.used).elapsed();
                if watched && alone >= self.limits.linger {
                    watched = false;
                    self.source.watched(false);
                }
                if alone >= self.limits.unseen {
                    return;
                }
                let n = lock(&self.now);
                after = 0;
                drop(self.news.wait_timeout(n, LOOK * 2));
                continue;
            }
            let t = Instant::now();
            *lock(&self.used) = t;
            if !watched {
                watched = true;
                self.source.watched(true);
            }
            // nobody but the control page gets pictures then, so nothing is waited for here
            let l = self.source.look(after, if self.held.load(SeqCst) { Duration::ZERO } else { LOOK });
            let new = l.picture.is_some();
            // after it was hidden, the same picture is news again
            after = if l.hidden.is_some() { 0 } else { l.picture.as_ref().map_or(after, |p| p.id) };
            let least = match (new, l.hidden) {
                (true, _) => self.limits.every,
                (_, Some(_)) => LOOK,
                _ => LOOK / 5,
            };
            self.publish(l);
            let quick = self.held.load(SeqCst);
            if quick {
                let y = self.source.look_yours(yours, QUICK);
                yours = if y.hidden.is_some() { 0 } else { y.picture.as_ref().map_or(yours, |p| p.id) };
                self.publish_yours(y);
            } else {
                yours = 0;
            }
            let least = if quick { QUICK } else { least };
            std::thread::sleep(least.saturating_sub(t.elapsed()));
        }
    }

    fn publish(&self, mut l: Look) {
        if l.state == State::Stopped {
            l.state = self.ended();
        }
        let mut n = lock(&self.now);
        if self.closing.load(SeqCst) {
            return;
        }
        n.looks += 1;
        if l.picture.is_some() || (n.state, n.hidden) != (l.state, l.hidden) || n.client != l.client {
            n.n += 1;
        }
        if n.questions != l.questions {
            (n.asked, n.questions) = (n.asked + 1, l.questions);
        }
        (n.state, n.client, n.hidden) = (l.state, l.client, l.hidden);
        if n.hidden.is_some() {
            n.picture = None;
        } else if l.picture.is_some() {
            n.picture = l.picture;
        }
        drop(n);
        self.news.notify_all();
    }

    fn publish_yours(&self, l: Look) {
        let mut n = lock(&self.now);
        if self.closing.load(SeqCst) || l.picture.is_none() && n.why == l.hidden {
            return;
        }
        n.n += 1;
        n.why = l.hidden;
        if l.hidden.is_some() {
            n.yours = None;
        } else if l.picture.is_some() {
            n.yours = l.picture;
        }
        drop(n);
        self.news.notify_all();
    }

    /// The token of the control page, for the first one that is fetched with its cookie.
    fn control_once(&self, r: &Request) -> String {
        let mut c = lock(&self.control);
        if c.fetched || c.cookie.is_empty() || !r.cookie(CONTROL).is_some_and(|k| same(k, &c.cookie)) {
            // loaded again: the page that had it is gone
            c.token = None;
            return String::new();
        }
        c.fetched = true;
        c.token = key().ok();
        c.token.clone().unwrap_or_default()
    }

    /// The page says it by its token, as every page of that browser has the cookie.
    fn has_control(&self, r: &Request) -> bool {
        let c = lock(&self.control);
        !c.cookie.is_empty() && r.cookie(CONTROL).is_some_and(|k| same(k, &c.cookie)) && c.token.as_deref().is_some_and(|t| r.field("x-control").is_some_and(|g| same(g, t)))
    }

    /// Why this can't be the user at this page. An agent that works the browser from inside makes no input that Windows sees, and
    /// the user's own somewhere else says nothing about this page. What this can't tell: a program that makes real input, and an
    /// agent in the very browser that the user types in.
    fn nobody_there(&self, browser: &[u32]) -> Option<&'static str> {
        if (self.limits.idle)().is_none_or(|t| t > REAL) {
            return Some("Windows saw no mouse, key or touch for this, so it was not sent.");
        }
        (!(self.limits.front)(browser)).then_some("The browser with this page is not the window in front, so it was not sent. Click the page first.")
    }

    /// The socket of a control page: while it is open and says something, the user has the phone.
    fn control(&self, s: TcpStream, r: &Request) {
        let cookie = { let c = lock(&self.control); !c.cookie.is_empty() && r.cookie(CONTROL).is_some_and(|k| same(k, &c.cookie)) };
        // unlike other requests, a browser names the origin of each of these
        if !(cookie && r.has("origin")) {
            return;
        }
        let browser = browser_of(&s);
        let Some(mut w) = ws::accept(s, r) else { return };
        let mine = |t: &[u8]| lock(&self.control).token.as_deref().is_some_and(|k| same(k, &String::from_utf8_lossy(t)));
        match w.next(self.limits.patience) {
            Ok(Got::Text(t)) if mine(&t) => {}
            _ => return,
        }
        let which = match self.which(&mut w) {
            Ok(id) => id,
            Err(()) => return,
        };
        // the click on the button, or on the iPhone's name
        if let Some(why) = self.nobody_there(&browser) {
            let out = w.out();
            drop(w);
            out.end(&serde_json::json!({ "over": why }));
            return;
        }
        if self.held.swap(true, SeqCst) {
            let out = w.out();
            drop(w);
            out.end(&serde_json::json!({ "over": "Another page has control already." }));
            return;
        }
        let out = w.out();
        let why = self.hold(w, which.as_deref(), &browser);
        self.held.store(false, SeqCst);
        lock(&self.now).yours = None;
        if let Some(why) = why {
            out.end(&serde_json::json!({ "over": why }));
        }
    }

    /// Which phone, asked before anything is paused. None: there is no choice. Err: the page is gone.
    fn which(&self, w: &mut Socket) -> Result<Option<String>, ()> {
        let all = self.source.phones();
        if all.len() < 2 {
            return Ok(all.into_iter().next().map(|p| p.0));
        }
        // only the names go to the page
        let names: Vec<&str> = all.iter().map(|p| p.1.as_str()).collect();
        w.out().say(&serde_json::json!({ "choose": names })).map_err(drop)?;
        let mut heard = Instant::now();
        while heard.elapsed() < self.limits.silent && !self.closing.load(SeqCst) {
            match w.next(TICK) {
                Ok(Got::Text(t)) => {
                    let n = std::str::from_utf8(&t).ok().and_then(|t| t.strip_prefix("phone ")).and_then(|n| n.parse::<usize>().ok());
                    return n.and_then(|n| all.into_iter().nth(n)).map(|p| Some(p.0)).ok_or(());
                }
                Ok(Got::Binary(_)) => heard = Instant::now(),
                Ok(Got::Nothing) => {}
                Err(_) => return Err(()),
            }
        }
        Err(())
    }

    /// None: the page itself ended it, or is gone.
    fn hold(&self, w: Socket, which: Option<&str>, browser: &[u32]) -> Option<String> {
        if let Err(e) = self.buttons.pause_for_user() {
            return Some(e);
        }
        let mut hands: Box<dyn Hands> = match self.source.take(which) {
            Ok(h) => h,
            Err(e) => return Some(e),
        };
        let out = w.out();
        out.say(&serde_json::json!({ "yours": true })).ok()?;
        self.news.notify_all();
        let (q, let_go) = (Queue::new(), hands.letting_go());
        std::thread::scope(|s| {
            // on its own, as the hands may be busy when the page falls silent
            s.spawn(|| self.hear(w, &q, &*let_go, browser));
            let r = self.work(&q, &mut *hands, &out);
            q.end();
            r
        })
    }

    /// Until the page says that it is over, or says nothing.
    fn hear(&self, mut w: Socket, q: &Queue, let_go: &dyn Fn(), browser: &[u32]) {
        let (mut down, mut told) = (0, None::<Instant>);
        // fingers on the page now, and those that nobody was there for: these count for nothing until they are lifted
        let (mut fingers, mut barred) = (0, 0);
        while !q.gone() {
            match w.next(TICK) {
                Ok(Got::Text(t)) if t == b"back" => break,
                Ok(Got::Text(_)) => q.heard(),
                Ok(Got::Binary(b)) => {
                    q.heard();
                    let Some(mut i) = Input::read(&b) else { continue };
                    let begins = match &i {
                        Input::Buttons { down: d, .. } => *d & !std::mem::replace(&mut down, *d) != 0,
                        Input::Keys { key, .. } => *key != 0,
                        Input::Fingers { at, .. } => input::down(at) & !fingers != 0,
                        Input::Touch(on) => *on,
                        Input::Wheel { .. } | Input::Text(_) | Input::Do(_) => true,
                        Input::To(_) | Input::LetGo => false,
                    };
                    if i == Input::LetGo {
                        (down, fingers, barred) = (0, 0, 0);
                        let_go();
                    }
                    let nobody = if begins { self.nobody_there(browser) } else { None };
                    if let Input::Fingers { at, moved } = &mut i {
                        let now = input::down(at);
                        barred = barred & now | if nobody.is_some() { now & !fingers } else { 0 };
                        *moved = now == std::mem::replace(&mut fingers, now);
                        at.iter_mut().enumerate().filter(|(n, _)| barred >> n & 1 == 1).for_each(|(_, f)| *f = None);
                    }
                    if let Some(why) = nobody {
                        if told.is_none_or(|t| t.elapsed() > BEAT * 2) {
                            told = Some(Instant::now());
                            let _ = w.out().say(&serde_json::json!({ "note": why }));
                        }
                        continue;
                    }
                    if !q.push(i) {
                        break;
                    }
                }
                Ok(Got::Nothing) if q.silent_for() >= self.limits.silent => break,
                Ok(Got::Nothing) => {}
                Err(_) => break,
            }
        }
        let_go();
        q.end();
    }

    fn work(&self, q: &Queue, hands: &mut dyn Hands, out: &Out) -> Option<String> {
        let (mut beat, mut more, mut touch) = (Instant::now(), false, None);
        loop {
            let i = q.next(if more { Duration::from_millis(2) } else { TICK });
            if q.gone() {
                return (q.silent_for() >= self.limits.silent).then(|| "Nothing was heard from this page for a moment, so everything was let go of.".into());
            }
            if self.closing.load(SeqCst) {
                return Some("The background process ends.".into());
            }
            if i.is_some() || more {
                match hands.act(i) {
                    Ok(m) => more = m,
                    Err(e) => return Some(e),
                }
                if let Some(n) = hands.note() {
                    let _ = out.say(&serde_json::json!({ "note": n }));
                }
            }
            if beat.elapsed() >= TICK / 2 {
                beat = Instant::now();
                if touch != hands.touch() {
                    touch = hands.touch();
                    let _ = out.say(&serde_json::json!({ "touch": touch }));
                }
                if let Err(e) = hands.beat() {
                    return Some(e);
                }
            }
        }
    }

    fn serve(&self, mut s: TcpStream) -> std::io::Result<()> {
        s.set_write_timeout(Some(self.limits.patience))?;
        s.set_nodelay(true)?;
        let Some(r) = http::read(&mut s, self.limits.patience) else { return Ok(()) };
        if r.path.strip_prefix(&self.base) == Some("hands") && self.from_here(&r) && ws::wanted(&r) {
            self.control(s, &r);
            return Ok(());
        }
        let r = self.route(&r, &mut s);
        // what is still unread would turn the close into a reset, and the answer would be lost
        let _ = s.shutdown(std::net::Shutdown::Write);
        r
    }

    /// Sent by our own page, or typed or opened by the user. A browser says so itself, and no page can change it.
    fn from_here(&self, r: &Request) -> bool {
        let ours = format!("http://{}", self.at);
        r.field("host").is_some_and(|h| h == self.at.to_string())
            && (!r.has("origin") || r.field("origin") == Some(ours.as_str()))
            && (!r.has("sec-fetch-site") || matches!(r.field("sec-fetch-site"), Some("same-origin" | "none")))
    }

    fn route(&self, r: &Request, s: &mut TcpStream) -> std::io::Result<()> {
        const TEXT: &str = "text/plain; charset=utf-8";
        let no = |s: &mut TcpStream| answer(s, "403 Forbidden", TEXT, b"This page opens with `iphone-mcp view` in a terminal.", "");
        // the same words for everything that is wrong
        let Some(what) = r.path.strip_prefix(&self.base).filter(|_| self.from_here(r)) else { return no(s) };
        if (r.method.as_str(), what) == ("GET", "open") {
            let given = r.query.strip_prefix("k=").unwrap_or_default();
            let known = {
                let mut k = lock(&self.keys);
                k.retain(|k| k.2 > Instant::now());
                k.iter().position(|k| same(&k.0, given)).map(|i| k.remove(i).1)
            };
            let Some(control) = known else { return no(s) };
            let mut second = String::new();
            if control {
                let Ok(c) = key() else { return no(s) };
                second = format!("Set-Cookie: {CONTROL}={c}; Path={}; HttpOnly; SameSite=Strict\r\n", self.base);
                *lock(&self.control) = Control { cookie: c, ..Control::default() };
            }
            let to = if control { "control" } else { "" };
            let more = format!("Location: {}{to}\r\nSet-Cookie: {COOKIE}={}; Path={}; HttpOnly; SameSite=Strict\r\n{second}", self.base, self.cookie, self.base);
            return answer(s, "303 See Other", TEXT, b"", &more);
        }
        if !r.cookie(COOKIE).is_some_and(|c| same(c, &self.cookie)) {
            return no(s);
        }
        match (r.method.as_str(), what) {
            ("GET", "" | "control") => {
                let control = if what.is_empty() { String::new() } else { self.control_once(r) };
                answer(s, "200 OK", "text/html; charset=utf-8", HTML.replace("{token}", &self.token).replace("{control}", &control).as_bytes(), "")
            }
            ("GET", "page.css") => answer(s, "200 OK", "text/css; charset=utf-8", CSS.as_bytes(), ""),
            ("GET", "hands.js") => answer(s, "200 OK", "text/javascript; charset=utf-8", HANDS.as_bytes(), ""),
            ("GET", "page.js") => answer(s, "200 OK", "text/javascript; charset=utf-8", JS.as_bytes(), ""),
            ("GET", "stream") => match Place::take(&self.viewers, self.limits.viewers) {
                Some(_place) => {
                    self.news.notify_all();
                    let since = Instant::now();
                    let r = self.stream(s, self.has_control(r));
                    // a page that was closed ends the same way, but so does one that stopped for no reason anybody saw
                    if let Err(e) = &r {
                        tracing::info!("a page's stream ended after {:?}: {e}", since.elapsed());
                    }
                    r
                }
                None => answer(s, "503 Service Unavailable", TEXT, b"The page is open in too many places already.", ""),
            },
            // Only the page that the user opened to control the phone: an agent can open the other one. And only while somebody
            // is at the PC, as an agent that drives the browser must not speak as the user
            ("POST", "say") => {
                if !r.has("origin") || !self.has_control(r) {
                    return no(s);
                }
                let text = r.field("x-say").and_then(http::plain).map(|t| t.trim().to_owned());
                let bad = match &text {
                    None => Some("It could not be read."),
                    Some(t) if t.is_empty() => Some("Nothing was written."),
                    Some(t) if t.len() > SAID => Some("It is too long: at most 500 bytes."),
                    Some(t) if t.chars().any(char::is_control) => Some("Only one line of plain text."),
                    _ => self.nobody_there(&browser_of(s)),
                };
                let done = bad.map_or_else(|| self.buttons.say(&text.unwrap_or_default()), |e| Err(e.into()));
                match done {
                    Ok(id) => answer(s, "200 OK", TEXT, id.to_string().as_bytes(), ""),
                    Err(e) => answer(s, "400 Bad Request", TEXT, e.as_bytes(), ""),
                }
            }
            ("GET", "said") => {
                if !self.has_control(r) {
                    return no(s);
                }
                let got = r.query.strip_prefix("id=").and_then(|n| n.parse().ok()).and_then(|n| self.buttons.said(n));
                let word = match got {
                    Some(true) => "received",
                    Some(false) => "waiting",
                    None => "unknown",
                };
                answer(s, "200 OK", TEXT, word.as_bytes(), "")
            }
            ("POST", "pause" | "drop") => {
                if !r.has("origin") || !r.field("x-token").is_some_and(|t| same(t, &self.token)) {
                    return no(s);
                }
                tracing::info!("the live view: {what}");
                let done = match what {
                    "pause" => self.buttons.pause(),
                    _ => self.buttons.drop_phone(),
                };
                match done {
                    Ok(()) => answer(s, "204 No Content", TEXT, b"", ""),
                    Err(e) => answer(s, "500 Internal Server Error", TEXT, e.as_bytes(), ""),
                }
            }
            _ => answer(s, "404 Not Found", TEXT, b"", ""),
        }
    }

    /// Parts of one kind each: a letter, the length as four bytes, and that many bytes. In the order in which things happened, so
    /// that a page can't show a picture after it was told to hide it. One that reads slowly gets fewer pictures, not older ones.
    fn stream(&self, s: &mut TcpStream, control: bool) -> std::io::Result<()> {
        // it holds a place of its own from here on
        self.connections.fetch_sub(1, SeqCst);
        let _back = Back(&self.connections);
        http::head(s, "200 OK", "application/octet-stream", None, "")?;
        let log = self.source.activity();
        let mut asked = 0;
        let (mut told, mut shown, mut lines, mut beat) = (None, 0, 0, Instant::now());
        // one look may have begun before this page came
        let first = lock(&self.now).looks + 2;
        loop {
            let (state, questions, picture, end) = {
                let n = lock(&self.now);
                let end = self.closing.load(SeqCst);
                let known = end || n.looks >= first;
                let (picture, hidden) = if control && n.state == State::Yours { (&n.yours, n.why) } else { (&n.picture, n.hidden) };
                if picture.is_none() {
                    // the same one is news when it may be shown again
                    shown = 0;
                }
                let state = (known && told != Some(n.n)).then(|| {
                    told = Some(n.n);
                    serde_json::json!({ "state": n.state, "client": n.client, "hidden": hidden, "picture": picture.is_some() })
                });
                let questions = (known && asked != n.asked).then(|| {
                    asked = n.asked;
                    n.questions.clone()
                });
                (state, questions, picture.clone().filter(|p| known && p.id != shown), end)
            };
            if let Some(j) = state {
                part(s, b'S', &[j.to_string().as_bytes()])?;
                beat = Instant::now();
            }
            if let Some(q) = questions {
                part(s, b'Q', &[&serde_json::to_vec(&q)?])?;
            }
            if end {
                return Ok(());
            }
            if let Some(p) = picture {
                shown = p.id;
                part(s, b'P', &[&p.width.to_be_bytes(), &p.height.to_be_bytes(), &p.jpeg])?;
            }
            let (new, next): (Vec<Activity>, u64) = log.since(lines);
            lines = next;
            if !new.is_empty() {
                part(s, b'A', &[&serde_json::to_vec(&new)?])?;
            }
            if beat.elapsed() >= BEAT {
                beat = Instant::now();
                part(s, b'B', &[])?;
            }
            let n = lock(&self.now);
            if told.is_some_and(|t| t != n.n || asked != n.asked) || self.closing.load(SeqCst) {
                continue;
            }
            drop(self.news.wait_timeout(n, GLANCE));
        }
    }
}

fn browser_of(s: &TcpStream) -> Vec<u32> {
    match (s.peer_addr(), s.local_addr()) {
        (Ok(theirs), Ok(ours)) => front::browser(theirs, ours),
        _ => Vec::new(),
    }
}

struct Back<'a>(&'a AtomicUsize);

impl Drop for Back<'_> {
    fn drop(&mut self) {
        self.0.fetch_add(1, SeqCst);
    }
}

fn part(s: &mut TcpStream, kind: u8, body: &[&[u8]]) -> std::io::Result<()> {
    let n: usize = body.iter().map(|b| b.len()).sum();
    let mut out = Vec::with_capacity(5 + n);
    out.push(kind);
    out.extend_from_slice(&(n as u32).to_be_bytes());
    body.iter().for_each(|b| out.extend_from_slice(b));
    s.write_all(&out)
}
