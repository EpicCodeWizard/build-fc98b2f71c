//! Gestures and typing for one phone. Reports go out one after the other, each once the radio
//! took the last; the only timers are the waits the phone itself needs ([`Tuning`]) and the
//! link's own beat for movements.
//!
//! Three locks, always taken in this order: `ops` for the length of a call, so gestures never mix;
//! `wire` for one report and the state it leaves behind; `dog` for the watchdog's alarm.
//! `release_all` takes only `wire`: it raises `epoch` first, and every report of a running call
//! checks that under the lock, so nothing can be pressed after the release.

use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use bt::hid::usage::{REPORT_ID_CONSUMER, REPORT_ID_KEYBOARD};
use bt::hid::touch::{self as glass, Glass};
use bt::hid::EncodedReport;
use phone::{Hands, Point, Typing};
use proto::*;
use smooth::finger::{Slop, Still};
use smooth::IosScroller;

use crate::beat;
use crate::any::{self, Units};
use crate::keys::{self, Layout, Stroke};
use crate::path::{eased, unturn, Path};
use crate::pointer::{self, LEFT};
use crate::tuning::{Way, GLOBE};
use crate::{Characters, Sink, Tuning};

mod held;
mod live;
mod touch;

/// A sleeping call looks this often whether it was aborted. The release itself never waits for it.
const ABORT_LOOK: Duration = Duration::from_millis(5);
/// Between tries to release when the radio refuses.
const RELEASE_RETRY: Duration = Duration::from_millis(500);
/// A hold may not come this close to the watchdog.
const HOLD_MARGIN: Duration = Duration::from_millis(500);
/// The most moves added to a flick whose last ones came late.
const MORE: u32 = 4;
/// The furthest one call scrolls, in points.
const SCROLL_MAX: f64 = 50_000.0;
const WHEEL_MAX: f64 = 6_000.0;
/// A stroke may end this close to the edge of the screen, in points.
const STROKE_END: f64 = 10.0;
/// Content a stroke has to be able to move, in points. With less room the start slides back.
const STROKE_LEAST: f64 = 40.0;
/// How far the pointer goes aside to be seen, in points.
const ASIDE: f64 = 12.0;
/// Let go slower than this, in points per second, and it hardly flings (measured: 250 not at all,
/// 500 does). Such a way is scrolled exactly instead.
const FLING_SLOWEST: f64 = 500.0;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What the phone was told last.
#[derive(Default)]
struct Wire {
    /// In the pointer's own axes. None before the first report.
    at: Option<Point>,
    buttons: u8,
    mods: u8,
    key: u8,
    consumer: u16,
    /// The unit of a character, held until the next one.
    unit: u16,
    /// A report failed, so anything may still be down.
    unsure: bool,
    button_since: Option<Instant>,
    key_since: Option<Instant>,
    /// Last pointer report, last move, and when the pointer follows again after waking.
    last: Option<Instant>,
    moved: Option<Instant>,
    awake: Option<Instant>,
    /// When the finger last lifted.
    lifted: Option<Instant>,
    nudged: bool,
    /// A finger that a `phone::Hold` keeps down.
    held: Option<held::Held>,
    /// The fingers of a touch screen.
    glass: Glass,
}

impl Wire {
    fn keys_down(&self) -> bool {
        self.mods != 0 || self.key != 0 || self.consumer != 0 || self.unit != 0
    }

    fn since(&self) -> Option<Instant> {
        [self.button_since, self.key_since].into_iter().flatten().min()
    }

    /// Before the report goes out: one that fails may have arrived.
    fn note_held(&mut self, now: Instant) {
        self.button_since = (self.buttons != 0 || self.glass.touched()).then(|| self.button_since.unwrap_or(now));
        // typing refreshes it: Shift stays down through a line of capitals
        self.key_since = self.keys_down().then_some(now);
    }

    fn pointer(&self) -> EncodedReport {
        let (x, y) = self.at.unwrap_or((0.5, 0.5));
        pointer::absolute(self.buttons, x, y, 0, 0)
    }

    fn keyboard(&self) -> EncodedReport {
        EncodedReport::new(REPORT_ID_KEYBOARD, vec![self.mods, 0, self.key, 0, 0, 0, 0, 0])
    }

    fn consumer(&self) -> EncodedReport {
        EncodedReport::new(REPORT_ID_CONSUMER, self.consumer.to_le_bytes().to_vec())
    }
}

#[derive(Default)]
struct Dog {
    alarm: Option<Instant>,
    stop: bool,
}

/// A system function with several ways to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum System {
    Home,
    AppSwitcher,
    Spotlight,
    Siri,
    Menu(SystemMenu),
}

impl System {
    fn named(what: &str) -> Option<System> {
        match what {
            "home" => Some(System::Home),
            "spotlight" => Some(System::Spotlight),
            "app_switcher" => Some(System::AppSwitcher),
            _ => None,
        }
    }

    fn ways(self, t: &mut Tuning) -> Option<&mut Vec<Way>> {
        Some(match self {
            System::Home => &mut t.home,
            System::AppSwitcher | System::Menu(SystemMenu::AppSwitcher) => &mut t.app_switcher,
            System::Spotlight => &mut t.spotlight,
            System::Siri => &mut t.siri,
            System::Menu(m) => &mut t.menu.iter_mut().find(|(i, _)| *i == m)?.1,
        })
    }
}

/// The last system call, and how many other ways were asked for since.
#[derive(Default)]
struct Tried {
    what: Option<System>,
    ways: usize,
    moved: bool,
    last: Option<System>,
}

struct Inner {
    sink: Arc<dyn Sink>,
    tuning: RwLock<Arc<Tuning>>,
    rotation: AtomicU8,
    epoch: AtomicU64,
    ops: Mutex<()>,
    wire: Mutex<Wire>,
    dog: Mutex<Dog>,
    bark: Condvar,
    tried: Mutex<Tried>,
    holds: AtomicU64,
    /// Between the turns of the last `roll`: asked for and real.
    gaps: Mutex<Vec<(Duration, Duration)>>,
    /// What is left of a person's turns of the wheel, and since when it counts its times.
    turns: Mutex<Option<(IosScroller, Instant)>>,
}

/// One phone's pointer and keyboard.
pub struct Hand {
    inner: Arc<Inner>,
    watchdog: Option<JoinHandle<()>>,
}

impl Hand {
    pub fn new(sink: Arc<dyn Sink>, tuning: Tuning) -> Hand {
        let inner = Arc::new(Inner {
            sink,
            tuning: RwLock::new(Arc::new(tuning)),
            rotation: AtomicU8::new(0),
            epoch: AtomicU64::new(0),
            ops: Mutex::default(),
            wire: Mutex::default(),
            dog: Mutex::default(),
            bark: Condvar::new(),
            tried: Mutex::default(),
            holds: AtomicU64::new(1),
            gaps: Mutex::default(),
            turns: Mutex::default(),
        });
        let i = inner.clone();
        // no input without it
        let watchdog = std::thread::Builder::new().name("input-watchdog".into()).spawn(move || i.watch()).expect("spawn the input watchdog");
        Hand { inner, watchdog: Some(watchdog) }
    }

    /// As it is now: `next_way` puts the way in use first. Save it for this phone.
    pub fn tuning(&self) -> Tuning {
        (*self.inner.tuning()).clone()
    }

    /// From the next call on.
    pub fn set_tuning(&self, t: Tuning) {
        *self.inner.tuning.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(t);
    }

    /// Like `key`, taking Ctrl and Cmd as swapped or not whatever the tuning says: to find out
    /// which one this phone needs (`Tuning::swap_ctrl_cmd`).
    pub fn key_as(&self, chord: &str, swapped: bool) -> Result<()> {
        let s = parse(chord)?;
        let mut op = self.inner.op()?;
        op.t = Arc::new(Tuning { swap_ctrl_cmd: Some(swapped), ..(*op.t).clone() });
        op.chord(s)?;
        op.done()
    }

    /// A finger is kept down by a `phone::Hold`.
    pub fn holding(&self) -> bool {
        lock(&self.inner.wire).held.is_some()
    }

    pub fn siri(&self) -> Result<()> {
        self.system_call(System::Siri)
    }

    fn system_call(&self, what: System) -> Result<()> {
        let way = what.ways(&mut self.tuning()).and_then(|w| w.first().cloned());
        let way = way.ok_or_else(|| bad("No key or gesture does this: it is only in the AssistiveTouch menu."))?;
        {
            let mut t = lock(&self.inner.tried);
            if t.what != Some(what) || !t.moved {
                *t = Tried { what: Some(what), ..Tried::default() };
            }
            t.moved = false;
            t.last = Some(what);
        }
        let op = self.inner.op()?;
        op.go_way(&way)?;
        op.done()
    }
}

impl Drop for Hand {
    fn drop(&mut self) {
        self.inner.release_all();
        lock(&self.inner.dog).stop = true;
        self.inner.bark.notify_all();
        if let Some(t) = self.watchdog.take() {
            let _ = t.join();
        }
    }
}

impl Inner {
    fn tuning(&self) -> Arc<Tuning> {
        self.tuning.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Starts a call. Calls that waited in line when `release_all` came fail too.
    fn op(&self) -> Result<Op<'_>> {
        let epoch = self.epoch.load(Ordering::SeqCst);
        self.begin(lock(&self.ops), epoch)
    }

    fn begin<'a>(&'a self, line: MutexGuard<'a, ()>, epoch: u64) -> Result<Op<'a>> {
        let op = Op { i: self, t: self.tuning(), epoch, _line: line, done: false };
        op.check()?;
        if lock(&self.wire).held.is_some() {
            op.done()?;
            return Err(Error::new(Code::PhoneBusy, "Another action holds a finger down. Nothing was sent."));
        }
        if !self.sink.ready() {
            return Err(Error::new(Code::PhoneNotReady, "The phone isn't connected to this PC's keyboard and pointer."));
        }
        Ok(op)
    }

    /// The beat of a movement: one report in each connection event, and no closer than measured.
    fn event(&self, t: &Tuning) -> Duration {
        self.sink.interval().unwrap_or_default().clamp(t.event, Duration::from_millis(100).max(t.event))
    }

    fn arm(&self, at: Instant) {
        let mut d = lock(&self.dog);
        if d.alarm.is_none_or(|a| at < a) {
            d.alarm = Some(at);
            self.bark.notify_all();
        }
    }

