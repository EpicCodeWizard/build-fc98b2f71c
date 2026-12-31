//! Finds a smaller copy of a whole screen inside another picture, as the app switcher shows it.

use crate::{Rect, Thumb};

/// Where the copy stands: its middle and its size as parts of the screen, and how alike it is, 1 at most.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Copy {
    pub score: f32,
    pub x: f32,
    pub y: f32,
    pub scale: f32,
}

/// Sizes and heights that a card can have. Measured on one phone: 0.68 of the screen, middle at 0.49.
const SCALES: (f32, f32) = (0.56, 0.80);
const MIDDLES: (f32, f32) = (0.40, 0.58);
/// This part of its width has to be on the screen.
const SEEN: f32 = 0.5;
/// The status bar and the bar at the bottom belong to iOS, and a card has neither.
const BARS: (f32, f32) = (0.055, 0.97);
/// Of a card that lies half under another one, this part has to show.
const BESIDE: f32 = 0.35;
/// Two places this far apart are two cards.
const APART: f32 = 0.2;
/// A picture of fewer cells than this is compared cell by cell. Every second one, as in the larger ones, missed most lines of text on
/// a phone 375 points wide, and the lists of two apps came to 0.96 of 1.
const FEW: usize = 6000;
/// Less contrast than this is as good as one colour, which looks like any other.
const FLAT: f32 = 4.0;

/// Half the size, so that small shifts and the edges of letters don't count.
fn half(t: &Thumb) -> (Vec<f32>, usize, usize) {
    let (w, h) = (t.width / 2, t.height / 2);
    let mut v = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            let at = |dx: usize, dy: usize| t.px[(2 * y + dy) * t.width + 2 * x + dx] as f32;
            v.push((at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1)) / 4.0);
        }
    }
    (v, w, h)
}

fn inside(holes: &[Rect], x: f32, y: f32) -> bool {
    holes.iter().any(|r| r.contains((x, y)))
}

fn whole(t: &Thumb) -> bool {
    t.width >= 40 && t.height >= 40 && t.px.len() >= t.width * t.height
}

/// It has enough on it to be told from others. Black and plain pages don't.
pub fn tells(screen: Thumb) -> bool {
    whole(&screen) && contrast(&half(&screen).0) >= FLAT
}

fn contrast(a: &[f32]) -> f32 {
    let mean = a.iter().sum::<f32>() / a.len() as f32;
    (a.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / a.len() as f32).sqrt()
}

/// Sums over all rectangles from the corner, to average any other one at once.
struct Sums {
    v: Vec<f64>,
    w: usize,
    h: usize,
}

impl Sums {
    fn of(t: &Thumb) -> Sums {
        let (w, h) = (t.width, t.height);
        let mut v = vec![0.0; (w + 1) * (h + 1)];
        for y in 0..h {
            let mut row = 0.0;
            for x in 0..w {
                row += t.px[y * w + x] as f64;
                v[(y + 1) * (w + 1) + x + 1] = v[y * (w + 1) + x + 1] + row;
            }
        }
        Sums { v, w, h }
    }

    /// Up to a place between pixels.
    fn at(&self, x: f32, y: f32) -> f64 {
        let (x, y) = (x.clamp(0.0, self.w as f32), y.clamp(0.0, self.h as f32));
        let (i, j) = ((x as usize).min(self.w - 1), (y as usize).min(self.h - 1));
        let (fx, fy) = ((x - i as f32) as f64, (y - j as f32) as f64);
        let p = |i: usize, j: usize| self.v[j * (self.w + 1) + i];
        (p(i, j) * (1.0 - fx) + p(i + 1, j) * fx) * (1.0 - fy) + (p(i, j + 1) * (1.0 - fx) + p(i + 1, j + 1) * fx) * fy
    }

