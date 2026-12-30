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
//! The app switcher and Notification Center are asked about sooner: no input opens them but one that is meant to, so nothing
//! else explains them, however soon they come after it (`page_of_tap`, `cover_came`).
//!
//! Spotlight needs nobody to open it: an app that was opened from there and goes away leads back into it. So no input explains
//! it either (`spotlight_came`), and a plain `home` is let through. It is known by its ground, as it was when we last opened
//! something from it. A page over the same ground with a field at the same height is held back, too.
//!
//! Notification Center loses its clock when it is scrolled. Once seen, it is over only when a status bar has its clock again.
//!
//! Scrolled before anybody looked, it can only be told by what is missing: the clock of the status bar that was there before.
//! An app that goes full screen by itself looks the same, so there a plain `home` is let through.
//!
//! On its side: whether iOS turns these screens along with the app, and what they look like then, nobody has seen. So whatever comes up there
//! without us and isn't the page from before is held back, with the same way out.
//!
//! Not caught: Notification Center that was scrolled, over an app that had no such clock itself. Spotlight within 3 s
//! after an input of ours (after a tap 1 s, `page_of_tap`) if its ground is another one than we know, or none is known yet. What was open before the program started. Spotlight over a page that has a field of its own at the same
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
/// No newer picture for so long, and nothing on the screen moves.
const QUIET: Duration = Duration::from_millis(100);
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
    /// None of these, and the status bar has lost its clock. On its side a phone shows none, and nobody knows what the others look
    /// like there: any new page counts as this.
    Bare,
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
    /// The same, and it was asked for something that lies over the app: Notification Center, or the menu's way to one of them.
    Cover,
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
    /// The last one was meant to bring up Notification Center or the switcher.
    cover: bool,
    /// The last screen that was asked for cards and a big clock, or explained: what it has already doesn't come with an input.
    asked: Option<Frame>,
    /// The last screen that an answer left with, or that is explained. One that differs from it as a whole may be half way in.
    stood: Option<Frame>,
    /// The app that we are opening, and how many changes of the front the log had told before.
    opening: Option<(String, u64)>,
    /// A page that looks like Spotlight, as it was when the log named the app that we had opened, and the count of changes then.
    vouched: Option<(Frame, u64)>,
    /// The last one was a tap, which opens a page of the app at the most, with what the log named in front then.
    tapped: bool,
    front: FrontApp,
    /// Since when another screen than before that tap has been seen, and what it looked like when that was last found.
    came: Option<(Instant, Frame)>,
    /// The last one that only moves the screen there is.
    scrolled: Option<Instant>,
    /// The user has the phone in hand.
    on: bool,
    /// It was Notification Center with its clock.
    clock: bool,
    /// It can as well be the page of our tap: it has a field, and the phone's log says nothing. `home` alone may lead out.
    doubt: bool,
    /// It looks like Spotlight, and came after an input of ours that wasn't meant for it: an app that goes away can lead back into
    /// it. The same way out, together with `doubt`.
    spot: bool,
    /// It can as well be an app that went full screen by itself. The same way out.
    bare: bool,
    /// And is about to: until it is proven nothing is judged, and nothing given.
    leaving: bool,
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
    /// What is hidden was Notification Center with its clock.
    clock: bool,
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
            Brings::Screen | Brings::Cover => {
                s.inputs += 1;
                s.cover = what == Brings::Cover;
                (s.replaced, s.tapped, s.came) = (now, false, None);
                s.doubt &= s.leaving;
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
        if s.leaving {
            return;
        }
        s.known = Some(Known { frame: f.clone(), inputs: s.inputs, front: None });
        (s.asked, s.stood) = (Some(f.clone()), Some(f.clone()));
        // a scroll before it is over: what comes next is not explained by it
        (s.on, s.came, s.scrolled, s.clock, s.doubt, s.bare) = (false, None, None, false, false, false);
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
        (s.known, s.asked, s.on, s.app, s.clock, s.doubt, s.bare) = (None, None, false, None, false, false, false);
        (s.stood, s.opening, s.vouched) = (None, None, None);
    }

    /// Whether the app in front is there by us: we opened it (`opened`), or it came up right after an input of ours. It holds
    /// for as long as it stays in front. Else it is the user's doing, and it is never named.
    pub(crate) fn ours_in_front(&self, change: u64, opened: bool) -> bool {
        let mut s = lock(&self.0);
        let ours = opened || s.app.filter(|a| a.0 == change).map_or_else(|| ago(s.replaced, OURS_LOGGED), |a| a.1);
        s.app = Some((change, ours));
        ours
    }

    /// Right before the press that opens this app. `changes`: what the log had told by then.
    pub(crate) fn opens(&self, id: Option<&str>, changes: u64) {
        let mut s = lock(&self.0);
        (s.opening, s.vouched) = (id.map(|i| (i.to_owned(), changes)), None);
    }

    /// The log is read anew, or somebody else had the phone: what was found out about the app in front is void.
    pub(crate) fn forget_app(&self) {
        lock(&self.0).app = None;
    }

    pub fn is_on(&self) -> bool {
        lock(&self.0).on
    }

    /// Why nothing goes in or out, and the one way there may be.
    pub(crate) fn refusal(&self) -> Error {
        let mut e = in_use();
        let (doubt, bare, spot) = {
            let s = lock(&self.0);
            (s.doubt, s.bare, s.spot)
        };
        if bare {
            e.detail += ". No clock shows in the status bar, and nothing that was sent explains this screen. It can also be an app that changed by itself, full screen or on its side: then a batch that begins with a plain `home` is let through";
        } else if doubt && spot {
            e.detail += ". It looks like Spotlight, which can come up by itself when an app goes away, and the phone's log doesn't prove that it is a page of the app: a batch that begins with a plain `home` is let through";
        } else if doubt {
            e.detail += ". It can also be a slow page of the app: then a batch that begins with a plain `home` is let through";
        }
        e
    }

    /// Whether a `home` of ours is leading out of it. For the inputs and looks of that step alone: whoever makes an answer asks
    /// `is_on`.
    pub(crate) fn leaves(&self) -> bool {
        let s = lock(&self.0);
        s.on && s.leaving
    }

    /// Whether nothing may be sent for that.
    pub(crate) fn holds(&self) -> bool {
        let s = lock(&self.0);
        s.on && !s.leaving
    }

    /// A batch begins with `home` and nothing else to it. It goes through if what holds it up may be the page of our own tap.
    pub(crate) fn way_out(&self, home: bool) -> WayOut<'_> {
        let mut s = lock(&self.0);
        s.leaving = home && s.on && (s.doubt || s.bare);
        WayOut(self)
    }

    /// `home` is over, with the Home Screen if that is proven. Says whether the way out was taken, and led nowhere.
    pub(crate) fn went_out(&self, home: Option<&Frame>) -> bool {
        let mut s = lock(&self.0);
        if !std::mem::take(&mut s.leaving) {
            return false;
        }
        let inputs = s.inputs;
        if let Some(k) = &mut s.known {
            k.inputs = inputs;
        }
        // whatever shows is no more ours than before
        s.replaced = None;
        drop(s);
        match home {
            Some(f) => self.accept(f, true),
            None => return true,
        }
        false
    }
}

