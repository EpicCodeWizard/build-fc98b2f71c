//! One phone's screen, kept ready: USB thread -> decode thread -> published picture.
//!
//! [`Camera`] implements [`phone::Eyes`] for a phone on USB and for a recorded session. A keeper
//! thread stops capture when nobody used it for a while and restarts it when it got stuck.

#![deny(unsafe_op_in_unsafe_fn)]

mod aac;
mod feed;
mod film;
mod flow;
mod h264;
mod mp4;
mod record;
mod store;
mod thumb;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use arc_swap::ArcSwapOption;
use capture::ingest::usb::ValeriaUsbSource;
use capture::ingest::{FrameSink, IngestSource, Link, replay};
use capture::options::{Control, Ingest, Options};
use capture::qpc::{freq, qpc};
use capture::valeria::packets::AudioFormat;
use phone::{Eyes, Frame, Order, Recorded, Recorder, VideoState};
use proto::{Code, Error, Result};

use flow::{DecodeThread, Flow, Meter, Msg, Sink, age};
use mp4::SoundFormat;
use record::Tap;
use store::{Pic, Store};
use winbase::place::Part;

pub use store::Thumb;

/// How fast a recording plays.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pace {
    /// With the gaps it was recorded with.
    Recorded,
    /// That many times faster (or slower, below 1).
    Times(f64),
    /// As fast as decoding takes them. The picture counts as current only when the queue is empty.
    Flat,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// The phone on USB with this UDID (with or without the dash). Empty: the first one.
    Usb(String),
    /// A phone that mirrors over Wi-Fi. The camera reads it for as long as it is awake, used or
    /// not: a phone sends whole pictures too rarely to join again whenever it is needed.
    Wireless(Wireless),
    /// A recorded USB session (`.vrec`, `.csrec`) or a raw H.264 stream, for tests and benches.
    /// After its end the screen counts as still.
    Replay { file: PathBuf, pace: Pace, repeat: bool },
}

/// Makes the capture source of a wireless phone: `airplay::Receiver::source`.
#[derive(Clone)]
pub struct Wireless(Arc<dyn Fn() -> Box<dyn IngestSource> + Send + Sync>);

impl Wireless {
    pub fn new(make: impl Fn() -> Box<dyn IngestSource> + Send + Sync + 'static) -> Wireless {
        Wireless(Arc::new(make))
    }
}

impl std::fmt::Debug for Wireless {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Wireless")
    }
}

impl PartialEq for Wireless {
    fn eq(&self, other: &Wireless) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    pub source: Source,
    /// Longest edge to ask the phone for. None: native size, full detail.
    pub max_edge: Option<u32>,
    /// Capture stops this long after the last `wake`, unless hot or recording.
    pub warm_for: Duration,
    /// Take the phone's sound from the start, so that recording with audio needs no restart.
    /// The phone itself may go quiet.
    pub audio: bool,
    /// Ask the phone for Apple's demo status bar: 9:41, full battery and signal. Off: the real one.
    pub demo: bool,
    /// The folder where a running recording is noted, for [`winbase::place::clear_left`]. None: after a power cut it stays.
    pub notes: Option<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        Config { source: Source::Usb(String::new()), max_edge: None, warm_for: Duration::from_secs(30 * 60), audio: false, demo: false, notes: None }
    }
}

/// How much CPU to spend on being quick.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Heat {
    /// Every wait blocks.
    Cold,
    /// The same for capture; other parts prepare work early.
    Warm,
    /// The USB threads spin. For running batches only.
    Hot,
}

/// Counts and times since the last [`Camera::take_stats`].
#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub decoded: u64,
    pub published: u64,
    /// Passed over while catching up, and never shown.
    pub skipped: u64,
    pub corrupt: u64,
    pub errors: u64,
    /// Capture starts, and reconnects after a loss.
    pub sessions: u64,
    /// The last 4096 at most.
    pub decode_ms: Vec<f32>,
    /// Last USB byte of a picture to the picture being readable, published ones only.
    pub publish_ms: Vec<f32>,
}

