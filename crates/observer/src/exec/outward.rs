//! Notices that an input is about to reach other people, cost money or do what can't be undone, and asks the user first.
//! Every input of a batch comes through [`Exec::gate`], and the hands take no press that didn't.
//!
//! It goes by what the screen shows at the moment of the press: the words on the control, where it stands, and what the agent
//! says about it. That is a net, no proof. What it can't see is listed in docs/approval.md.

use std::sync::OnceLock;

use proto::approve::Act;
use vision::Fields;

use super::answer::consents;
use super::*;
use crate::approval::{Deed, Near, Thing, Waiting};
use crate::here::{Here, Ours, Sheet};
use crate::pass::Kind;
use crate::task::has_money as money;

/// How far around its words a control still takes a finger, in points.
const AROUND: f32 = 14.0;
/// So far outside its drawn edge iOS may still take a finger for a button, in points. PROVISIONAL: to be measured on a phone.
const REACH: f32 = 10.0;
/// Between the middle of a wide button and where it was pressed.
const WIDE: f32 = 165.0;
/// So far up or down from where it came down a finger still presses a button when it lifts, in points: its own height and iOS's margin.
const NEAR: f32 = 100.0;
/// Words that may follow in "pay with card".
const MORE: usize = 3;
/// What a question quotes of a page at most. Amounts further down are added.
const PAGE: usize = 400;
/// A field up to here, in points, shows all of its lines: apps let it grow to five or more before it scrolls.
const LOW: f32 = 100.0;
/// Said of a text that may be longer than what shows of it.
const MORE_OF_IT: &str = " [the field may hold more than this]";

/// What an input does, as far as whoever sends it knows.
#[derive(Clone, Copy, Debug, Default)]
pub(super) enum Touch {
    /// Nothing that a control would take: the pointer on its way, letters, a scroll, Home.
    #[default]
    None,
    /// A finger comes down there.
    At(Spot),
    /// Return, alone or with other keys.
    Return,
    /// Mail's keys for sending.
    Mails,
    /// A finger from here to there.
    Drag(Spot, (f32, f32)),
    /// Over the end of a row, which carries out what lies behind it.
    RowEnd(Spot, (f32, f32)),
    /// A tap there, and then a finger from there over the end of the row.
    TapRowEnd(Spot, (f32, f32)),
    /// A tap there, and then a finger from there. The tap presses wherever that ends.
    TapDrag(Spot),
    /// A finger that was put down earlier lifts here.
    Lift,
    /// Such a finger goes there. It can lift at any moment: by `done`, an error, a pause or after its longest time.
    Over(Spot),
    /// The row of an app that was looked up in the list of installed ones.
    App,
}

impl From<Touch> for Kind {
    fn from(t: Touch) -> Kind {
        match t {
            Touch::At(_) | Touch::App => Kind::Finger,
            Touch::Return | Touch::Mails => Kind::Return,
            Touch::Drag(..) => Kind::Hold,
            _ => Kind::Rest,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Word {
    Is(Act),
    /// Only where money shows or something was typed.
    Perhaps(Act),
    Slide,
    No,
}

struct Words {
    whole: HashMap<&'static str, Word>,
    begins: Vec<(&'static str, Word)>,
}

fn words() -> &'static Words {
    static ALL: OnceLock<Words> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut w = Words { whole: HashMap::new(), begins: Vec::new() };
        for (kind, list) in include_str!("outward.txt").lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split_once(": ")) {
            let kind = match kind {
                "send" => Word::Is(Act::Send),
                "call" => Word::Is(Act::Call),
                "buy" => Word::Is(Act::Buy),
                "book" => Word::Is(Act::Book),
                "delete" => Word::Is(Act::Delete),
                "allow" => Word::Is(Act::Allow),
                "?send" => Word::Perhaps(Act::Send),
                "?buy" => Word::Perhaps(Act::Buy),
                "slide" => Word::Slide,
                _ => Word::No,
            };
            for one in list.split('|').map(str::trim) {
                match one.strip_suffix('*') {
                    Some(b) => w.begins.push((b, kind)),
                    // a word that is there twice keeps its surer meaning, which comes first
                    None => drop(w.whole.entry(one).or_insert(kind)),
                }
            }
        }
        w
    })
}

/// Lower case, straight quotes, no signs around it: an arrow or a lock often stands beside the word.
fn fold(s: &str) -> String {
    let s: String = s.chars().filter(|c| !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')).map(|c| if c == '\u{2019}' { '\'' } else { c }).collect();
    let s = s.to_lowercase();
    let s = s.trim_matches(|c: char| !c.is_alphanumeric());
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn wide_script(s: &str) -> bool {
    s.chars().any(|c| matches!(c as u32, 0x2e80..=0x9fff | 0xac00..=0xd7af))
}

/// What a label means that stands alone on its control.
fn meaning(label: &str) -> Option<Word> {
    let l = fold(label);
    if l.is_empty() {
        return None;
    }
    let w = words();
    if let Some(k) = w.whole.get(&*l) {
        return Some(*k).filter(|k| *k != Word::No);
    }
    const AND: [&str; 17] = ["&", "and", "or", "of", "und", "oder", "et", "ou", "y", "o", "e", "en", "of", "och", "og", "i", "и"];
    let hit = w.begins.iter().filter(|(b, _)| {
        let Some(rest) = l.strip_prefix(b) else { return false };
        if rest.is_empty() {
            return true;
        }
        if wide_script(b) {
            return rest.chars().count() <= 8;
        }
        // another word begins with it, such as "payments"
        if rest.starts_with(|c: char| c.is_alphanumeric()) {
            return false;
        }
        let v: Vec<_> = rest.split_whitespace().collect();
        v.len() <= MORE && !v.first().is_some_and(|f| AND.contains(f))
    });
    if let Some((_, k)) = hit.max_by_key(|(b, _)| b.len()) {
        return Some(*k);
    }
    // "pay and display": it begins with such a word, and goes on as something else
    let goes_on = w.begins.iter().any(|(b, _)| l.strip_prefix(b).is_some_and(|r| r.starts_with(' ') && r.split_whitespace().next().is_some_and(|f| AND.contains(&f))));
    (!goes_on && consents(label)).then_some(Word::Is(Act::Allow))
}

/// One label. The reader takes two buttons in a row for one line.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Label {
    text: String,
    at: Rect,
}

fn labels(lines: &[TextLine]) -> Vec<Label> {
    split(lines, 1.1)
}

/// `gap`: so much between two words, against the height of the line, is still a space.
fn split(lines: &[TextLine], gap: f32) -> Vec<Label> {
    let mut v = Vec::new();
    for l in lines {
        if l.words.len() < 2 {
            v.push(Label { text: l.text.clone(), at: l.bounds });
            continue;
        }
        let mut one: Option<Label> = None;
        for w in &l.words {
            match &mut one {
                Some(o) if w.bounds.x - o.at.right() <= gap * l.bounds.h && o.at.x <= w.bounds.x => {
                    o.text = format!("{} {}", o.text, w.text);
                    o.at = o.at.union(&w.bounds);
                }
                _ => v.extend(one.replace(Label { text: w.text.clone(), at: w.bounds })),
            }
        }
        v.extend(one);
    }
    v
}

/// The labels a finger at `p` would press, the likeliest first, going by the words alone.
fn under(all: &[Label], p: (f32, f32), size: (f32, f32), pt: f32) -> Vec<Label> {
    let far = |l: &Label| {
        let dx = (l.at.x - p.0).max(p.0 - l.at.right()).max(0.0);
        let dy = (l.at.y - p.1).max(p.1 - l.at.bottom()).max(0.0);
        dx.hypot(dy)
    };
    let mut v: Vec<&Label> = all.iter().filter(|l| l.at.grow(AROUND * pt).contains(p)).collect();
    v.sort_by(|a, b| far(a).total_cmp(&far(b)));
    // on a wide button the words are in the middle, and one can press anywhere
    let row = |l: &&Label| (l.at.center().1 - p.1).abs() <= 22.0 * pt;
    let middle = |l: &&Label| (l.at.center().0 - size.0 / 2.0).abs() < 14.0 * pt;
    if v.is_empty() {
        let in_row: Vec<&Label> = all.iter().filter(row).collect();
        if let [l] = in_row[..]
            && middle(&l)
            && (l.at.center().0 - p.0).abs() <= WIDE * pt
        {
            v.push(l);
        }
    }
    // a second line of the same button, such as its price
    if let Some(first) = v.first().copied().filter(middle) {
        let next = |l: &&Label| *l != first && middle(l) && (l.at.center().1 - first.at.center().1).abs() < 24.0 * pt;
        v.extend(all.iter().filter(next));
    }
    v.dedup();
    v.into_iter().cloned().collect()
}

/// As high as a button or a row can be. What is higher is one only as a tile: with no more than a word or two.
const HIGH: f32 = 110.0;
/// From one row of a list to the next.
const ROW: f32 = 30.0;

/// A page with what is drawn on it, looked over once for all places in it.
pub(super) struct Drawn {
    /// The labels, once with narrow gaps left in and once without: a yes for one of them is as good as for the other.
    words: Vec<Label>,
    all: Vec<Label>,
    /// Outlined or filled, with words in them, the smallest first.
    boxes: Vec<Rect>,
    switches: Vec<Rect>,
    /// The heights of the thin lines between rows.
    lines: Vec<f32>,
    icons: Vec<Rect>,
    /// The buttons of everything that may be a question.
    questions: Vec<Vec<Rect>>,
    size: (f32, f32),
    pt: f32,
}

/// A price among them: what buys has it beside its word, and no tab has one.
fn priced(row: &[&Label]) -> bool {
    row.iter().any(|l| money(&l.text))
}

/// The heights of thin lines across the page, as between the rows of a list.
fn thin_lines(p: &vision::Planes, pt: f32) -> Vec<f32> {
    let (w, h, d) = (p.width as usize, p.height as usize, (1.7 * pt).ceil() as usize);
    let at = |x: usize, y: usize| p.y[y * p.stride_y + x] as i32;
    let across: Vec<usize> = (0..60).map(|i| w * (200 + 11 * i) / 1000).collect();
    let mut v: Vec<f32> = Vec::new();
    for y in d..h.saturating_sub(d) {
        let step = |x: usize| (at(x, y) - at(x, y - d), at(x, y) - at(x, y + d));
        let (dark, light) = across.iter().map(|x| step(*x)).fold((0, 0), |(a, b), (o, u)| (a + (o <= -4 && u <= -4) as usize, b + (o >= 4 && u >= 4) as usize));
        if dark.max(light) >= 54 && v.last().is_none_or(|l| y as f32 - l > 2.0 * d as f32) {
            v.push(y as f32);
        }
    }
    v
}

/// The ground right around a line isn't that of the page above it, or that is a picture.
fn has_own_ground(f: &Frame, b: Rect, pt: f32) -> bool {
    let p = f.planes();
    let (w, h) = (p.width as usize, p.height as usize);
    let at = |x: f32, y: f32| {
        let (x, y) = ((x.max(0.0) as usize).min(w - 1), (y.max(0.0) as usize).min(h - 1));
        [p.y[y * p.stride_y + x], p.u[y / 2 * p.stride_u + x / 2], p.v[y / 2 * p.stride_v + x / 2]].map(|c| c as i32)
    };
    let middle = |v: &[[i32; 3]]| [0, 1, 2].map(|i| {
        let mut c: Vec<i32> = v.iter().map(|c| c[i]).collect();
        c.sort_unstable();
        c[c.len() / 2]
    });
    let near: Vec<_> = (0..40).flat_map(|i| [b.y - 4.0 * pt, b.bottom() + 4.0 * pt].map(|y| at(b.x + b.w * i as f32 / 40.0, y))).collect();
    let above = (0.2 * h as f32, b.y - 40.0 * pt);
    let page: Vec<_> = (0..400).map(|i| at(w as f32 * ((i % 20) as f32 + 0.5) / 20.0, above.0 + (above.1 - above.0) * ((i / 20) as f32 + 0.5) / 20.0)).collect();
    let (near, all) = (middle(&near), middle(&page));
    let far = |a: &[i32; 3], b: &[i32; 3]| (a[0] - b[0]).abs() > 6 || (a[1] - b[1]).abs() + (a[2] - b[2]).abs() > 6;
    far(&near, &all) || page.iter().filter(|c| far(c, &all)).count() > 160
}

/// Anything new at that height, but for what lies under the pointer: a word that comes up in a button that was empty until then.
fn changed_beside(a: &Frame, b: &Frame, p: (f32, f32), pt: f32) -> bool {
    let (a, b) = (a.planes(), b.planes());
    if (a.width, a.height) != (b.width, b.height) {
        return true;
    }
    let step = (2.0 * pt).max(1.0) as usize;
    let far = 0.5 * HIGH * pt;
    let mut n = 0;
    for y in ((p.1 - far).max(0.0) as usize..((p.1 + far) as usize).min(a.height as usize)).step_by(step) {
        for x in (0..a.width as usize).step_by(step) {
            let under = (x as f32 - p.0).hypot(y as f32 - p.1) < 24.0 * pt;
            n += (!under && a.y[y * a.stride_y + x].abs_diff(b.y[y * b.stride_y + x]) > 24) as usize;
        }
    }
    n >= 8
}

/// In the row of a switch. That sends and calls nothing, whatever its row is called, and the rest of the row does nothing at all.
fn beside_a_switch(l: &Label, switches: &[Rect]) -> bool {
    switches.iter().any(|s| (s.center().1 - l.at.center().1).abs() < 0.5 * s.h && !s.contains(l.at.center()))
}

fn is_level(a: &Label, b: &Label) -> bool {
    (a.at.center().1 - b.at.center().1).abs() < 0.5 * a.at.h
}

fn off(l: &Label, p: (f32, f32)) -> f32 {
    (l.at.x - p.0).max(p.0 - l.at.right()).max(0.0).hypot((l.at.y - p.1).max(p.1 - l.at.bottom()).max(0.0))
}

/// The drawing of an icon can be read as a few letters.
fn is_sign(l: &Label) -> bool {
    let n = l.text.chars().filter(|c| c.is_alphanumeric()).count();
    n <= 3 && !wide_script(&l.text) && meaning(&l.text).is_none() && !stays(&l.text)
}

/// Three or more words side by side at even distances: tabs, or the parts of a switch.
fn are_tabs(row: &[&Label]) -> bool {
    if priced(row) {
        return false;
    }
    let mut x: Vec<f32> = row.iter().filter(|l| !is_sign(l) || l.at.w > l.at.h).map(|l| l.at.center().0).collect();
    x.sort_by(f32::total_cmp);
    let far: Vec<f32> = x.windows(2).map(|w| w[1] - w[0]).collect();
    let mean = far.iter().sum::<f32>() / far.len().max(1) as f32;
    far.len() >= 2 && far.iter().all(|d| (d - mean).abs() < 0.2 * mean)
}

/// Leaves everything as it is, so it is a control of its own beside whatever else stands there.
fn stays(label: &str) -> bool {
    leaves(label) || words().whole.get(&*fold(label)) == Some(&Word::No)
}

