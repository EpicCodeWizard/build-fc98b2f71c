//! Listening, control connections and sessions.
//!
//! One thread per network adapter advertises and accepts there, one per connection answers the
//! phone, and a session adds one each for its clock, its sound and its video. All ports are ones
//! Windows picks, bound to the adapter's own address. Everything ends with [`Shared::stop`].

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::*};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use plist::{Dictionary, Value};
use winbase::qpc::qpc;

use crate::audio::{self, Sound};
use crate::ifaces::{self, Iface};
use crate::protocol::fairplay::{EIV_LEN, PlayFair};
use crate::protocol::info::{Display, Identity, VERSION};
use crate::protocol::pairing::{self, PairVerify};
use crate::protocol::plistv::{self, dict, uint};
use crate::protocol::rtsp::{self, Request, Response};
use crate::protocol::{keys, pin, timing};
use crate::store::{Known, Saved};
use crate::stream::{Hub, Live, Mirror};
use crate::windns::{self, Registration};
use crate::{Phone, store};

const BPLIST: &str = "application/x-apple-binary-plist";
const POLL: Duration = Duration::from_millis(100);
const RESCAN: Duration = Duration::from_secs(3);
/// The phone asks for something every 1 to 3 s while it mirrors.
const FEEDBACK: Duration = Duration::from_secs(30);
/// Connections that never get to a session.
const STRANGER: Duration = Duration::from_secs(30);
const CONNECTIONS: usize = 12;
/// With those that were told to end and haven't yet.
const THREADS: usize = 24;
/// From one address, so that a neighbour can't keep the phone out.
const CONNECTIONS_EACH: usize = 6;
/// For a peer that doesn't read its answers.
const WRITE: Duration = Duration::from_secs(5);
/// How long a PIN is good for.
const PIN: Duration = Duration::from_secs(180);
/// Wrong PINs before a pause, which doubles from then on.
const TRIES: u32 = 3;
/// Pairings begun with one PIN. Each costs this PC some big arithmetic; a phone needs one or two.
const CHALLENGES: u32 = 8;
const PAUSE: Duration = Duration::from_secs(60);
/// Mirroring that ends this soon after the display went off: the phone locked.
const LOCKING: Duration = Duration::from_secs(15);
/// Video streams within one session. A phone needs one, and another after a pause.
const STREAMS: usize = 1000;
/// The box offered until the phone's own size is known: the longest iPhone screen so far.
const LONGEST: u32 = 2868;

#[derive(Clone, Debug, PartialEq)]
pub enum Ended {
    Stopped,
    Locked,
    Lost(String),
}

pub struct Session {
    conn: u64,
    done: Arc<AtomicBool>,
    pub phone: Phone,
    pub live: Arc<Live>,
}

/// Who may connect, and who is connected.
pub struct Gate {
    pub saved: Saved,
    /// What is listened on, one address per adapter.
    pub networks: Vec<SocketAddr>,
    /// Why nothing, or not everything, is listened on.
    pub trouble: Option<String>,
    /// Until when a phone we don't know may come in.
    pub open_until: Option<Instant>,
    /// When the last session ended, or a phone was asked for.
    pub idle_since: Instant,
    pin: Option<(String, Instant)>,
    /// Pairings begun with it.
    begun: u32,
    wrong: u32,
    paused_until: Option<Instant>,
    pub session: Option<Session>,
    pub ended: Option<Ended>,
}

impl Gate {
    pub fn new(saved: Saved) -> Gate {
        Gate { saved, networks: Vec::new(), trouble: None, open_until: None, idle_since: Instant::now(), pin: None, begun: 0, wrong: 0, paused_until: None, session: None, ended: None }
    }

    pub fn open(&self, now: Instant) -> bool {
        self.open_until.is_some_and(|t| now < t)
    }

    /// The PIN on display.
    pub fn pin(&self, now: Instant) -> Option<&str> {
        self.pin.as_ref().filter(|(_, until)| now < *until).map(|(p, _)| p.as_str())
    }

    /// A phone asks for a PIN. One that is already on display stays.
    fn show_pin(&mut self, now: Instant) -> bool {
        if !self.open(now) || self.session.is_some() || self.paused_until.is_some_and(|t| now < t) {
            return false;
        }
        if self.pin(now).is_none() {
            self.pin = Some((pin::new_pin(), now + PIN));
            self.begun = 0;
        }
        true
    }

    /// A pairing begins. Too many take the PIN away and count as a wrong one.
    fn begin(&mut self, now: Instant) -> bool {
        self.begun += 1;
        if self.begun > CHALLENGES {
            self.wrong_pin(now);
        }
        self.begun <= CHALLENGES
    }

    fn wrong_pin(&mut self, now: Instant) {
        self.pin = None;
        self.wrong += 1;
        if self.wrong >= TRIES {
            self.paused_until = Some(now + PAUSE * (1 << (self.wrong - TRIES).min(6)));
        }
    }

