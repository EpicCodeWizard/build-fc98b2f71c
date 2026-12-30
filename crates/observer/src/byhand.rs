//! What the user opens by hand while an agent works: Spotlight, the app switcher, Notification Center. All of them show
//! private things. A net and no protection: the sure way is `iphone-mcp stop`, as after `pause` an agent can still look. What WE open, or may have opened, has its own
//! rules, which are stricter.
//!
//! 1. Only a screen that changed as a whole after the last change of ours was over is questioned at all.
//! 2. The phone's log decides where it runs: the app was left, or another one came, without us. No word is no word.
//! 3. Else the picture is asked, twice, a second apart, both times standing still. Only the same shape both times counts.
//! 4. Meanwhile nothing goes in or out. If the explained screen comes back within 5 s, it goes on, else the call ends.
//! 5. It is over when that screen or the Home Screen is back, or when nothing speaks for it any more.
//!
//! Not caught: what comes up within 3 s after an input of ours that can bring up a screen, and Spotlight in place of a page that
//! a tap was still waiting for: it begins within 3 s and stands still at most 2 s later; what was open before the program
//! started; Spotlight over a page that has a field of its own at the same height, or with its word in the middle like a button; without the log, whatever has none of the
//! three shapes, which nobody has seen on a real phone yet; with it, up to 2 s, as its line comes late.

use std::sync::Mutex;
use std::sync::atomic::Ordering::{Relaxed, SeqCst};
use std::time::{Duration, Instant};

use phone::{Frame, FrontApp, VideoState};
use proto::{Code, Error, Result};
use vision::Thumb;

use crate::exec::share;
use crate::lock;
use crate::unit::Unit;

/// Another screen, and not only something on it.
const WHOLE: f32 = 0.3;
/// What one of our inputs brings up can take this long. A guess.
const OURS: Duration = Duration::from_secs(3);
/// The same for the line in the phone's log, which comes 0.8 to 2 s after the change.
const OURS_LOGGED: Duration = Duration::from_secs(6);
/// Without a new picture for this long a screen stands still, and one that never does is judged as it is after the longer one.
const STILL: Duration = Duration::from_millis(300);
const STILL_MOST: Duration = Duration::from_millis(900);
/// Between the two looks at a shape.
const TWICE: Duration = Duration::from_millis(1000);
/// A batch waits this long for its screen to come back.
const BACK: Duration = Duration::from_secs(5);
/// Nothing has to speak for it any more for this long.
const OVER: Duration = Duration::from_secs(2);
/// Something that moves all the time is taken for that so long.
const LIVELY: Duration = Duration::from_secs(10);
const CARD: f32 = 0.6;
const FIELD: f32 = 0.9;
/// So far, as a part of the height, a field has to be from the one that was there to be another one.
const ELSEWHERE: f32 = 0.006;

#[derive(Clone, Copy, Debug)]
enum Shape {
    Cards,
    Clock,
    /// With its upper edge.
    Field(f32),
}

impl Shape {
    fn is(self, other: Shape) -> bool {
        match (self, other) {
            (Shape::Field(a), Shape::Field(b)) => (a - b).abs() < ELSEWHERE,
            (a, b) => std::mem::discriminant(&a) == std::mem::discriminant(&b),
        }
    }
}

/// A screen that is explained: we brought it up, or it was judged.
#[derive(Clone)]
struct Known {
    frame: Frame,
    /// How many of our inputs had gone out.
    inputs: u64,
    /// What the log named in front, once it had its time after our last input. None: no word yet.
    front: Option<FrontApp>,
}

#[derive(Default)]
struct State {
    /// It stays while the screen is the same: compared with the picture before, a slow fade would never be a change.
    known: Option<Known>,
    /// Our inputs that can bring up another screen, and when the last one was over.
    inputs: u64,
    replaced: Option<Instant>,
    /// The last one that only moves the screen there is.
    scrolled: Option<Instant>,
    /// The user has the phone in hand.
    on: bool,
    /// Every finger was lifted for that, and whoever held one down doesn't know yet.
    lifted: bool,
    /// Of the stay of an app in front, by the log's count of changes: whether it is there by us.
    app: Option<(u64, bool)>,
}

