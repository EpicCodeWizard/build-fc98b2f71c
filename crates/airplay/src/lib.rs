//! The wireless option, for people who don't want a cable.
//!
//! [`Receiver`] makes this PC show up on the iPhone under Control Center > Screen Mirroring. It
//! takes the picture (H.264) and the sound, and gives both to [`capture::ingest::FrameSink`] through
//! [`Source`], just like the USB capture does. [`lockdown`] is the other half: a phone that trusted
//! this PC over a cable once answers most device services over Wi-Fi too.
//!
//! What the network can reach: nothing while no `Receiver` exists. Then one TCP port per network
//! adapter, for neighbours on private networks only. A phone gets in with a PIN that the PC shows,
//! once; after that its key is enough, and no other phone gets in until [`Receiver::pair`] opens
//! the door again. When nobody mirrors for [`IDLE`], everything closes.
//!
//! The protocol is the older of AirPlay's two, as UxPlay and RPiPlay found it out; [`protocol`]
//! has the formats. The control connection is plaintext, as it is with an Apple TV of that age:
//! the video and sound are encrypted, the names and sizes are not.

#![deny(unsafe_op_in_unsafe_fn)]

pub mod audio;
mod dns;
pub mod firewall;
#[cfg(test)]
mod fuzz;
mod ifaces;
pub mod lockdown;
pub mod protocol;
mod server;
mod store;
mod stream;
mod windns;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use capture::ingest::{FrameSink, IngestSource, StatusFn};
use capture::options::Options;
use phone::VideoState;
use proto::{Code, Error, Result};
use serde::{Deserialize, Serialize};
use winbase::qpc::{qpc, ticks_to_us};

use server::{Ended, Shared};

/// How long a phone that isn't known yet may come in after `start` and [`Receiver::pair`].
pub const DOOR: Duration = Duration::from_secs(300);
/// No picture for this long: the screen is still.
const STILL: Duration = Duration::from_millis(500);
/// No sign of life at all for this long. The phone is heard every 1 to 3 s otherwise.
const SILENT: Duration = Duration::from_secs(8);
/// Nobody mirrors for this long: the receiver closes by itself. Longer than [`DOOR`].
pub const IDLE: Duration = Duration::from_secs(15 * 60);

#[derive(Clone, Debug)]
pub struct Config {
    /// What the iPhone lists. Default: the PC's name and "(iphone-mcp)".
    pub name: String,
    /// Ask for a PIN before a new phone gets in. Off, a phone is told apart only by the id it claims, so
    /// [`Receiver::start`] takes that for tests on loopback only.
    pub pin: bool,
    /// The phone's native size if it is known, in either orientation. Otherwise the last session's
    /// is used, and before the first one a box that any iPhone fits in.
    pub screen: Option<(u32, u32)>,
    /// The most frames per second to ask for. iOS decides, and is not known to exceed 60.
    pub fps: u32,
    /// Listen on networks that Windows calls public too. Only when the user agreed.
    pub public_networks: bool,
    /// How long it listens while nobody mirrors. After that the state is [`State::Off`] for good.
    pub idle: Duration,
    /// Where the pairing is kept. None: the default place.
    pub file: Option<PathBuf>,
    /// 127.0.0.1 only, and announced to nobody. For tests.
    #[doc(hidden)]
    pub loopback: bool,
}

impl Default for Config {
    fn default() -> Config {
        let pc = std::env::var("COMPUTERNAME").ok().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| "PC".into());
        Config { name: format!("{pc} (iphone-mcp)"), pin: true, screen: None, fps: 60, public_networks: false, idle: IDLE, file: None, loopback: false }
    }
}

/// What a phone says about itself. The name is private: don't log it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Phone {
    /// Follows from the key it paired with; without a PIN, the AirPlay device id it claims. Has nothing to do with the
    /// UDID.
    pub id: String,
    pub name: String,
    /// `iPhone14,8`
    pub model: String,
    pub ios: String,
    /// Native size, upright.
    pub screen: Option<(u32, u32)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Off,
    /// No network the phone could come from. Says why.
    NoNetwork(String),
    /// For the user to choose this PC on the iPhone.
    Waiting,
    /// The iPhone asks for this PIN now.
    Pin(String),
    Connecting,
    Live,
    /// Connected, and the screen doesn't change.
    Still,
    /// Connected, but nothing comes any more: the last picture may be an old one.
    Stalled,
    /// The display is off, or the phone locked, which ends mirroring: the user has to start it
    /// again after unlocking.
    Locked,
    /// It dropped. The iPhone doesn't come back by itself.
    Lost(String),
}