/// How long the phone may take for its first picture before that counts as no signal.
const FIRST: Duration = Duration::from_secs(3);
/// Black for less than this is an animation.
const BLACK: Duration = Duration::from_millis(250);
/// How long `latest` waits for decoding to catch up.
const CATCH_UP: Duration = Duration::from_millis(250);
/// Starting capture on a phone takes seconds, on a stuck one up to a minute.
const START: Duration = Duration::from_secs(20);
/// The keeper's round while capture runs.
const ROUND: Duration = Duration::from_secs(2);
const AUTOMATIC_RESTART_EVERY: Duration = Duration::from_secs(10);

/// One capture session's threads.
struct Run {
    flow: Arc<Flow>,
    stop: Arc<AtomicBool>,
    tx: SyncSender<Msg>,
    usb: JoinHandle<()>,
    decode: JoinHandle<()>,
    audio: bool,
}

struct Recording {
    tap: Arc<Tap>,
    thread: JoinHandle<std::result::Result<Recorded, String>>,
    part: Part,
    file: PathBuf,
}

struct Ctl {
    config: Config,
    run: Option<Run>,
    last_use: Instant,
    heat: Heat,
    last_restart: Option<Instant>,
    quit: bool,
}

struct Shared {
    store: Arc<Store>,
    meter: Arc<Meter>,
    /// The running session, for readers.
    flow: ArcSwapOption<Flow>,
    tap: Arc<ArcSwapOption<Tap>>,
    sound: Arc<Mutex<Option<AudioFormat>>>,
    recording: Mutex<Option<Recording>>,
    /// The one that is just being closed.
    closing: Mutex<Option<Arc<Tap>>>,
    /// Recordings that are just being started, and how often one had to end at once.
    starting: AtomicU64,
    cuts: AtomicU64,
    /// Held while capture starts or stops. Readers never take it.
    ctl: Mutex<Ctl>,
    changed: Condvar,
}

