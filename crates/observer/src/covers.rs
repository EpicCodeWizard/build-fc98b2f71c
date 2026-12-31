//! What a step of ours can bring up besides a page of the app: the app switcher and Spotlight show private things, also where the step
//! was not known to lead there. They are hidden like the ones that were asked for, and `home` leads out.
//!
//! It is only about our own steps. Nobody finds out whether the user has the phone in hand: they press DROP or pause before they use
//! it themselves. To notice that is planned, see "Later" in the README.

use std::sync::atomic::Ordering::{Relaxed, SeqCst};
use std::time::{Duration, Instant};

use phone::{Frame, VideoState};
use proto::{Code, Error, Result};
use vision::Thumb;

use crate::exec::share;
use crate::history::{FADE, What};
use crate::lock;
use crate::searching::HIDDEN;
use crate::unit::Unit;

pub(crate) const MOVES: &str = "The page is still moving";
/// Another screen, and not only something on it.
const WHOLE: f32 = 0.3;
/// After a step that can bring up the app switcher this much is enough: its cards can have the wallpaper's colour, and then little of
/// the screen differs.
const SOME: f32 = 0.05;
/// So long after an input a page can still be coming in, and an answer waits until nothing is half way. A guess.
const OURS: Duration = Duration::from_secs(3);
/// For so long after an input a screen that looks like the app switcher is taken for it. Later it is a page with cards of its own: in an
/// app of the user's such pages are common, and the switcher takes no 6 s. For Spotlight there is no limit, see `unasked_cover`.
const CARDS: Duration = Duration::from_secs(6);
/// An app that opens from its icon is a card itself while it grows, and has filled the screen by then. The app switcher stays. A guess
/// with room, not checked on a phone yet, see docs/not-tested.md. It goes by when the pictures were taken: on a busy PC one of them can
/// stand for longer than that.
const GROWS: Duration = Duration::from_millis(600);
/// A screen that stands still sends no newer picture, and then this long has to do.
const STANDS: Duration = Duration::from_secs(2);
/// No newer picture for so long, and nothing on the screen moves.
const QUIET: Duration = Duration::from_millis(100);

/// What an input of ours can change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Brings {
    Screen,
    /// The same, and it was asked for something that lies over the app: Notification Center, or the menu's way to one of them.
    Cover,
    /// The same with a finger from the lower edge, which is the way to the app switcher.
    Below,
    /// The wheel: other rows of the page there is.
    Rows,
    /// The pointer on its way.
    Nothing,
}

/// The last input that can have brought up another screen.
#[derive(Default)]
pub(crate) struct Brought(Option<Last>);

struct Last {
    /// What showed right before it.
    before: Option<Frame>,
    /// When it went out.
    sent: Instant,
    /// When it went out, or was over.
    at: Instant,
    cover: bool,
    /// It can well have led to the app switcher, so that cards which nobody can see count as well.
    below: bool,
    /// It only turned the wheel. An app can end by that as well.
    rows: bool,
    /// The last screen that an answer left with. One that differs from it as a whole may be half way in.
    stood: Option<Frame>,
    /// Since when it looks like the app switcher: when that was seen, and when that picture was taken.
    cards: Option<(Instant, Instant)>,
    /// The picture that was taken for the app switcher by its shape.
    taken: Option<Frame>,
    /// And its front card showed the page from before, so it was no page that only looks like that. Then only `home` leads out.
    proved: bool,
    /// Since when nothing of that is left: the same two times.
    over: Option<(Instant, Instant)>,
    /// When it turned out to have led to the app switcher or to Spotlight.
    found: Option<Instant>,
    /// An answer has gone out that says so. Until then every step is refused, whoever found it.
    told: bool,
}

/// It has been like this for `GROWS`, from the picture of that time to this one.
fn lasts((seen, taken): (Instant, Instant), now: &Frame) -> bool {
    now.at().saturating_duration_since(taken) >= GROWS || seen.elapsed() >= STANDS
}

