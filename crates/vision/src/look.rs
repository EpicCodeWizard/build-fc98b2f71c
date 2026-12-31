//! The picture at half size with its colours, for readers that judge shapes by eye.

use crate::blobs::{blobs, Blob};
use crate::geom::point_scale;
use crate::plane::Plane;
use crate::{Planes, Rect, TextLine};

/// Native pixels per cell. The colour planes have this size already.
pub(crate) const CELL: f32 = 2.0;

pub(crate) type Colour = [u8; 3];

pub(crate) struct Look {
    y: Vec<u8>,
    u: Vec<u8>,
    v: Vec<u8>,
    pub w: usize,
    pub h: usize,
    /// Cells per point.
    pub k: f32,
}

/// How far apart two colours are, brightness and tint together.
pub(crate) fn apart(a: Colour, b: Colour) -> u32 {
    (0..3).map(|i| a[i].abs_diff(b[i]) as u32).sum()
}

/// How far from grey.
pub(crate) fn tint(c: Colour) -> f32 {
    (c[1] as f32 - 128.0).hypot(c[2] as f32 - 128.0)
}

pub(crate) fn median(v: &mut [u8]) -> Option<u8> {
    let mid = v.len() / 2;
    (!v.is_empty()).then(|| *v.select_nth_unstable(mid).1)
}

impl Look {
    pub fn new(p: &Planes) -> Option<Look> {
        let (y, w, h) = Plane::luma(p)?.shrink(2);
        let [u, v] = Plane::chroma(p)?.map(|c| {
            let c = c.crop(0, 0, w, h)?;
            Some(c.shrink(1).0)
        });
        (w > 0 && h > 0).then_some(())?;
        Some(Look { y, u: u?, v: v?, w, h, k: point_scale(p.width, p.height) / CELL })
    }

    /// The same picture with its axes swapped, to look at upright things as if they lay.
    pub fn turned(&self) -> Look {
        let turn = |s: &[u8]| (0..self.w).flat_map(|x| (0..self.h).map(move |y| s[y * self.w + x])).collect();
        Look { y: turn(&self.y), u: turn(&self.u), v: turn(&self.v), w: self.h, h: self.w, k: self.k }
    }

    /// The brightness of a row of cells.
    pub fn light(&self, y: usize) -> &[u8] {
        &self.y[y * self.w..][..self.w]
    }

    /// The nearest cell for places outside.
    pub fn at(&self, x: f32, y: f32) -> Colour {
        let i = (y.max(0.0) as usize).min(self.h - 1) * self.w + (x.max(0.0) as usize).min(self.w - 1);
        [self.y[i], self.u[i], self.v[i]]
    }

    pub fn has(&self, x: f32, y: f32) -> bool {
        x >= 0.0 && y >= 0.0 && x < self.w as f32 && y < self.h as f32
    }

    /// Whole cells of `r`, given in cells, inside the picture.
    pub fn cells(&self, r: &Rect) -> Option<(usize, usize, usize, usize)> {
        r.pixels(self.w, self.h)
    }

    /// The middle colour of an area in cells.
    pub fn colour(&self, r: &Rect) -> Option<Colour> {
        let (x, y, w, h) = self.cells(r)?;
        let mid = |s: &[u8]| median(&mut (y..y + h).flat_map(|r| s[r * self.w + x..][..w].iter().copied()).collect::<Vec<_>>());
        Some([mid(&self.y)?, mid(&self.u)?, mid(&self.v)?])
    }

    /// The share of an area in cells that has `c`, give or take `most`.
    pub fn share(&self, r: &Rect, c: Colour, most: u32) -> f32 {
        let Some((x, y, w, h)) = self.cells(r) else { return 0.0 };
        let n = (y..y + h).flat_map(|b| (x..x + w).map(move |a| (a, b))).filter(|&(a, b)| apart(self.at(a as f32, b as f32), c) <= most).count();
        n as f32 / (w * h) as f32
    }

    /// A level line or edge goes across most of `from..to` between the rows `a` and `b`: they belong to different rows of the page.
    pub fn border(&self, from: f32, to: f32, a: f32, b: f32) -> bool {
        let (top, end) = (a.min(b).max(0.0) as usize, (a.max(b).max(0.0) as usize).min(self.h.saturating_sub(1)));
        let (x0, x1) = (from.max(0.0) as usize, (to.max(0.0) as usize).min(self.w));
        let steps = |y: usize| (x0..x1).filter(|x| apart(self.at(*x as f32, y as f32), self.at(*x as f32, (y + 1) as f32)) >= 4).count();
        x1 > x0 && (top..end).any(|y| steps(y) as f32 >= 0.8 * (x1 - x0) as f32)
    }