/// One phone's screen. Dropping it stops capture.
pub struct Camera {
    sh: Arc<Shared>,
    keeper: Option<JoinHandle<()>>,
    taken: Mutex<Stats>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Camera {
    /// Touches nothing until the first `wake`.
    pub fn new(config: Config) -> Camera {
        let sh = Arc::new(Shared {
            store: Arc::default(),
            meter: Arc::default(),
            flow: ArcSwapOption::empty(),
            tap: Arc::default(),
            sound: Arc::default(),
            recording: Mutex::new(None),
            closing: Mutex::new(None),
            starting: AtomicU64::new(0),
            cuts: AtomicU64::new(0),
            ctl: Mutex::new(Ctl {
                config,
                run: None,
                last_use: Instant::now(),
                heat: Heat::Cold,
                last_restart: None,
                quit: false,
            }),
            changed: Condvar::new(),
        });
        let k = sh.clone();
        let keeper = std::thread::Builder::new().name("eyes-keeper".into()).spawn(move || k.keep()).ok();
        Camera { sh, keeper, taken: Mutex::default() }
    }

    /// Takes effect at once: spinning stops within milliseconds of leaving `Hot`.
    pub fn set_heat(&self, heat: Heat) {
        // the flag first: a start or stop in progress holds the lock
        if let Some(f) = &*self.sh.flow.load() {
            f.control.hot.store(heat == Heat::Hot, SeqCst);
        }
        let mut c = lock(&self.sh.ctl);
        if c.heat == Heat::Hot || heat == Heat::Hot {
            c.last_use = Instant::now();
        }
        c.heat = heat;
        if let Some(r) = &c.run {
            r.flow.control.hot.store(heat == Heat::Hot, SeqCst);
        }
    }

    /// Asks the phone for a picture this long at most; None is native size. Restarts capture if it
    /// runs and this changes something.
    pub fn set_max_edge(&self, edge: Option<u32>) {
        let mut c = lock(&self.sh.ctl);
        if c.config.max_edge != edge {
            c.config.max_edge = edge;
            if c.run.is_some() {
                self.sh.halt(&mut c);
                let _ = self.sh.start(&mut c);
            }
        }
    }

    /// Moves to another source: the old one ends first, since a phone may not serve both. Without a
    /// picture from the new one within `wait`, it goes back to the old one and fails. Hang up a
    /// wireless phone before leaving it for the cable: ending its source doesn't.
    pub fn switch(&self, to: Source, wait: Duration) -> Result<()> {
        if self.recording().is_some() {
            return Err(Error::new(Code::BadRequest, "a recording is running: stop it first"));
        }
        let (old, ran, started) = {
            let mut c = lock(&self.sh.ctl);
            if c.config.source == to {
                return Ok(());
            }
            let ran = c.run.is_some();
            self.sh.halt(&mut c);
            self.sh.store.clear();
            let old = std::mem::replace(&mut c.config.source, to.clone());
            c.last_use = Instant::now();
            (old, ran, self.sh.start(&mut c))
        };
        let shown = started.is_ok() && self.sh.wait_for(wait, |_| true, || false).is_some();
        let mut c = lock(&self.sh.ctl);
        c.last_use = Instant::now();
        if shown || c.config.source != to {
            return Ok(());
        }
        let why = self.trouble().unwrap_or_else(|| "no picture came".into());
        self.sh.halt(&mut c);
        self.sh.store.clear();
        c.config.source = old;
        if ran {
            self.sh.start(&mut c)?;
        }
        Err(Error::new(Code::CaptureLost, format!("the switch was undone: {why}")))
    }

    /// Why there is no picture, in one sentence.
    pub fn trouble(&self) -> Option<String> {
        self.sh.flow.load().as_ref().and_then(|f| lock(&f.trouble).clone())
    }

    /// The thumbs since `from` (at most 5 s back), oldest first.
    pub fn thumbs(&self, from: Instant) -> Vec<Arc<Thumb>> {
        self.sh.store.thumbs(from)
    }

    pub fn take_stats(&self) -> Stats {
        self.sh.meter.since(&mut lock(&self.taken))
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        let _ = self.record_end();
        let mut c = lock(&self.sh.ctl);
        c.quit = true;
        self.sh.halt(&mut c);
        drop(c);
        self.sh.changed.notify_all();
        if let Some(k) = self.keeper.take() {
            let _ = k.join();
        }
    }
}

impl Shared {
    fn start(&self, c: &mut Ctl) -> Result<()> {
        let mut o = Options { video_only: !c.config.audio, valeria_flag: c.config.demo, ..Options::default() };
        let mut plain = 1.0;
        let mut flat = false;
        let mut wireless = None;
        match &c.config.source {
            Source::Wireless(w) => wireless = Some(w.clone()),
            Source::Usb(udid) => {
                o.udid = udid.replace('-', "");
                let edge = c.config.max_edge.unwrap_or(0);
                (o.fit_w, o.fit_h) = (edge, edge);
            }
            Source::Replay { file, pace, repeat } => {
                (o.ingest, o.replay_path, o.replay_loop) = (Ingest::Replay, file.clone(), *repeat);
                match pace {
                    Pace::Recorded => {}
                    Pace::Times(x) => plain = x.clamp(0.01, 1000.0),
                    Pace::Flat => flat = true,
                }
            }
        }
        o.replay_speed = if flat { f64::INFINITY } else { plain };
        let control = Arc::new(Control::default());
        control.hot.store(c.heat == Heat::Hot, SeqCst);
        o.control = Some(control.clone());

        let flow = Arc::new(Flow::new(control));
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = sync_channel(flow::QUEUE);
        let (returns, spares) = flow::spares();
        self.store.epoch.fetch_add(1, SeqCst);
        let decode = DecodeThread {
            flow: flow.clone(),
            store: self.store.clone(),
            rx,
            spare: returns,
            tap: self.tap.clone(),
            meter: self.meter.clone(),
            options: o.clone(),
        };
        let sink = Sink {
            flow: flow.clone(),
            store: self.store.clone(),
            tx: tx.clone(),
            spare: spares,
            params: Vec::new(),
            tap: self.tap.clone(),
            format: self.sound.clone(),
            meter: self.meter.clone(),
        };
        let fail = |e: std::io::Error| Error::new(Code::Internal, format!("can't start a capture thread: {e}"));
        let decode = std::thread::Builder::new().name("decode".into()).spawn(move || decode.run()).map_err(fail)?;
        let st = stop.clone();
        let sound = c.config.audio || wireless.is_some(); // its sound comes in any case
        // on failure `tx` drops here and ends the decode thread
        let usb = std::thread::Builder::new().name("usb-in".into()).spawn(move || usb_thread(o, wireless, sink, &st)).map_err(fail)?;
        self.flow.store(Some(flow.clone()));
        c.run = Some(Run { flow, stop, tx, usb, decode, audio: sound });
        self.changed.notify_all();
        Ok(())
    }

