//! Fields to type into: the one that belongs to a label, the caret, and the on-screen keyboard.

use crate::blobs::blobs;
use crate::look::{apart, tint, Colour, Look, CELL};
use crate::plane::Plane;
use crate::{point_scale, similarity, Planes, Rect, TextLine};

/// Where the label stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// In the empty field, faint. It goes away with the first letter.
    Inside,
    /// Small, at the top of the box or over its upper line.
    Floating,
    /// In the same row.
    Beside,
    Above,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub bounds: Rect,
    pub place: Place,
    /// What is in it now, without the label.
    pub text: Option<String>,
    /// `text` is faint: a prompt, or a grey value.
    pub faint: bool,
    /// Boxes for one character each, of which `bounds` is the first. 1 for an ordinary field.
    pub parts: usize,
    /// The on-screen keyboard lies over a part of it.
    pub covered: bool,
    /// 0 to 1. A picture never proves a field: under 0.6 it is only a likely place, and any needs its caret to be seen.
    pub sure: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum FieldFor {
    One(Field),
    /// They fit equally well.
    Several(Vec<Field>),
    None(&'static str),
}

/// In points.
const HIGH: (f32, f32) = (28.0, 72.0);
/// A box for several lines of text.
const TALLEST: f32 = 240.0;
/// Between a label and the box under it.
const GAP: f32 = 24.0;

struct Scene<'a> {
    look: Look,
    lines: &'a [TextLine],
    boxes: Vec<Rect>,
    /// The strongest contrast of any text here.
    strong: u32,
    /// Native pixels per point.
    k: f32,
    keys: Option<Rect>,
}

/// The field that belongs to `label`, which has to stand alone in its line. `*`, `:` and the like behind it don't count.
pub fn field_for(p: &Planes, lines: &[TextLine], label: &str) -> FieldFor {
    let Some(s) = Scene::new(p, lines) else { return FieldFor::None("no picture") };
    let own = split(&s.look, lines, label);
    if own.is_empty() {
        return FieldFor::None("this label isn't on the screen");
    }
    let mut v: Vec<Field> = Vec::new();
    for (l, rest) in &own {
        for f in s.field(l, rest) {
            if !v.iter().any(|o| o.bounds.iou(&f.bounds) > 0.5) {
                v.push(f);
            }
        }
    }
    match v.len() {
        0 => FieldFor::None("no field was recognised at this label"),
        1 => FieldFor::One(v.remove(0)),
        _ => FieldFor::Several(v),
    }
}

/// The field around a point: a box one could type into, or the strip over a line. Its `text` is everything in it; a
/// prompt is `faint`. A row of a table is no box of its own and gives None.
pub fn field_at(p: &Planes, lines: &[TextLine], at: (f32, f32)) -> Option<Field> {
    Fields::new(p, lines).at(at)
}

/// One picture, looked over once, for many places in it.
pub struct Fields<'a>(Option<Scene<'a>>);

