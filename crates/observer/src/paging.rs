//! Going through pages, as plans: `back` by a visible arrow, and `go` by labels. A tap is sent once, and only what the
//! two screens before and after it prove counts as a new page.

use proto::Region;
use vision::{Chevron, Found, Rect, TextLine, TextQuery};

use crate::align::{Item, key};
use crate::exec::consents;
use crate::pick;

/// A screen at rest, in native pixels.
#[derive(Clone, Debug)]
pub struct Page<'a> {
    pub lines: &'a [TextLine],
    pub size: (f32, f32),
    /// Pixels per point.
    pub pt: f32,
    /// Only looked for at the top.
    pub arrows: &'a [Chevron],
    /// Switches, as boxes.
    pub switches: &'a [Rect],
    /// Labels drawn in red, as boxes.
    pub red: &'a [Rect],
    /// What changed since the screen before, without the pointer. Empty: nothing.
    pub changed: &'a [Rect],
    /// The phone's own language is written from the right. The page's text counts first.
    pub rtl: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Change {
    Nothing,
    /// The same page: something in it is on, open or marked now.
    Same,
    /// A box came up over the page: a sheet, a menu or a question.
    Box(Rect),
    New,
    /// Something changed, and what it is can't be told.
    Unsure,
}

/// Written from the right: most of the lines that have letters. None: a mixture.
pub fn from_right(lines: &[TextLine], hint: bool) -> Option<bool> {
    let right = |c: char| matches!(c, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{feff}');
    let (mut all, mut n) = (0, 0);
    for l in lines {
        let (r, a) = l.text.chars().filter(|c| c.is_alphabetic()).fold((0, 0), |(r, a), c| (r + right(c) as u32, a + 1));
        if a > 1 {
            all += 1;
            n += (r * 2 > a) as u32;
        }
    }
    match (n, all) {
        (_, 0..3) => Some(hint),
        _ if n * 5 >= all * 3 => Some(true),
        _ if n * 5 <= all => Some(false),
        _ => None,
    }
}

impl Page<'_> {
    /// Down to here a page has its title and its arrow.
    fn top(&self) -> f32 {
        (0.2 * self.size.1).max(110.0 * self.pt)
    }

    fn clock(&self) -> Option<&TextLine> {
        self.lines.iter().find(|l| l.bounds.center().1 < 60.0 * self.pt && l.text.chars().filter(char::is_ascii_digit).count() >= 3 && l.text.contains(':') && l.text.chars().count() <= 8)
    }

    /// The bar's title, or the large one under it. The word beside the arrow names the page before.
    pub fn title(&self) -> Option<&TextLine> {
        let under = self.clock().map_or(12.0 * self.pt, |c| c.bounds.bottom());
        let beside = |l: &TextLine| {
            self.arrows.iter().any(|a| {
                let gap = if a.left { l.bounds.x - a.bounds.right() } else { a.bounds.x - l.bounds.right() };
                (l.bounds.center().1 - a.bounds.center().1).abs() < 0.6 * a.bounds.h && (-4.0 * self.pt..14.0 * self.pt).contains(&gap)
            })
        };
        let in_bar = |l: &&TextLine| l.bounds.center().1 > under && l.bounds.center().1 < self.top() && !beside(l);
        let middle = self.lines.iter().filter(in_bar).find(|l| (l.bounds.center().0 - 0.5 * self.size.0).abs() < 0.04 * self.size.0);
        // a large title is about twice as high as a row's text
        let large = || self.lines.iter().filter(in_bar).filter(|l| l.bounds.h > 21.0 * self.pt).max_by(|a, b| a.bounds.h.total_cmp(&b.bounds.h));
        middle.or_else(large)
    }

    fn is_title(&self, label: &str) -> bool {
        self.title().is_some_and(|t| key(&t.text) == key(label))
    }

    /// The one arrow that leads back.
    pub fn back_arrow(&self) -> Option<Chevron> {
        let rtl = from_right(self.lines, self.rtl)?;
        let under = self.clock().map_or(0.0, |c| c.bounds.bottom());
        let mut v = self.arrows.iter().filter(|a| {
            let (x, y) = a.bounds.center();
            let outer = if rtl { x > 0.67 * self.size.0 } else { x < 0.33 * self.size.0 };
            // two that point apart turn over a month or a sheet
            let pair = self.arrows.iter().any(|b| b.left != a.left && (b.bounds.center().1 - y).abs() < 10.0 * self.pt);
            a.left != rtl && outer && y > under && y < self.top() && !pair
        });
        v.next().copied().filter(|_| v.next().is_none())
    }

    /// What a tap did, from the screen before it to this one.
    pub fn since(&self, old: &Page) -> Change {
        if self.size != old.size {
            return Change::Unsure;
        }
        if self.changed.is_empty() {
            return Change::Nothing;
        }
        let (w, h) = self.size;
        let whole = self.changed.iter().fold(Rect::default(), |u, r| u.union(r));
        let clock = |p: &Page, l: &TextLine| p.clock().is_some_and(|c| c.bounds == l.bounds);
        let items = |p: &Page| p.lines.iter().filter(|l| !clock(p, l)).map(|l| Item::of(l, true)).collect::<Vec<_>>();
        let (a, b) = (items(old), items(self));
        let at = |v: &[Item], i: &Item, tol: f32| v.iter().any(|o| o.key == i.key && o.in_line(i) && (o.at - i.at).abs() <= tol);
        let tol = 3.0 * self.pt;
        let kept = a.iter().filter(|i| at(&b, i, tol)).count();
        // still there, only further up or down: a part of the page unfolded
        let moved = a.iter().filter(|i| !at(&b, i, tol) && at(&b, i, f32::MAX)).count();
        let fresh: Vec<&Item> = b.iter().filter(|i| !at(&a, i, f32::MAX)).collect();
        let titles = (old.title().map(|t| key(&t.text)), self.title().map(|t| key(&t.text)));
        let renamed = titles.0 != titles.1 && titles.1.is_some();
        if a.len() < 3 && b.len() < 3 {
            // no text to go by
            return if renamed && kept == 0 || whole.h > 0.6 * h && whole.w > 0.8 * w { Change::New } else { Change::Unsure };
        }
        let stays = (kept + moved) as f32 / a.len().max(1) as f32;
        // a short page changes little of the screen, but its title with it
        // one without a title can be as short, but then the arrow has gone with the old one's
        let left = old.back_arrow().is_some() && self.back_arrow().is_none() && titles.0 != titles.1;
        if stays <= 0.35 && (renamed || left || whole.h > 0.45 * h) {
            return Change::New;
        }
        if fresh.is_empty() {
            return if kept * 5 >= a.len() * 4 { Change::Same } else { Change::Unsure };
        }
        // new lines with a place of their own, and none of the old ones in it
        let place = fresh.iter().fold(Rect::default(), |u, i| u.union(&Rect::new(i.across.0, i.at - i.size / 2.0, i.across.1 - i.across.0, i.size)));
        let through = a.iter().filter(|i| at(&b, i, tol) && place.contains(((i.across.0 + i.across.1) / 2.0, i.at))).count();
        if through == 0 && fresh.len() >= 2 && moved == 0 && place.h > 30.0 * self.pt && titles.0 == titles.1 {
            let around = self.changed.iter().filter(|r| !r.intersect(&place).is_empty()).fold(place, |u, r| u.union(r));
            return Change::Box(around);
        }
        if renamed {
            // equal rows under another title: likely another page, but not proven
            return Change::Unsure;
        }
        if stays >= 0.7 || moved * 2 >= a.len() { Change::Same } else { Change::Unsure }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// Once, then wait for the screen to change and to rest.
    Tap(Rect),
    /// Nothing seen yet, or only a part: wait longer for a change, then show the page again.
    Wait,
    /// The same for other words: a caret that blinks is no change.
    Words,
    /// Scroll to this label, then show the page again, whether or not it was found.
    Find(String),
    Done(Outcome),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// So many pages went by; the title of the one that shows now.
    Arrived { pages: u32, title: Option<String> },
    /// `done` labels or pages went well and nothing was sent after them.
    Stopped { done: u32, why: Why },
    /// The last tap was sent, and what it did isn't what was meant, or can't be told.
    Unsure { done: u32, why: Why },
    /// Every label was tapped, and the last one opened a box.
    Opened { pages: u32 },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Why {
    NoArrow,
    /// Not on the page. What comes close.
    Missing(Vec<String>),
    Several(Vec<String>),
    /// The page's title has this name, and no row of it.
    IsTitle,
    Switch,
    Red,
    /// In a box, a button that allows, buys or installs something.
    Consent,
    /// The tap changed nothing.
    NoAnswer,
    /// It did something, but no page opened.
    NoPage,
    /// A box came up instead of the page before.
    Question(Region),
    /// The label asked for is on this page, though not as its title.
    MaybeHere,
}

/// `back`: up to `times` pages, or until a page has this title.
pub struct Back<'a> {
    until: Option<&'a str>,
    times: u32,
    pages: u32,
    tapped: bool,
    waited: bool,
    old: Option<Kept>,
}

/// The screen before a tap.
struct Kept {
    lines: Vec<TextLine>,
    arrows: Vec<Chevron>,
    size: (f32, f32),
    pt: f32,
    rtl: bool,
}

impl Kept {
    fn of(p: &Page) -> Kept {
        Kept { lines: p.lines.to_vec(), arrows: p.arrows.to_vec(), size: p.size, pt: p.pt, rtl: p.rtl }
    }

    fn page(&self) -> Page<'_> {
        Page { lines: &self.lines, size: self.size, pt: self.pt, arrows: &self.arrows, switches: &[], red: &[], changed: &[], rtl: self.rtl }
    }
}

