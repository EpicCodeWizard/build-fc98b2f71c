//! Runs a batch: finds each target, sends the input, and waits exactly as long as the next step needs.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering::{Relaxed, SeqCst};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use phone::{Frame, Hands, Point, Running, VideoState};
use pipe::Answer;
use proto::wire::Image;
use proto::*;
use serde_json::json;
use vision::{Found, Rect, TextLine, TextQuery, Thumb};

use crate::address;
use crate::memory::{Map, Shown, Sight};
use crate::debug;
use crate::front::{Fate, Mark, Said};
use crate::motion::{Path, at_rest, changes, differs, differs_in, disturbed, drawn, in_rows, scrolled};
use crate::pick::{self, Pick};
use crate::plan;
use crate::question::{Question, question};
use crate::trace::Stage;
use crate::unit::{Bound, Mouse, Unit, capture_lost, locked, protected};
use crate::{Ask, Core, Pace, lock, paused};

mod answer;
mod cards;
mod check;
mod choose;
mod drag;
pub(crate) mod code;
mod field;
mod find;
mod home;
mod nav;
mod open;
mod press;
mod read;
mod recording;
mod renew;
pub(crate) mod resume;
mod reveal;
mod run;
mod scroll;
mod see;
mod slider;
mod spotlight;
mod switch;
mod system;
mod text;
mod todo;
mod wait;
mod wheel;

use drag::{Way, nothing, refused, unproven};
use find::FINGER;
pub use home::HomeLook;
use open::App;
use check::Seen;
use resume::{Live, State};
use home::{FINGER_HOME, same_grid, shape};
use press::{ASIDE_LEAST, NO_TAP, dipped, no_tap, stale, ROW_END, row_safe};
use scroll::{EXACT, Moved};
use see::{alike, heading, is_locked};
pub(crate) use open::APP_ROW;
use crate::searching::{HIDDEN, LATE, Opens, Part, UPPER};
pub(crate) use see::share;
use wait::{WAIT_FOR, Wish};

/// Said by `home`, and taken back when `expect` proves it.
const UNSURE_HOME: &str = "Not sure that this is the Home Screen";
/// Between two signs of life of a long wait.
const BEAT: Duration = Duration::from_secs(10);
/// Kept back from the time of a call, so that its answer still arrives.
const SPARE: Duration = Duration::from_millis(500);

/// Where to act, in native pixels.
#[derive(Clone, Copy, Debug)]
struct Spot {
    p: (f32, f32),
    size: (u32, u32),
}

impl Spot {
    fn of(r: Rect, f: &Frame) -> Spot {
        Spot { p: r.center(), size: size_of(f) }
    }

    fn point(&self) -> Point {
        (self.p.0 as f64 / self.size.0 as f64, self.p.1 as f64 / self.size.1 as f64)
    }
}

fn size_of(f: &Frame) -> (u32, u32) {
    let p = f.planes();
    (p.width, p.height)
}

#[derive(Default)]
struct Clock {
    input: Duration,
    wait: Duration,
    vision: Duration,
    encode: Duration,
}

/// The screen a place was chosen on, and what tells that it is still there.
#[derive(Clone)]
enum Basis {
    /// Found by looking at this picture.
    Seen(Frame),
    /// Chosen by the agent on a view it was given.
    Given(Box<Shown>),
}

/// What the last input was, which decides what counts as the phone's answer to it.
#[derive(Clone, Copy)]
enum Cause {
    /// The thing under the finger lights up at once, and that is no answer yet.
    Tap((f32, f32)),
    /// Keys and drags: more than a caret or a highlight.
    Other,
    /// Letters are small: any change is the answer.
    Text,
}

/// What one picture says about a target.
enum Look {
    /// The flag: nothing better can turn up.
    One(Rect, bool),
    Many(Vec<(String, Rect)>),
    None(Vec<String>),
    Locked,
}

