//! What moved between two pictures: anything that is not our own pointer, and how far a list scrolled.

use phone::Picture;
use vision::{Planes, Rect, TextLine, Thumb, Tints, point_scale};

use crate::align::{Item, Range, fits};

/// The pointer's disc in points (57 pixels at 3, measured on one phone).
pub(crate) const DISC: f32 = 19.0;
/// A list's scroll bar shows in this strip at the right edge while it moves, and fades out later. In points.
const BAR: f32 = 12.0;

/// Where our pointer has been since the picture being compared with: a line in native pixels.
#[derive(Clone, Copy, Debug, Default)]
pub struct Path {
    from: Option<(f32, f32)>,
    to: Option<(f32, f32)>,
}

impl Path {
    /// Where the pointer is.
    pub fn known(&self) -> bool {
        self.to.is_some()
    }

    pub fn at(&self) -> Option<(f32, f32)> {
        self.to
    }

    /// Where it was before, and is now.
    pub fn places(&self) -> [Option<(f32, f32)>; 2] {
        [self.from, self.to]
    }

    /// The pointer lies over this place, or nobody knows.
    pub fn covers(&self, p: (f32, f32), pt: f32) -> bool {
        self.to.is_none_or(|q| (q.0 - p.0).hypot(q.1 - p.1) < 2.0 * DISC * pt)
    }

    pub fn go(&mut self, to: (f32, f32)) {
        if self.to == Some(to) {
            // it stays, and the way it came still explains what changed
            return;
        }
        self.from = self.to.or(Some(to));
        self.to = Some(to);
    }

    /// `b` is no more than the pointer on its way.
    fn explains(&self, b: &Rect, disc: f32) -> bool {
        let (Some(p), Some(q)) = (self.from, self.to) else { return false };
        // changes come in blocks of 8 pixels, and close ones are merged
        let room = disc * 0.5 + 20.0;
        if b.x < p.0.min(q.0) - room || b.right() > p.0.max(q.0) + room || b.y < p.1.min(q.1) - room || b.bottom() > p.1.max(q.1) + room {
            return false;
        }
        let (cx, cy) = b.center();
        let (dx, dy) = (q.0 - p.0, q.1 - p.1);
        let len = dx.hypot(dy);
        let off = if len < 1.0 { (cx - p.0).hypot(cy - p.1) } else { ((cx - p.0) * dy - (cy - p.1) * dx).abs() / len };
        off <= room
    }
}

/// This change is at the place `p` that was tapped, and no taller than a row or a button.
pub fn touched(r: &Rect, p: (f32, f32), pt: f32) -> bool {
    r.grow(10.0 * pt).contains(p) && r.h <= 100.0 * pt
}

/// It lies in the row at `p`, which can light up in pieces.
pub fn in_row(r: &Rect, p: (f32, f32), pt: f32) -> bool {
    (r.center().1 - p.1).abs() < 50.0 * pt && r.h < 100.0 * pt
}

/// Whatever changed that isn't the pointer or a scroll bar, in native pixels. None: the pictures differ in size.
pub fn changes(a: Thumb, b: &dyn Picture, path: &Path) -> Option<Vec<Rect>> {
    let t = Thumb::of(b);
    if (a.width, a.height) != (t.width, t.height) {
        return None;
    }
    if !vision::changed(a, t) {
        return Some(Vec::new());
    }
    let p = b.planes();
    let disc = DISC * point_scale(p.width, p.height);
    // changes come in blocks of 8 pixels
    let bar = p.width as f32 - BAR * point_scale(p.width, p.height) - 8.0;
    // taken out before the changes are put together: a row that lights up beside a bar that fades would become one with it,
    // as tall as the bar, and look like a new page
    let (w, n, from) = (t.width, t.width * t.height, (bar.max(0.0) / 8.0).ceil() as usize);
    let mut px = t.px.to_vec();
    if a.px.len() >= n && px.len() >= n && from < w {
        px[..n].chunks_exact_mut(w).zip(a.px[..n].chunks_exact(w)).for_each(|(now, was)| now[from..].copy_from_slice(&was[from..]));
    }
    let v = vision::changed_boxes(a, (&px[..], t.width, t.height).into());
    Some(v.into_iter().filter(|r| r.x < bar && !path.explains(r, disc)).collect())
}

/// Where something changed its colour, at any brightness. None: the pictures can't be compared.
pub fn recoloured(was: &Tints, b: &dyn Picture, path: &Path) -> Option<Vec<Rect>> {
    let p = b.planes();
    let pt = point_scale(p.width, p.height);
    let bar = p.width as f32 - BAR * pt - 8.0;
    Some(Tints::of(&p).differ(was)?.into_iter().filter(|r| r.x < bar && !path.explains(r, DISC * pt)).collect())
}

/// `b` looks as the picture with this thumb and these colours did, but for our pointer.
pub fn as_before(a: Thumb, was: &Tints, b: &dyn Picture, path: &Path) -> bool {
    let p = b.planes();
    !differs_in(a, b, Rect::new(0.0, 0.0, p.width as f32, p.height as f32), path) && recoloured(was, b, path).is_some_and(|v| v.is_empty())
}

/// Something visible changed that isn't the pointer.
pub fn differs(a: &dyn Picture, b: &dyn Picture, path: &Path) -> bool {
    let p = b.planes();
    differs_in(Thumb::of(a), b, Rect::new(0.0, 0.0, p.width as f32, p.height as f32), path)
}

