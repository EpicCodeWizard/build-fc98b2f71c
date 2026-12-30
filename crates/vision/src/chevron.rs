//! The arrow that leads a page back: an angle with thin, straight legs, with or without a shaft, a word or a ring.

use crate::blobs::{blobs, Blob};
use crate::geom::point_scale;
use crate::plane::Plane;
use crate::{Planes, Rect};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Chevron {
    pub bounds: Rect,
    /// Points left, else right.
    pub left: bool,
}

/// In points. iOS draws it 17 to 22 high; the small one in the status bar, which leads to another app, has about 9.
const HIGH: (f32, f32) = (13.0, 27.0);
/// How far a leg may stray from a straight line, as a part of the arrow's height.
const STRAY: f32 = 0.055;

/// All arrows in `area`, left to right.
pub fn arrows(p: &Planes, area: Rect) -> Vec<Chevron> {
    let k = point_scale(p.width, p.height);
    let mut out: Vec<Chevron> = Vec::new();
    let Some(plane) = Plane::luma(p) else { return out };
    let Some((x0, y0, w, h)) = area.pixels(plane.w, plane.h) else { return out };
    let Some(cut) = plane.crop(x0, y0, w, h) else { return out };
    let ground = ground(&cut, k);
    for dark in [true, false] {
        for least in [90, 45] {
            let mut mask = vec![0u8; w * h];
            for y in 0..h {
                let (row, g) = (cut.row(y), &ground[y * w..][..w]);
                for ((m, &v), &g) in mask[y * w..][..w].iter_mut().zip(row).zip(g) {
                    *m = (if dark { g.saturating_sub(v) } else { v.saturating_sub(g) } > least) as u8;
                }
            }
            let copy = mask.clone();
            for b in blobs(&mut mask, w) {
                let high = b.h as f32 / k;
                if !(HIGH.0..=HIGH.1).contains(&high) || b.w as f32 > 1.3 * b.h as f32 || (b.w as f32) < 0.35 * b.h as f32 {
                    continue;
                }
                let bounds = Rect::new((x0 + b.x) as f32, (y0 + b.y) as f32, b.w as f32, b.h as f32);
                if out.iter().any(|a| a.bounds.iou(&bounds) > 0.3) {
                    continue;
                }
                if let Some(left) = angle(&copy, w, &b) {
                    out.push(Chevron { bounds, left });
                }
            }
        }
    }
    out.sort_by(|a, b| a.bounds.x.total_cmp(&b.bounds.x));
    out
}

/// What lies around each pixel: the middle value of a window wider than any stroke.
fn ground(p: &Plane, k: f32) -> Vec<u8> {
    let cell = (4.0 * k) as usize;
    let (cw, ch) = (p.w.div_ceil(cell), p.h.div_ceil(cell));
    let mut mid = vec![0u8; cw * ch];
    let mut px = Vec::new();
    for cy in 0..ch {
        for cx in 0..cw {
            px.clear();
            let (from_y, to_y) = ((cy * cell).saturating_sub(3 * cell), ((cy + 4) * cell).min(p.h));
            let (from_x, to_x) = ((cx * cell).saturating_sub(3 * cell), ((cx + 4) * cell).min(p.w));
            for y in (from_y..to_y).step_by(3) {
                px.extend(p.row(y)[from_x..to_x].iter().step_by(3));
            }
            let n = px.len() / 2;
            mid[cy * cw + cx] = *px.select_nth_unstable(n).1;
        }
    }
    (0..p.w * p.h).map(|i| mid[i / p.w / cell * cw + i % p.w / cell]).collect()
}