    /// Ends the session and waits for it: the phone is back in its normal USB mode after this.
    fn halt(&self, c: &mut Ctl) {
        let Some(r) = c.run.take() else { return };
        if let Some(t) = &*self.tap.load() {
            t.lose();
        }
        self.store.epoch.fetch_add(1, SeqCst);
        r.stop.store(true, SeqCst);
        r.flow.control.cancel.store(true, SeqCst);
        let _ = r.usb.join();
        let _ = r.tx.try_send(Msg::End);
        drop(r.tx);
        let _ = r.decode.join();
        self.flow.store(None);
        self.store.ring();
    }

    fn keep(&self) {
        let mut c = lock(&self.ctl);
        let mut clock = Clock::new();
        // the link came up before the PC slept, so nobody noticed yet that it is dead
        let mut slept: Option<u64> = None;
        while !c.quit {
            if c.run.is_none() {
                c = self.changed.wait(c).unwrap_or_else(|e| e.into_inner());
                clock = Clock::new();
                slept = None;
                continue;
            }
            let round = ROUND.min(c.config.warm_for.max(Duration::from_millis(10)));
            c = self.changed.wait_timeout(c, round).unwrap_or_else(|e| e.into_inner()).0;
            if c.quit {
                return;
            }
            let recording = self.tap.load().as_ref().is_some_and(|t| !t.over.load(SeqCst));
            let wireless = matches!(c.config.source, Source::Wireless(_));
            if !wireless && c.last_use.elapsed() > c.config.warm_for && c.heat != Heat::Hot && !recording {
                self.halt(&mut c);
                self.store.clear();
                continue;
            }
            let Some(r) = &c.run else { continue };
            let usb = matches!(c.config.source, Source::Usb(_));
            let was_asleep = slept.take().is_some_and(|at| r.flow.link.load(SeqCst) == flow::UP && r.flow.link_at.load(SeqCst) < at);
            if clock.slept(round) && usb {
                slept = Some(qpc()); // give the USB thread one round to notice by itself
            }
            let stuck = r.flow.broken.load(SeqCst) || (r.decode.is_finished() && !r.usb.is_finished()) || was_asleep;
            if stuck && c.last_restart.is_none_or(|t| t.elapsed() > AUTOMATIC_RESTART_EVERY) {
                c.last_restart = Some(Instant::now());
                self.halt(&mut c);
                let _ = self.start(&mut c);
            }
        }
    }

    fn current(&self) -> Option<Arc<Pic>> {
        let f = self.flow.load();
        let f = f.as_ref()?;
        if f.link.load(SeqCst) != flow::UP || f.stalled.load(SeqCst) || f.behind() {
            return None;
        }
        self.store.newest()
    }

    /// The newest picture, if `pass` likes it, as soon as there is such a one.
    fn wait_for(&self, most: Duration, pass: impl Fn(&Pic) -> bool, give_up: impl Fn() -> bool) -> Option<Arc<Pic>> {
        let end = Instant::now() + most;
        loop {
            let bell = self.store.bell();
            if let Some(p) = self.current().filter(|p| pass(p)) {
                return Some(p);
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() || give_up() {
                return None;
            }
            self.store.wait(bell, left);
        }
    }
}

/// Notices that the PC slept: the clock that runs through sleep got ahead of the one that
/// doesn't, or this thread was frozen far beyond its wait.
struct Clock {
    ahead: u64,
    at: Instant,
}

impl Clock {
    fn ahead() -> u64 {
        use windows::Win32::System::WindowsProgramming::{QueryInterruptTime, QueryUnbiasedInterruptTime};
        let mut awake = 0;
        // SAFETY: writes one u64
        let _ = unsafe { QueryUnbiasedInterruptTime(&mut awake) };
        // SAFETY: no arguments
        unsafe { QueryInterruptTime() }.saturating_sub(awake)
    }