#[derive(Default)]
pub struct ByHand(Mutex<State>);

/// What a picture says at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Look {
    Fine,
    /// Another screen, and none of us has brought it up.
    Unexplained,
    /// The log says that somebody has left the app.
    Left,
}

pub(crate) fn in_use() -> Error {
    Error::new(Code::Interrupted, "The user seems to be using the iPhone, so nothing more was sent and nothing of its screen is given. Wait a while and look again, or ask the user to tell you when they are done").user("Close what you have opened on the iPhone, and say when the agent may go on")
}

/// Whether it is that error, by whatever way it came.
pub(crate) fn says_in_use(e: &Error) -> bool {
    e.code == Code::Interrupted && e.detail.starts_with("The user seems to be using")
}

fn ago(t: Option<Instant>, d: Duration) -> bool {
    t.is_some_and(|t| t.elapsed() < d)
}

/// What the live page has made out so far.
#[derive(Default)]
pub(crate) struct Judged {
    /// The last picture that was none of these screens.
    plain: Option<Frame>,
    doubt: Option<Doubt>,
    /// When something was last found to move all the time.
    lively: Option<Instant>,
}

/// Another screen that nobody has explained yet.
struct Doubt {
    last: Frame,
    stands: Instant,
    began: Instant,
}

impl ByHand {
    /// An input goes out, or a long one is over. `replaces`: it can bring up another screen.
    pub(crate) fn sent(&self, replaces: bool) {
        let mut s = lock(&self.0);
        let now = Some(Instant::now());
        if replaces {
            s.inputs += 1;
            s.replaced = now;
        } else {
            s.scrolled = now;
        }
    }

    /// This screen is explained: the one from before, scrolled, or the proven Home Screen.
    pub(crate) fn accept(&self, f: &Frame, proven: bool) {
        let mut s = lock(&self.0);
        s.known = Some(Known { frame: f.clone(), inputs: s.inputs, front: None });
        s.on = false;
        if proven {
            // what our key did is over. The log still gets its time
            s.replaced = None;
        }
    }

    /// The page was scrolled. `known`: the same text stands somewhere else now.
    pub(crate) fn scrolled(&self, f: &Frame, known: bool) {
        if known { self.accept(f, false) } else { lock(&self.0).scrolled = None }
    }

    /// Whether a finger that was held down was lifted since the last time this was asked.
    pub(crate) fn has_lifted(&self) -> bool {
        std::mem::take(&mut lock(&self.0).lifted)
    }

    /// The user was asked to do something on the phone, or had it locked: whatever shows next is nobody's news.
    pub(crate) fn forget(&self) {
        let mut s = lock(&self.0);
        (s.known, s.on, s.app) = (None, false, None);
    }

    /// Whether the app in front is there by us: we opened it (`opened`), or it came up right after an input of ours. It holds
    /// for as long as it stays in front. Else it is the user's doing, and it is never named.
    pub(crate) fn ours_in_front(&self, change: u64, opened: bool) -> bool {
        let mut s = lock(&self.0);
        let ours = opened || s.app.filter(|a| a.0 == change).map_or_else(|| ago(s.replaced, OURS_LOGGED), |a| a.1);
        s.app = Some((change, ours));
        ours
    }

    /// The log is read anew, or somebody else had the phone: what was found out about the app in front is void.
    pub(crate) fn forget_app(&self) {
        lock(&self.0).app = None;
    }

    pub fn is_on(&self) -> bool {
        lock(&self.0).on
    }
}

