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
//! The app switcher and Notification Center are asked about sooner: no tap in an app opens them, so they are never the page of
//! a tap, however soon they come after it.
//!
//! Not caught: what comes up within 3 s after an input of ours that can bring up a screen. After a tap in an app only Spotlight,
//! if it begins to come up within 1 s (`page_of_tap`). What was open before the program started. Spotlight over a page that has a field of its own at the same
//! height, or with its word in the middle like a button. Without the log, whatever has none of the three shapes, which nobody
//! has seen on a real phone yet; with it, up to 2 s, as its line comes late.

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
/// What begins to come up by then is taken for the page of our tap, whatever is at its bottom. On a phone pages stood 1.12 to
/// 1.27 s after the tap, and began about 0.4 s before that.
const SOON: Duration = Duration::from_millis(1000);
/// By then the phone's log has told that an app was left, see above.
const TOLD: Duration = Duration::from_millis(2200);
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

/// What an input of ours can change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Brings {
    Screen,
    /// The wheel: other rows of the page there is.
    Rows,
    /// The pointer on its way. Whatever comes up then is not ours, nor any scrolling.
    Nothing,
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
    /// The last one was a tap, which opens a page of the app at the most, with what the log named in front then.
    tapped: bool,
    front: FrontApp,
    /// Since when another screen than before that tap has been seen.
    came: Option<Instant>,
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
    /// Another screen after our tap, so probably its page.
    Ours,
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
    /// An input goes out, or a long one is over.
    pub(crate) fn sent(&self, what: Brings) {
        let mut s = lock(&self.0);
        let now = Some(Instant::now());
        match what {
            Brings::Screen => {
                s.inputs += 1;
                (s.replaced, s.tapped, s.came) = (now, false, None);
            }
            Brings::Rows => s.scrolled = now,
            Brings::Nothing => {}
        }
    }

    /// The input that just went out was a tap on something in an app.
    pub(crate) fn tapped(&self, front: FrontApp) {
        let mut s = lock(&self.0);
        (s.tapped, s.front) = (true, front);
    }

    /// This screen is explained: the one from before, scrolled, or the proven Home Screen.
    pub(crate) fn accept(&self, f: &Frame, proven: bool) {
        let mut s = lock(&self.0);
        s.known = Some(Known { frame: f.clone(), inputs: s.inputs, front: None });
        (s.on, s.came) = (false, None);
        if proven {
            // what our key did is over. The log still gets its time
            s.replaced = None;
        }
    }

    /// What shows now did not come from our last input. `f`: the last screen that is explained.
    fn disown(&self, f: &Frame) {
        let mut s = lock(&self.0);
        s.known = Some(Known { frame: f.clone(), inputs: s.inputs, front: None });
        // nor from a scroll before that
        (s.replaced, s.scrolled) = (None, None);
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

/// The status bar with its clock stands there as before. Notification Center has none.
fn same_status_bar(before: Thumb, now: Thumb) -> bool {
    let (w, n) = (now.width, now.width * (now.height / 20));
    if (before.width, before.height) != (w, now.height) || n == 0 || now.px.len() < n || before.px.len() < n {
        return false;
    }
    let (a, b) = (&before.px[..n], &now.px[..n]);
    let ink = a.iter().max().zip(a.iter().min()).is_some_and(|(x, y)| x - y >= 40);
    // a minute may have passed
    ink && a.iter().zip(b).filter(|(a, b)| a.abs_diff(**b) > 12).count() * 20 < n
}

impl Unit {
    /// `by_hand_look`, and what comes after a tap is decided. Only once it stands still, or `now` when something of it is about
    /// to leave.
    fn by_hand_judge(&self, f: &Frame, now: bool, cancelled: &dyn Fn() -> bool) -> Result<Look> {
        let look = self.by_hand_look(f);
        let (base, tap, came, front) = {
            let mut s = lock(&self.byhand.0);
            if look == Look::Ours {
                s.came.get_or_insert(f.at());
            } else {
                // a page can look much like the one before it once it stands: what comes next begins anew
                s.came = None;
            }
            (s.known.as_ref().map(|k| k.frame.clone()), s.replaced, s.came, s.front.clone())
        };
        let Some(base) = base.filter(|_| look == Look::Ours) else { return Ok(if look == Look::Ours { Look::Fine } else { look }) };
        let rests = f.at().elapsed() >= self.cfg.pace.still || !ago(tap, OURS);
        // one that still moves explains nothing: Notification Center can be half way down
        if !rests && !now && vision::card_edge(Thumb::of(&**f)) < CARD {
            return Ok(Look::Fine);
        }
        let came = came.unwrap_or(f.at()).min(f.at());
        if !self.page_of_tap(&base, f, tap, came, &front, cancelled)? {
            return Ok(Look::Unexplained);
        }
        // it may have come to rest while this waited
        if rests || f.at().elapsed() >= self.cfg.pace.still && self.eyes.latest().is_some_and(|n| n.id() == f.id()) {
            self.byhand.accept(f, false);
        }
        Ok(Look::Fine)
    }

    /// THE rule for a screen that came after our tap on something in an app, at any time after it: its page (true), or something
    /// that only the user opens. In doubt it is the user's.
    ///
    /// - No tap opens the switcher's cards or a lone big clock.
    /// - A field at the bottom is Spotlight's or that of a page. Within `SOON` it is taken for the page, which is a known limit.
    ///   Later the phone's log decides: the app was left, or it is still in front after the time that its line can take. Until
    ///   then this waits. Without the log nobody can tell, and it is held back. As far as we know Spotlight comes only by way of
    ///   the Home Screen. Whether the log says anything where it opens over an app, as by a tap on the phone's back, is not known.
    /// - Anything else is a page, unless the log says that another app has come.
    ///
    /// Reading is done ahead for every settled screen as it is, so it seldom takes time here.
    fn page_of_tap(&self, base: &Frame, f: &Frame, tap: Option<Instant>, came: Instant, front: &FrontApp, cancelled: &dyn Fn() -> bool) -> Result<bool> {
        let (p, t, b) = (f.planes(), Thumb::of(&**f), Thumb::of(&**base));
        let soon = tap.is_some_and(|t| came.saturating_duration_since(t) < SOON);
        let left = || {
            let now = self.front.word();
            now != *front && now != FrontApp::Unknown && *front != FrontApp::Unknown
        };
        if p.width >= p.height {
            return Ok(soon || !left());
        }
        if vision::card_edge(t) >= CARD && vision::card_edge(b) < CARD {
            return Ok(false);
        }
        if !same_status_bar(b, t) && vision::lone_clock(&self.read(f)?, p.height) && !vision::lone_clock(&self.read(base)?, p.height) {
            return Ok(false);
        }
        if soon {
            return Ok(true);
        }
        let (was, is) = (vision::wide_field(b), vision::wide_field(t));
        if is.0 < FIELD || was.0 >= FIELD && (was.1 - is.1).abs() < ELSEWHERE {
            return Ok(!left());
        }
        loop {
            if *front == FrontApp::Unknown || self.front.word() == FrontApp::Unknown || left() || cancelled() {
                return Ok(false);
            }
            if came.elapsed() >= TOLD {
                return Ok(true);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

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
        let (inputs, ours, moving, tapped) = (s.inputs, ago(s.replaced, OURS), ago(s.scrolled, OURS), s.tapped);
        let waits = ago(s.came, TOLD + STILL_MOST);
        let Some(k) = &mut s.known else {
            // of the first screen nobody knows how it came up
            s.known = Some(Known { frame: f.clone(), inputs, front: None });
            return Look::Fine;
        };
        let size = |f: &Frame| (f.planes().width, f.planes().height);
        let turned = size(&k.frame) != size(f);
        let same = !turned && (k.frame.id() == f.id() || share(&k.frame, f) < WHOLE);
        // one that was seen in time stays a question of the tap until it is decided
        let explained = ours || k.inputs != inputs || tapped && waits;
        if logged && !explained && matches!(k.front, Some(FrontApp::App(_))) && front != FrontApp::Unknown && Some(&front) != k.front.as_ref() {
            return Look::Left;
        }
        if explained && tapped && !same && !turned {
            return Look::Ours;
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
        } else if vision::lone_clock(&self.read(f)?, p.height) {
            Some(Shape::Clock)
        } else {
            None
        })
    }

    /// Another page came late after our tap, and stands still: `came` within the time that is waited for it, but it is looked at
    /// later than what counts as ours. By the same rule. `base`: the screen before it. `front`: the app in front then.
    pub(crate) fn late_page(&self, base: &Frame, f: &Frame, tap: Instant, came: Instant, front: &FrontApp, cancelled: &dyn Fn() -> bool) {
        // these have their own rules, and the same screen is no page that came
        if self.byhand.is_on() || self.private.load(Relaxed) || self.switcher.load(SeqCst) || self.spotlight.load(SeqCst) || share(base, f) < WHOLE {
            return;
        }
        match self.page_of_tap(base, f, Some(tap), came, front, cancelled) {
            Ok(true) => self.byhand.accept(f, false),
            // judged as if nothing of ours had come before
            _ => self.byhand.disown(base),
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
            // the log knows more than the picture: the app was left, whatever it looks like
            let front = self.front.word();
            let left = s.known.as_ref().is_some_and(|k| k.inputs == s.inputs && !ago(s.replaced, OURS_LOGGED) && matches!(k.front, Some(FrontApp::App(_))) && front != FrontApp::Unknown && Some(&front) != k.front.as_ref());
            (s.known.as_ref().map(|k| k.frame.clone()), left)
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
        self.not_by_hand_now(f, false, cancelled)
    }

    fn not_by_hand_now(&self, f: &Frame, leaves: bool, cancelled: &dyn Fn() -> bool) -> Result<bool> {
        let began = Instant::now();
        let was_on = self.byhand.is_on();
        if !self.awake.was_open(f.at()) {
            // of a lock screen nothing is known, and it explains nothing. What may be done then others decide
            return if was_on { Err(in_use()) } else { Ok(false) };
        }
        let mut look = self.by_hand_judge(f, leaves, cancelled)?;
        #[cfg(debug_assertions)]
        eprintln!("LOOK {} us {look:?}", began.elapsed().as_micros());
        if !was_on && look == Look::Fine {
            return Ok(false);
        }
        let mut found = was_on;
        if look == Look::Unexplained && !was_on {
            // what it comes to is what counts, and one look alone counts for nothing
            let first = self.at_rest_now(f);
            look = self.by_hand_judge(&first, true, cancelled)?;
            let shape = if look == Look::Unexplained { self.by_hand_shape(&first)? } else { None };
            let end = Instant::now() + TWICE;
            let mut last = first;
            while shape.is_some() && look == Look::Unexplained && Instant::now() < end && !cancelled() {
                last = self.eyes.newer(last.id(), Duration::from_millis(100)).unwrap_or(last);
                look = self.by_hand_judge(&last, true, cancelled)?;
            }
            if look == Look::Unexplained {
                last = self.at_rest_now(&last);
                look = self.by_hand_judge(&last, true, cancelled)?;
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
            self.taken_by_hand();
        }
        // is it over, or does it pass?
        let (end, mut quiet) = (Instant::now() + if was_on { OVER + STILL_MOST } else { BACK }, None::<Instant>);
        let mut stands = None::<Instant>;
        loop {
            if self.awake.is_off() {
                self.byhand.forget();
                self.is_open()?;
                return Ok(true);
            }
            let f = self.eyes.latest().filter(|_| self.eyes.state() == VideoState::Live);
            if let Some(f) = f {
                let back = self.by_hand_judge(&f, true, cancelled)? == Look::Fine || self.home_shows(&f).is_ok_and(|h| h == Some(true)) && was_on;
                // it can be on the way to another app
                if back && stands.get_or_insert_with(Instant::now).elapsed() < STILL && !cancelled() {
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
                if back {
                    self.byhand.accept(&f, false);
                    self.by_hand_told(began, "back");
                    return Ok(true);
                }
                stands = None;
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
            Some(f) if self.eyes.state() == VideoState::Live => self.not_by_hand_now(&f, true, cancelled),
            _ if self.byhand.is_on() => Err(in_use()),
            _ => Ok(false),
        }
    }
}