impl<'a> Fields<'a> {
    pub fn new(p: &Planes, lines: &'a [TextLine]) -> Fields<'a> {
        Fields(Scene::new(p, lines))
    }

    /// See [`field_at`].
    pub fn at(&self, at: (f32, f32)) -> Option<Field> {
        in_scene(self.0.as_ref()?, at)
    }

    /// A box that [`Fields::at`] takes for no field only because of what stands in it: one line in its middle, as on a button, something
    /// at one end, as the arrow of a row, or two texts side by side. What somebody has written can look like each of them. True: one
    /// text and no more. Its height, its colour and the lines across it still count.
    pub fn perhaps(&self, at: (f32, f32)) -> Option<(Field, bool)> {
        let s = self.0.as_ref()?;
        let b = s.boxes.iter().rev().find(|b| b.contains(at) && s.could_be_one(b, TALLEST))?;
        let mut v = s.inside(b, &Rect::default());
        v.sort_by(|a, b| a.bounds.y.total_cmp(&b.bounds.y));
        let one = !v.windows(2).any(|w| level(w[0], w[1]));
        Some((s.make(*b, Place::Inside, &v, 0.4), one))
    }

    pub fn keyboard(&self) -> Option<Rect> {
        self.0.as_ref()?.keys
    }

    /// A box around a point that is no field only because it is too high, or because there is more in it than plain text: a
    /// message with a photo looks like this, and so does many a card. See [`Fields::at`] first.
    pub fn more_than_a_field(&self, at: (f32, f32)) -> Option<BigBox> {
        let s = self.0.as_ref()?;
        let k = s.k;
        let odd = |b: &&Rect| {
            let c = s.look.colour(&b.grow(-3.0 * k).scaled(1.0 / CELL));
            b.contains(at) && b.h > HIGH.1 * k && (b.h > TALLEST * k || c.is_some_and(|c| s.ruled(b, c)))
        };
        let b = s.boxes.iter().filter(odd).max_by(|a, b| a.area().total_cmp(&b.area()))?;
        let mut v = s.inside(b, &Rect::default());
        v.sort_by(|a, b| a.bounds.center().1.total_cmp(&b.bounds.center().1));
        // rows stand further apart than the lines of a text, and evenly. Two lines can be one in a photo and the prompt below it, and a
        // list has no prompt
        let steps: Vec<f32> = v.windows(2).map(|w| w[1].bounds.center().1 - w[0].bounds.center().1).filter(|d| *d >= 8.0 * k).collect();
        let (least, most) = steps.iter().fold((f32::MAX, 0.0f32), |(a, b), d| (a.min(*d), b.max(*d)));
        // and further than the lines of a large text
        let high = v.iter().map(|l| l.bounds.h).fold(0.0, f32::max);
        let list = steps.len() > 1 && least >= (36.0 * k).max(2.2 * high) && most - least < 6.0 * k && !v.iter().any(|l| s.faint(&l.bounds));
        let text = v.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join(" ");
        Some(BigBox { bounds: *b, text: v.iter().any(|l| !s.faint(&l.bounds)).then_some(text), list })
    }
}

/// See [`Fields::more_than_a_field`].
#[derive(Clone, Debug, PartialEq)]
pub struct BigBox {
    pub bounds: Rect,
    /// What the reader found in it. None: nothing but a prompt.
    pub text: Option<String>,
    /// Its lines stand apart like the rows of a list.
    pub list: bool,
}

/// Side by side.
fn level(a: &TextLine, b: &TextLine) -> bool {
    (a.bounds.center().1 - b.bounds.center().1).abs() < 0.5 * a.bounds.h
}

fn in_scene(s: &Scene, at: (f32, f32)) -> Option<Field> {
    let k = s.k;
    if let Some(b) = s.boxes.iter().rev().find(|b| b.contains(at) && s.typable(b, TALLEST)) {
        if let Some((first, n)) = s.parts(b) {
            return Some(Field { parts: n, ..s.make(first, Place::Inside, &[], 0.8) });
        }
        let mut v = s.inside(b, &Rect::default());
        v.sort_by(|a, b| a.bounds.y.total_cmp(&b.bounds.y));
        // a small label over what is typed
        if let [l, rest @ ..] = &v[..] {
            let low = |o: &&TextLine| o.bounds.center().1 > l.bounds.bottom();
            if b.h <= HIGH.1 * k && l.bounds.center().1 - b.y < 0.4 * b.h && l.bounds.h < 0.35 * b.h && rest.iter().all(low) {
                return Some(s.make(*b, Place::Floating, rest, 0.85));
            }
        }
        // a name on one side and a value on the other: a row
        if v.windows(2).any(|w| level(w[0], w[1])) || s.other(b, &v) {
            return None;
        }
        let empty = v.iter().all(|l| s.faint(&l.bounds));
        return Some(s.make(*b, Place::Inside, &v, if empty { 0.9 } else { 0.6 }));
    }
    if s.boxes.iter().any(|b| b.contains(at)) {
        return None;
    }
    let r = s.rules().into_iter().filter(|r| r.x <= at.0 && r.right() >= at.0 && (-2.0 * k..36.0 * k).contains(&(r.y - at.1))).min_by(|a, b| a.y.total_cmp(&b.y))?;
    let strip = Rect::new(r.x, r.y - 36.0 * k, r.w, 36.0 * k);
    Some(s.make(strip, Place::Inside, &s.inside(&strip, &Rect::default()), 0.7))
}

/// Lines that are the label. A value right behind it may have been read with it: then it differs in colour.
fn split(look: &Look, lines: &[TextLine], label: &str) -> Vec<(Rect, Vec<TextLine>)> {
    let bare = |s: &str| s.trim_end_matches(['*', ':', '：', ' ', '•']).trim_start_matches(['*', ' ']).to_string();
    let want = bare(label);
    let same = |s: &str| !want.is_empty() && similarity(&bare(s), &want) >= 0.999;
    let mut v = Vec::new();
    for l in lines {
        if same(&l.text) {
            v.push((l.bounds, Vec::new()));
            continue;
        }
        for n in 1..l.words.len() {
            let (a, b) = l.words.split_at(n);
            let join = |w: &[crate::Word]| w.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
            let around = |w: &[crate::Word]| w.iter().fold(Rect::default(), |u, w| u.union(&w.bounds));
            if !same(&join(a)) {
                continue;
            }
            let (ra, rb) = (around(a), around(b));
            if let (Some((_, x)), Some((_, y))) = (look.ink(&ra), look.ink(&rb)) {
                if apart(x, y) > 40 {
                    v.push((ra, vec![TextLine { text: join(b), bounds: rb, confidence: l.confidence, words: b.to_vec() }]));
                }
            }
        }
    }
    v
}

fn contrast(look: &Look, r: &Rect) -> Option<u32> {
    look.ink(r).map(|(g, i)| g[0].abs_diff(i[0]) as u32)
}

impl<'a> Scene<'a> {
    fn new(p: &Planes, lines: &'a [TextLine]) -> Option<Scene<'a>> {
        let look = Look::new(p)?;
        let fills = look.fills();
        // the page itself isn't a box
        let boxes = look.boxes(7, lines, &fills).into_iter().filter(|b| b.w < 0.985 * p.width as f32).collect();
        let strong = lines.iter().filter_map(|l| contrast(&look, &l.bounds)).max().unwrap_or(255);
        let keys = keys(&look, &fills);
        Some(Scene { look, lines, boxes, strong, k: point_scale(p.width, p.height), keys })
    }

    fn make(&self, b: Rect, place: Place, others: &[&TextLine], sure: f32) -> Field {
        let text = others.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join(" ");
        let faint = !others.is_empty() && others.iter().all(|l| self.faint(&l.bounds));
        let covered = self.keys.is_some_and(|k| b.intersect(&k).h > 0.25 * b.h);
        Field { bounds: b, place, text: (!text.is_empty()).then_some(text), faint, parts: 1, covered, sure }
    }

    /// Something arrow-like at an end of the box, besides the texts in it: a row that opens a page.
    fn other(&self, b: &Rect, texts: &[&TextLine]) -> bool {
        let k = self.k;
        let r = b.grow(-4.0 * k);
        let Some(ground) = self.look.colour(&r.scaled(1.0 / CELL)) else { return true };
        let end = |x: f32| {
            let e = Rect::new(x, b.center().1 - 9.0 * k, 26.0 * k, 18.0 * k);
            let c = e.scaled(1.0 / CELL);
            let far = texts.iter().all(|t| t.bounds.grow(2.0 * k).intersect(&e).is_empty());
            // an arrow of a row is thin; a round button to clear a field covers more
            far && (0.02..0.2).contains(&(1.0 - self.look.share(&c, ground, 14)))
        };
        let v = texts.iter().any(|t| !self.faint(&t.bounds));
        v && (end(r.x) || end(r.right() - 26.0 * k))
    }

    /// Level lines that end before the screen does, unlike those between the rows of a list.
    fn rules(&self) -> Vec<Rect> {
        let (k, whole) = (self.k, self.look.w as f32 * CELL);
        self.look
            .outlines(7, self.lines)
            .iter()
            .filter(|b| b.h as f32 <= 2.5 * self.look.k + 1.0 && b.w as f32 >= 60.0 * self.look.k)
            .map(|b| Rect::new(b.x as f32, b.y as f32, b.w as f32, b.h as f32).scaled(CELL))
            .filter(|r| r.x > 10.0 * k && r.right() < whole - 10.0 * k)
            .collect()
    }

    /// Faint and without a tint, as a prompt is.
    fn faint(&self, r: &Rect) -> bool {
        self.look.ink(r).is_some_and(|(g, i)| g[0].abs_diff(i[0]) as f32 <= 0.6 * self.strong as f32 && tint(i) < 20.0)
    }

    fn inside(&self, b: &Rect, but: &Rect) -> Vec<&TextLine> {
        self.lines.iter().filter(|l| b.contains(l.bounds.center()) && l.bounds.iou(but) < 0.5).collect()
    }

    /// A box one can type into, as far as its look tells: no coloured button, no text in its middle.
    fn typable(&self, b: &Rect, most: f32) -> bool {
        let v = self.inside(b, &Rect::default());
        let centred = |l: &&TextLine| (l.bounds.center().0 - b.center().0).abs() < 0.06 * b.w && l.bounds.x - b.x > 24.0 * self.k;
        !(v.len() == 1 && v.iter().any(centred)) && self.could_be_one(b, most)
    }

    /// The same without a look at its text.
    fn could_be_one(&self, b: &Rect, most: f32) -> bool {
        let h = b.h / self.k;
        if h < HIGH.0 || h > most || b.w < 28.0 * self.k {
            return false;
        }
        let Some(c) = self.look.colour(&b.grow(-3.0 * self.k).scaled(1.0 / CELL)) else { return false };
        tint(c) < 25.0 && !(h > HIGH.1 && self.ruled(b, c))
    }

    /// A table has lines across, on its ground `c`.
    fn ruled(&self, b: &Rect, c: Colour) -> bool {
        let inner = b.grow(-6.0 * self.k).scaled(1.0 / CELL);
        (inner.y as usize..inner.bottom() as usize).any(|y| self.look.share(&Rect::new(inner.x + 0.2 * inner.w, y as f32, 0.6 * inner.w, 1.0), c, 5) < 0.2)
    }

    fn field(&self, l: &Rect, rest: &[TextLine]) -> Vec<Field> {
        let k = self.k;
        let (cx, cy) = l.center();
        // the smallest box around it that could be a field
        let around = self.boxes.iter().rev().find(|b| b.contains((cx, cy)) && self.typable(b, TALLEST));
        if let Some(b) = around {
            let others: Vec<&TextLine> = self.inside(b, l).into_iter().filter(|o| o.bounds.intersect(l).area() < 0.3 * l.area()).collect();
            let low = b.h > HIGH.1 * k;
            let lead = (l.x - b.x).min(b.right() - l.right()) < 48.0 * k;
            let under = |o: &&TextLine| o.bounds.y > cy && o.bounds.x.max(l.x) < o.bounds.right().min(l.right()).max(l.x + 12.0 * k);
            if others.is_empty() && rest.is_empty() && lead {
                if !low && cy - b.y < 0.4 * b.h && l.h < 0.35 * b.h {
                    return vec![self.make(*b, Place::Floating, &others, 0.85)];
                }
                if self.faint(l) {
                    return vec![self.make(*b, Place::Inside, &others, if low { 0.7 } else { 0.9 })];
                }
            }
            if !others.is_empty() && !low && others.iter().all(under) && cy - b.y < 0.45 * b.h {
                return vec![self.make(*b, Place::Floating, &others, 0.9)];
            }
        }
        // over the upper line of an outlined box
        if let Some(b) = self.boxes.iter().rev().find(|b| (cy - b.y).abs() < 8.0 * k && l.x > b.x && l.right() < b.right() && self.typable(b, TALLEST)) {
            return vec![self.make(*b, Place::Floating, &self.inside(b, l), 0.9)];
        }
        if let Some(f) = self.beside(l, rest) {
            return vec![f];
        }
        self.under(l).into_iter().collect()
    }

    fn beside(&self, l: &Rect, rest: &[TextLine]) -> Option<Field> {
        let k = self.k;
        let cy = l.center().1;
        let level = |r: &Rect| r.y < cy && r.bottom() > cy;
        let clear = |b: &Rect| {
            let (from, to) = if b.x > l.x { (l.right(), b.x) } else { (b.right(), l.x) };
            to - from < 120.0 * k && !self.lines.iter().any(|o| level(&o.bounds) && o.bounds.center().0 > from && o.bounds.center().0 < to)
        };
        let beside: Vec<&Rect> = self.boxes.iter().filter(|b| level(b) && (b.x >= l.right() || b.right() <= l.x) && self.typable(b, TALLEST) && clear(b)).collect();
        match beside[..] {
            [b] => return Some(self.make(*b, Place::Beside, &self.inside(b, l), 0.9)),
            [] => {}
            _ => {
                // one box a character
                let (first, n) = self.parts(beside[beside.len() - 1])?;
                return Some(Field { parts: n, ..self.make(first, Place::Beside, &[], 0.8) });
            }
        }
        // a row of a table: the free space behind the label
        let card = self.boxes.iter().rev().find(|b| b.contains(l.center()) && b.w > 200.0 * k)?;
        if (l.x - card.x).min(card.right() - l.right()) > 60.0 * k {
            return None;
        }
        let from_left = l.x - card.x < card.right() - l.right();
        let high = (28.0 * k).max(1.8 * l.h).min(card.h - 8.0 * k);
        let (from, to) = if from_left { (l.right() + 6.0 * k, card.right() - 8.0 * k) } else { (card.x + 8.0 * k, l.x - 6.0 * k) };
        let r = Rect::new(from, cy - high / 2.0, to - from, high).intersect(&card.grow(-4.0 * k));
        if r.w < 60.0 * k || r.h < 20.0 * k {
            return None;
        }
        let mut values: Vec<&TextLine> = self.lines.iter().filter(|o| r.contains(o.bounds.center()) && o.bounds.intersect(l).is_empty()).collect();
        values.extend(rest);
        // an arrow, a switch or a picture there: the row does something else
        let ground = self.look.colour(&Rect::new(l.x, l.y - 4.0 * k, l.w, 3.0 * k).scaled(1.0 / CELL)).filter(|c| tint(*c) < 25.0)?;
        let other = |r: &Rect| {
            let c = self.look.cells(&r.scaled(1.0 / CELL)).map_or(Rect::default(), |c| Rect::new(c.0 as f32, c.1 as f32, c.2 as f32, c.3 as f32));
            c.area() * (1.0 - self.look.share(&c, ground, 12))
        };
        let text: f32 = values.iter().map(|v| other(&v.bounds.grow(2.0 * k).intersect(&r))).sum();
        if other(&r) - text > 4.0 * self.look.k * self.look.k {
            return None;
        }
        // information rows look the same
        Some(self.make(r, Place::Beside, &values, 0.5))
    }

    fn under(&self, l: &Rect) -> Option<Field> {
        let k = self.k;
        let edge = |b: &Rect| (-4.0 * k..20.0 * k).contains(&(l.x - b.x)) || (-4.0 * k..20.0 * k).contains(&(b.right() - l.right()));
        let gap = |b: &Rect| (-2.0 * k..GAP.max(1.5 * l.h / k) * k).contains(&(b.y - l.bottom()));
        let between = |top: f32| self.lines.iter().any(|o| o.bounds.center().1 > l.bottom() && o.bounds.center().1 < top && o.bounds.x < l.right() && o.bounds.right() > l.x);
        let b = self.boxes.iter().filter(|b| gap(b) && !between(b.y)).min_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
        if let Some(b) = b {
            if let Some((first, n)) = self.parts(b) {
                return Some(Field { parts: n, ..self.make(first, Place::Above, &[], 0.8) });
            }
            if edge(b) && self.typable(b, TALLEST) {
                let v = self.inside(b, l);
                // a row with a name of its own rather than a value
                let named = v.iter().any(|o| !self.faint(&o.bounds));
                return Some(self.make(*b, Place::Above, &v, if named || b.h > HIGH.1 * k { 0.6 } else { 0.9 }));
            }
            return None;
        }
        self.underlined(l)
    }

    /// Four to eight equal small boxes in one row with `b`: the first and how many.
    fn parts(&self, b: &Rect) -> Option<(Rect, usize)> {
        if b.w > 72.0 * self.k || b.h > HIGH.1 * self.k || b.h < HIGH.0 * self.k {
            return None;
        }
        let same = |o: &&Rect| (o.y - b.y).abs() < 2.0 * self.k && (o.w - b.w).abs() < 2.0 * self.k && (o.h - b.h).abs() < 2.0 * self.k;
        let mut v: Vec<&Rect> = self.boxes.iter().filter(same).collect();
        // digits run from the left on every phone
        v.sort_by(|a, b| a.x.total_cmp(&b.x));
        (4..=8).contains(&v.len()).then(|| (*v[0], v.len()))
    }

    /// A line under an empty strip. The lines between rows of a list reach the edge of the screen or of their card.
    fn underlined(&self, l: &Rect) -> Option<Field> {
        let k = self.k;
        if self.boxes.iter().any(|b| b.contains(l.center())) {
            return None;
        }
        let rules = self.rules();
        let start = |r: &Rect| (l.x - r.x).abs() < 10.0 * k || (r.right() - l.right()).abs() < 10.0 * k;
        let r = rules.iter().filter(|r| r.y > l.center().1 && (-3.0 * k..60.0 * k).contains(&(r.y - l.bottom())) && start(r)).min_by(|a, b| a.y.total_cmp(&b.y))?;
        let gap = r.y - l.bottom();
        if gap < 20.0 * k {
            let strip = Rect::new(r.x, r.y - 36.0 * k, r.w, 36.0 * k);
            return (self.faint(l) && self.inside(&strip, l).is_empty()).then(|| self.make(strip, Place::Inside, &[], 0.8));
        }
        let strip = Rect::new(r.x, l.bottom() + 1.0, r.w, gap - 1.0);
        Some(self.make(strip, Place::Above, &self.inside(&strip, l), 0.8))
    }
}

/// The caret in `field`: a thin upright stroke of one colour that isn't there in `before` and stands by itself. A caret
/// that doesn't blink is only seen this way, too. Letters that came at the same moment aren't mistaken for one, as they
/// have neighbours. None when in doubt. So a black or white caret isn't reported, as it can't be told from a lone letter.
pub fn caret(before: &Planes, after: &Planes, field: &Rect) -> Option<Rect> {
    let (a, b) = (Plane::luma(before)?, Plane::luma(after)?);
    if (a.w, a.h) != (b.w, b.h) {
        return None;
    }
    let look = Look::new(after)?;
    let k = point_scale(after.width, after.height);
    let ground = look.colour(&field.grow(-4.0 * k).scaled(1.0 / CELL))?;
    // the frame may have changed with it
    let (x, y, w, h) = field.grow(-1.5 * k).pixels(b.w, b.h)?;
    // new ink: what went away has the ground's colour now
    let ink = |c: usize, r: usize| {
        let v = b.row(r)[c];
        a.row(r)[c].abs_diff(v) > 24 && v.abs_diff(ground[0]) > 24
    };
    let mut mask: Vec<u8> = (y..y + h).flat_map(|r| (x..x + w).map(move |c| (c, r))).map(|(c, r)| ink(c, r) as u8).collect();
    // what touches the border belongs to the frame
    let v: Vec<_> = blobs(&mut mask, w).into_iter().filter(|c| c.count as f32 > 0.6 * k * k && c.x > 0 && c.y > 0 && c.x + c.w < w && c.y + c.h < h).collect();
    let place = |c: &crate::blobs::Blob| Rect::new((x + c.x) as f32, (y + c.y) as f32, c.w as f32, c.h as f32);
    let alone = |c: &crate::blobs::Blob| {
        let gap = |o: &crate::blobs::Blob| (o.x as f32 - (c.x + c.w) as f32).max(c.x as f32 - (o.x + o.w) as f32);
        // side by side, not a label above it that hangs down a little
        let level = |o: &crate::blobs::Blob| 2 * (o.y + o.h).min(c.y + c.h).saturating_sub(o.y.max(c.y)) > o.h.min(c.h);
        !v.iter().any(|o| !std::ptr::eq(o, c) && level(o) && gap(o) < 1.3 * c.h as f32)
    };
    let coloured = |c: &crate::blobs::Blob| {
        let r = place(c);
        look.colour(&Rect::new(r.x, r.y + 0.2 * r.h, r.w, 0.6 * r.h).scaled(1.0 / CELL)).is_some_and(|c| tint(c) > 20.0)
    };
    let mut carets = v.iter().filter(|c| {
        let (cw, ch) = (c.w as f32 / k, c.h as f32 / k);
        (0.8..=4.0).contains(&cw) && (13.0..=66.0).contains(&ch) && c.count as f32 > 0.85 * (c.w * c.h) as f32 && (c.h as f32) < 0.93 * field.h && alone(c) && coloured(c)
    });
    let one = carets.next()?;
    carets.next().is_none().then(|| place(one))
}

/// Around everything that got the colour of marked text, wherever on the screen, so that it can be compared with
/// `field`. The mark is a light layer of the app's colour under the letters. None when there is none, or when it has no
/// colour: then nothing can be told.
pub fn marked(before: &Planes, after: &Planes, field: &Rect) -> Option<Rect> {
    let (a, b) = (Look::new(before)?, Look::new(after)?);
    if (a.w, a.h) != (b.w, b.h) {
        return None;
    }
    let mut mask = vec![0u8; b.w * b.h];
    for (i, m) in mask.iter_mut().enumerate() {
        let (x, y) = ((i % b.w) as f32, (i / b.w) as f32);
        let (was, is) = (a.at(x, y), b.at(x, y));
        *m = ((8..=110).contains(&apart(was, is)) && tint(is) > tint(was) + 6.0) as u8;
    }
    let k = b.k;
    let field = field.grow(2.0 * k * CELL).scaled(1.0 / CELL);
    let v = blobs(&mut mask, b.w).into_iter().filter_map(|c| {
        let r = Rect::new(c.x as f32, c.y as f32, c.w as f32, c.h as f32);
        // the caret and a coloured frame aren't marks; in the field a single narrow letter may be
        let least = if field.contains(r.center()) { 3.5 } else { 8.0 };
        (r.w > least * k && r.h > 9.0 * k && c.count as f32 > 0.45 * r.area()).then_some(r)
    });
    let r = v.reduce(|u, r| u.union(&r))?;
    Some(r.scaled(CELL))
}

/// The on-screen keyboard, from its upper edge down. Letters or digits, any language.
pub fn keyboard(p: &Planes) -> Option<Rect> {
    let look = Look::new(p)?;
    keys(&look, &look.fills())
}

fn keys(look: &Look, fills: &[(Rect, Colour)]) -> Option<Rect> {
    let k = look.k * CELL;
    let (pw, ph) = (look.w as f32 * CELL, look.h as f32 * CELL);
    let mut v: Vec<Rect> = look.boxes(7, &[], fills).into_iter().filter(|b| b.y > 0.3 * ph && (26.0 * k..60.0 * k).contains(&b.h) && (20.0 * k..0.45 * pw).contains(&b.w)).collect();
    v.sort_by(|a, b| a.center().1.total_cmp(&b.center().1));
    // rows of keys of one height that fill the width
    let mut rows: Vec<Rect> = Vec::new();
    let mut i = 0;
    while i < v.len() {
        let mut n = 1;
        while i + n < v.len() && v[i + n].center().1 - v[i].center().1 < 4.0 * k {
            n += 1;
        }
        let row = &v[i..i + n];
        let all = row.iter().fold(Rect::default(), |u, r| u.union(r));
        if n >= 3 && all.w > 0.6 * pw && row.iter().all(|r| (r.h - row[0].h).abs() < 0.15 * row[0].h) {
            rows.push(all);
        }
        i += n;
    }
    // the last three or more, evenly spaced
    let step = |a: &Rect, b: &Rect| b.center().1 - a.center().1;
    let mut first = rows.len().checked_sub(1)?;
    while first > 0 && (34.0 * k..72.0 * k).contains(&step(&rows[first - 1], &rows[first])) {
        first -= 1;
    }
    if rows.len() - first < 3 {
        return None;
    }
    let top = rows[first].y;
    // the edge of the panel, above the bar with suggestions
    let across = |y: f32| {
        let y = y / CELL;
        let n = (0..20).filter(|i| {
            let x = look.w as f32 * (*i as f32 + 0.5) / 20.0;
            apart(look.at(x, y), look.at(x, y - 2.0)) > 7
        });
        n.count() >= 18
    };
    let edge = (1..(80.0 * k) as usize).map(|d| top - d as f32).find(|y| *y > 4.0 && across(*y)).unwrap_or(top - 8.0 * k);
    Some(Rect::new(0.0, edge, pw, ph - edge))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw::*;

    /// English and Arabic, as the labels of a page.
    fn say(s: &Style, en: &'static str, ar: &'static str) -> &'static str {
        if s.right { ar } else { en }
    }
    const CITY: (&str, &str) = ("City", "المدينة");
    const NAME: (&str, &str) = ("Name", "الاسم");
    const ROME: (&str, &str) = ("Rome", "روما");

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Kind {
        Prompt,
        PromptOutlined,
        FloatingFull,
        FloatingEmpty,
        OnTheLine,
        Beside,
        BesideFull,
        Row,
        RowFull,
        Above,
        AboveFull,
        Under,
        UnderPrompt,
    }
    use Kind::*;
    const KINDS: [Kind; 13] = [Prompt, PromptOutlined, FloatingFull, FloatingEmpty, OnTheLine, Beside, BesideFull, Row, RowFull, Above, AboveFull, Under, UnderPrompt];