    /// Everything up, whoever pressed it.
    fn free(&self, w: &mut Wire) {
        self.quiet(w);
        // one or the other: the phone was told of no other
        let touch = self.sink.touches();
        let fingers = w.glass.touched() || w.unsure && touch;
        let (pointer, keyboard, consumer) = (w.buttons != 0 || w.unsure && !touch, w.mods != 0 || w.key != 0 || w.unsure, w.consumer != 0 || w.unsure);
        let unit = w.unit != 0 || w.unsure && self.sink.characters() == Characters::Taken;
        if !(pointer || keyboard || consumer || unit || fingers) {
            return;
        }
        let held = std::mem::take(&mut w.glass);
        (w.buttons, w.mods, w.key, w.consumer, w.unit) = (0, 0, 0, 0, 0);
        (w.button_since, w.key_since) = (None, None);
        // a phone that went away let go of everything itself
        w.unsure = self.sink.ready();
        if !w.unsure {
            return;
        }
        let mut ok = true;
        if fingers && touch {
            // the phone has to hear which fingers left, so they are kept until it did
            if self.sink.send(held.clone().lift()).is_err() {
                (w.glass, ok) = (held, false);
            }
            ok &= self.sink.send(glass::empty()).is_ok();
        }
        if keyboard {
            ok &= self.sink.send(w.keyboard()).is_ok();
        }
        if consumer {
            ok &= self.sink.send(w.consumer()).is_ok();
        }
        if unit {
            ok &= self.sink.send(any::unit(0)).is_ok();
        }
        if pointer && !touch {
            // after a long hold the first report may only wake the pointer
            let asleep = w.last.is_none_or(|t| t.elapsed() > self.tuning().wake_after);
            for _ in 0..1 + asleep as u8 {
                ok &= self.sink.send(w.pointer()).is_ok();
            }
            w.last = Some(Instant::now());
        }
        w.unsure = !ok;
        if !ok {
            self.arm(Instant::now() + RELEASE_RETRY);
        }
    }

    fn release_all(&self) {
        self.epoch.fetch_add(1, Ordering::SeqCst);
        *lock(&self.turns) = None;
        self.free(&mut lock(&self.wire));
    }

    fn watch(&self) {
        let mut d = lock(&self.dog);
        while !d.stop {
            let now = Instant::now();
            match d.alarm {
                None => d = self.bark.wait(d).unwrap_or_else(|e| e.into_inner()),
                Some(at) if at > now => d = self.bark.wait_timeout(d, at - now).unwrap_or_else(|e| e.into_inner()).0,
                Some(_) => {
                    d.alarm = None;
                    drop(d);
                    let max = self.tuning().max_hold;
                    let (unsure, due) = {
                        let w = lock(&self.wire);
                        (w.unsure, w.since().map(|s| s + max))
                    };
                    if unsure || due.is_some_and(|at| at <= Instant::now()) {
                        tracing::warn!("input was held too long, or a release failed: releasing everything");
                        self.release_all();
                    } else if let Some(at) = due {
                        self.arm(at);
                        self.heartbeat();
                    }
                    d = lock(&self.dog);
                }
            }
        }
    }
}

/// One running call. Dropped without `done`, by an error or a panic, it releases everything.
struct Op<'a> {
    i: &'a Inner,
    t: Arc<Tuning>,
    epoch: u64,
    _line: MutexGuard<'a, ()>,
    done: bool,
}

impl Drop for Op<'_> {
    fn drop(&mut self) {
        if !self.done {
            self.i.free(&mut lock(&self.i.wire));
        }
    }
}

impl beat::Clock for Op<'_> {
    fn now(&self) -> Instant {
        Instant::now()
    }
    fn until(&self, t: Instant) -> Result<()> {
        self.rest_until(t)
    }
}