/// However the batch ends, nothing is left out of account after it.
pub(crate) struct WayOut<'a>(&'a ByHand);

impl Drop for WayOut<'_> {
    fn drop(&mut self) {
        self.0.went_out(None);
    }
}

fn upright(f: &Frame) -> bool {
    f.planes().width < f.planes().height
}

/// As it is, and as the phone sent it: what comes up over an app on its side can be turned like the app, or not.
pub(crate) fn ways(f: &Frame) -> impl Iterator<Item = Frame> {
    [Some(f.clone()), f.original()].into_iter().flatten()
}

fn has_cards(f: &Frame) -> bool {
    ways(f).any(|f| vision::card_edge(Thumb::of(&*f)) >= CARD)
}

impl Unit {
    /// `by_hand_look`, and what comes after a tap is decided. Only once it stands still, or `now` when something of it is about
    /// to leave.
    fn by_hand_judge(&self, f: &Frame, now: bool, cancelled: &dyn Fn() -> bool) -> Result<Look> {
        if self.spotlight_came(f) {
            return Ok(Look::Unexplained);
        }
        let look = self.by_hand_look(f);
        if look == Look::Fine && (now || f.at().elapsed() >= self.cfg.pace.still) && self.cover_came(f)? {
            // it may have been seen half way in: the last screen without it stays the one that is explained
            let was = lock(&self.byhand.0).asked.clone();
            self.byhand.disown(&was.unwrap_or_else(|| f.clone()));
            return Ok(Look::Unexplained);
        }
        let (base, tap, came, front) = {
            let mut s = lock(&self.byhand.0);
            if look == Look::Ours {
                // A page comes in by a movement, and then stays what it is. One that never rests explains nothing that comes later
                s.came = Some(match s.came.take() {
                    Some((t, _)) if f.at().saturating_duration_since(t) < STILL_MOST => (t, f.clone()),
                    Some((t, was)) if was.id() == f.id() || share(&was, f) < WHOLE => (t, was),
                    _ => (f.at(), f.clone()),
                });
            } else {
                // a page can look much like the one before it once it stands: what comes next begins anew
                s.came = None;
            }
            (s.known.as_ref().map(|k| k.frame.clone()), s.replaced, s.came.as_ref().map(|c| c.0), s.front.clone())
        };
        let Some(base) = base.filter(|_| look == Look::Ours) else { return Ok(if look == Look::Ours { Look::Fine } else { look }) };
        let rests = f.at().elapsed() >= self.cfg.pace.still || !ago(tap, OURS);
        // one that still moves explains nothing: Notification Center can be half way down
        if !rests && !now && !has_cards(f) {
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

    /// Spotlight shows, and nothing of ours was meant to open it. No input explains that, however short ago it was. What the log
    /// says is not asked: whether it says anything when Spotlight opens over an app is not known.
    fn spotlight_came(&self, f: &Frame) -> bool {
        let marked = self.private.load(Relaxed) || self.switcher.load(SeqCst) || self.spotlight.load(SeqCst);
        let like = self.like_spotlight(f);
        let is = (!marked || self.byhand.is_on()) && !(!marked && self.vouched(f, like)) && like;
        let mut s = lock(&self.byhand.0);
        if !s.on {
            // the time of the picture, as somebody may look much later
            let spot = is && (s.spot || s.replaced.is_some_and(|t| f.at().saturating_duration_since(t) < OURS_LOGGED));
            #[cfg(debug_assertions)]
            if spot && !s.spot {
                eprintln!("BY HAND: like Spotlight, right after an input of ours");
            }
            s.doubt = s.doubt && (is || !s.spot) || spot;
            s.spot = spot;
        }
        if is {
            s.came = None;
        }
        is
    }

    /// A page that looks like Spotlight is given only while it shows what it showed when the log named the app that we had just
    /// opened. The log alone is not enough for longer: Spotlight over InputProbe brought no line within 3 s on a phone (once,
    /// 28 Dec), so an app that is still in front by the log says nothing about what lies over it.
    fn vouched(&self, f: &Frame, like: bool) -> bool {
        let (change, front) = (self.front.changes(), self.front.now());
        let old = {
            let mut s = lock(&self.byhand.0);
            // the line about the Home Screen on the way there can be late, and says nothing
            if s.opening.as_ref().is_some_and(|o| change > o.1) && matches!(front, FrontApp::App(_)) {
                // one look only: whatever comes later can be something else
                if let Some((id, _)) = s.opening.take()
                    && like
                    && front == FrontApp::App(id)
                {
                    s.vouched = Some((f.clone(), change));
                    return true;
                }
            }
            s.vouched.clone()
        };
        let Some((v, _)) = old.filter(|v| like && v.1 == change && matches!(front, FrontApp::App(_))) else { return false };
        share(&v, f) < 0.1 && self.read(&v).and_then(|a| Ok(crate::exec::alike(&a, &*self.read(f)?))).unwrap_or(false)
    }

    /// The switcher's cards or a lone big clock came after an input of ours that wasn't meant to bring them: keys, typing, swipes
    /// and the wheel don't. For a tap `page_of_tap` says the same.
    fn cover_came(&self, f: &Frame) -> Result<bool> {
        let before = {
            let mut s = lock(&self.byhand.0);
            if s.on || s.cover || self.private.load(Relaxed) || self.switcher.load(SeqCst) || self.spotlight.load(SeqCst) {
                s.asked = None;
                return Ok(false);
            }
            match s.asked.clone() {
                Some(b) if b.id() != f.id() => b,
                // of the first screen nobody knows how it came up
                _ => {
                    s.asked = Some(f.clone());
                    return Ok(false);
                }
            }
        };
        if (before.planes().width, before.planes().height) == (f.planes().width, f.planes().height) && share(&before, f) < WHOLE {
            return Ok(false);
        }
        if f.turned() != 0 && self.look_turn(Duration::ZERO) != f.turned() {
            // turned by a word that is no longer true nothing in it can be known: it is taken again, and judged then
            return Ok(true);
        }
        if !upright(f) {
            return Ok(false);
        }
        let cards = has_cards;
        let clock = |f: &Frame| Ok::<_, Error>(vision::lone_clock(&self.read(f)?, f.planes().height.max(f.planes().width)));
        // a Home Screen can have a widget with a big clock
        let came = cards(f) && !cards(&before) || clock(f)? && !clock(&before)? && self.home_shows(f)? != Some(true);
        if !came {
            lock(&self.byhand.0).asked = Some(f.clone());
        }
        if came {
            // a carousel or a timer looks like that, too: `home` alone may lead out
            let mut s = lock(&self.byhand.0);
            s.doubt = [s.replaced, s.scrolled].iter().flatten().any(|t| f.at().saturating_duration_since(*t) < OURS_LOGGED);
        }
        #[cfg(debug_assertions)]
        if came {
            eprintln!("BY HAND: cards or a big clock, right after an input of ours");
        }
        Ok(came)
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
    /// - From an app that lies on its side to an upright screen: no shape was there before.
    /// - On its side: only what begins to come up within `SOON`, or shows the words that were there. The rest nobody can tell.
    ///
    /// Reading is done ahead for every settled screen as it is, so it seldom takes time here.
    fn page_of_tap(&self, base: &Frame, f: &Frame, tap: Option<Instant>, came: Instant, front: &FrontApp, cancelled: &dyn Fn() -> bool) -> Result<bool> {
        let clock = {
            let mut s = lock(&self.byhand.0);
            s.doubt = false;
            s.clock
        };
        let (p, t) = (f.planes(), Thumb::of(&**f));
        let b = upright(base).then(|| Thumb::of(&**base));
        let soon = tap.is_some_and(|t| came.saturating_duration_since(t) < SOON);
        let left = || {
            let now = self.front.word();
            now != *front && now != FrontApp::Unknown && *front != FrontApp::Unknown
        };
        if !upright(f) {
            // turned by a word that is no longer true nothing in it can be read: it is taken again, and judged then
            if f.turned() != 0 && self.look_turn(Duration::ZERO) != f.turned() {
                return Ok(false);
            }
            if let Some(s @ (Shape::Cards | Shape::Clock)) = self.shape_of(f)?
                && !self.shape_of(base)?.is_some_and(|b| b.is(s))
            {
                return Ok(false);
            }
            // a page that comes later can't be told from what the user opens
            return Ok(soon || !left() && self.same_page(base, f)?);
        }
        if vision::card_edge(t) >= CARD && b.is_none_or(|b| vision::card_edge(b) < CARD) {
            return Ok(false);
        }
        if vision::lone_clock(&self.read(f)?, p.height) && (b.is_none() || !vision::lone_clock(&self.read(base)?, p.height)) {
            return Ok(false);
        }
        // the same one, scrolled
        if clock && self.clock_is_gone(f)? {
            return Ok(false);
        }
        // so late no tap explains that the status bar goes
        if !tap.is_some_and(|t| came.saturating_duration_since(t) < OURS) && self.is_bare(base, f)? {
            return Ok(false);
        }
        if soon {
            return Ok(true);
        }
        let (was, is) = (b.map_or((0.0, 0.0), vision::wide_field), vision::wide_field(t));
        if is.0 < FIELD || was.0 >= FIELD && (was.1 - is.1).abs() < ELSEWHERE {
            return Ok(!left());
        }
        loop {
            if *front == FrontApp::Unknown || self.front.word() == FrontApp::Unknown {
                lock(&self.byhand.0).doubt = tap.is_some_and(|t| came.saturating_duration_since(t) < OURS_LOGGED);
                return Ok(false);
            }
            if left() || cancelled() {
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
        // while the user has it, such a mark is nearly always left by a way out that led nowhere, and what they opened is still
        // there. If a step of ours set it in the same moment, our own Spotlight is held for theirs: nothing is shown until it is closed
        if !s.on && (self.private.load(Relaxed) || self.switcher.load(SeqCst) || self.spotlight.load(SeqCst)) {
            // our own doing, with its own rules. What comes after it is new to everybody
            s.inputs += 1;
            (s.replaced, s.known, s.asked, s.on, s.clock, s.doubt, s.bare) = (Some(Instant::now()), None, None, false, false, false, false);
            return Look::Fine;
        }
        let front = self.front.word();
        let logged = !ago(s.replaced, OURS_LOGGED);
        let (inputs, ours, moving, tapped) = (s.inputs, ago(s.replaced, OURS), ago(s.scrolled, OURS), s.tapped);
        let waits = ago(s.came.as_ref().map(|c| c.0), TOLD + STILL_MOST);
        let Some(k) = &mut s.known else {
            // of the first screen nobody knows how it came up
            s.known = Some(Known { frame: f.clone(), inputs, front: None });
            return Look::Fine;
        };
        let size = |f: &Frame| (f.planes().width, f.planes().height);
        // one of another size explains nothing: from a turned app Spotlight and the switcher come up like that, too
        let same = size(&k.frame) == size(f) && (k.frame.id() == f.id() || share(&k.frame, f) < WHOLE);
        // one that was seen in time stays a question of the tap until it is decided
        let explained = ours || k.inputs != inputs || tapped && waits;
        if logged && !explained && matches!(k.front, Some(FrontApp::App(_))) && front != FrontApp::Unknown && Some(&front) != k.front.as_ref() {
            return Look::Left;
        }
        if explained && tapped && !same {
            return Look::Ours;
        }
        if same || explained {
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
        if self.like_spotlight(f) {
            // whatever field the page before it had
            let field = ways(f).map(|f| vision::wide_field(Thumb::of(&*f))).max_by(|a, b| a.0.total_cmp(&b.0));
            return Ok(field.map(|v| Shape::Field(v.1)));
        }
        let before = lock(&self.byhand.0).known.as_ref().map(|k| k.frame.clone());
        if let Some(b) = before.as_ref().filter(|_| !upright(f)) {
            let new = self.shape_of(f)?.filter(|s| !self.shape_of(b).is_ok_and(|b| b.is_some_and(|b| b.is(*s))));
            return Ok(if new.is_some() || self.same_page(b, f)? { new } else { Some(Shape::Bare) });
        }
        Ok(match (self.shape_of(f)?, before) {
            (Some(s), Some(b)) if self.shape_of(&b)?.is_some_and(|b| b.is(s)) => None,
            (None, Some(b)) => self.is_bare(&b, f)?.then_some(Shape::Bare),
            (s, _) => s,
        })
    }

    fn shape_of(&self, f: &Frame) -> Result<Option<Shape>> {
        let p = f.planes();
        let field = ways(f).map(|f| vision::wide_field(Thumb::of(&*f))).find(|v| v.0 >= FIELD);
        Ok(if has_cards(f) {
            Some(Shape::Cards)
        } else if let Some(v) = field {
            Some(Shape::Field(v.1))
            // the clock is as large on its side
        } else if vision::lone_clock(&self.read(f)?, p.height.max(p.width)) {
            Some(Shape::Clock)
        } else {
            None
        })
    }

    /// Notification Center was seen here, and nothing says yet that it is closed: scrolled, it has no clock at all.
    fn clock_is_gone(&self, f: &Frame) -> Result<bool> {
        let before = lock(&self.byhand.0).known.as_ref().map(|k| k.frame.clone());
        if let Some(b) = before.filter(upright)
            && let Some(at) = vision::small_clock(&self.read(&b)?, b.planes().height)
        {
            return Ok(!vision::clock_stays(&self.read(f)?, at, f.planes().height));
        }
        Ok(vision::small_clock(&self.read(f)?, f.planes().height).is_none())
    }

    /// What shows was there before: most of its words, as large as they were. The app only turned, or changed its colours. In the
    /// app switcher they are smaller.
    fn same_page(&self, base: &Frame, f: &Frame) -> Result<bool> {
        let (was, is) = (self.read(base)?, self.read(f)?);
        let is: Vec<_> = is.iter().filter(|l| l.text.trim().chars().count() >= 3).collect();
        let same = |l: &vision::TextLine| was.iter().any(|w| w.text == l.text && (0.85..1.18).contains(&(l.bounds.h / w.bounds.h.max(1.0))));
        let n = is.iter().filter(|l| same(l)).count();
        Ok(n >= 3 && n * 5 >= is.len() * 3)
    }

    /// The status bar had its clock on the explained screen, and has none here. On its side a phone shows none anyway.
    fn is_bare(&self, base: &Frame, f: &Frame) -> Result<bool> {
        if !upright(base) || !upright(f) {
            return Ok(false);
        }
        let Some(at) = vision::small_clock(&self.read(base)?, base.planes().height) else { return Ok(false) };
        Ok(!vision::clock_stays(&self.read(f)?, at, f.planes().height))
    }

    /// Another page came late after our tap, and stands still: `came` within the time that is waited for it, but it is looked at
    /// later than what counts as ours. By the same rule. `base`: the screen before it. `front`: the app in front then.
    pub(crate) fn late_page(&self, base: &Frame, f: &Frame, tap: Instant, came: Instant, front: &FrontApp, cancelled: &dyn Fn() -> bool) {
        // these have their own rules, and the same screen is no page that came
        if self.byhand.is_on() || self.private.load(Relaxed) || self.switcher.load(SeqCst) || self.spotlight.load(SeqCst) || share(base, f) < WHOLE {
            return;
        }
        if self.like_spotlight(f) {
            // whoever looks next finds out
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
        self.by_now(f)
    }

    /// A turned picture is asked about again: turned by a word that is no longer true, Notification Center lies on its side in it,
    /// and nobody would know its clock.
    pub(crate) fn by_now(&self, f: Frame) -> Frame {
        if f.turned() == 0 || self.look_turn(Duration::ZERO) == f.turned() {
            return f;
        }
        self.eyes.latest().unwrap_or(f)
    }

    /// The last look before an answer leaves. What comes in after an input has no shape yet half way, so within the time that an
    /// input explains, another screen has to stand first. One that stands already costs nothing.
    pub(crate) fn last_look(&self, cancelled: &dyn Fn() -> bool) -> Result<bool> {
        let live = || self.eyes.latest().filter(|_| self.eyes.state() == VideoState::Live);
        let marked = self.private.load(Relaxed) || self.switcher.load(SeqCst) || self.spotlight.load(SeqCst);
        let (wait, stood) = {
            let s = lock(&self.byhand.0);
            (!s.on && !marked && (ago(s.replaced, OURS) || ago(s.scrolled, OURS)), s.stood.clone())
        };
        if let Some(f) = live().filter(|f| wait && f.at().elapsed() < QUIET && stood.is_none_or(|s| share(&s, f) >= WHOLE)) {
            let began = Instant::now();
            let stands = self.stands(f, cancelled);
            #[cfg(debug_assertions)]
            eprintln!("LAST LOOK: waited {} ms, stands {stands}", began.elapsed().as_millis());
            tracing::debug!("last look: waited {} ms, stands {stands}", began.elapsed().as_millis());
            if !stands {
                return Err(Error::new(Code::Interrupted, "Right after the last input the whole screen kept changing, so nobody can tell what came up, and nothing of it is given. Look again in 3 seconds"));
            }
        }
        let r = self.hand_is_off(cancelled)?;
        let f = live();
        let mut s = lock(&self.byhand.0);
        if f.is_some() && !s.on {
            s.stood = f;
        }
        Ok(r)
    }

    /// Whether it comes to rest in time. Something that moves in a part of the screen, such as a film on a page, counts as rest.
    fn stands(&self, mut f: Frame, cancelled: &dyn Fn() -> bool) -> bool {
        let end = Instant::now() + STILL_MOST;
        loop {
            let (from, was) = (Instant::now(), f.clone());
            while from.elapsed() < STILL {
                match self.eyes.newer(f.id(), QUIET) {
                    Some(n) => f = n,
                    None => return true,
                }
            }
            if share(&was, &f) < WHOLE {
                return true;
            }
            if Instant::now() >= end || cancelled() {
                return false;
            }
        }
    }

    /// The same for the live page, which only reads: nothing of what is known changes by it, so somebody who watches can't end an
    /// agent's work. Another screen that nobody explained is hidden first and judged once it stands still: while it slides in it
    /// has no shape yet, and taken for harmless it would explain the rest.
    ///
    /// `theirs_alone`: only the user on this PC sees it. Then a screen that has nothing but lost its clock is shown, or every film
    /// would go from their page. For whatever is kept or given away, such as a recording, it must be false.
    pub(crate) fn seems_by_hand(&self, f: &Frame, p: &mut Judged, theirs_alone: bool) -> bool {
        let marked = self.private.load(Relaxed) || self.switcher.load(SeqCst) || self.spotlight.load(SeqCst);
        if !theirs_alone && !marked && self.like_spotlight(f) {
            p.doubt = None;
            return true;
        }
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
            (p.doubt, p.clock) = (None, false);
            return false;
        }
        let bases: Vec<Frame> = p.plain.iter().cloned().chain(known).collect();
        if bases.is_empty() {
            // of the first screen nobody knows how it came up, as for the agent
            p.plain = Some(f.clone());
            return false;
        }
        let shape = match self.shape_of(f) {
            Ok(None) => {
                p.clock = p.clock && self.clock_is_gone(f).unwrap_or(true);
                let new = |b: &Frame| if upright(f) { self.is_bare(b, f).unwrap_or(true) } else { !self.same_page(b, f).unwrap_or(false) };
                p.clock || !theirs_alone && bases.iter().any(new)
            }
            // a page with such a field of its own
            Ok(Some(s)) => {
                let theirs = !bases.iter().any(|b| self.shape_of(b).is_ok_and(|b| b.is_some_and(|b| b.is(s))));
                p.clock = theirs && matches!(s, Shape::Clock);
                theirs
            }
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
        if was_on && self.byhand.leaves() {
            return Err(in_use());
        }
        if !self.awake.was_open(f.at()) {
            // of a lock screen nothing is known, and it explains nothing. What may be done then others decide
            return if was_on { Err(in_use()) } else { Ok(false) };
        }
        if self.eyes.state() == VideoState::Black && self.eyes.latest().is_some_and(|l| l.id() == f.id()) {
            // nothing of it can go out, and it has no shape: it would only lack the clock. What shows next is asked again
            return if was_on { Err(self.byhand.refusal()) } else { Ok(false) };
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
            found = look == Look::Left
                || match (shape, self.by_hand_shape(&last)?) {
                    (Some(a), Some(b)) if upright(&last) => a.is(b),
                    (_, b) => !upright(&last) && b.is_some(),
                };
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
        let seen = f.at();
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
                let shape = self.by_hand_shape(&f)?;
                let clock = {
                    let mut s = lock(&self.byhand.0);
                    s.clock |= matches!(shape, Some(Shape::Clock));
                    // once its big clock was seen there is no doubt
                    s.bare = matches!(shape, Some(Shape::Bare)) && !s.clock;
                    // nobody looked when it came, so no tap was asked about it. It can be the page of one all the same
                    let tap = s.replaced.filter(|_| s.tapped && s.front == FrontApp::Unknown && self.front.word() == FrontApp::Unknown);
                    s.doubt |= !was_on && matches!(shape, Some(Shape::Field(_))) && tap.is_some_and(|t| seen.saturating_duration_since(t) < OURS_LOGGED);
                    s.clock
                };
                if was_on && shape.is_none() && !(clock && self.clock_is_gone(&f)?) {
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
                return Err(self.byhand.refusal());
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
            _ if self.byhand.is_on() => Err(self.byhand.refusal()),
            _ => Ok(false),
        }
    }
}