/// `Some(true)`: an angle that points left.
fn angle(mask: &[u8], w: usize, b: &Blob) -> Option<bool> {
    let rows: Vec<(f32, f32, f32)> = (b.y..b.y + b.h)
        .map(|y| {
            let r = &mask[y * w + b.x..][..b.w];
            let first = r.iter().position(|v| *v != 0)? as f32;
            let last = r.iter().rposition(|v| *v != 0)? as f32 + 1.0;
            Some((first, last, r.iter().filter(|v| **v != 0).count() as f32))
        })
        .collect::<Option<_>>()?;
    let legs = |left: bool| {
        let h = b.h as f32;
        let mid = (h - 1.0) / 2.0;
        // the outer side of the angle; its tip is round, and so are the ends
        let edge = |i: usize| if left { rows[i].0 } else { b.w as f32 - rows[i].1 };
        let inner = |i: usize| if left { b.w as f32 - rows[i].1 } else { rows[i].0 };
        let used: Vec<usize> = (0..b.h).filter(|&i| ((i as f32 - mid).abs() / h) > 0.12 && ((i as f32 - mid).abs() / h) < 0.44).collect();
        let away = |i: usize| (i as f32 - mid).abs();
        let n = used.len() as f32;
        let (sx, sy) = used.iter().fold((0.0, 0.0), |(x, y), &i| (x + away(i) / n, y + edge(i) / n));
        let (sxy, sxx) = used.iter().fold((0.0, 0.0), |(p, q), &i| (p + (away(i) - sx) * (edge(i) - sy), q + (away(i) - sx).powi(2)));
        let slope = sxy / sxx;
        let stray = used.iter().map(|&i| (edge(i) - sy - slope * (away(i) - sx)).abs()).fold(0.0, f32::max);
        // an arc is flat at its tip and gets steeper
        let mean = |from: f32, to: f32| {
            let v: Vec<f32> = used.iter().filter(|&&i| (from..to).contains(&(away(i) / h))).map(|&i| edge(i)).collect();
            v.iter().sum::<f32>() / v.len().max(1) as f32
        };
        let (near, middle, far) = (mean(0.12, 0.2), mean(0.24, 0.32), mean(0.36, 0.44));
        let straight = near > 0.07 * h && (0.6..1.65).contains(&((far - middle) / (middle - near)));
        // both ends as far out as each other, and the tip in the middle
        let even = (edge(1) - edge(b.h - 2)).abs() < 0.12 * h;
        // thin legs with nothing between: a triangle is full, a letter has a stem
        let thin = used.iter().all(|&i| rows[i].2 < 0.36 * h) && used.iter().all(|&i| rows[i].1 - rows[i].0 - rows[i].2 < 1.5);
        let tip = (0..b.h).min_by(|&i, &j| edge(i).total_cmp(&edge(j)).then(away(i).total_cmp(&away(j)))).is_some_and(|i| away(i) < 0.12 * h);
        // the legs end in the open: nothing of the shape goes on behind them, but for a shaft in the middle
        let open = used.iter().filter(|&&i| away(i) < 0.3 * h).all(|&i| inner(i) > 0.08 * h);
        (used.len() >= 8 && (0.55..1.45).contains(&slope) && stray <= (STRAY * h).max(1.2) && straight && even && thin && tip && open).then_some(())
    };
    legs(true).map(|_| true).or_else(|| legs(false).map(|_| false))
}