/// The same inside `area` only.
pub fn differs_in(a: Thumb, b: &dyn Picture, area: Rect, path: &Path) -> bool {
    changes(a, b, path).is_none_or(|v| v.iter().any(|r| !r.intersect(&area).is_empty()))
}

/// How much of the screen around a press has to be as it was: a finger's size, in points each way.
const FINGER: f32 = 22.0;
/// Changes that are no bigger than this and not at the press itself are a spinner or the clock. iOS's large spinner has
/// 37 points, and changes come in blocks of 8 pixels.
const TINY: f32 = 44.0;
/// Small changes with their middle this close above or below the press are pieces of a label or a switch in the same
/// line, and count. Except a caret, which is this thin.
const LINE: f32 = 10.0;
const THIN: f32 = 8.0;
/// A button lights up under the pointer. That is no higher than this; iOS's banners and dialogs are. A guess.
const GLOW: f32 = 60.0;
/// Luma steps that count as a change of a block.
const STEP: u8 = 10;
/// Variance of luma below which an area counts as empty.
const FLAT: f32 = 6.0;
/// Correlation from which two drawings are one, as for `vision::Template`.
const ALIKE: f32 = 0.85;

/// The place around `p` is another one in `b`: a press there would not do what was meant. Our own pointer, a button that
/// lights up under it, and small things that move beside it don't count.
pub fn disturbed(a: Thumb, b: &dyn Picture, p: (f32, f32), path: &Path) -> bool {
    let t = Thumb::of(b);
    if (a.width, a.height) != (t.width, t.height) {
        return true;
    }
    changed_place(a, t, b, p, path) && (turned(a, b) || !drifted(a, t, b, p, path))
}

/// The screen as a whole is another one: a third of it changed. What stands at a place says nothing then, as the next page can have a
/// button of the same shape there. A list that scrolled looks like that, too.
pub fn turned(a: Thumb, b: &dyn Picture) -> bool {
    let t = Thumb::of(b);
    let whole = (t.width * t.height * 64) as f32;
    vision::changed_boxes(a, t).iter().map(Rect::area).sum::<f32>() * 3.0 >= whole
}

/// The same without what moves by itself, such as a film at the top of the page. `lives`: for each block of 8 pixels, see [`Lives`].
/// True as well if hardly anything is left without it.
pub fn turned_beside(a: Thumb, b: &dyn Picture, lives: &[bool]) -> bool {
    let t = Thumb::of(b);
    let n = t.width * t.height;
    if lives.len() != n || (a.width, a.height) != (t.width, t.height) || a.px.len() < n {
        return turned(a, b);
    }
    let mut px = t.px.to_vec();
    let mut left = 0;
    for i in 0..n {
        if lives[i] { px[i] = a.px[i] } else { left += 1 }
    }
    let changed = vision::changed_boxes(a, (&px[..], t.width, t.height).into()).iter().map(Rect::area).sum::<f32>();
    left * 3 < n || changed * 3.0 >= (left * 64) as f32
}

/// Learns where a page moves by itself: only where something changed in each third of the time. Rows and pictures that come in change
/// their place once and stay, and a page that slides in is at rest before the end.
pub struct Lives {
    width: usize,
    seen: Vec<u8>,
}

impl Lives {
    pub fn new(t: Thumb) -> Lives {
        Lives { width: t.width, seen: vec![0; t.width * t.height] }
    }

    /// These changed in this third, 0 to 2.
    pub fn saw(&mut self, boxes: &[Rect], third: usize) {
        for (i, s) in self.seen.iter_mut().enumerate() {
            let at = ((i % self.width) as f32 * 8.0 + 4.0, (i / self.width) as f32 * 8.0 + 4.0);
            if boxes.iter().any(|r| r.contains(at)) {
                *s |= 1 << third.min(2);
            }
        }
    }

    /// With one block around, as its edge can fall into the next. Empty: nothing does.
    pub fn found(&self) -> Vec<bool> {
        let (w, n) = (self.width, self.seen.len());
        if !self.seen.contains(&7) {
            return Vec::new();
        }
        (0..n)
            .map(|i| {
                let (x, y) = ((i % w) as isize, (i / w) as isize);
                (-1..=1).any(|dy| (-1..=1).any(|dx| {
                    let (x, y) = (x + dx, y + dy);
                    x >= 0 && x < w as isize && y >= 0 && self.seen.get(y as usize * w + x as usize) == Some(&7)
                }))
            })
            .collect()
    }
}

/// The place only moved on by a few points, still well under a finger: the slow end of a transition.
fn drifted(a: Thumb, t: Thumb, b: &dyn Picture, p: (f32, f32), path: &Path) -> bool {
    let planes = b.planes();
    let pt = point_scale(planes.width, planes.height);
    let under = pointers(path, p, pt);
    let to = |v: f32, most: usize| ((v / 8.0).max(3.0) as usize).min(most.saturating_sub(4));
    let (x0, x1) = (to(p.0 - 3.0 * FINGER * pt, a.width), to(p.0 + 3.0 * FINGER * pt, a.width));
    let (y0, y1) = (to(p.1 - FINGER * pt, a.height), to(p.1 + FINGER * pt, a.height));
    let at: Vec<(usize, usize)> = (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).filter(|&(x, y)| !under(x as f32 * 8.0 + 4.0, y as f32 * 8.0 + 4.0)).collect();
    let now: Vec<f32> = at.iter().filter_map(|&(x, y)| t.px.get(y * t.width + x).map(|v| *v as f32)).collect();
    // in half blocks, up to 2 blocks each way: 16 pixels, at most 8 points
    (-4..=4).flat_map(|dy| (-4..=4).map(move |dx| (dx as f32 / 2.0, dy as f32 / 2.0))).any(|(dx, dy)| {
        let old = at.iter().map(|&(x, y)| between(a, x as f32 + dx, y as f32 + dy));
        // stricter than for a button that lit up, as the best of many places is taken
        correlation(old.zip(now.iter().copied())).is_some_and(|c| c >= 0.9)
    })
}