    fn new() -> Clock {
        Clock { ahead: Self::ahead(), at: Instant::now() }
    }

    fn slept(&mut self, round: Duration) -> bool {
        let old = std::mem::replace(self, Clock::new());
        self.ahead > old.ahead + 10_000_000 || self.at - old.at > round + Duration::from_secs(10)
    }
}

fn usb_thread(o: Options, wireless: Option<Wireless>, mut sink: Sink, stop: &AtomicBool) {
    let hot = winbase::thread::hot(&capture::tuning::hot_usb_in(&o));
    capture::tuning::log_hot("usb-in", &hot);
    let replays = o.ingest == Ingest::Replay;
    let mut src: Box<dyn IngestSource> = match wireless {
        Some(w) => (w.0)(),
        None if replays => replay::create_for(&o.replay_path),
        None => Box::new(ValeriaUsbSource::default()),
    };
    let r = src.open(&o, &mut sink).and_then(|()| {
        if replays {
            sink.on_link(Link::Up);
        }
        src.run(stop, &mut sink)
    });
    src.close();
    match r {
        Err(e) if !stop.load(SeqCst) => sink.on_link(Link::Down(&e)),
        _ => {}
    }
    // a replay that ended is a still screen: the decode thread stays for recorders
    let _ = sink.tx.send(Msg::Poke(0));
}

impl Eyes for Camera {
    fn wake(&self) -> Result<()> {
        let mut c = lock(&self.sh.ctl);
        c.last_use = Instant::now();
        // a source that ended with an error can only be tried again from the start
        let dead = c.run.as_ref().is_some_and(|r| r.usb.is_finished() && r.flow.link.load(SeqCst) == flow::DOWN);
        if dead {
            self.sh.halt(&mut c);
        }
        if c.run.is_none() { self.sh.start(&mut c) } else { Ok(()) }
    }

    fn state(&self) -> VideoState {
        let f = self.sh.flow.load();
        let Some(f) = f.as_ref() else { return VideoState::Stopped };
        match f.link.load(SeqCst) {
            flow::CONNECTING => VideoState::Starting,
            flow::DOWN => VideoState::Lost,
            _ if f.stalled.load(SeqCst) => VideoState::Lost,
            _ if !f.seen.load(SeqCst) => {
                if age(f.link_at.load(SeqCst)) > FIRST {
                    VideoState::NoSignal
                } else {
                    VideoState::Starting
                }
            }
            _ => match f.black_since.load(SeqCst) {
                0 => VideoState::Live,
                t if age(t) > BLACK => VideoState::Black,
                _ => VideoState::Live,
            },
        }
    }

    fn latest(&self) -> Option<Frame> {
        let sh = &self.sh;
        let behind = || sh.flow.load().as_ref().is_some_and(|f| f.behind());
        sh.wait_for(CATCH_UP, |_| true, || !behind()).map(|p| p as Frame)
    }

    fn newer(&self, id: u64, wait: Duration) -> Option<Frame> {
        self.sh.wait_for(wait, |p| phone::Picture::id(p) > id, || false).map(|p| p as Frame)
    }

    fn recent(&self, id: u64) -> Option<Frame> {
        self.sh.store.recent(id).map(|p| p as Frame)
    }

    fn small(&self, after: u64) -> Vec<Arc<Thumb>> {
        self.sh.store.after(after)
    }

