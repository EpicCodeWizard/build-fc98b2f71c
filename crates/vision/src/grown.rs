//! How a picture's content grew, turned and moved between two looks, for two fingers on a map or a photo.
//!
//! Small patches of the first picture are looked for in the second, each scaled and turned the way it was asked for, by more
//! and by less. The way on which most patches agree is then fitted through their places.

use phone::Planes;

use crate::geom::Rect;
use crate::plane::Plane;

/// Every point `p` went to `scale * turned(p) + shift`, in pixels of the picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grown {
    pub scale: f32,
    /// Clockwise as seen on the screen.
    pub degrees: f32,
    pub shift: (f32, f32),
}

impl Grown {
    const NOT: Grown = Grown { scale: 1.0, degrees: 0.0, shift: (0.0, 0.0) };

    fn turned(&self, (x, y): (f32, f32)) -> (f32, f32) {
        let (s, c) = self.degrees.to_radians().sin_cos();
        (self.scale * (c * x - s * y), self.scale * (s * x + c * y))
    }

    pub fn of(&self, p: (f32, f32)) -> (f32, f32) {
        let q = self.turned(p);
        (q.0 + self.shift.0, q.1 + self.shift.1)
    }

    /// The point that stayed where it was. None: it only moved, or not enough else to tell.
    pub fn about(&self) -> Option<(f32, f32)> {
        let (s, c) = self.degrees.to_radians().sin_cos();
        let (a, b) = (1.0 - self.scale * c, self.scale * s);
        let d = a * a + b * b;
        (d > 0.01).then(|| ((a * self.shift.0 - b * self.shift.1) / d, (b * self.shift.0 + a * self.shift.1) / d))
    }

    fn about_to(scale: f32, degrees: f32, p: (f32, f32)) -> Grown {
        let g = Grown { scale, degrees, shift: (0.0, 0.0) };
        let q = g.turned(p);
        Grown { shift: (p.0 - q.0, p.1 - q.1), ..g }
    }
}

struct Small {
    px: Vec<f32>,
    w: usize,
    h: usize,
}

impl Small {
    fn of(p: &Planes, n: usize) -> Option<Small> {
        let (v, w, h) = Plane::luma(p)?.shrink(n);
        Some(Small { px: v.into_iter().map(f32::from).collect(), w, h })
    }

    fn at(&self, x: f32, y: f32) -> Option<f32> {
        if x < 0.0 || y < 0.0 || x >= (self.w - 1) as f32 || y >= (self.h - 1) as f32 {
            return None;
        }
        let (i, j, fx, fy) = (x as usize, y as usize, x.fract(), y.fract());
        let v = |i: usize, j: usize| self.px[j * self.w + i];
        Some((v(i, j) * (1.0 - fx) + v(i + 1, j) * fx) * (1.0 - fy) + (v(i, j + 1) * (1.0 - fx) + v(i + 1, j + 1) * fx) * fy)
    }

    fn patch(&self, p: (f32, f32), half: i32, back: impl Fn(f32, f32) -> (f32, f32)) -> Option<Vec<f32>> {
        let mut v = Vec::with_capacity(((2 * half + 1) * (2 * half + 1)) as usize);
        for y in -half..=half {
            for x in -half..=half {
                let d = back(x as f32, y as f32);
                v.push(self.at(p.0 + d.0, p.1 + d.1)?);
            }
        }
        Some(v)
    }
}

/// The mean taken off, to length 1. None: too plain to be found again.
fn normal(mut v: Vec<f32>) -> Option<Vec<f32>> {
    let mean = v.iter().sum::<f32>() / v.len() as f32;
    v.iter_mut().for_each(|x| *x -= mean);
    let len = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if len < 5.0 * (v.len() as f32).sqrt() {
        return None;
    }
    v.iter_mut().for_each(|x| *x /= len);
    Some(v)
}

type Pair = ((f32, f32), (f32, f32));