struct Exec<'a> {
    core: &'a Core,
    u: &'a Unit,
    ask: &'a Ask<'a>,
    hands: Arc<dyn Hands>,
    pace: Pace,
    /// What the agent saw before the batch. Coordinates mean this all the way through.
    sight: Sight,
    /// When the answer has to be on its way, and for an input that is running already.
    end: Instant,
    hard_end: Instant,
    sending: bool,
    clock: Clock,
    notes: Vec<String>,
    /// What each `read` found.
    reads: Vec<String>,
    images: Vec<Image<Arc<[u8]>>>,
    /// When the screen last moved, small things aside.
    moved: Instant,
    last: Option<Frame>,
    /// When anything but the pointer last changed, spinners and carets included.
    restless: Instant,
    black_since: Option<Instant>,
    /// The picture when the last input was done, until its effect was waited for.
    acted: Option<(Frame, Instant)>,
    cause: Cause,
    /// The screen before the last input.
    prior: Option<Frame>,
    /// What the last tap was meant for, in the agent's own words.
    label: Option<String>,
    /// The screen when the running action began.
    before: Option<Frame>,
    path: Path,
    /// What the place found last was chosen on. None: the agent's guess about a screen it hasn't seen.
    basis: Option<Basis>,
    /// The picture after the last turn of the wheel, within one scroll.
    rolled: Option<Frame>,
    /// Home did not lead home in this call.
    lost: bool,
    /// Another way to a system function than before changed the screen, and the labels in rows that stood there then.
    hunches: Vec<(&'static str, Vec<(String, Rect)>)>,
    /// Spotlight and back did not lead to the Home Screen either.
    detour: bool,
    /// Whether the picture alone tells the Home Screen was tried in this call.
    looked: bool,
    /// An app was asked for, and something opened last. iOS doesn't say what.
    unsure: Option<(String, &'static str)>,
    unsure_home: bool,
    /// The last way home ended on the proven Home Screen.
    home_proven: bool,
    /// Spotlight stays open on purpose, for the agent to choose in.
    left_open: bool,
    /// The icons of the Home Screen, if it showed when the running action began and nothing was tapped since.
    home_icons: Option<Vec<(String, Rect)>>,
    /// What waits and checks found.
    checks: Vec<Checked>,
    /// The number of the running step, how many there are, and since when.
    step: usize,
    steps: usize,
    began: Instant,
    /// The last sign of life to the client.
    beat: Instant,
    /// For `expect`: what must not hold yet when the first input goes out.
    guard: Option<Condition>,
    /// The screen just before that.
    proof_base: Option<Frame>,
    /// When the last input was done.
    sent_at: Option<Instant>,
    /// Why the last look for something missing says nothing.
    hidden: Option<&'static str>,
    /// Text that was looked for as proof, and seen only where a notification shows.
    banner: Option<Seen>,
    /// The number of the newest notification when the call began. None: the phone doesn't tell.
    known: Option<u64>,
    /// And the connection it was told on.
    link: u64,
    /// `expect` or `until` of the running step came true.
    proven_step: bool,
    /// The wait was cut off by the time a call may take, not by its own.
    cut_off: bool,
    /// The account of this batch, for when its answer gets lost.
    live: Live,
    /// From this step on, coordinates mean what the agent saw before the batch that this one goes on with.
    earlier: Option<(usize, Sight)>,
    /// The number of the newest notification when the batch began, and of the last one of each app that a wait has told of.
    told: u64,
    told_of: HashMap<String, u64>,
    /// Waits for the user, who has the phone in hand: nothing is moved meanwhile.
    hands_off: bool,
    /// The wheel had moved a page not long before the running scroll.
    wheel_worked: bool,
    /// What is sent now goes to the Home Screen and can open Spotlight there.
    may_open: bool,
    /// And where it goes.
    opens: Opens,
    /// Where the finger went down that `press` keeps there.
    held_from: Option<Point>,
    /// `open_app` has tapped a row in Spotlight, and nothing came of it.
    pressed_row: bool,
    /// The screen before the last typing.
    typed_on: Option<Frame>,
    /// Fields filled so far, until a step that isn't typing.
    form: Vec<field::Filled>,
    /// Input of the running step went out, more than the pointer on its way.
    sent: bool,
    /// Bluetooth was connected again for this step.
    reconnected: bool,
    /// Some input was sent, so the screen may differ from what the agent saw.
    touched: bool,
    holding: bool,
    rotated_for: (u32, u32),
}

impl Drop for Exec<'_> {
    fn drop(&mut self) {
        // a panic must not leave a finger down
        if std::thread::panicking() {
            self.hands.release_all();
        }
        self.u.private.store(false, Relaxed);
    }
}

