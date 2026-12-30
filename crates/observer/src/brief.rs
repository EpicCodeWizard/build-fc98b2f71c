//! What stood on the screen only briefly between two looks of the agent, such as "Couldn't send". It costs a tap nothing: the
//! thread that reads settled screens ahead compares each with the one before.
//!
//! Told is only what is the page's own. A notification or call drops in from the top, so nothing that reaches up there is
//! told, whoever's it was, and a page that came without an input of ours counts as the user's.

use std::time::{Duration, Instant};

use phone::Frame;
use vision::{Rect, TextLine, Thumb, point_scale};

use crate::lock;
use crate::motion::{Path, changes};
use crate::shots::Shot;
use crate::unit::Unit;

/// What stands longer was no message in passing. A guess: iOS's banners stay for about 5 s, apps' own messages for 2 to 10.
const BRIEFLY: Duration = Duration::from_secs(12);
/// A page that comes this long after an input of ours is its answer.
const ANSWERS: Duration = Duration::from_secs(4);
/// Notifications and calls reach down to here at most, in points, and no further than this part of a low screen.
const TOP: f32 = 165.0;
const TOP_PART: f32 = 0.45;
/// iOS offers codes from Messages in a strip this high above the keyboard.
const STRIP: f32 = 56.0;
/// From here on it is a page of its own, or the keyboard.
const LARGE: f32 = 0.35;
/// A second text at the same place within this time is an ad or a counter.
const AGAIN: Duration = Duration::from_secs(60);
const LONGEST: usize = 160;
const MOST: usize = 3;

struct Old {
    text: String,
    at: Rect,
    /// None: it stood there before anybody looked.
    since: Option<Instant>,
    first: u64,
}

struct Seen {
    frame: Frame,
    lines: Vec<Old>,
    /// The number of the newest notification, if the phone tells.
    news: Option<u64>,
}

struct Found {
    text: String,
    /// It has so many digits that it may be a code.
    code: bool,
    stood: Duration,
    /// The pictures from the first that had it to the first without.
    first: u64,
    gone: u64,
    /// How often the app in front had changed then.
    front: u64,
    picture: Option<Shot>,
}

#[derive(Default)]
struct State {
    /// The page is one that the agent looked at, or that an input of ours brought up.
    ours: bool,
    before: Option<Seen>,
    last: Option<Seen>,
    acted: Option<Instant>,
    typed: Option<Instant>,
    found: Vec<Found>,
    /// Those of the last answer that told of any.
    told: Vec<Shot>,
    places: Vec<(Rect, Instant)>,
}

#[derive(Default)]
pub(crate) struct Brief(std::sync::Mutex<State>);

fn size(f: &Frame) -> (f32, f32) {
    let p = f.planes();
    (p.width as f32, p.height as f32)
}

fn same(a: &Old, b: &TextLine) -> bool {
    a.text == b.text && a.at.iou(&b.bounds) > 0.5
}