    /// Cells whose right or lower neighbour differs by more than `most`, without what is written.
    pub fn edges(&self, most: u32, lines: &[TextLine]) -> Vec<u8> {
        let mut e = vec![0u8; self.w * self.h];
        for y in 0..self.h - 1 {
            let i = y * self.w;
            for x in 0..self.w - 1 {
                let d = |j: usize| self.y[i + x].abs_diff(self.y[j]) as u32 + self.u[i + x].abs_diff(self.u[j]) as u32 + self.v[i + x].abs_diff(self.v[j]) as u32;
                e[i + x] = (d(i + x + 1) > most || d(i + self.w + x) > most) as u8;
            }
        }
        for l in lines {
            if let Some((x, y, w, h)) = self.cells(&l.bounds.scaled(1.0 / CELL).grow(self.k)) {
                (y..y + h).for_each(|r| e[r * self.w + x..][..w].fill(0));
            }
        }
        e
    }

    pub fn outlines(&self, most: u32, lines: &[TextLine]) -> Vec<Blob> {
        blobs(&mut self.edges(most, lines), self.w)
    }

    /// How much of an upright side of this height to leave out at each end. A pill's is straight only in the middle.
    fn tip(&self, high: f32, round: f32) -> f32 {
        if high < 72.0 * self.k { 0.45 * high } else { round * self.k }
    }

    /// Plain areas of one colour that fill most of a box, with holes for what is written on them. Unlike an outline they
    /// don't grow together with lines that end at them.
    pub fn fills(&self) -> Vec<(Rect, Colour)> {
        let (w, h) = (self.w, self.h);
        let mut done = vec![false; w * h];
        let (mut v, mut stack, mut runs) = (Vec::new(), Vec::new(), Vec::new());
        let at = |i: usize| [self.y[i], self.u[i], self.v[i]];
        for i in 0..w * h {
            if done[i] {
                continue;
            }
            let c = at(i);
            // from the flat middle of a colour: the blend at an edge would join both its sides
            let flat = |j: usize| j < w * h && apart(at(j), c) <= 1;
            if !(flat(i + 1) && flat(i + 2) && flat(i + w) && flat(i + 2 * w)) {
                continue;
            }
            // two cells further in nothing of the edge is left
            let c = if i + 2 * w + 2 < w * h { at(i + 2 * w + 2) } else { c };
            let like = |j: usize| apart(at(j), c) <= 3;
            // whole runs at a time; the first cell counts whatever its colour
            runs.clear();
            stack.push((i, true));
            while let Some((i, first)) = stack.pop() {
                if done[i] || !(first || like(i)) {
                    continue;
                }
                let row = i / w * w;
                let (mut x0, mut x1) = (i, i + 1);
                while x0 > row && !done[x0 - 1] && like(x0 - 1) {
                    x0 -= 1;
                }
                while x1 < row + w && !done[x1] && like(x1) {
                    x1 += 1;
                }
                done[x0..x1].fill(true);
                runs.push((row / w, x0 - row, x1 - row));
                for beside in [row.checked_sub(w), (row + w < w * h).then_some(row + w)].into_iter().flatten() {
                    let mut inside = false;
                    for j in beside + x0 - row..beside + x1 - row {
                        let new = !done[j] && like(j);
                        if new && !inside {
                            stack.push((j, false));
                        }
                        inside = new;
                    }
                }
            }
            let n: usize = runs.iter().map(|r| r.2 - r.1).sum();
            if n < (100.0 * self.k * self.k) as usize {
                continue;
            }
            // a thin line that ends here may have the same colour once it is blended, and is no part of the area
            let (mut columns, mut rows) = (vec![0u32; w], vec![0u32; h]);
            for (y, x0, x1) in &runs {
                rows[*y] += (x1 - x0) as u32;
                columns[*x0..*x1].iter_mut().for_each(|c| *c += 1);
            }
            let ends = |v: &[u32], across: usize| {
                let least = (0.08 * across as f32).max(3.0) as u32;
                Some((v.iter().position(|n| *n >= least)?, v.iter().rposition(|n| *n >= least)?))
            };
            let used = |v: &[u32]| v.iter().filter(|n| **n > 0).count();
            let (Some((x0, x1)), Some((y0, y1))) = (ends(&columns, used(&rows)), ends(&rows, used(&columns))) else { continue };
            let (bw, bh) = ((x1 - x0 + 1) as f32, (y1 - y0 + 1) as f32);
            if bw > 20.0 * self.k && bh > 12.0 * self.k && n as f32 > 0.3 * bw * bh {
                v.push((Rect::new(x0 as f32, y0 as f32, bw, bh), c));
            }
        }
        // the colour has to reach all four sides
        v.retain(|(r, c)| {
            let (dx, dy) = ((0.2 * r.w).min(26.0 * self.k), self.tip(r.h, 26.0));
            let sides = [Rect::new(r.x + dx, r.y, r.w - 2.0 * dx, 2.0), Rect::new(r.x + dx, r.bottom() - 2.0, r.w - 2.0 * dx, 2.0), Rect::new(r.x, r.y + dy, 2.0, r.h - 2.0 * dy), Rect::new(r.right() - 2.0, r.y + dy, 2.0, r.h - 2.0 * dy)].map(|s| self.share(&s, *c, 12));
            // something may float over one side of a large one
            let large = r.w > 170.0 * self.k && r.h > 28.0 * self.k;
            sides.iter().filter(|s| **s > 0.8).count() >= if large { 3 } else { 4 }
        });
        v.into_iter().map(|(r, c)| (r.scaled(CELL), c)).collect()
    }