    fn paired(&mut self, key: [u8; 32]) {
        (self.pin, self.wrong, self.paused_until, self.open_until) = (None, 0, None, None);
        self.saved.phone = Some(Known { key: Some(key), phone: Phone::default() });
    }

    /// Whether this phone may start a session. Without a PIN all there is to tell phones apart
    /// is the id they claim.
    fn admits(&self, pin: bool, proven: Option<&[u8; 32]>, id: &str, now: Instant) -> bool {
        let known = self.saved.phone.as_ref();
        if pin {
            return proven.is_some() && known.and_then(|k| k.key.as_ref()) == proven;
        }
        self.open(now) || (!id.is_empty() && known.is_some_and(|k| k.phone.id == id))
    }
}

pub struct Shared {
    pub cfg: crate::Config,
    pub id: Identity,
    signing: pairing::Identity,
    pub gate: Mutex<Gate>,
    pub changed: Condvar,
    pub stop: AtomicBool,
    pub hub: Hub,
    pub sound: Sound,
    connections: Mutex<Vec<Held>>,
    threads: AtomicUsize,
    next: AtomicU64,
    file: Option<std::path::PathBuf>,
}

fn unpoison<T>(r: Result<T, std::sync::PoisonError<T>>) -> T {
    r.unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    pub fn new(cfg: crate::Config, saved: Saved, file: Option<std::path::PathBuf>) -> Shared {
        let signing = pairing::Identity::from_seed(saved.seed);
        let u = crate::protocol::info::hex(&keys::sha512_16(&[b"pi", &saved.mac]));
        let id = Identity {
            name: crate::protocol::info::clean_name(&cfg.name),
            mac: saved.mac,
            pk: signing.public(),
            pi: format!("{}-{}-{}-{}-{}", &u[..8], &u[8..12], &u[12..16], &u[16..20], &u[20..]),
            pin: cfg.pin,
        };
        Shared {
            cfg,
            id,
            signing,
            gate: Mutex::new(Gate::new(saved)),
            changed: Condvar::new(),
            stop: AtomicBool::new(false),
            hub: Hub::default(),
            sound: Sound::default(),
            connections: Mutex::default(),
            threads: AtomicUsize::new(0),
            next: AtomicU64::new(1),
            file,
        }
    }

    pub fn gate(&self) -> MutexGuard<'_, Gate> {
        unpoison(self.gate.lock())
    }

    fn stopping(&self) -> bool {
        self.stop.load(Relaxed)
    }

    pub fn save(&self, s: &Saved) {
        if let Some(p) = &self.file
            && let Err(e) = store::save(p, s)
        {
            tracing::warn!("wireless: the phone has to pair again next time: {e}");
        }
    }

    /// A square box, so that the phone sends its native size whichever way it is turned.
    fn display(&self) -> Display {
        let known = self.gate().saved.phone.as_ref().and_then(|k| k.phone.screen);
        let side = self.cfg.screen.or(known).map_or(LONGEST, |(w, h)| w.max(h));
        Display { width: side, height: side, fps: self.cfg.fps }
    }

    /// Ends the running session, whoever has it.
    pub fn hang_up(&self) {
        if let Some(s) = &self.gate().session {
            s.done.store(true, SeqCst);
        }
    }

    /// Runs until `stop`: keeps one listener per usable adapter.
    pub fn run(self: Arc<Shared>) {
        let mut on: HashMap<Ipv4Addr, (Arc<AtomicBool>, JoinHandle<()>)> = HashMap::new();
        while !self.stopping() {
            let (want, trouble) = self.networks();
            on.retain(|ip, (over, t)| {
                let keep = want.iter().any(|w| w.ip == *ip) && !t.is_finished();
                if !keep {
                    over.store(true, SeqCst);
                }
                keep
            });
            for i in want {
                let ip = i.ip;
                on.entry(ip).or_insert_with(|| {
                    let (sh, over) = (self.clone(), Arc::new(AtomicBool::new(false)));
                    let o = over.clone();
                    let t = std::thread::Builder::new().name("airplay-net".into()).spawn(move || sh.listen(&i, &o));
                    (over, t.expect("a thread"))
                });
            }
            let mut g = self.gate();
            let idle = g.idle_since.elapsed();
            if g.session.is_none() && idle >= self.cfg.idle {
                // under the lock, so that no session begins in between
                tracing::info!("wireless: closed, as nobody mirrors");
                self.stop.store(true, SeqCst);
                break;
            }
            // what a listener found out stays until one works
            if trouble.is_some() || !g.networks.is_empty() {
                g.trouble = trouble;
            }
            // woken by `stop`
            let _ = self.changed.wait_timeout_while(g, RESCAN.min(self.cfg.idle.saturating_sub(idle)).max(POLL), |_| !self.stopping());
        }
        for (_, (over, t)) in on {
            over.store(true, SeqCst);
            let _ = t.join();
        }
    }

    fn networks(&self) -> (Vec<Iface>, Option<String>) {
        if self.cfg.loopback {
            return (vec![Iface::loopback()], None);
        }
        let all = ifaces::choose(&ifaces::list());
        let (want, public): (Vec<_>, Vec<_>) = all.into_iter().partition(|i| !i.public || self.cfg.public_networks);
        let trouble = match (want.is_empty(), public.first()) {
            (true, Some(p)) => Some(format!("Windows doesn't treat the network \"{}\" as private, so the iPhone can't reach this PC. If it is your own network, set it to Private in Settings > Network & internet.", p.friendly)),
            (true, None) => Some("This PC is not on a network that an iPhone can join. Connect it to the same Wi-Fi as the iPhone.".into()),
            _ => None,
        };
        (want, trouble)
    }

    fn listen(self: Arc<Shared>, i: &Iface, over: &AtomicBool) {
        let l = match TcpListener::bind((i.ip, 0)).and_then(|l| l.set_nonblocking(true).map(|_| l)) {
            Ok(l) => l,
            Err(e) => return tracing::warn!("wireless: can't listen on {}: {e}", i.friendly),
        };
        let Ok(at) = l.local_addr() else { return };
        let _names = match self.advertise(i, at.port()) {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("wireless: can't be found through {}: {e}", i.friendly);
                self.gate().trouble = Some("Windows did not announce this PC on the network, so the iPhone doesn't list it.".into());
                // ends, and is tried again on the next scan
                return;
            }
        };
        self.gate().networks.push(at);
        self.changed.notify_all();
        let mut running: Vec<JoinHandle<()>> = Vec::new();
        while !self.stopping() && !over.load(Relaxed) {
            match l.accept() {
                Ok((sock, peer)) => {
                    running.retain(|t| !t.is_finished());
                    let IpAddr::V4(ip) = peer.ip() else { continue };
                    let Some((place, done)) = i.holds(ip).then(|| Place::take(&self, peer.ip())).flatten() else { continue }; // closes it
                    let t = std::thread::Builder::new().name("airplay-rtsp".into()).spawn(move || Conn::new(&place, done, sock, peer).run());
                    running.extend(t);
                }
                Err(_) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
        self.gate().networks.retain(|a| *a != at);
        // connections notice that the adapter is gone by themselves
        if self.stopping() {
            running.into_iter().for_each(|t| drop(t.join()));
        }
    }

    fn advertise(&self, i: &Iface, port: u16) -> Result<Vec<Registration>, String> {
        if self.cfg.loopback {
            return Ok(Vec::new());
        }
        // Windows answers for no other host name than the PC's own
        let host = windns::machine_host().ok_or("this PC has no name")?;
        let one = |name: &str, kind, txt: &[(String, String)]| Registration::register(name, kind, &host, i.ip, port, txt, i.index);
        Ok(vec![one(&self.id.name, "_airplay._tcp", &self.id.airplay_txt())?, one(&self.id.raop_name(), "_raop._tcp", &self.id.raop_txt())?])
    }
}