impl Drawn {
    fn new(f: &Frame, lines: &[TextLine], all: &[Label], size: (f32, f32), pt: f32) -> Drawn {
        let planes = f.planes();
        let mut d = Drawn { words: split(lines, 0.6), all: all.to_vec(), boxes: Vec::new(), switches: Vec::new(), lines: Vec::new(), icons: Vec::new(), questions: Vec::new(), size, pt };
        // the page is looked at only if something on it means anything at all
        if !d.means_anything() {
            return d;
        }
        d.boxes = vision::drawn(&planes, lines);
        d.boxes.retain(|b| {
            // the pointer is such a shape, too, with a part of a word in it. So small a button has hardly any
            if b.w <= 36.0 * pt && b.h <= 36.0 * pt || !d.words.iter().any(|l| b.contains(l.at.center()) && l.at.w <= b.w + 4.0 * pt) {
                return false;
            }
            let n = d.words.iter().filter(|l| b.contains(l.at.center())).count();
            n > 0 && (b.h <= HIGH * pt || n <= 2 && b.w < 0.62 * size.0)
        });
        d.switches = vision::switches(&planes, lines, None).iter().map(|s| s.bounds).collect();
        d.lines = thin_lines(&planes, pt);
        d.icons = vision::elements(&planes, lines).into_iter().filter(|e| e.kind == vision::ElementKind::Icon).map(|e| e.bounds).collect();
        let found = std::cell::RefCell::new(Vec::new());
        vision::popup_shape(&planes, lines, &|q, _| {
            found.borrow_mut().push(q.buttons.iter().map(|b| b.bounds).collect());
            false
        });
        d.questions = found.into_inner();
        d
    }

    fn means_anything(&self) -> bool {
        self.all.iter().chain(&self.words).any(|l| meaning(&l.text).is_some())
    }

    /// The labels that a press there means, with everything else that is drawn there: words fill only a small part of many a button. For
    /// one finger or several. What [`under`] finds always comes first, and nothing here takes any of it away. `reach`: so many points
    /// outside the drawn edge, and to the sides of bare words, still count.
    fn pressed(&self, fingers: &[(f32, f32)], reach: f32) -> Vec<Label> {
        let near = fingers.iter().flat_map(|p| under(&self.all, *p, self.size, self.pt));
        let more: Vec<Label> = if self.means_anything() { fingers.iter().flat_map(|p| self.under(*p, reach)).collect() } else { Vec::new() };
        let mut v: Vec<Label> = Vec::new();
        for l in near.chain(more) {
            if !v.contains(&l) {
                v.push(l);
            }
        }
        v.retain(|l| !self.is_an_entry(l));
        v
    }

    /// "Buy milk, and bread, Today" in a list of notes, or "Call me tomorrow" under a name: the row only opens something. All of this has
    /// to be so: the label goes on after its first word, two more rows are built alike with a second line and something at their right
    /// end, none of them means anything, and there is neither a price nor a number to call.
    fn is_an_entry(&self, l: &Label) -> bool {
        const NOW: [&str; 19] = ["now", "all", "with", "again", "jetzt", "alle", "mit", "maintenant", "tout", "avec", "ahora", "todo", "con", "agora", "ora", "nu", "n\u{e5}", "teraz", "\u{441}\u{435}\u{439}\u{447}\u{430}\u{441}"];
        let kind = match meaning(&l.text) {
            Some(Word::Is(k @ (Act::Buy | Act::Call))) => k,
            _ => return false,
        };
        const WITH: [&str; 7] = ["with", "mit", "avec", "con", "com", "med", "met"];
        let said = fold(&l.text);
        // "Call with Ben ... 14:00" in a calendar
        let with = kind == Act::Call && said.split(' ').nth(1).is_some_and(|w| WITH.contains(&w));
        if words().whole.contains_key(&*said) || said.split(' ').nth(1).is_none_or(|w| !with && NOW.contains(&w)) || said.chars().filter(char::is_ascii_digit).count() > 4 {
            return false;
        }
        let pt = self.pt;
        let next = |t: &Label| self.words.iter().find(|o| (12.0 * pt..30.0 * pt).contains(&(o.at.center().1 - t.at.center().1)) && (o.at.x - t.at.x).abs() < 6.0 * pt);
        // what it is, what is said below, and the end of the row
        let entry = |t: &Label| {
            let below = next(t)?;
            let end = self.words.iter().find(|o| is_level(o, t) && o.at.x > t.at.right() + 12.0 * pt && o.at.right() > 0.8 * self.size.0)?;
            (!money(&t.text) && !money(&below.text) && !money(&end.text) && !beside_a_switch(t, &self.switches)).then(|| (t.clone(), below.clone(), end.clone()))
        };
        let all: Vec<_> = self.words.iter().filter_map(entry).collect();
        let Some(own) = all.iter().find(|e| e.0 == *l || e.1 == *l && kind == Act::Call) else { return false };
        // nothing else in it may mean anything
        let quiet = |o: &Label| o.text == l.text || meaning(&o.text).is_none();
        let high = |e: &(Label, Label, Label)| e.1.at.center().1 - e.0.at.center().1;
        let like = |e: &&(Label, Label, Label)| *e != own && (e.0.at.x - own.0.at.x).abs() < 6.0 * pt && (high(e) - high(own)).abs() < 4.0 * pt && [&e.0, &e.1, &e.2].into_iter().all(|o| meaning(&o.text).is_none());
        let timed = !with || own.2.text.contains(|c: char| c.is_ascii_digit());
        timed && quiet(&own.0) && quiet(&own.1) && quiet(&own.2) && all.iter().filter(like).count() >= 2
    }

    /// More `reach` only ever adds to what less of it finds.
    fn under(&self, p: (f32, f32), reach: f32) -> Vec<Label> {
        let pt = self.pt;
        let near = |aside: f32| {
            let mut v: Vec<&Label> = self.words.iter().filter(|l| Rect::new(l.at.x - aside, l.at.y - AROUND * pt, l.at.w + 2.0 * aside, l.at.h + 2.0 * AROUND * pt).contains(p)).collect();
            v.sort_by(|a, b| off(a, p).total_cmp(&off(b, p)));
            v
        };
        let alone = near(AROUND * pt).first().is_some_and(|l| stays(&l.text) && !self.is_a_value(l));
        let mut v = near(AROUND.max(reach) * pt);
        let shapes = self.shapes(p, reach);
        for b in &shapes {
            self.within(b, p, alone, &mut v);
        }
        let icon = self.below_an_icon(p, &shapes, &mut v);
        // words alone: a row of a list, or a button without an edge
        if !alone && !icon && !shapes.iter().any(|b| b.contains(p) && !self.is_a_picture(b)) {
            v.extend(self.row(p).into_iter().filter(|l| !self.is_a_sentence(l)));
        }
        // a second line of the same button, such as its price
        let middle = |l: &Label| (l.at.center().0 - self.size.0 / 2.0).abs() < 14.0 * pt;
        let first: Vec<&Label> = v.iter().copied().filter(|l| middle(l)).collect();
        v.extend(self.words.iter().filter(|l| middle(l) && first.iter().any(|o| (l.at.center().1 - o.at.center().1).abs() < 24.0 * pt)));
        v.into_iter().cloned().collect()
    }

    /// "Allow the roses to dry first." It begins like a button and is none, and counts only on its own words. Its length alone says
    /// nothing, as buttons can be long, too: it has to end like a sentence, or to go on in the next line.
    fn is_a_sentence(&self, l: &Label) -> bool {
        let goes_on = |o: &Label| (0.0..24.0 * self.pt).contains(&(o.at.center().1 - l.at.center().1 - 0.5 * l.at.h)) && (o.at.x - l.at.x).abs() < 6.0 * self.pt && (o.at.h - l.at.h).abs() < 0.25 * l.at.h && o.text.starts_with(char::is_lowercase);
        l.text.split_whitespace().count() >= 5 && !l.text.ends_with("..") && (l.text.ends_with('.') || l.at.right() > 0.6 * self.size.0 && self.words.iter().any(goes_on))
    }

    /// "Subscribe ... No": it tells how the row is set, and is no button. One stands in a shape of its own, in a question or in a bar.
    fn is_a_value(&self, l: &Label) -> bool {
        const VALUES: [&str; 12] = ["no", "nein", "non", "não", "nee", "nej", "нет", "back", "keep", "never", "off", "none"];
        let c = l.at.center();
        let own = self.boxes.iter().any(|b| b.contains(c) && self.words.iter().filter(|o| b.contains(o.at.center())).count() == 1);
        let bar = c.1 < 0.13 * self.size.1 || c.1 > self.size.1 - 90.0 * self.pt;
        let row = self.words.iter().any(|o| o != l && is_level(o, l) && o.at.right() < l.at.x);
        row && !own && !bar && !self.questions.iter().flatten().any(|b| b.contains(c)) && VALUES.contains(&&*fold(&l.text))
    }

    /// A small picture with letters in it, at the start of a row.
    fn is_a_picture(&self, b: &Rect) -> bool {
        b.w < 90.0 * self.pt && b.h > 0.6 * b.w && b.center().0 < 0.25 * self.size.0 && self.words.iter().filter(|l| b.contains(l.at.center())).all(|l| meaning(&l.text).is_none() && !stays(&l.text))
    }

    /// All words of the row at that height, which counts as one button from side to side, with a second line below the first.
    fn row(&self, p: (f32, f32)) -> Vec<&Label> {
        let (pt, size) = (self.pt, self.size);
        let high = |l: &Label| (l.at.center().1 - p.1).abs();
        let free = || self.words.iter().filter(|l| !self.boxes.iter().any(|b| b.contains(l.at.center())));
        // between two lines the words there are its own, however high it is: in a low row beside it they can be nearer
        let (above, below) = (self.lines.iter().copied().filter(|y| *y <= p.1).fold(f32::MIN, f32::max), self.lines.iter().copied().filter(|y| *y > p.1).fold(f32::MAX, f32::min));
        let most = if below - above <= HIGH * pt { HIGH } else { ROW };
        let nearest = |most: f32, from: f32, to: f32| free().filter(|l| high(l) <= most * pt && (from..to).contains(&l.at.center().1)).min_by(|a, b| high(a).total_cmp(&high(b)));
        let Some(first) = nearest(most, above, below).or_else(|| nearest(ROW, f32::MIN, f32::MAX)) else { return Vec::new() };
        if beside_a_switch(first, &self.switches) {
            return Vec::new();
        }
        let mut row: Vec<&Label> = free().filter(|l| is_level(l, first)).collect();
        row.sort_by(|a, b| off(a, p).total_cmp(&off(b, p)));
        // in the bars at both ends each word is a control of its own
        let y = first.at.center().1;
        if !priced(&row) && (y < 0.13 * size.1 || y > size.1 - 90.0 * pt || are_tabs(&row)) {
            row.truncate(1);
            return row;
        }
        row.extend(free().filter(|l| !is_level(l, first) && (l.at.center().1 - y).abs() < 24.0 * pt && (l.at.x - first.at.x).abs() < 6.0 * pt));
        row
    }

    /// All shapes that a finger at `p` is on, and those that end close by. In a question with lines between its buttons the cell counts,
    /// and only what lies in it.
    fn shapes(&self, p: (f32, f32), reach: f32) -> Vec<Rect> {
        let cell = self.questions.iter().find_map(|q| q.iter().find(|b| b.contains(p))).copied();
        let on = self.boxes.iter().filter(|b| b.grow(reach * self.pt).contains(p)).filter(|b| cell.is_none_or(|c| !b.contains(p) || b.area() < 1.1 * c.area()));
        cell.into_iter().chain(on.copied()).collect()
    }

    /// The words of a control with the shape `b`, whichever of them the finger is close to. `alone`: it is on one that is a control of
    /// its own.
    fn within<'s>(&'s self, b: &Rect, p: (f32, f32), alone: bool, v: &mut Vec<&'s Label>) {
        let (pt, size) = (self.pt, self.size);
        let on_it = b.contains(p);
        // those in a smaller shape that the finger isn't on belong to that one
        let others = |l: &Label| self.boxes.iter().any(|c| c.area() < 0.8 * b.area() && c.contains(l.at.center()) && b.contains(c.center()) && !c.contains(p));
        // two rows can share an outline, and a high tile has its words anywhere in the middle
        let same_row = |l: &Label| b.h <= 70.0 * pt || (l.at.center().1 - p.1).abs() <= ROW * pt || (l.at.center().0 - b.center().0).abs() < 0.1 * b.w;
        // one outside of it is another control
        let its_switches: Vec<Rect> = self.switches.iter().copied().filter(|s| b.contains(s.center())).collect();
        let its = |l: &&Label| b.contains(l.at.center()) && same_row(l) && !others(l) && !beside_a_switch(l, &its_switches);
        let mut own: Vec<&Label> = self.words.iter().filter(its).collect();
        own.sort_by(|x, y| off(x, p).total_cmp(&off(y, p)));
        let Some(first) = own.first().copied() else { return };
        let bar = b.w >= 0.97 * size.0 && (b.y < 0.07 * size.1 || b.bottom() > size.1 - 40.0 * pt);
        // a button from edge to edge, with its price beside the word, is no bar
        let bar = bar && !priced(&own);
        let level: Vec<&Label> = own.iter().copied().filter(|l| is_level(l, first)).collect();
        if on_it && (alone || bar) || are_tabs(&level) {
            v.push(first);
        } else if !bar {
            v.extend(own);
            // read with its gaps
            v.extend(self.all.iter().filter(its));
        }
    }

    /// The word below or beside each icon that the finger is on, also where the drawing was read as letters. One with its word below has
    /// all of its column, half-way to the words beside it. True if it is on one of those: the row at that height is other icons then.
    fn below_an_icon<'s>(&'s self, p: (f32, f32), shapes: &[Rect], v: &mut Vec<&'s Label>) -> bool {
        let pt = self.pt;
        let read = self.words.iter().filter(|l| is_sign(l)).map(|l| l.at.grow(8.0 * pt));
        let tiles = shapes.iter().filter(|b| b.contains(p) && self.words.iter().filter(|l| b.contains(l.at.center())).all(is_sign)).copied();
        let words = || self.words.iter().filter(|l| !is_sign(l) && !beside_a_switch(l, &self.switches));
        // those in a shape of their own belong to that one. The pointer looks like an icon, too, and can rest above a button
        let apart = |l: &Label, r: &Rect| self.boxes.iter().any(|b| b.contains(l.at.center()) && !b.contains(r.center()));
        let (mut found, mut column) = (Vec::new(), false);
        // one alone can be the pointer above a word of a row
        let has_a_word = |r: &Rect| words().any(|l| (-6.0 * pt..30.0 * pt).contains(&(l.at.y - r.bottom())) && (l.at.center().0 - r.center().0).abs() < 0.5 * r.w.max(l.at.w));
        let in_a_row = |r: &Rect| self.icons.iter().any(|o| (o.center().1 - r.center().1).abs() < 0.5 * r.h.max(o.h) && (o.center().0 - r.center().0).abs() > 0.7 * r.w.max(o.w) && has_a_word(o));
        for r in self.icons.iter().copied().chain(read).chain(tiles) {
            let below = words()
                .filter(|l| (-6.0 * pt..30.0 * pt).contains(&(l.at.y - r.bottom())) && (l.at.center().0 - r.center().0).abs() < 0.5 * r.w.max(l.at.w) && !apart(l, &r))
                .min_by(|a, b| a.at.y.total_cmp(&b.at.y));
            if let Some(l) = below {
                let x = l.at.center().0;
                let half = words().filter(|o| *o != l && is_level(o, l)).map(|o| (o.at.center().0 - x) / 2.0);
                let (left, right) = half.fold((-50.0 * pt, 50.0 * pt), |(a, b), d| if d < 0.0 { (a.max(d), b) } else { (a, b.min(d)) });
                if (r.y - 4.0 * pt..=l.at.bottom()).contains(&p.1) && (left..=right).contains(&(p.0 - x)) || r.grow(4.0 * pt).contains(p) {
                    found.push(l);
                    column |= in_a_row(&r);
                }
                continue;
            }
            if !r.grow(4.0 * pt).contains(p) {
                continue;
            }
            let beside = words()
                .filter(|l| (l.at.center().1 - r.center().1).abs() < 0.5 * r.h && !apart(l, &r))
                .map(|l| (l, (l.at.x - r.right()).max(r.x - l.at.right())))
                .filter(|(_, gap)| (-4.0 * pt..26.0 * pt).contains(gap))
                .min_by(|a, b| a.1.total_cmp(&b.1));
            found.extend(beside.map(|(l, _)| l));
        }
        v.extend(found);
        column
    }
}