/// Where the patches of `a` around `from` are in `b`, if it went about as `g` says, give or take `reach`.
fn found(a: &Small, b: &Small, from: &[(f32, f32)], g: Grown, half: i32, reach: i32) -> Vec<(Pair, f32)> {
    let undo = Grown { scale: 1.0 / g.scale, degrees: -g.degrees, shift: (0.0, 0.0) };
    let mut out = Vec::new();
    for p in from {
        let Some(t) = a.patch(*p, half, |x, y| undo.turned((x, y))).and_then(normal) else { continue };
        let q = g.of(*p);
        let (qx, qy) = (q.0.round() as i32, q.1.round() as i32);
        let mut best = (0.0f32, (0, 0));
        for y in qy - reach..=qy + reach {
            for x in qx - reach..=qx + reach {
                if x < half || y < half || x + half >= b.w as i32 || y + half >= b.h as i32 {
                    continue;
                }
                let (mut sum, mut sq, mut dot, mut i) = (0.0, 0.0, 0.0, 0);
                for v in y - half..=y + half {
                    let at = v as usize * b.w + (x - half) as usize;
                    for px in &b.px[at..at + (2 * half + 1) as usize] {
                        sum += px;
                        sq += px * px;
                        dot += px * t[i];
                        i += 1;
                    }
                }
                let var = sq - sum * sum / t.len() as f32;
                if var > 0.0 && dot / var.sqrt() > best.0 {
                    best = (dot / var.sqrt(), (x, y));
                }
            }
        }
        if best.0 > 0.75 {
            out.push(((*p, (best.1.0 as f32, best.1.1 as f32)), best.0));
        }
    }
    out
}

/// The similarity through these pairs, by least squares.
fn fit(v: &[Pair]) -> Option<Grown> {
    let n = v.len() as f32;
    let mean = |f: &dyn Fn(&Pair) -> f32| v.iter().map(f).sum::<f32>() / n;
    let (px, py, qx, qy) = (mean(&|p| p.0.0), mean(&|p| p.0.1), mean(&|p| p.1.0), mean(&|p| p.1.1));
    let (mut c, mut s, mut d) = (0.0, 0.0, 0.0);
    for ((x, y), (u, w)) in v {
        let (x, y, u, w) = (x - px, y - py, u - qx, w - qy);
        c += x * u + y * w;
        s += x * w - y * u;
        d += x * x + y * y;
    }
    // all on one spot say nothing
    if v.len() < 3 || d / n < 9.0 {
        return None;
    }
    let g = Grown { scale: c.hypot(s) / d, degrees: s.atan2(c).to_degrees(), shift: (0.0, 0.0) };
    let q = g.turned((px, py));
    Some(Grown { shift: (qx - q.0, qy - q.1), ..g })
}

/// Those that lie where `g` puts them.
fn agree(v: &[(Pair, f32)], g: &Grown, off: f32) -> Vec<Pair> {
    let near = |(p, q): &Pair| {
        let r = g.of(*p);
        (r.0 - q.0).hypot(r.1 - q.1) <= off
    };
    v.iter().map(|p| p.0).filter(near).collect()
}

/// The largest group that is moved by the same way against `g`.
fn together(v: &[(Pair, f32)], g: &Grown) -> (f32, Grown) {
    let away = |((p, q), s): &(Pair, f32)| {
        let r = g.of(*p);
        (q.0 - r.0, q.1 - r.1, *s)
    };
    let off: Vec<_> = v.iter().map(away).collect();
    let of = |o: &(f32, f32, f32)| off.iter().filter(|p| (p.0 - o.0).hypot(p.1 - o.1) <= 2.5).map(|p| p.2).sum::<f32>();
    let best = off.iter().map(|o| (of(o), *o)).max_by(|a, b| a.0.total_cmp(&b.0));
    best.map_or((0.0, *g), |(n, o)| (n, Grown { shift: (g.shift.0 + o.0, g.shift.1 + o.1), ..*g }))
}