impl Unit {
    fn by_hand_look(&self, f: &Frame) -> Look {
        let mut s = lock(&self.byhand.0);
        if self.private.load(Relaxed) || self.switcher.load(SeqCst) || self.spotlight.load(SeqCst) {
            // our own doing, with its own rules. What comes after it is new to everybody
            s.inputs += 1;
            (s.replaced, s.known, s.on) = (Some(Instant::now()), None, false);
            return Look::Fine;
        }
        let front = self.front.word();
        let logged = !ago(s.replaced, OURS_LOGGED);
        let (inputs, ours, moving) = (s.inputs, ago(s.replaced, OURS), ago(s.scrolled, OURS));
        let Some(k) = &mut s.known else {
            // of the first screen nobody knows how it came up
            s.known = Some(Known { frame: f.clone(), inputs, front: None });
            return Look::Fine;
        };
        let size = |f: &Frame| (f.planes().width, f.planes().height);
        let turned = size(&k.frame) != size(f);
        let same = !turned && (k.frame.id() == f.id() || share(&k.frame, f) < WHOLE);
        let explained = ours || k.inputs != inputs;
        if logged && !explained && matches!(k.front, Some(FrontApp::App(_))) && front != FrontApp::Unknown && Some(&front) != k.front.as_ref() {
            return Look::Left;
        }
        if same || turned || explained {
            if !same {
                (k.frame, k.front) = (f.clone(), None);
            }
            k.inputs = inputs;
            if logged && k.front.is_none() && front != FrontApp::Unknown {
                k.front = Some(front);
            }
            return Look::Fine;
        }
        // whoever turned the wheel measures the way and says `scrolled`
        if moving { Look::Fine } else { Look::Unexplained }
    }

    /// A shape that the explained screen didn't have: a page with such a field of its own keeps it when it changes.
    fn by_hand_shape(&self, f: &Frame) -> Result<Option<Shape>> {
        let before = lock(&self.byhand.0).known.as_ref().map(|k| k.frame.clone());
        Ok(match (self.shape_of(f)?, before) {
            (Some(s), Some(b)) if self.shape_of(&b)?.is_some_and(|b| b.is(s)) => None,
            (s, _) => s,
        })
    }

    fn shape_of(&self, f: &Frame) -> Result<Option<Shape>> {
        let (p, t) = (f.planes(), Thumb::of(&**f));
        if p.width >= p.height {
            return Ok(None);
        }
        let field = vision::wide_field(t);
        Ok(if vision::card_edge(t) >= CARD {
            Some(Shape::Cards)
        } else if field.0 >= FIELD {
            Some(Shape::Field(field.1))
        } else if vision::big_clock(&self.read(f)?, p.height) {
            Some(Shape::Clock)
        } else {
            None
        })
    }

    /// The page that a call waited for after our tap came in time and stands still by now, which can be later than what counts
    /// as ours. `front`: the app that was in front when the tap was answered.
    pub(crate) fn came_by_our_tap(&self, f: &Frame, front: &FrontApp) {
        let now = self.front.word();
        let other = now != *front && now != FrontApp::Unknown && *front != FrontApp::Unknown;
        // a tap in an app brings up neither the switcher's cards nor the lock screen's clock
        if !other && !self.byhand.is_on() && matches!(self.by_hand_shape(f), Ok(None | Some(Shape::Field(_)))) {
            self.byhand.accept(f, false);
        }
    }

    /// The picture once it stands still.
    fn at_rest_now(&self, f: &Frame) -> Frame {
        let end = Instant::now() + STILL_MOST;
        let mut f = f.clone();
        while Instant::now() < end {
            match self.eyes.newer(f.id(), STILL) {
                Some(n) => f = n,
                None => break,
            }
        }
        f
    }

    /// The log knows more than the picture: the app was left, whatever it looks like.
    fn left_by_log(&self, s: &State) -> bool {
        let front = self.front.word();
        s.known.as_ref().is_some_and(|k| k.inputs == s.inputs && !ago(s.replaced, OURS_LOGGED) && matches!(k.front, Some(FrontApp::App(_))) && front != FrontApp::Unknown && Some(&front) != k.front.as_ref())
    }

