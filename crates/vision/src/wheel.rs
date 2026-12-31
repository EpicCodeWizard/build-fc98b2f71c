//! Pickers: columns of values on a cylinder, the middle one being chosen. The geometry comes from the picture alone;
//! texts are only laid over it, since the text reader never sees a single 0.

use crate::look::{Look, CELL};
use crate::{point_scale, right_to_left, Planes, Rect, TextLine, Unclear, Word};

#[derive(Clone, Debug, PartialEq)]
pub struct WheelRow {
    /// Rows below the middle; negative above.
    pub by: i32,
    pub bounds: Rect,
    /// As read. Outer rows are flattened and faint: hints, not proof.
    pub text: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Wheel {
    pub bounds: Rect,
    /// From top to bottom, the middle one included.
    pub rows: Vec<WheelRow>,
    /// The chosen value: as read, or as it follows from the numbers around it. None when it can't be known.
    pub value: Option<String>,
    pub number: Option<i64>,
    /// From one row to the next, for numbers.
    pub step: Option<i64>,
    /// Some(true): the first value was seen to follow the last. Some(false): an end shows. None: neither.
    pub endless: Option<bool>,
    /// 0 to 1, for `value`: above 0.9 the text and the numbers around it agree, below 0.7 more is written there than was read.
    pub sure: f32,
    pub why: &'static str,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Picker {
    /// The strip behind the chosen row.
    pub band: Rect,
    /// How far a finger moves the wheel by one row, in pixels.
    pub travel: f32,
    pub wheels: Vec<Wheel>,
    /// The one that was pointed at.
    pub at: usize,
    /// How far the drum turns for one row, in radians; near 0 for a flat copy. Row `n` stands `travel / turn * sin(turn * n)`
    /// from the middle.
    pub turn: f32,
}

/// Rows stand at `radius * sin(turn * by)` from the middle; `turn` is near 0 for a flat copy.
#[derive(Clone, Copy, Debug)]
struct Drum {
    mid: f32,
    turn: f32,
    travel: f32,
}

impl Drum {
    fn place(&self, by: i32) -> f32 {
        let a = self.turn * by as f32;
        self.mid + if self.turn < 0.01 { self.travel * by as f32 } else { self.travel / self.turn * a.min(1.5).max(-1.5).sin() }
    }
}

struct Ink<'a> {
    look: &'a Look,
    mask: Vec<u8>,
    /// How far each cell differs from its row's ground.
    diff: Vec<u8>,
    x0: usize,
    y0: usize,
    w: usize,
    h: usize,
}

/// The picker around `at`, any point on one of its wheels, or beside one if no other is as near.
pub fn picker(p: &Planes, lines: &[TextLine], at: (f32, f32)) -> Result<Picker, Unclear> {
    picker_again(p, lines, at, &|v| vec![None; v.len()])
}

/// The same, with a second read for rows that `lines` has nothing of, such as single digits: `again` gives the text in each
/// of the places it is given. A number read that way counts only if two rows beside it follow from it, a word never.
pub fn picker_again(p: &Planes, lines: &[TextLine], at: (f32, f32), again: &dyn Fn(&[Rect]) -> Vec<Option<String>>) -> Result<Picker, Unclear> {
    const NONE: &str = "no wheel here";
    let look = Look::new(p).ok_or("no picture")?;
    let at = (at.0 / CELL, at.1 / CELL);
    if !look.has(at.0, at.1) {
        return Err("outside the picture".into());
    }
    let mut bands = bands(&look, at);
    // the nearest first
    bands.sort_by(|a, b| (a.center().1 - at.1).abs().total_cmp(&(b.center().1 - at.1).abs()));
    let k = point_scale(p.width, p.height);
    for band in bands {
        if let Some((wheels, drum)) = Ink::new(&look, &band).and_then(|i| i.wheels(&band, lines, again)) {
            let near = |i: usize| (wheels[i].bounds.x - at.0 * CELL).max(at.0 * CELL - wheels[i].bounds.right()).max(0.0);
            let mut v: Vec<usize> = (0..wheels.len()).collect();
            v.sort_by(|a, b| near(*a).total_cmp(&near(*b)));
            let i = *v.first().ok_or(NONE)?;
            if near(i) > 20.0 * k {
                return Err("no column at this place".into());
            }
            // the stroke goes through the middle of the wheel, so it has to be the right one
            if let Some(o) = v.get(1).filter(|o| near(**o) - near(i) <= Unclear::SAME * k) {
                return Err(Unclear::Two(wheels[i].bounds, wheels[*o].bounds));
            }
            // above or below the band only its own rows belong to it
            let edge = 0.5 * band.h + 3.0 * look.k;
            let away = at.1 - band.center().1;
            if away.abs() > edge && look.border(band.x, band.right(), at.1, band.center().1 + edge * away.signum()) {
                return Err("a line lies between this place and the nearest wheel".into());
            }
            return Ok(Picker { band: band.scaled(CELL), travel: drum.travel * CELL, wheels, at: i, turn: drum.turn });
        }
    }
    Err(NONE.into())
}

/// Strips between two level edges, or two thin lines, that run past `at.0`.
fn bands(look: &Look, at: (f32, f32)) -> Vec<Rect> {
    let k = look.k;
    let (x, w) = (at.0 as usize, look.w);
    let mut edges: Vec<(f32, i32, usize, usize)> = Vec::new();
    let from = (at.1 - 130.0 * k).max(1.0) as usize;
    let to = ((at.1 + 130.0 * k) as usize).min(look.h.saturating_sub(2));
    for y in from..to {
        let step = |x: usize| look.at(x as f32, y as f32)[0] as i32 - look.at(x as f32, y as f32 - 1.0)[0] as i32;
        // the row's own step, wherever there is one near the column
        let near = (x.saturating_sub(4)..(x + 5).min(w)).map(step).max_by_key(|s| s.abs()).unwrap_or(0);
        if near.abs() < 4 {
            continue;
        }
        let sign = near.signum();
        let like = |x: usize| step(x) * sign >= 3;
        let grow = |range: &mut dyn Iterator<Item = usize>| {
            let (mut last, mut miss) = (x, 0);
            for i in range {
                if like(i) {
                    (last, miss) = (i, 0);
                } else {
                    miss += 1;
                    if miss > 3 {
                        break;
                    }
                }
            }
            last
        };
        let (a, b) = (grow(&mut (0..x).rev()), grow(&mut (x..w)));
        if (b - a) as f32 > 60.0 * k {
            edges.push((y as f32, sign, a, b));
        }
    }
    let mut v: Vec<Rect> = Vec::new();
    for (i, a) in edges.iter().enumerate() {
        for b in &edges[i + 1..] {
            let h = b.0 - a.0;
            let same = (a.2.abs_diff(b.2)).max(a.3.abs_diff(b.3)) as f32 <= 14.0 * k;
            if same && (22.0 * k..84.0 * k).contains(&h) {
                let r = Rect::new(a.2.min(b.2) as f32, a.0, (a.3.max(b.3) - a.2.min(b.2)) as f32, h);
                if !v.iter().any(|o: &Rect| o.iou(&r) > 0.93) {
                    v.push(r);
                }
            }
        }
    }
    v
}