/// Luma between four blocks.
fn between(t: Thumb, x: f32, y: f32) -> f32 {
    let (fx, fy) = (x.fract(), y.fract());
    let v = |x: usize, y: usize| t.px.get(y * t.width + x).copied().unwrap_or(0) as f32;
    let (x, y) = (x as usize, y as usize);
    (v(x, y) * (1.0 - fx) + v(x + 1, y) * fx) * (1.0 - fy) + (v(x, y + 1) * (1.0 - fx) + v(x + 1, y + 1) * fx) * fy
}

/// Whether a point may show our own pointer: it is at `p` now, and may have been anywhere on its way there when the
/// earlier picture was taken.
fn pointers(path: &Path, p: (f32, f32), pt: f32) -> impl Fn(f32, f32) -> bool + use<> {
    let from = path.from.unwrap_or(p);
    let (vx, vy) = (p.0 - from.0, p.1 - from.1);
    let long = (vx * vx + vy * vy).max(1.0);
    move |x, y| {
        let k = (((x - from.0) * vx + (y - from.1) * vy) / long).clamp(0.0, 1.0);
        (x - from.0 - k * vx).hypot(y - from.1 - k * vy) <= DISC * 0.5 * pt + 8.0
    }
}

fn changed_place(a: Thumb, t: Thumb, b: &dyn Picture, p: (f32, f32), path: &Path) -> bool {
    let planes = b.planes();
    let pt = point_scale(planes.width, planes.height);
    // far enough around to see whether something is larger than a button
    let reach = GLOW * 1.5 * pt;
    let to = |v: f32, most: usize| ((v / 8.0).max(0.0) as usize).min(most);
    let (x0, x1) = (to(p.0 - reach, a.width), to(p.0 + reach + 8.0, a.width));
    let (y0, y1) = (to(p.1 - reach, a.height), to(p.1 + reach + 8.0, a.height));
    let (w, h) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
    let under = pointers(path, p, pt);
    let middle = |i: usize| ((x0 + i % w) as f32 * 8.0 + 4.0, (y0 + i / w) as f32 * 8.0 + 4.0);
    let both = |i: usize| {
        let at = (y0 + i / w) * a.width + x0 + i % w;
        Some((*a.px.get(at)?, *t.px.get(at)?))
    };
    let mut open: Vec<bool> = (0..w * h)
        .map(|i| {
            let (x, y) = middle(i);
            !under(x, y) && both(i).is_some_and(|(a, b)| a.abs_diff(b) > STEP)
        })
        .collect();
    let finger = Rect::new(p.0 - FINGER * pt, p.1 - FINGER * pt, 2.0 * FINGER * pt, 2.0 * FINGER * pt);
    let mut line = Rect::default();
    for first in 0..w * h {
        if !std::mem::take(&mut open[first]) {
            continue;
        }
        // everything that hangs together with it
        let (mut todo, mut r) = (vec![first], Rect::default());
        while let Some(i) = todo.pop() {
            let (x, y) = middle(i);
            r = r.union(&Rect::new(x - 4.0, y - 4.0, 8.0, 8.0));
            let (cx, cy) = (i % w, i / w);
            for ny in cy.saturating_sub(1)..(cy + 2).min(h) {
                for nx in cx.saturating_sub(1)..(cx + 2).min(w) {
                    if std::mem::take(&mut open[ny * w + nx]) {
                        todo.push(ny * w + nx);
                    }
                }
            }
        }
        if r.intersect(&finger).is_empty() {
            continue;
        }
        let beside = r.w <= TINY * pt && r.h <= TINY * pt && (r.center().1 - p.1).abs() > LINE * pt;
        if beside {
            continue;
        }
        if r.h > GLOW * pt {
            return true;
        }
        // another label changes in pieces, a letter here and there: together they tell
        line = line.union(&r);
    }
    let caret = line.w <= THIN * pt;
    let pairs = (0..w * h).filter(|&i| {
        let (x, y) = middle(i);
        line.contains((x, y)) && !under(x, y)
    });
    !caret && !same_drawing(pairs.filter_map(both).map(|(a, b)| (a as f32, b as f32)))
}

/// The same thing is drawn, though it may be lighter or darker as a whole.
fn same_drawing(blocks: impl Iterator<Item = (f32, f32)>) -> bool {
    let v: Vec<(f32, f32)> = blocks.collect();
    let flat = |f: fn(&(f32, f32)) -> f32| {
        let n = v.len().max(1) as f32;
        let m = v.iter().map(f).sum::<f32>() / n;
        v.iter().map(|p| (f(p) - m).powi(2)).sum::<f32>() / n < FLAT
    };
    flat(|p| p.0) && flat(|p| p.1) || correlation(v.iter().copied()).is_some_and(|c| c >= ALIKE)
}