/// A label drawn in red, as iOS draws what deletes or signs out. Other apps can do it otherwise.
pub fn is_red(p: &Planes, area: Rect) -> bool {
    let Some([u, v]) = Plane::chroma(p) else { return false };
    let Some((x, y, w, h)) = area.scaled(0.5).pixels(u.w, u.h) else { return false };
    let (Some(u), Some(v)) = (u.crop(x, y, w, h), v.crop(x, y, w, h)) else { return false };
    let (mut red, mut other) = (0, 0);
    for r in 0..h {
        for (&u, &v) in u.row(r).iter().zip(v.row(r)) {
            red += (v > 165 && (75..135).contains(&u)) as usize;
            other += (v < 110 || u > 150 || u < 70) as usize;
        }
    }
    red * 25 > w * h && red > 4 * other && red * 5 < w * h * 4
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synth::Pic;

    /// Draws strokes with round ends, softly.
    fn strokes(p: &mut Pic, v: &[[f32; 4]], thick: f32, luma: f32) {
        let (x0, x1) = v.iter().fold((f32::MAX, 0.0f32), |a, s| (a.0.min(s[0]).min(s[2]), a.1.max(s[0]).max(s[2])));
        let (y0, y1) = v.iter().fold((f32::MAX, 0.0f32), |a, s| (a.0.min(s[1]).min(s[3]), a.1.max(s[1]).max(s[3])));
        for y in (y0 - thick) as usize..=(y1 + thick) as usize {
            for x in (x0 - thick) as usize..=(x1 + thick) as usize {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let d = v
                    .iter()
                    .map(|s| {
                        let (dx, dy) = (s[2] - s[0], s[3] - s[1]);
                        let t = (((px - s[0]) * dx + (py - s[1]) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
                        (px - s[0] - t * dx).hypot(py - s[1] - t * dy)
                    })
                    .fold(f32::MAX, f32::min);
                let a = (thick / 2.0 - d + 0.5).clamp(0.0, 1.0);
                let o = &mut p.y[y * p.w + x];
                *o = (*o as f32 * (1.0 - a) + luma * a) as u8;
            }
        }
    }

    fn chevron(x: f32, y: f32, h: f32, left: bool) -> Vec<[f32; 4]> {
        let (tip, end) = if left { (x, x + h * 0.52) } else { (x + h * 0.52, x) };
        vec![[end, y - h / 2.0, tip, y], [tip, y, end, y + h / 2.0]]
    }

    /// Only as high as it takes for the width to be the shorter side.
    const PHONES: [(usize, usize, f32); 3] = [(750, 760, 2.0), (1080, 1090, 2.88), (1284, 1290, 3.0)];

    fn seen(p: &Pic) -> Vec<Chevron> {
        arrows(&p.planes(), Rect::new(0.0, 0.0, p.w as f32, p.w as f32 * 0.28))
    }

    #[test]
    fn finds_the_arrow_in_every_look() {
        for (w, h, k) in PHONES {
            for (paper, ink) in [(255.0, 0.0), (0.0, 255.0), (242.0, 110.0), (28.0, 130.0), (120.0, 255.0)] {
                for (left, high) in [(true, 17.0), (false, 17.0), (true, 21.0), (true, 14.0)] {
                    for thick in [2.0, 2.8] {
                        for ring in [None, Some(12.0), Some(-30.0)] {
                            let mut p = Pic::new(w, h, paper as u8);
                            let (x, y) = (if left { 20.0 * k } else { w as f32 - 30.0 * k }, 75.0 * k);
                            if let Some(d) = ring {
                                p.round(x + 5.0 * k, y, 44.0 * k, 22.0 * k, (paper + d as f32).clamp(0.0, 255.0), 1.0);
                            }
                            strokes(&mut p, &chevron(x, y, high * k, left), thick * k, ink);
                            let v = seen(&p);
                            assert!(v.len() == 1 && v[0].left == left, "{w} paper {paper} high {high} thick {thick} ring {ring:?} left {left}: {v:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn an_arrow_with_a_shaft_counts() {
        for (w, h, k) in PHONES {
            let mut p = Pic::new(w, h, 255);
            let (x, y, s) = (20.0 * k, 75.0 * k, 16.0 * k);
            strokes(&mut p, &[[x + s / 2.0, y - s / 2.0, x, y], [x, y, x + s / 2.0, y + s / 2.0], [x, y, x + s, y]], 2.0 * k, 0.0);
            assert!(matches!(seen(&p)[..], [Chevron { left: true, .. }]), "{w}");
        }
    }

    #[test]
    fn other_shapes_are_no_arrows() {
        for (w, h, k) in PHONES {
            for (paper, ink) in [(255u8, 0.0f32), (0, 255.0)] {
                let s = 17.0 * k;
                let (x, y) = (40.0 * k, 75.0 * k);
                let (l, r, t, b) = (x, x + s * 0.6, y - s / 2.0, y + s / 2.0);
                let arc = |from: f32, to: f32, rx: f32| {
                    (0..12)
                        .map(|i| {
                            let a = |i: f32| (from + (to - from) * i / 12.0).to_radians();
                            let q = |i: f32| (x + s / 2.0 + rx * a(i).cos(), y - s / 2.0 * a(i).sin());
                            let (m, n) = (q(i as f32), q(i as f32 + 1.0));
                            [m.0, m.1, n.0, n.1]
                        })
                        .collect::<Vec<_>>()
                };
                let shapes: Vec<(&str, Vec<[f32; 4]>)> = vec![
                    ("X", vec![[l, t, r + 6.0 * k, b], [l, b, r + 6.0 * k, t]]),
                    ("K", vec![[l, t, l, b], [r, t, l, y], [l, y, r, b]]),
                    ("C", arc(50.0, 310.0, s / 2.0)),
                    ("(", arc(110.0, 250.0, s / 2.0)),
                    ("O", arc(0.0, 360.0, s / 2.0)),
                    ("Z", vec![[l, t, r, t], [r, t, l, b], [l, b, r, b]]),
                    ("/", vec![[r, t, l, b]]),
                    ("E", vec![[l, t, l, b], [l, t, r, t], [l, y, r, y], [l, b, r, b]]),
                    ("+", vec![[x, y, x + s, y], [x + s / 2.0, t, x + s / 2.0, b]]),
                    ("V", vec![[l, t, x + s * 0.4, b], [x + s * 0.4, b, x + s * 0.8, t]]),
                    ("^", vec![[l, y + 4.0 * k, x + s * 0.5, y - 4.0 * k], [x + s * 0.5, y - 4.0 * k, x + s, y + 4.0 * k]]),
                    ("menu", vec![[l, t, x + s, t], [l, y, x + s, y], [l, b, x + s, b]]),
                    ("tick", vec![[l, y, x + s * 0.35, b], [x + s * 0.35, b, x + s, t]]),
                    ("small", chevron(x, y, 9.0 * k, true)),
                    ("large", chevron(x, y, 40.0 * k, true)),
                ];
                for (name, v) in shapes {
                    let mut p = Pic::new(w, h, paper);
                    strokes(&mut p, &v, 2.2 * k, ink);
                    assert_eq!(seen(&p), [], "{name} on {paper}, {w}");
                }
                // full triangles, as beside the name of another app or on a player
                for left in [true, false] {
                    let mut p = Pic::new(w, h, paper);
                    for i in 0..s as usize {
                        let far = ((i as f32 - s / 2.0).abs() * 1.6) as usize;
                        let n = (s * 0.8) as usize;
                        if far < n {
                            p.rect(x as usize + if left { far } else { 0 }, t as usize + i, n - far, 1, ink as u8);
                        }
                    }
                    assert_eq!(seen(&p), [], "triangle {left}");
                }
            }
        }
    }

    #[test]
    fn red_ink_is_told_from_other_colours() {
        let ink = |u: u8, v: u8, share: usize| {
            let mut p = Pic::new(750, 760, 235);
            let c = 375;
            for y in 50..67 {
                for x in 20..80 {
                    if (x + y) % 10 < share {
                        (p.u[y * c + x], p.v[y * c + x]) = (u, v);
                    }
                }
            }
            is_red(&p.planes(), Rect::new(40.0, 100.0, 120.0, 34.0))
        };
        // iOS's red; its blue, orange, green and black; a red button with white words
        assert!(ink(102, 224, 3));
        assert!(!ink(200, 60, 3) && !ink(36, 193, 3) && !ink(80, 70, 3) && !ink(128, 128, 3));
        assert!(!ink(102, 224, 10));
        assert!(!is_red(&Pic::new(750, 760, 0).planes(), Rect::new(f32::NAN, -5.0, 1e9, 0.0)));
    }

    #[test]
    fn noise_and_broken_pictures_give_nothing() {
        let mut r = crate::synth::Rng(77);
        for _ in 0..40 {
            let mut p = Pic::new(750, 1334, 0);
            p.y.iter_mut().for_each(|v| *v = r.next() as u8);
            assert_eq!(seen(&p), []);
        }
        let p = Pic::new(750, 1334, 9);
        assert_eq!(arrows(&Planes { y: &p.y[..100], ..p.planes() }, Rect::new(0.0, 0.0, 750.0, 300.0)), []);
        assert_eq!(arrows(&p.planes(), Rect::new(f32::NAN, 0.0, -4.0, 1e9)), []);
        assert_eq!(arrows(&p.planes(), Rect::new(0.0, 0.0, 3.0, 3.0)), []);
    }
}