fn upright(f: &Frame) -> bool {
    f.planes().height > f.planes().width
}

impl Unit {
    /// An input goes out. `checked`: the picture that was looked at for it. What comes up between that one and the input is news.
    pub(crate) fn brings(&self, what: Brings, checked: Option<Frame>) {
        if what == Brings::Nothing {
            return;
        }
        let before = checked.or_else(|| self.eyes.latest()).filter(|_| self.eyes.state() == VideoState::Live);
        let mut b = lock(&self.brought);
        let stood = b.0.take().and_then(|l| l.stood);
        b.0 = Some(Last { before, sent: Instant::now(), at: Instant::now(), cover: matches!(what, Brings::Cover | Brings::Below), below: what == Brings::Below, rows: what == Brings::Rows, stood, cards: None, taken: None, proved: false, over: None, found: None, told: false });
    }

    /// A step that leads away begins, and nobody looks at what showed before any more. So that is judged now: what may be the app
    /// switcher counts as open, for the pictures that were kept and for the way out.
    pub(crate) fn leaves(&self) -> Result<()> {
        if let Some(f) = self.eyes.latest().filter(|_| self.eyes.state() == VideoState::Live) {
            self.unasked_cover(&f)?;
        }
        if let Some(l) = &lock(&self.brought).0
            && let Some(c) = l.cards.filter(|_| !self.switcher.load(SeqCst))
        {
            self.past.begins(What::Switcher, (c.1 - FADE).max(l.sent));
            self.switcher.store(true, SeqCst);
        }
        self.past.leaves();
        Ok(())
    }

    /// Something was found that no answer has told about yet.
    pub(crate) fn is_news(&self) -> bool {
        lock(&self.brought).0.as_ref().is_some_and(|l| l.found.is_some() && !l.told)
    }

    /// An answer goes out that knows what was found up to `at`.
    pub(crate) fn told(&self, at: Instant) {
        if let Some(l) = &mut lock(&self.brought).0 {
            l.told |= l.found.is_some_and(|t| t <= at);
        }
    }

    /// It is over: what it brings up can come from now on. `cover`: it was one that can bring up something over the app.
    pub(crate) fn has_brought(&self, cover: bool) {
        if let Some(l) = &mut lock(&self.brought).0 {
            l.at = Instant::now();
            l.cover |= cover;
        }
    }

    /// A tap into AssistiveTouch's menu, by its place or its words: it can have been the item of the app switcher.
    pub(crate) fn may_be_the_switcher(&self) {
        self.has_brought(true);
        if let Some(l) = &mut lock(&self.brought).0 {
            l.below = true;
        }
    }

    /// The phone is somebody else's from here on, so nothing that comes up is ours.
    pub(crate) fn brings_no_more(&self) {
        lock(&self.brought).0 = None;
    }

    fn is_marked(&self) -> bool {
        self.private.load(Relaxed) || self.switcher.load(SeqCst) || self.spotlight.load(SeqCst)
    }