/// One of the connections there may be at a time.
struct Held {
    number: u64,
    ip: IpAddr,
    /// Ends it.
    done: Arc<AtomicBool>,
    session: bool,
}

/// Its place, until this is dropped.
struct Place(Arc<Shared>, u64);

impl Place {
    /// When all are taken, the oldest that is no session makes room: a phone needs a second or two for what it does
    /// before that, and strangers could hold every place.
    fn take(sh: &Arc<Shared>, ip: IpAddr) -> Option<(Place, Arc<AtomicBool>)> {
        let mut all = unpoison(sh.connections.lock());
        if all.iter().filter(|h| h.ip == ip).count() >= CONNECTIONS_EACH || sh.threads.load(SeqCst) >= THREADS {
            return None;
        }
        if all.len() >= CONNECTIONS {
            let i = all.iter().position(|h| !h.session)?;
            all.remove(i).done.store(true, SeqCst);
        }
        let (number, done) = (sh.next.fetch_add(1, Relaxed), Arc::<AtomicBool>::default());
        all.push(Held { number, ip, done: done.clone(), session: false });
        sh.threads.fetch_add(1, SeqCst);
        Some((Place(sh.clone(), number), done))
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        unpoison(self.0.connections.lock()).retain(|h| h.number != self.1);
        self.0.threads.fetch_sub(1, SeqCst);
    }
}

