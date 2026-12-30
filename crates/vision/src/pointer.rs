use crate::blobs::{blobs, Blob};
use crate::geom::{point_scale, shape_step};
use crate::plane::Plane;
use crate::{Planes, Rect};

/// The disc across, in points: 19 measured on one phone. The range is a guess that leaves room
/// for Display Zoom and for edges lost in the background.
const DISC: (f32, f32) = (14.0, 29.0);
/// The AssistiveTouch button across, in points. A guess, not measured on a phone.
const BUTTON: (f32, f32) = (43.0, 86.0);
const DELTA: u8 = 5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Disc {
    pub center: (f32, f32),
    pub diameter: f32,
    /// 0 to 1: how round and even the change is.
    pub score: f32,
}

struct Change {
    /// Native pixels per compared one.
    n: usize,
    a: Vec<u8>,
    b: Vec<u8>,
    w: usize,
    h: usize,
    blobs: Vec<Blob>,
}

/// What differs between two pictures of one size, inside `area`.
fn change(before: &Planes, after: &Planes, area: Option<Rect>) -> Option<Change> {
    let (a, b) = (Plane::luma(before)?, Plane::luma(after)?);
    if (a.w, a.h) != (b.w, b.h) {
        return None;
    }
    let n = shape_step(point_scale(after.width, after.height));
    let ((a, w, h), (b, ..)) = (a.shrink(n), b.shrink(n));
    let mut mask: Vec<u8> = a.iter().zip(&b).map(|(x, y)| (x.abs_diff(*y) > DELTA) as u8).collect();
    if let Some(r) = area {
        let (x, y, rw, rh) = r.scaled(1.0 / n as f32).pixels(w, h)?;
        for (i, row) in mask.chunks_exact_mut(w).enumerate() {
            if i < y || i >= y + rh {
                row.fill(0);
            } else {
                row[..x].fill(0);
                row[x + rw..].fill(0);
            }
        }
    }
    let blobs = blobs(&mut mask, w);
    Some(Change { n, a, b, w, h, blobs })
}

/// How strong a circle's outline is in `px`: the mean step across it, from inside to outside.
fn ring(px: &[u8], w: usize, h: usize, c: (f32, f32), r: f32) -> f32 {
    let at = |d: f32, t: f32| {
        let (x, y) = (c.0 + d * t.cos(), c.1 + d * t.sin());
        (x >= 0.0 && y >= 0.0 && (x as usize) < w && (y as usize) < h).then(|| px[y as usize * w + x as usize] as f32)
    };
    let (mut s, mut n) = (0.0, 0);
    for i in 0..32 {
        let t = i as f32 * std::f32::consts::TAU / 32.0;
        if let (Some(i), Some(o)) = (at(r - 1.5, t), at(r + 1.5, t)) {
            s += i - o;
            n += 1;
        }
    }
    if n < 12 { 0.0 } else { (s / n as f32).abs() }
}

/// How uneven a disc's inside is.
fn spread(px: &[u8], w: usize, h: usize, c: (f32, f32), r: f32) -> f32 {
    let (x0, y0) = ((c.0 - r).max(0.0) as usize, (c.1 - r).max(0.0) as usize);
    let (mut s, mut sq, mut n) = (0.0, 0.0, 0.0f32);
    for y in y0..((c.1 + r) as usize + 1).min(h) {
        for x in x0..((c.0 + r) as usize + 1).min(w) {
            if (x as f32 + 0.5 - c.0).hypot(y as f32 + 0.5 - c.1) < r {
                let v = px[y * w + x] as f32;
                (s, sq, n) = (s + v, sq + v * v, n + 1.0);
            }
        }
    }
    let n = n.max(1.0);
    (sq / n - (s / n).powi(2)).max(0.0).sqrt()
}

/// Whether the disc is in `b` rather than in `a`.
fn arrived(a: &[u8], b: &[u8], w: usize, h: usize, c: (f32, f32), r: f32) -> bool {
    // over text, the translucent disc lowers the contrast; over nothing, its own outline shows
    let (old, new) = (spread(a, w, h, c, 0.8 * r), spread(b, w, h, c, 0.8 * r));
    if old.max(new) > 6.0 && (old.min(new) < 0.85 * old.max(new)) {
        return new < old;
    }
    ring(b, w, h, c, r) > ring(a, w, h, c, r) + 1.0
}