impl Op<'_> {
    fn done(mut self) -> Result<()> {
        self.done = true;
        Ok(())
    }

    fn check(&self) -> Result<()> {
        if self.i.epoch.load(Ordering::SeqCst) == self.epoch { Ok(()) } else { Err(Error::new(Code::Cancelled, "Input was stopped and released.")) }
    }

    /// One change and the report that tells the phone.
    fn emit(&self, change: impl FnOnce(&mut Wire) -> EncodedReport) -> Result<()> {
        let mut w = lock(&self.i.wire);
        self.check()?;
        let r = change(&mut w);
        w.note_held(Instant::now());
        if let Some(s) = w.since() {
            self.i.arm(s + self.t.max_hold);
        }
        // stays set when `send` fails or panics
        let before = std::mem::replace(&mut w.unsure, true);
        self.i.sink.send(r)?;
        w.unsure = before;
        Ok(())
    }

    fn rest(&self, d: Duration) -> Result<()> {
        self.rest_until(Instant::now() + d)
    }

    fn rest_until(&self, end: Instant) -> Result<()> {
        loop {
            self.check()?;
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(());
            }
            std::thread::sleep(left.min(ABORT_LOOK));
        }
    }

    fn event(&self) -> Duration {
        self.i.event(&self.t)
    }

    /// From a place on the picture to the pointer's axes.
    fn axes(&self, (x, y): Point) -> Point {
        let turns = if self.t.axes_turn { 0 } else { self.i.rotation.load(Ordering::Relaxed) };
        unturn((x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)), turns)
    }

    fn place(&self, to: Point) -> Result<()> {
        // iOS still has the finger down for a while after the release: moving now slides it off a button
        let lifted = { let w = lock(&self.i.wire); w.lifted.filter(|_| w.buttons == 0 && w.at != Some(to)) };
        if let Some(t) = lifted {
            self.rest_until(t + self.t.linger)?;
            lock(&self.i.wire).lifted = None;
        }
        let (mut woke, mut moved) = (false, false);
        self.emit(|w| {
            let now = Instant::now();
            woke = w.last.is_none_or(|t| now - t > self.t.wake_after);
            moved = w.at != Some(to);
            (w.at, w.last) = (Some(to), Some(now));
            w.pointer()
        })?;
        // the phone's waits count from the delivery
        let mut w = lock(&self.i.wire);
        let now = Instant::now();
        w.last = Some(now);
        if woke {
            w.awake = Some(now + self.t.wake);
        }
        if moved {
            w.moved = Some(now);
        }
        if let Some(h) = &mut w.held {
            h.went(to, self.t.points);
        }
        Ok(())
    }

    /// Pointer at `to`, awake and at rest. Costs nothing when it is there already.
    fn go(&self, to: Point) -> Result<()> {
        let (idle, there) = {
            let w = lock(&self.i.wire);
            (w.last.is_none_or(|t| t.elapsed() > self.t.wake_after), w.at == Some(to))
        };
        if idle || !there {
            self.place(to)?;
        }
        // that report, or an earlier `nudge`, may only have woken it
        let awake = lock(&self.i.wire).awake;
        if let Some(awake) = awake {
            self.rest_until(awake)?;
            self.place(to)?;
            let mut w = lock(&self.i.wire);
            (w.awake, w.moved) = (None, w.last);
        }
        let moved = lock(&self.i.wire).moved;
        moved.map_or(Ok(()), |m| self.rest_until(m + self.t.settle.max(self.event() * 2)))
    }

    fn button(&self, buttons: u8) -> Result<()> {
        let mut again = false;
        self.emit(|w| {
            let now = Instant::now();
            // a pointer that slept through a long hold may miss the first report
            again = buttons == 0 && w.last.is_none_or(|t| now - t > self.t.wake_after);
            (w.buttons, w.last) = (buttons, Some(now));
            w.pointer()
        })?;
        if buttons == 0 {
            let mut w = lock(&self.i.wire);
            (w.lifted, w.held) = (Some(Instant::now()), None);
        }
        if again { self.emit(|w| w.pointer()) } else { Ok(()) }
    }

    /// A press left over from an earlier call would turn this one into a drag.
    fn lift(&self) -> Result<()> {
        if lock(&self.i.wire).buttons != 0 { self.button(0) } else { Ok(()) }
    }

    /// `path` in the pointer's axes. The finger is where the plan says at every report, evenly in
    /// time: when the link stalls the rest comes later, never in a jump.
    fn drag(&self, path: &Path, hold: Duration, took: Duration, rest: Duration) -> Result<()> {
        self.lift()?;
        self.go(path.at(0.0))?;
        self.button(LEFT)?;
        self.rest(hold)?;
        if path.at(1.0) != path.at(0.0) || !took.is_zero() {
            let event = self.event();
            let n = (took.as_micros() / event.as_micros()).max(2) as usize;
            let mut beat = Beat::new((took / n as u32).max(event));
            // when the last three moves arrived
            let mut took = [Instant::now(); 3];
            for i in 1..=n {
                beat.wait(self)?;
                self.place(path.at(eased(i, n, rest.is_zero())))?;
                took = [took[1], took[2], Instant::now()];
            }
            // sideways a row runs what lies behind it if the finger ends too near the side, so there it ends where it was told to
            let [w, h] = if self.i.rotation.load(Ordering::Relaxed) % 2 == 1 { [self.t.points.1, self.t.points.0] } else { [self.t.points.0, self.t.points.1] };
            let ((ax, ay), (bx, by)) = (path.at(0.0), path.at(1.0));
            let aside = (bx - ax).abs() * w > (by - ay).abs() * h * 0.5;
            if rest.is_zero() && !aside {
                // iOS takes the speed from the last moves, and one that came late looks slow: go on at the
                // same speed until two came in time
                let late = beat.every * 3 / 2;
                for more in 1..=MORE {
                    if took[2] - took[1] <= late && took[1] - took[0] <= late {
                        break;
                    }
                    beat.wait(self)?;
                    self.place(path.further(f64::from(more) / n as f64))?;
                    took = [took[1], took[2], Instant::now()];
                }
            }
            if !rest.is_zero() {
                self.rest(rest.saturating_sub(self.t.still))?;
                beat.every = event;
                for off in tremble(&self.t, rest.min(self.t.still), event) {
                    beat.wait(self)?;
                    self.place(path.past(off / self.t.points.0))?;
                }
                beat.wait(self)?;
            }
        } else {
            self.rest(rest)?;
        }
        // right after the last move. One report later is no better: both turned 100 of 108 pages, and on the phone's clock
        // both came 32 to 38 ms after it
        self.button(0)
    }

    /// Moves the content by `d` points along one axis of the picture (0: right, 1: down), with a
    /// finger that starts at `at`, in as many strokes as the screen needs.
    fn scroll(&self, at: Point, axis: usize, d: f64, fling: bool) -> Result<()> {
        let (w, h) = self.t.points;
        let size = if self.i.rotation.load(Ordering::Relaxed) % 2 == 1 { [h, w] } else { [w, h] };
        let edge = |i: usize| self.t.edge.min(size[i] / 4.0);
        let mut from = [at.0 * size[0], at.1 * size[1]];
        for (i, v) in from.iter_mut().enumerate() {
            *v = v.clamp(edge(i), size[i] - edge(i));
        }
        // the finger goes the other way
        let (dir, d, slop) = (-d.signum(), d.abs(), self.t.slop);
        let span = size[axis];
        let room = |s: f64| if dir < 0.0 { s - STROKE_END } else { span - STROKE_END - s };
        let least = slop + d.min(STROKE_LEAST);
        let s = &mut from[axis];
        if room(*s) < least {
            *s = (*s - dir * (least - room(*s))).clamp(edge(axis), span - edge(axis));
        }
        let room = room(*s);
        let place = |p: [f64; 2]| (p[0] / size[0], p[1] / size[1]);
        let stroke = |finger: f64, took: Duration, rest: Duration| {
            let mut to = from;
            to[axis] += finger;
            self.drag(&self.path(&[place(from), place(to)])?, Duration::ZERO, took, rest)
        };
        let (time, reach) = (self.t.fling_time.as_secs_f64(), self.t.fling_reach.as_secs_f64());
        let speed = (d + slop) / (time + reach);
        if fling && speed >= FLING_SLOWEST {
            let way = speed * time;
            let (way, time) = if way <= room { (way, time) } else { (room, (room * reach / (d + slop - room)).max(0.06)) };
            return stroke(dir * way, Duration::from_secs_f64(time), Duration::ZERO);
        }
        let n = (d / (room - slop).max(1.0)).ceil().max(1.0);
        for i in 0..n as u32 {
            if i > 0 {
                self.rest(self.t.stroke_gap)?;
            }
            stroke(Slop::new(slop).finger(dir * d / n), self.t.time_of(d / n), self.t.still)?;
        }
        Ok(())
    }

    /// Exactly these modifiers and this key down.
    fn hold(&self, mods: u8, key: u8) -> Result<()> {
        self.emit(|w| {
            (w.mods, w.key) = (self.t.bits(mods), key);
            w.keyboard()
        })
    }

    fn consumer(&self, usage: u16) -> Result<()> {
        self.emit(|w| {
            w.consumer = usage;
            w.consumer()
        })
    }

    /// iOS ignores a shortcut whose keys all go down in one report, and loses some sent too fast.
    fn chord(&self, s: Stroke) -> Result<()> {
        let hold = if s.usage == keys::CAPS_LOCK { self.t.caps_hold } else { Duration::ZERO };
        if s.mods == 0 {
            self.hold(0, s.usage)?;
            self.rest(hold)?;
            return self.hold(0, 0);
        }
        self.hold(s.mods, 0)?;
        self.rest(self.t.chord_step)?;
        self.hold(s.mods, s.usage)?;
        self.rest(self.t.chord_step.max(hold))?;
        self.hold(s.mods, 0)?;
        self.rest(self.t.chord_step)?;
        self.hold(0, 0)
    }

    /// Like one chord after the other, but the modifiers stay down between letters that share them.
    fn type_all(&self, strokes: &[Stroke], watch: &mut dyn FnMut(usize) -> Result<Typing>) -> Result<()> {
        let mut mods = 0;
        for (n, s) in strokes.iter().enumerate() {
            if s.mods != mods {
                mods = s.mods;
                self.hold(mods, 0)?;
                if mods != 0 {
                    self.rest(self.t.chord_step)?;
                }
            }
            for key in [s.usage, 0] {
                self.hold(mods, key)?;
                if mods != 0 {
                    self.rest(self.t.chord_step)?;
                }
            }
            while n + 1 < strokes.len() && watch(n + 1)? == Typing::ShowPointer {
                if std::mem::take(&mut mods) != 0 {
                    self.hold(0, 0)?;
                }
                self.show_pointer()?;
            }
        }
        if mods != 0 { self.hold(0, 0) } else { Ok(()) }
    }

    /// Aside and back, towards the middle: whoever sees the screen sees that.
    fn show_pointer(&self) -> Result<()> {
        let at = lock(&self.i.wire).at.unwrap_or(self.t.park);
        let by = ASIDE / self.t.points.0;
        self.go((if at.0 > 0.5 { at.0 - by } else { at.0 + by }, at.1))?;
        self.go(at)
    }

    /// One unit per connection event. A report that fails ends it: whether it arrived nobody knows, so
    /// nothing is ever sent a second time.
    fn type_units(&self, u: &Units, watch: &mut dyn FnMut(usize) -> Result<Typing>) -> Result<()> {
        let mut beat = Beat::new(self.event());
        let mut done = 0;
        for (v, after) in u.reports() {
            let sent = beat.wait(self).and_then(|()| {
                self.emit(|w| {
                    w.unit = v;
                    any::unit(v)
                })
            });
            if let Err(mut e) = sent {
                e.retryable = false;
                e.detail = format!("{} {} of {} characters arrived for sure, the next one maybe. Nothing is sent twice: look at the field.", e.detail, u.whole(done), u.chars());
                return Err(e);
            }
            let whole = u.whole(after);
            let news = whole > u.whole(done) && whole < u.chars();
            done = after;
            while news && watch(whole)? == Typing::ShowPointer {
                self.emit(|w| {
                    w.unit = 0;
                    any::unit(0)
                })?;
                self.show_pointer()?;
            }
        }
        Ok(())
    }

    fn go_way(&self, way: &Way) -> Result<()> {
        match way {
            Way::Chord(s) => self.chord(*s),
            Way::Consumer { usage, times } => {
                for n in 0..*times {
                    if n > 0 {
                        self.rest(self.t.consumer_gap)?;
                    }
                    self.consumer(*usage)?;
                    self.rest(self.t.consumer_press)?;
                    self.consumer(0)?;
                }
                Ok(())
            }
            Way::Globe(key) => {
                self.consumer(GLOBE)?;
                self.rest(self.t.globe_lead)?;
                self.hold(0, *key)?;
                self.rest(self.t.consumer_press)?;
                self.hold(0, 0)?;
                self.consumer(0)
            }
            Way::Drag { path, took, rest } => self.drag(&self.path(path)?, Duration::ZERO, *took, *rest),
        }
    }

    fn path(&self, points: &[Point]) -> Result<Path> {
        Path::new(points.iter().map(|p| self.axes(*p)).collect(), self.t.aspect()).ok_or_else(|| bad("A drag needs a path."))
    }

    /// The wheel by bursts of a known length.
    fn roll(&self, at: Point, down_pt: f64, right_pt: f64) -> Result<()> {
        self.lift()?;
        self.go(at)?;
        let (mut bursts, mut wheel) = (Vec::new(), Vec::new());
        for (upright, pt, sign) in [(true, down_pt, self.t.wheel.0), (false, right_pt, self.t.wheel.1)] {
            let turn = (pt.signum() as i32 * sign) as i8;
            for (n, gap, _) in self.t.split(pt.abs().min(WHEEL_MAX)) {
                bursts.push((n, gap));
                wheel.push(if upright { (turn, 0) } else { (0, turn) });
            }
        }
        let gaps = beat::turns(self, &bursts, self.t.burst_gap, self.event(), |k| {
            self.emit(|w| {
                w.last = Some(Instant::now());
                pointer::relative(true, 0, 0, 0, wheel[k].0, wheel[k].1)
            })
        })?;
        *lock(&self.i.gaps) = gaps;
        Ok(())
    }

    /// The wheel is a mouse of its own. How far it scrolls hangs on the time between its reports.
    fn wheel(&self, at: Point, down_pt: f64, right_pt: f64) -> Result<()> {
        self.lift()?;
        self.go(at)?;
        let pt = |d: f64, sign: i32| (d * sign as f64).clamp(-WHEEL_MAX, WHEEL_MAX) as f32;
        let mut s = IosScroller::new(self.t.wheel_speed as f32);
        s.add(pt(down_pt, self.t.wheel.0), pt(right_pt, self.t.wheel.1));
        let start = Instant::now();
        while s.pending() {
            self.rest_until(start + Duration::from_micros(s.ready_at()))?;
            if let Some(r) = s.next(start.elapsed().as_micros() as u64) {
                self.emit(|w| {
                    w.last = Some(Instant::now());
                    pointer::relative(true, 0, 0, 0, r.wheel, r.pan)
                })?;
            }
        }
        Ok(())
    }
}

/// How far off the reports before a quiet release are. They end in the very place, also where their count is odd.
fn tremble(t: &Tuning, time: Duration, event: Duration) -> Vec<f64> {
    let mut v: Vec<f64> = Still { tremble_pt: t.tremble, time: time.as_micros() as u64 }.offsets(event.as_micros() as u64).collect();
    if v.last().is_some_and(|off| *off != 0.0) {
        v.push(0.0);
    }
    v
}

/// When the reports of a movement go out: each so long after the one before really went. After a
/// stall the rest is late and never bunched up: iOS would take that for speed.
struct Beat {
    every: Duration,
    went: Instant,
}

impl Beat {
    fn new(every: Duration) -> Beat {
        Beat { every, went: Instant::now() }
    }

    fn wait(&mut self, op: &Op) -> Result<()> {
        op.rest_until(self.went + self.every)?;
        self.went = Instant::now();
        Ok(())
    }
}

fn bad(m: impl Into<String>) -> Error {
    Error::new(Code::BadRequest, m)
}

fn untypable(chars: &[char], why: &str) -> Error {
    let list: Vec<String> = chars.iter().map(|c| if c.is_control() || *c as u32 & 0xFFFE == 0xFFFE { format!("U+{:04X}", *c as u32) } else { c.to_string() }).collect();
    Error::new(Code::UntypableText, format!("The keyboard has no key for: {}. Nothing was typed.{why}", list.join(" ")))
}