struct Conn {
    sh: Arc<Shared>,
    sock: TcpStream,
    peer: SocketAddr,
    number: u64,
    fairplay: PlayFair,
    setup: pin::Setup,
    verify: PairVerify,
    key: Option<[u8; 16]>,
    eiv: [u8; EIV_LEN],
    done: Arc<AtomicBool>,
    live: Arc<Live>,
    /// This connection holds the session.
    session: bool,
    timing: Option<u16>,
    video: Option<(Arc<AtomicBool>, JoinHandle<()>)>,
    /// Ids of the video streams so far. One that came again would have the same keystream, and what was sent before
    /// could be sent once more by anybody who heard it.
    streams: Vec<u64>,
    sound: Option<(Arc<AtomicBool>, JoinHandle<()>)>,
    clock: Option<JoinHandle<()>>,
    /// A FLUSH's sequence number plus one, for the sound thread.
    flush: Arc<AtomicU32>,
    volume: f32,
}

impl Conn {
    fn new(place: &Place, done: Arc<AtomicBool>, sock: TcpStream, peer: SocketAddr) -> Conn {
        Conn {
            sh: place.0.clone(),
            sock,
            peer,
            number: place.1,
            fairplay: PlayFair::default(),
            setup: pin::Setup::default(),
            verify: PairVerify::default(),
            key: None,
            eiv: [0; EIV_LEN],
            done,
            live: Arc::default(),
            session: false,
            timing: None,
            video: None,
            streams: Vec::new(),
            sound: None,
            clock: None,
            flush: Arc::default(),
            volume: 0.0,
        }
    }

    fn ip(&self) -> IpAddr {
        self.sock.local_addr().map_or(Ipv4Addr::LOCALHOST.into(), |a| a.ip())
    }

    fn run(mut self) {
        // accepted sockets inherit non-blocking mode on Windows
        let ready = self.sock.set_nonblocking(false).and(self.sock.set_nodelay(true)).and(self.sock.set_read_timeout(Some(POLL))).and(self.sock.set_write_timeout(Some(WRITE)));
        let Ok(mut sock) = ready.and_then(|_| self.sock.try_clone()) else { return };
        let mut buf = Vec::new();
        let mut last = Instant::now();
        let mut lost = None;
        loop {
            let (sh, done, session) = (self.sh.clone(), self.done.clone(), self.session);
            let mut silent = false;
            let r = rtsp::read_request(&mut sock, &mut buf, &mut || {
                silent = last.elapsed() > if session { FEEDBACK } else { STRANGER };
                silent || sh.stopping() || done.load(Relaxed)
            });
            match r {
                // the other side may have been told to stop in the meantime
                Ok(Some(_)) if self.done.load(Relaxed) => break,
                Ok(Some(req)) => {
                    last = Instant::now();
                    self.live.alive();
                    let a = self.answer(&req);
                    tracing::debug!("wireless: {} {} -> {}", req.method, req.path(), a.status);
                    if rtsp::write_response(&mut sock, &req, &a, VERSION).is_err() || a.close {
                        break;
                    }
                }
                Ok(None) => {
                    if silent {
                        lost = Some("The iPhone stopped answering.");
                    } else if !self.done.load(Relaxed) && !sh.stopping() {
                        lost = Some("The iPhone closed the connection.");
                    }
                    break;
                }
                Err(_) => {
                    lost = Some("The Wi-Fi connection to the iPhone dropped.");
                    break;
                }
            }
        }
        self.end(lost.map(|l| Ended::Lost(l.into())));
    }

    /// Ends this connection's session, if it has one. `why`: unless a reason is known already.
    fn end(&mut self, why: Option<Ended>) {
        self.done.store(true, SeqCst);
        for t in [self.video.take(), self.sound.take()].into_iter().flatten().map(|(_, t)| t).chain(self.clock.take()) {
            let _ = t.join();
        }
        let mut g = self.sh.gate();
        if g.session.as_ref().is_some_and(|s| s.conn == self.number) {
            if let (Some(k), Some(s)) = (&mut g.saved.phone, size(&self.live.screen))
                && k.phone.screen.replace(s) != Some(s)
            {
                let saved = g.saved.clone();
                self.sh.save(&saved);
            }
            g.session = None;
            g.idle_since = Instant::now();
            if g.ended.is_none() {
                g.ended = Some(why.unwrap_or(Ended::Stopped));
            }
        }
        drop(g);
        self.sh.changed.notify_all();
    }