    /// For the net under a recording: whether nothing speaks for the user's hand in this picture. It ends nothing. Up to the last
    /// yes a recording is kept when a call finds that the user has the phone, however long after that it comes.
    pub(crate) fn still_ours(&self, f: &Frame, p: &mut Judged) -> bool {
        {
            let s = lock(&self.byhand.0);
            if s.on || self.left_by_log(&s) {
                return false;
            }
            // a call that gave no view: nobody has looked yet at the screen that it led to
            if p.plain.is_none() && !ago(s.replaced, OURS) && !ago(s.scrolled, OURS) && s.known.as_ref().is_some_and(|k| k.inputs != s.inputs) {
                p.plain = Some(f.clone());
                return true;
            }
        }
        !self.seems_by_hand(f, p)
    }

    /// The same for the live page, which only reads: nothing of what is known changes by it, so somebody who watches can't end an
    /// agent's work. Another screen that nobody explained is hidden first and judged once it stands still: while it slides in it
    /// has no shape yet, and taken for harmless it would explain the rest.
    pub(crate) fn seems_by_hand(&self, f: &Frame, p: &mut Judged) -> bool {
        let (known, left) = {
            let s = lock(&self.byhand.0);
            if s.on {
                p.doubt = None;
                return true;
            }
            if ago(s.replaced, OURS) || ago(s.scrolled, OURS) {
                *p = Judged::default();
                return false;
            }
            (s.known.as_ref().map(|k| k.frame.clone()), self.left_by_log(&s))
        };
        let near = |k: &Frame| (k.planes().width, k.planes().height) == (f.planes().width, f.planes().height) && (k.id() == f.id() || share(k, f) < WHOLE);
        if p.plain.as_ref().is_some_and(near) || !left && known.as_ref().is_some_and(near) {
            p.doubt = None;
            return false;
        }
        let bases: Vec<Frame> = p.plain.iter().cloned().chain(known).collect();
        if bases.is_empty() {
            // of the first screen nobody knows how it came up, as for the agent
            p.plain = Some(f.clone());
            return false;
        }
        let shape = match self.shape_of(f) {
            Ok(None) => false,
            // a page with such a field of its own
            Ok(Some(s)) => !bases.iter().any(|b| self.shape_of(b).is_ok_and(|b| b.is_some_and(|b| b.is(s)))),
            Err(_) => true,
        };
        if shape {
            // it has to be gone for a while, not only for the moment of a movement
            (p.doubt, p.lively) = (None, None);
            return true;
        }
        let now = Instant::now();
        if p.lively.is_some_and(|t| t.elapsed() < LIVELY) {
            p.plain = Some(f.clone());
            return false;
        }
        let d = p.doubt.get_or_insert_with(|| Doubt { last: f.clone(), stands: now, began: now });
        if d.last.id() != f.id() && !near(&d.last) {
            (d.last, d.stands) = (f.clone(), now);
        }
        // Over when nothing has spoken for it for that long, as the agent's calls judge it. Not sooner: Spotlight can stand half
        // open for a moment, and has none of the shapes then
        let moves = d.stands.elapsed() < OVER;
        if moves && d.began.elapsed() < OVER {
            return true;
        }
        if moves {
            // a film, a game: hiding it at each cut would show nothing at all
            p.lively = Some(now);
        }
        (p.plain, p.doubt) = (Some(f.clone()), None);
        false
    }