    /// Draws one field with its label; its real place and what should be found out.
    fn put(ui: &mut Ui, kind: Kind, y: f32, label: &str, value: &str) -> (Rect, Place, bool) {
        let (w, b) = (ui.w - 40.0, ui.s.body);
        let (ink, grey, faint, card, rule, page) = (ui.ink(), ui.grey(), ui.faint(), ui.card(), ui.rule(), ui.page());
        let high = (b * 1.4 + 18.0).clamp(40.0, 70.0);
        let small = (b * 0.7).max(11.0).min(high * 0.24);
        let mid = y + high / 2.0;
        match kind {
            Prompt => {
                ui.rect(20.0, y, w, high, 10.0, card);
                ui.text(label, 34.0, mid, b, faint, At::Start);
                (ui.real(20.0, y, w, high), Place::Inside, false)
            }
            PromptOutlined => {
                ui.frame(20.0, y, w, high, 8.0, 1.0, rule, page);
                ui.text(label, 34.0, mid, b, faint, At::Start);
                (ui.real(20.0, y, w, high), Place::Inside, false)
            }
            FloatingFull | FloatingEmpty => {
                ui.rect(20.0, y, w, high.max(52.0), 10.0, card);
                ui.text(label, 34.0, y + 12.0, small.min(12.0), grey, At::Start);
                if kind == FloatingFull {
                    ui.text(value, 34.0, y + 34.0, b.min(22.0), ink, At::Start);
                }
                (ui.real(20.0, y, w, high.max(52.0)), Place::Floating, kind == FloatingFull)
            }
            OnTheLine => {
                ui.frame(20.0, y, w, high, 6.0, 1.0, rule, page);
                let wide = label.chars().count() as f32 * 8.0;
                ui.rect(32.0, y - 2.0, wide + 6.0, 5.0, 0.0, page);
                ui.text(label, 34.0, y, 12.0, grey, At::Start);
                ui.text(value, 34.0, mid, b.min(24.0), ink, At::Start);
                (ui.real(20.0, y, w, high), Place::Floating, true)
            }
            Beside | BesideFull => {
                ui.text(label, 20.0, mid, b.min(26.0), ink, At::Start);
                ui.rect(140.0, y, w - 120.0, high, 8.0, card);
                if kind == BesideFull {
                    ui.text(value, 152.0, mid, b, ink, At::Start);
                }
                (ui.real(140.0, y, w - 120.0, high), Place::Beside, kind == BesideFull)
            }
            Row | RowFull => {
                ui.rect(16.0, y, ui.w - 32.0, high, 10.0, card);
                let l = ui.text(label, 32.0, mid, b, ink, At::Start);
                if kind == RowFull {
                    ui.text(value, ui.w - 32.0, mid, b, grey, At::End);
                }
                let end = l.w / ui.k + 32.0;
                (ui.real(end, y, ui.w - 24.0 - end, high), Place::Beside, kind == RowFull)
            }
            Above | AboveFull => {
                ui.text(label, 22.0, y - 12.0, b.min(17.0), ink, At::Start);
                ui.frame(20.0, y, w, high, 8.0, 1.0, rule, card);
                if kind == AboveFull {
                    ui.text(value, 34.0, mid, b, ink, At::Start);
                }
                (ui.real(20.0, y, w, high), Place::Above, kind == AboveFull)
            }
            Under => {
                ui.text(label, 20.0, y - 6.0, b.min(17.0), grey, At::Start);
                ui.rect(20.0, y + 38.0, w, 1.0, 0.0, rule);
                (ui.real(20.0, y + 4.0, w, 34.0), Place::Above, false)
            }
            UnderPrompt => {
                ui.text(label, 20.0, y + 22.0, b.min(20.0), mix(page, grey, 0.6), At::Start);
                ui.rect(20.0, y + 38.0, w, 1.0, 0.0, rule);
                (ui.real(20.0, y + 2.0, w, 36.0), Place::Inside, false)
            }
        }
    }