impl Ink<'_> {
    fn new<'a>(look: &'a Look, band: &Rect) -> Option<Ink<'a>> {
        let mid = band.center().1;
        let reach = 3.5 * band.h;
        let area = Rect::new(band.x, mid - reach, band.w, 2.0 * reach);
        let (x0, y0, w, h) = look.cells(&area)?;
        let (mut mask, mut diff) = (vec![0u8; w * h], vec![0u8; w * h]);
        for y in 0..h {
            let mut row: Vec<u8> = (0..w).map(|x| look.at((x0 + x) as f32, (y0 + y) as f32)[0]).collect();
            let own = row.clone();
            let Some(ground) = crate::look::median(&mut row) else { continue };
            for (x, v) in own.iter().enumerate() {
                let d = v.abs_diff(ground);
                diff[y * w + x] = d;
                mask[y * w + x] = (d > 14) as u8;
            }
        }
        Some(Ink { look, mask, diff, x0, y0, w, h })
    }

    fn any(&self, x: std::ops::Range<usize>, y: usize) -> bool {
        self.mask[y * self.w..][..self.w][x].iter().any(|v| *v > 0)
    }

    /// Stretches of `n` places where `on`, across gaps of up to `gap`.
    fn stretches(n: usize, gap: usize, on: impl Fn(usize) -> bool) -> Vec<(usize, usize)> {
        let mut v: Vec<(usize, usize)> = Vec::new();
        for i in (0..n).filter(|i| on(*i)) {
            match v.last_mut() {
                Some(l) if i - l.1 <= gap => l.1 = i + 1,
                _ => v.push((i, i + 1)),
            }
        }
        v
    }

    fn wheels(&self, band: &Rect, lines: &[TextLine], again: &dyn Fn(&[Rect]) -> Vec<Option<String>>) -> Option<(Vec<Wheel>, Drum)> {
        let k = self.look.k;
        let mid = band.center().1 - self.y0 as f32;
        // columns are told by the rows off the middle, where no units stand
        let off = |y: usize| (0.62 * band.h..2.3 * band.h).contains(&(y as f32 + 0.5 - mid).abs());
        let rows: Vec<usize> = (0..self.h).filter(|y| off(*y)).collect();
        let columns = Self::stretches(self.w, (9.0 * k) as usize, |x| rows.iter().any(|y| self.mask[y * self.w + x] > 0));
        let spots: Vec<Vec<(f32, f32)>> = columns.iter().map(|c| self.spots(c, mid, band.h)).collect();
        // the column with the most even rows gives the geometry: digits, where there are some, as letters hang down
        let most = spots.iter().map(Vec::len).max()?;
        if most < 3 {
            return None;
        }
        let (_, drum) = spots.iter().filter(|s| s.len() + 1 >= most && s.len() >= 3).filter_map(|s| fit(s, mid, band.h)).min_by(|a, b| a.0.total_cmp(&b.0))?;
        let words: Vec<&Word> = lines.iter().flat_map(|l| &l.words).collect();
        let mut found = Vec::new();
        'columns: for (c, s) in columns.iter().zip(&spots) {
            let mut rows: Vec<(i32, f32, f32)> = Vec::new();
            for (y0, y1) in s {
                let y = (y0 + y1) / 2.0;
                let by = (-4..=4).min_by(|a, b| (drum.place(*a) - y).abs().total_cmp(&(drum.place(*b) - y).abs()))?;
                if (drum.place(by) - y).abs() > 0.36 * band.h || rows.iter().any(|r| r.0 == by) {
                    continue 'columns;
                }
                rows.push((by, *y0, *y1));
            }
            // two rows on one side are a wheel only beside another one
            if rows.len() < 2 || !rows.iter().any(|r| r.0 == 0) || !self.fades(c, &rows, &drum) {
                continue;
            }
            found.push((self.tight(*c, &rows), rows));
        }
        // the outermost are too flat to read
        let gaps: Vec<(usize, i32, Rect)> = (found.iter().enumerate())
            .flat_map(|(i, (c, rows))| rows.iter().filter(|r| r.0.abs() <= 2).map(move |r| (i, *c, r)))
            .filter(|(_, c, r)| self.text(c, r, &words).is_none())
            .map(|(i, c, r)| (i, r.0, self.written(&c, r)))
            .collect();
        let new = if gaps.is_empty() { Vec::new() } else { again(&gaps.iter().map(|g| g.2).collect::<Vec<_>>()) };
        let wheels: Vec<Wheel> = (found.iter().enumerate())
            .map(|(i, (c, rows))| {
                let more: Vec<(i32, String)> = gaps.iter().zip(&new).filter(|(g, _)| g.0 == i).filter_map(|(g, t)| Some((g.1, t.clone()?))).collect();
                let w = self.read(c, rows, &drum, &words, &more, band.h);
                if self.bridged(c, rows, band.h) { unknown(w) } else { w }
            })
            .collect();
        (!wheels.is_empty()).then_some((wheels, drum))
    }

    /// As wide as what is written in its rows. AssistiveTouch's button beside them counts as ink, too, and makes the column wider.
    fn tight(&self, c: (usize, usize), rows: &[(i32, f32, f32)]) -> (usize, usize) {
        let ink = |x: &usize| rows.iter().any(|r| (r.1 as usize..r.2 as usize).any(|y| self.mask[y * self.w + *x] > 0));
        match ((c.0..c.1).find(&ink), (c.0..c.1).rev().find(&ink)) {
            (Some(a), Some(b)) => (a, b + 1),
            _ => c,
        }
    }

    /// Two columns that something between them joins, such as AssistiveTouch's button: in some row they stand further apart than words
    /// do. Read as one they tell "9 41".
    fn bridged(&self, c: &(usize, usize), rows: &[(i32, f32, f32)], high: f32) -> bool {
        rows.iter().any(|r| Self::stretches(c.1 - c.0, (0.6 * high) as usize, |x| (r.1 as usize..r.2 as usize).any(|y| self.mask[y * self.w + c.0 + x] > 0)).len() > 1)
    }

    /// Upper and lower end of what is written in a column, from the middle outwards as far as it goes on like a wheel.
    fn spots(&self, c: &(usize, usize), mid: f32, high: f32) -> Vec<(f32, f32)> {
        let all: Vec<(f32, f32)> = Self::stretches(self.h, (3.5 * self.look.k) as usize, |y| self.any(c.0..c.1, y)).into_iter().map(|(a, b)| (a as f32, b as f32)).filter(|(a, b)| b - a > 3.0 * self.look.k).collect();
        let y = |s: &(f32, f32)| (s.0 + s.1) / 2.0;
        let Some(m) = all.iter().position(|s| (y(s) - mid).abs() < 0.3 * high) else { return Vec::new() };
        let mut v = vec![all[m]];
        for side in [-1i32, 1] {
            let (mut last, mut gap) = (mid, 1.35 * high);
            let mut i = m as i32 + side;
            while i >= 0 && (i as usize) < all.len() {
                let s = all[i as usize];
                let d = (y(&s) - last).abs();
                if d > 1.12 * gap || d < 0.35 * high || (y(&s) - mid).abs() > 3.3 * high {
                    break;
                }
                v.push(s);
                (last, gap) = (y(&s), d.max(0.5 * high));
                i += side;
            }
        }
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
        v
    }

    fn strength(&self, c: &(usize, usize), r: &(i32, f32, f32)) -> f32 {
        let mut v: Vec<u8> = (r.1 as usize..r.2 as usize).flat_map(|y| self.diff[y * self.w + c.0..y * self.w + c.1].iter().copied()).filter(|d| *d > 14).collect();
        let i = v.len() * 9 / 10;
        if v.is_empty() { 0.0 } else { *v.select_nth_unstable(i).1 as f32 }
    }

    /// Curved, or at least fainter off the middle: a list with one marked row is neither.
    fn fades(&self, c: &(usize, usize), rows: &[(i32, f32, f32)], drum: &Drum) -> bool {
        let at = |by: i32| rows.iter().find(|r| r.0 == by).map(|r| self.strength(c, r));
        let Some(mid) = at(0) else { return false };
        drum.turn > 0.12 || [at(-1), at(1)].iter().flatten().all(|s| *s < 0.92 * mid)
    }

    fn place(&self, c: &(usize, usize), r: &(i32, f32, f32)) -> Rect {
        Rect::new((self.x0 + c.0) as f32, self.y0 as f32 + r.1, (c.1 - c.0) as f32, r.2 - r.1).scaled(CELL)
    }

    /// All that is written in a row of a column. In the middle it can be wider than the rest.
    fn written(&self, c: &(usize, usize), r: &(i32, f32, f32)) -> Rect {
        let v = Self::stretches(self.w, (9.0 * self.look.k) as usize, |x| (r.1 as usize..r.2 as usize).any(|y| self.mask[y * self.w + x] > 0));
        let own = v.iter().filter(|s| s.0 < c.1 && s.1 > c.0).copied().reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))).unwrap_or(*c);
        self.place(&own, r)
    }

    /// Something is written in this row that no word covers. The reader drops a lone digit: "Tangerine" for "Tangerine 5".
    fn unread(&self, c: &(usize, usize), r: &(i32, f32, f32), read: &[Rect]) -> bool {
        let all = self.written(c, r);
        let high = read.iter().map(|w| w.h).fold(0.0, f32::max);
        let (top, low) = read.iter().fold((f32::MAX, 0.0f32), |(a, b), w| (a.min(w.y), b.max(w.bottom())));
        if top - all.y > 0.4 * high || all.bottom() - low > 0.4 * high {
            return true;
        }
        let near = 0.15 * high;
        let bare = |x: usize| {
            let at = (self.x0 + x) as f32 * CELL;
            (r.1 as usize..r.2 as usize).any(|y| self.mask[y * self.w + x] > 0) && !read.iter().any(|w| (w.x - near..w.right() + near).contains(&at))
        };
        let from = (all.x / CELL) as usize - self.x0;
        let n = (all.w / CELL) as usize;
        Self::stretches(n, 1, |i| from + i < self.w && bare(from + i)).iter().any(|s| (s.1 - s.0) as f32 * CELL > 0.2 * high)
    }

    /// What was read of a row, and where that stands.
    fn text(&self, c: &(usize, usize), r: &(i32, f32, f32), words: &[&Word]) -> Option<(String, Vec<Rect>)> {
        self.text_in(self.place(c, r), words)
    }

    fn text_in(&self, r: Rect, words: &[&Word]) -> Option<(String, Vec<Rect>)> {
        let zone = r.grow(3.0 * self.look.k * CELL);
        let mut own: Vec<&&Word> = words.iter().filter(|w| zone.contains(w.bounds.center()) && w.bounds.right() < zone.right() + r.w * 0.3 && w.bounds.x > zone.x - r.w * 0.3).collect();
        own.sort_by(|a, b| a.bounds.x.total_cmp(&b.bounds.x));
        if right_to_left(own.iter().map(|w| w.text.as_str())) == Some(true) {
            own.reverse();
        }
        let text = own.iter().map(|w| w.text.trim()).collect::<Vec<_>>().join(" ");
        let at = own.iter().map(|w| w.bounds).collect();
        (!text.is_empty()).then_some((text, at))
    }

    fn read(&self, c: &(usize, usize), rows: &[(i32, f32, f32)], drum: &Drum, words: &[&Word], more: &[(i32, String)], high: f32) -> Wheel {
        let mut v: Vec<WheelRow> = Vec::new();
        for r in rows {
            // read again: only numbers count, and in the middle not before the rows beside it bear it out
            let again = || more.iter().find(|m| m.0 == r.0 && r.0 != 0 && number(&m.1).is_some()).map(|m| m.1.clone());
            v.push(WheelRow { by: r.0, bounds: self.place(c, r), text: self.text(c, r, words).map(|t| t.0).or_else(again) });
        }
        v.sort_by_key(|r| r.by);
        let near: Vec<(i32, Number)> = v.iter().filter(|r| r.by != 0).filter_map(|r| Some((r.by, number(r.text.as_deref()?)?))).collect();
        let follows = follows(&near);
        // the width of what stands in the middle has to suit as many digits
        let wide = |by: i32| {
            let r = rows.iter().find(|r| r.0 == by)?;
            // it may be wider than the rest of the column
            let v = Self::stretches(self.w, (5.0 * self.look.k) as usize, |x| (r.1 as usize..r.2 as usize).any(|y| self.mask[y * self.w + x] > 0));
            v.iter().filter(|s| s.0 < c.1 && s.1 > c.0).map(|s| (s.1 - s.0) as f32).reduce(f32::max)
        };
        let mut digit: Vec<f32> = near.iter().filter(|n| n.0.abs() == 1).filter_map(|n| Some(wide(n.0)? / n.1.digits as f32)).collect();
        digit.sort_by(f32::total_cmp);
        let pad = near.iter().filter(|n| n.1.zero).map(|n| n.1.digits).max();
        let written = |n: i64| match pad {
            Some(p) => format!("{n:0p$}"),
            None => n.to_string(),
        };
        let suits = |n: i64| match (wide(0), digit.get(digit.len() / 2)) {
            (Some(w), Some(d)) => (w - d * written(n).chars().count() as f32).abs() < 0.75 * d,
            _ => false,
        };
        let mut text = v.iter().find(|r| r.by == 0).and_then(|r| r.text.clone());
        let mut part = false;
        if let Some(m) = rows.iter().find(|r| r.0 == 0) {
            let bare = |t: &Option<(String, Vec<Rect>)>| t.as_ref().is_none_or(|t| self.unread(c, m, &t.1));
            let mut own = self.text(c, m, words);
            // a word can be wider than all those around it; what stands beside a number is its unit
            let number = near.len() >= 2 || !near.is_empty() && text.as_deref().and_then(number).is_some();
            if bare(&own) && !number {
                own = self.text_in(self.written(c, m), words);
                text = own.as_ref().map(|t| t.0.clone());
                if let Some(w) = v.iter_mut().find(|r| r.by == 0) {
                    w.text.clone_from(&text);
                }
            }
            part = own.is_some() && bare(&own);
        }
        let derived = follows.as_ref().and_then(|f| f.value);
        // letters that look like digits, among numbers
        // read again
        let late = more.iter().find(|m| m.0 == 0 && text.is_none()).map(|m| m.1.trim().to_string());
        let borne = late.as_deref().and_then(number).filter(|n| bears_out(&near, n.value)).map(|n| n.value);
        let clean = text.as_deref().map(|t| t.replace(['O', 'o', 'Q'], "0").replace(['l', 'I', '|'], "1")).filter(|t| near.len() >= 2 && t.chars().all(char::is_numeric));
        let shown = clean.or_else(|| text.clone());
        let read = shown.as_deref().and_then(number);
        let (value, n, sure, why) = match (&shown, read.map(|n| n.value), derived) {
            (Some(t), Some(a), Some(b)) if a == b => (Some(t.clone()), Some(a), 0.95, "read, and it follows from its neighbours"),
            (Some(_), Some(_), Some(_)) => (None, None, 0.0, "what is read contradicts the numbers around it"),
            (Some(_), None, Some(_)) => (None, None, 0.0, "a word among numbers"),
            (Some(t), _, None) if !sound(t) => (None, None, 0.0, "what is read is no word, as in a script that Windows can't read"),
            // a unit can stand beside a number
            (Some(t), n, None) if part && !n.is_some_and(|n| bears_out(&near, n)) => (Some(t.clone()), None, 0.5, "more is written there than was read"),
            (Some(t), n, None) => (Some(t.clone()), n, 0.8, "read"),
            (None, _, None) if borne.is_some() => (late.clone(), borne, 0.8, "read again, and two rows beside it follow from it"),
            (None, _, Some(b)) if borne == Some(b) => (late.clone(), borne, 0.95, "read again, and it follows from its neighbours"),
            (None, _, Some(b)) if late.as_deref().and_then(number).is_some_and(|n| n.value != b) => (None, None, 0.0, "what is read contradicts the numbers around it"),
            (None, _, None) if matches!(late.as_deref(), Some("AM" | "PM")) => (late.clone(), None, 0.8, "read again"),
            (None, _, Some(b)) if suits(b) => (Some(written(b)), Some(b), 0.8, "follows from its neighbours"),
            (None, _, Some(_)) => (None, None, 0.0, "not read, and its width doesn't suit the number that should follow"),
            (None, _, None) => (None, None, 0.0, "not read"),
        };
        // an end shows where the next place is empty although it lies in the picture
        let has = |by: i32| rows.iter().any(|r| r.0 == by);
        let empty = |by: i32| {
            let y = drum.place(by);
            !has(by) && y - 0.3 * high >= 0.0 && y + 0.3 * high < self.h as f32 && (0..self.h).filter(|i| (*i as f32 - y).abs() < 0.3 * high).all(|i| !self.any(c.0..c.1, i))
        };
        let wraps = follows.as_ref().is_some_and(|f| f.wraps);
        let endless = if wraps { Some(true) } else if empty(-1) || empty(1) || empty(-2) && has(2) || empty(2) && has(-2) { Some(false) } else { None };
        let value = value.map(|t| capital(t, &v));
        if let (Some(t), Some(m)) = (&value, v.iter_mut().find(|r| r.by == 0 && r.text.is_some())) {
            m.text = Some(t.clone());
        }
        let bounds = v.iter().fold(Rect::default(), |u, r| u.union(&r.bounds));
        Wheel { bounds, rows: v, value, number: n, step: follows.map(|f| f.step), endless, sure, why }
    }
}