/// How alike two drawings are, whatever their brightness and contrast. None when one of them is empty.
fn correlation(blocks: impl Iterator<Item = (f32, f32)>) -> Option<f32> {
    let v: Vec<(f32, f32)> = blocks.collect();
    let n = v.len().max(1) as f32;
    let (ma, mb) = v.iter().fold((0.0, 0.0), |(p, q), (a, b)| (p + a / n, q + b / n));
    let (va, vb, ab) = v.iter().fold((0.0, 0.0, 0.0), |(p, q, r), (a, b)| (p + (a - ma).powi(2) / n, q + (b - mb).powi(2) / n, r + (a - ma) * (b - mb) / n));
    (va >= FLAT && vb >= FLAT).then(|| ab / (va * vb).sqrt())
}

/// Pictures of the same screen, apart from the pointer, a scroll bar and a few small moving things.
pub fn at_rest(a: &dyn Picture, b: &dyn Picture, path: &Path) -> bool {
    vision::still(Thumb::of(a), Thumb::of(b)) || changes(Thumb::of(a), b, path).is_some_and(|v| v.is_empty())
}

/// How far the content moved between two pictures of a list, in pixels: up is positive when `upright`, else left.
/// Told by lines that are in both; those that stayed while others moved are bars. Zero: all of it stayed. None: hardly
/// a line is in both, so rows may have been missed, or several distances explain the lines as well.
pub fn scrolled(a: &[TextLine], b: &[TextLine], upright: bool) -> Option<f32> {
    let items = |v: &[TextLine]| v.iter().map(|l| Item::of(l, upright)).collect::<Vec<_>>();
    let (a, b) = (items(a), items(b));
    let stood = |i: &Item, v: &[Item]| v.iter().any(|o| o.key == i.key && o.in_line(i) && (o.at - i.at).abs() <= 4.0);
    let of = |x: &[Item], y: &[Item]| x.iter().filter(|i| !stood(i, y)).cloned().collect::<Vec<_>>();
    let (old, new) = (of(&a, &b), of(&b, &a));
    let span = |v: &[Item]| v.iter().fold((f32::MAX, f32::MIN), |r, i| (r.0.min(i.at), r.1.max(i.at)));
    let mut v = fits(&old, &new, Range { known: span(&old), window: span(&new) }, 3.0);
    // words that come back in every row fit in many places. One line that is there once tells more than all of them
    v.sort_by(|p, q| q.single.cmp(&p.single).then(q.quality().total_cmp(&p.quality())));
    let stayed = a.len() - old.len();
    match v.first() {
        Some(f) if f.rows >= 2 || f.single >= 1 || stayed * 2 < a.len().min(b.len()) => {
            // equal rows that moved by whole rows seem to have stayed
            let back = f.single == 0 && stayed >= f.good;
            let rival = back || v[1..].iter().any(|o| (o.off - f.off).abs() > 9.0 && o.single == f.single && (f.single > 0 || o.quality() >= f.quality() - 0.25));
            (!rival).then_some(f.off)
        }
        _ if stayed * 2 >= a.len().min(b.len()).max(1) => Some(0.0),
        _ => None,
    }
}

/// Columns that a row of the picture is told by.
const COLUMNS: usize = 24;

/// How far the drawing between `zone.0` and `zone.1` moved up from `a` to `b`, in pixels, for pages with little text.
/// None: the drawing is empty, or no distance stands out.
pub fn drawn(a: &Planes, b: &Planes, zone: (f32, f32)) -> Option<f32> {
    if (a.width, a.height) != (b.width, b.height) {
        return None;
    }
    let (w, h) = (a.width as usize, a.height as usize);
    let (from, to) = (zone.0.max(0.0) as usize, (zone.1.max(0.0) as usize).min(h));
    // two rows at a time: the content moves by whole points
    let n = to.checked_sub(from)? / 2;
    if n < 40 || w < COLUMNS * 4 {
        return None;
    }
    let rows = |p: &Planes| -> Option<Vec<[i16; COLUMNS]>> {
        // the scroll bar is no part of the drawing
        let wide = w * 24 / 25 / COLUMNS;
        (0..n)
            .map(|i| {
                let row = p.y.get((from + 2 * i) * p.stride_y..)?.get(..w)?;
                Some(std::array::from_fn(|c| (row[c * wide..][..wide].iter().map(|&v| v as u32).sum::<u32>() / wide as u32) as i16))
            })
            .collect()
    };
    let (ra, rb) = (rows(a)?, rows(b)?);
    // at `d` the lower part of the first is the upper part of the second
    let off = |d: isize| {
        let (sa, sb) = if d >= 0 { (d as usize, 0) } else { (0, -d as usize) };
        let len = n - d.unsigned_abs();
        let sum: u64 = ra[sa..][..len].iter().zip(&rb[sb..][..len]).map(|(p, q)| p.iter().zip(q).map(|(p, q)| p.abs_diff(*q) as u64).sum::<u64>()).sum();
        sum as f32 / (len * COLUMNS) as f32
    };
    let most = (n * 3 / 4) as isize;
    let all: Vec<(isize, f32)> = (-most..=most).map(|d| (d, off(d))).collect();
    let best = all.iter().min_by(|p, q| p.1.total_cmp(&q.1))?;
    let usual = all.iter().map(|p| p.1).sum::<f32>() / all.len() as f32;
    let next = all.iter().filter(|p| (p.0 - best.0).abs() > 4).map(|p| p.1).fold(f32::MAX, f32::min);
    (usual > 3.0 && best.1 < 2.5 && next > 2.0 * best.1 + 1.0).then_some(best.0 as f32 * 2.0)
}