const TO: [&str; 14] = ["to", "an", "\u{e0}", "para", "a", "aan", "till", "til", "do", "\u{43a}\u{43e}\u{43c}\u{443}", "\u{5b9b}\u{5148}", "\u{6536}\u{4ef6}\u{4eba}", "\u{bc1b}\u{b294} \u{c0ac}\u{b78c}", "\u{625}\u{644}\u{649}"];
const CC: [&str; 31] = [
    "cc", "bcc", "cco", "ccn", "cci", "cc/bcc", "kopie", "blindkopie", "copie", "copie cachée", "copia", "copia nascosta", "kopia", "hemlig kopia", "ukryta kopia", "kopi", "blindkopi", "skjult kopi", "kopio", "piilokopio", "dw", "udw", "bk", "копия", "скрытая копия",
    "抄送", "密送", "副本", "密件副本", "参照", "참조",
];
const FROM: [&str; 16] = ["from", "von", "de", "da", "van", "från", "fra", "od", "lähettäjä", "от", "gönderen", "差出人", "发件人", "寄件人", "보낸 사람", "من"];
const SUBJECT: [&str; 17] = ["subject", "betreff", "objet", "asunto", "oggetto", "assunto", "onderwerp", "ämne", "emne", "aihe", "temat", "тема", "konu", "件名", "主题", "主旨", "제목"];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Head {
    To,
    Cc,
    From,
    Subject,
    Other,
}

/// "Cc: Eve" in its two parts, and what the first one means.
fn head_of(s: &str) -> Option<(Head, String, String)> {
    let (h, rest) = s.split_once([':', '\u{ff1a}'])?;
    let h = fold(h);
    // a time of day and a link have such a sign, too
    if h.is_empty() || h.split(' ').count() > 3 || h.contains(|c: char| c.is_ascii_digit()) || rest.starts_with("//") {
        return None;
    }
    let one = |w: &str| match w {
        w if TO.contains(&w) => Head::To,
        w if CC.contains(&w) => Head::Cc,
        w if FROM.contains(&w) => Head::From,
        w if SUBJECT.contains(&w) => Head::Subject,
        _ => Head::Other,
    };
    // Mail folds "Cc/Bcc, From" into one line, and shows only the sender there
    let parts: Vec<Head> = h.split([',', '/']).map(|w| one(w.trim())).collect();
    let kind = match one(&h) {
        Head::Other if parts.len() > 1 && !parts.contains(&Head::Other) => if parts.contains(&Head::From) { Head::From } else { Head::Cc },
        k => k,
    };
    Some((kind, h, rest.trim().to_owned()))
}

/// Whom a message says at its top that it goes to: every name in "To", "Cc" and "Bcc". `chat`: it has a field for the text at its lower
/// end, and then such a line further down is something that somebody wrote.
fn addressed(all: &[Label], size: (f32, f32), pt: f32, chat: bool) -> Option<String> {
    let head = |l: &Label| head_of(&l.text);
    let is_head = |l: &Label| head(l).is_some();
    let side = |l: &Label| if right_to_left_label(&l.text) { size.0 - l.at.right() } else { l.at.x };
    let to = all.iter().filter(|l| head(l).is_some_and(|h| h.0 == Head::To)).min_by(|a, b| a.at.y.total_cmp(&b.at.y))?;
    if chat && (to.at.y > 0.2 * size.1 || side(to) > 22.0 * pt) || to.at.y > 0.45 * size.1 {
        return None;
    }
    // the next ones of the same head: anybody can write "To: Ann" into a page
    let below = |l: &&Label| l.at.y > to.at.y && l.at.y - to.at.y < 260.0 * pt && (side(l) - side(to)).abs() < 8.0 * pt && is_head(l);
    if !chat && !all.iter().any(|l| below(&l)) {
        return None;
    }
    let value = |l: &Label| {
        let row = |o: &&Label| *o != l && (o.at.center().1 - l.at.center().1).abs() < 8.0 * pt;
        let mut v = head(l).map(|h| h.2).unwrap_or_default();
        let mut beside: Vec<&Label> = all.iter().filter(row).collect();
        beside.sort_by(|a, b| a.at.x.total_cmp(&b.at.x));
        beside.iter().for_each(|o| v = format!("{v} {}", o.text));
        // names that go on in the next line
        let mut y = l.at.center().1;
        while v.trim_end().ends_with([',', '、', '،']) {
            let next = all.iter().filter(|o| o.at.center().1 > y + 8.0 * pt && o.at.center().1 < y + 44.0 * pt && !is_head(o)).min_by(|a, b| a.at.y.total_cmp(&b.at.y));
            let Some(n) = next else { return format!("{} and more that can't be read", v.trim()) };
            v = format!("{v} {}", n.text);
            y = n.at.center().1;
        }
        v.trim().to_owned()
    };
    let mut who = value(to);
    let level = |l: &&Label| *l != to && (l.at.y - to.at.y).abs() < 260.0 * pt && (side(l) - side(to)).abs() < 8.0 * pt;
    // the head ends with the subject
    let end = all.iter().filter(level).filter(|l| l.at.y > to.at.y && head(l).is_some_and(|h| h.0 == Head::Subject)).map(|l| l.at.y).fold(f32::MAX, f32::min);
    for l in all.iter().filter(level).filter(|l| l.at.y < end) {
        // whoever else gets it, in whatever language
        if let Some((_, h, _)) = head(l).filter(|h| h.0 == Head::Cc || h.0 == Head::Other && !chat && l.at.y > to.at.y) {
            let v = value(l);
            if !v.is_empty() {
                who = format!("{who}; {}: {v}", h.to_uppercase());
            }
        }
    }
    (!who.is_empty()).then_some(who)
}

/// The text of a message that has a page of its own: all between its head and the keyboard, its subject included. None: there is no such
/// head, a line stands in it that is none of its parts, or it may go on under the keyboard.
fn message(lines: &[TextLine], size: (f32, f32), pt: f32, keys: f32) -> Option<String> {
    let mut v: Vec<&TextLine> = lines.iter().collect();
    v.sort_by(|a, b| a.bounds.y.total_cmp(&b.bounds.y));
    let to = v.iter().find(|l| l.bounds.y < 0.45 * size.1 && head_of(&l.text).is_some_and(|h| h.0 == Head::To))?;
    let row = |a: &TextLine, b: &TextLine| (a.bounds.center().1 - b.bounds.center().1).abs() < 8.0 * pt;
    // in this order from the top down, each once: a second "Subject:" was written by somebody
    let mut heads: Vec<(&TextLine, Head)> = vec![(to, Head::To)];
    for l in v.iter().filter(|l| l.bounds.y > to.bounds.y && l.bounds.y - to.bounds.y < 260.0 * pt && (l.bounds.x - to.bounds.x).abs() < 8.0 * pt) {
        let Some((k, ..)) = head_of(&l.text).filter(|h| h.0 != Head::Other) else { continue };
        heads.push((l, k));
        if k == Head::Subject {
            break;
        }
    }
    let (last, kind) = *heads.last().filter(|_| heads.len() > 1)?;
    let of_head = |l: &TextLine| heads.iter().any(|(h, _)| row(h, l));
    let below: Vec<&TextLine> = v.iter().copied().filter(|l| l.bounds.center().1 > to.bounds.center().1 && !of_head(l)).collect();
    if below.iter().any(|l| l.bounds.y < last.bounds.y || l.bounds.bottom() > keys - 24.0 * pt) {
        return None;
    }
    let mut subject = String::new();
    if kind == Head::Subject {
        subject = head_of(&last.text).map(|h| h.2).unwrap_or_default();
        let mut beside: Vec<&TextLine> = v.iter().copied().filter(|l| !std::ptr::eq(*l, last) && row(last, l)).collect();
        beside.sort_by(|a, b| a.bounds.x.total_cmp(&b.bounds.x));
        beside.iter().for_each(|l| subject = format!("{subject} {}", l.text));
    }
    Some(below.iter().fold(subject, |s, l| format!("{s} {}", l.text)).trim().to_owned())
}

fn right_to_left_label(s: &str) -> bool {
    s.chars().find(|c| c.is_alphabetic()).is_some_and(|c| matches!(c as u32, 0x590..=0x8ff))
}

/// What the picture says about an input.
#[derive(Clone, Debug, PartialEq)]
struct Hit {
    act: Act,
    what: String,
    /// What a field or a box says, or the step's own words.
    text: Option<String>,
    /// The field that `text` stands in, and that goes out.
    field: Option<Written>,
    /// What it deletes or allows.
    thing: Option<Thing>,
}

/// A cross, as beside a search field, sends nothing: ink along both diagonals and none between them.
fn is_cross(f: &Frame, p: (f32, f32), pt: f32) -> bool {
    let planes = f.planes();
    let at = |x: f32, y: f32| {
        let (x, y) = (x.round() as i64, y.round() as i64);
        let inside = x >= 0 && y >= 0 && x < planes.width as i64 && y < planes.height as i64;
        inside.then(|| planes.y[y as usize * planes.stride_y as usize + x as usize] as i32)
    };
    // the finger may be off its middle by a little
    for r in [4.0f32, 5.0, 6.0, 7.0] {
        for dx in -3..=3 {
            for dy in -3..=3 {
                let c = (p.0 + dx as f32 * 1.5 * pt, p.1 + dy as f32 * 1.5 * pt);
                let r = r * pt;
                let Some(ink) = at(c.0, c.1) else { continue };
                let arm = |x: f32, y: f32| [0.45f32, 0.75].iter().all(|k| at(c.0 + x * r * k, c.1 + y * r * k).is_some_and(|v| (v - ink).abs() < 40));
                let gap = |x: f32, y: f32| at(c.0 + x * r, c.1 + y * r).is_some_and(|v| (v - ink).abs() > 70);
                let (d, a) = ([(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)], [(0.8, 0.0), (-0.8, 0.0), (0.0, 0.8), (0.0, -0.8)]);
                if d.iter().all(|(x, y)| arm(*x, *y)) && a.iter().all(|(x, y)| gap(*x, *y)) {
                    return true;
                }
            }
        }
    }
    false
}

/// The address of a page and nothing else, as in a browser's field.
fn is_address(s: &str) -> bool {
    let s = s.trim();
    !s.contains(char::is_whitespace) && s.rsplit_once('.').is_some_and(|(a, b)| !a.is_empty() && b.chars().take_while(|c| c.is_ascii_alphabetic()).count() >= 2)
}

/// Where a message is written.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Written {
    at: Rect,
    /// It is a field and no more. Else it may hold a photo, or text that the reader can't tell from it.
    plain: bool,
    /// It looks like a list as well.
    list: bool,
    /// It looks like a wide button or a row of a page as well.
    perhaps: bool,
}

/// The field at the lower end of a screen in which a message is written. Its text, None while only a prompt is in it.
fn composer(see: &Fields, all: &[Label], p: (f32, f32), (w, h): (f32, f32), pt: f32) -> Option<(Written, Option<String>)> {
    // inside the field, or a finger's width from its end on either side
    let near = [0.0, -48.0, -80.0, 48.0, 80.0].map(|d| (p.0 + d * pt, p.1));
    let near = || near.iter().filter(|q| q.0 > 0.0 && q.0 < w);
    // under it only the keyboard, and the bar at the bottom
    let keys = see.keyboard().map_or(h, |k| k.y);
    let fits = |b: &Rect| b.w >= 0.35 * w && b.center().1 >= 0.35 * h && !all.iter().any(|l| l.at.y > b.bottom() + 12.0 * pt && l.at.y < keys);
    if let Some(f) = near().find_map(|q| see.at(*q)) {
        return fits(&f.bounds).then_some((Written { at: f.bounds, plain: true, list: false, perhaps: false }, f.text.filter(|_| !f.faint)));
    }
    // one with a photo in it, or that has grown over half of the screen. A card that the lower edge cuts off is none
    if let Some(b) = near().find_map(|q| see.more_than_a_field(*q)).filter(|b| fits(&b.bounds) && (2.0 * pt..90.0 * pt).contains(&(keys - b.bounds.bottom()))) {
        return Some((Written { at: b.bounds, plain: false, list: b.list, perhaps: false }, b.text));
    }
    // a button or a tile further up is none, though nothing with words stands below it
    let (f, one) = near().find_map(|q| see.perhaps(*q)).filter(|(f, _)| fits(&f.bounds) && keys - f.bounds.bottom() < 90.0 * pt)?;
    Some((Written { at: f.bounds, plain: one, list: false, perhaps: true }, f.text.filter(|_| !f.faint)))
}