/// What is known of a wheel that isn't one: where it lies.
fn unknown(w: Wheel) -> Wheel {
    let rows = w.rows.into_iter().map(|r| WheelRow { text: None, ..r }).collect();
    Wheel { rows, value: None, number: None, step: None, endless: None, sure: 0.0, why: "two wheels with something between them that joins them", ..w }
}

/// Letters that look the same large and small are read as small now and then. Where all rows around begin with a large one, this
/// one does, too.
fn capital(t: String, rows: &[WheelRow]) -> String {
    let begins = |t: &str| t.chars().find(|c| c.is_alphabetic());
    let around: Vec<char> = rows.iter().filter(|r| r.by != 0).filter_map(|r| begins(r.text.as_deref()?)).collect();
    // the same word stands there both ways, so its capitals mean something
    let both = rows.iter().filter(|r| r.by != 0).filter_map(|r| r.text.as_deref()).any(|r| r != t && r.to_lowercase() == t.to_lowercase());
    match t.chars().next() {
        Some(c) if !both && "ckopsuvwxyz".contains(c) && around.len() >= 2 && around.iter().all(|c| c.is_uppercase()) => c.to_uppercase().chain(t.chars().skip(1)).collect(),
        _ => t,
    }
}

/// The drum through the middles of these stretches, or None when they don't lie like one.
fn fit(s: &[(f32, f32)], mid: f32, high: f32) -> Option<(f32, Drum)> {
    let v: Vec<f32> = s.iter().map(|s| (s.0 + s.1) / 2.0).collect();
    let m = v.iter().position(|y| (y - mid).abs() < 0.3 * high)?;
    let mut best: Option<(f32, Drum)> = None;
    for i in 0..=48 {
        let turn = i as f32 * 0.01;
        // y - mid = travel * f(by), least squares over travel
        let f = |by: f32| if turn < 0.01 { by } else { (turn * by).clamp(-1.5, 1.5).sin() / turn };
        let (mut a, mut b) = (0.0, 0.0);
        for (j, y) in v.iter().enumerate() {
            let x = f(j as f32 - m as f32);
            a += x * (y - mid);
            b += x * x;
        }
        let travel = a / b.max(1e-6);
        let worst = v.iter().enumerate().map(|(j, y)| (y - mid - travel * f(j as f32 - m as f32)).abs()).fold(0.0, f32::max);
        if best.as_ref().is_none_or(|b| worst < b.0) {
            best = Some((worst, Drum { mid, turn, travel }));
        }
    }
    let (worst, d) = best?;
    // the strip is about as high as a row
    (v.len() >= 2 && worst < 0.14 * high && (0.7 * high..1.45 * high).contains(&d.travel)).then_some((worst, d))
}