fn real(p: &Point) -> Result<()> {
    if p.0.is_finite() && p.1.is_finite() { Ok(()) } else { Err(bad("The place is not a number.")) }
}

fn parse(chord: &str) -> Result<Stroke> {
    keys::chord(chord).ok_or_else(|| bad(format!("Unknown key: {chord}. Examples: return, esc, up, cmd+a.")))
}

impl Hands for Hand {
    fn ready(&self) -> bool {
        self.inner.sink.ready()
    }

    fn set_rotation(&self, quarter_turns: u8) {
        self.inner.rotation.store(quarter_turns % 4, Ordering::Relaxed);
    }

    fn point(&self, p: Point) -> Result<()> {
        real(&p)?;
        let op = self.inner.op()?;
        op.go(op.axes(p))?;
        op.done()
    }

    fn tap(&self, p: Point, count: u32) -> Result<()> {
        real(&p)?;
        if !(1..=10).contains(&count) {
            return Err(bad("A tap needs a count from 1 to 10."));
        }
        let op = self.inner.op()?;
        op.lift()?;
        op.go(op.axes(p))?;
        for n in 0..count {
            if n > 0 {
                op.rest(op.t.tap_gap)?;
            }
            op.button(LEFT)?;
            op.rest(op.t.press)?;
            op.button(0)?;
        }
        op.done()
    }

    fn press(&self, p: Point) -> Result<()> {
        real(&p)?;
        let op = self.inner.op()?;
        op.lift()?;
        op.go(op.axes(p))?;
        op.button(LEFT)?;
        op.done()
    }

    fn release(&self) -> Result<()> {
        let op = self.inner.op()?;
        op.lift()?;
        op.done()
    }

    fn long_press(&self, p: Point, hold: Duration) -> Result<()> {
        self.drag(&[p], hold, Duration::ZERO, Duration::ZERO)
    }

    fn drag(&self, path: &[Point], hold: Duration, took: Duration, rest: Duration) -> Result<()> {
        path.iter().try_for_each(real)?;
        if path.is_empty() {
            return Err(bad("A drag needs a path."));
        }
        let max = self.inner.tuning().max_hold.saturating_sub(HOLD_MARGIN);
        if hold.saturating_add(took).saturating_add(rest) > max {
            return Err(bad(format!("The finger can stay down for at most {:.1} seconds.", max.as_secs_f32())));
        }
        let op = self.inner.op()?;
        op.drag(&op.path(path)?, hold, took, rest)?;
        op.done()
    }

    fn scroll(&self, p: Point, dx_pt: f64, dy_pt: f64, fling: bool) -> Result<()> {
        real(&p)?;
        real(&(dx_pt, dy_pt))?;
        if dx_pt.abs().max(dy_pt.abs()) > SCROLL_MAX {
            return Err(bad(format!("A scroll can go at most {SCROLL_MAX} points.")));
        }
        let op = self.inner.op()?;
        // one after the other: many views lock to the first axis
        for (axis, d) in [(1, dy_pt), (0, dx_pt)] {
            if d != 0.0 {
                op.scroll(p, axis, d, fling)?;
            }
        }
        op.done()
    }

    fn wheel(&self, p: Point, down: i32, right: i32) -> Result<()> {
        real(&p)?;
        let op = self.inner.op()?;
        op.wheel(op.axes(p), down as f64 * op.t.notch, right as f64 * op.t.notch)?;
        op.done()
    }

    fn roll(&self, p: Point, dx_pt: f64, dy_pt: f64) -> Result<()> {
        real(&p)?;
        real(&(dx_pt, dy_pt))?;
        let op = self.inner.op()?;
        op.roll(op.axes(p), dy_pt, dx_pt)?;
        op.done()
    }

    fn park(&self) -> Result<()> {
        let op = self.inner.op()?;
        let leave = {
            let w = lock(&op.i.wire);
            w.buttons != 0 || w.last.is_none_or(|t| t.elapsed() > op.t.hidden_after)
        };
        // moving a hidden pointer would show it
        if !leave {
            op.place(op.axes(op.t.park))?;
        }
        op.done()
    }

    fn text(&self, s: &str) -> Result<()> {
        self.text_watched(s, &mut |_| Ok(Typing::GoOn))
    }

    fn text_watched(&self, s: &str, watch: &mut dyn FnMut(usize) -> Result<Typing>) -> Result<()> {
        let t = self.inner.tuning();
        let layout = Layout::named(&t.layout).ok_or_else(|| bad(format!("Unknown keyboard layout: {}.", t.layout)))?;
        // one way for the whole text: two would mix up what an input method makes of it
        let missing = match layout.strokes(s) {
            Ok(strokes) => {
                let op = self.inner.op()?;
                op.type_all(&strokes, watch)?;
                return op.done();
            }
            Err(missing) => missing,
        };
        let why = match (self.inner.sink.characters(), t.unicode) {
            (Characters::Taken, Some(true)) => {
                let units = any::Units::of(s).map_err(|bad| untypable(&bad, ""))?;
                let op = self.inner.op()?;
                op.type_units(&units, watch)?;
                return op.done();
            }
            (Characters::Taken, None) => " Other characters haven't been tried on this phone yet.",
            (Characters::Taken, Some(false)) => " This phone doesn't take other characters.",
            (Characters::NotTaken, _) => " The phone hasn't taken the part of our keyboard for other characters. Forgetting this PC in its Bluetooth settings and pairing again may help.",
            (Characters::Off, _) => "",
        };
        Err(untypable(&missing, why))
    }

    fn key(&self, chord: &str) -> Result<()> {
        let s = parse(chord)?;
        let op = self.inner.op()?;
        op.chord(s)?;
        op.done()
    }

    fn home(&self) -> Result<()> {
        self.system_call(System::Home)
    }

    fn spotlight(&self) -> Result<()> {
        self.system_call(System::Spotlight)
    }

    fn app_switcher(&self) -> Result<()> {
        self.system_call(System::AppSwitcher)
    }

    fn system(&self, item: SystemMenu) -> Result<()> {
        self.system_call(if item == SystemMenu::AppSwitcher { System::AppSwitcher } else { System::Menu(item) })
    }

    fn next_way(&self) -> bool {
        let mut tried = lock(&self.inner.tried);
        let Some(what) = tried.what else { return false };
        let mut t = self.inner.tuning.write().unwrap_or_else(|e| e.into_inner());
        let Some(ways) = what.ways(Arc::make_mut(&mut t)).filter(|w| !w.is_empty()) else { return false };
        ways.rotate_left(1);
        tried.ways += 1;
        // all the way round: the first one is back in front
        let more = tried.ways < ways.len();
        if more {
            tried.moved = true;
        } else {
            *tried = Tried { last: tried.last, ..Tried::default() };
        }
        more
    }

    fn gaps(&self) -> Vec<(Duration, Duration)> {
        lock(&self.inner.gaps).clone()
    }

    fn way(&self, what: &str) -> phone::Way {
        let Some(what) = System::named(what).or(lock(&self.inner.tried).last) else { return phone::Way::First };
        let mut t = self.tuning();
        let first = |t: &mut Tuning| what.ways(t).and_then(|w| w.first().cloned());
        match (first(&mut t), first(&mut t.built_in())) {
            (a, b) if a == b => phone::Way::First,
            (Some(Way::Drag { .. }), _) => phone::Way::Gesture,
            _ => phone::Way::Key,
        }
    }

    fn forget_way(&self, what: &str) {
        let mut tried = lock(&self.inner.tried);
        let Some(what) = System::named(what).or(tried.last) else { return };
        let mut t = self.inner.tuning.write().unwrap_or_else(|e| e.into_inner());
        let mut new = t.built_in();
        if let (Some(w), Some(n)) = (what.ways(Arc::make_mut(&mut t)), what.ways(&mut new)) {
            std::mem::swap(w, n);
        }
        *tried = Tried { last: tried.last, ..Tried::default() };
    }

    fn keyboard(&self, mode: KeyboardMode) -> Result<()> {
        let i = &*self.inner;
        let epoch = i.epoch.load(Ordering::SeqCst);
        let line = lock(&i.ops);
        i.free(&mut lock(&i.wire));
        i.sink.attach(mode == KeyboardMode::Attach)?;
        // the pointer has to be woken again
        *lock(&i.wire) = Wire::default();
        if mode == KeyboardMode::Detach {
            return Ok(());
        }
        let op = Op { i, t: i.tuning(), epoch, _line: line, done: false };
        let end = Instant::now() + op.t.attach_wait;
        while !i.sink.ready() {
            if Instant::now() >= end {
                let mut e = Error::new(Code::PhoneNotReady, "The phone didn't connect to the keyboard again yet.");
                e.retryable = true;
                return Err(e);
            }
            op.rest(ABORT_LOOK)?;
        }
        op.done()
    }

    fn release_all(&self) {
        self.inner.release_all();
    }