impl Exec<'_> {
    /// Asks the user before an input that they have to know of, and returns once they said yes to exactly that.
    pub(super) fn gate(&mut self, t: Touch) -> Result<()> {
        let wish = self.wish_for(t);
        if matches!(t, Touch::None | Touch::App) && wish.is_none() {
            return Ok(());
        }
        let deed = self.deed(t, wish.as_ref())?;
        let Some(deed) = deed else {
            if matches!(t, Touch::Return) {
                self.focus_may_go();
            } else {
                self.not_only_typed();
            }
            return Ok(());
        };
        if let Some(j) = &mut self.judged {
            j.deed = Some(deed.clone());
        }
        if matches!(t, Touch::Lift | Touch::Over(_)) || self.holding && matches!(t, Touch::None) {
            return Err(Error::new(Code::NotPermitted, format!("{} needs the user's yes, and no finger can wait for that. Nothing was pressed there: use `tap`", deed.what)));
        }
        // what the yes will be good for, if it is one. The last look before the press puts it right
        if self.many.is_some() {
            self.row = Row::of(&deed);
        }
        let (core, ask, phone) = (self.core, self.ask, self.u.called());
        if core.approvals.covers(ask.client.id, &self.u.udid, self.u.locks.load(SeqCst), &deed) {
            if deed.act == Act::Send {
                *lock(&self.u.wrote) = None;
            }
            self.focus_may_go();
            self.asked_once(wish.is_some());
            self.u.may_look()?;
            return self.check();
        }
        debug::note("approval", json!({ "act": deed.act }));
        let deed_sends = deed.act == Act::Send;
        let hands_off = std::mem::replace(&mut self.hands_off, true);
        let before = Instant::now();
        let r = core.needs_yes(ask, &self.u.udid, &phone, deed, &mut Screen { x: self, t, wish: wish.clone() });
        self.hands_off = hands_off;
        self.clock.wait += before.elapsed();
        self.note_refusal(&r);
        r?;
        self.asked_once(wish.is_some());
        if deed_sends {
            // it is on its way now, and the next text is another one
            *lock(&self.u.wrote) = None;
        }
        self.focus_may_go();
        // the user may have locked it with the same hand
        self.u.may_look()?;
        self.check()
    }

    /// Before a finger that `press` left down is let go of without a `release`: what it was moved over was looked at then, but
    /// another page can have come under it since. Then it goes back to where it came down.
    pub(super) fn off_what_presses(&mut self) {
        let Some(f) = self.u.held().filter(|f| !f.is_back()) else { return };
        // in doubt it goes back as well
        if self.deed(Touch::Lift, None).map_or(true, |d| d.is_some()) {
            let _ = self.only_point(f.from);
        }
    }

    /// For a step with a way of its own, before anything of it: its inputs come one after the other with looks between them, and
    /// none of them says what the step is about.
    pub(super) fn ask_for_step(&mut self) -> Result<()> {
        if self.wish.is_none() || self.wish_at != plan::Asks::First {
            return Ok(());
        }
        self.look_first()?;
        self.gate(Touch::None)
    }

    /// What the agent wants the user asked about, if this input is the one to ask at.
    fn wish_for(&self, t: Touch) -> Option<String> {
        if self.many.is_some() {
            return self.wish.clone();
        }
        let now = match self.wish_at {
            plan::Asks::First | plan::Asks::Press => true,
            plan::Asks::Return => matches!(t, Touch::Return | Touch::Mails) && self.row.as_ref().is_none_or(|r| r.left == 0),
            plan::Asks::Own => false,
        };
        self.wish.clone().filter(|_| now)
    }

    /// A step presses once, or was asked about as a whole. Return can go out several times in a step.
    fn asked_once(&mut self, wished: bool) {
        if wished && self.wish_at != plan::Asks::Return {
            self.wish = None;
        }
    }

    /// One question about all Returns of the step and what is typed between them, before anything of it goes out. The user
    /// reads one that has everything in it, and not the tenth of ten. Whether it was asked: not without the agent's wish, nor
    /// where all of it can't be shown, nor where each is asked about anyway.
    pub(super) fn ask_for_row(&mut self, left: &Left) -> Result<bool> {
        self.row = None;
        if self.wish.is_none() || self.wish_at != plan::Asks::Return || !left.several() {
            return Ok(false);
        }
        let many = left.in_words();
        if many.text.as_ref().is_some_and(|t| t.chars().count() > crate::approval::TEXT) || self.sends_anyway(left.key)? {
            return Ok(false);
        }
        self.look_first()?;
        self.many = Some(many);
        let wish = self.wish.clone();
        // nor where too little stands on the page to know it again after a Return
        if !self.deed(Touch::None, wish.as_ref())?.is_some_and(|d| d.here.is_some_and(|h| h.tells())) {
            self.many = None;
            return Ok(false);
        }
        let r = self.gate(Touch::None);
        self.many = None;
        if r.is_err() {
            self.row = None;
        }
        if let Some(row) = &mut self.row {
            (row.secret, row.left) = (left.secret, left.returns);
        }
        r.map(|()| true)
    }

    /// Before the next Return: the yes to all of them is good for the same page, app and person. Else the user
    /// is asked about what is left, and also where it can't be told.
    pub(super) fn row_holds(&mut self, left: &Left) -> Result<()> {
        if !self.of_a_row() {
            return Ok(());
        }
        let sent = self.row.as_ref().and_then(|r| r.sent);
        while sent.is_some_and(|t| t.elapsed() < LEADS) {
            self.pump(Duration::from_millis(50))?;
        }
        self.settle()?;
        let f = self.now()?;
        let wish = self.wish.clone();
        let (Some(mut row), Some(d)) = (self.row.take(), self.deed(Touch::None, wish.as_ref())?) else { return Ok(()) };
        // the first line of a note becomes its title
        let ours = |t: &String| lock(&self.u.wrote).as_ref().is_some_and(|w| alike(&w.pieces.concat()) == alike(t));
        let (app, to) = (d.app == row.app, d.to == row.to || row.to.is_none() && d.to.as_ref().is_some_and(ours));
        if app && to && self.goes_on_here(&mut row, &f)? {
            self.row = Some(Row { to: d.to, ..row });
            return Ok(());
        }
        debug::note("approval", json!({ "row": "ends", "same app": app, "same title": to }));
        self.ask_for_row(left).map(drop)
    }

    /// The page is the one of the yes but for what we typed, and the last letters came up where those before them did. Where a
    /// Return without letters goes isn't to be seen: then only the page counts.
    fn goes_on_here(&mut self, row: &mut Row, f: &Frame) -> Result<bool> {
        let (now, last) = (self.here(f, row.to.is_some())?, row.last.take());
        let field = match &last {
            Some(t) => {
                let lines = self.lines(f)?;
                let at = lines.iter().rev().find(|l| alike(&l.text).contains(t.as_str())).map(|l| l.bounds.center());
                at.and_then(|p| Fields::new(&f.planes(), &lines).at(p)).map(|f| f.bounds)
            }
            None => None,
        };
        let ours = Ours { typed: last.as_deref(), secret: row.secret, at: row.at, field, returned: std::mem::take(&mut row.returned) };
        match row.here.is_still(&now, &ours) {
            Ok(s) => {
                (row.at, row.here) = (s.at, now);
                Ok(true)
            }
            Err(why) => {
                debug::note("approval", json!({ "another page": why }));
                Ok(false)
            }
        }
    }

    fn here(&mut self, f: &Frame, named: bool) -> Result<Here> {
        let lines = self.lines(f)?;
        let (size, pt) = ((size_of(f).0 as f32, size_of(f).1 as f32), vision::point_scale(size_of(f).0, size_of(f).1));
        let bottom = vision::keyboard(&f.planes()).map_or(size.1, |k| k.y);
        let p = self.pointer_at(size_of(f));
        let pointer = Some(Rect::new(p.0, p.1, 0.0, 0.0).grow(DISC * pt));
        Ok(Here::of(Sheet { lines: &lines, size, pt, bottom, named, pointer, look: Thumb::of(&**f) }, &alike))
    }

    /// After the last line, if no Return follows: the page can have changed under it, and then nobody knows where it went.
    pub(super) fn last_line(&mut self) -> Result<()> {
        if !self.of_a_row() || self.row.as_ref().is_some_and(|r| r.last.is_none()) {
            return Ok(());
        }
        self.settle()?;
        let f = self.now()?;
        if let Some(mut row) = self.row.take()
            && self.goes_on_here(&mut row, &f)?
        {
            return Ok(());
        }
        Err(Error::new(Code::NotConfirmed, "All lines were typed, but the page changed after the last line break, so where the last line went can't be told. Look at the image before you type it again"))
    }

    /// One yes for several Returns is at work.
    pub(super) fn of_a_row(&self) -> bool {
        self.row.is_some()
    }

    /// A Return of several went out. What it leads to can take a while to come. Once the step is over that is
    /// nobody's business: it may open another page, as sending does.
    pub(super) fn row_sent(&mut self, last: bool) {
        if last {
            self.row = None;
        }
        if let Some(r) = &mut self.row {
            (r.sent, r.returned, r.left) = (Some(Instant::now()), true, r.left.saturating_sub(1));
        }
    }

    /// The field of a chat, or keys that send wherever they are pressed.
    fn sends_anyway(&mut self, key: &str) -> Result<bool> {
        if plan::Key::of(key).commands() {
            return Ok(true);
        }
        let f = self.now()?;
        let lines = self.lines(&f)?;
        let (size, pt) = ((size_of(&f).0 as f32, size_of(&f).1 as f32), vision::point_scale(size_of(&f).0, size_of(&f).1));
        let (all, planes) = (labels(&lines), f.planes());
        let see = Fields::new(&planes, &lines);
        let keys = see.keyboard().map_or(size.1, |k| k.y);
        let at = (1..=8).map(|i| (size.0 * 0.5, keys - i as f32 * 16.0 * pt));
        Ok(at.filter(|p| p.1 > 0.35 * size.1).any(|p| composer(&see, &all, p, size, pt).is_some_and(|(w, _)| !w.list && !w.perhaps)))
    }

    /// Ends the step: from now on [`Exec::check`] fails with it, so no other way is tried.
    fn note_refusal(&mut self, r: &Result<()>) {
        if let Err(e) = r
            && matches!(e.code, Code::NeedsApproval | Code::Declined)
        {
            self.refused = Some(e.clone());
        }
    }

    /// Keeps what was typed until something is sent or another app comes, over several calls: all of it goes out together. Secrets
    /// are only counted.
    pub(super) fn note_typed(&mut self, text: &str, secret: bool) {
        if text.is_empty() {
            return;
        }
        if let Some(r) = &mut self.row {
            r.last = Some(alike(text)).filter(|t| !t.is_empty());
        }
        let first = self.last.clone();
        let mut w = lock(&self.u.wrote);
        let w = w.get_or_insert_with(|| Wrote { pieces: Vec::new(), secret: false, before: first.clone(), alone: true, landed: None });
        w.landed = first.map(|f| (f, Instant::now()));
        w.secret |= secret;
        w.pieces.push(if secret { format!("[{} characters that are kept secret]", text.chars().count()) } else { text.to_owned() });
    }

    pub(super) fn typed_on_a_new_line(&self) {
        if let Some(p) = lock(&self.u.wrote).as_mut().and_then(|w| w.pieces.last_mut()) {
            p.push('\n');
        }
    }

    /// Something else than letters went to the phone: it may have put in or taken out a part that doesn't show.
    pub(super) fn not_only_typed(&self) {
        if let Some(w) = lock(&self.u.wrote).as_mut() {
            w.alone = false;
            w.landed = None;
        }
    }

    /// From here on nobody knows whether the letters that were typed last still tell where the next key goes.
    fn focus_may_go(&self) {
        if let Some(w) = lock(&self.u.wrote).as_mut() {
            w.landed = None;
        }
    }

    /// The field that surely has the focus: the letters that were typed last came up in it, and nothing but letters went out since.
    /// With the picture from before them, as a box that wasn't there yet may have taken the focus.
    fn focused(&mut self, f: &Frame, lines: &[TextLine]) -> Result<Option<(Rect, Vec<Rect>, Frame)>> {
        /// By then the user may have touched another field, which hardly shows.
        const LONGEST: Duration = Duration::from_secs(30);
        let Some((n, (before, at))) = lock(&self.u.wrote).as_ref().filter(|w| !w.secret).and_then(|w| Some((alike(w.pieces.last()?), w.landed.clone()?))) else { return Ok(None) };
        // a letter or two stand everywhere
        if n.chars().count() < 3 || at.elapsed() > LONGEST || size_of(&before) != size_of(f) {
            return Ok(None);
        }
        let old = self.lines(&before)?;
        let places = |v: &[TextLine]| v.iter().filter(|l| alike(&l.text).contains(&n)).map(|l| l.bounds).collect::<Vec<_>>();
        let (had, now) = (places(&old), places(lines));
        let planes = f.planes();
        let see = Fields::new(&planes, lines);
        let mut fields: Vec<Rect> = now.iter().filter_map(|r| see.at(r.center())).map(|f| f.bounds).collect();
        fields.dedup();
        let [field] = fields[..] else { return Ok(None) };
        let new = now.len() > had.len() && !had.iter().any(|r| field.contains(r.center()));
        Ok(new.then_some((field, now, before)))
    }

    /// A box that Return may press, though nothing proves that it is more than a card of the page: it may have been there before the
    /// first picture that is known.
    fn may_be_a_box(&mut self, f: &Frame, lines: &[TextLine]) -> Result<Option<vision::Popup>> {
        let wrote = self.wrote_here();
        let asks = |p: &vision::Popup, like_one: bool| like_one || wide_one_asks(p, &says_in_full(p, lines), wrote);
        let Some(first) = vision::popup_shape(&f.planes(), lines, &asks) else { return Ok(None) };
        let Some((field, typed, before)) = self.focused(f, lines)? else { return Ok(Some(first)) };
        // those that stood there already as the letters went into the field beside them
        let old = std::cell::RefCell::new(Vec::new());
        let had = self.lines(&before)?;
        vision::popup_shape(&before.planes(), &had, &|p, _| {
            old.borrow_mut().push(p.clone());
            false
        });
        let old = old.into_inner();
        let beside = |p: &vision::Popup| p.bounds.intersect(&field).area() <= 0.0 && !typed.iter().any(|r| p.bounds.contains(r.center())) && old.iter().any(|o| o.bounds.iou(&p.bounds) > 0.95 && alike(&o.text) == alike(&p.text));
        Ok(vision::popup_shape(&f.planes(), lines, &|p, like_one| asks(p, like_one) && !beside(p)))
    }

    /// The text of a field as it goes out, for the question, and again if it is all of it for certain. The letters that were typed
    /// are known better than the reader sees them, and a long text shows only its end.
    fn whole(&mut self, seen: &str, f: Written, lines: &[TextLine], pt: f32) -> Result<(String, Option<String>)> {
        let wrote = lock(&self.u.wrote).clone();
        let field = f.at;
        // a field that has grown scrolls, and a narrow one runs out at its left
        let first = lines.iter().filter(|l| field.contains(l.bounds.center())).map(|l| l.bounds.x - field.x).fold(f32::MAX, f32::min);
        let hides = !f.plain || field.h > LOW * pt || first < 5.0 * pt;
        let as_seen = || if hides { (format!("{seen}{MORE_OF_IT}"), None) } else { (seen.to_owned(), Some(seen.to_owned())) };
        let Some(w) = wrote else {
            return Ok(as_seen());
        };
        let all = w.pieces.concat();
        if w.secret {
            return Ok((all, None));
        }
        if seen.is_empty() {
            // the letters are on their way, and nobody has read them there
            return Ok((if hides { format!("{all}{MORE_OF_IT}") } else { all }, None));
        }
        // a key may have taken a letter out, and only the reader knows
        if !w.alone {
            return Ok(as_seen());
        }
        let mine = (0..w.pieces.len()).map(|i| (i, w.pieces[i..].concat())).find(|(_, t)| same_letters(t, seen));
        if let Some((i, t)) = mine {
            return Ok(if !hides || i == 0 && f.plain && self.was_empty(&w, field, pt)? { (t.clone(), Some(t)) } else { (format!("{t}{MORE_OF_IT}"), None) });
        }
        // a long one: iOS may have corrected a word in the part that doesn't show
        if hides && holds_letters(&all, seen) {
            return Ok((format!("{all}{MORE_OF_IT}"), None));
        }
        // it reads differently from what was typed. The user sees what stands there, and no yes from before is for that
        Ok((as_seen().0, None))
    }

    /// See [`composer`]. A list is one only if what was typed stands in it.
    fn written(&self, see: &Fields, all: &[Label], p: (f32, f32), size: (f32, f32), pt: f32) -> Option<(Written, Option<String>)> {
        let typed = || lock(&self.u.wrote).as_ref().and_then(|w| w.pieces.last().cloned()).map(|t| alike(&t)).filter(|t| !t.is_empty());
        composer(see, all, p, size, pt).filter(|(w, t)| !w.list || typed().is_some_and(|n| t.as_deref().is_some_and(|t| alike(t).contains(&n))))
    }

    /// A field that nobody recognises, as its ground has a colour or it has no edge on a picture: the lowest line with our letters stands
    /// for it. On a plain page such a line can be a note as well. There only an arrow or the like at its height counts, not Return.
    fn by_our_letters(&mut self, p: (f32, f32), press: bool, f: &Frame, lines: &[TextLine], size: (f32, f32), pt: f32) -> Result<Option<(Written, Option<String>)>> {
        let Some(w) = lock(&self.u.wrote).clone().filter(|w| !w.secret) else { return Ok(None) };
        let (all, last) = (alike(&w.pieces.concat()), w.pieces.last().map(|t| alike(t)).unwrap_or_default());
        let long = |t: &str| t.chars().count() >= 3;
        let has = |l: &TextLine| {
            let l = alike(&l.text);
            !all.is_empty() && l.ends_with(&all) || long(&l) && all.ends_with(&l) || long(&last) && l.contains(&last)
        };
        let planes = f.planes();
        let keys = Fields::new(&planes, lines).keyboard().map_or(size.1, |k| k.y);
        let Some(line) = lines.iter().filter(|l| l.bounds.center().1 > 0.35 * size.1 && l.bounds.y < keys && has(l)).max_by(|a, b| a.bounds.y.total_cmp(&b.bounds.y)) else { return Ok(None) };
        let b = line.bounds;
        if keys - b.bottom() > 130.0 * pt || lines.iter().any(|l| l.bounds.y > b.bottom() + 12.0 * pt && l.bounds.y < keys) || p.1 < b.y - 30.0 * pt || p.1 > keys {
            return Ok(None);
        }
        let own = has_own_ground(f, b, pt);
        if !own && (!press || (p.1 - b.center().1).abs() > 30.0 * pt || !self.is_on_an_icon(p, pt)?) {
            return Ok(None);
        }
        // not all of it may show, so no yes for a task covers it
        Ok(Some((Written { at: b.grow(10.0 * pt), plain: false, list: false, perhaps: true }, Some(line.text.clone()))))
    }

    /// In the picture from before the pointer came, which looks like an icon itself. True if there is none.
    fn is_on_an_icon(&mut self, p: (f32, f32), pt: f32) -> Result<bool> {
        let Some(f) = self.away.clone().filter(|_| self.away_clear) else { return Ok(true) };
        let lines = self.lines(&f)?;
        Ok(vision::elements(&f.planes(), &lines).iter().any(|e| e.kind == vision::ElementKind::Icon && e.bounds.grow(4.0 * pt).contains(p)))
    }

    /// What may be a button or a row as well is no field while the letters surely go into another one.
    fn is_elsewhere(&mut self, w: &Written, f: &Frame, lines: &[TextLine]) -> Result<bool> {
        Ok(w.perhaps && self.focused(f, lines)?.is_some_and(|(field, ..)| field.intersect(&w.at).area() <= 0.0))
    }

    /// Nothing stood in the field before the first letter.
    fn was_empty(&mut self, w: &Wrote, field: Rect, pt: f32) -> Result<bool> {
        let Some(f) = w.before.clone() else { return Ok(false) };
        let lines = self.lines(&f)?;
        let at = (field.center().0, field.bottom() - 16.0 * pt);
        let size = (size_of(&f).0 as f32, size_of(&f).1 as f32);
        Ok(matches!(composer(&Fields::new(&f.planes(), &lines), &labels(&lines), at, size, pt), Some((_, None))))
    }

    fn wrote_here(&self) -> bool {
        lock(&self.u.wrote).is_some()
    }

    /// The same for something that is no press on this screen, such as a link. The phone has to stay as it is meanwhile.
    pub(super) fn ask_about(&mut self, act: Act, what: String) -> Result<()> {
        let mut deed = Deed::new(act, what);
        deed.reason = self.wish.take();
        self.ask_fixed(deed)
    }

    fn ask_fixed(&mut self, deed: Deed) -> Result<()> {
        let (core, ask, phone) = (self.core, self.ask, self.u.called());
        let hands_off = std::mem::replace(&mut self.hands_off, true);
        let d = deed.clone();
        let r = core.needs_yes(ask, &self.u.udid, &phone, deed, &mut Fixed { x: self, deed: d });
        self.hands_off = hands_off;
        self.note_refusal(&r);
        r?;
        self.u.may_look()?;
        self.check()
    }

    /// One question for all that the task names.
    pub(super) fn ask_for_task(&mut self) -> Result<()> {
        let v = std::mem::take(&mut self.wishes);
        let deed = crate::task::question(&v, self.wish.take())?;
        self.ask_fixed(deed)?;
        self.core.approvals.grant(crate::task::Task::new(self.ask.client.id, &self.u.udid, self.u.locks.load(SeqCst), v));
        self.notes.push("The user said yes. It covers exactly these, for 10 minutes; anything else is asked about by itself".into());
        Ok(())
    }

    /// While the user thinks: whatever ends it, and else the phone stays awake.
    fn thinks(&mut self) -> Result<()> {
        self.check()?;
        self.may_go_on()?;
        self.u.may_look()?;
        if !self.holding {
            self.u.stay_awake(&|| self.core.barred(self.ask.client.id, self.u));
        }
        Ok(())
    }

    /// What the running step would do with this input now. None: nothing the user has to be asked about.
    fn deed(&mut self, t: Touch, wish: Option<&String>) -> Result<Option<Deed>> {
        let f = self.now()?;
        // nothing of the user's other apps is read
        let closed = self.u.switcher.load(SeqCst);
        let lines = if closed { Arc::default() } else { self.lines(&f)? };
        let all = labels(&lines);
        let (size, pt) = ((size_of(&f).0 as f32, size_of(&f).1 as f32), vision::point_scale(size_of(&f).0, size_of(&f).1));
        let hit = self.hit(t, &f, &lines, &all, size, pt)?;
        let (what, own) = match &self.many {
            Some(m) => (m.what.clone(), m.text.clone()),
            None => (self.names(t, &all, size, pt), matches!(t, Touch::None | Touch::App).then(|| self.doing.1.clone()).flatten()),
        };
        let Some(hit) = hit.or_else(|| wish.map(|_| Hit { act: Act::Other, what, text: own, field: None, thing: None })) else { return Ok(None) };
        let what = match hit.what.strip_prefix("Tap ") {
            Some(rest) if matches!(t, Touch::At(_)) => format!("{} {rest}", self.finger),
            _ => hit.what,
        };
        let mut d = Deed::new(hit.act, what);
        d.thing = hit.thing;
        if d.thing.is_none() && matches!(d.act, Act::Delete | Act::Allow) && let Touch::At(s) = t {
            // the words of the box it stands in. What else is on the page names nothing
            d.thing = vision::popup(&f.planes(), &lines, None).filter(|p| p.bounds.contains(s.p)).and_then(|p| asked(&p));
        }
        d.to = addressed(&all, size, pt, hit.field.is_some()).or_else(|| heading(&lines, &f).filter(|h| !crate::approval::is_clock(h)));
        d.at = Some(f.at());
        if self.many.is_some() {
            d.here = Some(self.here(&f, d.to.is_some())?);
        }
        d.app = self.u.front.known().or_else(|| lock(&self.u.app).clone());
        d.reason = wish.cloned();
        let keys = vision::keyboard(&f.planes()).map_or(size.1, |k| k.y);
        let mut out = message(&lines, size, pt, keys);
        // what is written in a field is what the yes is for, and the page around it may go on, as a chat does
        let sent = hit.text.is_some() && hit.field.is_some();
        let top = hit.field.as_ref().map(|b| b.at.y);
        d.text = match (hit.text, hit.field) {
            (Some(t), Some(b)) => {
                let (shown, all) = self.whole(&t, b, &lines, pt)?;
                out = all;
                Some(shown)
            }
            (Some(t), None) => Some(t),
            (None, _) if closed => None,
            (None, _) => self.quote(&f, &lines, size, pt)?,
        };
        let of_page = !closed && !sent;
        // the charge of the battery is no price
        let bar = if size.1 > size.0 { 0.05 * size.1 } else { 0.0 };
        let page = lines.iter().filter(|l| l.bounds.center().1 > bar).map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n");
        d.all = of_page.then(|| page.clone());
        if sent && d.to.is_none() && let Some(top) = top {
            // nobody could read whom it goes to, so the chat itself has to stay
            d.all = Some(lines.iter().map(|l| (l.bounds.center().1, &l.text)).filter(|l| l.0 > bar && l.0 < top).map(|l| l.1.as_str()).collect::<Vec<_>>().join("\n"));
        }
        if sent || d.act == Act::Send {
            d.inputs = Some(self.u.presses.load(SeqCst));
        }
        d.near = Some(Near { apps: self.apps_in_front(), page, out });
        Ok(Some(d))
    }

    /// The app in front, by its ID and its name. What our own actions opened last counts only if the phone doesn't say.
    fn apps_in_front(&self) -> Vec<String> {
        let Some(id) = self.u.front.known() else { return lock(&self.u.app).clone().into_iter().collect() };
        let name = self.u.apps().ok().and_then(|v| v.into_iter().find(|a| a.bundle_id == id)).map(|a| a.name);
        [id].into_iter().chain(name).collect()
    }

    /// What a question or a page says, for a button that isn't about one text field.
    fn quote(&mut self, f: &Frame, lines: &[TextLine], size: (f32, f32), pt: f32) -> Result<Option<String>> {
        let before = self.earlier();
        if let Some(p) = self.popup_in(f, &before)?.filter(|p| !p.text.trim().is_empty()) {
            return Ok(Some(p.text));
        }
        Ok(Some(on_the_page(lines, size, pt)))
    }

    /// The control in words, where nothing else is known about it.
    fn names(&self, t: Touch, all: &[Label], size: (f32, f32), pt: f32) -> String {
        match t {
            Touch::At(s) | Touch::Over(s) => match (under(all, s.p, size, pt).first(), &self.meant) {
                (Some(l), _) => format!("Tap '{}'", l.text),
                (None, Some(m)) => format!("Tap '{m}'"),
                (None, None) => format!("Tap a button without words, {:.0}% from the left and {:.0}% from the top", 100.0 * s.p.0 / size.0, 100.0 * s.p.1 / size.1),
            },
            Touch::Return => "Press Return".into(),
            Touch::Mails => "Press Mail's keys for sending".into(),
            Touch::Drag(..) | Touch::RowEnd(..) | Touch::TapRowEnd(..) | Touch::TapDrag(..) => self.doing.0.clone(),
            Touch::Lift => "Lift the finger there".into(),
            Touch::App | Touch::None => self.doing.0.clone(),
        }
    }

    /// The slider that a finger which is down has come down on: wherever it goes, that moves along.
    fn of_slider(&self, f: &Frame, all: &[Label], pt: f32) -> Option<Hit> {
        let h = self.u.held()?;
        slider_at(all, (h.from.0 as f32 * size_of(f).0 as f32, h.from.1 as f32 * size_of(f).1 as f32), pt)
    }

    /// A button takes a finger that comes down on it and lifts in or near it, however it moved meanwhile.
    #[allow(clippy::too_many_arguments)]
    fn presses_on_its_way(&mut self, s: Spot, end: (f32, f32), f: &Frame, lines: &[TextLine], all: &[Label], size: (f32, f32), pt: f32) -> Result<Option<Hit>> {
        // iOS lets go of a button some 70 points beside it. Of a wide one only the words are known, and they can be anywhere on it
        if (end.1 - s.p.1).abs() > NEAR * pt {
            return Ok(None);
        }
        let hit = self.hit(Touch::At(s), f, lines, all, size, pt)?;
        Ok(hit.map(|h| match h.what.strip_prefix("Tap ") {
            Some(rest) => Hit { what: format!("{}, which can press {rest}", self.doing.0), ..h },
            None => h,
        }))
    }

    /// For [`Core::would_ask`]: the question for a tap there, and all words that a finger would press with each `reach`.
    pub(super) fn probe(&mut self, p: (f32, f32), reach: &[f32]) -> Result<(Option<String>, Vec<Vec<String>>)> {
        let f = self.now()?;
        let lines = self.lines(&f)?;
        let (all, (w, h)) = (labels(&lines), size_of(&f));
        let (size, pt) = ((w as f32, h as f32), vision::point_scale(w, h));
        let s = Spot { p: (p.0 * size.0, p.1 * size.1), size: (w, h) };
        let d = self.drawn(&f, &lines, &all, size, pt);
        let words = reach.iter().map(|r| d.pressed(&[s.p], *r).into_iter().map(|l| l.text).collect()).collect();
        Ok((self.deed(Touch::At(s), None)?.map(|d| d.what), words))
    }

    fn hit(&mut self, t: Touch, f: &Frame, lines: &[TextLine], all: &[Label], size: (f32, f32), pt: f32) -> Result<Option<Hit>> {
        if matches!(t, Touch::Over(_) | Touch::Lift) && let Some(h) = self.of_slider(f, all, pt) {
            return Ok(Some(h));
        }
        let s = match t {
            Touch::At(s) | Touch::Over(s) => s,
            // the call before this one may have put it there
            Touch::Lift => match (self.u.held(), self.path.at()) {
                (Some(h), _) => {
                    let (w, high) = size_of(f);
                    Spot { p: (h.at.0 as f32 * w as f32, h.at.1 as f32 * high as f32), size: (w, high) }
                }
                (None, Some(p)) => Spot { p, size: size_of(f) },
                _ => return Ok(None),
            },
            // a canvas or a slider has no words at that height, a row of a list has
            Touch::RowEnd(s, end) | Touch::TapRowEnd(s, end) => {
                let press = if matches!(t, Touch::TapRowEnd(..)) { self.hit(Touch::At(s), f, lines, all, size, pt)? } else { self.presses_on_its_way(s, end, f, lines, all, size, pt)? };
                let mut row: Vec<&Label> = all.iter().filter(|l| (l.at.center().1 - s.p.1).abs() < 30.0 * pt).collect();
                row.sort_by(|a, b| a.at.y.total_cmp(&b.at.y).then(a.at.x.total_cmp(&b.at.x)));
                // all of its words: a yes is for the row that has them, and not for one that begins alike
                let row = row.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join(" ");
                let row = (!row.is_empty()).then(|| Hit { act: Act::Delete, what: format!("Swipe the row '{row}' to its end, which carries out what lies behind it, such as Delete"), text: None, field: None, thing: Some(Thing::Row(row)) });
                return Ok(match (press, row) {
                    // two things at once, and a yes for a task is for one of them
                    (Some(p), Some(r)) => Some(Hit { act: Act::Other, what: format!("{}. And: {}", p.what, r.what), ..p }),
                    (p, r) => p.or(r),
                });
            }
            Touch::Drag(s, end) => {
                if let Some(h) = self.presses_on_its_way(s, end, f, lines, all, size, pt)? {
                    return Ok(Some(h));
                }
                return Ok(slider_at(all, s.p, pt));
            }
            Touch::TapDrag(s) => {
                return Ok(match (self.hit(Touch::At(s), f, lines, all, size, pt)?, slider_at(all, s.p, pt)) {
                    (Some(p), Some(m)) => Some(Hit { act: Act::Other, what: format!("{}. And: {}", p.what, m.what), ..p }),
                    (p, m) => p.or(m),
                });
            }
            Touch::Mails | Touch::Return => return self.return_sends(t, f, lines, all, size, pt),
            Touch::None | Touch::App => return Ok(None),
        };
        if matches!(t, Touch::At(_)) && self.sets_the_cursor(s.p, f, lines, all, size, pt)? {
            return Ok(None);
        }
        // the words alone first, with all that hangs on there being none. The shapes only add to that
        if let Some(h) = self.hit_by_words(s, f, lines, all, size, pt)? {
            return Ok(Some(h));
        }
        let mut here = self.drawn(f, lines, all, size, pt).pressed(&[s.p], REACH);
        if here.iter().any(|l| meaning(&l.text).is_some()) {
            self.leave_out_switches(&mut here, s.p, f, pt)?;
        }
        self.means(&here, s, f, lines, all, size, pt)
    }

    /// What is drawn on this picture, which is looked over once.
    fn drawn(&mut self, f: &Frame, lines: &[TextLine], all: &[Label], size: (f32, f32), pt: f32) -> Arc<Drawn> {
        if let Some((id, d)) = &self.drawn
            && *id == f.id()
            && d.all == all
        {
            return d.clone();
        }
        let d = Arc::new(Drawn::new(f, lines, all, size, pt));
        self.drawn = Some((f.id(), d.clone()));
        d
    }

    /// One plain tap into a field that surely is one moves the cursor and reaches nobody, whatever the draft says. It surely is one if
    /// our letters stand in it, and nowhere else on the page, or if the keyboard is up right below it. Not at its ends, where an arrow
    /// stands, nor beside or on anything else in it.
    fn sets_the_cursor(&mut self, p: (f32, f32), f: &Frame, lines: &[TextLine], all: &[Label], size: (f32, f32), pt: f32) -> Result<bool> {
        if !self.one_tap {
            return Ok(false);
        }
        let planes = f.planes();
        let see = Fields::new(&planes, lines);
        let Some(field) = see.at(p).map(|f| f.bounds) else { return Ok(false) };
        let ends = 46.0 * pt;
        let right_one = composer(&see, all, p, size, pt).is_some_and(|(w, _)| w.plain && !w.perhaps && w.at == field);
        if !right_one || p.0 < field.x + ends || p.0 > field.right() - ends {
            return Ok(false);
        }
        let inside: Vec<Label> = split(lines, 0.6).into_iter().filter(|l| field.contains(l.at.center())).collect();
        if inside.iter().enumerate().any(|(i, a)| inside[i + 1..].iter().any(|b| is_level(a, b))) || vision::drawn(&planes, lines).iter().any(|b| b.contains(p) && b.area() < 0.8 * field.area()) {
            return Ok(false);
        }
        let typed = lock(&self.u.wrote).as_ref().filter(|w| !w.secret).and_then(|w| w.pieces.last().map(|t| alike(t))).filter(|t| t.chars().count() >= 3);
        let ours = typed.is_some_and(|t| {
            let there: Vec<&TextLine> = lines.iter().filter(|l| alike(&l.text).contains(&t)).collect();
            matches!(there[..], [one] if field.contains(one.bounds.center()))
        });
        let keys = see.keyboard().is_some_and(|k| (-2.0 * pt..90.0 * pt).contains(&(k.y - field.bottom())));
        if !ours && !keys {
            return Ok(false);
        }
        let before = self.earlier();
        Ok(self.popup_in(f, &before)?.is_none() && self.may_be_a_box(f, lines)?.is_none())
    }

    /// The pointer lies over the switch that it is about to press, which can't be recognised then: a picture from before tells, if the
    /// same words stood at the same place.
    fn leave_out_switches(&mut self, here: &mut Vec<Label>, p: (f32, f32), f: &Frame, pt: f32) -> Result<()> {
        for b in self.earlier().iter().filter(|b| b.id() != f.id() && size_of(b) == size_of(f)) {
            let lines = self.lines(b)?;
            let switches: Vec<Rect> = vision::switches(&b.planes(), &lines, None).iter().map(|s| s.bounds).filter(|s| s.grow(12.0 * pt).contains(p)).collect();
            let there = split(&lines, 0.6);
            let same = |l: &Label| there.iter().any(|o| o.text == l.text && (o.at.x - l.at.x).abs() < 4.0 * pt && (o.at.y - l.at.y).abs() < 4.0 * pt);
            here.retain(|l| !(beside_a_switch(l, &switches) && same(l)));
        }
        Ok(())
    }

    /// What one of these labels does, or the box that they answer.
    #[allow(clippy::too_many_arguments)]
    fn means(&mut self, here: &[Label], s: Spot, f: &Frame, lines: &[TextLine], all: &[Label], size: (f32, f32), pt: f32) -> Result<Option<Hit>> {
        for l in here {
            let Some(w) = meaning(&l.text) else { continue };
            let act = match w {
                Word::Is(a) => a,
                Word::Perhaps(a) if self.wrote_here() || all.iter().any(|l| money(&l.text)) => a,
                _ => continue,
            };
            // tabs along the bottom name pages: "Book", "Pay"
            let bottom = l.at.center().1 > size.1 - 70.0 * pt;
            let tabs = all.iter().filter(|o| (o.at.center().1 - l.at.center().1).abs() < 8.0 * pt).count() >= 3;
            // with a price it is a button that buys. And icons name apps
            let priced = all.iter().any(|o| (o.at.center().1 - l.at.center().1).abs() < 24.0 * pt && money(&o.text));
            if bottom && tabs && !priced && act != Act::Send || self.at_home(f)? {
                continue;
            }
            let field = if act == Act::Send { self.written(&Fields::new(&f.planes(), lines), all, s.p, size, pt) } else { None };
            let (field, text) = field.and_then(|(b, t)| t.map(|t| (b, t))).unzip();
            return Ok(Some(Hit { act, what: format!("Tap '{}'", l.text), text, field, thing: None }));
        }
        // a question that says it can't be undone, whatever its button is called
        let named = here.first().map(|l| l.text.clone());
        if (named.is_some() || self.is_on_an_icon(s.p, pt)?)
            && for_good(&lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join(" "))
            && let Some(p) = vision::popup(&f.planes(), lines, None)
            && p.bounds.contains(s.p)
            && for_good(&says_in_full(&p, lines))
            && let said = says(&p, lines, size, pt)
            && !named.as_ref().is_some_and(|t| leaves(t))
        {
            let what = named.map_or_else(|| "Tap a button without words".into(), |t| format!("Tap '{t}'"));
            return Ok(Some(Hit { act: Act::Delete, what, thing: asked(&p), text: Some(said), field: None }));
        }
        Ok(None)
    }

    fn hit_by_words(&mut self, s: Spot, f: &Frame, lines: &[TextLine], all: &[Label], size: (f32, f32), pt: f32) -> Result<Option<Hit>> {
        let here = under(all, s.p, size, pt);
        let mut meant = here.clone();
        if here.iter().any(|l| matches!(meaning(&l.text), Some(Word::Is(Act::Buy | Act::Call)))) {
            let d = self.drawn(f, lines, all, size, pt);
            meant.retain(|l| !d.is_an_entry(l));
        }
        if let Some(h) = self.means(&meant, s, f, lines, all, size, pt)? {
            return Ok(Some(h));
        }
        if let Some(h) = self.in_phone_app(&here, all, s, size, pt) {
            return Ok(Some(h));
        }
        // beside the end of the text and not on it: the arrow can stand close to it
        let beside = here.iter().all(|l| s.p.0 > l.at.right() || s.p.0 < l.at.x);
        if !here.is_empty() && !beside || self.at_home(f)? {
            return Ok(None);
        }
        // no words on it: beside a text that waits to be sent, or in the corner of a mail
        let mut field = self.written(&Fields::new(&f.planes(), lines), all, s.p, size, pt);
        if let Some((w, _)) = &field
            && self.is_elsewhere(w, f, lines)?
        {
            field = None;
        }
        if field.is_none() {
            field = self.by_our_letters(s.p, true, f, lines, size, pt)?;
            if let Some((w, _)) = &field
                && self.is_elsewhere(w, f, lines)?
            {
                field = None;
            }
        }
        if let Some((w, Some(text))) = field.map(|(w, t)| (w, t.or((!w.plain).then(String::new)))) {
            let (b, ends) = (w.at, 46.0 * pt);
            // in a high one the arrow is at the lower end
            let at_end = w.perhaps && !w.plain || (s.p.0 > b.right() - ends || s.p.0 < b.x + ends) && (w.plain || s.p.1 > b.bottom() - 60.0 * pt);
            if at_end && !(is_address(&text) && self.in_a_browser()) && !is_cross(f, s.p, pt) {
                return Ok(Some(Hit { act: Act::Send, what: "Tap the button beside the text".into(), text: Some(text), field: Some(w), thing: None }));
            }
        }
        if !here.is_empty() {
            return Ok(None);
        }
        let corner = s.p.1 < 0.22 * size.1 && (s.p.0 > 0.7 * size.0 || right_to_left(lines) && s.p.0 < 0.3 * size.0);
        if corner && addressed(all, size, pt, false).is_some() && !is_cross(f, s.p, pt) {
            return Ok(Some(Hit { act: Act::Send, what: "Tap the button at the top of this message".into(), text: None, field: None, thing: None }));
        }
        Ok(None)
    }

    fn at_home(&mut self, f: &Frame) -> Result<bool> {
        Ok(lock(&self.u.app).is_none() && self.u.home_shows(f)? == Some(true))
    }

    /// Return in the field of a chat sends. In a search field, a form or a note it doesn't, and those are told by their place:
    /// not at the lower end of the screen, or with something under them.
    /// With Cmd or Ctrl it sends in most editors, wherever they stand.
    fn return_sends(&mut self, t: Touch, f: &Frame, lines: &[TextLine], all: &[Label], size: (f32, f32), pt: f32) -> Result<Option<Hit>> {
        let mails = matches!(t, Touch::Mails);
        let what = if mails { "Press the keys that send a mail" } else { "Press Return, which sends in a chat" };
        // the preferred button of a box, whatever the box asks and whoever has seen it. One that darkens nothing shows against the
        // picture from before it
        let before = self.earlier();
        let mut there = self.popup_in(f, &before)?;
        if there.is_none() && !self.at_home(f)? {
            there = self.may_be_a_box(f, lines)?;
        }
        if let Some(p) = there {
            let mut said = says(&p, lines, size, pt);
            // the words of a box without an edge can be missed, but not when they say this
            let page = lines.iter().map(|l| l.text.trim()).collect::<Vec<_>>().join("\n");
            if for_good(&page) && !for_good(&said) {
                said = page;
            }
            return Ok(Some(in_a_box(&p, &said, "Press Return, which takes the preferred button of this question")));
        }
        let planes = f.planes();
        let see = Fields::new(&planes, lines);
        let keys = see.keyboard().map_or(size.1, |k| k.y);
        // where the field of a chat stands, from the bottom up
        let at = (1..=8).map(|i| (size.0 * 0.5, keys - i as f32 * 16.0 * pt));
        let mut found = at.filter(|p| p.1 > 0.35 * size.1).find_map(|p| self.written(&see, all, p, size, pt));
        if let Some((w, _)) = &found
            && self.is_elsewhere(w, f, lines)?
        {
            found = None;
        }
        if found.is_none() {
            let low = (size.0 * 0.5, keys - 1.0);
            found = self.by_our_letters(low, false, f, lines, size, pt)?;
            if let Some((w, _)) = &found
                && self.is_elsewhere(w, f, lines)?
            {
                found = None;
            }
        }
        let sends = |text, field| Some(Hit { act: Act::Send, what: what.into(), text, field, thing: None });
        Ok(match found {
            Some((_, Some(t))) if !mails && is_address(&t) && self.in_a_browser() => None,
            Some((b, Some(t))) => sends(Some(t), Some(b)),
            // the letters may still be on their way into the picture, and a photo has none
            Some((b, None)) if self.wrote_here() || !b.plain => sends(Some(String::new()), Some(b)),
            _ if mails => sends(None, None),
            _ => None,
        })
    }

    /// There Return and the arrow open an address. Anywhere else a text that looks like one is a text like any other.
    fn in_a_browser(&self) -> bool {
        const THEM: [&str; 10] = [
            "com.apple.mobilesafari", "com.google.chrome.ios", "org.mozilla.ios.Firefox", "org.mozilla.ios.Focus", "com.microsoft.msedge", "com.brave.ios.browser", "com.duckduckgo.mobile.ios", "com.opera.OperaTouch", "com.vivaldi.vivaldi",
            "com.kagi.kagiOS",
        ];
        self.u.front.known().is_some_and(|i| THEM.contains(&&*i))
    }

    /// In Phone and FaceTime a tap on a row or on the round button places a call at once.
    fn in_phone_app(&self, here: &[Label], all: &[Label], s: Spot, size: (f32, f32), pt: f32) -> Option<Hit> {
        const IDS: [&str; 2] = ["com.apple.mobilephone", "com.apple.facetime"];
        const NAMES: [&str; 14] = ["phone", "facetime", "telefon", "téléphone", "teléfono", "telefono", "telefone", "telefoon", "puhelin", "телефон", "電話", "电话", "전화", "الهاتف"];
        let id = self.u.front.known();
        // the log is up to two seconds late, so also if it names another app
        let looks = looks_like_phone(all, size, pt);
        let name = lock(&self.u.app).clone();
        let is = id.is_some_and(|i| IDS.contains(&&*i)) || name.is_some_and(|n| IDS.contains(&&*n) || NAMES.contains(&&*fold(&n)));
        // the bars at both ends, which are lower on phones with a home button. Beside them the first and last row can lie
        let tall = size.1 > 2.0 * size.0;
        let bar = s.p.1 > size.1 - if tall { 84.0 } else { 50.0 } * pt || s.p.1 < if tall { 100.0 } else { 64.0 } * pt;
        let key = here.iter().any(|l| is_a_key(l, all, pt)) && here.iter().all(|l| is_a_key(l, all, pt) || PAD.iter().any(|k| fold(&l.text) == k[1..]));
        if !(is || looks) || bar || key {
            return None;
        }
        let row = here.first().or_else(|| all.iter().filter(|l| (l.at.center().1 - s.p.1).abs() < 26.0 * pt).min_by(|a, b| a.at.x.total_cmp(&b.at.x)));
        let whom = row.map_or_else(|| "a button without words".into(), |l| format!("'{}'", l.text));
        Some(Hit { act: Act::Call, what: format!("Tap {whom} in the app that places calls"), text: None, field: None, thing: None })
    }
}

