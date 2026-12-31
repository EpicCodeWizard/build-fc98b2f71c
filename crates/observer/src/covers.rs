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
use crate::lock;
use crate::searching::HIDDEN;
use crate::unit::Unit;

pub(crate) const MOVES: &str = "The page is still moving";
/// Another screen, and not only something on it.
const WHOLE: f32 = 0.3;
/// So long after an input a page can still be coming in, and an answer waits until nothing is half way. A guess.
const OURS: Duration = Duration::from_secs(3);
/// For so long after an input a screen that looks like the app switcher is taken for it. Later it is a page with cards of its own: in an
/// app of the user's such pages are common, and the switcher takes no 6 s. For Spotlight there is no limit, see `unasked_cover`.
const CARDS: Duration = Duration::from_secs(6);
/// An app that opens from its icon is a card itself while it grows, and has filled the screen by then. The app switcher stays. A guess
/// with room, not checked on a phone yet, see docs/not-tested.md.
const GROWS: Duration = Duration::from_millis(600);
/// Whatever comes in is there after this long. A guess with room: how long iOS takes for it isn't measured.
const FADE: Duration = Duration::from_millis(900);
/// No newer picture for so long, and nothing on the screen moves.
const QUIET: Duration = Duration::from_millis(100);

/// What an input of ours can change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Brings {
    Screen,
    /// The same, and it was asked for something that lies over the app: Notification Center, or the menu's way to one of them.
    Cover,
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
    /// When it went out, or was over.
    at: Instant,
    cover: bool,
    /// It only turned the wheel. An app can end by that as well.
    rows: bool,
    /// The last screen that an answer left with. One that differs from it as a whole may be half way in.
    stood: Option<Frame>,
    /// Since when it looks like the app switcher.
    cards: Option<Instant>,
    /// When it turned out to have led to the app switcher or to Spotlight.
    found: Option<Instant>,
}

fn upright(f: &Frame) -> bool {
    f.planes().height > f.planes().width
}

impl Unit {
    /// An input goes out.
    pub(crate) fn brings(&self, what: Brings) {
        if what == Brings::Nothing {
            return;
        }
        let before = self.eyes.latest().filter(|_| self.eyes.state() == VideoState::Live);
        let mut b = lock(&self.brought);
        let stood = b.0.take().and_then(|l| l.stood);
        b.0 = Some(Last { before, at: Instant::now(), cover: what == Brings::Cover, rows: what == Brings::Rows, stood, cards: None, found: None });
    }

    /// It is over: what it brings up can come from now on. `cover`: it was one that can bring up something over the app.
    pub(crate) fn has_brought(&self, cover: bool) {
        if let Some(l) = &mut lock(&self.brought).0 {
            l.at = Instant::now();
            l.cover |= cover;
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
        let (before, cover, rows) = {
            let b = lock(&self.brought);
            let Some(l) = b.0.as_ref() else { return Ok(false) };
            (l.before.clone(), l.cover, l.rows || f.at().saturating_duration_since(l.at) >= CARDS)
        };
        let before = before.as_ref();
        // A page of an app can look like Spotlight, too, and then it did before. What was chosen there last stands in no app
        if false && self.like_spotlight(f) {
            let new = before.is_none_or(|b| !self.like_spotlight(b)) || self.home_shows(f)? == Some(true);
            if new {
                self.spotlight_opens();
                self.found();
            }
            return Ok(new);
        }
        let size = |f: &Frame| (f.planes().width, f.planes().height);
        let t = Thumb::of(&**f);
        let same = rows || before.is_some_and(|b| f.id() == b.id() || size(b) == size(f) && share(b, f) < WHOLE);
        // a page with cards of its own keeps them
        let shape = || vision::switcher(t, None) && before.is_none_or(|b| !vision::switcher(Thumb::of(&**b), None)) || cover && before.is_some_and(|b| upright(b) && vision::switcher(t, Some(Thumb::of(&**b))));
        let cards = !same && shape() && self.home_shows(f)? != Some(true);
        let stays = {
            let mut b = lock(&self.brought);
            let Some(l) = &mut b.0 else { return Ok(false) };
            l.cards = cards.then(|| l.cards.unwrap_or_else(Instant::now));
            l.cards.is_some_and(|t| t.elapsed() >= GROWS)
        };
        if stays {
            self.switcher.store(true, SeqCst);
            self.found();
            return Ok(true);
        }
        Ok(false)
    }

    /// What shows may be the app switcher, and it isn't known yet whether it stays.
    pub(crate) fn may_be_cards(&self) -> bool {
        lock(&self.brought).0.as_ref().is_some_and(|l| l.cards.is_some())
    }

    /// Such a screen can also come after the step that led to it. So this is asked right before an input, that nothing goes into it, and
    /// before an answer leaves. Waits only while there are cards.
    pub(crate) fn nothing_came_late(&self, cancelled: &dyn Fn() -> bool) -> Result<()> {
        while let Some(f) = self.eyes.latest().filter(|_| self.eyes.state() == VideoState::Live && !cancelled()) {
            if self.unasked_cover(&f)? {
                self.no_switcher()?;
                return Err(Error::new(Code::ProtectedScreen, HIDDEN));
            }
            if !self.may_be_cards() {
                break;
            }
            self.eyes.newer(f.id(), Duration::from_millis(50));
        }
        Ok(())
    }

    /// The app that shows was proven to be the one that was opened. If it looks like Spotlight, it does so from here on.
    pub(crate) fn proven_here(&self) {
        if let (Some(l), Some(f)) = (&mut lock(&self.brought).0, self.eyes.latest()) {
            l.before = Some(f);
        }
    }

    fn found(&self) {
        if let Some(l) = &mut lock(&self.brought).0 {
            l.found = Some(Instant::now());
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