impl State {
    pub fn video(&self) -> VideoState {
        match self {
            State::Off => VideoState::Stopped,
            State::NoNetwork(_) | State::Waiting | State::Pin(_) | State::Connecting => VideoState::Starting,
            State::Live | State::Still => VideoState::Live,
            State::Locked => VideoState::Black,
            State::Stalled | State::Lost(_) => VideoState::Lost,
        }
    }
}

/// Everything about the moment it was asked for.
#[derive(Clone, Debug)]
pub struct Status {
    pub state: State,
    /// What this PC is called on the iPhone.
    pub name: String,
    /// The one phone that may connect, whether it is connected or not.
    pub phone: Option<Phone>,
    /// A phone that isn't known may pair now.
    pub open: bool,
    /// Of the pictures: width, height.
    pub size: Option<(u32, u32)>,
    pub pictures: u64,
    /// Pictures that need no earlier one. A reader can only join at these, or from what is kept
    /// since the last.
    pub whole_pictures: u64,
    pub bad_pictures: u64,
    /// From the phone's screen to this PC, smoothed.
    pub delay_ms: Option<f32>,
}

impl Status {
    /// What the user has to do now, if anything.
    pub fn user_action(&self) -> Option<String> {
        let pick = format!("open Control Center, tap Screen Mirroring and choose \"{}\"", self.name);
        Some(match &self.state {
            State::NoNetwork(why) => why.clone(),
            State::Waiting => format!("On the iPhone, on the same Wi-Fi as this PC: {pick}."),
            State::Pin(p) => format!("Type {p} on the iPhone, which asks for a code."),
            State::Locked => format!("Unlock the iPhone. If the picture doesn't come back, {pick}."),
            State::Lost(why) => format!("{why} On the iPhone, {pick}."),
            State::Off | State::Connecting | State::Live | State::Still | State::Stalled => return None,
        })
    }
}

/// The same as [`Receiver::forget_phone`] while no receiver runs. `file`: None is the default place.
pub fn forget_phone(file: Option<PathBuf>, id: &str) -> std::result::Result<(), String> {
    let Some(p) = file.or_else(store::default_path).filter(|p| p.exists()) else { return Ok(()) };
    let mut s = store::load(&p);
    if s.phone.take_if(|k| k.phone.id == id).is_some() { store::save(&p, &s) } else { Ok(()) }
}