    fn page(s: Style, kind: Kind) -> (Ui, Rect, Place, bool) {
        let mut ui = Ui::new(s);
        ui.clock();
        let ink = ui.ink();
        ui.text(say(&s, "New address", "عنوان جديد"), 20.0, 74.0, 20.0, ink, At::Start);
        // another field of the same kind above it
        let top = if s.phone == WIDE { 130.0 } else { 150.0 };
        put(&mut ui, kind, top, say(&s, NAME.0, NAME.1), say(&s, "Anna", "آنا"));
        let (r, place, full) = put(&mut ui, kind, top + 120.0, say(&s, CITY.0, CITY.1), say(&s, ROME.0, ROME.1));
        ui.done();
        (ui, r, place, full)
    }

    #[test]
    fn every_arrangement_in_every_style() {
        let mut all = styles();
        all.extend([28.0, 40.0].iter().flat_map(|b| [false, true].map(|right| Style { body: *b, right, ..PLAIN })));
        let cases: Vec<_> = all.into_iter().flat_map(|s| KINDS.map(|k| (s, k))).collect();
        each(cases, |(s, kind)| {
            let (ui, r, place, full) = page(*s, *kind);
            let f = match field_for(&ui.planes(), &ui.lines, say(s, CITY.0, CITY.1)) {
                FieldFor::One(f) => f,
                f => panic!("{f:?}"),
            };
            assert!(r.grow(4.0 * ui.k).contains(f.bounds.center()) && f.bounds.iou(&r) > if matches!(kind, Row | RowFull) { 0.3 } else { 0.55 }, "{f:?} {r:?}");
            assert_eq!((f.place, f.parts, f.covered), (place, 1, false), "{f:?}");
            assert_eq!(f.text.as_deref(), full.then(|| say(s, ROME.0, ROME.1)), "{f:?}");
        });
    }