    fn answer(&mut self, req: &Request) -> Response {
        let bad = || Response::error(400, "Bad Request");
        let bytes = |b| Response::ok().with_body("application/octet-stream", b);
        let path = req.path();
        // what a phone may ask before we know who it is
        match (req.method.as_str(), path) {
            ("OPTIONS", _) => return Response::ok().header("Public", "SETUP, RECORD, PAUSE, FLUSH, TEARDOWN, OPTIONS, GET_PARAMETER, SET_PARAMETER, POST, GET"),
            ("GET", "/info") => {
                let b = self.sh.id.info(&self.sh.display(), &req.uri, &req.body, req.header("CSeq").is_some());
                return Response::ok().with_body(BPLIST, b);
            }
            ("POST", "/pair-setup") => return pairing::pair_setup(&self.sh.signing, &req.body).map_or_else(|_| bad(), bytes),
            ("POST", "/pair-pin-start") => {
                let shown = self.sh.cfg.pin && self.sh.gate().show_pin(Instant::now());
                self.sh.changed.notify_all();
                return if shown { Response::ok() } else { busy() };
            }
            ("POST", "/pair-setup-pin") => return self.pair(req),
            ("POST", "/pair-verify") => return self.verify(req),
            ("POST", "/fp-setup") => {
                return match self.fairplay.setup(&req.body) {
                    Ok(b) => bytes(b),
                    Err(e) => {
                        tracing::warn!("wireless: {e}");
                        bad()
                    }
                };
            }
            ("SETUP", _) => return self.setup(req),
            _ => {}
        }
        if !self.session {
            return Response::error(401, "Unauthorized");
        }
        match (req.method.as_str(), path) {
            ("RECORD", _) => Response::ok().header("Audio-Latency", "0").header("Audio-Jack-Status", "connected; type=analog"),
            ("GET_PARAMETER", _) if req.body.starts_with(b"volume") => Response::ok().with_body("text/parameters", format!("volume: {:9.6}\r\n", self.volume).into_bytes()),
            ("SET_PARAMETER", _) => {
                let v = std::str::from_utf8(&req.body).ok().and_then(|b| b.trim().strip_prefix("volume:")?.trim().parse::<f32>().ok());
                self.volume = v.filter(|v| v.is_finite()).unwrap_or(self.volume);
                Response::ok()
            }
            ("FLUSH", _) => {
                if let Some(n) = req.header("RTP-Info").and_then(audio::flush_seq) {
                    self.flush.store(n as u32 + 1, SeqCst);
                }
                Response::ok()
            }
            ("TEARDOWN", _) => self.teardown(req),
            // feedback, audio mode, commands, metadata
            _ => Response::ok(),
        }
    }

    fn pair(&mut self, req: &Request) -> Response {
        let refused = || Response::error(470, "Client Authentication Failure");
        let Ok(d) = plistv::parse_dict(&req.body) else { return refused() };
        let mut g = self.sh.gate();
        let now = Instant::now();
        let shown = g.pin(now).map(str::to_owned);
        if shown.is_some() && d.contains_key("method") && !g.begin(now) {
            drop(g);
            self.sh.changed.notify_all();
            return refused();
        }
        let r = self.setup.handle(&d, shown.as_deref(), &self.sh.id.pk);
        let a = match r {
            Ok(pin::Answer::Go(a)) => a,
            Ok(pin::Answer::Paired(a, key)) => {
                // the PIN is used up: a second phone that also knew it is too late
                if g.pin(now).is_none() {
                    return refused();
                }
                g.paired(key);
                let saved = g.saved.clone();
                self.sh.save(&saved);
                tracing::info!("wireless: paired with an iPhone");
                a
            }
            Err(e) => {
                if e == pin::Refused::WrongPin && shown.is_some() {
                    tracing::warn!("wireless: a wrong PIN was typed on the iPhone");
                    g.wrong_pin(now);
                }
                drop(g);
                self.sh.changed.notify_all();
                return refused();
            }
        };
        drop(g);
        self.sh.changed.notify_all();
        Response::ok().with_body(BPLIST, plistv::dict_binary(a))
    }

    fn verify(&mut self, req: &Request) -> Response {
        if self.session {
            // what was proven at its start holds the session, and a new beginning would clear that
            return Response::error(401, "Unauthorized");
        }
        let b = &req.body;
        if self.sh.cfg.pin && b.first() == Some(&1) && b.len() == 68 {
            let known = self.sh.gate().saved.phone.as_ref().and_then(|k| k.key);
            if known.as_ref().map(|k| &k[..]) != Some(&b[36..68]) {
                // an empty answer makes the phone ask for a PIN
                return Response::ok();
            }
        }
        match self.verify.handle(&self.sh.signing, b) {
            Ok(b) => Response::ok().with_body("application/octet-stream", b),
            Err(e) => {
                tracing::warn!("wireless: {e}");
                Response::error(470, "Connection Authorization Required").closing()
            }
        }
    }