/// Between `a` and `b`, by what stood in `area` of `a`. `asked`: how much it should have grown and turned, about which point.
/// None: too little of it can be found again to say.
pub fn grown(a: &Planes, b: &Planes, area: Rect, asked: (f32, f32), about: (f32, f32)) -> Option<Grown> {
    let k = crate::point_scale(a.width, a.height);
    // 4 points and 2 points to a pixel
    let (rough, fine) = ((4.0 * k).round().max(2.0) as usize, (2.0 * k).round().max(1.0) as usize);
    let (sa, sb) = (Small::of(a, rough)?, Small::of(b, rough)?);
    if (sa.w, sa.h) != (sb.w, sb.h) || sa.w < 24 || sa.h < 24 {
        return None;
    }
    let spots = |s: &Small, n: usize, step: usize, half: i32| {
        let n = n as f32;
        let mut v = Vec::new();
        for y in ((area.y / n) as usize..(area.bottom() / n) as usize).step_by(step) {
            for x in ((area.x / n) as usize..((area.x + area.w) / n) as usize).step_by(step) {
                let p = (x as f32, y as f32);
                if s.patch(p, half, |x, y| (x, y)).and_then(normal).is_some() {
                    v.push(p);
                }
            }
        }
        v
    };
    // a bar of the app stays where it is, and says nothing about what lies under it
    let moved = |p: &(f32, f32), a: &Small, b: &Small, half: i32| {
        let (Some(x), Some(y)) = (a.patch(*p, half, |x, y| (x, y)), b.patch(*p, half, |x, y| (x, y))) else { return true };
        x.iter().zip(&y).map(|(x, y)| (x - y).abs()).sum::<f32>() / x.len() as f32 > 3.0
    };
    let all = spots(&sa, rough, 6, 4);
    if all.len() < 6 {
        return None;
    }
    let some: Vec<_> = all.iter().copied().filter(|p| moved(p, &sa, &sb, 4)).collect();
    if some.len() * 10 < all.len() {
        return Some(Grown::NOT);
    }
    // what left the picture can't be found again
    let stays = |g: &Grown, from: &[(f32, f32)], b: &Small, edge: f32, most: usize| {
        let v: Vec<_> = from.iter().copied().filter(|p| { let q = g.of(*p); q.0 > edge && q.1 > edge && q.0 < b.w as f32 - 1.0 - edge && q.1 < b.h as f32 - 1.0 - edge }).collect();
        let step = v.len().div_ceil(most).max(1);
        v.into_iter().step_by(step).collect::<Vec<_>>()
    };
    let (ln, deg) = (asked.0.ln(), asked.1);
    let parts = ((ln.abs() / 0.08).max(deg.abs() / 6.0) * 1.25).ceil().max(1.0) as i32;
    let c = (about.0 / rough as f32, about.1 / rough as f32);
    let mut best = (0.0, Grown::NOT);
    // both together, or an app that knows only one of them
    for (a1, a2) in [(1.0, 1.0), (1.0, 0.0), (0.0, 1.0)] {
        if (a1 == 0.0 || a2 == 0.0) && (ln == 0.0 || deg == 0.0) {
            continue;
        }
        for i in -1..=parts {
            let f = 1.25 * i as f32 / parts as f32;
            let g = Grown::about_to((ln * f * a1).exp(), deg * f * a2, c);
            let t = together(&found(&sa, &sb, &stays(&g, &some, &sb, 0.0, 32), g, 4, 14), &g);
            if t.0 > best.0 {
                best = t;
            }
        }
    }
    let up = |g: Grown, k: f32| Grown { shift: (g.shift.0 * k, g.shift.1 * k), ..g };
    let mut g = up(best.1, rough as f32 / fine as f32);
    let (sa, sb) = (Small::of(a, fine)?, Small::of(b, fine)?);
    let all = spots(&sa, fine, 9, 7);
    let some: Vec<_> = all.iter().copied().filter(|p| moved(p, &sa, &sb, 7)).collect();
    let mut sure = false;
    for (reach, off) in [(7, 6.0), (4, 3.5), (3, 2.8)] {
        let from = stays(&g, &some, &sb, 8.0, 70);
        let good = agree(&found(&sa, &sb, &from, g, 7, reach), &g, off);
        sure = good.len() >= 6 && good.len() * 3 >= from.len();
        g = fit(&good)?;
    }
    sure.then(|| up(g, fine as f32))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synth::Pic;

    const SIZE: (usize, usize) = (590, 1280);

    /// A drawing without repetition, seen through `g`.
    fn map(g: Grown, bar: bool) -> Pic {
        let mut p = Pic::new(SIZE.0, SIZE.1, 235);
        let mut seed = 7u32;
        let mut next = |n: f32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1 << 24) as f32 * n
        };
        for _ in 0..420 {
            let (x, y, side, luma) = (next(1400.0) - 400.0, next(2200.0) - 450.0, 8.0 + next(46.0), 20.0 + next(180.0));
            let q = g.of((x, y));
            p.round(q.0, q.1, side * g.scale, side * g.scale / 2.0, luma, 1.0);
        }
        if bar {
            p.rect(0, 0, SIZE.0, 120, 250);
            (0..12).for_each(|i| p.rect(30 + i * 45, 50, 20, 30, 40));
        }
        p
    }

    fn see(g: Grown, asked: (f32, f32), about: (f32, f32)) -> Option<Grown> {
        let (a, b) = (map(Grown::NOT, true), map(g, true));
        grown(&a.planes(), &b.planes(), Rect::new(40.0, 160.0, 510.0, 960.0), asked, about)
    }

    #[test]
    fn it_measures_growth_turn_and_the_point_that_stayed() {
        let c = (300.0, 700.0);
        for (s, d) in [(2.0, 0.0), (0.5, 0.0), (1.4, 0.0), (3.0, 0.0), (1.0, 40.0), (1.5, -30.0)] {
            let g = see(Grown::about_to(s, d, c), (s, d), c).unwrap_or_else(|| panic!("{s} {d}"));
            assert!((g.scale / s).ln().abs() < 0.03 && (g.degrees - d).abs() < 1.5, "{s} {d}: {g:?}");
            let at = g.about().unwrap();
            assert!((at.0 - c.0).hypot(at.1 - c.1) < 12.0, "{s} {d}: {at:?}");
        }
    }

    #[test]
    fn it_says_what_came_and_not_what_was_asked() {
        let c = (300.0, 700.0);
        // less than asked, about another point, and an app that doesn't turn
        let g = see(Grown::about_to(1.5, 0.0, (220.0, 620.0)), (2.0, 0.0), c).unwrap();
        let at = g.about().unwrap();
        assert!((g.scale - 1.5).abs() < 0.05 && (at.0 - 220.0).hypot(at.1 - 620.0) < 16.0, "{g:?} {at:?}");
        let g = see(Grown::about_to(1.6, 0.0, c), (1.6, 45.0), c).unwrap();
        assert!((g.scale - 1.6).abs() < 0.05 && g.degrees.abs() < 1.5, "{g:?}");
        // it only moved
        let g = see(Grown { shift: (-60.0, 0.0), ..Grown::NOT }, (1.0, 0.0), c).unwrap();
        assert!((g.shift.0 + 60.0).abs() < 4.0 && g.about().is_none(), "{g:?}");
        assert_eq!(see(Grown::NOT, (2.0, 0.0), c), Some(Grown::NOT));
    }

    #[test]
    fn another_picture_or_a_plain_one_is_no_answer() {
        let (a, mut b) = (map(Grown::NOT, false), Pic::new(SIZE.0, SIZE.1, 200));
        let area = Rect::new(40.0, 160.0, 510.0, 960.0);
        let ask = |a: &Pic, b: &Pic| grown(&a.planes(), &b.planes(), area, (2.0, 0.0), (300.0, 700.0));
        assert_eq!(ask(&b, &a), None);
        (0..18).for_each(|i| b.rect(40, 100 + i * 60, 400, 14, 30));
        assert_eq!(ask(&a, &b), None);
    }
}
