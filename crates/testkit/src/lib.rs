//! A simulated iPhone behind the `phone` traits. It draws its own screen (app grid, lists that scroll with
//! inertia, a text field, popups, a spinner, Spotlight, the lock screen, a protected screen) at the phone's native
//! size, shows the pointer, reacts to input after a delay, and fails on request.

mod canvas;
mod fingers;
mod inspect;
mod ui;

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant};

pub use canvas::{Rect, Rgb, text_width};
use phone::*;
use proto::*;
pub use ui::{APPS, Lab, Model, PRIVATE, Page, Place, Popup, Scene, Ui, keys};

/// See `Sim::drag`. In points.
const NUMB: f32 = 95.0;

/// How long the parts of input and drawing take.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    /// The pointer's way to a new place.
    pub glide: Duration,
    /// How long a tap is held.
    pub press: Duration,
    /// One report to the radio.
    pub report: Duration,
    /// From a report until the phone acts on it.
    pub react: Duration,
    /// Between pictures.
    pub frame: Duration,
    /// Spent by [`SimOcr`] per read.
    pub ocr: Duration,
    /// How much longer than usual this PC takes for each picture. The phone doesn't wait for it.
    pub lag: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        let ms = Duration::from_millis;
        Timing { glide: ms(120), press: ms(50), report: ms(2), react: ms(20), frame: Duration::from_micros(16_667), ocr: ms(15), lag: ms(0) }
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    pub udid: String,
    pub name: String,
    pub model: Model,
    pub timing: Timing,
    /// Locks by itself after this long without input.
    pub auto_lock: Option<Duration>,
    /// Points the content moves for one wheel unit.
    pub wheel: f64,
    /// Lists follow a finger. False: only the wheel moves them.
    pub drag_scrolls: bool,
    pub bluetooth_address: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Config { udid: "SIM-0001".into(), name: "Sim Phone".into(), model: Model::PLUS, timing: Timing::default(), auto_lock: None, wheel: 20.0, drag_scrolls: true, bluetooth_address: None }
    }
}

#[derive(Clone, Debug)]
pub enum Fault {
    VideoLost,
    /// The picture stands still from now on, and capture says nothing of it. The phone goes on, and a new capture shows it.
    Freeze,
    BluetoothLost,
    /// The next input breaks off half way: what came before that has arrived, and the radio says of the rest that the phone didn't
    /// take it. The link is there again afterwards.
    Stalls,
    /// Reports leave the PC but nothing happens on the phone.
    InputIgnored,
    Popup(Popup),
    Lock,
    /// Anything else its user or an app could do.
    Change(fn(&mut Ui)),
    /// The same, but not before all that was sent until then has arrived: an input takes its time on the way, and lands after
    /// a change that came right at its end.
    ChangeAfter(fn(&mut Ui)),
}

/// One of the things that happen around a tap.
#[derive(Clone, Debug, PartialEq)]
pub enum What {
    /// Named by the test.
    Mark(&'static str),
    /// This picture arrived. It was drawn from what the phone showed at `of`.
    Arrived { id: u64, of: Instant, words: Vec<String> },
    /// The program was given this picture as the newest one.
    Looked { id: u64 },
    /// The text of this picture was read.
    Read { id: u64 },
    /// A tap was handed over: from here on nobody can call it back.
    Down,
    /// The phone acts on it.
    Taken,
}

#[derive(Clone, Debug)]
pub struct Moment {
    pub at: Instant,
    pub what: What,
}

pub struct SimPicture {
    id: u64,
    at: Instant,
    img: canvas::Image,
    /// What a perfect reader sees, in pixels.
    texts: Vec<(String, Rect)>,
}

impl Picture for SimPicture {
    fn id(&self) -> u64 {
        self.id
    }
    fn at(&self) -> Instant {
        self.at
    }
    fn planes(&self) -> Planes<'_> {
        let (w, i) = (self.img.w, &self.img);
        Planes { y: &i.y, u: &i.u, v: &i.v, stride_y: w, stride_u: w / 2, stride_v: w / 2, width: w as u32, height: i.h as u32 }
    }
    fn thumb(&self) -> (&[u8], usize, usize) {
        (&self.img.thumb, self.img.w / 8, self.img.h / 8)
    }
}

/// Small and repeatable, for tests that name their seed.
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03)
    }
    pub fn bits(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    pub fn unit(&mut self) -> f64 {
        (self.bits() >> 11) as f64 / (1u64 << 53) as f64
    }
    pub fn between(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.unit()
    }
    pub fn chance(&mut self, p: f64) -> bool {
        self.unit() < p
    }
}

/// What a real radio and phone do now and then. Each is the chance per input.
#[derive(Clone, Debug)]
pub struct Rough {
    pub rng: Rng,
    /// A report takes 80 to 300 ms longer.
    pub late: f64,
    /// A key, a turn of the wheel or a move of the pointer never arrives.
    pub lost: f64,
    /// Two bursts of the wheel arrive as one, and iOS accelerates the second.
    pub merged: f64,
    /// How far each burst goes on this phone, as a part of what the table says.
    pub gains: Vec<f64>,
    /// How much one burst differs from the next, as a part of its way.
    pub scatter: f64,
}

type Effect = Box<dyn FnOnce(&mut Ui) + Send>;

/// The last way to a system function, after the keys.
const SWIPE: u8 = 3;

struct State {
    start: Instant,
    /// How often the list of all apps was read.
    lists: u32,
    ui: Ui,
    queue: VecDeque<(Instant, Effect)>,
    ring: VecDeque<Arc<SimPicture>>,
    small: VecDeque<Arc<phone::Small>>,
    last_ops: Vec<canvas::Op>,
    armed: Vec<(u32, Fault)>,
    /// For the middle of an input: which one, and how long after it began.
    timed: Vec<(u32, Duration, Fault)>,
    inputs: u32,
    nudges: u32,
    stalls: bool,
    /// Which way system functions are tried, and which one the phone answers.
    ways: [u8; 2],
    answers: [u8; 2],
    /// The function called last (0: Home, 1: any other), other ways asked for since, and whether one was just now.
    tried: (usize, u8, bool),
    held: Option<Instant>,
    /// What happened around the taps, if a test wants to know.
    moments: Option<Vec<Moment>>,
    /// Down on the keyboard since `live_keys`.
    live_key: u8,
    touch: fingers::Touch,
    characters: Characters,
    unicode: Option<(String, bool)>,
    /// A text is being typed: what is out of it arrives.
    letters: bool,
    /// Bumped by `release_all`, so a call in progress fails.
    epoch: u64,
    last_input: Instant,
    capture: bool,
    recording: Option<(PathBuf, Instant)>,
    /// Times when a call of `Hands` was running, and when the phone's screen was moving.
    hands: Vec<(Instant, Instant)>,
    busy: Vec<(Instant, Instant)>,
    calls: Vec<String>,
    on_switch: Option<Box<dyn FnOnce() + Send>>,
    files: BTreeMap<String, Vec<u8>>,
    notes: Vec<Note>,
    /// Apps whose notifications were read out, in lower case.
    named: Vec<String>,
}

struct Shared {
    cfg: Config,
    state: Mutex<State>,
    cv: Condvar,
    /// Shared by every phone of one [`Clock`].
    ids: Arc<AtomicU64>,
    black: AtomicBool,
    demo: AtomicBool,
    video_lost: AtomicBool,
    frozen: AtomicBool,
    bluetooth_lost: AtomicBool,
    ignored: AtomicBool,
    sharing: AtomicBool,
    /// Turned on by the user, and not noticed yet.
    shared_unseen: AtomicBool,
    mice: AtomicBool,
    /// Capture doesn't end when it is told to.
    capture_hangs: AtomicBool,
    /// A copy to the phone takes ten times so many milliseconds.
    slow_copy: AtomicU32,
    /// The next pointer report only wakes it.
    asleep: AtomicBool,
    /// The app was turned when Bluetooth connected: touches stay within the size it had then.
    bound: AtomicBool,
    /// Until the wheel turned, a drag is as without mice.
    raw: AtomicBool,
    /// So many turns of the wheel get lost.
    lost_rolls: AtomicU32,
    /// How much further than it should the next turn of the wheel goes, in percent.
    far_roll: AtomicU32,
    rolls: AtomicU32,
    rough: Mutex<Option<Rough>>,
    rotation: AtomicU8,
    pictures: Mutex<Vec<Weak<SimPicture>>>,
    /// When the phone acted on taps.
    taken: Mutex<Vec<Instant>>,
    /// For fingers that stay down.
    hand: OnceLock<input::Hand>,
    /// A text that the reader misses in one picture, and in which one.
    miss: Mutex<Option<(String, Option<u64>)>>,
    /// One that it never reads.
    unread: Mutex<Option<String>>,
    /// A word that it leaves out of a text, always.
    short: Mutex<Option<(String, String)>>,
    /// What happens on the phone while the reader is at work, once so many inputs have arrived.
    meanwhile: Mutex<Option<(u32, u32, fn(&mut Ui))>>,
}

/// One simulated phone. Clones share it; it stops when the last one goes.
#[derive(Clone)]
pub struct Sim(Arc<Shared>);

/// A picture's text comes from what was drawn, after [`Timing::ocr`].
pub struct SimOcr(Weak<Shared>, Duration);

impl vision::Ocr for SimOcr {
    fn read(&self, p: &Planes, area: Option<vision::Rect>) -> Vec<vision::TextLine> {
        std::thread::sleep(self.1);
        let Some(s) = self.0.upgrade() else { return Vec::new() };
        Sim(s.clone()).goes_on();
        let pic = s.pictures.lock().unwrap().iter().filter_map(Weak::upgrade).find(|f| f.img.y.as_ptr() == p.y.as_ptr());
        let Some(pic) = pic else { return Vec::new() };
        Sim(s.clone()).state().moment(What::Read { id: pic.id });
        let missed = {
            let mut m = s.miss.lock().unwrap();
            if let Some((t, at @ None)) = &mut *m
                && pic.texts.iter().any(|x| x.0 == *t) {
                    *at = Some(pic.id);
                }
            m.clone().filter(|m| m.1 == Some(pic.id)).map(|m| m.0)
        };
        let unread = s.unread.lock().unwrap().clone();
        let short = s.short.lock().unwrap().clone();
        let mut lines: Vec<vision::TextLine> = pic
            .texts
            .iter()
            .filter(|(t, _)| missed.as_ref() != Some(t) && unread.as_ref() != Some(t))
            .filter(|(_, r)| area.is_none_or(|a| a.contains(r.centre())))
            .map(|(t, r)| {
                let step = r.w / t.chars().count().max(1) as f32;
                let mut x = r.x;
                let words = t.split(' ').map(|w| {
                    let n = w.chars().count() as f32 * step;
                    let b = vision::Rect::new(x, r.y, n, r.h);
                    x += n + step;
                    vision::Word { text: w.into(), bounds: b }
                });
                let out = short.as_ref().filter(|s| s.0 == *t).map(|s| s.1.as_str());
                let words: Vec<_> = words.filter(|w| Some(w.text.as_str()) != out).collect();
                let text = if out.is_some() { words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ") } else { t.clone() };
                vision::TextLine { text, words, bounds: vision::Rect::new(r.x, r.y, r.w, r.h), confidence: 0.99 }
            })
            .collect();
        vision::reading_order(&mut lines);
        lines
    }
}

impl Sim {
    pub fn new(cfg: Config) -> Sim {
        Sim::sharing_ids(cfg, Arc::default())
    }