    /// The first SETUP, with the key: this becomes the session, if the phone is the right one.
    fn start(&mut self, d: &Dictionary) -> Result<(), Response> {
        let text = |k: &str| plistv::get_str(d, k).unwrap_or_default().chars().filter(|c| !c.is_control()).take(100).collect::<String>();
        let mut phone = Phone { id: text("deviceID"), name: text("name"), model: text("model"), ios: text("osVersion"), screen: None };
        let mut g = self.sh.gate();
        let now = Instant::now();
        if self.sh.stopping() {
            return Err(busy());
        }
        if self.sh.cfg.pin && let Some(k) = &self.verify.proven {
            phone.id = key_id(k);
        }
        if !g.admits(self.sh.cfg.pin, self.verify.proven.as_ref(), &phone.id, now) {
            tracing::info!("wireless: refused a phone that isn't the chosen one");
            // with a PIN, 401 makes the phone pair
            return Err(if self.sh.cfg.pin { Response::error(401, "Unauthorized") } else { busy() });
        }
        if let Some(s) = &g.session {
            // the same phone again, whose last session we haven't missed yet
            let same = self.sh.cfg.pin || s.phone.id == phone.id;
            if !same {
                return Err(busy());
            }
            s.done.store(true, SeqCst);
        }
        let key = g.saved.phone.as_ref().filter(|_| self.sh.cfg.pin).and_then(|k| k.key);
        if let Some(k) = g.saved.phone.as_ref().filter(|k| k.phone.id == phone.id) {
            phone.screen = k.phone.screen;
        }
        let known = Known { key, phone: phone.clone() };
        if g.saved.phone.as_ref().is_none_or(|k| k.phone != known.phone || k.key != known.key) {
            g.saved.phone = Some(known);
            let saved = g.saved.clone();
            self.sh.save(&saved);
        }
        g.open_until = None;
        g.ended = None;
        g.session = Some(Session { conn: self.number, done: self.done.clone(), phone, live: self.live.clone() });
        self.session = true;
        drop(g);
        if let Some(h) = unpoison(self.sh.connections.lock()).iter_mut().find(|h| h.number == self.number) {
            h.session = true;
        }
        self.sh.sound.clear();
        self.sh.changed.notify_all();
        Ok(())
    }

    fn setup(&mut self, req: &Request) -> Response {
        let bad = |why: &str| {
            tracing::warn!("wireless: {why}");
            Response::error(400, "Bad Request")
        };
        let Ok(body) = plistv::parse_dict(&req.body) else { return bad("SETUP without a property list") };
        let mut reply = Dictionary::new();
        if let (Some(ekey), Some(eiv)) = (plistv::get_data(&body, "ekey"), plistv::get_data(&body, "eiv")) {
            let Ok(eiv) = eiv.try_into() else { return bad("an IV of the wrong size") };
            if !self.session
                && let Err(r) = self.start(&body)
            {
                return r;
            }
            let secret = self.verify.secret.as_ref();
            if self.sh.cfg.pin && secret.is_none() {
                // the FairPlay key alone is one that anybody can make
                return Response::error(401, "Unauthorized").closing();
            }
            self.eiv = eiv;
            match self.fairplay.decrypt_key(ekey) {
                Ok(k) => self.key = Some(keys::session_key(&k, secret)),
                Err(e) => return bad(&e),
            }
        }
        if !self.session {
            return if self.sh.cfg.pin { Response::error(401, "Unauthorized") } else { bad("SETUP without a key") };
        }
        if let Some(remote) = plistv::get_int(&body, "timingPort") {
            let port = match self.timing {
                Some(p) => Ok(p),
                None => self.start_clock(remote.clamp(0, 65535) as u16),
            };
            let Ok(port) = port else { return Response::error(500, "Internal Server Error") };
            reply.insert("timingPort".into(), uint(port.into()));
            reply.insert("eventPort".into(), uint(0));
        }
        if let Some(streams) = body.get("streams").and_then(Value::as_array) {
            let mut out = Vec::new();
            for d in streams.iter().filter_map(Value::as_dictionary).take(4) {
                let Some(key) = self.key else { return bad("a stream before the key") };
                match plistv::get_int(d, "type") {
                    Some(110) => {
                        let Some(id) = plistv::get_u64_bits(d, "streamConnectionID") else { return bad("video without an id") };
                        if self.streams.contains(&id) || self.streams.len() >= STREAMS {
                            return bad("a video stream that was there before");
                        }
                        self.streams.push(id);
                        let latency = plistv::get_int(d, "latencyMs").unwrap_or(0).clamp(0, 2000) as i64;
                        let Ok(port) = self.start_video(&key, id, latency) else { return Response::error(500, "Internal Server Error") };
                        out.push(dict(vec![("type", uint(110)), ("dataPort", uint(port.into()))]));
                    }
                    // always taken: iOS 26 ends mirroring after 64 s without it, at once when refused
                    Some(96) => {
                        let codec = audio::Codec::from_setup(plistv::get_int(d, "ct"), plistv::get_int(d, "spf"));
                        let Ok((data, control)) = self.start_sound(key, codec) else { return Response::error(500, "Internal Server Error") };
                        out.push(dict(vec![("type", uint(96)), ("dataPort", uint(data.into())), ("controlPort", uint(control.into()))]));
                    }
                    t => tracing::warn!("wireless: the phone asked for a stream of type {t:?}"),
                }
            }
            reply.insert("streams".into(), Value::Array(out.into_iter().map(Value::Dictionary).collect()));
        } else if reply.is_empty() {
            reply.insert("eventPort".into(), uint(0));
        }
        Response::ok().with_body(BPLIST, plistv::dict_binary(reply))
    }