    fn ask(s: Style, label: &str, draw: impl FnOnce(&mut Ui)) -> FieldFor {
        let mut ui = Ui::new(s);
        draw(&mut ui);
        ui.done();
        field_for(&ui.planes(), &ui.lines, label)
    }

    #[test]
    fn two_that_fit_are_both_named() {
        let f = ask(PLAIN, "Name", |ui| {
            put(ui, Above, 200.0, "Name", "");
            put(ui, Above, 320.0, "Name", "");
        });
        assert!(matches!(f, FieldFor::Several(ref v) if v.len() == 2), "{f:?}");
        // a title of the same name has no field
        let f = ask(PLAIN, "Name", |ui| {
            ui.text("Name", ui.w / 2.0, 74.0, 17.0, BLACK, At::Mid);
            put(ui, Above, 260.0, "Name", "");
        });
        assert!(matches!(f, FieldFor::One(_)), "{f:?}");
    }

    #[test]
    fn what_is_no_field() {
        for s in [PLAIN, Style { dark: true, ..PLAIN }, Style { phone: SMALL, ..PLAIN }] {
            let none: [(&str, fn(&mut Ui)); 8] = [
                ("a blue button", |ui| {
                    ui.rect(20.0, 300.0, ui.w - 40.0, 50.0, 12.0, BLUE);
                    ui.text("City", ui.w / 2.0, 325.0, 17.0, WHITE, At::Mid);
                }),
                ("a grey button", |ui| {
                    let (c, f) = (ui.card(), ui.faint());
                    ui.rect(20.0, 300.0, ui.w - 40.0, 50.0, 12.0, c);
                    ui.text("City", ui.w / 2.0, 325.0, 17.0, f, At::Mid);
                }),
                ("a row that opens a page", |ui| {
                    let (y, ink, g) = (ui.rows(300.0, 1)[0], ui.ink(), ui.faint());
                    ui.text("City", 32.0, y, 17.0, ink, At::Start);
                    let x = ui.w - 38.0;
                    ui.stroke((x, y - 5.0), (x + 5.0, y), 2.0, g);
                    ui.stroke((x + 5.0, y), (x, y + 5.0), 2.0, g);
                }),
                ("a row with a switch", |ui| {
                    let (y, ink) = (ui.rows(300.0, 1)[0], ui.ink());
                    ui.text("City", 32.0, y, 17.0, ink, At::Start);
                    let x = ui.w - 83.0;
                    ui.rect(x, y - 15.5, 51.0, 31.0, 15.5, GREEN);
                    ui.rect(x + 22.0, y - 13.5, 27.0, 27.0, 13.5, WHITE);
                }),
                ("text alone", |ui| {
                    let ink = ui.ink();
                    ui.text("City", 20.0, 300.0, 17.0, ink, At::Start);
                }),
                ("help under a field", |ui| {
                    let g = ui.grey();
                    put(ui, Prompt, 300.0, "Name", "");
                    ui.text("City", 34.0, 356.0, 13.0, g, At::Start);
                }),
                ("lines of a list", |ui| {
                    let (ink, r) = (ui.ink(), ui.rule());
                    for i in 0..6 {
                        ui.text(["Paris", "City", "Bonn", "Oslo", "Bern", "Riga"][i], 20.0, 200.0 + 50.0 * i as f32, 17.0, ink, At::Start);
                        ui.rect(20.0, 225.0 + 50.0 * i as f32, ui.w - 20.0, 0.5, 0.0, r);
                    }
                }),
                ("a field further down", |ui| {
                    let ink = ui.ink();
                    ui.text("City", 22.0, 200.0, 17.0, ink, At::Start);
                    ui.text("Where do you live now?", 22.0, 226.0, 13.0, ink, At::Start);
                    let (r, c) = (ui.rule(), ui.card());
                    ui.frame(20.0, 300.0, ui.w - 40.0, 44.0, 8.0, 1.0, r, c);
                }),
            ];
            each(none.map(|n| n.0), |name| {
                let draw = none.iter().find(|n| n.0 == *name).unwrap().1;
                let f = ask(s, "City", draw);
                assert!(matches!(f, FieldFor::None(_)), "{s:?} {f:?}");
            });
        }
    }