/// Words and numbers as a wheel has them. What comes out of a script that the text reader doesn't know has signs in it,
/// letters stuck to digits, or is a single letter.
fn sound(t: &str) -> bool {
    let latin = |c: char| c.is_ascii_alphabetic();
    t.split_whitespace().filter(|w| *w != "%").all(|w| {
        let w = w.trim_matches(['.', ',', ':']);
        let (digits, letters) = (w.chars().any(char::is_numeric), w.chars().any(latin));
        let lone = w.len() == 1 && w.chars().all(|c| c.is_ascii_lowercase());
        !w.is_empty() && !lone && !(digits && letters) && w.chars().all(|c| c.is_alphanumeric() || "'’-./:%+".contains(c)) && w.chars().any(char::is_alphanumeric)
    }) && (t.chars().filter(|c| c.is_alphanumeric()).count() > 1 || !t.chars().any(latin))
}

#[derive(Clone, Copy, Debug)]
struct Number {
    value: i64,
    digits: usize,
    /// Written with a 0 in front.
    zero: bool,
}

/// A whole number in the digits of any script, perhaps with a sign or word behind it, as in 14日.
fn number(s: &str) -> Option<Number> {
    const ZEROS: [u32; 12] = [0x30, 0x660, 0x6f0, 0x966, 0x9e6, 0xa66, 0xae6, 0xbe6, 0xc66, 0xce6, 0xe50, 0xff10];
    let digit = |c: char| ZEROS.iter().find_map(|z| (c as u32).checked_sub(*z).filter(|d| *d < 10));
    let s = s.trim();
    let v: Vec<u32> = s.chars().map_while(digit).collect();
    let rest = s.chars().skip(v.len()).collect::<String>();
    // 3:15 and 2.5 are something else, and so is 3B
    if v.is_empty() || v.len() > 6 || rest.starts_with(|c: char| c.is_ascii_alphabetic()) || rest.chars().any(|c| digit(c).is_some() || c.is_ascii_punctuation()) {
        return None;
    }
    Some(Number { value: v.iter().fold(0, |n, d| n * 10 + *d as i64), digits: v.len(), zero: v.len() > 1 && v[0] == 0 })
}