    fn demo_bar(&self, on: bool) -> Result<()> {
        if self.recording().is_some() {
            return Err(Error::new(Code::BadRequest, "a recording is running: stop it first"));
        }
        let mut c = lock(&self.sh.ctl);
        if matches!(c.config.source, Source::Wireless(_)) {
            return Err(Error::new(Code::BadRequest, "Over Wi-Fi the status bar can't be chosen: that needs the cable"));
        }
        if c.config.demo != on {
            c.config.demo = on;
            if c.run.is_some() {
                self.sh.halt(&mut c);
                self.sh.start(&mut c)?;
            }
        }
        Ok(())
    }

    fn recording(&self) -> Option<f64> {
        let t = self.sh.tap.load_full().filter(|t| !t.over.load(SeqCst))?;
        Some(age(t.zero).as_secs_f64())
    }

    fn stop(&self) {
        let mut c = lock(&self.sh.ctl);
        self.sh.halt(&mut c);
        self.sh.store.clear();
    }
}

impl Camera {
    fn poke(&self) {
        if let Some(r) = &lock(&self.sh.ctl).run {
            // a full queue brings a picture anyway
            let n = r.flow.poked.load(SeqCst) + 1;
            if r.tx.try_send(Msg::Poke(n)).is_ok() {
                r.flow.poked.store(n, SeqCst);
            }
        }
    }
}

impl Recorder for Camera {
    /// With `audio` on a camera that takes no sound yet, capture restarts first, which takes seconds.
    fn record(&self, to: &Path, order: Order) -> Result<()> {
        let cuts = self.sh.cuts.load(SeqCst);
        self.sh.starting.fetch_add(1, SeqCst);
        let r = self.begin(to, order);
        self.sh.starting.fetch_sub(1, SeqCst);
        r?;
        if self.sh.cuts.load(SeqCst) != cuts {
            let _ = self.end(Some(0));
            return Err(Error::new(Code::PhoneLocked, "The phone was locked or its display went off while the recording was being started. Nothing was recorded"));
        }
        Ok(())
    }

    fn record_now(&self) {
        if self.sh.tap.load().is_some() {
            self.poke();
            self.caught_up();
        }
    }

    fn record_end(&self) -> Result<Recorded> {
        self.end(None)
    }

