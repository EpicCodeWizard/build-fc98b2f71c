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
use crate::covers::Brings;
use crate::memory::{Map, Shown, Sight};
use crate::debug;
use crate::front::{Fate, Mark, Said};
use crate::motion::{DISC, Lives, Path, at_rest, changes, differs, differs_in, disturbed, drawn, in_rows, scrolled, turned, turned_beside};
use crate::pick::{self, Pick};
use crate::plan;
use crate::question::{Question, question};
use crate::trace::Stage;
use crate::unit::{Bound, Mouse, Unit, capture_lost, locked, protected};
use crate::{Ask, Core, Pace, lock};

mod answer;
pub(crate) use answer::consents;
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
mod outward;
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
mod stalled;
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
use outward::{Left, Touch};
pub(crate) use outward::Wrote;
use home::{FINGER_HOME, same_grid, shape};
use press::{ASIDE_LEAST, NO_TAP, dipped, move_safe, no_tap, stale, ROW_END, row_safe, way_safe};
use scroll::{EXACT, Moved};
use see::{heading, is_locked};
pub(crate) use open::APP_ROW;
use crate::searching::{HIDDEN, LATE, Opens, Part, UPPER};
pub(crate) use see::{alike, share};
use wait::{WAIT_FOR, Wish};

/// So long after a press that sends, buys or deletes, another by the same words gets a warning.
const AGAIN: Duration = Duration::from_secs(30);
const OUTWARD_WAY: &str = "Don't press it again: look whether it was done after all, or ask the user.";

/// A button by these words sends, buys or deletes something, or adds to it.
fn outward(label: &str) -> bool {
    const WORDS: [&str; 24] = ["send", "post", "publish", "share", "reply", "submit", "buy", "pay", "order", "purchase", "subscribe", "delete", "remove", "erase", "confirm", "call", "add", "invite", "install", "book", "transfer", "sign", "donate", "checkout"];
    let words: Vec<String> = label.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect();
    answer::consents(label) || words.len() <= 4 && words.iter().any(|w| WORDS.contains(&&**w))
}

/// The picture leaves some system questions out, and they take the touches.
const UNSEEN: &str = "Two taps on different things changed nothing, though the pointer moved: a system question may be on the iPhone that this picture leaves out. Ask the user to look at the iPhone";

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