    #[test]
    fn a_label_read_together_with_its_value() {
        let f = ask(PLAIN, "City", |ui| {
            ui.rect(16.0, 300.0, ui.w - 32.0, 44.0, 10.0, WHITE);
            let a = ui.text("City", 32.0, 322.0, 17.0, BLACK, At::Start);
            let g = ui.grey();
            ui.text("Rome", a.right() / ui.k + 5.0, 322.0, 17.0, g, At::Start);
            let (v, l) = (ui.lines.pop().unwrap(), ui.lines.pop().unwrap());
            let words = l.words.into_iter().chain(v.words).collect();
            ui.lines.push(TextLine { text: "City Rome".into(), bounds: l.bounds.union(&v.bounds), confidence: 0.9, words });
        });
        assert!(matches!(f, FieldFor::One(ref f) if f.text.as_deref() == Some("Rome") && f.sure < 0.6), "{f:?}");
        // "City name" is another label
        let f = ask(PLAIN, "City", |ui| { put(ui, Row, 300.0, "City name", ""); });
        assert_eq!(f, FieldFor::None("this label isn't on the screen"));
    }

    #[test]
    fn boxes_for_one_character_each() {
        for right in [false, true] {
            let s = Style { right, ..PLAIN };
            let f = ask(s, "Code", |ui| {
                ui.text("Code", ui.w / 2.0, 200.0, 17.0, BLACK, At::Mid);
                for i in 0..6 {
                    ui.frame(30.0 + 56.0 * i as f32, 222.0, 46.0, 54.0, 8.0, 1.0, [198, 198, 200], WHITE);
                }
            });
            let FieldFor::One(f) = f else { panic!("{f:?}") };
            assert_eq!(f.parts, 6);
            assert!(f.bounds.x < 40.0 * 3.0 && f.bounds.w < 50.0 * 3.0, "{f:?}");
        }
    }