    /// Asked for every picture that is used: whether an input of ours has led to the app switcher or to Spotlight without having been
    /// known for that. Then it counts as open from now on, and a recording ends. True: it was found just now.
    ///
    /// Spotlight has no time limit, so one that the user opens is hidden as well: a private page that comes late must not get out, and
    /// nobody asks whose it is. Without a picture from before the input, whatever looks like it counts.
    pub(crate) fn unasked_cover(&self, f: &Frame) -> Result<bool> {
        if self.is_marked() || !upright(f) {
            return Ok(false);
        }
        let (before, cover, below, rows) = {
            let b = lock(&self.brought);
            let Some(l) = b.0.as_ref() else { return Ok(false) };
            (l.before.clone(), l.cover, l.below, l.rows || l.cards.is_none() && f.at().saturating_duration_since(l.at) >= CARDS)
        };
        let before = before.as_ref();
        // A page of an app can look like Spotlight, too, and then it did before. What was chosen there last stands in no app
        if self.like_spotlight(f) {
            let new = before.is_none_or(|b| !self.like_spotlight(b)) || self.home_shows(f)? == Some(true);
            if new {
                self.spotlight_opens();
                self.found(What::Spotlight, f.at());
            }
            return Ok(new);
        }
        let size = |f: &Frame| (f.planes().width, f.planes().height);
        let t = Thumb::of(&**f);
        let same = rows || before.is_some_and(|b| f.id() == b.id() || size(b) == size(f) && share(b, f) < if cover { SOME } else { WHOLE });
        // a page with cards of its own keeps them
        let was = before.filter(|b| upright(b)).map(|b| Thumb::of(&**b));
        let unseen = || below && was.is_some_and(|b| vision::unseen_cards(t, b));
        let shape = || (vision::switcher(t, was, cover) || unseen()) && (cover || was.is_none_or(|b| !vision::switcher(b, None, true)));
        let cards = !same && shape() && self.home_shows(f)? != Some(true);
        let since = {
            let mut b = lock(&self.brought);
            let Some(l) = &mut b.0 else { return Ok(false) };
            l.cards = cards.then(|| l.cards.unwrap_or_else(|| (Instant::now(), f.at())));
            let stays = l.cards.filter(|c| lasts(*c, f)).map(|c| c.1);
            if stays.is_some() {
                (l.taken, l.over) = (Some(f.clone()), None);
                l.proved |= was.is_some_and(|b| vision::front_card_shows(t, b));
            }
            stays
        };
        if let Some(since) = since {
            self.switcher.store(true, SeqCst);
            self.found(What::Switcher, since);
            return Ok(true);
        }
        Ok(false)
    }

    /// What was taken for the app switcher by its shape alone was something else: another screen shows as a whole, and for a while there
    /// has been no sign of cards on it. Then the mark falls, and nobody has to send `home`. One that a step was asked for stays marked, and one
    /// whose front card showed the page from before.
    pub(crate) fn no_cards_left(&self) -> bool {
        let mut b = lock(&self.brought);
        let Some(l) = b.0.as_mut().filter(|l| l.taken.is_some() && !l.proved) else { return false };
        let now = self.eyes.latest().filter(|f| self.eyes.state() == VideoState::Live && upright(f));
        let was = l.before.as_ref().filter(|b| upright(b)).map(|b| Thumb::of(&**b));
        let Some(f) = now.filter(|f| l.taken.as_ref().is_some_and(|g| share(g, f) >= WHOLE) && !vision::switcher(Thumb::of(&**f), was, true) && !(l.below && was.is_some_and(|b| vision::unseen_cards(Thumb::of(&**f), b)))) else {
            l.over = None;
            return false;
        };
        let since = *l.over.get_or_insert_with(|| (Instant::now(), f.at()));
        if !lasts(since, &f) {
            return false;
        }
        (l.taken, l.over, l.cards, l.told) = (None, None, None, true);
        self.switcher_gone();
        true
    }

    /// What shows may be the app switcher, and it isn't known yet whether it stays.
    pub(crate) fn may_be_cards(&self) -> bool {
        lock(&self.brought).0.as_ref().is_some_and(|l| l.cards.is_some())
    }

    /// Such a screen can also come after the step that led to it. So this is asked right before an input, that nothing goes into it, and
    /// before an answer leaves. Waits only while there are cards. The picture is the one that was looked at last.
    pub(crate) fn nothing_came_late(&self, cancelled: &dyn Fn() -> bool) -> Result<Option<Frame>> {
        let mut looked = None;
        while let Some(f) = self.eyes.latest().filter(|_| self.eyes.state() == VideoState::Live && !cancelled()) {
            // whoever found it: the live page and the housekeeper look, too
            if self.unasked_cover(&f)? | self.is_news() {
                self.no_switcher()?;
                return Err(Error::new(Code::ProtectedScreen, HIDDEN));
            }
            looked = Some(f.clone());
            if !self.may_be_cards() {
                break;
            }
            self.eyes.newer(f.id(), Duration::from_millis(50));
        }
        Ok(looked)
    }