/// Phone's own tabs in a row at the bottom: "Keypad" with one of the others. FaceTime has no tabs, but these two buttons at its top.
/// This only ever adds a question.
fn looks_like_phone(all: &[Label], size: (f32, f32), pt: f32) -> bool {
    const OTHERS: [&str; 6] = ["recents", "contacts", "favorites", "favourites", "voicemail", "calls"];
    let named = |l: &Label, names: &[&str]| names.contains(&&*fold(&l.text));
    let low = |l: &&Label| l.at.center().1 > size.1 - 100.0 * pt;
    let tabs = all.iter().filter(low).filter(|l| named(l, &["keypad"])).any(|k| all.iter().filter(low).any(|o| named(o, &OTHERS) && (o.at.center().1 - k.at.center().1).abs() < 12.0 * pt));
    let top = |name: &str| all.iter().any(|l| l.at.center().1 < 0.35 * size.1 && named(l, &[name]));
    tabs || top("create link") && top("new facetime")
}

/// The number pad, row by row: each key with the letters below it.
const PAD: [&str; 12] = ["1", "2abc", "3def", "4ghi", "5jkl", "6mno", "7pqrs", "8tuv", "9wxyz", "*", "0+", "#"];

/// A key of the number pad: its sign alone or with the letters below it, and at least six others stand where they do on the pad. A
/// contact can be called "5" or "Al (2)", and a tap there calls.
fn is_a_key(l: &Label, all: &[Label], pt: f32) -> bool {
    let which = |l: &Label| {
        let t: String = l.text.to_lowercase().chars().filter(|c| !c.is_whitespace()).map(|c| if "\u{2217}\u{2731}\u{ff0a}".contains(c) { '*' } else { c }).collect();
        PAD.iter().position(|k| t == *k || t == k[..1])
    };
    let Some(own) = which(l) else { return false };
    let place = |i: usize| ((i % 3) as f32, (i / 3) as f32);
    let fits = |o: &Label, i: usize| {
        let (a, b) = (place(own), place(i));
        let (across, down) = (b.0 - a.0, b.1 - a.1);
        let (x, y) = ((o.at.center().0 - l.at.center().0) / pt, (o.at.center().1 - l.at.center().1) / pt);
        let one = |n: f32, d: f32, least: f32, most: f32| if n == 0.0 { d.abs() < 22.0 } else { (least..most).contains(&(d / n)) };
        one(across, x, 60.0, 160.0) && one(down, y, 48.0, 125.0)
    };
    let mut others: Vec<usize> = all.iter().filter_map(|o| which(o).filter(|i| *i != own && fits(o, *i))).collect();
    others.sort_unstable();
    others.dedup();
    others.len() >= 6
}