fn arrived(p: &Page, pages: u32) -> Step {
    Step::Done(Outcome::Arrived { pages, title: p.title().map(|t| t.text.clone()) })
}

impl<'a> Back<'a> {
    pub fn new(times: Option<u32>, until: Option<&'a str>) -> Back<'a> {
        Back { until, times: times.unwrap_or(if until.is_some() { 5 } else { 1 }), pages: 0, tapped: false, waited: false, old: None }
    }

    /// `p.changed` is what changed since the last tap.
    pub fn next(&mut self, p: &Page) -> Step {
        let done = self.pages;
        if self.tapped {
            let Some(old) = &self.old else { return Step::Done(Outcome::Unsure { done, why: Why::NoAnswer }) };
            let why = match p.since(&old.page()) {
                Change::New => None,
                // a sheet that closed uncovers the page under it
                Change::Same | Change::Unsure if !self.waited => {
                    self.waited = true;
                    return Step::Wait;
                }
                Change::Nothing if !self.waited => {
                    self.waited = true;
                    return Step::Wait;
                }
                Change::Nothing => Some(Why::NoAnswer),
                Change::Box(r) => Some(Why::Question(r.into())),
                Change::Same | Change::Unsure => Some(Why::NoPage),
            };
            if let Some(why) = why {
                return Step::Done(Outcome::Unsure { done, why });
            }
            self.pages += 1;
            (self.tapped, self.waited) = (false, false);
        }
        let done = self.pages;
        if let Some(t) = self.until {
            if p.is_title(t) {
                return arrived(p, done);
            }
            if done > 0 && p.title().is_none() && p.lines.iter().any(|l| key(&l.text) == key(t)) {
                return Step::Done(Outcome::Stopped { done, why: Why::MaybeHere });
            }
        }
        if done == self.times {
            return match self.until {
                None => arrived(p, done),
                Some(_) => Step::Done(Outcome::Stopped { done, why: Why::Missing(p.title().map(|t| t.text.clone()).into_iter().collect()) }),
            };
        }
        let Some(a) = p.back_arrow() else { return Step::Done(Outcome::Stopped { done, why: Why::NoArrow }) };
        self.old = Some(Kept::of(p));
        self.tapped = true;
        Step::Tap(a.bounds)
    }
}

/// `go`: taps one label after the other, each of which has to open a page.
pub struct Go<'a> {
    path: &'a [String],
    done: u32,
    tapped: bool,
    waited: bool,
    sought: bool,
    /// The label may only be in here: a box over the page before.
    inside: Option<Rect>,
    old: Option<Kept>,
    /// The field of a search whose results show, and what has to stand under the one that is meant.
    results: Option<(Rect, &'a [String])>,
    /// Looks in vain at results, which can come late.
    late: u32,
}

/// Results that aren't there yet are waited for this often.
const LATE: u32 = 2;

/// The small line under a result that says where it leads, or a piece of it.
fn way(l: &TextLine, all: &[TextLine], pt: f32) -> bool {
    let start = all.iter().filter(|o| same_row(&o.bounds, &l.bounds)).map(|o| o.bounds.x).fold(l.bounds.x, f32::min);
    // two results stand further apart than the two lines of one
    all.iter().any(|o| (-3.0 * pt..9.0 * pt).contains(&(l.bounds.y - o.bounds.bottom())) && (o.bounds.x - start).abs() < 12.0 * pt)
}

/// All of these labels stand in the small lines right under it, each as a piece of its own.
fn leads_through(hit: &Rect, above: &[String], all: &[TextLine], pt: f32) -> bool {
    let mut under: Vec<&TextLine> = all.iter().filter(|l| l.bounds.center().1 > hit.bottom() && way(l, all, pt)).collect();
    under.sort_by(|a, b| a.bounds.y.total_cmp(&b.bounds.y));
    let mut low = hit.bottom();
    let mut pieces = Vec::new();
    for l in under {
        if l.bounds.y > low + 9.0 * pt {
            break;
        }
        low = low.max(l.bounds.bottom());
        pieces.extend(l.text.split(['\u{2192}', '\u{203a}', '\u{bb}', '\u{25b8}', '\u{27a1}', '>', '\u{2190}', '\u{2039}', '\u{ab}']).map(key).filter(|k| !k.is_empty()));
    }
    // the reader can leave the arrows out
    let whole = format!(" {} ", pieces.join(" "));
    above.iter().all(|a| whole.contains(&format!(" {} ", key(a))))
}

impl<'a> Go<'a> {
    /// The results of a search show under or over `field`. The last label is a result's name, and only that is opened.
    pub fn found(path: &'a [String], field: Rect) -> Go<'a> {
        let (above, label) = path.split_at(path.len().saturating_sub(1));
        Go { results: Some((field, above)), ..Go::new(label) }
    }

    pub fn new(path: &'a [String]) -> Go<'a> {
        Go { path, done: 0, tapped: false, waited: false, sought: false, inside: None, old: None, results: None, late: 0 }
    }

    fn stop(&self, why: Why) -> Step {
        Step::Done(Outcome::Stopped { done: self.done, why })
    }

    /// `p.changed` is what changed since the last tap.
    pub fn next(&mut self, p: &Page) -> Step {
        if self.tapped {
            let Some(old) = &self.old else { return self.stop(Why::NoAnswer) };
            let why = match p.since(&old.page()) {
                Change::New => {
                    self.inside = None;
                    None
                }
                // a setting's page can have the very words of its result in it. But results have no arrow back, and it has one
                Change::Same | Change::Unsure if self.results.is_some() && self.done == 0 && p.back_arrow().is_some() && old.page().back_arrow().is_none() => None,
                Change::Box(r) => {
                    self.inside = Some(r);
                    None
                }
                _ if !self.waited => {
                    self.waited = true;
                    return Step::Wait;
                }
                Change::Nothing => Some(Why::NoAnswer),
                Change::Same | Change::Unsure => Some(Why::NoPage),
            };
            if let Some(why) = why {
                return Step::Done(Outcome::Unsure { done: self.done, why });
            }
            self.done += 1;
            (self.tapped, self.waited, self.sought) = (false, false, false);
        }
        let Some(label) = self.path.get(self.done as usize) else {
            // the last tap opened no page, and the title is still the old one's
            return match self.inside {
                Some(_) => Step::Done(Outcome::Opened { pages: self.done }),
                None => arrived(p, self.done),
            };
        };
        let title = p.title().map(|t| t.bounds);
        let inside = |l: &TextLine| self.inside.is_none_or(|r| r.contains(l.bounds.center()));
        // a title is no row, and a word beside the arrow leads back
        let rows: Vec<TextLine> = p.lines.iter().filter(|l| Some(l.bounds) != title && inside(l) && !p.arrows.iter().any(|a| same_row(&a.bounds, &l.bounds) && l.bounds.center().1 < p.top())).cloned().collect();
        let results = self.results.filter(|_| self.done == 0);
        let rows: Vec<TextLine> = match results {
            None => rows,
            // the words in the field aren't a result, nor is the way to one
            Some((field, _)) => rows.iter().filter(|l| !field.contains(l.bounds.center()) && !way(l, p.lines, p.pt)).cloned().collect(),
        };
        let mut found = pick::pick(&rows, &TextQuery::from(label.as_str()));
        if let Some((_, above)) = results
            && !above.is_empty()
        {
            let all = match found.found {
                Found::One(m) if found.sure => vec![m],
                Found::Ambiguous(v) => v,
                _ => Vec::new(),
            };
            let mut v: Vec<_> = all.iter().filter(|m| leads_through(&m.bounds, above, p.lines, p.pt)).cloned().collect();
            (found.sure, found.found) = match v.len() {
                0 => (false, Found::None { closest: all.into_iter().map(|m| m.line).collect() }),
                1 => (true, Found::One(v.remove(0))),
                _ => (false, Found::Ambiguous(v)),
            };
        }
        let at = match found.found {
            Found::One(m) if found.sure => m.bounds,
            Found::Ambiguous(v) => return self.stop(Why::Several(v.iter().take(5).map(|m| pick::in_context(&m.line, m.bounds, &rows)).collect())),
            other => {
                if results.is_some() && self.late < LATE {
                    self.late += 1;
                    return Step::Words;
                }
                if !self.waited && self.done > 0 {
                    // a page can come in empty and fill later
                    self.waited = true;
                    return Step::Wait;
                }
                if !self.sought && self.inside.is_none() && results.is_none() {
                    self.sought = true;
                    return Step::Find(label.clone());
                }
                if results.is_none() && p.is_title(label) {
                    return self.stop(Why::IsTitle);
                }
                let near = match other {
                    Found::One(m) => vec![m.line],
                    Found::None { closest } => closest,
                    Found::Ambiguous(_) => Vec::new(),
                };
                return self.stop(Why::Missing(pick::brief(near)));
            }
        };
        if p.switches.iter().any(|s| same_row(s, &at)) {
            return self.stop(Why::Switch);
        }
        // a question is no part of the way: `answer` asks for `confirm` before such a button, and this has none
        if self.inside.is_some() && consents(label) {
            return self.stop(Why::Consent);
        }
        if p.red.iter().any(|r| r.contains(at.center())) {
            return self.stop(Why::Red);
        }
        self.old = Some(Kept::of(p));
        (self.tapped, self.waited) = (true, false);
        Step::Tap(at)
    }
}

fn same_row(a: &Rect, b: &Rect) -> bool {
    (a.center().1 - b.center().1).abs() < 0.5 * a.h.max(b.h)
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: f32 = 750.0;
    const H: f32 = 1334.0;

    #[derive(Clone, Default)]
    struct Shot {
        lines: Vec<TextLine>,
        arrows: Vec<Chevron>,
        switches: Vec<Rect>,
        red: Vec<Rect>,
        changed: Vec<Rect>,
    }

    impl Shot {
        fn page(&self) -> Page<'_> {
            Page { lines: &self.lines, size: (W, H), pt: 2.0, arrows: &self.arrows, switches: &self.switches, red: &self.red, changed: &self.changed, rtl: false }
        }
    }

    fn line(t: &str, x: f32, y: f32, h: f32) -> TextLine {
        TextLine { text: t.into(), bounds: Rect::new(x, y - h / 2.0, 0.55 * h * t.chars().count() as f32, h), confidence: 1.0, words: Vec::new() }
    }

    fn middle(t: &str, y: f32) -> TextLine {
        let l = line(t, 0.0, y, 34.0);
        TextLine { bounds: Rect::new((W - l.bounds.w) / 2.0, l.bounds.y, l.bounds.w, l.bounds.h), ..l }
    }

    fn arrow(x: f32, left: bool) -> Chevron {
        Chevron { bounds: Rect::new(x, 66.0, 18.0, 34.0), left }
    }

    /// A page as iOS draws it, all of it new against any other.
    fn page(title: &str, back: Option<&str>, rows: &[&str]) -> Shot {
        let mut s = Shot { lines: vec![line("9:41", 60.0, 22.0, 24.0), middle(title, 83.0)], changed: vec![Rect::new(0.0, 0.0, W, H)], ..Shot::default() };
        if let Some(b) = back {
            s.arrows.push(arrow(16.0, true));
            s.lines.push(line(b, 42.0, 83.0, 34.0));
        }
        s.lines.extend(rows.iter().enumerate().map(|(i, r)| line(r, 40.0, 300.0 + 88.0 * i as f32, 34.0)));
        s
    }

    fn root() -> Shot {
        page("Settings", None, &["Wi-Fi", "Bluetooth", "General", "Privacy"])
    }
    fn general() -> Shot {
        page("General", Some("Settings"), &["About", "Software Update", "Keyboard", "Fonts"])
    }
    fn keyboard() -> Shot {
        page("Keyboard", Some("General"), &["Keyboards", "Text Replacement", "One-Handed", "Dictation"])
    }

    fn stopped(s: Step) -> Why {
        match s {
            Step::Done(Outcome::Stopped { why, .. }) => why,
            s => panic!("{s:?}"),
        }
    }

    fn unsure(s: Step) -> Why {
        match s {
            Step::Done(Outcome::Unsure { why, .. }) => why,
            s => panic!("{s:?}"),
        }
    }

    /// Results of a search: names, and the way to each in small letters under it.
    fn results(typed: &str, all: &[(&str, &[&str])]) -> (Shot, Rect) {
        let field = Rect::new(30.0, 110.0, 600.0, 72.0);
        let mut s = Shot { lines: vec![line("9:41", 60.0, 22.0, 24.0), line(typed, 90.0, 146.0, 34.0)], changed: vec![Rect::new(0.0, 0.0, W, H)], ..Shot::default() };
        for (i, (name, way)) in all.iter().enumerate() {
            let y = 260.0 + 120.0 * i as f32;
            s.lines.push(line(name, 48.0, y, 34.0));
            let mut x = 48.0;
            for w in *way {
                let l = line(w, x, y + 38.0, 24.0);
                x = l.bounds.right() + 40.0;
                s.lines.push(l);
            }
        }
        (s, field)
    }

    #[test]
    fn of_results_only_the_one_that_is_meant_is_tapped() {
        let first = |path: &[&str], all: &[(&str, &[&str])]| {
            let path: Vec<String> = path.iter().map(|s| s.to_string()).collect();
            let (s, field) = results(path.last().unwrap(), all);
            let mut g = Go::found(&path, field);
            (0..=LATE).map(|_| g.next(&s.page())).find(|s| *s != Step::Words).unwrap()
        };
        let tapped = |s: Step| if let Step::Tap(r) = s { ((r.center().1 - 260.0) / 120.0).round() as i32 } else { panic!("{s:?}") };
        let two: &[(&str, &[&str])] = &[("Keyboards", &["General", "Keyboard"]), ("Keyboards", &["Accessibility"])];
        assert_eq!(tapped(first(&["Fonts"], &[("Fonts Extra", &["General"]), ("Fonts", &["General"])])), 1);
        assert!(matches!(stopped(first(&["Keyboards"], two)), Why::Several(_)));
        assert_eq!((tapped(first(&["General", "Keyboards"], two)), tapped(first(&["Accessibility", "Keyboards"], two))), (0, 1));
        // the way to another result, the words in the field, and a name that only has them in it
        for (path, all) in [
            (vec!["General"], &[("Fonts", &["General"][..])][..]),
            (vec!["Keyboard"], two),
            (vec!["Nothing"], &[][..]),
            (vec!["Settings"], &[("Reset Network Settings", &["General"][..])][..]),
            (vec!["Battery", "Fonts"], &[("Fonts", &["General"][..])][..]),
        ] {
            assert!(matches!(stopped(first(&path, all)), Why::Missing(_)), "{path:?}");
        }
    }

    #[test]
    fn a_page_with_the_words_of_its_result_is_known_by_its_arrow() {
        let path = ["Bold".to_string()];
        let (s, field) = results("Bold", &[("Bold", &["Display"])]);
        let to = |arrow: bool| {
            let mut g = Go::found(&path, field);
            assert!(matches!(g.next(&s.page()), Step::Tap(_)));
            // all that stood there still does, under a title
            let mut t = s.clone();
            t.lines.push(middle("Display", 83.0));
            t.arrows.extend(arrow.then(|| self::arrow(16.0, true)));
            (g.next(&t.page()), g.next(&t.page()))
        };
        assert!(matches!(to(true).0, Step::Done(Outcome::Arrived { pages: 1, .. })), "{:?}", to(true));
        assert!(matches!(to(false).1, Step::Done(Outcome::Unsure { .. })), "{:?}", to(false));
    }

    #[test]
    fn back_to_a_few_results_is_proven_by_the_arrow_that_went() {
        for gone in [true, false] {
            let mut b = Back::new(None, None);
            b.next(&page("Fonts", Some("Search"), &["One", "Two", "Three", "Four"]).page());
            // all that changed is in the upper part
            let mut s = Shot { changed: vec![Rect::new(0.0, 60.0, W, 0.4 * H)], ..results("Fonts", &[("Fonts", &["General"])]).0 };
            if gone {
                assert!(matches!(b.next(&s.page()), Step::Done(Outcome::Arrived { pages: 1, .. })));
                continue;
            }
            s.arrows.push(arrow(16.0, true));
            assert_eq!(b.next(&s.page()), Step::Wait);
            assert_eq!(unsure(b.next(&s.page())), Why::NoPage);
        }
    }

    #[test]
    fn back_goes_until_the_title_and_no_further() {
        let mut b = Back::new(None, Some("Settings"));
        assert_eq!(b.next(&keyboard().page()), Step::Tap(arrow(16.0, true).bounds));
        // the word beside the arrow says "Settings" here, and that is not where we are
        assert_eq!(b.next(&general().page()), Step::Tap(arrow(16.0, true).bounds));
        assert_eq!(b.next(&root().page()), Step::Done(Outcome::Arrived { pages: 2, title: Some("Settings".into()) }));
        // there already: nothing is sent
        assert_eq!(Back::new(None, Some("General")).next(&general().page()), Step::Done(Outcome::Arrived { pages: 0, title: Some("General".into()) }));
        assert_eq!(stopped(Back::new(None, None).next(&root().page())), Why::NoArrow);
        let mut b = Back::new(None, None);
        b.next(&keyboard().page());
        assert_eq!(b.next(&general().page()), Step::Done(Outcome::Arrived { pages: 1, title: Some("General".into()) }));
    }

    #[test]
    fn back_is_judged_by_what_came() {
        let once = |after: &Shot| {
            let mut b = Back::new(None, None);
            b.next(&general().page());
            match b.next(&after.page()) {
                Step::Wait => b.next(&after.page()),
                s => s,
            }
        };
        let still = Shot { changed: Vec::new(), ..general() };
        assert_eq!(unsure(once(&still)), Why::NoAnswer);
        // the arrow only lit up
        let lit = Shot { changed: vec![Rect::new(10.0, 60.0, 100.0, 40.0)], ..general() };
        assert_eq!(unsure(once(&lit)), Why::NoPage);
        // a question over the page: nothing in it is pressed
        let mut ask = general();
        ask.lines.retain(|l| l.bounds.y < 400.0 || l.bounds.y > 800.0);
        ask.lines.extend([middle("Discard changes?", 560.0), line("Discard", 200.0, 680.0, 34.0), line("Keep", 480.0, 680.0, 34.0)]);
        assert!(matches!(unsure(once(&ask)), Why::Question(_)));
        // a late page counts once it is there
        let mut b = Back::new(None, None);
        b.next(&general().page());
        assert_eq!(b.next(&still.page()), Step::Wait);
        assert!(matches!(b.next(&root().page()), Step::Done(Outcome::Arrived { pages: 1, .. })));
    }

    #[test]
    fn only_the_arrow_that_leads_back_counts() {
        let with = |v: Vec<Chevron>| Shot { arrows: v, ..general() };
        assert!(with(vec![arrow(16.0, true)]).page().back_arrow().is_some());
        // a month to turn, one that leads on, one in the middle, one in the content, two of them
        assert_eq!(with(vec![arrow(16.0, true), arrow(700.0, false)]).page().back_arrow(), None);
        assert_eq!(with(vec![arrow(16.0, false)]).page().back_arrow(), None);
        assert_eq!(with(vec![arrow(330.0, true)]).page().back_arrow(), None);
        let low = Chevron { bounds: Rect::new(16.0, 600.0, 18.0, 34.0), left: true };
        assert_eq!(with(vec![low]).page().back_arrow(), None);
        assert_eq!(with(vec![arrow(16.0, true), arrow(80.0, true)]).page().back_arrow(), None);
        // beside the clock it leads to another app
        let status = Chevron { bounds: Rect::new(16.0, 8.0, 14.0, 28.0), left: true };
        assert_eq!(with(vec![status]).page().back_arrow(), None);
        // written from the right, everything is the other way round
        let mut s = page("\u{5d4}\u{5d2}\u{5d3}\u{5e8}\u{5d5}\u{5ea}", None, &["\u{5db}\u{5dc}\u{5dc}\u{5d9}", "\u{5de}\u{5e7}\u{5dc}\u{5d3}\u{5ea}", "\u{5d2}\u{5d5}\u{5e4}\u{5e0}\u{5d9}\u{5dd}", "Wi-Fi"]);
        s.arrows = vec![arrow(16.0, true)];
        assert_eq!(s.page().back_arrow(), None);
        s.arrows = vec![arrow(710.0, false)];
        assert!(s.page().back_arrow().is_some());
        // half and half: not to be told
        s.lines.extend(["Hotspot", "Battery"].iter().enumerate().map(|(i, t)| line(t, 40.0, 800.0 + 88.0 * i as f32, 34.0)));
        assert_eq!(s.page().back_arrow(), None);
    }

    fn path(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn go_follows_labels_page_by_page() {
        let p = path(&["General", "Keyboard"]);
        let mut g = Go::new(&p);
        assert!(matches!(g.next(&root().page()), Step::Tap(r) if r.center().1 > 400.0));
        // the title "General" and the arrow's word are no rows
        assert!(matches!(g.next(&general().page()), Step::Tap(r) if r.center().1 > 400.0));
        assert_eq!(g.next(&keyboard().page()), Step::Done(Outcome::Arrived { pages: 2, title: Some("Keyboard".into()) }));
    }

    #[test]
    fn go_stops_before_a_tap_it_is_not_sure_of() {
        let first = |s: &Shot, label: &str| {
            let p = path(&[label]);
            let mut g = Go::new(&p);
            match g.next(&s.page()) {
                Step::Find(_) => g.next(&s.page()),
                step => step,
            }
        };
        assert_eq!(stopped(first(&general(), "General")), Why::IsTitle);
        // another row, though nearly the same word
        assert_eq!(stopped(first(&keyboard(), "Keyboards Off")), stopped(first(&keyboard(), "Keyboards Off")));
        assert!(matches!(stopped(first(&general(), "Battery")), Why::Missing(_)));
        assert!(matches!(stopped(first(&general(), "Settings")), Why::Missing(_)), "that word leads back");
        let twin = page("Twins", None, &["Edit", "Home", "Edit"]);
        assert!(matches!(stopped(first(&twin, "Edit")), Why::Several(v) if v.len() == 2));
        let mut s = root();
        s.switches.push(Rect::new(620.0, 280.0, 100.0, 60.0));
        assert_eq!(stopped(first(&s, "Wi-Fi")), Why::Switch);
        s.red.push(Rect::new(30.0, 440.0, 300.0, 60.0));
        assert_eq!(stopped(first(&s, "General")), Why::Red);
    }

    #[test]
    fn go_presses_no_consent_in_a_box_and_says_that_one_opened() {
        let mut ask = general();
        ask.lines.retain(|l| l.bounds.y < 400.0 || l.bounds.y > 800.0);
        ask.lines.extend([middle("Turn on access?", 560.0), line("Allow", 200.0, 680.0, 34.0), line("Cancel", 480.0, 680.0, 34.0)]);
        let after = |p: &[String]| {
            let mut g = Go::new(p);
            g.next(&general().page());
            g.next(&ask.page())
        };
        assert_eq!(stopped(after(&path(&["About", "Allow"]))), Why::Consent);
        assert!(matches!(after(&path(&["About", "Cancel"])), Step::Tap(_)));
        assert_eq!(after(&path(&["About"])), Step::Done(Outcome::Opened { pages: 1 }));
    }

    #[test]
    fn go_goes_on_only_after_a_new_page() {
        let p = path(&["General", "About"]);
        let after = |s: &Shot| {
            let mut g = Go::new(&p);
            g.next(&root().page());
            match g.next(&s.page()) {
                Step::Wait => g.next(&s.page()),
                step => step,
            }
        };
        assert_eq!(unsure(after(&Shot { changed: Vec::new(), ..root() })), Why::NoAnswer);
        // a tick came up at the row
        let mut tick = Shot { changed: vec![Rect::new(650.0, 440.0, 60.0, 60.0)], ..root() };
        assert_eq!(unsure(after(&tick)), Why::NoPage);
        // the row unfolded: what lay under it moved down
        for l in tick.lines.iter_mut().filter(|l| l.bounds.y > 500.0) {
            l.bounds.y += 176.0;
        }
        tick.lines.extend([line("About", 80.0, 564.0, 34.0), line("More", 80.0, 652.0, 34.0)]);
        tick.changed = vec![Rect::new(0.0, 520.0, W, 400.0)];
        assert_eq!(unsure(after(&tick)), Why::NoPage);
        // half a sheet, with the page still behind it: only the sheet counts
        let mut before = root();
        before.lines.push(line("About", 40.0, 700.0, 34.0));
        let mut sheet = before.clone();
        let low = |t: &str, y: f32| line(t, 60.0, y, 34.0);
        sheet.lines.extend([low("Choose", 760.0), low("About", 860.0), low("Legal", 960.0)]);
        sheet.changed = vec![Rect::new(0.0, 720.0, W, 614.0)];
        let mut g = Go::new(&p);
        g.next(&before.page());
        assert!(matches!(g.next(&sheet.page()), Step::Tap(r) if r.center().1 == 860.0));
    }

    #[test]
    fn a_page_with_the_same_rows_is_not_taken_for_proven() {
        let a = page("Monday", Some("Week"), &["Breakfast", "Lunch", "Dinner", "Notes"]);
        let mut b = page("Tuesday", Some("Week"), &["Breakfast", "Lunch", "Dinner", "Notes"]);
        b.changed = vec![Rect::new(300.0, 60.0, 200.0, 50.0)];
        assert_eq!(b.page().since(&a.page()), Change::Unsure);
    }

    #[test]
    fn a_short_page_is_told_by_its_title() {
        let a = page("Apple", Some("Orchard"), &["Colour", "Harvest", "Apple"]);
        let mut b = page("Colour", Some("Apple"), &["Skin", "Flesh"]);
        b.changed = vec![Rect::new(0.0, 60.0, W, 420.0)];
        assert_eq!(b.page().since(&a.page()), Change::New);
        // the same with its title kept: a list that was filtered, for one
        b.lines[1] = a.lines[1].clone();
        assert_ne!(b.page().since(&a.page()), Change::New);
    }

    #[test]
    fn which_side_the_text_starts() {
        let v = |t: &[&str]| t.iter().map(|t| line(t, 0.0, 0.0, 34.0)).collect::<Vec<_>>();
        assert_eq!(from_right(&v(&["About", "Name", "Battery"]), true), Some(false));
        assert_eq!(from_right(&v(&["\u{627}\u{644}\u{644}\u{63a}\u{629}", "\u{639}\u{627}\u{645}", "\u{62d}\u{648}\u{644}", "Wi-Fi"]), false), Some(true));
        assert_eq!(from_right(&v(&["12:30", "\u{639}\u{627}\u{645}"]), true), Some(true));
    }
}