    /// Picture ids are unique across phones that share `ids`.
    pub fn sharing_ids(cfg: Config, ids: Arc<AtomicU64>) -> Sim {
        let now = Instant::now();
        let state = State {
            lists: 0,
            start: now,
            ui: Ui::new(cfg.model, cfg.drag_scrolls),
            queue: VecDeque::new(),
            ring: VecDeque::new(),
            small: VecDeque::new(),
            last_ops: Vec::new(),
            armed: Vec::new(),
            timed: Vec::new(),
            inputs: 0,
            nudges: 0,
            stalls: false,
            ways: [0; 2],
            answers: [0; 2],
            tried: (0, 0, false),
            held: None,
            moments: None,
            live_key: 0,
            touch: Default::default(),
            characters: Characters::Off,
            unicode: None,
            letters: false,
            epoch: 0,
            last_input: now,
            capture: false,
            recording: None,
            hands: Vec::new(),
            busy: Vec::new(),
            calls: Vec::new(),
            on_switch: None,
            files: BTreeMap::from([("DCIM/100APPLE/IMG_0001.JPG".into(), vec![1; 1000]), ("Downloads/note.txt".into(), b"hello".to_vec())]),
            notes: Vec::new(),
            named: Vec::new(),
        };
        let shared = Arc::new(Shared {
            cfg,
            state: Mutex::new(state),
            taken: Mutex::default(),
            cv: Condvar::new(),
            ids,
            black: AtomicBool::new(false),
            demo: AtomicBool::default(),
            video_lost: AtomicBool::new(false),
            frozen: AtomicBool::new(false),
            bluetooth_lost: AtomicBool::new(false),
            ignored: AtomicBool::new(false),
            sharing: AtomicBool::new(true),
            shared_unseen: AtomicBool::new(false),
            mice: AtomicBool::new(true),
            capture_hangs: AtomicBool::new(false),
            slow_copy: AtomicU32::new(0),
            asleep: AtomicBool::new(false),
            bound: AtomicBool::new(false),
            raw: AtomicBool::new(false),
            miss: Mutex::new(None),
            unread: Mutex::new(None),
            short: Mutex::new(None),
            meanwhile: Mutex::new(None),
            lost_rolls: AtomicU32::new(0),
            far_roll: AtomicU32::new(0),
            rolls: AtomicU32::new(0),
            rough: Mutex::default(),
            rotation: AtomicU8::new(0),
            pictures: Mutex::default(),
            hand: OnceLock::new(),
        });
        let weak = Arc::downgrade(&shared);
        std::thread::Builder::new().name("sim-screen".into()).spawn(move || run(weak)).expect("spawn");
        Sim(shared)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn config(&self) -> &Config {
        &self.0.cfg
    }

    /// Looks at or changes the phone directly, as its user would.
    pub fn ui<R>(&self, f: impl FnOnce(&mut Ui) -> R) -> R {
        f(&mut self.state().ui)
    }

    /// Waits until the newest picture shows the phone as it is now, at rest. For a test that changed it by hand.
    pub fn shown(&self) {
        let end = Instant::now() + Duration::from_secs(60);
        loop {
            {
                let s = self.state();
                if s.queue.is_empty() && !s.ui.busy() && !s.ring.is_empty() && s.ui.scene().ops == s.last_ops {
                    return;
                }
            }
            assert!(Instant::now() < end, "the picture never showed the phone as it is");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn ocr(&self) -> SimOcr {
        SimOcr(Arc::downgrade(&self.0), self.0.cfg.timing.ocr)
    }

    pub fn fault(&self, f: Fault) {
        let mut s = self.state();
        self.apply(&mut s, f);
    }

    /// The reader leaves this word out of this text, as Windows' does with lone digits: "Tangerine" for "Tangerine 5".
    pub fn reads_short(&self, text: &str, without: &str) {
        *self.0.short.lock().unwrap() = Some((text.into(), without.into()));
    }

    /// The reader misses this text in the next picture that has it, however often it reads that one.
    pub fn miss_once(&self, text: &str) {
        *self.0.miss.lock().unwrap() = Some((text.into(), None));
    }

    /// The reader never reads this text from now on.
    pub fn never_read(&self, text: &str) {
        *self.0.unread.lock().unwrap() = Some(text.into());
    }

    /// While the reader reads for the first time after the `n`th input from now, pointer moves and all, this happens. What it reads
    /// is from before, and once it is done the newest picture shows the change.
    pub fn while_reading(&self, n: u32, f: fn(&mut Ui)) {
        let at = self.state().inputs + n;
        *self.0.meanwhile.lock().unwrap() = Some((at, 0, f));
    }

    /// The same at the reading that comes after `skip` others from now, whatever inputs there are.
    pub fn while_reading_later(&self, skip: u32, f: fn(&mut Ui)) {
        *self.0.meanwhile.lock().unwrap() = Some((0, skip, f));
    }

    /// Whether that has happened. If not, it never will.
    pub fn read_meanwhile(&self) -> bool {
        self.0.meanwhile.lock().unwrap().take().is_none()
    }

    fn goes_on(&self) {
        let n = self.state().inputs;
        let due = self.0.meanwhile.lock().unwrap().take_if(|m| m.0 <= n && m.1.checked_sub(1).map(|left| m.1 = left).is_none());
        if let Some((.., f)) = due {
            self.ui(f);
            std::thread::sleep(Duration::from_millis(150));
        }
    }

    /// Fails right after the `n`th input from now (taps, keys, texts, wheel, ...).
    pub fn fault_after(&self, n: u32, f: Fault) {
        let mut s = self.state();
        let at = s.inputs + n;
        s.armed.push((at, f));
    }

    /// `after` the `n`th input from now began, while it is still going on.
    pub fn fault_during(&self, n: u32, after: Duration, f: Fault) {
        let mut s = self.state();
        let at = s.inputs + n;
        s.timed.push((at, after, f));
    }

    fn apply(&self, s: &mut State, f: Fault) {
        self.apply_at(s, f, Instant::now());
    }

    fn apply_at(&self, s: &mut State, f: Fault, at: Instant) {
        match f {
            Fault::VideoLost => self.0.video_lost.store(true, Relaxed),
            Fault::Freeze => self.0.frozen.store(true, Relaxed),
            Fault::BluetoothLost => {
                self.0.bluetooth_lost.store(true, Relaxed);
                // the phone lets go by itself then
                if s.touch.is_down() {
                    (s.touch, s.held) = (Default::default(), None);
                    s.queue.push_back((at, Box::new(Ui::up)));
                }
            }
            Fault::Stalls => s.stalls = true,
            Fault::InputIgnored => self.0.ignored.store(true, Relaxed),
            Fault::Popup(p) => s.queue.push_back((at, Box::new(move |u| u.popup = Some(p)))),
            Fault::Change(f) => s.queue.push_back((at, Box::new(f))),
            Fault::ChangeAfter(f) => {
                let at = s.queue.iter().map(|q| q.0).max().map_or(at, |t| t.max(at));
                s.queue.push_back((at, Box::new(f)));
            }
            Fault::Lock => s.queue.push_back((at, Box::new(Ui::lock))),
        }
        self.0.cv.notify_all();
    }

    /// Video, Bluetooth and input work again.
    pub fn heal(&self) {
        for f in [&self.0.video_lost, &self.0.frozen, &self.0.bluetooth_lost, &self.0.ignored] {
            f.store(false, Relaxed);
        }
        self.state().last_ops.clear();
    }

    /// Home, Spotlight and the switcher work only the `n`th way, of 0 to 2.
    pub fn answers_way(&self, n: u8) {
        self.state().answers = [n; 2];
    }

    /// Like `key`, with Ctrl and Cmd taken as swapped or not.
    pub fn key_as(&self, chord: &str, swapped: bool) -> Result<()> {
        let c = as_taken(chord);
        let right = self.state().ui.swapped == swapped;
        let c = if right { c } else { c.replacen("cmd+", "ctrl+", 1) };
        self.input(self.0.cfg.timing.report * 2, vec![(Duration::ZERO, Box::new(move |u| u.key(&c)))])
    }

    /// Home answers to no key at all.
    pub fn only_the_swipe(&self) {
        self.state().answers[0] = SWIPE;
    }

    fn by_way(&self, i: usize, f: fn(&mut Ui)) -> Vec<(Duration, Effect)> {
        let mut s = self.state();
        s.tried = if s.tried.0 == i && s.tried.2 { (i, s.tried.1, false) } else { (i, 0, false) };
        if s.ways[i] == s.answers[i] && !self.chance(|r| r.lost) { vec![(Duration::ZERO, Box::new(f))] } else { Vec::new() }
    }

    /// The way in use for Home: 0 to 2 are keys, 3 is the swipe that every phone knows.
    pub fn way(&self) -> u8 {
        self.state().ways[0]
    }

    /// As on a phone whose saved tuning puts this one first.
    pub fn use_way(&self, n: u8) {
        self.state().ways[0] = n;
    }

    /// Whether iOS took the mice on this connection. If not, taps work, the wheel is dead and drags fall short.
    pub fn take_mice(&self, yes: bool) {
        self.0.mice.store(yes, Relaxed);
    }

    /// As on a new connection: the first move is lost, and so is a tap that comes with it.
    pub fn sleep_pointer(&self) {
        self.0.asleep.store(true, Relaxed);
        self.0.raw.store(true, Relaxed);
    }

    pub fn rough(&self, r: Rough) {
        *self.0.rough.lock().unwrap() = Some(r);
    }

    fn chance(&self, p: impl Fn(&Rough) -> f64) -> bool {
        self.0.rough.lock().unwrap().as_mut().is_some_and(|r| {
            let p = p(r);
            r.rng.chance(p)
        })
    }

    /// Turns of the wheel so far, lost ones included.
    pub fn rolls(&self) -> u32 {
        self.0.rolls.load(Relaxed)
    }

    /// The next turn of the wheel goes this many percent too far.
    pub fn overshoot(&self, percent: u32) {
        self.0.far_roll.store(percent, Relaxed);
    }

    /// The next `n` turns of the wheel do nothing.
    pub fn lose_rolls(&self, n: u32) {
        self.0.lost_rolls.store(n, Relaxed);
    }

    pub fn takes_mice(&self) -> bool {
        self.0.mice.load(Relaxed)
    }

    /// The user turns sharing on, which shows only when the phone is asked again.
    pub fn share_unseen(&self) {
        self.0.shared_unseen.store(true, Relaxed);
    }

    pub fn share_notifications(&self, on: bool) {
        self.0.sharing.store(on, Relaxed);
    }

    pub fn notify(&self, n: Notification) {
        self.notify_before(n, Duration::ZERO);
    }

    /// One that came so long ago.
    pub fn notify_before(&self, n: Notification, ago: Duration) {
        self.state().notes.push(Note { n, at: Instant::now().checked_sub(ago).expect("the PC runs longer than that"), gone: false, stuck: false });
        self.0.cv.notify_all();
    }

    /// It says something else from now on, and has another id.
    pub fn change_note(&self, id: u32, new: u32, message: &str) {
        self.state().notes.iter_mut().filter(|x| x.n.id == id).for_each(|x| (x.n.id, x.n.message) = (new, message.into()));
    }

    /// It goes from the phone, as when the user looked at it.
    pub fn take(&self, id: u32) {
        self.state().notes.iter_mut().filter(|x| x.n.id == id).for_each(|x| x.gone = true);
    }

    /// Pressing its buttons does nothing.
    pub fn stick(&self, id: u32) {
        self.state().notes.iter_mut().filter(|x| x.n.id == id).for_each(|x| x.stuck = true);
    }

    /// The apps whose notifications were read out, in lower case.
    pub fn read_out(&self) -> Vec<String> {
        self.state().named.clone()
    }

    /// Its capture hangs when it is to end, until this is taken back. All else goes on.
    /// Whether capture was asked for Apple's demo status bar.
    pub fn demo(&self) -> bool {
        self.0.demo.load(Relaxed)
    }

    pub fn hang_capture(&self, on: bool) {
        self.0.capture_hangs.store(on, Relaxed);
    }

    /// Copies to it take ten pieces with so long between them.
    pub fn copies_slowly(&self, piece: Duration) {
        self.0.slow_copy.store(piece.as_millis() as u32, Relaxed);
    }

    fn copy_in(&self, tell: &dyn Fn(u32), stop: &dyn Fn() -> bool) -> Result<()> {
        for i in 0..10 {
            if stop() {
                return Err(Error::new(Code::Cancelled, "It was stopped in the middle"));
            }
            tell(i * 5);
            std::thread::sleep(Duration::from_millis(self.0.slow_copy.load(Relaxed) as u64));
        }
        Ok(())
    }

    /// Seconds of the recording that runs.
    pub fn latest_recording(&self) -> Option<f64> {
        Eyes::recording(self)
    }

    pub fn has_file(&self, path: &str) -> bool {
        self.state().files.contains_key(path)
    }

    /// A key is down that a person pressed.
    pub fn key_held(&self) -> bool {
        self.state().live_key != 0
    }

    /// A finger is down.
    pub fn held(&self) -> bool {
        self.state().held.is_some()
    }

    /// Inputs that reached the phone's radio.
    pub fn inputs(&self) -> u32 {
        self.state().inputs
    }

    /// Those of them that only kept the phone awake, as happens every now and then to a phone in use.
    pub fn nudges(&self) -> u32 {
        self.state().nudges
    }

    /// Happens once, the next time that a PC asks how a switch stands.
    pub fn when_asked_for_a_switch(&self, f: impl FnOnce() + Send + 'static) {
        self.state().on_switch = Some(Box::new(f));
    }

    /// Reboots, uninstalls and the like, in order.
    pub fn calls(&self) -> Vec<String> {
        self.state().calls.clone()
    }

    /// Time between `from` and `to` when no input call ran and the phone's own screen was still: the overhead of
    /// whoever drove it.
    pub fn idle_between(&self, from: Instant, to: Instant) -> Duration {
        let s = self.state();
        let mut v: Vec<_> = s.hands.iter().chain(&s.busy).map(|&(a, b)| (a.max(from), b.min(to))).filter(|(a, b)| a < b).collect();
        v.sort();
        let (mut idle, mut end) = (Duration::ZERO, from);
        for (a, b) in v {
            idle += a.saturating_duration_since(end);
            end = end.max(b);
        }
        idle + to.saturating_duration_since(end)
    }

    /// One report of the link: they come no faster than its interval.
    fn live_report(&self, e: Effect) -> Result<()> {
        self.input(Duration::from_millis(15), vec![(Duration::ZERO, e)])
    }

    /// Runs one input call: counts it, takes `took`, and hands `effects` to the phone, each at its time from the start.
    /// From now on it is written down what happens around the taps.
    pub fn watch_taps(&self) {
        self.0.taken.lock().unwrap().clear();
        self.state().moments = Some(Vec::new());
    }

    pub fn mark(&self, what: &'static str) {
        self.state().moment(What::Mark(what));
    }

    /// In the order in which it happened.
    pub fn moments(&self) -> Vec<Moment> {
        let mut v = self.state().moments.clone().unwrap_or_default();
        v.extend(self.0.taken.lock().unwrap().iter().map(|at| Moment { at: *at, what: What::Taken }));
        v.sort_by_key(|m| m.at);
        v
    }

    fn input(&self, took: Duration, effects: Vec<(Duration, Effect)>) -> Result<()> {
        if self.holding() {
            return Err(Error::new(Code::PhoneBusy, "Another action holds a finger down. Nothing was sent."));
        }
        self.send(took, effects)
    }

    fn send(&self, took: Duration, effects: Vec<(Duration, Effect)>) -> Result<()> {
        let start = Instant::now();
        let mut s = self.state();
        let (react, stalls) = self.begins(&mut s, start)?;
        let (took, effects) = if stalls { (took / 2, effects.into_iter().filter(|e| e.0 < took / 2).collect()) } else { (took, effects) };
        if let Some(react) = react {
            s.queue.extend(effects.into_iter().map(|(at, e)| (start + at + react, e)));
        }
        let epoch = s.epoch;
        while start.elapsed() < took && s.epoch == epoch {
            s = self.0.cv.wait_timeout(s, took - start.elapsed().min(took)).unwrap().0;
        }
        self.ends(s, start, epoch, stalls)
    }

    /// One more input. How long the phone takes to act on it, None if it won't, and whether it breaks off half way.
    fn begins(&self, s: &mut State, start: Instant) -> Result<(Option<Duration>, bool)> {
        if self.0.bluetooth_lost.load(Relaxed) {
            return Err(lost());
        }
        s.inputs += 1;
        s.last_input = start;
        let n = s.inputs;
        let stalls = std::mem::take(&mut s.stalls);
        let (now, later) = std::mem::take(&mut s.timed).into_iter().partition(|t| t.0 == n);
        s.timed = later;
        let now: Vec<(u32, Duration, Fault)> = now;
        now.into_iter().for_each(|(_, after, f)| self.apply_at(s, f, start + after));
        let react = (!self.0.ignored.load(Relaxed)).then(|| {
            let late = self.0.rough.lock().unwrap().as_mut().map_or(0.0, |r| if r.rng.chance(r.late) { r.rng.between(80.0, 300.0) } else { r.rng.between(0.0, 25.0) });
            self.0.cfg.timing.react + Duration::from_secs_f64(late / 1000.0)
        });
        Ok((react, stalls))
    }

    fn ends(&self, mut s: MutexGuard<'_, State>, start: Instant, epoch: u64, stalls: bool) -> Result<()> {
        let now = Instant::now();
        s.hands.push((start, now));
        let n = s.inputs;
        let (due, rest) = std::mem::take(&mut s.armed).into_iter().partition(|a| a.0 <= n);
        s.armed = rest;
        for (_, f) in due {
            self.apply(&mut s, f);
        }
        if s.epoch != epoch {
            return Err(Error::new(Code::Cancelled, "Input was released"));
        }
        if stalls {
            // the radio's code and words for a report that failed
            return Err(Error::new(Code::PhoneNotReady, "The phone didn't take the input: no answer in time."));
        }
        if self.0.bluetooth_lost.load(Relaxed) { Err(lost()) } else { Ok(()) }
    }

    fn type_chars(&self, s: &str) -> Result<()> {
        self.type_watched(s, &mut |_| Ok(Typing::GoOn))
    }

    /// One input, as a whole. While `watch` thinks, no letter goes out.
    fn type_watched(&self, s: &str, watch: &mut dyn FnMut(usize) -> Result<Typing>) -> Result<()> {
        if self.holding() {
            return Err(Error::new(Code::PhoneBusy, "Another action holds a finger down. Nothing was sent."));
        }
        let (each, chars) = (self.0.cfg.timing.report * 2, s.chars().collect::<Vec<_>>());
        let start = Instant::now();
        let mut st = self.state();
        let (react, stalls) = self.begins(&mut st, start)?;
        // of one that breaks off the first half goes out
        let most = if stalls { chars.len().div_ceil(2) } else { chars.len() };
        let (epoch, mut out, mut waited) = (st.epoch, 0, Duration::ZERO);
        st.letters = true;
        while st.epoch == epoch {
            let t = start.elapsed().saturating_sub(waited);
            let due = ((t.as_nanos() / each.as_nanos().max(1)) as usize + 1).min(most);
            if let Some(react) = react {
                for (i, &c) in chars.iter().enumerate().take(due).skip(out) {
                    st.queue.push_back((start + waited + each * i as u32 + react, Box::new(move |u: &mut Ui| u.typed(c))));
                }
            }
            let news = due > out;
            out = due.max(out);
            if news && out < chars.len() {
                drop(st);
                let asked = Instant::now();
                loop {
                    match watch(out) {
                        Ok(Typing::GoOn) => break,
                        Ok(Typing::ShowPointer) => {
                            let mut s = self.state();
                            if react.is_some() {
                                let p = s.ui.pointer.unwrap_or((s.ui.size().0 - 1.0, s.ui.size().1 * 0.55));
                                let now = Instant::now();
                                s.queue.push_back((now, Box::new(move |u| u.point((p.0 - 12.0, p.1), 0.02))));
                                s.queue.push_back((now + Duration::from_millis(40), Box::new(move |u| u.point(p, 0.02))));
                            }
                            drop(s);
                            std::thread::sleep(Duration::from_millis(80));
                        }
                        Err(e) => {
                            // what is out arrives
                            std::thread::sleep(react.unwrap_or_default());
                            let mut s = self.state();
                            s.hands.push((start, Instant::now()));
                            s.letters = false;
                            return Err(e);
                        }
                    }
                }
                let took = asked.elapsed();
                if took > Duration::from_millis(2) {
                    waited += took;
                }
                st = self.state();
                continue;
            }
            if t >= each * most as u32 {
                break;
            }
            st = self.0.cv.wait_timeout(st, each.max(Duration::from_millis(1))).unwrap().0;
        }
        st.letters = false;
        self.ends(st, start, epoch, stalls)
    }

    /// Bluetooth connects, with the app in front turned as it is now.
    pub fn connect(&self) {
        let turned = self.state().ui.turned();
        self.0.bound.store(turned, Relaxed);
    }

    /// Where a touch lands that a click at `p` makes. The pointer itself goes everywhere.
    fn touch(&self, p: (f32, f32)) -> (f32, f32) {
        let s = self.state();
        let (w, h) = s.ui.size();
        match s.ui.says_turned {
            _ if s.ui.turned() == self.0.bound.load(Relaxed) => p,
            _ if w > h => (p.0.min(h), p.1),
            // not measured: its content begins at the bottom of the picture
            1 => (p.0, p.1.max(h - w)),
            _ => (p.0, p.1.min(w)),
        }
    }

    /// Picture fractions to points on the phone's screen as it is turned now.
    fn place(&self, p: Point) -> (f32, f32) {
        let s = self.state();
        let turns = (4 + s.ui.rotation % 4 - self.0.rotation.load(Relaxed) % 4) % 4;
        let (x, y) = (0..turns).fold(p, |(x, y), _| (1.0 - y, x));
        let (w, h) = s.ui.size();
        ((x as f32 * w).clamp(0.0, w - 1.0), (y as f32 * h).clamp(0.0, h - 1.0))
    }

    /// The pointer's way to `p` and how long it takes: nothing when it is there.
    fn glide(&self, p: (f32, f32)) -> (Duration, Effect) {
        let mut s = self.state();
        s.catch_up(Instant::now());
        let there = s.ui.pointer.is_some_and(|q| (q.0 - p.0).hypot(q.1 - p.1) < 1.0);
        let d = if there { Duration::ZERO } else { self.0.cfg.timing.glide };
        (d, Box::new(move |u| u.point(p, d.as_secs_f64())))
    }
}

fn lost() -> Error {
    Error::new(Code::BondStale, "The phone stopped listening to this PC")
}

impl State {
    /// Everything that is due by `now` happens, each at its own time.
    fn moment(&mut self, what: What) {
        if let Some(v) = &mut self.moments {
            v.push(Moment { at: Instant::now(), what });
        }
    }

    fn catch_up(&mut self, now: Instant) {
        while let Some(i) = (0..self.queue.len()).filter(|&i| self.queue[i].0 <= now).min_by_key(|&i| self.queue[i].0) {
            let Some((at, f)) = self.queue.remove(i) else { break };
            self.ui.advance(at.saturating_duration_since(self.start));
            f(&mut self.ui);
        }
        self.ui.advance(now.saturating_duration_since(self.start));
    }
}

fn run(weak: Weak<Shared>) {
    let mut next = Instant::now();
    loop {
        let Some(sh) = weak.upgrade() else { return };
        let frame = sh.cfg.timing.frame;
        let mut s = sh.state.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        s.catch_up(now);
        if s.held.is_some_and(|t| t.elapsed() > Duration::from_secs(10)) {
            s.held = None;
            s.ui.up();
        }
        if sh.cfg.auto_lock.is_some_and(|d| s.last_input.elapsed() > d) && !s.ui.locked() {
            s.ui.lock();
        }
        if s.ui.busy() || !s.queue.is_empty() {
            match s.busy.last_mut().filter(|b| now.saturating_duration_since(b.1) < frame * 2) {
                Some(b) => b.1 = now + frame,
                None => s.busy.push((now, now + frame)),
            }
        }
        if s.capture && !sh.video_lost.load(Relaxed) && !sh.frozen.load(Relaxed) {
            let scene = s.ui.scene();
            if scene.ops != s.last_ops {
                let k = sh.cfg.model.scale;
                let (w, h) = s.ui.size();
                let even = |v: f32| (v * k) as usize & !1;
                let last = s.ring.back().filter(|f| (f.img.w, f.img.h) == (even(w), even(h))).cloned();
                let before = std::mem::take(&mut s.last_ops);
                drop(s);
                let img = match last {
                    Some(f) => canvas::Canvas::after(&f.img, k, &before, &scene.ops),
                    None => canvas::Canvas::new(even(w), even(h), k),
                }
                .draw(&scene.ops);
                std::thread::sleep(sh.cfg.timing.lag);
                let texts = scene.texts.into_iter().map(|(t, r)| (t, Rect::new(r.x * k, r.y * k, r.w * k, r.h * k))).collect();
                let pic = Arc::new(SimPicture { id: sh.ids.fetch_add(1, Relaxed) + 1, at: now, img, texts });
                let mut known = sh.pictures.lock().unwrap();
                known.retain(|p| p.strong_count() > 0);
                known.push(Arc::downgrade(&pic));
                drop(known);
                sh.black.store(scene.black, Relaxed);
                s = sh.state.lock().unwrap_or_else(|e| e.into_inner());
                s.last_ops = scene.ops;
                let (px, width, height) = pic.thumb();
                let small = phone::Small { id: pic.id, at: pic.at, width, height, luma: px.to_vec() };
                s.small.push_back(Arc::new(small));
                if s.small.len() > 304 {
                    s.small.pop_front();
                }
                let (id, of, words) = (pic.id, pic.at, pic.texts.iter().map(|t| t.0.clone()).collect());
                s.ring.push_back(pic);
                s.moment(What::Arrived { id, of, words });
                if s.ring.len() > 8 {
                    s.ring.pop_front();
                }
                sh.cv.notify_all();
            }
        }
        drop(s);
        drop(sh);
        next = (next + frame).max(Instant::now());
        std::thread::sleep(next - Instant::now());
    }
}

impl Eyes for Sim {
    fn wake(&self) -> Result<()> {
        if self.0.video_lost.load(Relaxed) {
            return Err(Error::new(Code::CaptureLost, "The phone sends no picture"));
        }
        let mut s = self.state();
        if !s.capture {
            s.capture = true;
            self.0.frozen.store(false, Relaxed);
            s.last_ops.clear();
        }
        Ok(())
    }

    fn state(&self) -> VideoState {
        let s = self.state();
        if self.0.video_lost.load(Relaxed) {
            VideoState::Lost
        } else if !s.capture {
            VideoState::Stopped
        } else if s.ring.is_empty() {
            VideoState::Starting
        } else if self.0.black.load(Relaxed) {
            VideoState::Black
        } else {
            VideoState::Live
        }
    }

    /// Like a real capture: waits while the pictures are behind what the phone shows, and gives none if that lasts.
    fn latest(&self) -> Option<Frame> {
        let end = Instant::now() + Duration::from_millis(250);
        let mut s = self.state();
        if s.ui.behind && std::thread::current().name() == Some("awake") {
            return None;
        }
        loop {
            let now = Instant::now();
            s.catch_up(now);
            if !s.capture || self.0.video_lost.load(Relaxed) {
                return None;
            }
            if let Some(f) = s.ring.back() {
                let fresh = now.saturating_duration_since(f.at) <= self.0.cfg.timing.frame * 3 / 2;
                if fresh || self.0.frozen.load(Relaxed) || s.ui.scene().ops == s.last_ops {
                    let f = f.clone();
                    s.moment(What::Looked { id: f.id });
                    return Some(f);
                }
            }
            if now >= end {
                return None;
            }
            s = self.0.cv.wait_timeout(s, Duration::from_millis(4)).unwrap().0;
        }
    }

    fn newer(&self, id: u64, wait: Duration) -> Option<Frame> {
        let end = Instant::now() + wait;
        let mut s = self.state();
        loop {
            if let Some(f) = s.ring.back().filter(|f| f.id > id) {
                return Some(f.clone());
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            s = self.0.cv.wait_timeout(s, left).unwrap().0;
        }
    }

    fn recent(&self, id: u64) -> Option<Frame> {
        self.state().ring.iter().find(|f| f.id == id).map(|f| f.clone() as Frame)
    }

    fn small(&self, after: u64) -> Vec<Arc<phone::Small>> {
        self.state().small.iter().filter(|s| s.id > after).cloned().collect()
    }

    fn record_start(&self, to: &Path, _audio: bool) -> Result<()> {
        self.state().recording = Some((to.into(), Instant::now()));
        Ok(())
    }

    fn record_stop(&self) -> Result<(PathBuf, f64)> {
        let (p, t) = self.state().recording.take().ok_or_else(|| Error::new(Code::BadRequest, "Nothing is being recorded"))?;
        Ok((p, t.elapsed().as_secs_f64()))
    }

    fn recording(&self) -> Option<f64> {
        self.state().recording.as_ref().map(|r| r.1.elapsed().as_secs_f64())
    }

    fn demo_bar(&self, on: bool) -> Result<()> {
        self.0.demo.store(on, Relaxed);
        Ok(())
    }

    fn stop(&self) {
        while self.0.capture_hangs.load(Relaxed) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut s = self.state();
        s.capture = false;
        s.ring.clear();
        s.small.clear();
    }
}

impl phone::Live for Sim {
    fn live_to(&self, p: Point) -> Result<()> {
        let (p, down) = (self.place(p), self.state().held.is_some());
        let q = self.touch(p);
        self.live_report(Box::new(move |u| {
            u.point(p, 0.001);
            if down {
                u.drag_to(q);
            }
        }))
    }

    fn live_buttons(&self, p: Point, buttons: u8) -> Result<()> {
        let down = self.state().held.is_some();
        if buttons & phone::LEFT == 0 {
            if down {
                self.live_to(p)?;
                self.state().held = None;
                return self.live_report(Box::new(Ui::up));
            }
            // the menu that the right button opens has no picture here, but it was asked for
            if buttons & phone::RIGHT != 0 {
                self.state().calls.push("right button".into());
            }
            return self.live_report(Box::new(|_| ()));
        }
        if down {
            return Ok(());
        }
        let p = self.place(p);
        let q = self.touch(p);
        self.state().held = Some(Instant::now());
        self.live_report(Box::new(move |u| {
            u.point(p, 0.001);
            u.down(q);
        }))
    }

    fn live_wheel(&self, p: Point, _dx_pt: f64, dy_pt: f64) -> Result<bool> {
        let (p, mice) = (self.place(p), self.takes_mice());
        self.live_report(Box::new(move |u| {
            u.point(p, 0.001);
            u.wheel(if mice { dy_pt } else { 0.0 });
        }))?;
        Ok(false)
    }

    fn live_keys(&self, mods: u8, key: u8) -> Result<()> {
        use input::keys::{self, Stroke};
        let old = std::mem::replace(&mut self.state().live_key, key);
        if key == 0 || key == old {
            return self.live_report(Box::new(|_| ()));
        }
        let s = Stroke { mods, usage: key };
        if let Some(c) = (' '..='~').find(|c| keys::us_char(*c) == Some(s)) {
            return self.live_report(Box::new(move |u| u.typed(c)));
        }
        const NAMED: [&str; 10] = ["return", "backspace", "esc", "tab", "up", "down", "left", "right", "space", "delete"];
        let held: String = [(keys::CMD, "cmd+"), (keys::CTRL, "ctrl+"), (keys::ALT, "alt+"), (keys::SHIFT, "shift+")].iter().filter(|m| mods & m.0 != 0).map(|m| m.1).collect();
        let plain = |n: &str| keys::chord(n) == Some(Stroke { mods: 0, usage: key });
        let name = NAMED.iter().find(|n| plain(n)).map(|n| n.to_string()).or_else(|| ('!'..='~').find(|c| plain(&c.to_string())).map(|c| c.to_ascii_lowercase().to_string()));
        let chord = format!("{held}{}", name.unwrap_or_else(|| format!("usage {key}")));
        self.live_report(Box::new(move |u| u.key(&chord)))
    }

    fn live_on(&self) {
        let mut s = self.state();
        s.held = s.held.map(|_| Instant::now());
    }
}

impl Hands for Sim {
    fn ready(&self) -> bool {
        !self.0.bluetooth_lost.load(Relaxed)
    }

    fn set_rotation(&self, q: u8) {
        self.0.rotation.store(q % 4, Relaxed);
    }

    fn point(&self, p: Point) -> Result<()> {
        let p = self.place(p);
        let (d, go) = self.glide(p);
        if self.0.asleep.swap(false, Relaxed) || self.chance(|r| r.lost) {
            return self.input(d, Vec::new());
        }
        self.input(d, vec![(Duration::ZERO, go)])
    }

    fn tap(&self, p: Point, count: u32) -> Result<()> {
        self.state().moment(What::Down);
        let (p, t) = (self.place(p), self.0.cfg.timing);
        let (mut at, go) = self.glide(p);
        let p = self.touch(p);
        let mut e = vec![(Duration::ZERO, go)];
        for _ in 0..count {
            at += t.press;
            let sim = Arc::downgrade(&self.0);
            e.push((at, Box::new(move |u: &mut Ui| {
                if let Some(s) = sim.upgrade() {
                    s.taken.lock().unwrap().push(Instant::now());
                }
                u.tap(p)
            })));
            at += t.press;
        }
        if self.0.asleep.swap(false, Relaxed) {
            e.clear();
        }
        self.input(at - t.press, e)
    }

    fn press(&self, p: Point) -> Result<()> {
        let (p, t) = (self.place(p), self.0.cfg.timing);
        self.state().held = Some(Instant::now());
        let (d, go) = self.glide(p);
        let p = self.touch(p);
        self.input(d + t.report, vec![(Duration::ZERO, go), (d, Box::new(move |u| u.down(p)))])
    }

    fn release(&self) -> Result<()> {
        self.state().held = None;
        self.input(self.0.cfg.timing.report, vec![(Duration::ZERO, Box::new(Ui::up))])
    }

    fn long_press(&self, p: Point, hold: Duration) -> Result<()> {
        self.drag(&[p], hold, Duration::ZERO, Duration::ZERO)
    }

    fn drag(&self, path: &[Point], hold: Duration, took: Duration, rest: Duration) -> Result<()> {
        let path: Vec<_> = path.iter().map(|&p| self.place(p)).collect();
        let Some(&first) = path.first() else { return Err(Error::new(Code::BadRequest, "A drag needs a path")) };
        let t = self.0.cfg.timing;
        let (d, go) = self.glide(first);
        let down = self.touch(first);
        let mut e = vec![(Duration::ZERO, go), (d, Box::new(move |u: &mut Ui| u.down(down)) as Effect)];
        // iOS swallows the first part of a pressed move when it didn't take the mice: 200 points gave 105 to 188, and a
        // way of 38 was a tap
        let numb = if self.takes_mice() && !self.0.raw.load(Relaxed) { 0.0 } else { NUMB };
        let mut away = false;
        let steps = (took.as_millis() / 8).max(1) as usize;
        let mut at = d + hold;
        if path.len() > 1 {
            for i in 1..=steps {
                let k = i as f32 / steps as f32 * (path.len() - 1) as f32;
                let j = (k as usize).min(path.len() - 2);
                let (a, b, f) = (path[j], path[j + 1], k - j as f32);
                let p = (a.0 + (b.0 - a.0) * f, a.1 + (b.1 - a.1) * f);
                at += took / steps as u32;
                away |= (p.0 - first.0).hypot(p.1 - first.1) >= numb;
                if !away {
                    continue;
                }
                let q = self.touch(p);
                e.push((at, Box::new(move |u: &mut Ui| {
                    u.point(p, 0.001);
                    u.drag_to(q);
                })));
            }
        }
        at += rest;
        e.push((at, Box::new(Ui::up)));
        self.state().held = Some(Instant::now());
        let r = self.input(at + t.report, e);
        self.state().held = None;
        r
    }

    fn wheel(&self, p: Point, down: i32, _right: i32) -> Result<()> {
        self.0.raw.store(false, Relaxed);
        let (at, t, unit, mice) = (self.place(p), self.0.cfg.timing, self.0.cfg.wheel, self.takes_mice());
        // a wheel step moves this many points
        let (d, go) = self.glide(at);
        self.input(d + t.report * down.unsigned_abs().max(1), vec![(Duration::ZERO, go), (d, Box::new(move |u| u.wheel(if mice { down as f64 * unit } else { 0.0 })))])
    }

    /// The bursts that the real hand sends, each as far as this phone goes for it, and only while it has the mice.
    fn roll(&self, p: Point, dx_pt: f64, dy_pt: f64) -> Result<()> {
        self.0.raw.store(false, Relaxed);
        self.0.rolls.fetch_add(1, Relaxed);
        let lost = self.0.lost_rolls.fetch_update(Relaxed, Relaxed, |n| n.checked_sub(1)).is_ok() || self.chance(|r| r.lost);
        let far = 1.0 + self.0.far_roll.swap(0, Relaxed) as f64 / 100.0;
        let t = input::Tuning::default();
        let (mut at, go) = self.glide(self.place(p));
        let mut e: Vec<(Duration, Effect)> = vec![(Duration::ZERO, go)];
        for (upright, d_pt) in [(true, dy_pt), (false, dx_pt)] {
            for (i, (n, gap, pt)) in t.split(d_pt).into_iter().enumerate() {
                let k = t.bursts.iter().position(|b| (b.0, b.1) == (n, gap)).unwrap_or(0);
                let mut pt = pt * far * d_pt.signum();
                if let Some(r) = self.0.rough.lock().unwrap().as_mut() {
                    let gain = r.gains.get(k).copied().unwrap_or(1.0) * r.rng.between(1.0 - r.scatter, 1.0 + r.scatter);
                    // however far apart, each turn counts for itself: 3 points, and 3 turns never went less than 6 in all
                    let least = if gain < 1.0 { n as f64 * 3.0 * r.rng.between(0.67, 1.0) } else { 0.0 };
                    pt = (pt.abs() * gain).max(least.min(pt.abs())) * d_pt.signum();
                    if i > 0 && r.rng.chance(r.merged) {
                        pt += r.rng.between(50.0, 200.0) * d_pt.signum();
                    }
                }
                for _ in 0..n {
                    let sim = self.clone();
                    e.push((at, Box::new(move |u| {
                        let pt = if sim.takes_mice() && !lost { pt / n as f64 } else { 0.0 };
                        if upright { u.wheel(pt) } else { u.pan(pt) }
                    })));
                    at += gap;
                }
                at += t.burst_gap - gap;
            }
        }
        self.input(at, e)
    }

    /// One to one, as with a finger that stops before it lifts.
    fn scroll(&self, p: Point, dx_pt: f64, dy_pt: f64, fling: bool) -> Result<()> {
        let (w, h) = self.state().ui.size();
        let to = (p.0 - dx_pt / w as f64, p.1 - dy_pt / h as f64);
        let took = Duration::from_millis(250);
        self.drag(&[p, to], Duration::ZERO, took, if fling { Duration::ZERO } else { Duration::from_millis(100) })
    }

    fn park(&self) -> Result<()> {
        // the way there is taken for the pointer's own only if it ends where the real hand's does
        let p = self.place(input::Tuning::default().park);
        self.input(self.0.cfg.timing.report, vec![(Duration::ZERO, self.glide(p).1)])
    }

    fn text(&self, s: &str) -> Result<()> {
        self.text_watched(s, &mut |_| Ok(Typing::GoOn))
    }

    fn text_watched(&self, s: &str, watch: &mut dyn FnMut(usize) -> Result<Typing>) -> Result<()> {
        let bad: String = s.chars().filter(|c| !(' '..='~').contains(c) && *c != '\n').collect();
        let any = { let s = self.state(); s.characters == Characters::Taken && s.unicode.as_ref().is_some_and(|u| u.1) };
        if !bad.is_empty() && !any {
            return Err(Error::new(Code::UntypableText, format!("The keyboard layout has no key for: {bad}")));
        }
        self.type_watched(s, watch)
    }

    fn next_way(&self) -> bool {
        let mut s = self.state();
        let i = s.tried.0;
        s.ways[i] = (s.ways[i] + 1) % (SWIPE + 1);
        let more = s.tried.1 < SWIPE;
        s.tried = (i, if more { s.tried.1 + 1 } else { 0 }, more);
        more
    }

    fn way(&self, what: &str) -> phone::Way {
        let s = self.state();
        match s.ways[(what != "home") as usize] {
            0 => phone::Way::First,
            SWIPE => phone::Way::Gesture,
            _ => phone::Way::Key,
        }
    }

    fn forget_way(&self, what: &str) {
        let mut s = self.state();
        let i = (what != "home") as usize;
        s.ways[i] = 0;
        s.tried = (i, 0, false);
    }

    fn key(&self, chord: &str) -> Result<()> {
        let c = as_taken(chord);
        self.input(self.0.cfg.timing.report * 2, vec![(Duration::ZERO, Box::new(move |u| u.key(&c)))])
    }

    fn home(&self) -> Result<()> {
        let keys = self.by_way(0, Ui::home);
        if self.state().ways[0] == SWIPE {
            // iOS answers 0.5 s after the press began, long after the finger has left
            return self.input(Duration::from_millis(150), vec![(Duration::from_millis(500), Box::new(Ui::swipe_home))]);
        }
        self.input(self.0.cfg.timing.report * 4, keys)
    }

    fn spotlight(&self) -> Result<()> {
        self.input(self.0.cfg.timing.report * 2, self.by_way(1, Ui::spotlight))
    }

    fn app_switcher(&self) -> Result<()> {
        self.input(self.0.cfg.timing.report * 4, self.by_way(1, Ui::switcher))
    }

    fn system(&self, item: SystemMenu) -> Result<()> {
        // what has a key on a stock phone; the rest is only in the AssistiveTouch menu
        let effect: Effect = match item {
            SystemMenu::ControlCenter => Box::new(|u| u.go(Place::ControlCenter)),
            SystemMenu::NotificationCenter => Box::new(|u| u.go(Place::NotificationCenter)),
            SystemMenu::AppSwitcher => Box::new(Ui::switcher),
            SystemMenu::VolumeUp => Box::new(|u| u.system.push("Volume Up".into())),
            SystemMenu::VolumeDown => Box::new(|u| u.system.push("Volume Down".into())),
            SystemMenu::Mute => Box::new(|u| u.system.push("Mute".into())),
            _ => return Err(Error::new(Code::NotPermitted, "No key does this")),
        };
        self.input(self.0.cfg.timing.report * 2, vec![(Duration::ZERO, effect)])
    }

    fn keyboard(&self, _mode: KeyboardMode) -> Result<()> {
        self.input(self.0.cfg.timing.report, Vec::new())
    }

    fn release_all(&self) {
        let quiet = self.quiet();
        let mut s = self.state();
        s.epoch += 1;
        if quiet {
            // its way up is still to arrive
            return self.0.cv.notify_all();
        }
        // a call that has ended sent everything: iOS acts on that all the same, a moment later
        if s.letters || s.hands.last().is_some_and(|h| h.1 >= s.last_input) {
            s.catch_up(Instant::now() + self.0.cfg.timing.react);
        }
        // what was still on its way never happens
        s.queue.clear();
        s.live_key = 0;
        if s.held.take().is_some() {
            s.ui.up();
        }
        self.0.cv.notify_all();
    }

    fn nudge(&self) -> Result<()> {
        self.state().nudges += 1;
        if self.holding() {
            return Ok(());
        }
        self.input(self.0.cfg.timing.report, Vec::new())
    }
}

/// A chord by the one name that the pages here know it by. The hands take its parts in any order, more than once, and by
/// other names too.
fn as_taken(chord: &str) -> String {
    let all = chord.to_ascii_lowercase();
    let Some(s) = input::keys::chord(chord).filter(|_| all.trim().len() > 1 && !all.ends_with('+')) else { return all };
    let parts: Vec<&str> = all.split('+').map(str::trim).collect();
    let modifier = |p: &str| matches!(p, "cmd" | "command" | "ctrl" | "control" | "alt" | "option" | "opt" | "shift");
    let key = match parts.iter().find(|p| !modifier(p)) {
        Some(&"escape") => "esc",
        Some(&"delete") => "backspace",
        Some(k) => k,
        None => return all,
    };
    let held = [(input::keys::CMD, "cmd+"), (input::keys::CTRL, "ctrl+"), (input::keys::ALT, "alt+")].iter().filter(|m| s.mods & m.0 != 0).map(|m| m.1);
    held.chain(parts.contains(&"shift").then_some("shift+")).chain([key]).collect()
}

fn no_file(p: &str) -> Error {
    Error::new(Code::DeviceError, format!("No such file on the phone: {p}"))
}

fn disk(e: std::io::Error) -> Error {
    Error::new(Code::DeviceError, format!("Cannot use the file on this PC: {e}"))
}

impl Device for Sim {
    fn facts(&self) -> Result<Facts> {
        let c = &self.0.cfg;
        // not under the lock of `state`
        let slow = self.state().ui.slow_facts;
        std::thread::sleep(Duration::from_secs_f64(slow));
        let language = {
            let mut s = self.state();
            if s.ui.fails > 0 {
                s.ui.fails -= 1;
                return Err(Error::new(Code::DeviceError, "The iPhone closed the connection."));
            }
            s.ui.language
        };
        Ok(Facts {
            name: c.name.clone(),
            model: "iPhone14,8".into(),
            ios: "26.4.2".into(),
            udid: c.udid.clone(),
            bluetooth_address: c.bluetooth_address.clone(),
            language: Some(language.into()),
            locked: {
                let s = self.state();
                if s.ui.mute_until.is_some_and(|t| Instant::now() < t) { None } else { s.ui.says_locked.unwrap_or(Some(s.ui.locked() && !s.ui.no_passcode)) }
            },
            time: Some("2026-12-27T09:41:00Z".into()),
        })
    }
    fn locked(&self) -> Result<Option<bool>> {
        while self.state().ui.hangs {
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(Device::facts(self)?.locked)
    }
    fn lock_notices(&self, on: &mut dyn FnMut(phone::Notice), stop: &dyn Fn() -> bool) -> Result<()> {
        let look = || {
            let s = self.state();
            (s.ui.tells, s.ui.locked(), s.ui.display_on)
        };
        let mut was = look();
        if was.0.is_none() {
            return Err(Error::new(Code::DeviceError, "This phone doesn't tell"));
        }
        on(phone::Notice::Listening);
        while !stop() {
            let now = look();
            if (now.1, now.2) != (was.1, was.2) {
                std::thread::sleep(Duration::from_secs_f64(now.0.unwrap_or(0.0)));
                on(if now.2 != was.2 { phone::Notice::Display } else { phone::Notice::Lock });
                was = now;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        Ok(())
    }
    fn battery(&self) -> Result<Battery> {
        Ok(Battery { percent: 81, charging: true })
    }
    fn storage(&self) -> Result<Storage> {
        Ok(Storage { total: 128_000_000_000, free: 40_000_000_000 })
    }
    fn orientation(&self) -> Result<u8> {
        let mut s = self.state();
        s.ui.turn_asked += 1;
        if s.ui.turn_unknown {
            return Err(Error::new(Code::DeviceError, "The iPhone does not say which way its screen is turned"));
        }
        Ok(if s.ui.says_turned > 0 { s.ui.says_turned } else { s.ui.rotation })
    }
    fn switch(&self, which: Switch) -> Result<Option<bool>> {
        let f = self.state().on_switch.take();
        if let Some(f) = f {
            f();
        }
        let s = self.state();
        Ok((!s.ui.switch_silent).then_some(if which == Switch::Zoom { s.ui.zoom } else { s.ui.assistive }))
    }
    fn set_switch(&self, which: Switch, on: bool) -> Result<()> {
        let mut s = self.state();
        s.calls.push(format!("switch {which:?} {on}"));
        if s.ui.switch_refused {
            return Err(Error::new(Code::DeviceError, "The iPhone did not take the setting"));
        }
        *(if which == Switch::Zoom { &mut s.ui.zoom } else { &mut s.ui.assistive }) = on;
        Ok(())
    }
    fn apps(&self, system: bool) -> Result<Vec<AppInfo>> {
        self.state().lists += 1;
        if self.state().ui.unlisted {
            return Err(Error::new(Code::DeviceError, "The list of apps can't be read"));
        }
        let odd = self.state().ui.odd_binaries;
        let program = |id: &str| if odd && id == "com.example.buddy" { "BuddyCore".to_owned() } else { String::new() };
        let info = |&(name, id): &(&str, &str)| AppInfo { bundle_id: id.into(), name: name.into(), version: "1.0".into(), system: id.starts_with("com.apple"), file_sharing: false, executable: program(id) };
        let twin = self.state().ui.twin.map(|n| (n, "com.example.twin"));
        let listed = self.state().ui.listed_as.clone();
        let spelled = |mut a: AppInfo| {
            if let Some(l) = listed.iter().find(|l| l.0 == a.name) {
                a.name = l.1.into();
            }
            a
        };
        Ok(APPS.iter().chain(twin.as_ref()).map(info).map(spelled).filter(|a| system || !a.system).collect())
    }
    fn install(&self, ipa: &Path, progress: &dyn Fn(u32), stop: &dyn Fn() -> bool) -> Result<()> {
        self.copy_in(progress, stop)?;
        progress(100);
        self.state().calls.push(format!("install {}", ipa.display()));
        Ok(())
    }
    fn uninstall(&self, id: &str) -> Result<()> {
        // as the real one, which would report success for anything
        if !self.apps(true)?.iter().any(|a| a.bundle_id == id) {
            return Err(Error::new(Code::BadRequest, "There is no app with that bundle ID on the iPhone."));
        }
        self.state().calls.push(format!("uninstall {id}"));
        Ok(())
    }
    fn syslog(&self, process: Option<&str>, contains: Option<&str>, line: &mut dyn FnMut(String), stop: &dyn Fn() -> bool) -> Result<()> {
        let mut n = 0;
        while !stop() {
            for p in ["SpringBoard", "backboardd"] {
                let l = format!("Dec 27 09:41:00 {p}[42] <Notice>: line {n}");
                if process.is_none_or(|q| q == p) && contains.is_none_or(|c| l.contains(c)) {
                    line(l);
                }
            }
            if process.is_none() && self.state().ui.odd_binaries {
                line(format!("Dec 27 09:41:00 BuddyCore(UIKit)[9] <Notice>: line {n}"));
            }
            // an app that logs its field as it is typed
            if process == Some("Garden") {
                let t = self.ui(|u| u.logged_text());
                line(format!("Dec 27 09:41:00 Garden[7] <Notice>: field '{t}'"));
            }
            n += 1;
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }
    fn crashes(&self) -> Result<Vec<FileEntry>> {
        let mut names = vec!["Buddy-2026-12-26.ips"];
        if self.state().ui.odd_binaries {
            names.extend(["Retired/Buddy.cpu_resource-2026-12-25.ips", "BuddyCore-2026-12-24.ips", "Odd-2026-12-23.ips", "Part-2026-12-22.ips", "JetsamEvent-2026-12-21.ips", "Notes-2026-12-20.ips"]);
        }
        Ok(names.into_iter().map(|n| FileEntry { name: n.into(), dir: false, size: 5, modified: None }).collect())
    }
    fn crash_pull(&self, name: &str, to: &Path) -> Result<u64> {
        if name == "Odd-2026-12-23.ips" && self.state().ui.odd_binaries {
            std::fs::write(to, b"{\"app_name\":\"Odd\",\"bundleID\":\"com.example.buddy\"}\n{}").map_err(disk)?;
            return Ok(5);
        }
        if name == "Part-2026-12-22.ips" && self.state().ui.odd_binaries {
            std::fs::write(to, b"{\"app_name\":\"Part\",\"bundleID\":\"com.example.buddy.widget\"}\n{}").map_err(disk)?;
            return Ok(5);
        }
        if name == "JetsamEvent-2026-12-21.ips" && self.state().ui.odd_binaries {
            std::fs::write(to, b"{\"bug_type\":\"298\"}\n{\"largestProcess\":\"BuddyCore\",\"processes\":[{\"name\":\"BuddyCore\"},{\"name\":\"Notes\"},{\"name\":\"averylongdaemonn\"}]}").map_err(disk)?;
            return Ok(5);
        }
        // names in places of no report that is taken apart
        let odd: &[u8] = match name {
            "JetsamEvent-2026-12-19.ips" => b"{\"bug_type\":\"298\"}\n{\"frontmost\":\"BuddyCore\",\"processes\":[{\"name\":\"Notes\"}]}",
            "panic-full-2026-12-18.ips" => b"{\"bug_type\":\"210\"}\n{\"panicString\":\"at \\/var\\/Buddy.app\\/x\"}",
            "panic-full-2026-12-17.ips" => b"{\"bug_type\":\"210\"}\nran: averylongdaemonn (12)",
            "panic-full-2026-12-16.ips" => b"{\"bug_type\":\"210\"}\nran: Notes (12), buddying (13), averylong (14)",
            "panic-full-2026-12-15.ips" => b"{\"bug_type\":\"210\"}\nran: Buddy (12), Notes (13)",
            "Notes-2026-12-20.ips" => b"{\"app_name\":\"Notes\",\"bundleID\":\"com.apple.mobilenotes\"}\n{\"procName\":\"Notes\"}",
            _ => b"",
        };
        if !odd.is_empty() && self.state().ui.odd_binaries {
            std::fs::write(to, odd).map_err(disk)?;
            return Ok(odd.len() as u64);
        }
        if name != "Buddy-2026-12-26.ips" {
            return Err(no_file(name));
        }
        std::fs::write(to, b"crash").map_err(disk)?;
        Ok(5)
    }
    fn packets(&self, to: &Path, stop: &dyn Fn() -> bool) -> Result<u64> {
        while !stop() {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::fs::write(to, b"pcap").map_err(disk)?;
        Ok(4)
    }
    fn ls(&self, _app: Option<&str>, path: &str) -> Result<Vec<FileEntry>> {
        let dir = path.trim_matches('/');
        let s = self.state();
        let mut v: Vec<FileEntry> = Vec::new();
        for (k, data) in &s.files {
            let rest = if dir.is_empty() { Some(k.as_str()) } else { k.strip_prefix(dir).and_then(|r| r.strip_prefix('/')) };
            let Some(rest) = rest else { continue };
            let (name, is_dir) = rest.split_once('/').map_or((rest, false), |(d, _)| (d, true));
            if !v.iter().any(|e| e.name == name) {
                v.push(FileEntry { name: name.into(), dir: is_dir, size: if is_dir { 0 } else { data.len() as u64 }, modified: None });
            }
        }
        if v.is_empty() { Err(no_file(path)) } else { Ok(v) }
    }
    fn pull(&self, app: Option<&str>, path: &str, to: &Path) -> Result<u64> {
        if app == Some("com.iphonemcp.inputprobe") && path.ends_with("events-1.jsonl") {
            let log = self.state().ui.lab_log().ok_or_else(|| no_file(path))?;
            std::fs::write(to, &log).map_err(disk)?;
            return Ok(log.len() as u64);
        }
        if app == Some("com.iphonemcp.inputprobe") && path.ends_with("latest.json") {
            // the parts of the probe's own summary that a test can compare with
            let s = self.state();
            let (u, (w, h)) = (&s.ui, s.ui.size());
            let tab = u.stack.get(1).and_then(|t| t.get(..1)).and_then(|n| n.parse::<u32>().ok()).unwrap_or(1);
            let quoted: String = u.note.chars().map(|c| if c == '"' || c == '\\' { ' ' } else { c }).collect();
            let j = format!(
                r#"{{"file":"events-1.jsonl","tab":{tab},"launch":{},"nav":"{}","dark":{},"counts":{{"switch":{}}},"screen":{{"w":{w},"h":{h},"contentY":110}},"scroll":{{"nav{}":{{"offsetY":{}}},"list":{{"offsetY":{}}},"carousel":{{"offsetX":{}}}}},"text":{{"text":"{quoted}"}}}}"#,
                u.starts("InputProbe"),
                match u.stack.last() {
                    Some(&"8Nav") => "Orchard",
                    Some(p) if u.in_nav() => p,
                    _ => "",
                },
                u.black,
                u.on.len(),
                u.stack.len().saturating_sub(2),
                u.offset(),
                u.offset(),
                u.strip()
            );
            drop(s);
            std::fs::write(to, &j).map_err(disk)?;
            return Ok(j.len() as u64);
        }
        let s = self.state();
        let d = s.files.get(path.trim_matches('/')).ok_or_else(|| no_file(path))?;
        std::fs::write(to, d).map_err(disk)?;
        Ok(d.len() as u64)
    }
    fn push(&self, _app: Option<&str>, from: &Path, path: &str, stop: &dyn Fn() -> bool) -> Result<u64> {
        self.copy_in(&|_| (), stop)?;
        let d = std::fs::read(from).map_err(disk)?;
        let n = d.len() as u64;
        self.state().files.insert(path.trim_matches('/').into(), d);
        Ok(n)
    }
    fn delete(&self, _app: Option<&str>, path: &str) -> Result<()> {
        self.state().files.remove(path.trim_matches('/')).map(|_| ()).ok_or_else(|| no_file(path))
    }
    fn reboot(&self) -> Result<()> {
        self.state().calls.push("reboot".into());
        Ok(())
    }
    fn shut_down(&self) -> Result<()> {
        self.state().calls.push("shut_down".into());
        Ok(())
    }
    fn sleep(&self) -> Result<()> {
        let mut s = self.state();
        s.calls.push("sleep".into());
        s.ui.lock();
        Ok(())
    }
    fn post(&self, name: &str) -> Result<()> {
        self.state().calls.push(format!("post {name}"));
        Ok(())
    }
}

struct Note {
    n: Notification,
    at: Instant,
    gone: bool,
    stuck: bool,
}

impl Note {
    fn of(&self, app: &str) -> bool {
        self.n.app.eq_ignore_ascii_case(app) || self.n.app_id.eq_ignore_ascii_case(app)
    }

    fn calls(&self) -> bool {
        self.n.category == "incoming_call"
    }
}

impl Sim {
    fn shares(&self) -> Result<()> {
        if self.0.sharing.load(Relaxed) { Ok(()) } else { Err(Error::new(Code::NotificationsOff, "Sharing is off")) }
    }

    fn name_app(&self, app: &str) -> Result<()> {
        self.shares()?;
        let (app, mut s) = (app.to_lowercase(), self.state());
        if !s.named.contains(&app) {
            s.named.push(app);
        }
        Ok(())
    }

    fn until<T>(&self, most: Duration, cancelled: &dyn Fn() -> bool, mut f: impl FnMut(&[Note]) -> Option<T>) -> Result<T> {
        let end = Instant::now() + most;
        let mut s = self.state();
        loop {
            if let Some(t) = f(&s.notes) {
                return Ok(t);
            }
            let left = end.saturating_duration_since(Instant::now());
            if cancelled() {
                return Err(Error::new(Code::Cancelled, "Cancelled"));
            }
            if left.is_zero() {
                return Err(Error::new(Code::WaitTimeout, "None arrived in time"));
            }
            s = self.0.cv.wait_timeout(s, left.min(Duration::from_millis(50))).unwrap().0;
        }
    }
}

/// The parts of a phone's notifications that tools can tell apart. How a real one behaves on the air is tested in `bt`.
impl Messages for Sim {
    fn state(&self) -> Tri {
        if self.0.sharing.load(Relaxed) { Tri::On } else { Tri::Off }
    }
    fn overview(&self) -> Result<NotificationOverview> {
        self.shares()?;
        let mut apps: Vec<AppCount> = Vec::new();
        for x in self.state().notes.iter().filter(|x| !x.gone) {
            match apps.iter_mut().find(|a| a.app_id == x.n.app_id) {
                Some(a) => a.count += 1,
                None => apps.push(AppCount { app_id: x.n.app_id.clone(), app: x.n.app.clone(), count: 1 }),
            }
        }
        Ok(NotificationOverview { apps, complete: true })
    }
    fn read(&self, app: &str, _: &dyn Fn() -> bool) -> Result<ReadOut> {
        self.name_app(app)?;
        Ok(ReadOut { notifications: self.state().notes.iter().rev().filter(|x| !x.gone && x.of(app)).map(|x| x.n.clone()).collect(), unread: 0 })
    }
    fn next(&self, app: &str, pass: &dyn Fn(&Notification) -> bool, most: Duration, cancelled: &dyn Fn() -> bool) -> Result<Notification> {
        self.name_app(app)?;
        let mut seen = self.state().notes.len();
        self.until(most, cancelled, |v| {
            let n = v[seen..].iter().find(|x| !x.n.pre_existing && x.of(app) && pass(&x.n)).map(|x| x.n.clone());
            seen = v.len();
            n
        })
    }
    fn arrived(&self) -> Option<Arrived> {
        let s = self.0.sharing.load(Relaxed).then(|| self.state())?;
        let last = s.notes.iter().rposition(|x| !x.n.pre_existing);
        Some(Arrived { number: last.map_or(0, |i| i as u64 + 1), ago: last.map(|i| s.notes[i].at.elapsed()) })
    }
    fn arrives(&self, app: &str, since: Option<u64>, most: Duration, cancelled: &dyn Fn() -> bool) -> Result<()> {
        self.shares()?;
        let since = since.map_or(self.state().notes.len(), |n| n as usize);
        self.until(most, cancelled, |v| v.iter().skip(since).any(|x| !x.n.pre_existing && x.of(app)).then_some(()))
    }
    fn code(&self, app: &str, most: Duration, cancelled: &dyn Fn() -> bool) -> Result<OneTimeCode> {
        self.name_app(app)?;
        self.until(most, cancelled, |v| {
            v.iter().rev().filter(|x| !x.n.pre_existing && x.of(app) && x.at.elapsed() <= Duration::from_secs(300)).find_map(|x| {
                let code = x.n.message.split(' ').find(|w| w.len() == 6 && w.bytes().all(|b| b.is_ascii_digit()))?.into();
                Some(OneTimeCode { code, app: x.n.app.clone(), app_id: x.n.app_id.clone(), age: x.at.elapsed() })
            })
        })
    }
    fn allow(&self, app: &str) -> Result<()> {
        self.name_app(app)
    }
    fn forget(&self, app: &str) -> Result<()> {
        self.state().named.retain(|a| !a.eq_ignore_ascii_case(app));
        Ok(())
    }
    fn calling(&self) -> Option<bool> {
        let sharing = self.0.sharing.load(Relaxed);
        sharing.then(|| self.state().notes.iter().any(|x| x.calls() && !x.gone && !x.n.pre_existing && x.at.elapsed() < Duration::from_secs(60)))
    }
    fn known(&self, id: u32) -> Option<Notification> {
        self.state().notes.iter().find(|x| x.n.id == id && !x.gone).map(|x| x.n.clone())
    }
    fn press(&self, id: u32, label: &str, confirm: bool) -> Result<Pressed> {
        self.shares()?;
        let mut s = self.state();
        let State { notes, named, calls, .. } = &mut *s;
        let Some(x) = notes.iter_mut().find(|x| x.n.id == id && !x.gone) else { return Err(Error::new(Code::BadRequest, "There is no such notification")) };
        if !named.iter().any(|a| x.of(a)) {
            return Err(Error::new(Code::BadRequest, "Its app was not named"));
        }
        let is = |l: &Option<String>| l.as_deref() == Some(label);
        let positive = match (is(&x.n.positive), is(&x.n.negative)) {
            (true, true) => return Err(Error::new(Code::NotPermitted, "Both buttons have that label")),
            (false, false) => return Err(Error::new(Code::BadRequest, "No button has exactly that label")),
            (p, _) => p,
        };
        if !confirm {
            return Err(Error::new(Code::NotPermitted, "Ask the user first"));
        }
        calls.push(format!("press {id} {positive}"));
        if x.stuck && !positive {
            return Err(Error::new(Code::NotConfirmed, "It was sent, and nothing came of it"));
        }
        x.gone = !positive;
        Ok(if positive { Pressed::Sent } else { Pressed::Gone })
    }
    fn clearing(&self, app: &str, _: &dyn Fn() -> bool) -> Result<Clearing> {
        self.shares()?;
        let mut c = Clearing { app: app.into(), labels: Vec::new(), without: 0 };
        for x in self.state().notes.iter().filter(|x| !x.gone && x.of(app) && !x.calls()) {
            c.app.clone_from(&x.n.app);
            match &x.n.negative {
                Some(l) => match c.labels.iter_mut().find(|y| y.0 == *l) {
                    Some(y) => y.1.push(x.n.id),
                    None => c.labels.push((l.clone(), vec![x.n.id])),
                },
                None => c.without += 1,
            }
        }
        Ok(c)
    }
    fn clear(&self, app: &str, label: &str, ids: &[u32], confirm: bool, cancelled: &dyn Fn() -> bool) -> Result<Cleared> {
        if !self.clearing(app, cancelled)?.labels.iter().any(|l| l.0 == label) {
            return Err(Error::new(Code::BadRequest, "No button has exactly that label"));
        }
        if !confirm {
            return Err(Error::new(Code::NotPermitted, "Ask the user first"));
        }
        let mut c = Cleared::default();
        let mut s = self.state();
        let State { notes, calls, .. } = &mut *s;
        for x in notes.iter_mut().rev().filter(|x| !x.gone && x.of(app) && !x.calls() && x.n.negative.as_deref() == Some(label)) {
            if !ids.contains(&x.n.id) {
                c.left += 1;
                continue;
            }
            if c.stopped.is_none() && cancelled() {
                c.stopped = Some(Stopped::Cancelled);
            }
            if c.stopped.is_some() {
                c.left += 1;
                continue;
            }
            calls.push(format!("press {} false", x.n.id));
            if x.stuck {
                (c.not_confirmed, c.left, c.stopped) = (1, c.left + 1, Some(Stopped::NotConfirmed));
            } else {
                (x.gone, c.cleared) = (true, c.cleared + 1);
            }
        }
        c.vanished = ids.iter().filter(|i| !notes.iter().any(|x| x.n.id == **i)).count();
        Ok(c)
    }
    fn retry(&self) {
        if self.0.shared_unseen.swap(false, Relaxed) {
            self.0.sharing.store(true, Relaxed);
        }
    }
    fn know_apps(&self, _: Vec<(String, String)>) {}
    fn playing(&self, _: &dyn Fn() -> bool) -> Result<Playing> {
        Err(Error::not_built("The player"))
    }
    fn player(&self, _: Play, _: Option<&str>, _: bool, _: &dyn Fn() -> bool) -> Result<PlayOutcome> {
        Err(Error::not_built("The player"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notification_counts_though_it_is_gone() {
        let s = Sim::new(Config::default());
        let n = |id, app: &str, pre_existing| Notification {
            id, app_id: format!("com.{app}"), app: app.into(), title: String::new(), subtitle: String::new(), message: String::new(), date: String::new(),
            category: "other".into(), pre_existing, positive: None, negative: None,
        };
        s.notify(n(1, "Mail", true));
        assert_eq!(s.arrived(), Some(Arrived { number: 0, ago: None }));
        s.notify(n(2, "Chat", false));
        s.take(2);
        let a = s.arrived().unwrap();
        assert!(a.number > 0 && a.ago.is_some());
        s.arrives("Chat", Some(0), Duration::ZERO, &|| false).unwrap();
        assert!(s.arrives("Mail", Some(0), Duration::ZERO, &|| false).is_err());
        assert!(s.arrives("Chat", Some(a.number), Duration::ZERO, &|| false).is_err());
        assert!(s.arrives("Chat", None, Duration::ZERO, &|| false).is_err());
        s.share_notifications(false);
        assert_eq!(s.arrived(), None);
    }

    fn up() -> Sim {
        let s = Sim::new(Config::default());
        s.wake().unwrap();
        s.newer(0, Duration::from_secs(60)).expect("a first picture");
        s
    }

    fn settle(s: &Sim) {
        let mut id = 0;
        // two equal answers with a pause between them: nothing moves any more
        loop {
            let now = s.latest().map_or(0, |f| f.id());
            if now != 0 && now == id && !s.ui(|u| u.busy()) {
                return;
            }
            id = now;
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn tap_text(s: &Sim, t: &str) {
        let (w, h) = s.ui(|u| u.size());
        let c = s.ui(|u| u.scene().texts.iter().find(|x| x.0 == t).unwrap_or_else(|| panic!("no {t}")).1.centre());
        s.tap(((c.0 / w) as f64, (c.1 / h) as f64), 1).unwrap();
        settle(s);
    }

    #[test]
    fn a_tap_opens_an_app_and_a_still_screen_sends_nothing() {
        let s = up();
        tap_text(&s, "Settings");
        assert_eq!(s.ui(|u| u.place.clone()), Place::App("Settings".into()));
        let id = s.latest().unwrap().id();
        assert!(s.newer(id, Duration::from_millis(200)).is_none());
        // picks up the row's own text
        tap_text(&s, "Battery");
        assert_eq!(s.ui(|u| u.stack.clone()), ["Settings", "Battery"]);
    }

    #[test]
    fn lists_scroll_with_inertia_and_stop_at_the_end() {
        let s = up();
        tap_text(&s, "Settings");
        s.wheel((0.5, 0.5), 10, 0).unwrap();
        settle(&s);
        assert!(!s.ui(|u| u.scene().texts.iter().any(|t| t.0 == "Airplane Mode")));
        s.wheel((0.5, 0.5), 500, 0).unwrap();
        settle(&s);
        assert!(s.ui(|u| u.scene().texts.iter().any(|t| t.0 == "Developer Notes")));
    }

    #[test]
    fn spotlight_types_and_opens() {
        let s = up();
        s.spotlight().unwrap();
        s.text("note").unwrap();
        s.key("return").unwrap();
        settle(&s);
        assert_eq!(s.ui(|u| u.place.clone()), Place::App("Notes".into()));
        assert_eq!(s.text("caf\u{e9}").unwrap_err().code, Code::UntypableText);
    }

    #[test]
    fn the_log_names_the_front_app_and_the_process_list_what_runs() {
        let s = up();
        let front = s.front().unwrap();
        let at = front.mark();
        s.ui(|u| u.open_app("Notes"));
        let notes = FrontApp::App("com.apple.mobilenotes".into());
        assert_eq!(front.wait(at, Duration::from_secs(20), &|f| *f == notes, &|| false), Some(notes.clone()));
        assert!(front.now() == notes && s.running("com.apple.mobilenotes").unwrap() == Running::Yes(vec![401]));
        // Spotlight over an app is no news, and neither is Home when nothing is told
        s.ui(|u| u.spotlight());
        settle(&s);
        assert_eq!(front.now(), notes);
        let at = front.mark();
        s.quiet_front(true);
        s.ui(|u| u.home());
        settle(&s);
        assert_eq!(front.wait(at, Duration::from_millis(50), &|_| true, &|| false), None);
        s.ui(|u| u.recent.clear());
        assert_eq!(s.running("com.apple.mobilenotes").unwrap(), Running::No);
    }

    #[test]
    fn faults_arrive_on_the_input_they_are_set_for() {
        let s = up();
        s.fault_after(2, Fault::BluetoothLost);
        s.point((0.5, 0.5)).unwrap();
        assert_eq!(s.point((0.5, 0.5)).unwrap_err().code, Code::BondStale);
        assert!(!s.ready());
        s.heal();
        Hands::press(&s, (0.5, 0.9)).unwrap();
        assert!(s.held());
        s.release_all();
        assert!(!s.held());
    }

    #[test]
    fn a_picture_taken_at_the_wrong_rotation_taps_elsewhere() {
        let s = up();
        s.ui(|u| u.rotation = 1);
        settle(&s);
        let f = s.latest().unwrap();
        assert!(f.planes().width > f.planes().height);
        let m = s.config().model;
        assert_ne!(s.place((0.2, 0.3)), (0.2 * m.h, 0.3 * m.w));
        s.set_rotation(1);
        assert_eq!(s.place((0.2, 0.3)), (0.2 * m.h, 0.3 * m.w));
    }
}