    /// Of one stream, or of the session when it names none (iOS 27 names no video). The sound
    /// alone may come and go.
    fn teardown(&mut self, req: &Request) -> Response {
        let types = plistv::parse_dict(&req.body).map(|d| plistv::stream_types(&d)).unwrap_or_default();
        if types.is_empty() || types.contains(&110) {
            let off = self.live.paused.load(Relaxed);
            let locked = off != 0 && winbase::qpc::ticks_to_us(qpc() as i64 - off as i64) < LOCKING.as_micros() as f64;
            self.sh.gate().ended = Some(if locked { Ended::Locked } else { Ended::Stopped });
            if let Some((done, t)) = self.video.take() {
                done.store(true, SeqCst);
                let _ = t.join();
            }
        }
        if types.contains(&96)
            && let Some((done, t)) = self.sound.take()
        {
            done.store(true, SeqCst);
            let _ = t.join();
        }
        if types.is_empty() { Response::ok().closing() } else { Response::ok().header("Connection", "close") }
    }

    /// Asks the phone for its time, which it also takes as a sign of life.
    fn start_clock(&mut self, remote: u16) -> io::Result<u16> {
        let sock = UdpSocket::bind((self.ip(), 0))?;
        let port = sock.local_addr()?.port();
        self.timing = Some(port);
        let (sh, done, live, peer) = (self.sh.clone(), self.done.clone(), self.live.clone(), SocketAddr::new(self.peer.ip(), remote));
        self.clock = Some(std::thread::Builder::new().name("airplay-clock".into()).spawn(move || {
            let end = timing::run_client(&sock, peer, &|| sh.stopping() || done.load(Relaxed), &mut |t| {
                live.offset.store(t.offset_us, Relaxed);
                live.alive();
            });
            if let timing::ClientEnd::NoReplies(_) = end {
                sh.gate().ended.get_or_insert(Ended::Lost("The iPhone stopped answering. If it always does after the first picture, a firewall blocks UDP.".into()));
                done.store(true, SeqCst);
            }
        })?);
        Ok(port)
    }

    fn start_video(&mut self, key: &[u8; 16], id: u64, latency_ms: i64) -> io::Result<u16> {
        if let Some((done, t)) = self.video.take() {
            done.store(true, SeqCst);
            let _ = t.join();
        }
        let l = TcpListener::bind((self.ip(), 0))?;
        l.set_nonblocking(true)?;
        let port = l.local_addr()?.port();
        let (key, iv) = keys::stream_key_iv(key, id);
        let done = Arc::new(AtomicBool::new(false));
        let (sh, live, stop, session, phone) = (self.sh.clone(), self.live.clone(), done.clone(), self.done.clone(), self.peer.ip());
        let t = std::thread::Builder::new().name("airplay-video".into()).spawn(move || {
            let until = Instant::now() + STRANGER;
            let over = || sh.stopping() || stop.load(Relaxed) || session.load(Relaxed);
            let sock = loop {
                match l.accept() {
                    Ok((s, from)) if from.ip() == phone => break s,
                    Ok(_) => {}
                    Err(_) if over() || Instant::now() > until => return,
                    Err(_) => std::thread::sleep(Duration::from_millis(2)),
                }
            };
            drop(l);
            let (a, b, c) = (sh.clone(), stop.clone(), session.clone());
            let ended = Box::new(move || a.stopping() || b.load(Relaxed) || c.load(Relaxed));
            let Ok(m) = Mirror::new(sock, &key, &iv, latency_ms, ended, live.clone()) else { return };
            live.streaming.store(true, SeqCst);
            sh.changed.notify_all();
            let why = sh.hub.serve(Box::new(m));
            live.streaming.store(false, SeqCst);
            if !over() {
                sh.gate().ended.get_or_insert(Ended::Lost(why));
                // there is nothing left to do for the rest of the session
                session.store(true, SeqCst);
            }
            sh.changed.notify_all();
        })?;
        self.video = Some((done, t));
        Ok(port)
    }