    fn record_end_before(&self, at: u64) -> Result<Recorded> {
        self.sh.cuts.fetch_add(1, SeqCst);
        // whoever starts one holds its lock for seconds, and looks at `cuts` when that is done
        if self.sh.starting.load(SeqCst) > 0 {
            return Err(Error::new(Code::BadRequest, "a recording is just being started, and will not run"));
        }
        self.end(Some(at))
    }
}

impl Camera {
    /// Every picture that has come, and the one that was asked for, are with the recorder.
    fn caught_up(&self) {
        let end = Instant::now() + Duration::from_secs(1);
        let busy = |f: &Flow| f.depth() > 0 || f.heard.load(SeqCst) < f.poked.load(SeqCst);
        while self.sh.flow.load().as_ref().is_some_and(|f| busy(f)) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn begin(&self, to: &Path, order: Order) -> Result<()> {
        let mut rec = lock(&self.sh.recording);
        if rec.is_some() {
            return Err(Error::new(Code::BadRequest, "a recording is already running, or has ended by itself and waits to be stopped"));
        }
        self.wake()?;
        if order.audio {
            let mut c = lock(&self.sh.ctl);
            c.config.audio = true;
            if c.run.as_ref().is_some_and(|r| !r.audio) && matches!(c.config.source, Source::Usb(_)) {
                self.sh.halt(&mut c);
                self.sh.start(&mut c)?;
            }
        }
        if self.sh.wait_for(START, |_| true, || false).is_none() {
            let why = self.trouble().unwrap_or_else(|| "the phone sent no picture".into());
            return Err(Error::new(Code::CaptureLost, format!("can't record: {why}")));
        }
        let sound = order.audio.then(|| match *lock(&self.sh.sound) {
            Some(f) => (f.is_s16() && matches!(f.rate as u32, 44_100 | 48_000))
                .then_some(SoundFormat { rate: f.rate as u32, channels: f.channels }),
            // it comes with the first sound; every phone so far used this one
            None => Some(SoundFormat { rate: 48_000, channels: 2 }),
        });
        if matches!(sound, Some(None)) {
            return Err(Error::new(Code::DeviceError, "the phone's sound format can't be recorded; record without audio"));
        }
        let cant = |e: std::io::Error| Error::new(Code::BadRequest, format!("can't create {}: {e}", to.display()));
        // never over an existing file, and under its own name only when it is whole
        let notes = lock(&self.sh.ctl).config.notes.clone();
        let part = Part::create(to, notes.as_deref()).map_err(|e| match e {
            winbase::place::Fail::Bad(why) => Error::new(Code::BadRequest, why),
            winbase::place::Fail::Refused(why) => Error::new(Code::NotPermitted, why),
            winbase::place::Fail::Io(e) => cant(e),
        })?;
        let file = part.f.try_clone().map_err(cant)?;
        let (tap, rx) = Tap::new(&order);
        let tap = Arc::new(tap);
        let (t, path) = (tap.clone(), to.to_owned());
        let (ready, started) = sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("recorder".into())
            .spawn(move || record::run(rx, &t, &path, file, sound.flatten(), order.limits, ready))
            .map_err(|e| Error::new(Code::Internal, format!("can't start the recorder: {e}")))?;
        if let Err(e) = started.recv().unwrap_or_else(|_| Err("the recorder stopped unexpectedly".into())) {
            let _ = thread.join();
            return Err(Error::new(Code::DeviceError, e));
        }
        self.sh.tap.store(Some(tap.clone()));
        self.poke();
        *rec = Some(Recording { tap, thread, part, file: to.to_owned() });
        Ok(())
    }

    /// `cut`: QPC from which on nothing stays.
    fn end(&self, cut: Option<u64>) -> Result<Recorded> {
        let r = {
            let mut rec = lock(&self.sh.recording);
            let mut closing = lock(&self.sh.closing);
            let Some(r) = rec.take() else {
                // somebody else is closing it: he looks at this before and after
                if let (Some(at), Some(t)) = (cut, &*closing) {
                    t.cut.fetch_min(at, SeqCst);
                    return Err(Error::new(Code::BadRequest, "the recording is just being closed, and is cut"));
                }
                return Err(Error::new(Code::BadRequest, "no recording is running"));
            };
            *closing = Some(r.tap.clone());
            r
        };
        // first of all: whatever is written from now on, nothing after it stays
        if let Some(at) = cut {
            r.tap.cut.fetch_min(at, SeqCst);
        }
        // pictures that already came belong in it, and the one that shows now if the screen has just become public again
        self.poke();
        self.caught_up();
        let now = qpc();
        self.sh.tap.store(None);
        self.poke(); // so that the decode thread lets go of it
        let _ = r.tap.tx.send(if cut.is_some() { record::Item::Cut } else { record::Item::Stop(now) });
        lock(&self.sh.ctl).last_use = Instant::now();
        let done = r.thread.join();
        // from here on nobody can ask for a cut of it
        *lock(&self.sh.closing) = None;
        let cut = r.tap.cut.load(SeqCst);
        // what isn't kept is gone with `r.part`
        match done {
            // closed before the cut was asked for, as it had ended by itself, say
            Ok(Ok(done)) if r.tap.zero.saturating_add((done.seconds * freq() as f64) as u64) > cut.saturating_add(freq() / 1000) => {
                Err(Error::new(Code::PhoneLocked, "The phone may have been locked or off before the recording ended, and the file was closed already. It was deleted"))
            }
            Ok(Ok(mut done)) => {
                done.bytes = r.part.f.metadata().map_or(0, |m| m.len());
                let at = r.part.keep().map_err(|e| Error::new(Code::DeviceError, format!("The recording couldn't get its name {}: {e}. Nothing is left of it", r.file.display())))?;
                done.renamed = at.file_name() != r.file.file_name();
                if done.renamed {
                    done.file = at;
                }
                Ok(done)
            }
            Ok(Err(e)) => Err(Error::new(Code::DeviceError, if cut == u64::MAX { format!("{e}. Nothing is left of the recording") } else { e })),
            _ => Err(Error::new(Code::Internal, "the recorder stopped unexpectedly")),
        }
    }
}