    /// Outlined or filled areas with four straight sides, in native pixels, largest first. `fills` are [`Look::fills`]. The upper side may have a
    /// gap, where a small label is written over it.
    pub fn boxes(&self, most: u32, lines: &[TextLine], fills: &[(Rect, Colour)]) -> Vec<Rect> {
        let edges = self.edges(most, lines);
        let mut v: Vec<Rect> = blobs(&mut edges.clone(), self.w)
            .iter()
            .filter(|b| b.w as f32 > 12.0 * self.k && b.h as f32 > 12.0 * self.k)
            .filter(|b| {
                let on = |x: usize, y: usize| edges[y * self.w + x] > 0;
                // the ends are left out, as corners are round
                let (dx, dy) = ((b.w / 5).min((22.0 * self.k) as usize), self.tip(b.h as f32, 22.0) as usize);
                let (right, low) = (b.x + b.w - 1, b.y + b.h - 1);
                let along = |v: &mut dyn Iterator<Item = bool>, n: usize| v.filter(|x| *x).count() as f32 / n.max(1) as f32;
                let level = |a: usize, b2: usize| along(&mut (b.x + dx..=right - dx).map(|x| on(x, a) || on(x, b2)), b.w - 2 * dx);
                let upright = |a: usize, b2: usize| along(&mut (b.y + dy..=low - dy).map(|y| on(a, y) || on(b2, y)), b.h - 2 * dy);
                level(b.y, b.y + 1) > 0.5 && level(low, low - 1) > 0.85 && upright(b.x, b.x + 1) > 0.85 && upright(right, right - 1) > 0.85
            })
            .map(native)
            .collect();
        for (r, _) in fills {
            if !v.iter().any(|o| o.iou(r) > 0.8) {
                v.push(*r);
            }
        }
        v.sort_by(|a, b| b.area().total_cmp(&a.area()));
        v
    }

    /// The colour a text line stands on, and that of its letters: what differs from it the most, less the last few
    /// cells, which may be anything.
    pub fn ink(&self, r: &Rect) -> Option<(Colour, Colour)> {
        let r = r.scaled(1.0 / CELL);
        let ground = self.colour(&r.grow(self.k))?;
        let (x, y, w, h) = self.cells(&r)?;
        let mut v: Vec<(u32, Colour)> = (y..y + h)
            .flat_map(|b| (x..x + w).map(move |a| (a, b)))
            .map(|(a, b)| {
                let c = self.at(a as f32, b as f32);
                (apart(c, ground), c)
            })
            .collect();
        let i = v.len() * 97 / 100;
        let i = i.min(v.len() - 1);
        Some((ground, v.select_nth_unstable_by_key(i, |x| x.0).1 .1))
    }
}

/// A blob in native pixels.
pub(crate) fn native(b: &Blob) -> Rect {
    // an edge is marked on the cell before it
    Rect::new((b.x + 1) as f32, (b.y + 1) as f32, (b.w - 1) as f32, (b.h - 1) as f32).scaled(CELL)
}