/// Two rows beside the middle, the nearest on both sides or two on one, lie at one step from `n`. A side that doesn't has to be
/// far off, as where a wheel starts over.
fn bears_out(near: &[(i32, Number)], n: i64) -> bool {
    let at = |by: i32| near.iter().find(|r| r.0 == by).map(|r| r.1.value);
    let pairs = [(-1, 1), (1, 2), (-1, -2)];
    pairs.iter().filter_map(|(a, b)| Some(((at(*a)? - n) * *a as i64, (at(*b)? - n), *b as i64))).any(|(step, far, b)| {
        let off = |r: &(i32, Number)| (r.1.value - n - r.0 as i64 * step).abs();
        step != 0 && far == step * b && near.iter().all(|r| off(r) == 0 || off(r) >= 5 * step.abs())
    })
}

struct Follows {
    value: Option<i64>,
    step: i64,
    wraps: bool,
}

/// What has to stand in the middle, from at least three numbers around it with one step, which may start over once.
fn follows(near: &[(i32, Number)]) -> Option<Follows> {
    if near.len() < 3 {
        return None;
    }
    let side = |s: i32| {
        let mut v: Vec<(i64, i64)> = near.iter().filter(|n| n.0.signum() == s).map(|n| (n.0 as i64, n.1.value)).collect();
        v.sort_by_key(|n| n.0.abs());
        v
    };
    let (up, down) = (side(-1), side(1));
    let steps: Vec<i64> = [&up, &down].iter().flat_map(|v| v.windows(2)).filter_map(|w| ((w[1].1 - w[0].1) % (w[1].0 - w[0].0) == 0).then(|| (w[1].1 - w[0].1) / (w[1].0 - w[0].0))).collect();
    let step = *steps.iter().filter(|s| **s != 0).min_by_key(|s| s.abs())?;
    // in line with the nearest of its side; the rest may have started over, all by the same amount
    let line = |v: &[(i64, i64)]| -> Option<(i64, usize, Option<i64>)> {
        let (by, n) = *v.first()?;
        let start = n - by * step;
        let (mut fit, mut over) = (0, None);
        for (by, n) in v {
            match n - (start + by * step) {
                0 => fit += 1,
                d if over.is_none_or(|o| o == d) => over = Some(d),
                _ => return None,
            }
        }
        Some((start, fit, over))
    };
    let span = |p: i64| p.abs() >= 5 * step.abs() || p.abs() >= 5;
    let (a, b) = (line(&up), line(&down));
    if (!up.is_empty() && a.is_none()) || (!down.is_empty() && b.is_none()) {
        return None;
    }
    let done = |value, wraps| Some(Follows { value, step, wraps });
    match (a, b) {
        (Some((a, n, p)), Some((b, m, q))) => {
            let over = [p, q].into_iter().flatten().collect::<Vec<_>>();
            if over.len() > 1 || over.iter().any(|p| !span(*p)) {
                return None;
            }
            if a == b {
                return if n + m >= 3 { done(Some(a), !over.is_empty()) } else { None };
            }
            // it starts over right here: the last value is above, the first below, or this is one of the two
            let whole = (a - b) * step.signum();
            if n + m < 3 || !span(whole) || whole < 0 || !over.is_empty() || step < 0 {
                return None;
            }
            // 11, 12, 1: which of 12 and 0 it is can't be derived
            done(if b == 0 && whole == 12 { None } else if b == 0 || b == 1 { Some(b) } else if b < 0 { Some(a) } else { None }, true)
        }
        (Some((a, n, None)), None) | (None, Some((a, n, None))) if n >= 3 && a >= 0 => done(Some(a), false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw::*;

    struct Column<'a> {
        x: f32,
        /// All its values, and which one is chosen.
        all: &'a [String],
        now: usize,
        endless: bool,
    }

    /// A picker as iOS draws it. Single zeros are never read.
    fn draw(ui: &mut Ui, y: f32, high: f32, turn: f32, size: f32, columns: &[Column], lined: bool) -> Rect {
        let (ink, card) = (ui.ink(), ui.card());
        ui.rect(0.0, y - 130.0, ui.w, 260.0, 0.0, card);
        let x = 16.0;
        let w = ui.w - 32.0;
        let fill = mix(card, if ui.s.dark { [118, 118, 128] } else { [120, 120, 128] }, if ui.s.dark { 0.24 } else { 0.12 });
        if lined {
            let c = ui.rule();
            ui.rect(x, y - high / 2.0, w, 0.7, 0.0, c);
            ui.rect(x, y + high / 2.0, w, 0.7, 0.0, c);
        } else {
            ui.rect(x, y - high / 2.0, w, high, 8.0, fill);
        }
        for c in columns {
            for by in -3i32..=3 {
                let i = c.now as i32 + by;
                let n = c.all.len() as i32;
                if !c.endless && !(0..n).contains(&i) {
                    continue;
                }
                let s = &c.all[i.rem_euclid(n) as usize];
                let a = turn * by as f32;
                let r = if turn > 0.0 { high / turn * a.sin() } else { high * by as f32 };
                let faint = [1.0, 0.55, 0.38, 0.22][by.unsigned_abs() as usize];
                let read = s != "0" && s != "٠" && by.abs() < 3;
                ui.write(s, c.x, y + r, size, a.cos(), mix(card, ink, faint), At::Mid, read);
            }
        }
        ui.real(x, y - high / 2.0, w, high)
    }

    fn numbers(from: i64, to: i64, step: usize, pad: usize) -> Vec<String> {
        (from..=to).step_by(step).map(|n| format!("{n:0pad$}")).collect()
    }
    fn words(s: &str) -> Vec<String> {
        s.split(',').map(Into::into).collect()
    }

    #[test]
    fn a_date_in_every_style() {
        let months = words("January,February,March,April,May,June,July,August,September,October,November,December");
        let arabic = words("يناير,فبراير,مارس,أبريل,مايو,يونيو,يوليو,أغسطس,سبتمبر,أكتوبر,نوفمبر,ديسمبر");
        let (days, years) = (numbers(1, 31, 1, 1), numbers(1900, 2100, 1, 1));
        let cases: Vec<_> = styles().into_iter().enumerate().flat_map(|(i, s)| [(32.0, 0.33, 22.0, false), (34.0, 0.28, 23.0, true), (44.0, 0.3, 28.0, false)].map(|d| (i, s, d))).collect();
        each(cases, |(i, s, (high, turn, size, lined))| {
            let (i, high) = (*i, *high);
            let mut ui = Ui::new(*s);
            let y = ui.h / 2.0;
            let m = if s.right { &arabic } else { &months };
            let (a, b, c) = (i % 12, (3 * i + 5) % 31, 120 + i);
            let x = [ui.w * 0.27, ui.w * 0.57, ui.w * 0.8];
            let band = draw(&mut ui, y, high, *turn, *size, &[Column { x: x[0], all: m, now: a, endless: true }, Column { x: x[1], all: &days, now: b, endless: true }, Column { x: x[2], all: &years, now: c, endless: false }], *lined);
            ui.done();
            for (j, want) in [m[a].clone(), days[b].clone(), years[c].clone()].into_iter().enumerate() {
                // pointed at a row above the middle
                let to = ui.real(x[j] - 1.0, y - high - 1.0, 2.0, 2.0).center();
                let p = picker(&ui.planes(), &ui.lines, to).unwrap();
                assert!(p.band.iou(&band) > 0.8, "{:?} {band:?}", p.band);
                assert_eq!(p.wheels.len(), 3, "{p:?}");
                assert!((p.travel / ui.k / high - 1.0).abs() < 0.08, "{}", p.travel / ui.k);
                let w = &p.wheels[p.at];
                assert_eq!(w.value.as_deref(), Some(want.as_str()), "{w:?}");
                if j > 0 {
                    assert!(w.sure > 0.9 && w.step == Some(1), "{w:?}");
                }
            }
        });
    }

    #[test]
    fn with_what_windows_reads() {
        let months = words("January,February,March,April,May,June,July,August,September,October,November,December");
        let (hours, minutes) = (numbers(1, 12, 1, 1), numbers(0, 59, 1, 2));
        let (mut known, mut all) = (0, 0);
        let cases: Vec<_> = english().into_iter().flat_map(|s| (0..5).map(move |i| (s, 11 * i + 3))).collect();
        each(cases, |(s, i)| {
            let mut ui = Ui::new(*s);
            let y = ui.h / 2.0;
            let x = [ui.w * 0.27, ui.w * 0.6, ui.w * 0.82];
            let now = [i % 12, (i / 2) % 12, i % 60];
            let lists = [&months, &hours, &minutes];
            draw(&mut ui, y, 32.0, 0.33, 22.0, &[0, 1, 2].map(|j| Column { x: x[j], all: lists[j], now: now[j], endless: true }), false);
            ui.done();
            let Some(lines) = read(&ui) else { return };
            let p = picker(&ui.planes(), &lines, (x[1] * ui.k, y * ui.k)).expect("a picker");
            assert_eq!(p.wheels.len(), 3, "{p:?}");
            all += 3;
            for j in 0..3 {
                // unknown is allowed, wrong isn't
                if let Some(v) = &p.wheels[j].value {
                    assert_eq!(v, &lists[j][now[j]], "{:?}", p.wheels[j]);
                    known += 1;
                }
            }
        });
        println!("{known} of {all} values known");
        assert!(known == 0 || known * 10 > all * 7, "only {known} of {all}");
    }

    /// AssistiveTouch's button over any part of a picker or close by. What lies under it isn't read. Not seen, or no value, is fine;
    /// another value isn't, nor one of a wheel that the button made up. Where it lies clear of the picker nothing is lost.
    #[test]
    fn under_the_floating_button_no_wheel_tells_a_wrong_value() {
        let (hours, minutes, ampm) = (numbers(1, 12, 1, 1), numbers(0, 59, 1, 2), words("AM,PM"));
        let plants = words("Beans,Leek,Garlic,Sorrel,Carrot,Onion,Radish,Thyme,Endive,Basil,Fennel,Mint");
        let (mut wrong, mut read, mut shy) = (Vec::new(), 0, 0);
        for s in [SMALL, TALL, PLUS].into_iter().flat_map(|phone| [false, true].map(|dark| Style { phone, dark, ..PLAIN })) {
            for (kind, lined) in [(0, false), (1, false), (0, true)] {
                for i in 0..13 * 9 {
                    let mut ui = Ui::new(s);
                    let (y, w) = (ui.h / 2.0, ui.w);
                    let columns: Vec<(f32, &[String], usize)> = if kind == 0 { vec![(w * 0.3, &hours[..], 8), (w * 0.52, &minutes[..], 41), (w * 0.74, &ampm[..], 0)] } else { vec![(w * 0.5, &plants[..], 5)] };
                    let all: Vec<Column> = columns.iter().map(|c| Column { x: c.0, all: c.1, now: c.2, endless: c.1.len() > 12 }).collect();
                    draw(&mut ui, y, 32.0, 0.33, 22.0, &all, lined);
                    let (bx, by) = (27.0 + (w - 54.0) * (i % 13) as f32 / 12.0, y + (i / 13) as f32 * 22.0 - 88.0);
                    ui.floats(bx, by);
                    let under = ui.real(bx - 27.0, by - 27.0, 54.0, 54.0);
                    ui.lines.retain(|l| l.bounds.intersect(&under).is_empty());
                    ui.done();
                    for (j, c) in columns.iter().enumerate() {
                        let what = format!("{s:?} kind {kind} lined {lined}, button at {bx:.0} {:.0}, column {j}", by - y);
                        match picker(&ui.planes(), &ui.lines, (c.0 * ui.k, y * ui.k)) {
                            Ok(p) => {
                                let v = &p.wheels[p.at];
                                match &v.value {
                                    Some(t) if *t != c.1[c.2] => wrong.push(format!("{what}: told {t}, {v:?}")),
                                    Some(_) => read += 1,
                                    None => shy += 1,
                                }
                                let near = |w: &Wheel| columns.iter().any(|c| (w.bounds.center().0 / ui.k - c.0).abs() < 30.0);
                                if let Some(w) = p.wheels.iter().find(|w| w.value.is_some() && !near(w)) {
                                    wrong.push(format!("{what}: a wheel that isn't there, {w:?}"));
                                }
                            }
                            Err(_) => shy += 1,
                        }
                    }
                }
            }
        }
        println!("DRUM read {read}, not told {shy}, wrong {}", wrong.len());
        assert!(wrong.is_empty(), "CASES {}:\n{}", wrong.len(), wrong.iter().take(60).cloned().collect::<Vec<_>>().join("\n"));
        assert!(read > shy, "read {read}, not told {shy}");
    }

    /// The reader left out the digit behind the word, once on a real phone.
    #[test]
    fn a_word_that_goes_on_is_not_sure() {
        let all = words("Fig 4,Plum 3,Orange 2,7 Tangerine 5,Quince 2,Lemon 4,Cherry 3");
        for s in english() {
            let mut ui = Ui::new(s);
            let (x, y) = (ui.w / 2.0, ui.h / 2.0);
            draw(&mut ui, y, 32.0, 0.33, 22.0, &[Column { x, all: &all, now: 3, endless: false }], false);
            ui.done();
            let at = (x * ui.k, y * ui.k);
            let w = picker(&ui.planes(), &ui.lines, at).unwrap().wheels.remove(0);
            assert!(w.value.as_deref() == Some("7 Tangerine 5") && w.sure > 0.7, "{w:?}");
            // behind, before, between
            for (without, left) in [("5", "7 Tangerine"), ("7", "Tangerine 5"), ("Tangerine", "7 5")] {
                let mut lines = ui.lines.clone();
                let l = lines.iter_mut().find(|l| l.text == "7 Tangerine 5").unwrap();
                l.words.retain(|w| w.text != without);
                let w = picker(&ui.planes(), &lines, at).unwrap().wheels.remove(0);
                assert!(w.value.as_deref() == Some(left) && w.sure < 0.7, "{w:?}");
            }
        }
    }

    #[test]
    fn a_lone_zero_follows_from_its_neighbours() {
        for dark in [false, true] {
            for (all, now, want) in [
                (numbers(0, 59, 1, 1), 0, Some("0")),
                (numbers(0, 59, 1, 1), 1, Some("1")),
                (numbers(0, 59, 1, 1), 2, Some("2")),
                (numbers(0, 59, 1, 1), 59, Some("59")),
                (numbers(0, 23, 1, 1), 0, Some("0")),
                (numbers(0, 55, 5, 1), 0, Some("0")),
                (numbers(0, 45, 15, 1), 0, Some("0")),
                (numbers(1, 12, 1, 1), 11, Some("12")),
            ] {
                let mut ui = Ui::new(Style { dark, ..PLAIN });
                let y = ui.h / 2.0;
                let x = ui.w / 2.0;
                draw(&mut ui, y, 32.0, 0.33, 22.0, &[Column { x, all: &all, now, endless: true }], false);
                ui.done();
                let p = picker(&ui.planes(), &ui.lines, (x * ui.k, y * ui.k)).unwrap();
                let w = &p.wheels[0];
                assert_eq!(w.value.as_deref(), want, "{now} of {} {w:?}", all.len());
                if all.len() >= 24 && now < 2 {
                    assert_eq!(w.endless, Some(true), "{w:?}");
                }
            }
            // the first of a wheel with an end
            let all = numbers(0, 20, 1, 1);
            let mut ui = Ui::new(Style { dark, ..PLAIN });
            let y = ui.h / 2.0;
            draw(&mut ui, y, 32.0, 0.33, 22.0, &[Column { x: 200.0, all: &all, now: 0, endless: false }], false);
            ui.done();
            let w = picker(&ui.planes(), &ui.lines, (200.0 * ui.k, y * ui.k)).unwrap().wheels.remove(0);
            // two numbers below were read, and a third is needed
            assert_eq!((w.value, w.endless), (None, Some(false)));
        }
    }

    #[test]
    fn contradictions_and_impossible_widths() {
        let (all, x) = (numbers(0, 59, 1, 2), 200.0);
        let see = |change: &dyn Fn(&mut Vec<TextLine>), all: &[String]| {
            let mut ui = Ui::new(PLAIN);
            let y = ui.h / 2.0;
            draw(&mut ui, y, 32.0, 0.33, 22.0, &[Column { x, all, now: 30, endless: true }], false);
            change(&mut ui.lines);
            ui.done();
            picker(&ui.planes(), &ui.lines, (x * ui.k, y * ui.k)).unwrap().wheels.remove(0)
        };
        let set = |l: &mut Vec<TextLine>, was: &str, now: &str| l.iter_mut().filter(|l| l.text == was).for_each(|l| {
            l.text = now.into();
            l.words[0].text = now.into();
        });
        assert_eq!(see(&|_| {}, &all).value.as_deref(), Some("30"));
        // misread as 36
        let w = see(&|l| set(l, "30", "36"), &all);
        assert_eq!((w.value, w.sure), (None, 0.0));
        // O for 0 among numbers
        assert_eq!(see(&|l| set(l, "30", "3O"), &all).value.as_deref(), Some("30"));
        // not read at all: derived, with its zero in front where the others have one
        let w = see(&|l| l.retain(|l| l.text != "30"), &all);
        assert_eq!((w.value.as_deref(), w.sure > 0.9), (Some("30"), false));
        // one neighbour misread: nothing follows any more, what is read stands alone
        let w = see(&|l| set(l, "31", "81"), &all);
        assert_eq!((w.value.as_deref(), w.sure > 0.9), (Some("30"), false));
        // a long word in the middle that isn't read
        let mut odd = all.clone();
        odd[30] = "Automatic".into();
        assert_eq!(see(&|l| l.retain(|l| l.text != "Automatic"), &odd).value, None);
        assert_eq!(see(&|_| {}, &odd).value, None);
    }

    /// Beside a column the nearer one is meant. Halfway between two neither is, and nor is one behind the edge of its card.
    #[test]
    fn between_two_columns_the_nearer_or_none() {
        let minutes = numbers(10, 59, 1, 2);
        for dark in [false, true] {
            let see = |x: f32, dy: f32, line: bool| {
                let mut ui = Ui::new(Style { dark, ..PLAIN });
                let y = ui.h / 2.0;
                draw(&mut ui, y, 32.0, 0.33, 22.0, &[Column { x: 150.0, all: &minutes, now: 8, endless: true }, Column { x: 200.0, all: &minutes, now: 31, endless: true }], false);
                if line {
                    let c = ui.rule();
                    ui.rect(0.0, y - 103.0, ui.w, 1.0, 0.0, c);
                }
                ui.done();
                (picker(&ui.planes(), &ui.lines, (x * ui.k, (y + dy) * ui.k)), ui.k)
            };
            // where the columns end, by the picture itself
            let (p, k) = see(150.0, 0.0, false);
            let v: Vec<Rect> = p.unwrap().wheels.iter().map(|w| w.bounds.scaled(1.0 / k)).collect();
            let (a, b) = (v[0].right(), v[1].x);
            assert!(b - a > 12.0, "{v:?}");
            for dy in [0.0, -33.0] {
                for (x, want) in [(a + 3.0, 0), (b - 3.0, 1)] {
                    assert_eq!(see(x, dy, false).0.unwrap().at, want, "{dark}, at {x}");
                }
                let r = see((a + b) / 2.0, dy, false).0;
                let Err(Unclear::Two(one, other)) = r else { panic!("{dark}: {r:?}") };
                let mut x = [one.center().0 / k, other.center().0 / k];
                x.sort_by(f32::total_cmp);
                assert!((x[0] - 150.0).abs() < 3.0 && (x[1] - 200.0).abs() < 3.0, "{dark}: {x:?}");
            }
            assert!(see(150.0, -108.0, false).0.is_ok(), "{dark}");
            let r = see(150.0, -108.0, true).0;
            assert!(matches!(r, Err(Unclear::No(why)) if why.contains("a line")), "{dark}: {r:?}");
        }
    }

    #[test]
    fn words_ends_units_and_other_digits() {
        let ampm = words("AM,PM");
        let (hours, minutes) = (numbers(1, 12, 1, 1), numbers(0, 59, 1, 2));
        let mut ui = Ui::new(PLAIN);
        let y = ui.h / 2.0;
        draw(&mut ui, y, 32.0, 0.33, 22.0, &[Column { x: 130.0, all: &hours, now: 8, endless: true }, Column { x: 200.0, all: &minutes, now: 41, endless: true }, Column { x: 270.0, all: &ampm, now: 0, endless: false }], false);
        ui.done();
        let p = picker(&ui.planes(), &ui.lines, (272.0 * ui.k, y * ui.k)).unwrap();
        assert_eq!(p.wheels.iter().map(|w| w.value.as_deref().unwrap()).collect::<Vec<_>>(), ["9", "41", "AM"]);
        assert_eq!((p.at, p.wheels[2].endless), (2, Some(false)));

        // a timer: "min" stands still beside the number
        let mut ui = Ui::new(PLAIN);
        draw(&mut ui, y, 32.0, 0.33, 22.0, &[Column { x: 130.0, all: &hours, now: 4, endless: true }, Column { x: 260.0, all: &numbers(0, 59, 1, 1), now: 25, endless: true }], false);
        ui.text("hours", 160.0, y, 17.0, BLACK, At::Start);
        ui.text("min", 285.0, y, 17.0, BLACK, At::Start);
        ui.done();
        let p = picker(&ui.planes(), &ui.lines, (130.0 * ui.k, y * ui.k)).unwrap();
        assert_eq!(p.wheels.iter().map(|w| w.value.as_deref().unwrap()).collect::<Vec<_>>(), ["5", "25"]);

        // Arabic digits, and Japanese days
        for (all, want) in [(words("١,٢,٣,٤,٥,٦,٧,٨,٩"), "٥"), (words("1日,2日,3日,4日,5日,6日,7日,8日,9日"), "5日")] {
            let mut ui = Ui::new(PLAIN);
            draw(&mut ui, y, 32.0, 0.33, 22.0, &[Column { x: 200.0, all: &all, now: 4, endless: true }], false);
            ui.done();
            let w = picker(&ui.planes(), &ui.lines, (200.0 * ui.k, y * ui.k)).unwrap().wheels.remove(0);
            assert_eq!((w.value.as_deref(), w.number), (Some(want), Some(5)), "{w:?}");
        }
    }

    #[test]
    fn what_is_no_wheel() {
        for s in styles() {
            let y = Ui::new(s).h / 2.0;
            let cases: [(&str, fn(&mut Ui, f32)); 5] = [
                ("a list", |ui, y| {
                    let ink = ui.ink();
                    for y in ui.rows(y - 22.0 * 3.0 - 44.0, 5) {
                        ui.text("Row of a list", 32.0, y, 17.0, ink, At::Start);
                    }
                }),
                ("a list with a marked row", |ui, y| {
                    let (ink, c) = (ui.ink(), ui.rule());
                    ui.rect(16.0, y - 22.0, ui.w - 32.0, 44.0, 0.0, c);
                    for i in -3..=3 {
                        ui.text("Row of a list", 32.0, y + 44.0 * i as f32, 17.0, ink, At::Start);
                    }
                }),
                ("a calendar", |ui, y| {
                    let ink = ui.ink();
                    for i in 0..35 {
                        ui.text(&format!("{}", i % 31 + 1), 40.0 + (ui.w - 80.0) / 6.0 * (i % 7) as f32, y - 88.0 + 44.0 * (i / 7) as f32, 18.0, ink, At::Mid);
                    }
                }),
                ("a field", |ui, y| {
                    let c = ui.card();
                    let ink = ui.ink();
                    ui.rect(16.0, y - 18.0, ui.w - 32.0, 36.0, 8.0, c);
                    ui.text("Search", 32.0, y, 17.0, ink, At::Start);
                    ui.text("Above it", 32.0, y - 60.0, 17.0, ink, At::Start);
                }),
                ("nothing", |_, _| {}),
            ];
            for (name, draw) in cases {
                let mut ui = Ui::new(s);
                draw(&mut ui, y);
                ui.done();
                for x in [60.0, ui.w / 2.0] {
                    let to = ui.real(x, y - 5.0, 2.0, 2.0).center();
                    assert!(picker(&ui.planes(), &ui.lines, to).is_err(), "{name} {s:?} {:?}", picker(&ui.planes(), &ui.lines, to));
                }
            }
        }
    }

    /// Read off a phone set to Arabic and Japanese by the English text reader.
    #[test]
    fn rubbish_is_no_value() {
        for t in ["-D", "J19-.,å", "o", "3B", "2028#", "31 a"] {
            assert!(!sound(t), "{t}");
        }
        for t in ["AM", "Wed Mar 1", "Today", "12", "5", "5日", "マンゴー", "Saint-Denis", "10 %", "9:41"] {
            assert!(sound(t), "{t}");
        }
        assert!(number("3B").is_none() && number("14日").is_some() && number("5 min").is_some());
    }

    #[test]
    fn a_small_letter_among_capitals_is_a_capital() {
        let rows = |v: [&str; 4]| [-2, -1, 1, 2].iter().zip(v).map(|(by, t)| WheelRow { by: *by, bounds: Rect::default(), text: Some(t.into()) }).collect::<Vec<_>>();
        let fruit = rows(["Fig 4", "Kiwi", "Plum 3", "Lemon"]);
        assert_eq!((capital("pear 4".into(), &fruit), capital("melon".into(), &fruit), capital("5 pm".into(), &fruit)), ("Pear 4".into(), "melon".into(), "5 pm".into()));
        assert_eq!(capital("pear".into(), &rows(["fig", "Kiwi", "Plum", "Lemon"])), "pear");
        assert_eq!(capital("pear".into(), &[]), "pear");
        assert_eq!(capital("open".into(), &rows(["Shut", "Open", "OPEN", "Ajar"])), "open");
    }

    #[test]
    fn a_number_read_again_needs_two_rows_beside_it() {
        let ok = |v: &[(i32, i64)], n| bears_out(&v.iter().map(|(by, n)| (*by, Number { value: *n, digits: 2, zero: false })).collect::<Vec<_>>(), n);
        assert!(ok(&[(-1, 9), (1, 11)], 10) && ok(&[(-2, 8), (-1, 9)], 10) && ok(&[(1, 11), (2, 12)], 10) && ok(&[(-1, 5), (1, 15)], 10));
        // where it starts over
        assert!(ok(&[(-1, 59), (1, 1), (2, 2)], 0) && ok(&[(-2, 11), (-1, 12), (1, 2), (2, 3)], 1));
        // downwards
        assert!(ok(&[(-1, 2029), (1, 2027)], 2028));
        for n in [1, 9, 11, 16, 18, 19, 70] {
            assert!(!ok(&[(-2, 8), (-1, 9), (1, 11), (2, 12)], n), "{n}");
        }
        assert!(!ok(&[], 10) && !ok(&[(1, 11)], 10) && !ok(&[(-1, 9), (2, 11)], 10));
        assert!(!ok(&[(-1, 10), (1, 10)], 10));
    }

    #[test]
    fn numbers_in_line() {
        let n = |v: &[(i32, i64)]| follows(&v.iter().map(|(by, n)| (*by, Number { value: *n, digits: 2, zero: false })).collect::<Vec<_>>()).map(|f| (f.value, f.step, f.wraps));
        assert_eq!(n(&[(-2, 58), (-1, 59), (1, 1), (2, 2)]), Some((Some(0), 1, true)));
        assert_eq!(n(&[(-2, 57), (-1, 58), (1, 0), (2, 1)]), Some((Some(59), 1, true)));
        assert_eq!(n(&[(-2, 10), (-1, 11), (1, 1), (2, 2)]), Some((None, 1, true)));
        assert_eq!(n(&[(-2, 30), (-1, 31), (1, 2), (2, 3)]), Some((Some(1), 1, true)));
        assert_eq!(n(&[(-2, 50), (-1, 55), (1, 5), (2, 10)]), Some((Some(0), 5, true)));
        assert_eq!(n(&[(-2, 2028), (-1, 2027), (1, 2025), (2, 2024)]), Some((Some(2026), -1, false)));
        assert_eq!(n(&[(1, 1), (2, 2), (3, 3)]), Some((Some(0), 1, false)));
        assert_eq!(n(&[(1, 1), (2, 2)]), None);
        assert_eq!(n(&[(-2, 4), (-1, 9), (1, 1), (2, 7)]), None);
        assert_eq!(n(&[(-1, 5), (1, 5), (2, 5)]), None);
    }
}