    /// The app that shows was proven to be the one that was opened. If it looks like Spotlight, it does so from here on.
    pub(crate) fn proven_here(&self) {
        if let (Some(l), Some(f)) = (&mut lock(&self.brought).0, self.eyes.latest()) {
            (l.before, l.told) = (Some(f), true);
        }
    }

    /// `seen`: when the first picture was taken that shows it. It can have been half way in on those right before.
    fn found(&self, what: What, seen: Instant) {
        if let Some(l) = &mut lock(&self.brought).0 {
            (l.found, l.told) = (Some(Instant::now()), false);
            self.past.begins(what, (seen - FADE).max(l.sent));
        }
        self.end_video("Spotlight or the app switcher came up");
    }

    /// Ends a recording without waiting for it: closing the file may take a moment.
    pub(crate) fn end_video(&self, why: &'static str) {
        if let Some(u) = self.me.get().and_then(|w| w.upgrade()).filter(|u| u.eyes.recording().is_some()) {
            let _ = std::thread::Builder::new().name("cut".into()).spawn(move || u.stop_recording(why));
        }
    }

    /// The last look before an answer leaves, which was made from the picture `shown`. What comes in after an input has no shape yet
    /// half way. So within the time that an input can take, another screen is judged by a later picture: once it stands, or once
    /// whatever was half way in `shown` has to be there. Nothing of the later one goes out. A screen that stands already costs
    /// nothing. Says whether it still moves as a whole.
    pub(crate) fn last_look(&self, shown: Option<&Frame>, cancelled: &dyn Fn() -> bool) -> Result<bool> {
        if self.is_marked() {
            // Whoever looked last found it, a step or the live page. An answer made from an older picture knew nothing of it, and can
            // have it half way in
            let found = lock(&self.brought).0.as_ref().and_then(|l| l.found);
            if found.is_some_and(|t| shown.is_some_and(|g| g.at() < t)) {
                self.no_switcher()?;
                return Err(Error::new(Code::ProtectedScreen, HIDDEN));
            }
            return Ok(false);
        }
        let stood = {
            let b = lock(&self.brought);
            b.0.as_ref().filter(|l| l.at.elapsed() < OURS).map(|l| l.stood.clone())
        };
        let mut moves = false;
        if let (Some(g), Some(stood)) = (shown, stood)
            && stood.is_none_or(|s| share(&s, g) >= 0.02)
        {
            moves = self.past_a_fade(g, cancelled);
        }
        self.nothing_came_late(cancelled)?;
        // whoever else looked may have found it
        self.no_switcher()?;
        if self.spotlight.load(SeqCst) {
            return Err(Error::new(Code::ProtectedScreen, HIDDEN));
        }
        if let (Some(g), Some(l)) = (shown, &mut lock(&self.brought).0) {
            l.stood = Some(g.clone());
        }
        Ok(moves)
    }

    /// Waits until the screen rests, or for a picture that is so much later than `g` that nothing is half way in both. False: it
    /// rests, or only a part of it moves.
    fn past_a_fade(&self, g: &Frame, cancelled: &dyn Fn() -> bool) -> bool {
        while let Some(f) = self.eyes.latest().filter(|_| !cancelled()) {
            if f.at().saturating_duration_since(g.at()) >= FADE {
                return share(g, &f) >= WHOLE;
            }
            // pictures are up to 0.16 s old when they get here, so a young one alone says nothing
            if f.at().elapsed() >= 2 * QUIET || self.eyes.newer(f.id(), QUIET).is_none() {
                return false;
            }
        }
        false
    }
}