/// Wireless mirroring is on for as long as this lives.
pub struct Receiver {
    sh: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Receiver {
    /// Starts listening, and lets a phone in for the next [`DOOR`] if none is known.
    pub fn start(cfg: Config) -> Result<Receiver> {
        if !cfg.pin && !cfg.loopback {
            return Err(Error::new(Code::NotPermitted, "Without a PIN anybody on the network could pass for the iPhone, so mirroring over Wi-Fi doesn't start without one"));
        }
        let file = cfg.file.clone().or_else(|| store::default_path().filter(|_| !cfg.loopback));
        let saved = file.as_deref().map(store::load).unwrap_or_else(store::Saved::fresh);
        let known = saved.phone.as_ref().is_some_and(|k| k.key.is_some() || !cfg.pin);
        let sh = Arc::new(Shared::new(cfg, saved, file));
        {
            let mut g = sh.gate();
            g.open_until = (!known).then(|| Instant::now() + DOOR);
            // iOS remembers this PC by it, so it is kept from the first time on
            sh.save(&g.saved);
        }
        let s = sh.clone();
        let t = std::thread::Builder::new().name("airplay".into()).spawn(move || s.run());
        let t = t.map_err(|e| Error::new(Code::Internal, format!("can't start the wireless receiver: {e}")))?;
        Ok(Receiver { sh, thread: Some(t) })
    }

    pub fn status(&self) -> Status {
        let g = self.sh.gate();
        let now = Instant::now();
        let since = |at: u64| Duration::from_micros(ticks_to_us(qpc() as i64 - at as i64).max(0.0) as u64);
        let live = g.session.as_ref().map(|s| &s.live);
        let state = if self.sh.stop.load(SeqCst) {
            State::Off
        } else if let Some(l) = live {
            match (l.streaming.load(SeqCst), l.picture.load(SeqCst)) {
                _ if since(l.seen.load(SeqCst)) > SILENT => State::Lost("The iPhone is silent.".into()),
                _ if l.paused.load(SeqCst) != 0 => State::Locked,
                (false, _) | (_, 0) => State::Connecting,
                _ if l.stalled.load(SeqCst) => State::Stalled,
                (_, at) if since(at) > STILL => State::Still,
                _ => State::Live,
            }
        } else if let Some(p) = g.pin(now) {
            State::Pin(p.into())
        } else if let (true, Some(t)) = (g.networks.is_empty(), &g.trouble) {
            State::NoNetwork(t.clone())
        } else {
            match &g.ended {
                Some(Ended::Locked) => State::Locked,
                Some(Ended::Lost(why)) => State::Lost(why.clone()),
                _ => State::Waiting,
            }
        };
        let count = |f: fn(&stream::Live) -> &std::sync::atomic::AtomicU64| live.map_or(0, |l| f(l).load(Relaxed));
        Status {
            state,
            name: self.sh.id.name.clone(),
            phone: g.session.as_ref().map(|s| s.phone.clone()).or_else(|| g.saved.phone.as_ref().map(|k| k.phone.clone())),
            open: g.open(now),
            size: live.map(|l| l.size.load(Relaxed)).filter(|s| *s != 0).map(|s| (s >> 16, s & 0xffff)),
            pictures: count(|l| &l.pictures),
            whole_pictures: count(|l| &l.whole),
            bad_pictures: count(|l| &l.bad),
            delay_ms: Some(count(|l| &l.age_us)).filter(|a| *a > 0).map(|a| a as f32 / 1000.0),
        }
    }

    /// Waits until the state is something else than `old`, for `most` at the longest.
    pub fn wait_change(&self, old: &State, most: Duration) -> Status {
        let end = Instant::now() + most;
        loop {
            let s = self.status();
            let left = end.saturating_duration_since(Instant::now());
            if s.state != *old || left.is_zero() {
                return s;
            }
            // some states only come with time, so nobody rings
            let g = self.sh.gate();
            drop(self.sh.changed.wait_timeout(g, left.min(Duration::from_millis(100))));
        }
    }

    /// Lets another phone in for [`DOOR`]. It replaces the known one when it has paired.
    pub fn pair(&self) {
        let mut g = self.sh.gate();
        g.open_until = Some(Instant::now() + DOOR);
        g.idle_since = Instant::now();
    }

    /// Forgets the phone if that is the one, and hangs up.
    pub fn forget_phone(&self, id: &str) {
        if self.status().phone.is_some_and(|p| p.id == id) {
            self.forget();
        }
    }

    /// Forgets the phone and hangs up. It needs a new PIN after this, and [`Receiver::pair`].
    pub fn forget(&self) {
        let mut g = self.sh.gate();
        g.saved.phone = None;
        let saved = g.saved.clone();
        self.sh.save(&saved);
        drop(g);
        self.sh.hang_up();
    }

    /// Where it listens.
    pub fn addresses(&self) -> Vec<std::net::SocketAddr> {
        self.sh.gate().networks.clone()
    }

    /// Ends mirroring, as if the user had. Only the user can start it again.
    pub fn hang_up(&self) {
        self.sh.hang_up();
    }

    /// The picture and sound for a capture thread. One reader at a time.
    pub fn source(&self) -> Source {
        Source { sh: self.sh.clone(), sound: true }
    }

    /// The next decoded sound, for who wants its times. Empties the same queue as [`Source`].
    pub fn sound(&self) -> Option<audio::Packet> {
        self.sh.sound.pop()
    }

    /// Disconnects the phone, takes this PC off its list and closes every port.
    pub fn stop(mut self) {
        self.halt();
    }

    fn halt(&mut self) {
        self.sh.hang_up();
        self.sh.stop.store(true, SeqCst);
        self.sh.changed.notify_all();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.halt();
    }
}

/// [`IngestSource`] for a phone that mirrors wirelessly.
///
/// `run` calls the sink on its own thread, as soon as the last byte of a picture came. It may be
/// stopped and run again while the phone goes on: the next run starts with the pictures since the
/// last whole one. That only works for the first half minute or so of movement, so keep a source
/// running while wireless is on. `max_edge` has no effect, and sound comes whether asked for or not.
pub struct Source {
    sh: Arc<Shared>,
    /// Pass the sound on.
    pub sound: bool,
}

impl IngestSource for Source {
    fn open(&mut self, _: &Options, sink: &mut dyn FrameSink) -> std::result::Result<(), String> {
        sink.on_audio_format(&audio::format());
        self.sh.sound.clear();
        Ok(())
    }

    fn run(&mut self, stop: &AtomicBool, sink: &mut dyn FrameSink) -> std::result::Result<(), String> {
        let mut bytes = Vec::new();
        self.sh.hub.read(stop, sink, &mut |sink| {
            while let Some(p) = self.sh.sound.pop() {
                if self.sound {
                    bytes.clear();
                    bytes.extend(p.pcm.iter().flat_map(|s| s.to_le_bytes()));
                    sink.on_audio_at(&bytes, p.at);
                }
                self.sh.sound.recycle(p);
            }
        });
        Ok(())
    }

    fn status_fn(&self) -> StatusFn {
        let sh = self.sh.clone();
        Box::new(move || sh.gate().session.as_ref().map_or(String::new(), |s| format!("{} pictures over Wi-Fi", s.live.pictures.load(Relaxed))))
    }
}