/// A tap that seems to have changed nothing, while our pointer lay over the place.
struct Below {
    p: (f32, f32),
    label: String,
    step: usize,
    /// The screen without the pointer there, from before the tap.
    away: Option<Frame>,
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
    /// The running action leads away from the app in front.
    leaving: bool,
    /// Taken before a tap on a place that opens apps.
    launched: Option<crate::front::Mark>,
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
    /// The last tap had changed nothing but its own place when the time for it was over: where it was, when, and whether that
    /// place did change.
    may_come: Option<((f32, f32), Instant, bool)>,
    /// The last tap seems to have changed nothing, but our pointer lay over it. See [`Exec::look_below`].
    below: Option<Below>,
    /// The screen when the running action began.
    before: Option<Frame>,
    path: Path,
    /// The drag that is about to be sent.
    way: Option<stalled::Moving>,
    /// Since when a picture is owed: the pointer went somewhere else then.
    owed: Option<Instant>,
    /// What the place found last was chosen on. None: the agent's guess about a screen it hasn't seen.
    basis: Option<Basis>,
    /// The picture on which the step's own `if` held, or its `until` didn't yet. It stands for no other page.
    conditional: Option<Frame>,
    /// The same for the step that comes next.
    wanted_on: Option<Frame>,
    /// That picture, until the pointer has arrived.
    judged_on: Option<Frame>,
    /// Another page came after it, and so nothing was pressed.
    page_went: bool,
    /// Where the page moves by itself, once that had to be found out. For this page only, until our next input.
    lives: Vec<bool>,
    /// The page moved as a whole each time, so it isn't asked for any more.
    all_turns: bool,
    /// The target can be looked for once more if the page turns before the press.
    findable: bool,
    /// And that happened.
    turned: bool,
    /// It can't, and then nothing is pressed: more than its place was chosen on that page.
    one_page: bool,
    /// Where the pointer has arrived for the press that comes next, and the picture that said so. Last: the page turns all the time.
    landed: Option<(Spot, Frame, bool, Path)>,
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
    /// The running step began on a screen that may be shown.
    open_begin: bool,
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
    /// What the phone writes into its log meanwhile, if that was asked for.
    log: Option<Box<dyn phone::StepLog>>,
    /// The step that typed a secret, until the one after it is over: nobody gets the phone's log meanwhile.
    secret: Option<(usize, crate::services::logs::Secret<'a>)>,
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
    /// How often the phone had stopped being open when the call began.
    left_then: u64,
    /// What is sent now can change.
    brings: Brings,
    /// And where it goes.
    opens: Opens,
    /// The running action moves what stands in an open Spotlight.
    moves: bool,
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
    /// Something over the place that was just aimed at looks like AssistiveTouch's button, and nothing proves it.
    under: Option<Rect>,
    /// The step the last input was of.
    acted_step: usize,
    /// Steps whose input changed nothing on the screen.
    idle: Vec<usize>,
    /// Scrolls that ended without anything moving.
    stood: Vec<usize>,
    /// Those of them that were taps, with the pointer seen to get there.
    silent: Vec<usize>,
    /// The picture from before the pointer went to the last target.
    away: Option<Frame>,
    /// The pointer lay nowhere near that target in it.
    away_clear: bool,
    rotated_for: (u32, u32),
    /// What the next input does, for [`Exec::gate`].
    touch: Touch,
    /// What the gate judged for the press that goes out next, and on which picture.
    judged: Option<outward::Judged>,
    /// What is drawn on the picture that was judged last, with its number.
    drawn: Option<(u64, Arc<outward::Drawn>)>,
    /// The press that goes out next is a single short tap.
    one_tap: bool,
    /// The agent wants the user asked before this step: why, in its words.
    wish: Option<String>,
    /// When it brings the question.
    wish_at: plan::Asks,
    /// The words of a question about several Returns, while it is asked, and the yes to it.
    many: Option<outward::Many>,
    row: Option<outward::Row>,
    /// The label the agent named for this step.
    meant: Option<String>,
    /// The step in words, for a question about all of it.
    doing: (String, Option<String>),
    /// "Tap", or what else a finger does in it.
    finger: String,
    /// The user hasn't said yes to an input, so the step is over: nothing in it tries another way.
    refused: Option<Error>,
    /// What is left of the running step while the user is asked in the middle of it, for `resume`.
    rest: Vec<Action>,
    /// What the running step and those of its kind after it ask the user for.
    wishes: Vec<crate::task::Wish>,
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
            leaving: false,
            launched: None,
            clock: Clock::default(),
            notes: Vec::new(),
            reads: Vec::new(),
            images: Vec::new(),
            moved: Instant::now(),
            prior: None,
            label: None,
            may_come: None,
            below: None,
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
            way: None,
            owed: None,
            basis: None,
            conditional: None,
            wanted_on: None,
            judged_on: None,
            page_went: false,
            lives: Vec::new(),
            all_turns: false,
            findable: false,
            turned: false,
            one_page: false,
            landed: None,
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
            open_begin: false,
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
            log: None,
            secret: None,
            earlier: None,
            told: 0,
            told_of: HashMap::new(),
            hands_off: false,
            wheel_worked: false,
            left_then: u.awake.left(),
            brings: Brings::Screen,
            may_open: false,
            moves: false,
            opens: Opens::Home,
            pressed_row: false,
            typed_on: None,
            form: Vec::new(),
            sent: false,
            reconnected: false,
            touched: false,
            holding: false,
            under: None,
            acted_step: 0,
            idle: Vec::new(),
            stood: Vec::new(),
            silent: Vec::new(),
            away: None,
            away_clear: false,
            rotated_for: (0, 0),
            touch: Touch::None,
            judged: None,
            drawn: None,
            one_tap: false,
            wish: None,
            wish_at: Default::default(),
            many: None,
            row: None,
            doing: Default::default(),
            finger: "Tap".into(),
            refused: None,
            meant: None,
            rest: Vec::new(),
            wishes: Vec::new(),
        }
    }

    fn check(&self) -> Result<()> {
        if let Some(e) = &self.refused {
            return Err(e.clone());
        }
        // on again is no reason to go on
        if !self.hands_off && self.u.awake.left() != self.left_then {
            return Err(self.u.why_shut(crate::awake::refused(match self.u.awake.now() {
                crate::awake::Phone::Open => crate::awake::Phone::Unknown,
                p => p,
            })));
        }
        if self.core.stopping.load(Relaxed) {
            return Err(Error::new(Code::Cancelled, "iphone-mcp was told to stop on this PC, so nothing more was sent. Don't go on unless the user asks for it"));
        }
        if self.u.is_paused() {
            return Err(self.u.pause_said());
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
            if self.u.lets_sleep(&|| self.core.barred(self.ask.client.id, self.u)).is_some() {
                return;
            }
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

    /// What to try instead of a step that changed nothing twice in a row. Never one that could send or delete twice.
    fn another_way(what: &Do) -> String {
        let way = match what {
            Do::Answer { .. } => OUTWARD_WAY,
            Do::Key { keys, .. } if plan::Key::of(keys).is_return() => OUTWARD_WAY,
            Do::Type { submit: true, .. } => OUTWARD_WAY,
            Do::Tap { target, .. } | Do::DoubleTap { target } | Do::Press { target } if target.text.as_deref().is_some_and(outward) => OUTWARD_WAY,
            Do::Tap { target, .. } | Do::DoubleTap { target } | Do::LongPress { target, .. } if target.text.is_some() => "Use `at` from the newest picture, on what looks like the button.",
            Do::Tap { .. } | Do::DoubleTap { .. } | Do::LongPress { .. } => "It may be no button: use another place, or its label as `text`.",
            Do::Scroll { .. } | Do::ScrollTo { .. } | Do::Swipe { .. } => "Try the other direction, or look on another page.",
            Do::Key { .. } => "Tap the button on the screen instead.",
            _ => "Look with `screen` and choose a different step.",
        };
        format!("That is the second time in a row that this step changed nothing. {way}")
    }

    /// Before keys are sent: on a lock screen they would count as passcode attempts. The user unlocks it, nobody else.
    fn not_locked(&mut self) -> Result<()> {
        self.u.is_open()
    }
}