/// The lines in rows of which something changed. What scrolls sideways is a strip, and the list under it stays: taken
/// together, the list would say that nothing moved.
pub fn in_rows(lines: &[TextLine], changed: &[Rect]) -> Vec<TextLine> {
    lines.iter().filter(|l| changed.iter().any(|r| (r.y..=r.bottom()).contains(&l.bounds.center().1))).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A light page with our pointer's disc on it.
    struct Dot(Vec<u8>, Vec<u8>, Vec<u8>, (usize, usize), (usize, usize), Vec<u8>);

    impl Dot {
        /// A page of this size in pixels, with these areas in these shades.
        fn page((w, h): (usize, usize), areas: &[(Rect, u8)]) -> Dot {
            let mut y = vec![235; w * h];
            for (a, c) in areas {
                (a.y as usize..a.bottom() as usize).for_each(|r| y[r * w + a.x as usize..r * w + a.right() as usize].fill(*c));
            }
            Dot::of(y, (w, h))
        }

        fn at(p: (f32, f32)) -> Dot {
            let (w, h) = (1284, 2778);
            let mut y = vec![235; w * h];
            let near = |v: f32, most: usize| ((v - 29.0).max(0.0) as usize).min(most)..((v + 30.0).max(0.0) as usize).min(most);
            near(p.1, h).for_each(|r| near(p.0, w).filter(|c| (*c as f32 - p.0).hypot(r as f32 - p.1) < 28.5).for_each(|c| y[r * w + c] = 110));
            Dot::of(y, (w, h))
        }

        fn of(y: Vec<u8>, (w, h): (usize, usize)) -> Dot {
            let c = vec![128; w / 2 * (h / 2)];
            let mut thumb = Vec::new();
            let planes = Planes { y: &y, u: &c, v: &c, stride_y: w, stride_u: w / 2, stride_v: w / 2, width: w as u32, height: h as u32 };
            let size = vision::make_thumb(&planes, &mut thumb);
            let v = c.clone();
            Dot(y, c, thumb, size, (w, h), v)
        }
    }

    impl Picture for Dot {
        fn id(&self) -> u64 {
            1
        }
        fn at(&self) -> std::time::Instant {
            std::time::Instant::now()
        }
        fn planes(&self) -> Planes<'_> {
            let (w, h) = self.4;
            Planes { y: &self.0, u: &self.1, v: &self.5, stride_y: w, stride_u: w / 2, stride_v: w / 2, width: w as u32, height: h as u32 }
        }
        fn thumb(&self) -> (&[u8], usize, usize) {
            (&self.2, self.3.0, self.3.1)
        }
    }

    /// Brightness and the two colour values.
    type Paint = [u8; 3];

    fn painted(ground: u8, areas: &[(Rect, Paint)]) -> Dot {
        let (w, h) = (1284, 2778);
        let mut p = Dot::page((w, h), &[]);
        p.0.fill(ground);
        for &(a, [y, u, v]) in areas {
            for r in a.y as usize..a.bottom() as usize {
                p.0[r * w + a.x as usize..r * w + a.right() as usize].fill(y);
            }
            for r in a.y as usize / 2..a.bottom() as usize / 2 {
                let at = r * w / 2 + a.x as usize / 2..r * w / 2 + a.right() as usize / 2;
                p.1[at.clone()].fill(u);
                p.5[at].fill(v);
            }
        }
        thumbed(p)
    }

    fn thumbed(mut p: Dot) -> Dot {
        let mut thumb = Vec::new();
        p.3 = vision::make_thumb(&p.planes(), &mut thumb);
        p.2 = thumb;
        p
    }

    /// As the video coder may leave a still screen: every sample off by up to 3.
    fn noisy(mut p: Dot, mut seed: u32) -> Dot {
        for s in p.0.iter_mut().chain(&mut p.1).chain(&mut p.5) {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *s = s.saturating_add((seed >> 24) as u8 % 7).saturating_sub(3);
        }
        thumbed(p)
    }

    fn same(a: &Dot, b: &Dot) -> bool {
        as_before(Thumb::of(a), &Tints::of(&a.planes()), b, &Path::default())
    }

    /// Strokes of letters or of an icon's lines.
    fn strokes(x: f32, y: f32, n: usize, high: f32, p: Paint) -> Vec<(Rect, Paint)> {
        (0..n).map(|i| (Rect::new(x + 14.0 * i as f32, y, 4.0, high), p)).collect()
    }

    /// Each pair is as bright as the other: the thumb alone calls them one picture.
    /// 318: rows that come in one after the other are no film, and neither is what changed only at the beginning.
    #[test]
    fn only_what_goes_on_moving_lives() {
        let px = vec![0u8; 20 * 20];
        let t: Thumb = (&px[..], 20, 20).into();
        let row = |y: f32| [Rect::new(0.0, y, 160.0, 24.0)];
        let mut l = Lives::new(t);
        (0..3).for_each(|i| l.saw(&row(40.0 * i as f32), i));
        assert!(l.found().is_empty());
        let mut l = Lives::new(t);
        [0, 0, 1, 1].into_iter().for_each(|i| l.saw(&row(40.0), i));
        assert!(l.found().is_empty());
        let mut l = Lives::new(t);
        (0..3).for_each(|i| l.saw(&row(40.0), i));
        let v = l.found();
        assert!(v[5 * 20 + 3] && v[4 * 20 + 3] && !v[2 * 20 + 3] && !v[10 * 20 + 3]);
    }

    #[test]
    fn a_change_of_colour_alone_is_seen_on_light_and_dark() {
        // iOS grey, green, blue and red, each at the brightness of what it stands beside
        let pairs = |l: u8| ([l, 128, 128], [[l, 90, 59], [l, 208, 60], [l, 100, 226]]);
        for ground in [235, 16] {
            let (grey, [green, blue, _]) = pairs(160);
            let switch = |p| vec![(Rect::new(1050.0, 600.0, 150.0, 90.0), p)];
            let tab = |p| strokes(600.0, 2600.0, 5, 70.0, p);
            let (dim, [_, _, red]) = pairs(100);
            // a dot of 6 points
            let dot = |p| vec![(Rect::new(903.0, 411.0, 18.0, 18.0), p)];
            let text = |p| strokes(100.0, 1000.0, 20, 40.0, p);
            for (what, a, b) in [("switch", switch(grey), switch(green)), ("tab", tab(grey), tab(blue)), ("dot", dot(dim), dot(red)), ("error text", text(dim), text(red))] {
                let (a, b) = (painted(ground, &a), painted(ground, &b));
                assert_eq!(changes(Thumb::of(&a), &b, &Path::default()), Some(vec![]), "{what} on {ground}: not by brightness");
                assert!(!same(&a, &b) && !same(&b, &a), "{what} on {ground}");
            }
        }
    }

    #[test]
    fn video_noise_is_no_change_and_a_caret_is_as_before() {
        for ground in [235, 16] {
            let page = [(Rect::new(1050.0, 600.0, 150.0, 90.0), [160, 90, 59]), (Rect::new(0.0, 2500.0, 1284.0, 200.0), [100, 100, 226])];
            let still = painted(ground, &page);
            for seed in 1..6 {
                assert!(same(&still, &noisy(painted(ground, &page), seed)), "{ground} {seed}");
            }
            // a caret changes the brightness and is told apart from nothing: the whole picture, colour or none
            for caret in [[if ground > 128 { 20 } else { 230 }, 128, 128], [130, 40, 180]] {
                let mut with = page.to_vec();
                with.push((Rect::new(400.0, 1400.0, 6.0, 60.0), caret));
                assert!(!same(&still, &painted(ground, &with)), "{ground} {caret:?}");
            }
        }
    }

    /// A tap on a row soon after a scroll: the row lights up while the scroll bar beside it fades.
    #[test]
    fn a_row_that_lights_up_beside_a_fading_scroll_bar_is_no_taller_than_the_row() {
        for (w, h, k) in [(750, 1334, 2.0), (1178, 2556, 3.0), (1284, 2778, 3.0)] {
            let right = w as f32 / k;
            // a list with a margin, and one from side to side
            for margin in [16.0, 0.0] {
                let row = Rect::new(margin * k, 300.0 * k, (right - 2.0 * margin) * k, 52.0 * k);
                let bar = Rect::new((right - 5.0) * k, 200.0 * k, 3.0 * k, 200.0 * k);
                let (before, now) = (Dot::page((w, h), &[(bar, 120)]), Dot::page((w, h), &[(row, 200)]));
                let v = changes(Thumb::of(&before), &now, &Path::default()).unwrap();
                assert!(v.len() == 1 && v[0].h <= 60.0 * k && v[0].w >= 0.9 * row.w, "{w} {margin}: {v:?}");
                // the bar alone is nothing
                assert_eq!(changes(Thumb::of(&before), &Dot::page((w, h), &[]), &Path::default()), Some(vec![]));
            }
        }
    }

    /// The same with our pointer, which is parked at that edge: passing the bar it must stay a pointer.
    #[test]
    fn our_pointer_beside_a_fading_scroll_bar_is_no_change() {
        let (w, h, k) = (750.0, 1334.0, 2.0);
        let (from, to) = ((107.0, 809.0), (w, h * 0.5));
        let mut path = Path::default();
        path.go(from);
        path.go(to);
        let dot = |p: (f32, f32)| Rect::new(p.0 - 19.0, p.1 - 19.0, 38.0, 38.0).intersect(&Rect::new(0.0, 0.0, w, h));
        let before = Dot::page((750, 1334), &[(Rect::new(w - 5.0 * k, 608.0, 3.0 * k, 400.0), 120), (dot(from), 110)]);
        for i in 0..=60 {
            let i = i as f32 / 60.0;
            let now = Dot::page((750, 1334), &[(dot((from.0 + (to.0 - from.0) * i, from.1 + (to.1 - from.1) * i)), 110)]);
            assert_eq!(changes(Thumb::of(&before), &now, &path), Some(vec![]), "{i}");
        }
    }

    /// Right after an action the pointer leaves for the edge, and the next picture can show it anywhere on its way there.
    #[test]
    fn our_own_pointer_on_its_way_to_the_edge_is_no_change() {
        let (from, w, h) = ((640.0, 1667.0), 1284.0, 2778.0);
        let mut path = Path::default();
        path.go((w, h * 0.5));
        let before = Dot::at(from);
        let seen = |park: f32| (0..=60).filter(|k| {
            let k = *k as f32 / 60.0;
            disturbed(Thumb::of(&before), &Dot::at((from.0 + (w - from.0) * k, from.1 + (h * park - from.1) * k)), from, &path)
        }).count();
        assert_eq!(seen(input::Tuning::default().park.1 as f32), 0);
        // the simulated phone once parked it a little lower, and now and then a scroll was refused
        assert!(seen(0.55) > 0);
    }

    #[test]
    fn a_list_that_stays_says_nothing_about_the_strip_above_it() {
        let at = |t: &str, x: f32, y: f32| TextLine { text: t.into(), bounds: Rect::new(x, y, 60.0, 40.0), confidence: 1.0, words: Vec::new() };
        let list = || (0..8).map(|i| at(&format!("Row {i}"), 40.0, 600.0 + i as f32 * 120.0));
        let strip = |v: &[(&str, f32)]| v.iter().map(|(t, x)| at(t, *x, 400.0)).chain(list()).collect::<Vec<_>>();
        let changed = [Rect::new(0.0, 350.0, 1200.0, 150.0)];
        let went = |a: &[TextLine], b: &[TextLine]| scrolled(&in_rows(a, &changed), &in_rows(b, &changed), false);
        let a = strip(&[("T1", 100.0), ("T2", 500.0), ("T3", 900.0)]);
        assert_eq!(went(&a, &strip(&[("T2", 100.0), ("T3", 500.0), ("T4", 900.0)])), Some(400.0));
        // so far that no tile is in both: it can't be told, and it is not nothing
        let far = strip(&[("T5", 100.0), ("T6", 500.0), ("T7", 900.0)]);
        assert_eq!(went(&a, &far), None);
        assert_eq!(scrolled(&a, &far, false), Some(0.0), "which is what all lines together say");
        // a strip of pictures has no text at all
        assert_eq!(went(&strip(&[]), &strip(&[])), None);
    }

    fn lines(v: &[(&str, f32)]) -> Vec<TextLine> {
        v.iter().map(|(t, y)| TextLine { text: t.to_string(), bounds: Rect::new(10.0, *y, 100.0, 20.0), confidence: 1.0, words: Vec::new() }).collect()
    }

    #[test]
    fn measures_a_scroll_by_the_lines_in_both_pictures() {
        let a = lines(&[("Title", 50.0), ("On", 100.0), ("On", 200.0), ("C", 300.0), ("D", 400.0)]);
        let b = lines(&[("Title", 50.0), ("On", 100.0), ("C", 120.0), ("D", 221.0), ("E", 300.0)]);
        assert_eq!(scrolled(&a, &b, true), Some(180.0));
        assert_eq!(scrolled(&b, &a, true), Some(-179.0));
        // only the bar is in both
        assert_eq!(scrolled(&a, &lines(&[("Title", 50.0), ("X", 100.0), ("Y", 200.0)]), true), None);
        // at the end of the list everything stays, even if one line reads differently
        let end = lines(&[("Title", 50.0), ("C", 300.0), ("D", 400.0), ("0n", 100.0)]);
        assert_eq!(scrolled(&a, &end, true), Some(0.0));
    }

    #[test]
    fn a_scroll_among_equal_rows_is_not_guessed() {
        let rows = |from: f32| lines(&(0..12).map(|i| ("OK", from + 60.0 * i as f32)).collect::<Vec<_>>());
        assert_eq!(scrolled(&rows(100.0), &rows(80.0), true), None);
        // one that is there once tells
        let with = |from: f32| [rows(from), lines(&[("Total", from + 750.0), ("Sum", from + 790.0)])].concat();
        assert_eq!(scrolled(&with(200.0), &with(80.0), true), Some(120.0));
        // the same words in every row, and a number that tells the rows apart
        let list = |off: f32| (0..60).filter(|i| (100.0..1200.0).contains(&(100.0 + 104.0 * *i as f32 - off))).flat_map(|i| {
            let y = 100.0 + 104.0 * i as f32 - off;
            let value = TextLine { text: format!("{i}"), bounds: Rect::new(600.0, y, 40.0, 20.0), confidence: 1.0, words: Vec::new() };
            [lines(&[(["Row", "Line", "Item"][i % 3], y)]).remove(0), value]
        }).collect::<Vec<_>>();
        for by in [15.0, 312.0, 700.0, 926.0] {
            assert_eq!(scrolled(&list(1000.0), &list(1000.0 + by), true), Some(by));
            assert_eq!(scrolled(&list(1000.0 + by), &list(1000.0), true), Some(-by));
        }
        // a strip of tiles over a list that stands still
        let strip = |x: f32| -> Vec<TextLine> {
            let mut v = rows(300.0);
            v.extend((0..9).map(|i| (i, x + 420.0 * i as f32)).filter(|t| (0.0..1200.0).contains(&t.1)).map(|(i, x)| TextLine { text: format!("tile {i}"), bounds: Rect::new(x, 90.0, 100.0, 30.0), confidence: 1.0, words: Vec::new() }));
            v
        };
        assert_eq!(scrolled(&strip(20.0), &strip(-820.0), false), Some(840.0));
        // one tile left, whose number is a row's number as well
        let tile = |x: f32| [rows(300.0), lines(&[("7", 600.0)]), vec![TextLine { text: "7".into(), bounds: Rect::new(x, 90.0, 30.0, 30.0), confidence: 1.0, words: Vec::new() }]].concat();
        assert_eq!(scrolled(&tile(500.0), &tile(160.0), false), Some(340.0));
    }

    #[test]
    fn a_drawing_tells_how_far_it_moved() {
        let (w, h) = (750usize, 1334usize);
        let mut seed = 9u32;
        let mut noise = || {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) as u8
        };
        // blocks of 30 pixels, as in photos
        let blocks: Vec<u8> = (0..25 * 200).map(|_| noise()).collect();
        let grey = vec![128u8; w * h];
        let shot = |off: usize| (0..w * h).map(|i| blocks[(i / w + off) / 30 * 25 + i % w / 30]).collect::<Vec<u8>>();
        let p = |y: &[u8], a: &dyn Fn(&Planes) -> Option<f32>| a(&Planes { y, u: &grey, v: &grey, stride_y: w, stride_u: w / 2, stride_v: w / 2, width: w as u32, height: h as u32 });
        let told = |x: &[u8], y: &[u8]| p(x, &|a| p(y, &|b| drawn(a, b, (150.0, 1200.0))));
        assert_eq!(told(&shot(1000), &shot(1300)), Some(300.0));
        assert_eq!(told(&shot(1300), &shot(1000)), Some(-300.0));
        assert_eq!(told(&shot(1000), &shot(1000)), Some(0.0));
        // nothing in common, nothing drawn, stripes that repeat
        assert_eq!(told(&shot(1000), &shot(4000)), None);
        assert_eq!(told(&grey, &grey), None);
        let stripes = |off: usize| (0..w * h).map(|i| if (i / w + off) / 40 % 2 == 0 { 20 } else { 220 }).collect::<Vec<u8>>();
        assert_eq!(told(&stripes(0), &stripes(20)), None);
        assert_eq!(p(&grey[..500], &|a| drawn(a, a, (0.0, 1334.0))), None);
    }

    /// The same word on a button of the same shape, on another page. On its own page it may have moved on by a few points.
    #[test]
    fn another_page_is_no_slow_end_of_a_transition() {
        let (w, h, k) = (1284.0, 2778.0, 3.0);
        let page = |ground: u8, by: f32, word: [f32; 6]| {
            let mid = h / 2.0 + by;
            let mut v = vec![(Rect::new(0.0, 0.0, w, h), ground), (Rect::new(30.0 * k, mid - 25.0 * k, w - 60.0 * k, 50.0 * k), 250)];
            v.extend(word.map(|x| (Rect::new(w / 2.0 + x * k, mid - 7.0 * k, 7.0 * k, 14.0 * k), 20)));
            // a title and a text
            v.extend([80.0, 300.0, 330.0, 600.0].map(|y| (Rect::new(20.0 * k, y * k + by, 200.0 * k, 14.0 * k), 128)));
            Dot::page((w as usize, h as usize), &v)
        };
        const WORD: [f32; 6] = [-40.0, -28.0, -8.0, 4.0, 26.0, 38.0];
        let old = page(225, 0.0, WORD);
        let changed = |b: &Dot| disturbed(Thumb::of(&old), b, (w / 2.0, h / 2.0), &Path::default());
        // a button of the same shape at the same place, with another word
        assert!(changed(&page(80, 0.0, [-31.0, -20.0, -12.0, -2.0, 14.0, 23.0])));
        for by in [-9.0, -6.0, -3.0, 3.0, 6.0, 9.0] {
            assert!(!changed(&page(225, by, WORD)), "{by}");
        }
    }

    #[test]
    fn a_lit_button_is_the_same_drawing_and_another_label_is_not() {
        let draw = |seed: usize, light: f32, gain: f32| (0..200usize).map(move |i| (light + gain * if i * seed % 13 < 5 { 0.0 } else { 100.0 }) as u8);
        let same = |a: &[u8], b: &[u8]| same_drawing(a.iter().zip(b).map(|(a, b)| (*a as f32, *b as f32)));
        let (plain, lit, other): (Vec<u8>, Vec<u8>, Vec<u8>) = (draw(3, 100.0, 1.0).collect(), draw(3, 60.0, 0.6).collect(), draw(5, 100.0, 1.0).collect());
        assert!(same(&plain, &lit) && !same(&plain, &other));
        assert!(!same(&plain, &[200; 200]) && !same(&[200; 200], &plain) && same(&[200; 200], &[90; 200]));
        assert!(same(&[], &[]));
        assert_eq!(correlation([(5.0, 5.0); 9].into_iter()), None);
    }

    #[test]
    fn only_the_pointers_own_way_is_explained() {
        let mut p = Path::default();
        assert!(!p.explains(&Rect::new(0.0, 0.0, 8.0, 8.0), 57.0));
        p.go((100.0, 100.0));
        p.go((900.0, 1700.0));
        assert!(p.explains(&Rect::new(480.0, 880.0, 48.0, 48.0), 57.0));
        assert!(!p.explains(&Rect::new(800.0, 200.0, 48.0, 48.0), 57.0));
        assert!(!p.explains(&Rect::new(100.0, 100.0, 1100.0, 60.0), 57.0));
    }
}