/// The pointer in `after`, seen because it isn't there in `before`. Works when it moved between
/// the two and when it had been hidden. `near` limits the search to `(place, radius)`.
pub fn find_pointer(before: &Planes, after: &Planes, near: Option<((f32, f32), f32)>) -> Option<Disc> {
    let area = near.map(|((x, y), r)| Rect::new(x - r, y - r, 2.0 * r, 2.0 * r));
    let c = change(before, after, area)?;
    let (n, k) = (c.n, point_scale(after.width, after.height));
    let (least, most) = (DISC.0 * k, DISC.1 * k);
    let mut best: Option<Disc> = None;
    for b in &c.blobs {
        let (w, h) = ((b.w * n) as f32, (b.h * n) as f32);
        // at a screen edge only half of it shows
        let cut = b.x == 0 || b.y == 0 || b.x + b.w >= c.w || b.y + b.h >= c.h;
        let (long, thin) = (w.max(h), w.min(h));
        if long < least || long > most || thin < long * if cut { 0.4 } else { 0.8 } {
            continue;
        }
        let r = long / 2.0 / n as f32;
        // for a cut disc the centre is further out than the middle of what shows
        let mid = |p: usize, len: usize, all: usize, size: f32| {
            let m = p as f32 + len as f32 / 2.0;
            if size >= long * 0.95 { m } else if p == 0 { len as f32 - r } else if p + len >= all { p as f32 + r } else { m }
        };
        let at = (mid(b.x, b.w, c.w, w), mid(b.y, b.h, c.h, h));
        if !arrived(&c.a, &c.b, c.w, c.h, at, r) {
            continue;
        }
        let fill = b.count as f32 / (b.w * b.h) as f32;
        let round = if cut { 0.8 } else { 1.0 - (fill - std::f32::consts::FRAC_PI_4).abs() / 0.35 };
        let score = (round * (thin / long).max(if cut { 0.8 } else { 0.0 })).clamp(0.0, 1.0);
        if score < 0.5 || best.is_some_and(|d| d.score >= score) {
            continue;
        }
        best = Some(Disc { center: (at.0 * n as f32, at.1 * n as f32), diameter: long, score });
    }
    best
}