    #[test]
    fn with_what_windows_reads() {
        let cases: Vec<_> = english().into_iter().flat_map(|s| KINDS.map(|k| (s, k))).collect();
        each(cases, |(s, kind)| {
            let (ui, r, place, _) = page(*s, *kind);
            let Some(lines) = read(&ui) else { return };
            // a label that isn't read can't be found, but a wrong field may never come out
            match field_for(&ui.planes(), &lines, CITY.0) {
                FieldFor::One(f) => assert!(r.grow(4.0 * ui.k).contains(f.bounds.center()) && f.place == place, "{f:?} {r:?}"),
                f => assert!(!lines.iter().any(|l| l.text == CITY.0), "{f:?} {:?}", lines.iter().map(|l| &l.text).collect::<Vec<_>>()),
            }
        });
    }

    #[test]
    fn by_a_point() {
        let cases: Vec<_> = styles().into_iter().flat_map(|s| KINDS.map(|k| (s, k))).collect();
        each(cases, |(s, kind)| {
            let (ui, r, _, full) = page(*s, *kind);
            let f = field_at(&ui.planes(), &ui.lines, r.center());
            if matches!(kind, Row | RowFull) {
                // nothing tells it from a row that only shows something
                assert!(f.as_ref().is_none_or(|f| f.sure <= 0.6), "{f:?}");
                return;
            }
            let f = f.expect("a field");
            assert!(f.bounds.iou(&r) > 0.55 && f.bounds.contains(r.center()), "{f:?} {r:?}");
            let want = match kind {
                Prompt | PromptOutlined | UnderPrompt => Some(say(s, CITY.0, CITY.1)),
                _ => full.then(|| say(s, ROME.0, ROME.1)),
            };
            assert_eq!((f.text.as_deref(), f.faint), (want, matches!(kind, Prompt | PromptOutlined | UnderPrompt)), "{f:?}");
        });
        let mut ui = Ui::new(PLAIN);
        for (y, t) in ui.rows(150.0, 3).into_iter().zip(["General", "Wi-Fi", "Camera"]) {
            ui.text(t, 32.0, y, 17.0, BLACK, At::Start);
        }
        ui.rect(20.0, 330.0, 200.0, 48.0, 12.0, BLUE);
        ui.text("Continue", 120.0, 354.0, 17.0, WHITE, At::Mid);
        ui.done();
        for at in [(200.0, 172.0), (120.0, 354.0), (300.0, 450.0), (-5.0, 9.0), (f32::NAN, 3.0)] {
            assert_eq!(field_at(&ui.planes(), &ui.lines, (at.0 * ui.k, at.1 * ui.k)), None, "{at:?}");
        }
    }

    #[test]
    fn marked_text() {
        let blue = [0, 122, 255];
        each(styles(), |s| {
            let draw = |mark: Option<(f32, f32)>, more: &dyn Fn(&mut Ui)| {
                let mut ui = Ui::new(s.low());
                let (card, ink) = (ui.card(), ui.ink());
                ui.rect(20.0, 100.0, ui.w - 40.0, 44.0, 8.0, card);
                if let Some((x, w)) = mark {
                    ui.rect(x, 110.0, w, 24.0, 0.0, mix(card, blue, 0.22));
                }
                ui.text(say(s, "Rome", "روما"), 34.0, 122.0, 17.0, ink, At::Start);
                more(&mut ui);
                let r = ui.real(20.0, 100.0, ui.w - 40.0, 44.0);
                ui.done();
                (ui, r)
            };
            let (a, r) = draw(None, &|_| {});
            let (b, _) = draw(Some((33.0, 48.0)), &|_| {});
            let m = marked(&a.planes(), &b.planes(), &r).expect("a mark");
            assert!(m.iou(&b.real(33.0, 110.0, 48.0, 24.0)) > 0.8 && r.contains((m.x, m.y)) && r.contains((m.right(), m.bottom())), "{m:?}");
            // one narrow letter
            assert!(marked(&a.planes(), &draw(Some((33.0, 5.0)), &|_| {}).0.planes(), &r).is_some());
            // elsewhere, too
            let (c, _) = draw(Some((33.0, 48.0)), &|ui| {
                let p = ui.page();
                ui.rect(20.0, 180.0, 200.0, 30.0, 0.0, mix(p, blue, 0.22));
            });
            let m = marked(&a.planes(), &c.planes(), &r).expect("two marks");
            assert!(m.bottom() > r.bottom(), "{m:?}");
            // a caret, a frame, a blue button, a grey menu, new text
            let (d, _) = draw(None, &|ui| {
                let (card, ink) = (ui.card(), ui.ink());
                ui.frame(20.0, 100.0, ui.w - 40.0, 44.0, 8.0, 2.0, BLUE, card);
                ui.rect(34.0, 111.0, 2.0, 22.0, 0.0, BLUE);
                ui.rect(20.0, 180.0, 100.0, 40.0, 10.0, BLUE);
                ui.rect(140.0, 180.0, 150.0, 40.0, 10.0, [120, 120, 124]);
                ui.unread("Paste", 200.0, 200.0, 15.0, ink, At::Mid);
            });
            assert_eq!(marked(&a.planes(), &d.planes(), &r), None);
            assert_eq!(marked(&a.planes(), &a.planes(), &r), None);
        });
    }