    fn start_sound(&mut self, key: [u8; 16], codec: Option<audio::Codec>) -> io::Result<(u16, u16)> {
        if let Some((done, t)) = self.sound.take() {
            done.store(true, SeqCst);
            let _ = t.join();
        }
        let (data, control) = (UdpSocket::bind((self.ip(), 0))?, UdpSocket::bind((self.ip(), 0))?);
        data.set_read_timeout(Some(Duration::from_millis(50)))?;
        control.set_nonblocking(true)?;
        let ports = (data.local_addr()?.port(), control.local_addr()?.port());
        let mut stream = match codec.ok_or("the phone sends its sound in a format that can't be read here".into()).and_then(|c| audio::Stream::new(key, self.eiv, c)) {
            Ok(s) => Some(s),
            Err(e) => {
                tracing::warn!("wireless: {e}");
                None
            }
        };
        let done = Arc::new(AtomicBool::new(false));
        let (sh, live, stop, session, flush, phone) = (self.sh.clone(), self.live.clone(), done.clone(), self.done.clone(), self.flush.clone(), self.peer.ip());
        let t = std::thread::Builder::new().name("airplay-sound".into()).spawn(move || {
            let mut buf = [0u8; 4096];
            let mut sync = None;
            while !sh.stopping() && !stop.load(Relaxed) && !session.load(Relaxed) {
                while let Ok((n, from)) = control.recv_from(&mut buf) {
                    if from.ip() == phone {
                        sync = audio::parse_sync(&buf[..n]).or(sync);
                    }
                }
                let Ok((n, from)) = data.recv_from(&mut buf) else { continue };
                let at = qpc();
                let Some(s) = stream.as_mut().filter(|_| from.ip() == phone) else { continue };
                if let n @ 1.. = flush.swap(0, SeqCst) {
                    s.flush((n - 1) as u16);
                }
                if let Some((ts, pcm)) = s.packet(&mut buf[..n]) {
                    let captured = sync.and_then(|y: audio::Sync| {
                        let since = ts.wrapping_sub(y.rtp) as i32 as i64 * 1_000_000 / audio::RATE as i64;
                        live.to_qpc(timing::ntp_to_us(y.ntp).wrapping_add(since))
                    });
                    sh.sound.push(pcm, at, captured);
                }
            }
        })?;
        self.sound = Some((done, t));
        Ok(ports)
    }
}

/// What a paired phone goes by here. The id that it sends goes over the air in the clear, and anybody can claim it.
pub fn key_id(key: &[u8; 32]) -> String {
    crate::protocol::info::hex(&keys::sha512_16(&[b"iphone-mcp phone", key]))
}

/// What a phone that isn't wanted hears: it says that it can't connect.
fn busy() -> Response {
    Response::error(453, "Not Enough Bandwidth").closing()
}

pub fn size(v: &AtomicU32) -> Option<(u32, u32)> {
    let v = v.load(Relaxed);
    let (a, b) = (v >> 16, v & 0xffff);
    // upright, whichever way it was held
    (v != 0).then_some((a.min(b), a.max(b)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gate() -> Gate {
        Gate::new(Saved { mac: [2; 6], seed: [1; 32], phone: None })
    }

    #[test]
    fn a_pin_only_while_the_door_is_open() {
        let (mut g, t) = (gate(), Instant::now());
        assert!(!g.show_pin(t));
        g.open_until = Some(t + PIN);
        assert!(g.show_pin(t));
        let p = g.pin(t).unwrap().to_owned();
        assert!(g.show_pin(t));
        assert_eq!(g.pin(t).unwrap(), p, "one PIN, however often it is asked for");
        assert!(g.pin(t + PIN).is_none());
        g.paired([3; 32]);
        assert!(g.pin(t).is_none() && !g.show_pin(t));
    }

    #[test]
    fn asking_without_answering_uses_the_pin_up() {
        let (mut g, t) = (gate(), Instant::now());
        g.open_until = Some(t + PIN);
        assert!(g.show_pin(t));
        assert!((0..CHALLENGES).all(|_| g.begin(t)) && g.pin(t).is_some());
        assert!(!g.begin(t) && g.pin(t).is_none() && g.wrong == 1);
        assert!(g.show_pin(t) && g.begin(t), "a new one starts afresh");
    }

    #[test]
    fn guessing_gets_slower() {
        let (mut g, t) = (gate(), Instant::now());
        g.open_until = Some(t + Duration::from_secs(100_000));
        for _ in 0..TRIES {
            assert!(g.show_pin(t));
            g.wrong_pin(t);
            assert!(g.pin(t).is_none(), "one guess per PIN");
        }
        assert!(!g.show_pin(t) && !g.show_pin(t + PAUSE / 2));
        let t = t + PAUSE;
        assert!(g.show_pin(t));
        g.wrong_pin(t);
        assert!(!g.show_pin(t + PAUSE) && g.show_pin(t + PAUSE * 2));
        (0..100).for_each(|_| g.wrong_pin(t));
    }

    #[test]
    fn one_phone() {
        let (mut g, t) = (gate(), Instant::now());
        assert!(!g.admits(true, None, "A", t) && !g.admits(true, Some(&[3; 32]), "A", t));
        g.paired([3; 32]);
        assert!(g.admits(true, Some(&[3; 32]), "whatever", t));
        g.open_until = Some(t + PIN);
        assert!(!g.admits(true, Some(&[4; 32]), "A", t) && !g.admits(true, None, "A", t), "an open door doesn't replace the proof");
        // without a PIN
        assert!(g.admits(false, None, "A", t));
        g.saved.phone = Some(Known { key: None, phone: Phone { id: "A".into(), ..Phone::default() } });
        g.open_until = None;
        assert!(g.admits(false, None, "A", t) && !g.admits(false, None, "B", t) && !g.admits(false, None, "", t));
    }
}