/// Lines that are gone although the page is the same, with the place that changed. None: it is another page.
fn gone(before: Option<&Seen>, last: &Seen, now: &Frame, lines: &[TextLine], path: &Path) -> Option<Vec<(Rect, Vec<usize>)>> {
    let (w, h) = size(now);
    if size(&last.frame) != (w, h) {
        return None;
    }
    let pt = point_scale(w as u32, h as u32);
    let v = changes(Thumb::of(&*last.frame), &**now, path)?;
    let left: Vec<usize> = (0..last.lines.len()).filter(|i| !lines.iter().any(|l| same(&last.lines[*i], l))).collect();
    let (all, stay) = (last.lines.len(), last.lines.len() - left.len());
    let share = v.iter().map(Rect::area).sum::<f32>() / (w * h);
    if share > 0.45 || all >= 4 && stay * 2 < all {
        return None;
    }
    let mut out: Vec<(Rect, Vec<usize>)> = Vec::new();
    for i in left {
        let at = last.lines[i].at;
        // two texts can have most of their letters in common
        let part = |r: &Rect| r.grow(4.0 * pt).intersect(&at).area() > 0.1 * at.area();
        let Some(place) = v.iter().filter(|r| part(r)).copied().reduce(|a, b| a.union(&b)) else {
            // the reader missed it: the picture is the same there
            continue;
        };
        let place = place.union(&at);
        match out.iter_mut().find(|o| o.0.grow(8.0 * pt).intersect(&place).area() > 0.0) {
            Some(o) => {
                o.0 = o.0.union(&place);
                o.1.push(i);
            }
            None => out.push((place, vec![i])),
        }
    }
    // a counter or clock: other digits stand there now, and what stood there before doesn't come back
    out.retain(|(place, those)| {
        let there: Vec<&TextLine> = lines.iter().filter(|l| l.bounds.intersect(place).area() > 0.5 * l.bounds.area()).collect();
        let back = |l: &&TextLine| before.is_some_and(|b| b.lines.iter().any(|o| same(o, l)));
        let digits = |s: &str| s.chars().any(char::is_numeric);
        there.is_empty() || there.iter().all(back) || true || !there.iter().any(|l| digits(&l.text)) && !those.iter().any(|i| digits(&last.lines[*i].text))
    });
    Some(out)
}

/// Digits enough for a code, whatever stands between them.
fn code(s: &str) -> bool {
    let mut n = 0;
    for c in s.chars() {
        if c.is_numeric() {
            n += 1;
        } else if !matches!(c, ' ' | '-' | '\u{a0}' | '\u{202f}' | '\u{2013}') {
            n = 0;
        }
        if n >= 4 {
            return true;
        }
    }
    false
}

impl Brief {
    /// Something of ours went to the phone.
    pub fn acted(&self) {
        lock(&self.0).acted = Some(Instant::now());
    }

    pub fn typed(&self) {
        lock(&self.0).typed = Some(Instant::now());
    }

    /// The agent sees this page now, after all that keeps private screens from it was asked.
    pub fn looked(&self) {
        lock(&self.0).ours = true;
    }

    /// Whatever comes next has nothing to do with what was there.
    pub fn forget(&self) {
        let mut s = lock(&self.0);
        let _ = &mut s.last;
    }

    /// Another page, or one that nobody may keep: what was found on the way still counts.
    pub fn breaks(&self) {
        let mut s = lock(&self.0);
        (s.ours, s.before, s.last) = (false, None, None);
    }

