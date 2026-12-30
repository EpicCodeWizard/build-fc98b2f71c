//! Which parts of a picture to read side by side.

use crate::plane::Plane;

/// A cut may slice a line of text; this many points are then read twice.
const OVERLAP: f32 = 30.0;
/// The lowest band worth its own read, in points.
const LOWEST: f32 = 54.0;

pub(super) struct Band {
    pub y: usize,
    pub w: usize,
    pub h: usize,
    /// The edge above or below may go through text.
    pub torn_top: bool,
    pub torn_bottom: bool,
}

/// Splits rows into about `n` bands, cutting where nothing is drawn if it can.
pub(super) fn bands(p: &Plane, n: usize, scale: f32) -> Vec<Band> {
    let n = n.min(p.h / (LOWEST * scale) as usize).max(1);
    let half = (OVERLAP * scale / 2.0) as usize;
    let mut cuts = vec![(0, true)];
    for i in 1..n {
        let ideal = p.h * i / n;
        let reach = p.h / n / 3;
        cuts.push(quiet(p, ideal - reach, ideal + reach));
    }
    cuts.push((p.h, true));
    cuts.windows(2)
        .map(|c| {
            let ((a, clean_a), (b, clean_b)) = (c[0], c[1]);
            let y = if clean_a { a } else { a.saturating_sub(half) };
            let end = if clean_b { b } else { (b + half).min(p.h) };
            Band { y, w: p.w, h: end - y, torn_top: !clean_a, torn_bottom: !clean_b }
        })
        .collect()
}

/// The middle of the emptiest run of rows in `from..to`, and whether it is empty enough to cut.
fn quiet(p: &Plane, from: usize, to: usize) -> (usize, bool) {
    const STEP: usize = 2;
    const RUN: usize = 6;
    let busy: Vec<u32> = (from..to)
        .step_by(STEP)
        .map(|y| {
            let r = p.row(y);
            r.iter().zip(&r[1..]).map(|(a, b)| (a.abs_diff(*b) > 20) as u32).sum()
        })
        .collect();
    let mid = busy.len() / 2;
    let best = (0..busy.len().saturating_sub(RUN - 1)).min_by_key(|&i| (busy[i..i + RUN].iter().max().copied(), i.abs_diff(mid))).unwrap_or(mid);
    let worst = busy.iter().skip(best).take(RUN).max().copied().unwrap_or(u32::MAX);
    // the sides of a card or a picture cross the row; text has more edges than that
    (from + (best + RUN / 2) * STEP, worst <= 6)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synth::{Pic, Rng};

    #[test]
    fn cuts_fall_between_lines() {
        let mut p = Pic::new(1284, 2778, 255);
        let mut r = Rng(1);
        for i in 0..27 {
            for y in 30 + i * 100..70 + i * 100 {
                (100..900).for_each(|x| p.y[y * 1284 + x] = r.next() as u8);
            }
        }
        let pl = Plane::luma(&p.planes()).unwrap();
        let b = bands(&pl, 6, 3.0);
        assert_eq!(b.len(), 6);
        assert_eq!((b[0].y, b[5].y + b[5].h), (0, 2778));
        for w in b.windows(2) {
            assert_eq!(w[0].y + w[0].h, w[1].y);
            assert!(!w[1].torn_top && !(28..=72).contains(&(w[1].y % 100)), "{}", w[1].y);
        }
    }

    #[test]
    fn a_busy_picture_overlaps() {
        let mut p = Pic::new(400, 1200, 0);
        let mut r = Rng(9);
        p.y.iter_mut().for_each(|v| *v = r.next() as u8);
        let pl = Plane::luma(&p.planes()).unwrap();
        let b = bands(&pl, 3, 3.0);
        assert!(b.windows(2).all(|w| w[0].y + w[0].h > w[1].y && w[0].torn_bottom && w[1].torn_top));
        assert_eq!(bands(&Plane::luma(&Pic::new(5, 3, 0).planes()).unwrap(), 9, 2.0).len(), 1);
    }
}