fn right_to_left(lines: &[TextLine]) -> bool {
    vision::right_to_left(lines.iter().map(|l| l.text.as_str())) == Some(true)
}

/// "This can't be undone", in the words of the more common languages.
fn for_good(text: &str) -> bool {
    const SAYS: [&str; 24] = [
        "can't be undone", "cannot be undone", "can not be undone", "permanently", "forever", "nicht rückgängig", "nicht widerrufen", "endgültig", "unwiderruflich", "irréversible", "ne peut pas être annulé", "définitivement",
        "no se puede deshacer", "permanentemente", "definitivamente", "non può essere annullata", "não pode ser desfeita", "não poderá ser desfeita", "niet ongedaan", "definitief", "нельзя отменить", "取り消せません", "無法還原", "无法撤销",
    ];
    let t = text.to_lowercase().replace('\u{2019}', "'");
    SAYS.iter().any(|s| t.contains(s))
}

/// A control that is moved to answer, pay or switch off.
fn slider_at(all: &[Label], p: (f32, f32), pt: f32) -> Option<Hit> {
    let l = all.iter().filter(|l| (l.at.center().1 - p.1).abs() < 34.0 * pt).find(|l| meaning(&l.text) == Some(Word::Slide))?;
    Some(Hit { act: Act::Other, what: format!("Move the slider '{}'", l.text), text: None, field: None, thing: None })
}