    /// Before a picture is used for anything, and before anything is sent. True: it was held up, and the screen that was there
    /// is back, so take a new picture and hold nothing any more.
    pub(crate) fn not_by_hand(&self, f: &Frame, cancelled: &dyn Fn() -> bool) -> Result<bool> {
        let began = Instant::now();
        let was_on = self.byhand.is_on();
        if !self.awake.was_open(f.at()) {
            // of a lock screen nothing is known, and it explains nothing. What may be done then others decide
            return if was_on { Err(in_use()) } else { Ok(false) };
        }
        let mut look = self.by_hand_look(f);
        #[cfg(debug_assertions)]
        eprintln!("LOOK {} us {look:?}", began.elapsed().as_micros());
        if !was_on && look == Look::Fine {
            return Ok(false);
        }
        let mut found = was_on;
        if look == Look::Unexplained && !was_on {
            // what it comes to is what counts, and one look alone counts for nothing
            let first = self.at_rest_now(f);
            look = self.by_hand_look(&first);
            let shape = if look == Look::Unexplained { self.by_hand_shape(&first)? } else { None };
            let end = Instant::now() + TWICE;
            let mut last = first;
            while shape.is_some() && look == Look::Unexplained && Instant::now() < end && !cancelled() {
                last = self.eyes.newer(last.id(), Duration::from_millis(100)).unwrap_or(last);
                look = self.by_hand_look(&last);
            }
            if look == Look::Unexplained {
                last = self.at_rest_now(&last);
                look = self.by_hand_look(&last);
            }
            if look == Look::Fine {
                self.by_hand_told(began, "nothing");
                return Ok(true);
            }
            found = look == Look::Left || matches!((shape, self.by_hand_shape(&last)?), (Some(a), Some(b)) if a.is(b));
            if !found {
                self.byhand.accept(&last, false);
                self.by_hand_told(began, "no shape twice");
                return Ok(true);
            }
        } else if look == Look::Left {
            found = true;
        }
        // the lock screen has such a clock, too, and it has the last word
        if !was_on && let Err(e) = self.is_open_now() {
            self.byhand.forget();
            return Err(e);
        }
        if found && !std::mem::replace(&mut lock(&self.byhand.0).on, true) {
            lock(&self.byhand.0).lifted = true;
            self.taken_by_hand(look == Look::Left);
        }
        // is it over, or does it pass?
        let (end, mut quiet) = (Instant::now() + if was_on { OVER + STILL_MOST } else { BACK }, None::<Instant>);
        loop {
            if self.awake.is_off() {
                self.byhand.forget();
                self.is_open()?;
                return Ok(true);
            }
            let f = self.eyes.latest().filter(|_| self.eyes.state() == VideoState::Live);
            if let Some(f) = f {
                let back = self.by_hand_look(&f) == Look::Fine || self.home_shows(&f).is_ok_and(|h| h == Some(true)) && was_on;
                if back {
                    self.byhand.accept(&f, false);
                    self.by_hand_told(began, "back");
                    return Ok(true);
                }
                // a batch that was running goes on only with its own screen: another app is no place for its next step
                if was_on && self.by_hand_shape(&f)?.is_none() {
                    if quiet.get_or_insert_with(Instant::now).elapsed() >= OVER {
                        self.byhand.accept(&f, false);
                        self.by_hand_told(began, "over");
                        return Ok(true);
                    }
                } else {
                    quiet = None;
                }
            }
            if Instant::now() >= end || cancelled() || was_on && quiet.is_none() {
                self.by_hand_told(began, "taken");
                return Err(in_use());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Numbers only: for whoever measures how often and how long it holds an agent up.
    fn by_hand_told(&self, began: Instant, how: &str) {
        let ms = began.elapsed().as_millis() as u64;
        #[cfg(debug_assertions)]
        eprintln!("BY HAND: {how} after {ms} ms, {:?}", self.eyes.latest().map(|f| self.shape_of(&f).ok().flatten()));
        tracing::debug!("by hand: {how} after {ms} ms");
        if crate::debug::on() {
            crate::debug::note("by_hand", serde_json::json!({ "how": how, "ms": ms }));
        }
    }

    /// The same for what shows now, right before an input and before an answer leaves.
    pub(crate) fn hand_is_off(&self, cancelled: &dyn Fn() -> bool) -> Result<bool> {
        match self.eyes.latest() {
            Some(f) if self.eyes.state() == VideoState::Live => self.not_by_hand(&f, cancelled),
            _ if self.byhand.is_on() => Err(in_use()),
            _ => Ok(false),
        }
    }
}