    fn mean(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> f32 {
        ((self.at(x1, y1) - self.at(x0, y1) - self.at(x1, y0) + self.at(x0, y0)) / ((x1 - x0) * (y1 - y0)) as f64) as f32
    }
}

/// The screen at `scale`, moved by a part of a pixel. Each pixel is the mean of all it covers: single ones would hit or miss
/// the thin strokes of text by chance.
struct Small {
    w: usize,
    h: usize,
    /// Every second pixel, or each of a small picture: its place and shade. Not those at the sides, which are half card and half
    /// what lies behind it: on a small phone they made up 86% of all difference.
    px: Vec<(usize, usize, f32)>,
}

impl Small {
    fn of(a: &Sums, scale: f32, (dx, dy): (f32, f32), holes: &[Rect]) -> Small {
        let (w, h) = ((a.w as f32 / 2.0 * scale) as usize, (a.h as f32 / 2.0 * scale) as usize);
        let k = 2.0 / scale;
        let shade = |x: usize, y: usize| {
            let (x, y) = (((x as f32 - dx) * k).max(0.0), ((y as f32 - dy) * k).max(0.0));
            a.mean(x.min(a.w as f32 - k), y.min(a.h as f32 - k), (x + k).min(a.w as f32), (y + k).min(a.h as f32))
        };
        let step = if a.w * a.h / 4 < FEW { 1 } else { 2 };
        let px = (0..h).step_by(step).flat_map(|y| (1..w.saturating_sub(1)).step_by(step).map(move |x| (x, y))).filter(|&(x, y)| {
            let (u, v) = ((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32);
            v > BARS.0 && v < BARS.1 && !inside(holes, u, v)
        });
        let px = px.map(|(x, y)| (x, y, shade(x, y))).collect();
        Small { w, h, px }
    }

    /// `b` is NaN where something lies over the screen. How alike it is with this one's corner at `left`, `top`. What is off the screen doesn't count.
    fn score(&self, b: &[f32], w: usize, left: i32, top: usize, least: f32) -> Option<f32> {
        let (mut n, mut sa, mut sb, mut saa, mut sbb, mut sab) = (0.0f32, 0.0, 0.0, 0.0, 0.0, 0.0);
        for &(x, y, p) in &self.px {
            let at = left + x as i32;
            if at < 0 || at >= w as i32 {
                continue;
            }
            let q = b[(top + y) * w + at as usize];
            if q.is_nan() {
                continue;
            }
            (n, sa, sb, saa, sbb, sab) = (n + 1.0, sa + p, sb + q, saa + p * p, sbb + q * q, sab + p * q);
        }
        let (va, vb) = (saa - sa * sa / n, sbb - sb * sb / n);
        (n >= 1.0f32.max(least * self.px.len() as f32) && va >= FLAT * FLAT * n && vb >= FLAT * FLAT * n).then(|| (sab - sa * sb / n) / (va * vb).sqrt())
    }
}

/// The best place, and the best one that is clearly somewhere else. None: too little contrast to tell, or no picture.
/// `like`: only of about this size and height, as when it was found before. `holes`, as parts of the screen: what lies over
/// both pictures, such as AssistiveTouch's button. On a page with little on it that would weigh more than all the text.
pub fn find_copy(screen: Thumb, now: Thumb, like: Option<Copy>, holes: &[Rect]) -> Option<(Copy, f32)> {
    if !tells(screen) || !whole(&now) || (screen.width, screen.height) != (now.width, now.height) {
        return None;
    }
    let (a, (mut b, w, h)) = (Sums::of(&screen), half(&now));
    for (i, q) in b.iter_mut().enumerate() {
        if inside(holes, ((i % w) as f32 + 0.5) / w as f32, ((i / w) as f32 + 0.5) / h as f32) {
            *q = f32::NAN;
        }
    }
    let (scales, middles) = like.map_or((SCALES, MIDDLES), |c| ((c.scale - 0.02, c.scale + 0.021), (c.y - 0.02, c.y + 0.02)));
    let place = |score, s: &Small, left: i32, top: usize, (dx, dy): (f32, f32), scale| Copy { score, x: (left as f32 + dx + s.w as f32 / 2.0) / w as f32, y: (top as f32 + dy + s.h as f32 / 2.0) / h as f32, scale };
    let mut best: Option<(Copy, i32, usize)> = None;
    let mut scale = scales.0;
    while scale <= scales.1 {
        let s = Small::of(&a, scale, (0.0, 0.0), holes);
        let least = (s.w as f32 * SEEN) as i32;
        for top in ((middles.0 * h as f32) as usize).saturating_sub(s.h / 2)..=((middles.1 * h as f32) as usize).saturating_sub(s.h / 2) {
            if top + s.h > h {
                break;
            }
            for left in least - s.w as i32..=w as i32 - least {
                let Some(score) = s.score(&b, w, left, top, 0.0).filter(|v| *v > 0.3) else { continue };
                let c = place(score, &s, left, top, (0.0, 0.0), scale);
                if best.is_none_or(|b| score > b.0.score) {
                    best = Some((c, left, top));
                }
            }
        }
        scale += 0.02;
    }
    let Some((mut best, left, top)) = best else { return Some((Copy { score: 0.0, x: 0.5, y: 0.5, scale: scales.0 }, 0.0)) };
    // the card stands between two pixels, and between two of the sizes tried
    let sharpen = |b: &[f32], mut best: Copy, left: i32, top: usize, least: f32| {
        let about = best.scale;
        for scale in [-0.01, 0.0, 0.01].map(|d| about + d) {
            for d in (0..16).map(|i| ((i % 4) as f32 * 0.25, (i / 4) as f32 * 0.25)) {
                let s = Small::of(&a, scale, d, holes);
                for (l, t) in (0..9).map(|i| (left + i % 3 - 1, top as i32 + i / 3 - 1)) {
                    if t < 0 || t as usize + s.h > h {
                        continue;
                    }
                    if let Some(score) = s.score(b, w, l, t as usize, least).filter(|v| *v > best.score) {
                        best = place(score, &s, l, t as usize, d, scale);
                    }
                }
            }
        }
        best
    };
    best = sharpen(&b, best, left, top, 0.0);
    // Another card has the same size, stands in the same row, and shows only beside this one: a page that repeats itself is
    // no second card
    let one = Small::of(&a, best.scale, (0.0, 0.0), holes);
    let (cx, cy) = (best.x * w as f32 - one.w as f32 / 2.0, best.y * h as f32 - one.h as f32 / 2.0);
    for (i, q) in b.iter_mut().enumerate() {
        if ((i % w) as f32) > cx - 1.5 && ((i % w) as f32) < cx + one.w as f32 + 0.5 {
            *q = f32::NAN;
        }
    }
    let mut second: Option<(Copy, i32, usize)> = None;
    for top in (cy.round() as i32 - 1).max(0)..=(cy.round() as i32 + 1).min(h as i32 - one.h as i32) {
        for left in -(one.w as i32)..w as i32 {
            let far = (left as f32 - cx).abs() > APART * w as f32;
            if let Some(v) = one.score(&b, w, left, top as usize, BESIDE).filter(|v| far && second.is_none_or(|s| *v > s.0.score)) {
                second = Some((place(v, &one, left, top as usize, (0.0, 0.0), best.scale), left, top as usize));
            }
        }
    }
    let second = second.map_or(0.0, |(c, left, top)| sharpen(&b, c, left, top, BESIDE).score.max(0.0));
    Some((best, second))
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 160;
    const H: usize = 346;

    /// Any number for a number, without a pattern.
    fn shade(n: u64) -> u64 {
        let z = (n.wrapping_add(1)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) & 255
    }

    /// Blocks of different grey, another pattern for each seed.
    fn screen(seed: u32) -> Vec<u8> {
        (0..W * H).map(|i| { let (x, y) = ((i % W / 20) as u32, (i / W / 25) as u32); shade((x * 31 + y * 1009 + seed * 65_537) as u64) as u8 }).collect()
    }

    /// Drawn pixel by pixel, more roughly than any phone does it.
    fn put(on: &mut [u8], card: &[u8], cx: f32, scale: f32) {
        let (cw, ch) = ((W as f32 * scale) as i32, (H as f32 * scale) as i32);
        let (left, top) = ((cx * W as f32) as i32 - cw / 2, (0.49 * H as f32) as i32 - ch / 2);
        for y in 0..ch {
            for x in 0..cw {
                if (0..W as i32).contains(&(left + x)) {
                    on[(top + y) as usize * W + (left + x) as usize] = card[(y as f32 / scale) as usize * W + (x as f32 / scale) as usize];
                }
            }
        }
    }

    fn t(v: &[u8]) -> Thumb<'_> {
        Thumb::from((v, W, H))
    }