/// AssistiveTouch's floating button in `after`, from a picture `before` it showed up or moved.
/// It is a dark rounded square with a light disc in the middle.
pub fn find_assistive_button(before: &Planes, after: &Planes) -> Option<Rect> {
    let c = change(before, after, None)?;
    let (n, k) = (c.n, point_scale(after.width, after.height));
    let mut best: Option<(f32, Rect)> = None;
    for b in &c.blobs {
        let (w, h) = ((b.w * n) as f32, (b.h * n) as f32);
        let (long, thin) = (w.max(h), w.min(h));
        let fill = b.count as f32 / (b.w * b.h) as f32;
        if long < BUTTON.0 * k || long > BUTTON.1 * k || thin < 0.85 * long || fill < 0.6 {
            continue;
        }
        let mean = |px: &[u8], from: f32, to: f32| {
            let (cx, cy, r) = (b.x as f32 + b.w as f32 / 2.0, b.y as f32 + b.h as f32 / 2.0, long / 2.0 / n as f32);
            let (mut s, mut n) = (0.0, 0);
            for y in b.y..b.y + b.h {
                for x in b.x..b.x + b.w {
                    let d = (x as f32 + 0.5 - cx).hypot(y as f32 + 0.5 - cy) / r;
                    if d >= from && d < to {
                        s += px[y * c.w + x] as f32;
                        n += 1;
                    }
                }
            }
            s / (n as f32).max(1.0)
        };
        let disc = |px: &[u8]| mean(px, 0.0, 0.35) - mean(px, 0.8, 0.95);
        let (new, old) = (disc(&c.b), disc(&c.a));
        if new > 25.0 && new > old + 15.0 && best.is_none_or(|x| new > x.0) {
            best = Some((new, Rect::new((b.x * n) as f32, (b.y * n) as f32, w, h)));
        }
    }
    best.map(|b| b.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synth::Pic;

    /// `k` pixels a point.
    fn screen(w: usize, h: usize, k: usize, luma: u8) -> Pic {
        let mut p = Pic::new(w, h, luma);
        for y in (100 * k..h).step_by(43 * k) {
            p.rect(20 * k, y, 166 * k, 12 * k, 255 - luma);
            p.rect(0, y + 27 * k, w, 1, 128);
        }
        p
    }

    /// `at` in points.
    fn with(size: (usize, usize, usize), luma: u8, at: Option<(f32, f32)>) -> Pic {
        let (w, h, k) = size;
        let mut p = screen(w, h, k, luma);
        if let Some((x, y)) = at {
            let k = k as f32;
            p.round(x * k, y * k, 19.0 * k, 9.5 * k, 128.0, 0.55);
        }
        p
    }

    const BIG: (usize, usize, usize) = (1284, 2778, 3);
    const SIZES: [(usize, usize, usize); 5] = [BIG, (750, 1334, 2), (1179, 2556, 3), (2778, 1284, 3), (1334, 750, 2)];

    #[test]
    fn finds_the_disc_where_it_went() {
        for size in SIZES {
            let k = size.2 as f32;
            for luma in [255, 0, 28, 242] {
                for (from, to) in [(None, (210.0, 300.0)), (Some((66.0, 105.0)), (300.0, 250.0)), (Some((300.0, 250.0)), (50.0, 106.0))] {
                    let d = find_pointer(&with(size, luma, from).planes(), &with(size, luma, Some(to)).planes(), None).unwrap_or_else(|| panic!("{size:?} {luma} {to:?}"));
                    assert!((d.center.0 / k - to.0).hypot(d.center.1 / k - to.1) < 1.7 && (d.diameter / k - 19.0).abs() < 3.0, "{size:?} {luma} {d:?} {to:?}");
                }
            }
        }
    }

    #[test]
    fn half_off_the_edge() {
        let d = find_pointer(&with(BIG, 255, None).planes(), &with(BIG, 255, Some((428.0, 500.0))).planes(), None).unwrap();
        assert!((d.center.0 - 1284.0).abs() < 8.0 && (d.center.1 - 1500.0).abs() < 5.0, "{d:?}");
    }

    #[test]
    fn not_fooled() {
        let (a, mut b) = (with(BIG, 255, None), with(BIG, 255, None));
        assert!(find_pointer(&a.planes(), &a.planes(), None).is_none());
        b.rect(700, 700, 60, 60, 0);
        b.rect(100, 2000, 300, 57, 90);
        assert!(find_pointer(&a.planes(), &b.planes(), None).is_none_or(|d| d.score < 0.6));
        let c = with(BIG, 255, Some((300.0, 300.0)));
        assert!(find_pointer(&a.planes(), &c.planes(), Some(((300.0, 300.0), 200.0))).is_none());
        assert!(find_pointer(&a.planes(), &c.planes(), Some(((880.0, 880.0), 200.0))).is_some());
        assert!(find_pointer(&a.planes(), &Pic::new(100, 100, 0).planes(), None).is_none());
        // gone, not arrived
        assert!(find_pointer(&c.planes(), &a.planes(), None).is_none());
    }

    #[test]
    fn assistive_button() {
        for (w, h, k) in SIZES {
            let kf = k as f32;
            let put = |luma, x: f32, y: f32| {
                let mut p = screen(w, h, k, luma);
                for (side, radius, shade, alpha) in [(60.0, 15.0, 40.0, 0.8), (39.0, 19.5, 120.0, 0.8), (28.0, 14.0, 240.0, 0.9)] {
                    p.round(x * kf, y * kf, side * kf, radius * kf, shade, alpha);
                }
                p
            };
            for luma in [255, 10] {
                let want = Rect::new(310.0, 270.0, 60.0, 60.0).scaled(kf);
                for from in [screen(w, h, k, luma), put(luma, 33.0, 200.0)] {
                    let r = find_assistive_button(&from.planes(), &put(luma, 340.0, 300.0).planes()).unwrap();
                    assert!(r.iou(&want) > 0.85, "{w} {luma} {r:?}");
                }
            }
        }
        assert!(find_assistive_button(&with(BIG, 255, None).planes(), &with(BIG, 255, Some((200.0, 200.0))).planes()).is_none());
    }
}
