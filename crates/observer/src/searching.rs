//! How much of an open Spotlight may go out, in any form and to any tool. It shows contacts, messages, mails and the user's
//! own searches. The mark that it is open outlives the call, until the Home Screen or an app is proven to show.

use std::sync::atomic::Ordering::SeqCst;

use phone::{Frame, VideoState};
use proto::Result;
use vision::{Rect, TextLine, Thumb};

use crate::exec::{APP_ROW, share};
use crate::lock;
use crate::unit::Unit;

pub(crate) const HIDDEN: &str = "Spotlight is open and shows the user's suggestions and searches, so no picture or text of it is given. `type` what you look for, then its upper part is shown, or leave with `home`";

pub(crate) const UPPER: &str = "Spotlight is open. Only its upper part is given, as further down it has private things: `type` something else, tap a result up there, or leave with `home`. Scrolling shows no more of it; the rest is for the user to look at";

/// For Spotlight to begin to come in after any input, whoever sent it. A guess with room: normally it does at once.
pub(crate) const LATE: std::time::Duration = std::time::Duration::from_secs(2);

/// How much of a picture may go out.
pub(crate) enum Part {
    All,
    /// Words of this client stand in the field: down to where the row of an app can stand.
    Upper(Rect),
    /// Nothing typed, or the results have moved since: private rows can stand right below the field.
    Nothing,
}

/// What a client typed into Spotlight.
#[derive(Clone)]
pub struct Searched {
    who: u64,
    /// The screen after it, and all places where the words stood: the field is one of them.
    typed: Frame,
    places: Vec<Rect>,
    /// Something was tapped since.
    tapped: bool,
    /// The last picture in which the field was missing.
    missed: Option<Frame>,
}

/// The screen from before what may have opened Spotlight.
#[derive(Default)]
pub struct Before {
    /// Proven not to be Spotlight.
    pub(crate) frame: Option<Frame>,
    /// The input after it has been sent. Until then the same screen proves nothing, as it may still open.
    pub(crate) done: bool,
    /// Counts the inputs. `screen` looks while others act, and what it saw before one of them says nothing after it.
    inputs: u64,
}

/// What an input that may open Spotlight is sent to.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Opens {
    /// A Home Screen, so the screen from right before it tells whether it did.
    Home,
    /// Whatever an earlier input left, which was not known when the action began. If that is an app by now, nothing opens.
    Unsure,
    /// Anything: it is Spotlight's own key. From an app nothing but another proof takes the mark down again.
    Key,
}

impl Unit {
    /// It may still be open. For an input that may open it, `input_begins` sets the mark, and nothing earlier does: a look
    /// in between would take it down again.
    pub fn spotlight_opens(&self) {
        let _b = lock(&self.before_it);
        self.spotlight.store(true, SeqCst);
        *lock(&self.searched) = None;
    }

    /// Something else is proven to show.
    pub fn spotlight_gone(&self) {
        let mut b = lock(&self.before_it);
        self.proven(&mut b);
        b.frame = None;
    }

    /// Always with the lock of `before_it`, as an input sets the mark under it.
    fn proven(&self, _b: &mut Before) {
        *lock(&self.searched) = None;
        self.spotlight.store(false, SeqCst);
    }

    /// Right before each input.
    pub(crate) fn input_begins(&self, opens: Option<Opens>) {
        let latest = opens.and_then(|_| self.eyes.latest());
        let mut b = lock(&self.before_it);
        b.inputs += 1;
        b.done = false;
        let Some(o) = opens else { return };
        // Only while the mark is down, as the screen has to be proven: one with Spotlight half open would be found
        // unchanged later. An action with many inputs compares each with the screen right before it
        match (self.spotlight.load(SeqCst), o, b.frame.is_some()) {
            // up already, or an app: nothing changes
            (true, Opens::Unsure, _) | (false, Opens::Unsure, false) => return,
            (true, ..) | (false, Opens::Key, false) => {}
            _ if latest.is_some() => b.frame = latest,
            _ => {}
        }
        self.spotlight.store(true, SeqCst);
        *lock(&self.searched) = None;
    }

    /// The screen that is proven to show before an input.
    pub(crate) fn screen_before(&self, f: Option<Frame>) {
        let mut b = lock(&self.before_it);
        (b.frame, b.done) = (f, false);
    }

    pub(crate) fn searched_for(&self, who: u64, typed: Frame, places: Vec<Rect>) {
        *lock(&self.searched) = Some(Searched { who, typed, places, tapped: false, missed: None });
    }