impl<'a> Exec<'a> {
    fn new(core: &'a Core, u: &'a Unit, ask: &'a Ask<'a>, hands: Arc<dyn Hands>, live: Live) -> Exec<'a> {
        Exec {
            core,
            u,
            ask,
            hands,
            pace: core.cfg.pace,
            sight: core.sight(ask.client.id, &u.udid, |s| s.clone()),
            end: ask.until,
            hard_end: ask.at + Duration::from_millis(MAX_BATCH_MS).max(ask.until - ask.at),
            sending: false,
            clock: Clock::default(),
            notes: Vec::new(),
            reads: Vec::new(),
            images: Vec::new(),
            moved: Instant::now(),
            prior: None,
            label: None,
            before: None,
            last: None,
            restless: Instant::now(),
            black_since: None,
            acted: None,
            cause: Cause::Other,
            path: {
                let mut p = Path::default();
                lock(&u.parked).iter().for_each(|at| p.go(*at));
                p
            },
            basis: None,
            rolled: None,
            lost: false,
            hunches: Vec::new(),
            detour: false,
            looked: false,
            unsure: None,
            unsure_home: false,
            home_proven: false,
            left_open: false,
            home_icons: None,
            checks: Vec::new(),
            step: 0,
            steps: 1,
            began: Instant::now(),
            beat: Instant::now(),
            guard: None,
            proof_base: None,
            sent_at: None,
            hidden: None,
            banner: None,
            known: u.arrived().map(|a| a.number),
            link: u.connection(),
            proven_step: false,
            cut_off: false,
            live,
            earlier: None,
            told: 0,
            told_of: HashMap::new(),
            hands_off: false,
            wheel_worked: false,
            may_open: false,
            opens: Opens::Home,
            held_from: None,
            pressed_row: false,
            typed_on: None,
            form: Vec::new(),
            sent: false,
            reconnected: false,
            touched: false,
            holding: false,
            rotated_for: (0, 0),
        }
    }

    fn check(&self) -> Result<()> {
        if self.core.stopping.load(Relaxed) {
            return Err(Error::new(Code::Cancelled, "iphone-mcp was told to stop on this PC, so nothing more was sent. Don't go on unless the user asks for it"));
        }
        if self.core.paused.load(Relaxed) {
            return Err(paused());
        }
        if (self.ask.cancelled)() || self.core.retired.load(Relaxed) {
            return Err(Error::new(Code::Cancelled, "Cancelled"));
        }
        if self.u.ringing() {
            return Err(Error::new(Code::Interrupted, "A call is coming in, and its buttons can lie where the next step would press. Nothing more was sent. Ask the user, or wait until it is over"));
        }
        // half a text would be worse than a late answer
        if Instant::now() > if self.sending { self.hard_end } else { self.end } {
            return Err(Error::new(Code::WaitTimeout, format!("The time for one call, {} s, is over. Send the rest in another one", (self.end - self.ask.at).as_secs())));
        }
        Ok(())
    }

    /// Asked where a step repeats something or only waits, and between two steps, but never in the middle of what belongs
    /// together: a tap, a text, the way through Spotlight. Where it isn't asked, the step ends a little later.
    fn may_go_on(&self) -> Result<()> {
        if !self.core.finishing.load(Relaxed) {
            return Ok(());
        }
        Err(Error::new(Code::Cancelled, "iphone-mcp was told to stop on this PC after the step it was at. Don't go on unless the user asks for it"))
    }

    /// Waits end here at the latest.
    fn last_moment(&self) -> Instant {
        self.end - SPARE
    }

    /// During a wait, however long: the client hears that something goes on, and the phone doesn't go to sleep.
    fn keep_going(&mut self) {
        if self.beat.elapsed() >= BEAT {
            self.beat = Instant::now();
            let t = self.began.elapsed().as_secs_f64();
            // grows all the time and never gets to the next step
            (self.ask.progress)(self.step as f64 + t / (t + 30.0), self.steps as f64, format!("{t:.0} s"));
        }
        if !self.holding && !self.hands_off && self.u.idle() >= self.core.cfg.nudge {
            self.u.note_input();
            let r = if self.path.known() { self.hands.nudge() } else { self.park_known().map(drop) };
            debug::note("nudge", json!({ "ok": r.is_ok() }));
        }
    }

    /// The pointer goes to the edge. Gives the picture from before when nobody knew where it was: its way can't be told
    /// from other changes then.
    fn park_known(&mut self) -> Result<Option<Frame>> {
        let first = lock(&self.u.parked).is_none();
        if let Some(f) = &self.last {
            let (w, h) = size_of(f);
            let at = (w as f32, h as f32 * 0.5);
            self.path.go(at);
            *lock(&self.u.parked) = Some(at);
            *lock(&self.u.way) = self.path;
        }
        self.hands.park()?;
        Ok(self.last.clone().filter(|_| first))
    }

    /// Before keys are sent: on a lock screen they would count as passcode attempts. The user unlocks it, nobody else.
    fn not_locked(&mut self) -> Result<()> {
        // the phone knows; the picture is only good for guessing, and only in English
        let locked = match self.u.says_locked(Duration::from_millis(1500)) {
            Some(l) => l,
            None => {
                let f = self.now()?;
                is_locked(&self.lines(&f)?.clone(), &f)
            }
        };
        if locked { Err(crate::unit::locked()) } else { Ok(()) }
    }
}