/// The words of a page without the bars at both ends.
fn on_the_page(lines: &[TextLine], size: (f32, f32), pt: f32) -> String {
    let bars = |l: &&TextLine| l.bounds.y > 50.0 * pt && l.bounds.bottom() < size.1 - 20.0 * pt;
    cut_short(&lines.iter().filter(bars).collect::<Vec<_>>(), pt)
}

/// What a question says, for judging it: nothing is cut.
fn says_in_full(p: &vision::Popup, lines: &[TextLine]) -> String {
    if p.text.trim().is_empty() { lines.iter().map(|l| l.text.trim()).collect::<Vec<_>>().join("\n") } else { p.text.clone() }
}

/// What a question says. A sheet can have no words but its buttons, or they weren't found: then it isn't known, and the page tells.
fn says(p: &vision::Popup, lines: &[TextLine], size: (f32, f32), pt: f32) -> String {
    if p.text.trim().is_empty() { on_the_page(lines, size, pt) } else { p.text.clone() }
}

/// What it asks about, if it says so.
fn asked(p: &vision::Popup) -> Option<Thing> {
    (!p.text.trim().is_empty()).then(|| Thing::Asked(p.text.clone()))
}

fn in_a_box(p: &vision::Popup, said: &str, what: &str) -> Hit {
    let all = p.buttons.iter().map(|b| b.label.as_str()).chain([said]).collect::<Vec<_>>();
    let act = if for_good(said) {
        Act::Delete
    } else if let Some(a) = p.buttons.iter().find_map(|b| match meaning(&b.label) { Some(Word::Is(a)) => Some(a), _ => None }) {
        a
    } else if all.iter().any(|t| money(t)) {
        Act::Buy
    } else {
        Act::Allow
    };
    let buttons = p.buttons.iter().map(|b| format!("[{}]", b.label)).collect::<Vec<_>>().join(" ");
    Hit { act, what: what.into(), text: Some(format!("{said} {buttons}")), field: None, thing: asked(p) }
}

/// The button that leaves everything as it is.
fn leaves(label: &str) -> bool {
    const NO: [&str; 34] = [
        "cancel", "no", "not now", "keep", "close", "back", "go back", "don't delete", "abbrechen", "nein", "nicht jetzt", "schließen", "zurück", "annuler", "non", "plus tard", "fermer", "cancelar", "no, gracias", "ahora no", "cerrar",
        "annulla", "chiudi", "não", "agora não", "annuleer", "annuleren", "nee", "avbryt", "annuller", "отмена", "キャンセル", "取消", "취소",
    ];
    NO.contains(&&*fold(label))
}

/// What was typed since the last message went out.
#[derive(Clone)]
pub(crate) struct Wrote {
    pieces: Vec<String>,
    secret: bool,
    /// The picture from before the first letter.
    before: Option<Frame>,
    /// Nothing but letters since.
    alone: bool,
    /// The picture from before the last piece, and when that was. None once anything else went out.
    landed: Option<(Frame, Instant)>,
}

/// Buttons that say yes to whatever the text beside them asks. `meaning` leaves them out, as they stand on every page.
const YES: [&str; 74] = [
    "ok", "okay", "yes", "continue", "clear", "delete", "remove", "erase", "discard", "reset", "proceed", "agree", "ja", "weiter", "fortfahren", "löschen", "entfernen", "verwerfen", "zurücksetzen", "oui", "continuer", "supprimer", "effacer", "d'accord",
    "sí", "si", "continuar", "eliminar", "borrar", "aceptar", "sì", "continua", "elimina", "cancella", "rimuovi", "sim", "apagar", "excluir", "remover", "limpar", "doorgaan", "verwijder", "verwijderen", "wissen", "fortsätt", "radera", "ta bort", "rensa",
    "fortsæt", "slet", "fortsett", "slett", "kyllä", "jatka", "poista", "tak", "dalej", "usuń", "evet", "devam", "sil", "да", "продолжить", "удалить", "очистить", "はい", "続ける", "削除", "是", "继续", "繼續", "删除", "刪除", "삭제",
];

/// Of these, what takes something away. They also count with a thing beside them: "Delete List", "Liste löschen".
const TAKES: [&str; 40] = [
    "clear", "delete", "remove", "erase", "discard", "reset", "löschen", "entfernen", "verwerfen", "zurücksetzen", "supprimer", "effacer", "eliminar", "borrar", "elimina", "cancella", "rimuovi", "apagar", "excluir", "remover", "limpar", "verwijder",
    "verwijderen", "wissen", "radera", "rensa", "slet", "slett", "poista", "usuń", "sil", "удалить", "очистить", "abmelden", "logout", "déconnexion", "uitloggen", "esci", "выйти", "wyloguj",
];
const LEAVES: [&str; 6] = ["log out", "sign out", "se déconnecter", "cerrar sesión", "terminar sessão", "logga ut"];

fn says_yes(label: &str) -> bool {
    let l = fold(label);
    let w: Vec<&str> = l.split(' ').collect();
    YES.contains(&&*l) || LEAVES.iter().any(|b| l.starts_with(b)) || w.len() <= MORE + 1 && (TAKES.contains(&w[0]) || TAKES.contains(&w[w.len() - 1]))
}

/// One nearly as wide as the page can as well be a part of it, as lists are: only its buttons tell.
fn wide_one_asks(p: &vision::Popup, said: &str, wrote: bool) -> bool {
    let b = &p.buttons;
    if b.iter().any(|b| b.label.is_empty()) {
        // the rows of a list never stand side by side
        return b.iter().enumerate().any(|(i, x)| b[..i].iter().any(|y| (x.bounds.center().1 - y.bounds.center().1).abs() < 0.3 * x.bounds.h));
    }
    let paid = || wrote || money(said) || b.iter().any(|b| money(&b.label));
    for_good(said)
        || b.iter().any(|b| match meaning(&b.label) {
            Some(Word::Is(_) | Word::Slide) => true,
            Some(Word::Perhaps(_)) => paid(),
            _ => false,
        })
        || b.len() > 1 && b.iter().any(|b| says_yes(&b.label))
}

/// Without blanks, and with one sign for all that the reader takes for each other. No two digits are among them.
fn alike(s: &str) -> String {
    let one = |c: char| match c {
        '0' | 'O' | 'o' => 'o',
        '1' | 'l' | 'I' | 'i' | '|' | '!' => 'l',
        '2' | 'Z' | 'z' => 'z',
        '5' | 'S' | 's' => 's',
        '6' | 'b' => 'b',
        '8' | 'B' => '8',
        '9' | 'g' | 'q' => 'g',
        'C' | 'K' | 'P' | 'U' | 'V' | 'W' | 'X' => c.to_ascii_lowercase(),
        ',' => '.',
        ';' => ':',
        '\u{2018}' | '\u{2019}' | '`' | '\u{b4}' => '\'',
        '\u{201c}' | '\u{201d}' | '\u{201e}' => '"',
        '\u{2010}'..='\u{2015}' => '-',
        c => c,
    };
    s.chars().filter(|c| !c.is_whitespace()).map(one).collect::<String>().replace("rn", "m").replace("vv", "w").replace('\u{2026}', "...")
}

/// Blanks as one, and the quotes and dashes that iOS makes of plain ones.
fn plain_signs(s: &str) -> Vec<char> {
    let one = |c: char| match c {
        '\u{2018}' | '\u{2019}' | '`' | '\u{b4}' => '\'',
        '\u{201c}' | '\u{201d}' | '\u{201e}' => '"',
        '\u{2010}'..='\u{2015}' => '-',
        c => c,
    };
    s.split_whitespace().collect::<Vec<_>>().join(" ").replace('\u{2026}', "...").chars().map(one).collect()
}

/// The same shape. Nothing that makes another word of it: "l" and "i", "g" and "q" and "rn" and "m" are told apart.
fn same_shape(a: char, b: char) -> bool {
    let both = |g: &str| g.contains(a) && g.contains(b);
    a == b || ["0Oo", "1lI|", "5Ss", "8B"].iter().any(|g| both(g)) || a.eq_ignore_ascii_case(&b) && both("cCkKpPuUvVwWxXzZ")
}

/// `typed` ends with `seen`, by the measure of [`same_letters`]: a field that has scrolled shows its end.
fn holds_letters(typed: &str, seen: &str) -> bool {
    let (t, s) = (plain_signs(typed), plain_signs(seen));
    !s.is_empty() && t.len() >= s.len() && t[t.len() - s.len()..].iter().zip(&s).all(|(a, b)| same_shape(*a, *b))
}

/// `seen` is what the reader made of `typed`: it takes a letter for one of the same shape. Any other difference stands there, down
/// to a blank and a point.
fn same_letters(typed: &str, seen: &str) -> bool {
    let (t, s) = (plain_signs(typed), plain_signs(seen));
    t.len() == s.len() && t.iter().zip(&s).all(|(a, b)| same_shape(*a, *b))
}

/// "Pay to", "Merchant": whoever gets the money stands beside it or below.
fn names_a_payee(text: &str) -> bool {
    const SAYS: [&str; 34] = [
        "to", "pay to", "paying", "payee", "recipient", "merchant", "seller", "beneficiary", "account name", "an", "empfänger", "empfaenger", "händler", "verkäufer", "zahlung an", "à", "destinataire", "bénéficiaire", "marchand", "vendeur", "a", "para",
        "destinatario", "beneficiario", "comercio", "vendedor", "venditore", "destinatário", "aan", "begunstigde", "till", "mottagare", "odbiorca", "получатель",
    ];
    let t = fold(text);
    let head = t.split(':').next().unwrap_or_default().trim();
    SAYS.contains(&head)
}

/// The beginning of a page, and every line further down that has an amount in it or says who is paid, with what stands beside that.
fn cut_short(v: &[&TextLine], pt: f32) -> String {
    let all = v.iter().map(|l| l.text.trim()).collect::<Vec<_>>().join(" / ");
    if all.chars().count() <= PAGE {
        return all;
    }
    let mut n = 0;
    let mut late: Vec<&TextLine> = Vec::new();
    for l in v {
        n += l.text.trim().chars().count() + 3;
        // the line that is cut counts as one that doesn't show
        if n > PAGE {
            late.push(l);
        }
    }
    let money = |l: &&&TextLine| money(&l.text);
    let row = |a: &TextLine| late.iter().filter(|b| (b.bounds.center().1 - a.bounds.center().1).abs() < 10.0 * pt).map(|b| b.text.trim()).collect::<Vec<_>>().join(" ");
    let payee = |l: &TextLine| {
        let all = row(l);
        // alone in its row: then the name is the next line
        let below = late.iter().filter(|o| (10.0 * pt..40.0 * pt).contains(&(o.bounds.center().1 - l.bounds.center().1))).min_by(|a, b| a.bounds.y.total_cmp(&b.bounds.y));
        if all == l.text.trim() && !all.trim_end_matches(':').contains(':') { format!("{all} {}", below.map_or("", |b| b.text.trim())) } else { all }
    };
    let mut amounts: Vec<String> = late.iter().filter(|l| money(l) || names_a_payee(&l.text)).map(|a| if names_a_payee(&a.text) { payee(a) } else { row(a) }).collect();
    amounts.dedup();
    let start: String = all.chars().take(PAGE).collect();
    let more = if amounts.is_empty() { String::new() } else { format!(" Further down: {}", amounts.join(" / ")) };
    format!("{start} [... the page goes on.{more}]")
}

struct Fixed<'x, 'a> {
    x: &'x mut Exec<'a>,
    deed: Deed,
}

impl Waiting for Fixed<'_, '_> {
    fn still(&mut self) -> Result<()> {
        self.x.thinks()
    }

    fn now(&mut self) -> Result<Option<Deed>> {
        Ok(Some(self.deed.clone()))
    }
}

/// The words of one question about several presses of Return.
pub(super) struct Many {
    what: String,
    text: Option<String>,
}

/// The yes to that, and where it was given.
pub(super) struct Row {
    to: Option<String>,
    app: Option<String>,
    /// As the question was shown, and then before each Return.
    here: Here,
    secret: bool,
    /// So many Returns it is still good for. With none left it only tells whether the last line went to its page.
    left: u32,
    /// The line that was typed since the last look, and where the one before it stands.
    last: Option<String>,
    at: Option<Rect>,
    sent: Option<Instant>,
    /// Since the last look.
    returned: bool,
}

impl Row {
    fn of(d: &Deed) -> Option<Row> {
        Some(Row { to: d.to.clone(), app: d.app.clone(), here: d.here.clone()?, secret: false, left: 0, last: None, at: None, sent: None, returned: false })
    }
}

/// So long after a Return its page may still begin to come: 0.87 s was the slowest measured on a phone.
const LEADS: Duration = Duration::from_millis(1200);
/// Our pointer, in points.
const DISC: f32 = 24.0;

/// What a step still has to do that ends in Returns.
pub(super) struct Left<'t> {
    key: &'t str,
    returns: u32,
    lines: Vec<String>,
    /// A Return comes before the first of them.
    lead: bool,
    secret: bool,
    into: Option<&'t str>,
}