    #[test]
    fn a_card_is_found_where_it_stands() {
        for (cx, scale) in [(0.5, 0.68), (0.9, 0.68), (0.1, 0.68), (0.525, 0.74)] {
            let mut now = vec![40u8; W * H];
            put(&mut now, &screen(2), if cx > 0.4 { cx - 0.6 } else { cx + 0.6 }, scale);
            put(&mut now, &screen(1), cx, scale);
            let (best, second) = find_copy(t(&screen(1)), t(&now), None, &[]).unwrap();
            assert!(best.score > 0.8 && (best.x - cx).abs() < 0.03 && (best.scale - scale).abs() < 0.03, "{cx}: {best:?}");
            assert!(second < best.score - 0.2, "{cx}: {second}");
            // and again, looking only where it was
            let again = find_copy(t(&screen(1)), t(&now), Some(best), &[]).unwrap().0;
            assert!(again.score > 0.8 && (again.x - best.x).abs() < 0.02, "{again:?}");
            // another app's picture is nowhere in it
            assert!(find_copy(t(&screen(9)), t(&now), None, &[]).unwrap().0.score < 0.7);
        }
    }

    #[test]
    fn twins_and_empty_pictures_are_told() {
        let mut now = vec![40u8; W * H];
        put(&mut now, &screen(1), 0.1, 0.68);
        put(&mut now, &screen(1), 0.85, 0.68);
        let (best, second) = find_copy(t(&screen(1)), t(&now), None, &[]).unwrap();
        assert!(second > best.score - 0.1);
        assert_eq!(find_copy(t(&[0; W * H]), t(&now), None, &[]), None);
        assert_eq!(find_copy(t(&[0; 9]), t(&now), None, &[]), None);
    }

