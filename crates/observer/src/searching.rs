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

/// Spotlight's field, as our own typing showed it.
pub struct Field {
    /// The picture with the words in it, and all places where they stood apart from the result that was chosen.
    typed: Frame,
    places: Vec<Rect>,
    /// Where none could be read: the shape of a field at the bottom.
    shape: Option<Rect>,
}

/// Letters and digits alone.
pub(crate) fn plain(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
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

/// The same picture at two places, with what lies closely around them.
fn looks_alike(a: Thumb, r: Rect, b: Thumb, s: Rect) -> bool {
    let at = |t: &Thumb, x: i32, y: i32| (x >= 0 && y >= 0 && (x as usize) < t.width && (y as usize) < t.height).then(|| t.px[y as usize * t.width + x as usize] as i32);
    let cell = |v: f32| (v / 8.0).round() as i32;
    let (w, h, out) = (cell(r.w).max(1), cell(r.h).max(1), cell(r.h * 0.6).max(1));
    let (mut n, mut off, mut far) = (0, 0, 0);
    for y in -out..h + out {
        for x in -out..w + out {
            if let (Some(p), Some(q)) = (at(&a, cell(r.x) + x, cell(r.y) + y), at(&b, cell(s.x) + x, cell(s.y) + y)) {
                n += 1;
                off += (p - q).abs();
                far += ((p - q).abs() > 40) as i32;
            }
        }
    }
    n > 0 && off < 10 * n && far * 20 < n
}

/// The strips along both sides, which no result and no field covers, look as before: Spotlight's ground is the blurred wallpaper,
/// that of an app its own colour. Only down to the middle, as a keyboard can come or go below.
pub(crate) fn same_ground(a: Thumb, b: Thumb) -> bool {
    let (w, h) = (a.width, a.height);
    if (w, h) != (b.width, b.height) || w < 8 || h < 16 {
        return false;
    }
    let all = (h / 12..h / 2).flat_map(|y| [y * w + 1, y * w + w - 2]);
    let (n, same) = all.fold((0, 0), |(n, s), i| (n + 1, s + ((a.px[i] as i32 - b.px[i] as i32).abs() <= 12) as usize));
    same * 5 >= n * 4
}

/// How Spotlight looked when an app was opened from it: its ground along both sides, and where its field stood. None: above a
/// keyboard, where nobody looks for it.
pub struct Ground {
    size: (usize, usize),
    px: Vec<u8>,
    top: Option<f32>,
}

/// The same strips as `same_ground`.
fn sides(t: Thumb) -> Vec<u8> {
    let (w, h) = (t.width, t.height);
    if w < 8 || h < 16 || t.px.len() < w * h {
        return Vec::new();
    }
    (h / 12..h / 2).flat_map(|y| [t.px[y * w + 1], t.px[y * w + w - 2]]).collect()
}

impl Unit {
    /// Only of a picture in which our own search stood in its field, right before its result was pressed,
    /// and only once that has led out of it.
    pub(crate) fn note_ground(&self, f: &Frame) {
        let t = Thumb::of(&**f);
        let (px, (share, top)) = (sides(t), vision::wide_field(t));
        if !px.is_empty() && t.height > t.width {
            *lock(&self.ground) = Some(Ground { size: (t.width, t.height), px, top: (share >= 0.9).then_some(top) });
        }
    }

    /// Spotlight's field at its place, over its own ground, the blurred wallpaper. A page of an app looks like this only if it
    /// has such a field at the same height and the wallpaper is of one colour, the same as the page. False also where nobody has
    /// seen Spotlight yet. A turned picture is judged as it came, too.
    pub(crate) fn like_spotlight(&self, f: &Frame) -> bool {
        crate::byhand::ways(f).any(|f| self.on_its_ground(&f))
    }

    fn on_its_ground(&self, f: &Frame) -> bool {
        let t = Thumb::of(&**f);
        let top = {
            let g = lock(&self.ground);
            let Some(g) = g.as_ref().filter(|g| g.size == (t.width, t.height)) else { return false };
            let px = sides(t);
            let same = px.iter().zip(&g.px).filter(|(a, b)| a.abs_diff(**b) <= 12).count();
            if px.len() != g.px.len() || same * 5 < px.len() * 4 {
                return false;
            }
            g.top
        };
        let (share, at) = vision::wide_field(t);
        share >= 0.9 && top.is_none_or(|t| (at - t).abs() < 0.006)
    }

    /// It may still be open. For an input that may open it, `input_begins` sets the mark, and nothing earlier does: a look
    /// in between would take it down again.
    pub fn spotlight_opens(&self) {
        let _b = lock(&self.before_it);
        self.spotlight.store(true, SeqCst);
        *lock(&self.searched) = None;
    }

    /// The one place that opens the way out again, for every tool and everybody who looks: what a step takes for proof that
    /// something else shows is not enough as long as the field is there. False: everything stays shut. `told`: the phone itself
    /// said which app is in front.
    #[must_use]
    pub fn spotlight_gone(&self, told: bool) -> bool {
        if !told && self.eyes.state() != VideoState::Black && let Some(f) = self.eyes.latest() && self.field_shows(&f).unwrap_or(Some(true)) == Some(true) {
            return false;
        }
        let mut b = lock(&self.before_it);
        self.proven(&mut b);
        b.frame = None;
        self.private.store(false, SeqCst);
        true
    }

    /// `f` has the words `text` in the field. `chosen`: the result that was tapped, which has them, too.
    pub(crate) fn field_at(&self, f: &Frame, text: &str, chosen: Rect) -> Result<()> {
        let word = plain(text);
        let holds = |l: &TextLine| {
            let t = plain(&l.text);
            !t.is_empty() && (t.starts_with(&word) || t.chars().count() >= 3 && (word.starts_with(&t) || word.ends_with(&t)))
        };
        let places: Vec<Rect> = self.read(f)?.iter().filter(|l| !word.is_empty() && holds(l) && l.bounds.iou(&chosen) < 0.3).map(|l| l.bounds).collect();
        let (w, h) = (f.planes().width, f.planes().height);
        let shape = match vision::wide_field(Thumb::of(&**f)) {
            (share, top) if places.is_empty() && share >= 0.9 && h > w => {
                let pt = vision::point_scale(w, h);
                // as high as its words would be, in its middle
                Some(Rect::new(0.1 * w as f32, top * h as f32 + 14.0 * pt, 0.8 * w as f32, 17.0 * pt))
            },
            _ => None,
        };
        *lock(&self.field) = (!places.is_empty() || shape.is_some()).then(|| Field { typed: f.clone(), places, shape });
        Ok(())
    }

    /// Whether Spotlight's field is in this picture: something stands in it, these words or the grey "Search", and what lies
    /// around it is as it was. An app can have a field at the same place, but not over the same ground. None: nobody knows where
    /// it was.
    pub(crate) fn field_shows(&self, f: &Frame) -> Result<Option<bool>> {
        let Some((typed, places, shape)) = lock(&self.field).as_ref().map(|s| (s.typed.clone(), s.places.clone(), s.shape)) else { return Ok(None) };
        let (p, q) = (f.planes(), typed.planes());
        if (p.width, p.height) != (q.width, q.height) {
            return Ok(Some(false));
        }
        let (old, new) = (Thumb::of(&*typed), Thumb::of(&**f));
        let changed = vision::changed_boxes(old, new);
        let (w, h) = (p.width as f32, p.height as f32);
        let as_it_was = |x: f32, y: f32, high: f32| {
            let r = Rect::new(x, y, w * 0.8, high).intersect(&Rect::new(0.0, 0.0, w, h));
            r.area() > 0.0 && changed.iter().map(|c| c.intersect(&r).area()).sum::<f32>() < 0.5 * r.area()
        };
        // the field itself, and the ground on one side of it: on the other its results came and went
        let stands = |r: &Rect| {
            let (x, y) = ((r.x - 1.5 * r.h).max(0.0), r.center().1);
            as_it_was(x, y - 1.1 * r.h, 2.2 * r.h) && (as_it_was(x, y - 2.4 * r.h, r.h) || as_it_was(x, y + 1.4 * r.h, r.h))
        };
        if shape.is_some_and(|s| stands(&s)) {
            return Ok(Some(true));
        }
        let all = self.read(f)?;
        for place in places {
            if stands(&place) && !self.field_is_missing(f, &all, &[place])? {
                return Ok(Some(true));
            }
            // or it has moved, words and all
            if all.iter().any(|l| (l.bounds.x - place.x).abs() < place.h * 0.3 && (l.bounds.h / place.h - 1.0).abs() < 0.15 && looks_alike(old, place, new, l.bounds)) {
                return Ok(Some(true));
            }
        }
        // With the keyboard gone the field goes down to the edge, and may be empty then. Any field there and any keyboard is
        // reason enough, unless the ground is another one
        let field = || h > w && vision::wide_field(new).0 >= 0.9;
        Ok(Some(same_ground(old, new) && (field() || vision::keyboard(&p).is_some())))
    }

    /// Always with the lock of `before_it`, as an input sets the mark under it.
    fn proven(&self, _b: &mut Before) {
        *lock(&self.searched) = None;
        *lock(&self.field) = None;
        self.bad_link.store(false, SeqCst);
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
        *lock(&self.field) = Some(Field { typed: typed.clone(), places: places.clone(), shape: None });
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
    /// and that proves nothing. Every view goes through here, the live page's as well.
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
        if s.tapped && f.id() > s.typed.id() && share(&s.typed, f) >= 0.3 && self.field_is_missing(f, &all, &s.places)? && self.field_shows(f)? != Some(true) {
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