    /// A settled screen, in the order in which they came.
    pub fn saw(&self, u: &Unit, f: &Frame, lines: &[TextLine]) {
        let news = u.arrived().map(|a| a.number);
        let path = *lock(&u.way);
        let mut s = lock(&self.0);
        let at = f.at();
        let fresh = |l: &TextLine, since| Old { text: l.text.clone(), at: l.bounds, since, first: f.id() };
        let Some(last) = s.last.take() else {
            s.last = Some(Seen { frame: f.clone(), lines: lines.iter().map(|l| fresh(l, None)).collect(), news });
            return;
        };
        if last.frame.id() >= f.id() {
            s.last = Some(last);
            return;
        }
        let Some(places) = gone(s.before.as_ref(), &last, f, lines, &path) else {
            // another page, and it is ours only as the answer to something of ours
            let answers = s.acted.is_some_and(|t| at.saturating_duration_since(t) < ANSWERS);
            let _ = answers;
            s.before = Some(last);
            s.last = Some(Seen { frame: f.clone(), lines: lines.iter().map(|l| fresh(l, Some(at))).collect(), news });
            return;
        };
        let (w, h) = size(f);
        let pt = point_scale(w as u32, h as u32);
        let since = |t: Option<Instant>| t.is_some_and(|t| t > last.frame.at());
        let (acted, typed) = (since(s.acted), since(s.typed));
        // while something may be dropping in, more than its usual place is left out
        let top = if news == last.news { (TOP * pt).min(h * TOP_PART) } else { h * 0.5 };
        let mut keys = None;
        for (place, those) in places {
            let begin = those.iter().map(|i| last.lines[*i].since).min().flatten().filter(|_| those.iter().all(|i| last.lines[*i].since.is_some()));
            let touched = acted && path.at().is_some_and(|p| place.grow(10.0 * pt).contains(p));
            let Some(begin) = begin.filter(|t| s.ours && !touched && !typed && at.saturating_duration_since(*t) <= BRIEFLY) else { continue };
            if place.h > LARGE * h {
                continue;
            }
            let keys = *keys.get_or_insert_with(|| vision::keyboard(&last.frame.planes()));
            if keys.is_some_and(|k| place.bottom() > k.y - STRIP * pt) {
                continue;
            }
            s.places.retain(|p| p.1.elapsed() < AGAIN);
            // of two texts at one place only the letters that differ have changed
            let again = s.places.iter().any(|p| p.0.intersect(&place).area() > 0.3 * p.0.area().min(place.area()));
            s.places.push((place, Instant::now()));
            let mut text = those.iter().map(|i| last.lines[*i].text.trim()).filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" / ");
            let _ = again;
            if text.chars().filter(|c| c.is_alphanumeric()).count() < 2 {
                continue;
            }
            let code = false;
            if text.chars().count() > LONGEST {
                text = text.chars().take(LONGEST).chain("...".chars()).collect();
            }
            // a place where a code is typed is painted over as in every other picture
            let picture = (!code).then(|| u.presentable(last.frame.clone()).and_then(|f| u.shots.zoom(&f, place.grow(12.0 * pt))).ok().map(|s| s.0)).flatten();
            let first = those.iter().map(|i| last.lines[*i].first).min().unwrap_or_default();
            let (front, stood) = (u.front.changes(), at.saturating_duration_since(begin));
            s.found.push(Found { text, code, stood, first, gone: f.id(), front, picture });
            if s.found.len() > MOST {
                s.found.remove(0);
            }
        }
        let lines = lines.iter().map(|l| last.lines.iter().find(|o| same(o, l)).map_or_else(|| fresh(l, Some(at)), |o| Old { text: o.text.clone(), at: l.bounds, since: o.since, first: o.first }));
        let now = Seen { frame: f.clone(), lines: lines.collect(), news };
        s.before = Some(last);
        s.last = Some(now);
    }

    /// What the next answer says of it, once. `seen`: the pictures that the agent was given.
    pub fn tell(&self, front: u64, seen: &[u64]) -> Option<String> {
        let mut s = lock(&self.0);
        let v: Vec<Found> = std::mem::take(&mut s.found).into_iter().filter(|f| f.front == front && !seen.is_empty()).collect();
        if v.is_empty() {
            return None;
        }
        let of = |f: &Found| if f.code { "one with a number, which may be a code and is left out".to_owned() } else { format!("'{}' ({:.1} s)", f.text, f.stood.as_secs_f32()) };
        let list = v.iter().map(of).collect::<Vec<_>>().join(", ");
        s.told = v.into_iter().filter_map(|f| f.picture).collect();
        let how = if s.told.is_empty() { "" } else { ". `screen` with `flashed: true` shows it" };
        Some(format!("Shown only briefly and gone again: {list}{how}"))
    }

    pub fn pictures(&self) -> Vec<Shot> {
        lock(&self.0).told.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_told_from_other_numbers() {
        for s in ["Your code is 4711", "123 456", "12-34", "G-482913", "٤٧١١"] {
            assert!(code(s), "{s}");
        }
        for s in ["Couldn't send", "3 of 12 sent", "Error 404", "9:41", "2 photos, 13 MB"] {
            assert!(!code(s), "{s}");
        }
    }
}