    /// A white page with rows of thin strokes, drawn 8 times as large and made small by averaging, as a camera or iOS does.
    fn text_page(seed: usize) -> Vec<u8> {
        let (w, h) = (W * 8, H * 8);
        let mut v = vec![245u8; w * h];
        for row in 0..14 {
            let (y0, len) = ((40 + row * 20) * 8, 300 + (row * 37 + seed * 91) * 53 % 800);
            // letters, no two alike
            let ink = |x: usize| shade((x / 30 + row * 1000 + seed * 100_000) as u64) < 130;
            for x in (64..64 + len).filter(|x| ink(*x)) {
                (y0..y0 + 18).for_each(|y| v[y * w + x] = 20);
            }
        }
        v
    }

    /// `big` on a grey screen, its middle at `cx`, at an eighth of its size.
    fn shrunk(big: &[u8], cx: f32, scale: f32) -> Vec<u8> {
        let (w, h) = (W * 8, H * 8);
        let (cw, ch) = (w as f32 * scale, h as f32 * scale);
        let (left, top) = (cx * w as f32 - cw / 2.0, 0.49 * h as f32 - ch / 2.0);
        let at = |x: f32, y: f32| {
            let (u, v) = ((x - left) / scale, (y - top) / scale);
            if u < 0.0 || v < 0.0 || u >= w as f32 || v >= h as f32 { 90.0 } else { big[v as usize * w + u as usize] as f32 }
        };
        (0..W * H).map(|i| ((0..64).map(|k| at((i % W * 8 + k % 8) as f32 + 0.5, (i / W * 8 + k / 8) as f32 + 0.5)).sum::<f32>() / 64.0) as u8).collect()
    }

    #[test]
    fn pages_of_text_are_told_apart() {
        let pages = [text_page(1), text_page(2)];
        let full: Vec<Vec<u8>> = pages.iter().map(|p| (0..W * H).map(|i| ((0..64).map(|k| p[(i / W * 8 + k / 8) * W * 8 + i % W * 8 + k % 8] as u32).sum::<u32>() / 64) as u8).collect()).collect();
        for (cx, scale) in [(0.5, 0.68), (0.9, 0.68), (0.503, 0.69), (0.31, 0.655)] {
            let now = shrunk(&pages[0], cx, scale);
            let (best, second) = find_copy(t(&full[0]), t(&now), None, &[]).unwrap();
            assert!(best.score >= 0.85 && second < best.score - 0.2 && (best.x - cx).abs() < 0.02, "{cx} {scale}: {best:?}, {second}");
            let other = find_copy(t(&full[1]), t(&now), None, &[]).unwrap().0;
            assert!(other.score < 0.7, "{cx} {scale}: {other:?}");
        }
    }