    /// Something other than typing was sent. Only a tap and Return open a result. Whatever else it was may have moved the
    /// private rows up, and the field away from where it is looked for: until the next typing nothing is given then.
    pub(crate) fn acted_in_spotlight(&self, opens: bool) {
        let mut s = lock(&self.searched);
        if opens {
            if let Some(s) = &mut *s {
                (s.tapped, s.missed) = (true, None);
            }
        } else {
            *s = None;
        }
    }

    /// `rested`: the screen has come to rest since the last input. Until then the Home Screen may show for a moment more,
    /// and that proves nothing.
    pub(crate) fn spotlight_part(&self, f: &Frame, who: u64, rested: bool) -> Result<Part> {
        if !self.spotlight.load(SeqCst) {
            return Ok(Part::All);
        }
        if self.eyes.state() == VideoState::Black {
            return Ok(Part::Nothing);
        }
        let n = lock(&self.before_it).inputs;
        let all = self.read(f)?;
        let p = f.planes();
        let (w, h) = (p.width as f32, p.height as f32);
        if rested && self.as_before(f) {
            // what was sent has opened nothing. The names of the apps alone would not do: with Spotlight pulled half open
            // they can still be read, and on a phone a fast turn of the wheel left 27% of the Home Screen different
            let mut b = lock(&self.before_it);
            if b.inputs != n {
                return Ok(Part::Nothing);
            }
            // the screen stays known: the running action may go on there
            self.proven(&mut b);
            return Ok(Part::All);
        }
        let Some(s) = lock(&self.searched).clone() else { return Ok(Part::Nothing) };
        if s.tapped && f.id() > s.typed.id() && share(&s.typed, f) >= 0.3 && self.field_is_missing(f, &all, &s.places)? {
            // one reading can miss it. Two pictures of a screen at rest, each read for itself, don't
            match &s.missed {
                Some(m) if m.id() == f.id() => {}
                Some(m) if share(m, f) < 0.05 => {
                    let mut b = lock(&self.before_it);
                    if b.inputs != n {
                        return Ok(Part::Nothing);
                    }
                    self.proven(&mut b);
                    b.frame = None;
                    return Ok(Part::All);
                }
                _ => {
                    if let Some(s) = &mut *lock(&self.searched) {
                        s.missed = Some(f.clone());
                    }
                }
            }
            return Ok(Part::Nothing);
        }
        let upper = Rect::new(0.0, 0.0, w, ((APP_ROW + 20.0) * vision::point_scale(p.width, p.height)).min(h));
        // a tap can unfold or clear something: the rows up there have to be those that came with the typing
        let other = || vision::changed_boxes(Thumb::of(&*s.typed), Thumb::of(&**f)).iter().map(|r| r.intersect(&upper).area()).sum::<f32>() > upper.area() * 0.05;
        Ok(if who != s.who || s.tapped && other() { Part::Nothing } else { Part::Upper(upper) })
    }

    /// The screen from before what may have opened Spotlight still shows, small things aside.
    pub(crate) fn as_before(&self, f: &Frame) -> bool {
        let b = {
            let b = lock(&self.before_it);
            b.frame.clone().filter(|_| b.done)
        };
        b.is_some_and(|b| b.id() == f.id() || share(&b, f) < 0.1)
    }

    /// Whether no text stands where the field was. It keeps its place, whatever is in it: other words, or the grey
    /// "Search". A picture without any text says nothing.
    fn field_is_missing(&self, f: &Frame, all: &[TextLine], places: &[Rect]) -> Result<bool> {
        let at = |v: &[TextLine], p: &Rect| v.iter().any(|l| (l.bounds.x - p.x).abs() < p.h * 0.5 && (l.bounds.center().1 - p.center().1).abs() < p.h * 0.6);
        if all.is_empty() || places.iter().any(|p| at(all, p)) {
            return Ok(false);
        }
        let w = f.planes().width as f32;
        for p in places {
            let row = Rect::new(0.0, (p.y - p.h).max(0.0), w, p.h * 3.0);
            if at(&self.reader().read_again(f, row).map_err(crate::unit::unreadable)?, p) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The field was missing in one picture, and another one has to say so, too.
    pub(crate) fn wants_another_look(&self) -> bool {
        self.spotlight.load(SeqCst) && lock(&self.searched).as_ref().is_some_and(|s| s.missed.is_some())
    }
}