    /// The label floats up, or the field fills itself, at the very moment of the focus. With a caret it may be missed;
    /// without one, none may be reported.
    #[test]
    fn the_caret_among_other_changes() {
        let words = [("Illinois", "الاسم"), ("l1 | I", "ا ل ا"), ("Email", "البريد"), ("I", "ا"), ("City", "المدينة")];
        let mut seen = 0;
        let mut cases = Vec::new();
        for (i, s) in styles().into_iter().enumerate() {
            for body in [17.0, 28.0, 40.0] {
                cases.extend(words.iter().enumerate().filter(|(j, _)| (i + j) % 2 == 0).map(|(_, w)| (Style { body, ..s.low() }, if s.right { w.1 } else { w.0 })));
            }
        }
        let mut n = 0;
        each(cases, |(s, word)| {
            #[derive(Clone, Copy)]
            struct Now {
                up: bool,
                colour: Option<Rgb>,
                filled: bool,
                caret: bool,
            }
            let draw = |now: Now| {
                let mut ui = Ui::new(*s);
                let (card, faint, ink) = (ui.card(), ui.faint(), ui.ink());
                ui.frame(20.0, 90.0, ui.w - 40.0, 76.0, 8.0, if now.up { 2.0 } else { 1.0 }, if now.up { BLUE } else { faint }, card);
                if now.up {
                    ui.unread(word, 34.0, 90.0 + 6.0 + s.body * 0.5, s.body * 0.75, now.colour.unwrap_or(faint), At::Start);
                } else {
                    ui.unread(word, 34.0, 128.0, s.body, faint, At::Start);
                }
                if now.filled {
                    ui.unread(word, 34.0, 138.0, s.body, ink, At::Start);
                }
                if now.caret {
                    let high = (s.body * 1.2).min(40.0);
                    ui.rect(32.0, 140.0 - high / 2.0, 2.0, high, 0.0, BLUE);
                }
                let r = ui.real(20.0, 90.0, ui.w - 40.0, 76.0);
                ui.done();
                (ui, r)
            };
            let still = Now { up: false, colour: None, filled: false, caret: false };
            let (a, r) = draw(still);
            for colour in [None, Some(BLUE)] {
                for filled in [false, true] {
                    // a one-letter label that turns blue looks just like a caret, and no field has one
                    let alone = word.chars().count() == 1;
                    let up = Now { up: true, colour, filled, caret: false };
                    let found = caret(&a.planes(), &draw(up).0.planes(), &r);
                    assert!(found.is_none() || alone && colour.is_some(), "{word:?} coloured {} filled {filled}: {found:?}", colour.is_some());
                    if !filled {
                        n += 1;
                        seen += caret(&a.planes(), &draw(Now { caret: true, ..up }).0.planes(), &r).is_some() as usize;
                    }
                }
            }
            // text that comes into the field, nothing else
            assert_eq!(caret(&a.planes(), &draw(Now { filled: true, ..still }).0.planes(), &r).filter(|_| word.chars().count() > 1), None);
        });
        assert!(seen as f32 > 0.6 * n as f32, "only {seen} of {n} carets seen");
    }

    fn keys_on(ui: &mut Ui) -> f32 {
        let (w, h) = (ui.w, ui.h);
        let high = if h < 500.0 { 32.0 } else { 42.0 };
        let step = high + 12.0;
        let top = h - 4.0 * step - 50.0;
        let (panel, key) = if ui.s.dark { ([43, 43, 45], [107, 107, 110]) } else { ([209, 211, 217], WHITE) };
        ui.rect(0.0, top, w, h - top, 0.0, panel);
        let kw = (w - 6.0) / 10.0;
        let ink = ui.ink();
        for (r, s) in ["QWERTYUIOP", "ASDFGHJKL", "ZXCVBNM"].iter().enumerate() {
            let x0 = (w - kw * s.len() as f32) / 2.0;
            for (i, c) in s.chars().enumerate() {
                let (x, y) = (x0 + kw * i as f32, top + 45.0 + step * r as f32);
                ui.rect(x + 3.0, y, kw - 6.0, high, 5.0, key);
                ui.unread(&c.to_string(), x + kw / 2.0, y + high / 2.0, 22.0, ink, At::Mid);
            }
        }
        let y = top + 45.0 + 3.0 * step;
        for (x, kw) in [(3.0, 88.0), (97.0, w - 194.0), (w - 91.0, 88.0)] {
            ui.rect(x, y, kw, high.min(h - y - 2.0), 5.0, key);
        }
        top
    }

    #[test]
    fn a_field_under_the_keyboard() {
        for s in styles() {
            let mut ui = Ui::new(s);
            let (up, down) = (90.0, ui.h - 150.0);
            put(&mut ui, Prompt, up, say(&s, NAME.0, NAME.1), "");
            assert_eq!(keyboard(&ui.done().planes()), None, "{s:?}");
            put(&mut ui, Prompt, down, say(&s, CITY.0, CITY.1), "");
            let top = keys_on(&mut ui);
            // half of the first row hidden: the label is still read
            ui.done();
            let k = keyboard(&ui.planes()).unwrap_or_else(|| panic!("{s:?}"));
            assert!((k.y / ui.k - top).abs() < 12.0, "{s:?} {k:?} {top}");
            let FieldFor::One(f) = field_for(&ui.planes(), &ui.lines, say(&s, NAME.0, NAME.1)) else { panic!("{s:?}") };
            assert!(!f.covered);
        }
        let mut ui = Ui::new(PLAIN);
        let top = ui.h - 4.0 * 54.0 - 50.0;
        put(&mut ui, Prompt, top - 22.0, "City", "");
        keys_on(&mut ui);
        ui.text("City", 34.0, top - 8.0, 17.0, [190, 190, 195], At::Start);
        ui.done();
        // its lower half is gone, so it is no box any more, or a covered one; never a free one
        let f = field_for(&ui.planes(), &ui.lines, "City");
        assert!(!matches!(f, FieldFor::One(ref f) if !f.covered), "{f:?}");
    }

    #[test]
    fn the_caret() {
        for s in styles() {
            for (at, wide, tall) in [(34.0, 2.0, 20.0), (60.0, 3.0, 24.0), (34.0, 2.0, 48.0)] {
                let draw = |c: bool, focus: bool, letter: bool| {
                    let mut ui = Ui::new(s);
                    let edge = if focus { BLUE } else { ui.rule() };
                    let (card, ink) = (ui.card(), ui.ink());
                    ui.frame(20.0, 120.0, ui.w - 40.0, 60.0, 8.0, if focus { 2.0 } else { 1.0 }, edge, card);
                    if letter {
                        ui.unread("Rome", 80.0, 150.0, 17.0, ink, At::Start);
                    }
                    if c {
                        ui.rect(at, 150.0 - tall / 2.0, wide, tall, 0.0, BLUE);
                    }
                    let r = ui.real(20.0, 120.0, ui.w - 40.0, 60.0);
                    let c = ui.real(at, 150.0 - tall / 2.0, wide, tall);
                    ui.done();
                    (ui, r, c)
                };
                let (a, r, want) = draw(false, false, false);
                let c = caret(&a.planes(), &draw(true, true, false).0.planes(), &r).unwrap_or_else(|| panic!("{s:?} {tall}"));
                assert!(c.iou(&want) > 0.6, "{c:?} {want:?}");
                // the frame alone, or text alone, or nothing, isn't one
                assert_eq!(caret(&a.planes(), &draw(false, true, false).0.planes(), &r), None);
                assert_eq!(caret(&a.planes(), &draw(false, false, true).0.planes(), &r), None);
                assert_eq!(caret(&a.planes(), &a.planes(), &r), None);
                // our own pointer over the field
                let mut disc = draw(false, false, false).0;
                disc.glass(100.0, 140.0, 19.0, 19.0, 9.5, [128, 128, 128], 0.55);
                assert_eq!(caret(&a.planes(), &disc.done().planes(), &r), None);
            }
        }
    }
}