    /// The picture of a phone 375 points wide has a quarter of the cells, and there the side of a card goes through the middle of
    /// one. Lists that have only their title in common are two apps.
    #[test]
    fn on_a_small_phone_lists_are_told_apart() {
        let (w, h, k) = (90usize, 160usize, 8usize);
        let page = |seed: usize| {
            let mut v = vec![255u8; w * k * h * k];
            v[..w * k * 24 * k].fill(242);
            for row in 0..11 {
                let (y0, seed) = (if row == 0 { 17 * k } else { (26 + (row - 1) * 12) * k + 30 }, if row == 0 { 0 } else { seed });
                let (x0, len) = if row == 0 { (290, 140) } else { (60, 90 + (row * 37 + seed * 91) * 53 % 260) };
                for x in (x0..x0 + len).filter(|x| shade((x / 7 + row * 1000 + seed * 100_000) as u64) < 120) {
                    (y0..y0 + 24).for_each(|y| v[y * w * k + x] = 0);
                }
            }
            v
        };
        let small = |at: &dyn Fn(usize, usize) -> f32| -> Vec<u8> { (0..w * h).map(|i| ((0..k * k).map(|j| at(i % w * k + j % k, i / w * k + j / k)).sum::<f32>() / (k * k) as f32) as u8).collect() };
        let (pages, wide) = ([page(1), page(2), page(3)], w * k);
        let full: Vec<Vec<u8>> = pages.iter().map(|p| small(&|x, y| p[y * wide + x] as f32)).collect();
        for behind in [20.0, 90.0, 130.0] {
            for cx in [0.5f32, 0.503, 0.507, 0.9] {
                let (left, top) = (cx * wide as f32 - 0.34 * wide as f32, 0.15 * (h * k) as f32);
                let card = |x: usize, y: usize| {
                    let (u, v) = ((x as f32 + 0.5 - left) / 0.68, (y as f32 + 0.5 - top) / 0.68);
                    if u < 0.0 || v < 0.0 || u >= wide as f32 || v >= (h * k) as f32 { behind } else { pages[0][v as usize * wide + u as usize] as f32 }
                };
                let now = small(&card);
                let see = |i: usize| find_copy(Thumb::from((&full[i][..], w, h)), Thumb::from((&now[..], w, h)), None, &[]).unwrap();
                let (own, second) = see(0);
                assert!(own.score >= 0.97 && second < own.score - 0.1 && (own.x - cx).abs() < 0.02, "{behind} {cx}: {own:?}, {second}");
                for i in [1, 2] {
                    let other = see(i).0;
                    assert!(other.score < 0.8, "{behind} {cx}: list {i} for the first, {other:?}");
                }
            }
        }
    }

    /// The button lies over the app and over the switcher, but its card has none.
    #[test]
    fn what_lies_over_both_does_not_count() {
        let mut page = vec![245u8; W * H];
        for (x, y) in (0..W * H).map(|i| (i % W, i / W)).filter(|(x, y)| (60..70).contains(y) && (10..60).contains(x) && x / 4 % 2 == 0) {
            page[y * W + x] = 120;
        }
        let mut now = vec![90u8; W * H];
        put(&mut now, &page, 0.5, 0.68);
        let button = |v: &mut Vec<u8>| (0..20 * 20).for_each(|i| v[(250 + i / 20) * W + 136 + i % 20] = if (6..14).contains(&(i % 20)) && (6..14).contains(&(i / 20)) { 230 } else { 60 });
        let mut screen = page.clone();
        button(&mut screen);
        button(&mut now);
        let hole = Rect::new(134.0 / W as f32, 248.0 / H as f32, 24.0 / W as f32, 24.0 / H as f32);
        let (with, without) = (find_copy(t(&screen), t(&now), None, &[hole]).unwrap().0, find_copy(t(&screen), t(&now), None, &[]).unwrap().0);
        assert!(with.score > 0.8 && (with.x - 0.5).abs() < 0.03, "{with:?}");
        assert!(without.score < with.score, "{without:?}");
    }
}