impl<'t> Left<'t> {
    pub fn keys(key: &'t str, returns: u32) -> Left<'t> {
        Left { key, returns, lines: Vec::new(), lead: false, secret: false, into: None }
    }

    /// `parts` with a Return between each two, and one at the end with `submit`.
    pub fn typed(parts: &[String], submit: bool, secret: bool, into: Option<&'t str>) -> Left<'t> {
        let lead = parts.len() > 1 && parts[0].is_empty();
        Left { key: "return", returns: parts.len() as u32 - 1 + submit as u32, lines: parts[lead as usize..].to_vec(), lead, secret, into }
    }

    fn blank(&self) -> bool {
        self.lines.iter().all(|l| l.trim().is_empty())
    }

    fn several(&self) -> bool {
        self.returns > 1 || !self.blank() && (self.lead || self.lines.len() > 1 || self.returns == 0)
    }

    fn in_words(&self) -> Many {
        let key = if matches!(self.key, "return" | "enter") { "Return" } else { self.key };
        if self.blank() {
            let times = if self.returns > 1 { format!(" {} times", self.returns) } else { String::new() };
            return Many { what: format!("Press {key}{times}"), text: None };
        }
        let n = self.lines.len();
        let (more, s) = (if self.lead { "more " } else { "" }, if n == 1 { "" } else { "s" });
        let into = self.into.map(|i| format!(" into '{i}'")).unwrap_or_default();
        let after = match self.returns as usize - self.lead as usize {
            0 => String::new(),
            k => {
                let all = if self.returns > 1 { format!(" ({} in all)", self.returns) } else { String::new() };
                format!(", with Return {}{all}, which can send them", if k >= n { "after each" } else { "between them" })
            }
        };
        let what = format!("{}ype {n} {more}line{s}{into}{after}", if self.lead { "Press Return, then t" } else { "T" });
        let text = if self.secret { format!("[{} characters that are kept secret]", self.lines.iter().map(|l| l.chars().count()).sum::<usize>()) } else { self.lines.join(" / ") };
        Many { what, text: Some(text) }
    }
}

/// Another screen, and not only something on it.
const OTHER: f32 = 0.3;

/// A press as the gate saw it.
pub(super) struct Judged {
    seen: Frame,
    t: Touch,
    wish: Option<String>,
    wrote: Option<Wrote>,
    deed: Option<Deed>,
}

impl Exec<'_> {
    /// Before the gate: what it is about to judge. None: a press on nothing in particular.
    pub(super) fn to_judge(&self, t: Touch) -> Option<Judged> {
        let seen = self.u.eyes.latest().filter(|_| !matches!(t, Touch::None | Touch::App))?;
        Some(Judged { seen, t, wish: self.wish_for(t), wrote: lock(&self.u.wrote).clone(), deed: None })
    }

    /// The last word before a press leaves. The gate reads for a moment: if another screen has come, the press would land on something that nobody has looked at. Then nothing goes out. What only
    /// moves stops nothing: the place has to be the same, and mean the same.
    pub(super) fn as_judged(&mut self) -> Result<()> {
        let Some(f) = self.u.eyes.latest().filter(|_| self.u.eyes.state() == VideoState::Live) else { return Ok(()) };
        // the last look: what the Return before this one led to may have come only now
        if let Some(row) = self.row.take() {
            let returns = self.judged.as_ref().is_some_and(|j| matches!(j.t, Touch::Return | Touch::Mails));
            if returns && row.here.is_still(&self.here(&f, row.to.is_some())?, &Ours::default()).is_err() {
                return Err(super::press::stale());
            }
            self.row = Some(row);
        }
        let Some(j) = self.judged.take() else { return Ok(()) };
        if j.seen.id() == f.id() {
            return Ok(());
        }
        let other = share(&j.seen, &f) >= OTHER;
        let moved = match (j.t, &self.basis) {
            (Touch::At(s) | Touch::Drag(s, _) | Touch::RowEnd(s, _) | Touch::TapRowEnd(s, _) | Touch::TapDrag(s), Some(Basis::Seen(b))) => disturbed(Thumb::of(&**b), &*f, s.p, &self.path),
            (Touch::At(s) | Touch::Drag(s, _) | Touch::RowEnd(s, _) | Touch::TapRowEnd(s, _) | Touch::TapDrag(s), Some(Basis::Given(b))) => b.size != size_of(&f) || disturbed(b.thumb(), &*f, s.p, &self.path),
            _ => false,
        };
        if other && moved {
            return Err(super::press::stale());
        }
        let word = |s: Spot| changed_beside(&j.seen, &f, s.p, vision::point_scale(size_of(&f).0, size_of(&f).1));
        if !other && !moved && j.deed.is_none() && !matches!(j.t, Touch::At(s) | Touch::Drag(s, _) | Touch::RowEnd(s, _) | Touch::TapRowEnd(s, _) | Touch::TapDrag(s) if word(s)) {
            return Ok(());
        }
        // judged once more, with what was written: the gate has crossed that out already
        let wrote = std::mem::replace(&mut *lock(&self.u.wrote), j.wrote);
        let now = self.deed(j.t, j.wish.as_ref());
        *lock(&self.u.wrote) = wrote;
        match (now?, j.deed) {
            (None, None) => Ok(()),
            (Some(n), Some(d)) if n.follows(&d) => Ok(()),
            _ => Err(super::press::stale()),
        }
    }
}

/// The screen while the user thinks.
struct Screen<'x, 'a> {
    x: &'x mut Exec<'a>,
    t: Touch,
    wish: Option<String>,
}

impl Waiting for Screen<'_, '_> {
    fn still(&mut self) -> Result<()> {
        self.x.thinks()
    }

    fn prove(&mut self) -> Result<()> {
        match self.t {
            Touch::At(s) | Touch::Drag(s, _) | Touch::RowEnd(s, _) | Touch::TapRowEnd(s, _) | Touch::TapDrag(s) => self.x.prove_live(s),
            _ => self.x.prove_live_for_return(),
        }
    }

    fn now(&mut self) -> Result<Option<Deed>> {
        if let Touch::At(s) | Touch::Drag(s, _) | Touch::TapRowEnd(s, _) | Touch::TapDrag(s) = self.t
            && !self.x.same_place(s)?
        {
            // the same words may stand there all the same: only what is said about it counts
            debug::note("approval", json!({ "place": "changed" }));
        }
        let d = self.x.deed(self.t, self.wish.as_ref())?;
        // what the user says yes to is what has to be there at the press
        let seen = self.x.last.clone();
        if self.x.many.is_some() {
            self.x.row = d.as_ref().and_then(Row::of);
        }
        if let (Some(j), Some(seen)) = (&mut self.x.judged, seen) {
            (j.deed, j.seen) = (d.clone(), seen);
        }
        Ok(d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_that_go_out_are_known_in_many_languages() {
        for (l, a) in [
            ("Send", Act::Send),
            ("Send to Ann", Act::Send),
            ("Post", Act::Send),
            ("Senden", Act::Send),
            ("Envoyer", Act::Send),
            ("送信", Act::Send),
            ("Отправить", Act::Send),
            ("Call Ann", Act::Call),
            ("Call +49 30 1234", Act::Call),
            ("Anrufen", Act::Call),
            ("Buy Now", Act::Buy),
            ("Pay $4.99", Act::Buy),
            ("Place your order", Act::Buy),
            ("Jetzt kaufen", Act::Buy),
            ("Zahlungspflichtig bestellen", Act::Buy),
            ("Confirm and pay", Act::Buy),
            ("Subscribe", Act::Buy),
            ("Book now", Act::Book),
            ("Confirm Booking \u{2192}", Act::Book),
            ("Delete for Everyone", Act::Delete),
            ("Allow While Using App", Act::Allow),
        ] {
            assert_eq!(meaning(l), Some(Word::Is(a)), "{l}");
        }
        assert_eq!(meaning("Confirm"), Some(Word::Perhaps(Act::Send)));
        assert_eq!(meaning("slide to pay"), Some(Word::Is(Act::Buy)));
        assert_eq!(meaning("slide to answer"), Some(Word::Slide));
    }

    #[test]
    fn words_that_only_look_like_it_ask_nothing() {
        for l in [
            "", "Sender", "Payments", "Payment method", "Posts", "Call Waiting", "Call Forwarding", "Send & Receive", "Send Read Receipts", "Calls on Other Devices", "Books", "Booking.com", "Order history", "Purchases", "Subscriptions",
            "Call of Duty Mobile", "Delete", "Edit", "Cancel", "Done", "OK", "Next", "Settings", "General", "Messages", "Don\u{2019}t Allow", "Senden und Empfangen", "Pay and display parking zones nearby", "Senders you blocked",
        ] {
            assert_eq!(meaning(l), None, "{l}");
        }
    }

    /// Buttons as they stand in well-known apps, written down without looking at the list. With a price in view, as on the pages where
    /// they stand; the second half has none. What is missed is in docs/approval.md.
    #[test]
    fn a_sample_of_real_buttons() {
        let priced = [
            "Place order", "Swipe to place order", "Checkout", "Request UberX", "Confirm UberX", "Choose UberX", "Book", "Book now", "Reserve", "I'll reserve", "Subscribe", "Start my free trial", "Buy with Apple Pay", "Pay with card", "Donate now",
            "Transfer $50", "Send money", "Renew now", "Upgrade now", "Confirm and pay", "Complete booking", "Get tickets", "Pay \u{20ac}12.50", "Buy Now", "Add tip", "Continue", "Next", "Go to payment",
        ];
        let plain = [
            "Send", "Post", "Publish", "Call", "Video", "FaceTime", "Delete for everyone", "Unsend", "Send invitation", "Allow once", "Accept", "Join", "Follow", "Like", "Connect", "Vote", "Easy Apply", "Going", "Check in", "Add friend", "Leave group",
        ];
        let missed: Vec<_> = priced.iter().filter(|l| !matches!(meaning(l), Some(Word::Is(_) | Word::Perhaps(_)))).chain(plain.iter().filter(|l| !matches!(meaning(l), Some(Word::Is(_))))).collect();
        println!("MISSED {} of {}: {missed:?}", missed.len(), priced.len() + plain.len());
        let known = ["Get tickets", "Add tip", "Continue", "Next", "Go to payment", "Choose UberX", "Video", "Accept", "Join", "Follow", "Like", "Connect", "Vote", "Easy Apply", "Going", "Check in", "Add friend"];
        assert!(missed.iter().all(|m| known.contains(m)), "{missed:?}");
    }

    #[test]
    fn the_list_is_folded_and_has_nothing_twice_with_two_meanings() {
        let mut seen: HashMap<&str, &str> = HashMap::new();
        for (kind, list) in include_str!("outward.txt").lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split_once(": ")) {
            for w in list.split('|').map(str::trim) {
                let bare = w.trim_end_matches('*');
                assert_eq!(fold(bare), bare, "{w}");
                if let Some(k) = seen.insert(w, kind) {
                    // a surer meaning in one language, and none for sure in another
                    assert!(k == kind || kind.starts_with('?') || k.starts_with('?'), "{w}: {k} and {kind}");
                }
            }
        }
        assert!(seen.len() > 600, "{}", seen.len());
    }

    fn label(text: &str, x: f32, y: f32, w: f32) -> Label {
        Label { text: text.into(), at: Rect::new(x, y, w, 20.0) }
    }

    #[test]
    fn amounts_below_the_cut_are_shown() {
        let line = |t: String, x: f32, i: usize| TextLine { text: t, bounds: Rect::new(x, 30.0 * i as f32, 200.0, 20.0), confidence: 1.0, words: Vec::new() };
        let mut v: Vec<TextLine> = (0..14).map(|i| line(format!("Condition {i} of this order, in many words and more"), 20.0, i)).collect();
        v.push(line("Total".into(), 20.0, 14));
        v.push(line("$ 9.00".into(), 300.0, 14));
        let s = cut_short(&v.iter().collect::<Vec<_>>(), 1.0);
        assert!(s.contains("goes on") && s.contains("Total $ 9.00"), "{s}");
        // and who gets it, beside the word or below it
        for (x, i) in [(300.0, 15), (20.0, 16)] {
            let mut v = v.clone();
            v.extend([line("Pay to".into(), 20.0, 15), line("Garden Ltd".into(), x, i), line("Thank you".into(), 20.0, 19)]);
            let s = cut_short(&v.iter().collect::<Vec<_>>(), 1.0);
            assert!(s.contains("Pay to Garden Ltd") && s.contains("Total $ 9.00") && !s.contains("Thank you"), "{s}");
        }
        assert_eq!(cut_short(&v[..2].iter().collect::<Vec<_>>(), 1.0).matches(" / ").count(), 1);
    }

    #[test]
    fn the_reader_slips_but_adds_nothing() {
        assert!(same_letters("Dinner at 8?", "Dinner at B?") && same_letters("It\u{2019}s  5 o'clock", "It's S O'clock") && same_letters("Call me", "CaII me"));
        assert!(!same_letters("5 pm ok", "15 pm ok") && !same_letters("Dinner at 8?", "I quit. Dinner at 8?"));
        // one letter is another message
        for (typed, seen) in [("Lunch at noon?", "Lunch at none?"), ("Dinner at 8", "Dinner at 9"), ("Pay 5.00", "Pay 500"), ("I can now", "I can not"), ("We won", "We won't")] {
            assert!(!same_letters(typed, seen), "{typed} and {seen}");
        }
        assert!(!(0..10).any(|a| (0..10).any(|b| a != b && same_letters(&a.to_string(), &b.to_string()))));
    }

    /// 156: what iOS makes of a word by itself, and signs that turn a message round.
    #[test]
    fn words_that_only_look_alike_are_told_apart() {
        for (a, b) in [("quest", "guest"), ("fall", "fail"), ("mall", "mail"), ("modem", "modern"), ("a part", "apart"), ("No, go", "No go"), ("Pay .5", "Pay 5"), ("We agree?", "We agree"), ("vv", "w"), ("go!", "gol")] {
            for (typed, seen) in [(a, b), (b, a)] {
                assert!(!same_letters(typed, seen) && !holds_letters(&format!("Hello and more. {typed}"), seen), "{typed} and {seen}");
            }
        }
        assert!(holds_letters("Hello. Dinner at 8?", "Dinner at 8?"));
        // not while the user thinks either
        let deed = |t: &str| Deed { text: Some(t.into()), ..Deed::new(Act::Send, "Tap 'Send'") };
        assert!(!deed("apart").follows(&deed("a part")) && deed("a  part").follows(&deed("a part")));
    }

    #[test]
    fn only_the_known_head_of_a_letter_is_left_out_of_its_text() {
        let text = |v: &[&str]| {
            let line = |(i, t): (usize, &&str)| TextLine { text: t.to_string(), bounds: Rect::new(16.0, 100.0 + 30.0 * i as f32, 200.0, 20.0), confidence: 1.0, words: Vec::new() };
            message(&v.iter().enumerate().map(line).collect::<Vec<_>>(), (400.0, 800.0), 1.0, 800.0)
        };
        let is = |v: &[&str], t: &str| assert_eq!(text(v).as_deref(), Some(t), "{v:?}");
        is(&["To: Ann", "Cc/Bcc, From: me@example.com", "Subject:", "Dinner at 8?"], "Dinner at 8?");
        is(&["To: Ann", "Subject: Lunch", "at 8?"], "Lunch at 8?");
        // what somebody wrote, whatever it looks like
        is(&["To: Ann", "Subject:", "I quit.", "Note: Dinner at 8?"], "I quit. Note: Dinner at 8?");
        is(&["To: Ann", "Subject: I quit", "Subject: Dinner at 8?"], "I quit Subject: Dinner at 8?");
        assert_eq!((text(&["To: Ann", "I quit.", "Subject: Dinner at 8?"]), text(&["To: Ann", "Prio: high", "Subject:", "x"]), text(&["To: Ann", "Dinner at 8?"])), (None, None, None));
    }

    #[test]
    fn a_wide_button_and_its_second_line_count() {
        let size = (400.0, 800.0);
        let all = [label("Buy Now", 165.0, 700.0, 70.0), label("$4.99", 180.0, 722.0, 40.0), label("Terms", 20.0, 600.0, 50.0)];
        let names = |p| under(&all, p, size, 1.0).into_iter().map(|l| l.text).collect::<Vec<_>>();
        assert_eq!(names((60.0, 708.0)), ["Buy Now", "$4.99"]);
        assert_eq!(names((200.0, 735.0)), ["$4.99", "Buy Now"]);
        assert_eq!(names((45.0, 610.0)), ["Terms"]);
        assert!(names((200.0, 400.0)).is_empty());
    }

    #[test]
    fn amounts_and_addresses() {
        assert!(["$4.99", "12,50 \u{20ac}", "EUR 30", "120 kr", "\u{a5}300"].iter().all(|s| money(s)));
        assert!(!["Total", "4 people", "Krone 7 left", "\u{20ac}"].iter().any(|s| money(s)));
        assert!(is_address("example.com") && is_address("shop.example.co.uk") && !is_address("see you at 8.") && !is_address("hi"));
        let to = |v: &[(&str, f32)], chat| addressed(&v.iter().map(|(t, y)| label(t, 16.0, *y, 9.0)).collect::<Vec<_>>(), (400.0, 800.0), 1.0, chat);
        assert_eq!(to(&[("Cc/Bcc, From:", 130.0), ("To: Ann Example", 100.0)], false).unwrap(), "Ann Example");
        assert_eq!(to(&[("To: Ann", 100.0), ("Cc: Eve", 130.0), ("Bcc:", 160.0), ("Subject: Lunch", 190.0)], false).unwrap(), "Ann; CC: Eve");
        assert_eq!(to(&[("To: Ann,", 100.0), ("Eve", 130.0), ("Subject:", 160.0)], false).unwrap(), "Ann, Eve");
        assert!(to(&[("To: Ann,", 100.0), ("Subject:", 130.0)], false).unwrap().contains("can't be read"));
        for cc in ["Kopia", "Kopi", "DW", "UDW", "Whatever"] {
            let l = format!("{cc}: Eve");
            assert_eq!(to(&[("To: Ann", 100.0), (&l, 130.0), ("Subject: Lunch", 160.0), ("Note: hi", 190.0)], false).unwrap(), format!("Ann; {}: Eve", cc.to_uppercase()));
        }
        // somebody wrote it: in a chat, and on a page without such a head
        assert_eq!((to(&[("To: Ann", 300.0)], true), to(&[("To: Ann", 100.0)], false), to(&[("To: Ann", 100.0)], true).as_deref()), (None, None, Some("Ann")));
    }
}