    fn nudge(&self) -> Result<()> {
        let i = &*self.inner;
        let epoch = i.epoch.load(Ordering::SeqCst);
        if lock(&i.wire).held.is_some() {
            return Ok(());
        }
        let line = match i.ops.try_lock() {
            Ok(l) => l,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            // a call that runs keeps the phone awake by itself
            Err(std::sync::TryLockError::WouldBlock) => return Ok(()),
        };
        let op = i.begin(line, epoch)?;
        let (at, back) = {
            let mut w = lock(&i.wire);
            w.nudged = !w.nudged;
            (w.at.unwrap_or(op.t.park), !w.nudged)
        };
        // away from the edge it may sit on, and back the next time
        let by = if (at.0 < 0.5) != back { op.t.nudge } else { -op.t.nudge };
        op.place(((at.0 + by).clamp(0.0, 1.0), at.1))?;
        op.done()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use bt::hid::report_map::ABS_MAX;

    use bt::hid::usage::{REPORT_ID_MOUSE, REPORT_ID_RELATIVE};
    use phone::{Fingers, Live};

    use super::*;

    /// Records what arrives, and when.
    #[derive(Default)]
    struct Fake {
        got: Mutex<Vec<(Instant, EncodedReport)>>,
        gone: AtomicBool,
        /// Fail this many sends from now.
        fail: AtomicU64,
        panic: AtomicBool,
        stall: Mutex<Option<(usize, Duration)>>,
        detached: AtomicBool,
        touch: AtomicBool,
        chars: AtomicU8,
    }

    impl Sink for Fake {
        fn send(&self, r: EncodedReport) -> Result<()> {
            assert!(!self.panic.swap(false, Ordering::SeqCst), "the sink breaks");
            if self.fail.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1)).is_ok() {
                return Err(Error::new(Code::PhoneNotReady, "refused"));
            }
            let n = {
                let mut g = lock(&self.got);
                g.push((Instant::now(), r));
                g.len()
            };
            if let Some((at, d)) = *lock(&self.stall) {
                if n == at {
                    std::thread::sleep(d);
                }
            }
            Ok(())
        }
        fn ready(&self) -> bool {
            !self.gone.load(Ordering::SeqCst) && !self.detached.load(Ordering::SeqCst)
        }
        fn touches(&self) -> bool {
            self.touch.load(Ordering::SeqCst)
        }
        fn characters(&self) -> Characters {
            [Characters::Off, Characters::NotTaken, Characters::Taken][self.chars.load(Ordering::SeqCst) as usize]
        }
        fn interval(&self) -> Option<Duration> {
            Some(ms(10))
        }
        fn attach(&self, on: bool) -> Result<()> {
            self.detached.store(!on, Ordering::SeqCst);
            Ok(())
        }
    }

    impl Fake {
        fn take(&self) -> Vec<(Instant, EncodedReport)> {
            std::mem::take(&mut lock(&self.got))
        }
        /// `k` mods key, `c` usage, `p` buttons x y (in thousandths) wheel pan.
        fn said(&self) -> Vec<String> {
            self.take().iter().map(|(_, r)| say(r)).collect()
        }
    }

    fn say(r: &EncodedReport) -> String {
        let p = &r.payload;
        match r.report_id {
            REPORT_ID_KEYBOARD => format!("k {:x} {:x}", p[0], p[2]),
            REPORT_ID_CONSUMER => format!("c {:x}", u16::from_le_bytes([p[0], p[1]])),
            5 => format!("u {:x}", u16::from_le_bytes([p[0], p[1]])),
            _ => {
                let (x, y) = xy(r);
                format!("p{} {:.0} {:.0} {} {}", p[0], x * 1000.0, y * 1000.0, p[5] as i8, p[6] as i8)
            }
        }
    }

    fn xy(r: &EncodedReport) -> Point {
        let at = |i| u16::from_le_bytes([r.payload[i], r.payload[i + 1]]) as f64 / ABS_MAX as f64;
        (at(1), at(3))
    }

    fn ms(v: u64) -> Duration {
        Duration::from_millis(v)
    }

    fn quick() -> Tuning {
        Tuning {
            settle: ms(4),
            event: ms(10),
            press: ms(3),
            linger: ms(3),
            tap_gap: ms(3),
            wake: ms(6),
            chord_step: ms(2),
            consumer_press: ms(2),
            globe_lead: ms(2),
            consumer_gap: ms(2),
            caps_hold: ms(20),
            ..Tuning::default()
        }
    }

    fn hand(t: Tuning) -> (Arc<Fake>, Hand) {
        let f = Arc::new(Fake::default());
        (f.clone(), Hand::new(f, t))
    }

    /// Awake and with nothing recorded.
    fn warm(t: Tuning) -> (Arc<Fake>, Hand) {
        let (f, h) = hand(t);
        h.point((0.5, 0.5)).unwrap();
        f.take();
        (f, h)
    }

    fn all_up(f: &Fake) -> bool {
        let last = |id: u8| lock(&f.got).iter().rev().find(|(_, r)| r.report_id == id).map(|(_, r)| r.payload.clone());
        last(REPORT_ID_KEYBOARD).is_none_or(|p| p[0] == 0 && p[2] == 0) && last(REPORT_ID_CONSUMER).is_none_or(|p| p == [0, 0]) && last(2).is_none_or(|p| p[0] == 0)
    }

    #[test]
    fn a_tap_wakes_the_pointer_then_settles_and_presses() {
        let (f, h) = hand(quick());
        h.tap((0.25, 0.75), 1).unwrap();
        let g = f.take();
        assert_eq!(g.iter().map(|(_, r)| say(r)).collect::<Vec<_>>(), ["p0 250 750 0 0", "p0 250 750 0 0", "p1 250 750 0 0", "p0 250 750 0 0"]);
        assert!(g[1].0 - g[0].0 >= ms(6), "waking");
        assert!(g[2].0 - g[1].0 >= ms(20), "settling: two events");
        assert!(g[3].0 - g[2].0 >= ms(3), "pressing");
        // awake now, and already there
        h.tap((0.25, 0.75), 2).unwrap();
        assert_eq!(f.said().len(), 4, "only the button");
        h.tap((0.3, 0.3), 1).unwrap();
        assert_eq!(f.said().len(), 3);
        for bad in [h.tap((f64::NAN, 0.0), 1), h.tap((0.0, 0.0), 0)] {
            assert_eq!(bad.unwrap_err().code, Code::BadRequest);
        }
        h.tap((-5.0, 7.0), 1).unwrap();
        assert_eq!(f.said()[0], "p0 0 1000 0 0");
    }

    #[test]
    fn a_slow_delivery_does_not_shorten_the_wait_before_the_press() {
        let (f, h) = warm(quick());
        *lock(&f.stall) = Some((1, ms(60)));
        h.tap((0.2, 0.2), 1).unwrap();
        let g = f.take();
        assert!(g[1].0 - g[0].0 >= ms(80), "60 on the way and two events after it");
    }

    #[test]
    fn press_moves_and_release_are_one_drag() {
        let (f, h) = warm(quick());
        h.press((0.1, 0.1)).unwrap();
        h.point((0.2, 0.2)).unwrap();
        h.release().unwrap();
        assert_eq!(f.said(), ["p0 100 100 0 0", "p1 100 100 0 0", "p1 200 200 0 0", "p0 200 200 0 0"]);
        h.release().unwrap();
        assert!(f.said().is_empty(), "nothing held");
        // a tap after a forgotten press is a tap
        h.press((0.1, 0.1)).unwrap();
        f.take();
        h.tap((0.4, 0.4), 1).unwrap();
        assert_eq!(f.said()[..2], ["p0 100 100 0 0", "p0 400 400 0 0"]);
    }

    /// Fractions of the way moved in each report while the button is down.
    fn moves(g: &[(Instant, EncodedReport)]) -> Vec<f64> {
        let down: Vec<f64> = g.iter().filter(|(_, r)| r.payload[0] == 1).map(|(_, r)| xy(r).1).collect();
        down.windows(2).map(|w| w[0] - w[1]).collect()
    }

    #[test]
    fn a_flick_is_even_and_lets_go_at_its_speed() {
        let (f, h) = warm(quick());
        h.drag(&[(0.5, 0.9), (0.5, 0.3)], ms(0), ms(200), ms(0)).unwrap();
        let g = f.take();
        let m = moves(&g);
        assert_eq!(m.len(), 20, "one report per 10 ms event");
        assert!((m.iter().sum::<f64>() - 0.6).abs() < 1e-3);
        for v in &m[17..] {
            assert!((v - 0.03).abs() < 1e-4, "0.6 in 200 ms is 0.03 per event, got {v}");
        }
        assert!(m.iter().all(|v| *v > 0.0 && *v < 0.042));
        let (moved, up) = (&g[g.len() - 2], &g[g.len() - 1]);
        assert_eq!((up.1.payload[0], xy(&up.1)), (0, xy(&moved.1)));
                let took = moved.0 - g.iter().find(|(_, r)| r.payload[0] == 1).unwrap().0;
        assert!(took >= ms(190), "{took:?}");
    }

    #[test]
    fn a_stall_delays_the_drag_and_makes_no_jump() {
        let (f, h) = warm(quick());
        *lock(&f.stall) = Some((9, ms(80)));
        h.drag(&[(0.5, 0.9), (0.5, 0.3)], ms(0), ms(200), ms(0)).unwrap();
        let g = f.take();
        assert!(moves(&g).iter().all(|v| *v < 0.042));
        let gaps: Vec<Duration> = g.windows(2).map(|w| w[1].0 - w[0].0).collect();
        assert!(gaps[9..19].iter().all(|d| *d >= ms(7)), "no burst after it: {gaps:?}");
    }

    #[test]
    fn a_flick_whose_last_move_came_late_goes_on_at_its_speed() {
        for at in [19, 20, 21] {
            let (f, h) = warm(quick());
            // counted from the place, then the press: the last of 20 moves is the 22nd
            *lock(&f.stall) = Some((at + 1, ms(90)));
            h.drag(&[(0.5, 0.9), (0.5, 0.5)], ms(0), ms(200), ms(0)).unwrap();
            let g = f.take();
            let (m, n) = (moves(&g), g.len());
            assert!(m.iter().all(|v| *v < 0.03), "{at}: {m:?}");
            // what iOS sees at the end: two moves at 0.4 in 200 ms, each in its own event
            assert!(m[m.len() - 2..].iter().all(|v| (v - 0.02).abs() < 1e-3), "{at}: {m:?}");
            assert!(g[n - 2].0 - g[n - 3].0 < ms(40) && g[n - 1].1.payload[0] == 0);
            assert!(m.len() <= 20 + MORE as usize);
        }
    }

    /// The end of one sideways is where rows run what lies behind them, and it was checked: nothing goes past it.
    #[test]
    fn a_flick_to_the_side_ends_where_it_was_told_to() {
        for at in 15..22 {
            let (f, h) = warm(quick());
            *lock(&f.stall) = Some((at, ms(90)));
            h.drag(&[(0.85, 0.5), (0.35, 0.5)], ms(0), ms(200), ms(0)).unwrap();
            let x: Vec<f64> = f.take().iter().filter(|(_, r)| r.payload[0] == 1).map(|(_, r)| xy(r).0).collect();
            let (first, near) = (x[0], x.iter().copied().fold(1.0, f64::min));
            assert!((first - 0.85).abs() < 1e-3 && (near - 0.35).abs() < 1e-3 && *x.last().unwrap() == near, "{at}: {x:?}");
        }
    }

    /// Whoever watches is told what is out for certain, the pointer moves only with every key up, and an error ends it there.
    #[test]
    fn a_watched_text_stops_where_it_is_told_to() {
        for text in ["abCDEfgh", "üü👍漢字aab"] {
            let (f, h) = warm(quick());
            f.chars.store(2, Ordering::SeqCst);
            h.set_tuning(Tuning { unicode: Some(true), ..h.tuning() });
            let (mut told, mut shown) = (Vec::new(), false);
            let r = h.text_watched(text, &mut |n| {
                told.push(n);
                match n {
                    4 if !std::mem::replace(&mut shown, true) => Ok(Typing::ShowPointer),
                    6 => Err(bad("stop")),
                    _ => Ok(Typing::GoOn),
                }
            });
            assert_eq!(r.unwrap_err().detail, "stop");
            assert_eq!(told, [1, 2, 3, 4, 4, 5, 6], "{text}");
            let said = f.said();
            let first = said.iter().position(|s| s.starts_with('p')).unwrap();
            // neither a key nor Shift
            assert!(["k 0 0", "u 0"].contains(&&*said[first - 1]), "{text}: {said:?}");
            assert_eq!(said.iter().filter(|s| s.starts_with('p')).count(), 2, "{text}: {said:?}");
            assert!(["k 0 0", "u 0"].contains(&&**said.last().unwrap()), "{text}: {said:?}");
            // it is told that nothing follows the last one, so nobody asks there
            let (mut n, h2) = (0, warm(quick()).1);
            h2.text_watched("abc", &mut |k| { n = k; Ok(Typing::GoOn) }).unwrap();
            assert_eq!(n, 2);
        }
    }

    /// For the simulated phone: `SWIPES_OUT=file cargo test -p input --lib -- --ignored write_swipes`
    #[test]
    #[ignore]
    fn write_swipes() {
        use std::io::Write;
        let mut out = std::fs::File::create(std::env::var("SWIPES_OUT").unwrap()).unwrap();
        // as the observer asks for them: half the screen in 200 ms, from the middle; and shorter
        for (name, dx, dy) in [("up", 0.0, -1.0), ("down", 0.0, 1.0), ("left", -1.0, 0.0), ("right", 1.0, 0.0)] {
            for far in [0.15, 0.3, 0.5, 0.8] {
                for stall in 0..6usize {
                    let (f, h) = warm(Tuning::for_screen(1284, 2778));
                    *lock(&f.stall) = (stall > 0).then(|| (3 + stall * 3, ms(120)));
                    let (a, b) = ((0.5 - dx * far / 2.0, 0.5 - dy * far / 2.0), (0.5 + dx * far / 2.0, 0.5 + dy * far / 2.0));
                    h.drag(&[a, b], ms(0), ms(200), ms(0)).unwrap();
                    let g = f.take();
                    write!(out, "{name} {far} {stall}").unwrap();
                    for (t, r) in &g {
                        let (x, y) = xy(r);
                        write!(out, " {} {:.3} {:.3} {}", (*t - g[0].0).as_micros(), x * 428.0, y * 926.0, r.payload[0]).unwrap();
                    }
                    writeln!(out).unwrap();
                }
            }
        }
    }

    #[test]
    fn a_drag_holds_moves_and_rests() {
        let (f, h) = warm(quick());
        h.drag(&[(0.1, 0.5), (0.5, 0.5), (0.5, 0.7)], ms(40), ms(100), ms(40)).unwrap();
        let g = f.take();
        let down = g.iter().position(|(_, r)| r.payload[0] == 1).unwrap();
        assert!(g[down + 1].0 - g[down].0 >= ms(45));
        let n = g.len();
        let there = g.iter().position(|(_, r)| say(r) == "p1 500 700 0 0").unwrap();
        assert!(g[n - 1].0 - g[there].0 >= ms(40));
        assert!(n - there > 4, "trembles before it lets go");
        assert_eq!(say(&g[n - 1].1), "p0 500 700 0 0");
        h.long_press((0.5, 0.7), ms(30)).unwrap();
        let g = f.take();
        assert_eq!(g.len(), 2);
        assert!(g[1].0 - g[0].0 >= ms(30));
        assert_eq!(h.drag(&[], ms(0), ms(0), ms(0)).unwrap_err().code, Code::BadRequest);
        assert_eq!(h.long_press((0.5, 0.5), ms(9_800)).unwrap_err().code, Code::BadRequest);
        assert!(f.take().is_empty());
        // no time at all still ends in the right place
        h.drag(&[(0.1, 0.1), (0.2, 0.2)], ms(0), ms(0), ms(0)).unwrap();
        assert_eq!(f.said().last().unwrap(), "p0 200 200 0 0");
    }

    #[test]
    fn turned_pictures_and_edge_gestures() {
        let (f, h) = warm(quick());
        for (turns, want) in [(1, "p0 200 900 0 0"), (2, "p0 900 800 0 0"), (3, "p0 800 100 0 0"), (4, "p0 100 200 0 0")] {
            h.set_rotation(turns);
            h.point((0.1, 0.2)).unwrap();
            assert_eq!(f.said(), [want], "{turns}");
        }
        // the bottom edge of the turned picture
        h.set_rotation(1);
        h.set_tuning(Tuning { home: vec![Way::Drag { path: vec![(0.5, 1.0), (0.5, 0.55)], took: ms(60), rest: ms(0) }], ..quick() });
        h.home().unwrap();
        let s = f.said();
        assert_eq!((s[0].as_str(), s.last().unwrap().as_str()), ("p0 1000 500 0 0", "p0 550 500 0 0"));
    }

    /// At the same edge of the picture however it is turned: that is where the pointer is taken to be afterwards, and where it
    /// passes on its way there.
    #[test]
    fn a_turned_picture_has_its_pointer_parked_at_the_same_edge() {
        let (f, h) = warm(quick());
        for (turns, want) in [(0, "p0 1000 500 0 0"), (1, "p0 500 0 0 0"), (2, "p0 0 500 0 0"), (3, "p0 500 1000 0 0")] {
            h.set_rotation(turns);
            h.point((0.3, 0.3)).unwrap();
            f.take();
            h.park().unwrap();
            assert_eq!(f.said(), [want], "{turns}");
        }
    }

    /// Every stroke: from, to (before the tremble), and all its reports, in points of an upright screen.
    fn strokes(t: &Tuning, g: &[(Instant, EncodedReport)]) -> Vec<Vec<(Instant, f64, f64)>> {
        let mut out: Vec<Vec<(Instant, f64, f64)>> = Vec::new();
        let mut down = false;
        for (at, r) in g {
            if r.payload[0] == 1 {
                if !down {
                    out.push(Vec::new());
                }
                let (x, y) = xy(r);
                out.last_mut().unwrap().push((*at, x * t.points.0, y * t.points.1));
            }
            down = r.payload[0] == 1;
        }
        out
    }

    /// The defaults for a screen, with only the waits that don't matter cut.
    fn screen(w: u32, h: u32) -> Tuning {
        Tuning { wake: ms(5), stroke_gap: ms(5), ..Tuning::for_screen(w, h) }
    }

    #[test]
    fn a_scroll_is_exact_even_and_ends_without_speed() {
        // SE 3, 14 Plus, 16 Pro Max
        for (w, h) in [(750, 1334), (1284, 2778), (1320, 2868)] {
            let t = screen(w, h);
            let (f, hd) = warm(t.clone());
            for d in [1.0, 100.0, -250.0] {
                f.take();
                hd.scroll((0.5, 0.5), 0.0, d, false).unwrap();
                let g = f.take();
                let s = strokes(&t, &g);
                assert_eq!(s.len(), 1, "{w}: {d}");
                let s = &s[0];
                let ys: Vec<f64> = s.iter().map(|p| p.2).collect();
                let n = ys.len();
                // 90 ms of 15 ms events at the end
                let end = ys[n - 7];
                assert!((ys[0] - end - (d + 10.0 * d.signum())).abs() < 0.05, "{w}: {d} went {}", ys[0] - end);
                for (i, y) in ys[n - 6..].iter().enumerate() {
                    let off = if i % 2 == 0 { 0.3 } else { 0.0 };
                    assert!(((y - end).abs() - off).abs() < 0.05, "tremble {i}: {}", y - end);
                }
                assert!(ys[..n - 6].windows(2).all(|w| (w[0] - w[1]) * d.signum() >= 0.0), "one way");
                assert!(s.windows(2).all(|w| w[1].0 - w[0].0 >= ms(12)), "one per event");
                assert!(s.iter().all(|p| p.1 == s[0].1));
                assert!(all_up(&f));
            }
        }
    }

    #[test]
    fn a_long_scroll_takes_strokes_that_stay_on_the_screen() {
        let t = screen(750, 1334);
        let (f, h) = warm(t.clone());
        // from the very edge: started inside
        for (p, d) in [((0.5, 1.0), 1500.0), ((0.5, 0.0), 300.0), ((0.0, 0.9), -900.0)] {
            f.take();
            h.scroll(p, 0.0, d, false).unwrap();
            let s = strokes(&t, &f.take());
            assert!(s.len() > 1);
            let total: f64 = s.iter().map(|s| s[0].2 - s[s.len() - 7].2 - 10.0 * d.signum()).sum();
            assert!((total - d).abs() < 0.3, "{total} for {d}");
            for s in &s {
                assert!(s[0].2 >= 39.9 && s[0].2 <= t.points.1 - 39.9 && s[0].1 >= 39.9, "{:?}", s[0]);
                assert!(s.iter().all(|p| p.2 > 9.0 && p.2 < t.points.1 - 9.0));
            }
        }
        assert!(h.scroll((0.5, 0.5), 0.0, 1e9, false).is_err() && h.scroll((0.5, 0.5), f64::NAN, 0.0, false).is_err());
        f.take();
        h.scroll((0.5, 0.5), 0.0, 0.0, false).unwrap();
        assert!(f.take().is_empty());
    }

    #[test]
    fn sideways_turned_and_flung() {
        let t = screen(1179, 2556);
        let (f, h) = warm(t.clone());
        h.scroll((0.5, 0.5), 100.0, 0.0, false).unwrap();
        let s = strokes(&t, &f.take());
        assert!((s[0][0].1 - s[0][s[0].len() - 7].1 - 110.0).abs() < 0.05);
        // content further down on a picture turned clockwise: along the phone's width
        h.set_rotation(1);
        h.scroll((0.5, 0.5), 0.0, 100.0, false).unwrap();
        let s = strokes(&t, &f.take());
        assert!((s[0][0].1 - s[0][s[0].len() - 7].1 - 110.0).abs() < 0.05, "{:?}", s[0]);
        h.set_rotation(0);
        h.scroll((0.5, 0.7), 0.0, 1000.0, true).unwrap();
        let g = f.take();
        let s = &strokes(&t, &g)[0];
        let v: Vec<f64> = s.windows(2).map(|w| w[0].2 - w[1].2).collect();
        let last = v[v.len() - 1];
        // too short for a fling: exact
        h.scroll((0.5, 0.7), 0.0, 200.0, true).unwrap();
        let e = strokes(&t, &f.take());
        assert!((e[0][0].2 - e[0][e[0].len() - 7].2 - 210.0).abs() < 0.05);
        assert!(v[v.len() - 3..].iter().all(|x| (x - last).abs() < 0.1), "no tremble: {v:?}");
        let run = last / 0.015 * 0.499;
        let went = s[0].2 - s[s.len() - 1].2 - 10.0;
        assert!((went + run - 1000.0).abs() < 25.0, "{went} + {run}");
    }

    #[test]
    fn a_scroll_stops_in_the_middle() {
        let (f, h) = warm(screen(1179, 2556));
        std::thread::scope(|s| {
            let c = s.spawn(|| h.scroll((0.5, 0.8), 0.0, 20_000.0, false));
            while strokes(&h.tuning(), &lock(&f.got)).len() < 2 {
                std::thread::sleep(ms(5));
            }
            h.release_all();
            assert!(all_up(&f));
            assert_eq!(c.join().unwrap().unwrap_err().code, Code::Cancelled);
        });
        assert!(all_up(&f));
    }

    #[test]
    fn the_wheel_is_the_relative_mouse_and_keeps_its_times() {
        let (f, h) = warm(quick());
        for (down, right) in [(1, 0), (-5, 0), (0, 2), (0, 0)] {
            if down % 2 == 0 {
                h.wheel((0.5, 0.5), down, right).unwrap();
            } else {
                h.roll((0.5, 0.5), right as f64 * 60.0, down as f64 * 60.0).unwrap();
            }
            let g = f.take();
            assert!(g.iter().all(|(_, r)| r.report_id == 4 && r.payload[..5] == [0; 5]), "nothing but wheel and pan");
            let sum = |i: usize| g.iter().map(|(_, r)| r.payload[i] as i8 as i32).sum::<i32>();
            assert_eq!((sum(5).signum(), sum(6).signum()), (-down.signum(), right.signum()));
            assert!(g.windows(2).all(|w| w[1].0 - w[0].0 >= ms(12)));
            assert_eq!(g.is_empty(), (down, right) == (0, 0));
        }
    }

    #[test]
    fn chords_go_down_and_up_in_steps() {
        let (f, h) = hand(quick());
        h.key("cmd+a").unwrap();
        assert_eq!(f.said(), ["k 8 0", "k 8 4", "k 8 0", "k 0 0"]);
        h.key("return").unwrap();
        assert_eq!(f.said(), ["k 0 28", "k 0 0"]);
        h.key_as("cmd+a", true).unwrap();
        assert_eq!(f.said()[1], "k 1 4");
        h.set_tuning(Tuning { swap_ctrl_cmd: Some(true), ..quick() });
        h.key("ctrl+shift+a").unwrap();
        assert_eq!(f.said()[1], "k a 4");
        assert_eq!(h.key("hyper+a").unwrap_err().code, Code::BadRequest);
        h.key("capslock").unwrap();
        let g = f.take();
        assert!(g[1].0 - g[0].0 >= ms(20));
    }

    #[test]
    fn text_types_everything_or_nothing() {
        let (f, h) = hand(quick());
        h.text("aAB\n").unwrap();
        assert_eq!(f.said(), ["k 0 4", "k 0 0", "k 2 0", "k 2 4", "k 2 0", "k 2 5", "k 2 0", "k 0 0", "k 0 28", "k 0 0"]);
        let e = h.text("ok “no” é").unwrap_err();
        assert_eq!(e.code, Code::UntypableText);
        assert!(e.detail.contains("“ ” é"), "{}", e.detail);
        assert!(f.said().is_empty());
    }

    #[test]
    fn other_characters_go_as_such_once_the_phone_has_shown_it() {
        let (f, h) = hand(quick());
        // off, not taken, and taken but never seen on the screen
        for (state, say) in [(0, "Nothing was typed."), (1, "pairing again"), (2, "tried on this phone")] {
            f.chars.store(state, Ordering::SeqCst);
            let e = h.text("Grüße").unwrap_err();
            assert!(e.code == Code::UntypableText && e.detail.contains("ü ß") && e.detail.contains(say), "{}", e.detail);
            assert_eq!(h.try_unicode("ü").is_ok(), state == 2);
            f.take();
        }
        h.unicode_works("26.4.2", true);
        h.text("üü👍").unwrap();
        let g = f.take();
        assert_eq!(g.iter().map(|(_, r)| say(r)).collect::<Vec<_>>(), ["u 0", "u fc", "u 0", "u fc", "u d83d", "u dc4d", "u 0"]);
        assert!(g.windows(2).all(|w| w[1].0 - w[0].0 >= ms(7)), "one per event");
        // what the keys can do stays with the keys
        h.text("ab").unwrap();
        assert!(f.said().iter().all(|s| s.starts_with('k')));
        assert_eq!(h.text("ü\u{1b}").unwrap_err().code, Code::UntypableText);
        assert!(f.said().is_empty());
        // the same phone after an update of iOS
        h.on_ios("26.4.2");
        assert_eq!(h.tuning().unicode, Some(true));
        h.on_ios("26.5");
        assert_eq!(h.text("ü").unwrap_err().code, Code::UntypableText);
        h.unicode_works("26.5", false);
        assert!(h.text("ü").unwrap_err().detail.contains("doesn't take"));
    }

    #[test]
    fn a_character_that_failed_is_never_sent_again() {
        let (f, h) = hand(quick());
        f.chars.store(2, Ordering::SeqCst);
        h.unicode_works("x", true);
        // the third report: zero and one character arrived
        std::thread::scope(|s| {
            let c = s.spawn(|| h.text("äöü👍"));
            while lock(&f.got).len() < 2 {
                std::thread::yield_now();
            }
            f.fail.store(1, Ordering::SeqCst);
            let e = c.join().unwrap().unwrap_err();
            assert!(!e.retryable && e.detail.contains("of 4 characters arrived for sure"), "{}", e.detail);
        });
        let g = f.said();
        let units = g.iter().filter(|s| s.starts_with('u') && *s != "u 0").count();
        assert!(units < 5 && g.iter().filter(|s| s.starts_with('u') && *s != "u 0").all(|s| g.iter().filter(|t| *t == s).count() == 1), "{g:?}");
        assert_eq!(g.iter().rev().find(|s| s.starts_with('u')).unwrap(), "u 0", "let go");
        // stopped by someone else
        std::thread::scope(|s| {
            let c = s.spawn(|| h.text(&"漢字".repeat(200)));
            while lock(&f.got).len() < 5 {
                std::thread::yield_now();
            }
            h.release_all();
            let g = f.said();
            assert_eq!(g.last().unwrap(), "u 0");
            assert_eq!(c.join().unwrap().unwrap_err().code, Code::Cancelled);
        });
        assert!(f.said().is_empty());
    }

    #[test]
    fn system_functions_and_their_other_ways() {
        let (f, h) = warm(quick());
        assert!(!h.next_way(), "nothing was called yet");
        h.app_switcher().unwrap();
        assert_eq!(f.said(), ["c 40", "c 0", "c 40", "c 0"]);
        h.home().unwrap();
        assert_eq!(f.said(), ["c 40", "c 0"]);
        assert!(h.next_way());
        h.home().unwrap();
        assert_eq!(f.said(), ["c 29d", "k 0 b", "k 0 0", "c 0"]);
        assert_eq!(h.tuning().home[0], Way::Globe(0x0B), "kept, to be saved");
        // it worked: a later failure starts counting anew and gets every way again
        h.home().unwrap();
        for _ in 0..3 {
            assert!(h.next_way());
            h.home().unwrap();
        }
        assert!(!h.next_way(), "all four tried");
        assert_eq!(h.tuning().home[0], Way::Globe(0x0B));
        assert_eq!((h.way("home"), h.way("spotlight")), (phone::Way::Key, phone::Way::First));
        h.home().unwrap();
        assert!(h.next_way() && h.next_way());
        assert_eq!(h.way("home"), phone::Way::Gesture);
        h.spotlight().unwrap();
        h.forget_way("home");
        assert_eq!((h.way("home"), h.tuning().home), (phone::Way::First, quick().home));
        h.system(SystemMenu::NotificationCenter).unwrap();
        assert_eq!(h.system(SystemMenu::Shake).unwrap_err().code, Code::BadRequest);
    }

    #[test]
    fn release_all_aborts_a_running_call_and_those_in_line() {
        let (f, h) = warm(quick());
        let h = Arc::new(h);
        let started = Arc::new(AtomicU64::new(0));
        let calls: Vec<_> = (0..3)
            .map(|_| {
                let (h, s) = (h.clone(), started.clone());
                std::thread::spawn(move || {
                    s.fetch_add(1, Ordering::SeqCst);
                    h.long_press((0.5, 0.5), ms(5_000))
                })
            })
            .collect();
        while started.load(Ordering::SeqCst) < 3 {
            std::thread::sleep(ms(1));
        }
        // from there into the line
        std::thread::sleep(ms(200));
        let t = Instant::now();
        h.release_all();
                assert!(all_up(&f), "released before release_all returned");
        for c in calls {
            assert_eq!(c.join().unwrap().unwrap_err().code, Code::Cancelled);
        }
        assert!(t.elapsed() < ms(500));
        assert!(all_up(&f));
        assert_eq!(f.said().len(), 2, "one press, one release");
        h.tap((0.5, 0.5), 1).unwrap();
    }

    /// `t` and for each finger that is told of its number, whether it is down, and its place in thousandths.
    fn glass(r: &EncodedReport) -> String {
        assert_eq!(r.report_id, 6);
        let v = |i: usize| (u16::from_le_bytes([r.payload[i], r.payload[i + 1]]) + 5) / 10;
        let n = *r.payload.last().unwrap() as usize;
        (0..n).fold("t".into(), |s, i| format!("{s} {}{}:{},{}", r.payload[i * 6 + 1], if r.payload[i * 6] & 1 == 1 { "+" } else { "-" }, v(i * 6 + 2), v(i * 6 + 4)))
    }

    #[test]
    fn fingers_go_down_move_and_all_come_up() {
        let (f, h) = warm(quick());
        assert_eq!(h.play(&[vec![(0.5, 0.5)]], ms(1)).unwrap_err().code, Code::PhoneNotReady);
        assert!(f.take().is_empty(), "a phone with our mouse gets no finger");
        f.touch.store(true, Ordering::SeqCst);
        assert_eq!(h.play(&vec![vec![(0.1, 0.1); 4]], ms(1)).unwrap_err().code, Code::BadRequest);
        h.play(&[vec![(0.4, 0.5), (0.6, 0.5)], vec![(0.3, 0.5), (0.7, 0.5)]], ms(20)).unwrap();
        let g = f.take();
        assert!(g[1].0 - g[0].0 >= ms(18));
        assert_eq!(g.iter().map(|g| glass(&g.1)).collect::<Vec<_>>(), ["t 0+:400,500 1+:600,500", "t 0+:300,500 1+:700,500", "t 0-:300,500 1-:700,500", "t"]);
        // live: a finger keeps its number when the other lifts
        h.live_fingers([Some((0.1, 0.2)), Some((0.8, 0.9)), None]).unwrap();
        h.live_fingers([None, Some((0.8, 0.8)), None]).unwrap();
        h.live_fingers([None; 3]).unwrap();
        let g: Vec<_> = f.take().iter().map(|g| glass(&g.1)).collect();
        assert_eq!(g, ["t 0+:100,200 1+:800,900", "t 0-:100,200 1+:800,800", "t 1-:800,800", "t"]);
    }

    #[test]
    fn a_release_lifts_the_fingers_at_once_and_no_mouse_is_told_of() {
        let (f, h) = warm(quick());
        f.touch.store(true, Ordering::SeqCst);
        let h = Arc::new(h);
        let j = { let h = h.clone(); std::thread::spawn(move || h.play(&vec![vec![(0.2, 0.2), (0.4, 0.4)]; 400], ms(5))) };
        while f.got.lock().unwrap().len() < 3 {
            std::thread::sleep(ms(1));
        }
        h.release_all();
        assert_eq!(j.join().unwrap().unwrap_err().code, Code::Cancelled);
        let g = f.take();
        assert_eq!(g[g.len() - 2..].iter().map(|g| glass(&g.1)).collect::<Vec<_>>(), ["t 0-:200,200 1-:400,400", "t"]);
        // a lift that failed is tried again, and the mouse that isn't there is left out
        h.live_fingers([Some((0.5, 0.5)), None, None]).unwrap();
        f.fail.store(3, Ordering::SeqCst);
        h.release_all();
        f.take();
        std::thread::sleep(RELEASE_RETRY + ms(400));
        let g = f.take();
        assert!(!g.is_empty() && g.iter().all(|g| g.1.report_id != REPORT_ID_MOUSE), "{g:?}");
        assert!(g.iter().any(|g| g.1.report_id == 6 && glass(&g.1) == "t 0-:500,500"), "{g:?}");
    }

    #[test]
    fn the_watchdog_releases_a_forgotten_press() {
        let (f, h) = warm(Tuning { max_hold: ms(700), ..quick() });
        h.press((0.5, 0.5)).unwrap();
        // moving does not extend it
        for _ in 0..5 {
            std::thread::sleep(ms(60));
            h.point((0.4, 0.4)).unwrap();
        }
        assert!(!all_up(&f));
        std::thread::sleep(ms(700));
        assert!(all_up(&f));
        assert_eq!(h.long_press((0.5, 0.5), ms(300)).unwrap_err().code, Code::BadRequest, "too close to the limit");
    }

    #[test]
    fn errors_and_panics_release() {
        let (f, h) = warm(quick());
        // the press itself fails: the phone may have it
        h.point((0.5, 0.5)).unwrap();
        f.fail.store(1, Ordering::SeqCst);
        assert_eq!(h.press((0.5, 0.5)).unwrap_err().code, Code::PhoneNotReady);
        assert_eq!(f.said(), ["k 0 0", "c 0", "p0 500 500 0 0"]);
        // the release fails too: the watchdog tries again
        h.press((0.5, 0.5)).unwrap();
        f.take();
        f.fail.store(1, Ordering::SeqCst);
        h.release_all();
        assert!(f.said().is_empty());
        std::thread::sleep(ms(800));
        assert!(f.said().contains(&"p0 500 500 0 0".into()));
        // a panic in the middle
        h.press((0.5, 0.5)).unwrap();
        f.panic.store(true, Ordering::SeqCst);
        std::thread::scope(|s| assert!(s.spawn(|| h.point((0.1, 0.1))).join().is_err()));
        assert!(all_up(&f));
        h.tap((0.2, 0.2), 1).unwrap();
        // and drop
        h.press((0.5, 0.5)).unwrap();
        drop(h);
        assert!(all_up(&f));
    }

    #[test]
    fn a_phone_that_is_away_gets_nothing() {
        let (f, h) = warm(quick());
        h.press((0.5, 0.5)).unwrap();
        f.take();
        f.gone.store(true, Ordering::SeqCst);
        assert_eq!(h.tap((0.5, 0.5), 1).unwrap_err().code, Code::PhoneNotReady);
        h.release_all();
        assert!(f.said().is_empty());
        f.gone.store(false, Ordering::SeqCst);
        h.release().unwrap();
        assert!(f.said().is_empty(), "it let go by itself");
    }

    #[test]
    fn detach_and_attach() {
        let (f, h) = warm(quick());
        h.press((0.5, 0.5)).unwrap();
        h.keyboard(KeyboardMode::Detach).unwrap();
        assert!(all_up(&f));
        assert_eq!(h.text("a").unwrap_err().code, Code::PhoneNotReady);
        h.keyboard(KeyboardMode::Attach).unwrap();
        h.text("a").unwrap();
    }

    #[test]
    fn park_and_nudge_stay_out_of_the_way() {
        let (f, h) = hand(quick());
        h.park().unwrap();
        assert!(f.said().is_empty(), "hidden already");
        h.tap((0.5, 0.5), 1).unwrap();
        f.take();
        h.park().unwrap();
        assert_eq!(f.said(), ["p0 1000 500 0 0"]);
        for _ in 0..10 {
            h.nudge().unwrap();
        }
        let xs: Vec<f64> = f.take().iter().map(|(_, r)| xy(r).0).collect();
        assert_eq!(xs.len(), 10);
        assert!(xs.windows(2).all(|w| w[0] != w[1]) && xs.iter().all(|x| *x > 0.998), "{xs:?}");
        // a nudge woke it: the next tap waits for that and moves again
        let (f, h) = hand(quick());
        h.nudge().unwrap();
        h.tap((0.5, 0.5), 1).unwrap();
        let g = f.take();
        assert_eq!(g.len(), 5);
        assert!(g[2].0 - g[0].0 >= ms(6));
        // a held button moves with it
        h.press((0.5, 0.5)).unwrap();
        h.nudge().unwrap();
        assert!(f.said().last().unwrap().starts_with("p1"));
    }

    // a person's own input

    #[test]
    fn moves_go_without_waiting_and_a_press_waits_for_rest() {
        let (f, h) = warm(quick());
        let t = Instant::now();
        (1..=20).for_each(|i| h.live_to((i as f64 / 40.0, 0.5)).unwrap());
        assert!(t.elapsed() < h.tuning().settle, "{:?}", t.elapsed());
        assert_eq!(f.take().len(), 20);
        h.live_buttons((0.6, 0.5), phone::LEFT).unwrap();
        let g = f.take();
        let (place, press) = (&g[g.len() - 2], &g[g.len() - 1]);
        assert!(place.1.payload[0] == 0 && press.1.payload[0] == 1 && xy(&place.1) == xy(&press.1), "{g:?}");
        assert!(press.0 - place.0 >= h.tuning().settle);
        // with the finger down every move counts at once
        h.live_to((0.7, 0.5)).unwrap();
        h.live_buttons((0.8, 0.5), 0).unwrap();
        let g = f.take();
        assert_eq!(g.iter().map(|r| r.1.payload[0]).collect::<Vec<_>>(), [1, 1, 0]);
        assert!(all_up(&f));
    }

    #[test]
    fn small_turns_add_up_and_none_goes_out_while_a_button_is_down() {
        let (f, h) = warm(quick());
        let mut more = false;
        for _ in 0..30 {
            more = h.live_wheel((0.5, 0.5), 0.0, 10.0).unwrap();
        }
        let t = Instant::now();
        while more && t.elapsed() < ms(20_000) {
            more = h.live_wheel((0.5, 0.5), 0.0, 0.0).unwrap();
        }
        let far = f.take().iter().filter(|r| r.1.report_id == REPORT_ID_RELATIVE).count();
        assert!(!more && far > 3);
        h.live_buttons((0.5, 0.5), phone::LEFT).unwrap();
        f.take();
        assert!(!h.live_wheel((0.5, 0.5), 0.0, 500.0).unwrap());
        assert!(f.take().is_empty());
    }

    #[test]
    fn a_release_ends_what_is_down_and_what_is_left_of_the_wheel() {
        let (f, h) = hand(quick());
        h.live_buttons((0.5, 0.5), phone::RIGHT).unwrap();
        h.release_all();
        assert!(all_up(&f));
        h.live_wheel((0.5, 0.5), 0.0, 900.0).unwrap();
        h.release_all();
        f.take();
        assert!(!h.live_wheel((0.5, 0.5), 0.0, 0.0).unwrap() && f.take().iter().all(|r| r.1.report_id != REPORT_ID_RELATIVE));
    }

    /// The dog bites only when nobody says any more that they are there.
    #[test]
    fn a_press_lasts_while_somebody_is_there() {
        let (f, h) = hand(Tuning { max_hold: ms(300), ..quick() });
        h.live_buttons((0.5, 0.5), phone::LEFT).unwrap();
        for _ in 0..12 {
            std::thread::sleep(ms(50));
            h.live_on();
        }
        assert!(!all_up(&f));
        std::thread::sleep(ms(600));
        assert!(all_up(&f));
    }
}
