//! Shapes of iOS's own screens that come over an app, in any language: the cards of the app switcher, the wide field at the
//! bottom that Spotlight has, and the big clock over notifications. Shapes, no proof: an app can draw them too.

use crate::{Rect, TextLine, Thumb};

/// Luma steps that count as an edge, of upright ones and of level ones.
const UPRIGHT: i32 = 10;
const LEVEL: i32 = 6;

/// How much of a card's height the best upright edge well inside the screen runs along, 0 to 1. Above and below the cards
/// the switcher has none. On a phone a card took 0.68 of the screen, its middle at 0.49. Of 130 pictures of ordinary pages
/// none reached 0.4.
pub fn card_edge(t: Thumb) -> f32 {
    let (w, h) = (t.width, t.height);
    if w < 20 || h < 40 || t.px.len() < w * h {
        return 0.0;
    }
    let rows = |a: f32, b: f32| (a * h as f32) as usize..(b * h as f32) as usize;
    let along = |x: usize, r: std::ops::Range<usize>| {
        let n = r.len().max(1);
        r.filter(|y| (t.px[y * w + x + 1] as i32 - t.px[y * w + x - 1] as i32).abs() > UPRIGHT).count() as f32 / n as f32
    };
    let inside = (w as f32 * 0.08) as usize + 1..(w as f32 * 0.92) as usize;
    // a dialog in the middle of a small screen is as long as a good part of a card, but doesn't reach as far up and down
    let whole = |x: usize| along(x, rows(0.22, 0.77)).min(along(x, rows(0.17, 0.32))).min(along(x, rows(0.67, 0.81)));
    inside.map(|x| (x, whole(x))).filter(|&(x, _)| along(x, rows(0.03, 0.12)) < 0.25 && along(x, rows(0.88, 0.97)) < 0.25).map(|v| v.1).fold(0.0, f32::max)
}

/// How high a card is, as a part of the screen. Measured on one phone, three times.
const CARD: f32 = 0.68;

/// The app switcher shows. `before`: the screen it came over, if that is known. `asked`: what was done can bring it up, such as a finger
/// from the edge. A tap in an app can't, so then two level edges alone are no cards: a page with a header and a wide button has them, too.
pub fn switcher(t: Thumb, before: Option<Thumb>, asked: bool) -> bool {
    // a card's upright edge. Grids of pictures have such edges, too
    let edge = card_edge(t) >= 0.6;
    if edge && (asked || before.is_none()) {
        return true;
    }
    // or both cards' level ones, less their round corners and what lies over them, such as a pointer
    // one of them can be as light or dark as the wallpaper, so where it was asked for, what is left of the other is enough
    let (ends, top) = card_ends(t, if asked { 1.0 } else { 0.16 });
    if asked && ends >= 0.35 || ends >= 0.8 && before.is_none() {
        return true;
    }
    // Elsewhere the front card has to show the page before. Our own pointer hides some of the ends
    before.is_some_and(|b| {
        let front = |b| ends >= 0.6 && front_card(t, b, top) >= 0.8 || edge && (at(t, 0.13)..=at(t, 0.18)).any(|y| front_card(t, b, y) >= 0.8);
        !asked && front(b) || (asked || calm_below(t)) && smaller(t, b) >= 0.6
    })
}

/// The front card shows what stands on the page `before`. That proves the app switcher, and what misses it proves nothing: the card can
/// be of another app, or next to nothing stands on it.
pub fn front_card_shows(t: Thumb, before: Thumb) -> bool {
    front_marks(t, before).is_some_and(|m| m >= MARKS)
}

/// In made-up pictures the cards of plain pages mostly had 0.6 and more, and other pages with a plain part as high as a card 0.56 at most.
const MARKS: f32 = 0.58;

/// What the rule for a tap goes by, for tests that look for its limits: the upright edge, the level ones, how much of the front card is
/// the page before at the level edge and at any height, how well that page shows once more, and whether it is calm below.
#[doc(hidden)]
pub fn measures(t: Thumb, b: Thumb) -> ([f32; 5], bool) {
    let (ends, top) = card_ends(t, 0.16);
    let any = (at(t, 0.13)..=at(t, 0.18)).map(|y| front_card(t, b, y)).fold(0.0, f32::max);
    ([card_edge(t), ends, front_card(t, b, top), any, smaller(t, b)], calm_below(t))
}

fn at(t: Thumb, part: f32) -> usize {
    (part * t.height as f32) as usize
}

/// Cards of the wallpaper's own colour have no edge at all: then what lies on them seems to float. It is as calm below as under cards, and
/// of the colour that the page before had most of. For the few steps that lead to the app switcher where nobody can say so for sure.
pub fn unseen_cards(t: Thumb, before: Thumb) -> bool {
    let middle = |mut v: Vec<u8>| -> i32 {
        let n = v.len() / 2;
        if v.is_empty() { -1000 } else { *v.select_nth_unstable(n).1 as i32 }
    };
    let below = || middle(t.px[at(t, 0.87) * t.width..at(t, 0.97) * t.width].to_vec());
    calm_below(t) && before.px.len() >= before.width * before.height && (below() - middle(before.px[..before.width * before.height].to_vec())).abs() <= LEVEL
}

/// Below the cards there is only the blurred wallpaper.
fn calm_below(t: Thumb) -> bool {
    let (w, h) = (t.width, t.height);
    if w < 20 || h < 40 || w >= h || t.px.len() < w * h {
        return false;
    }
    let far = |a: u8, b: u8| (a as i32 - b as i32).abs() > LEVEL;
    let below = (0.87 * h as f32) as usize..(0.97 * h as f32) as usize;
    let cells = below.len() * (w - 1);
    let uneven = below.flat_map(|y| (1..w).map(move |x| (x, y))).filter(|&(x, y)| far(t.px[y * w + x], t.px[y * w + x - 1]) || far(t.px[y * w + x], t.px[(y - 1) * w + x])).count();
    uneven * 50 <= cells
}

/// How much of what stands on the page `before` is on the front card, too, less what stands there beside it, 0 to 1. None if there is
/// next to nothing on it, and for a page that isn't plain.
fn front_marks(t: Thumb, before: Thumb) -> Option<f32> {
    let (w, h) = (t.width, t.height);
    if (before.width, before.height) != (w, h) || w < 20 || h < 40 || t.px.len() < w * h || before.px.len() < w * h {
        return None;
    }
    // words are a cell or two high, and the sizes don't match to the cell
    let soft = |px: &[u8]| -> Vec<i32> {
        let mut v: Vec<i32> = px[..w * h].iter().map(|p| *p as i32).collect();
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                v[y * w + x] = (y - 1..=y + 1).flat_map(|r| &px[r * w + x - 1..=r * w + x + 1]).map(|p| *p as i32).sum::<i32>() / 9;
            }
        }
        v
    };
    let (a, b) = (soft(t.px), soft(before.px));
    let mut all = b.clone();
    let n = all.len() / 2;
    let ground = *all.select_nth_unstable(n).1;
    let marked = b.iter().filter(|q| (*q - ground).abs() > 12).count();
    if marked < 60 || marked * 4 > w * h {
        return None;
    }
    let (cw, ch) = ((CARD * w as f32) as i32, (CARD * h as f32) as usize);
    let like = |top: usize, left: i32| {
        let (mut marks, mut hit, mut rest, mut stray) = (0, 0, 0, 0);
        for y in top + 4..(top + ch - 4).min(h) {
            let row = ((y - top) as f32 / CARD) as usize * w;
            for x in left.max(0) + 3..(left + cw).min(w as i32) - 1 {
                let (p, q) = (a[y * w + x as usize] - ground, b[row + ((x - left) as f32 / CARD) as usize] - ground);
                let there = p.abs() > 8 && (q.abs() <= 12 || p.signum() == q.signum());
                if q.abs() > 12 {
                    (marks, hit) = (marks + 1, hit + there as i32);
                } else {
                    (rest, stray) = (rest + 1, stray + there as i32);
                }
            }
        }
        if marks < 20 { 0.0 } else { hit as f32 / marks as f32 - stray as f32 / rest.max(1) as f32 }
    };
    Some((at(t, 0.13)..=at(t, 0.18)).flat_map(|y| (w as i32 / 4 - cw..=w as i32 * 3 / 4).map(move |x| (y, x))).map(|(y, x)| like(y, x)).fold(0.0, f32::max))
}

/// How much of the front card is the page `before`, cell by cell and wherever the card lies: one with next to nothing on it has no
/// pattern to go by.
fn front_card(t: Thumb, before: Thumb, top: usize) -> f32 {
    let (w, h) = (t.width, t.height);
    if (before.width, before.height) != (w, h) || before.px.len() < w * h {
        return 0.0;
    }
    let wide = (CARD * w as f32) as i32;
    let like = |left: i32| {
        let (mut n, mut same) = (0, 0);
        for y in (top + 4..(top + (CARD * h as f32) as usize).saturating_sub(4).min(h)).step_by(2) {
            for x in (left.max(0) + 3..(left + wide).min(w as i32) - 1).step_by(2) {
                let (bx, by) = (((x - left) as f32 / CARD) as usize, ((y - top) as f32 / CARD) as usize);
                n += 1;
                same += (t.px[y * w + x as usize].abs_diff(before.px[by.min(h - 1) * w + bx.min(w - 1)]) <= 12) as u32;
            }
        }
        same as f32 / n.max(1) as f32
    };
    // a quarter of the screen is the least that is left of a card at the side
    (w as i32 / 4 - wide..=w as i32 * 3 / 4).map(like).fold(0.0, f32::max)
}

/// How much of the width both the upper and the lower end of cards run along, in the same columns, that lie side by side and are as high
/// as cards are. And the row of the upper end. `gap`: so much of the width can be free at each side of the screen. 0 if it isn't calm
/// below them.
fn card_ends(t: Thumb, gap: f32) -> (f32, usize) {
    let (w, h) = (t.width, t.height);
    if !calm_below(t) {
        return (0.0, 0);
    }
    let at = |v: f32| (v * h as f32) as usize;
    let far = |a: u8, b: u8| (a as i32 - b as i32).abs() > LEVEL;
    let edge = |y: usize, x: usize| far(t.px[(y + 1).min(h - 1) * w + x], t.px[(y - 1) * w + x]);
    // with the round corner, which takes up to a twentieth
    let side = ((gap + 0.05) * w as f32).min(w as f32) as usize;
    let mut best = (0.0, 0);
    for top in at(0.13)..=at(0.18) {
        for end in (at(0.80)..=at(0.86)).filter(|y| ((y - top) as f32 / h as f32 - CARD).abs() <= 0.012) {
            let both = |x: &usize| edge(top, *x) && edge(end, *x);
            if (0..side).any(|x| both(&x)) && (w - side..w).any(|x| both(&x)) {
                let v = (0..w).filter(both).count() as f32 / w as f32;
                if v > best.0 {
                    best = (v, top);
                }
            }
        }
    }
    best
}

/// How well the page `before` shows here once more as a card of the app switcher, smaller and at its height, 0 to 1. Of two
/// light apps next to each other the cards have no edge to be seen. Sizes and places as measured for `card_edge`. 0 as well if it
/// is as much like that page at its full size: a simple one that only changed its colours.
pub fn smaller(t: Thumb, before: Thumb) -> f32 {
    let (w, h) = (t.width, t.height);
    if (before.width, before.height) != (w, h) || w < 20 || h < 40 || w >= h || t.px.len() < w * h || before.px.len() < w * h {
        return 0.0;
    }
    // a line of text is a cell or two high, and the sizes don't match to the cell
    let soft = |px: &[u8]| -> Vec<f32> {
        let mut v = vec![0.0; w * h];
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                v[y * w + x] = (y - 1..=y + 1).flat_map(|r| &px[r * w + x - 1..=r * w + x + 1]).map(|p| *p as u32).sum::<u32>() as f32 / 9.0;
            }
        }
        v
    };
    let (a, b) = (soft(t.px), soft(before.px));
    let step = (w / 40).max(1);
    let like = |k: f32, top: i32, left: i32| {
        let (cw, ch) = ((w as f32 * k) as i32, (h as f32 * k) as i32);
        let (from, to) = (left.max(0) + 1, (left + cw).min(w as i32) - 1);
        if to - from < w as i32 / 4 {
            return 0.0;
        }
        let (mut n, mut sa, mut sb, mut aa, mut bb, mut ab) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
        for y in (top + 2..(top + ch - 2).min(h as i32)).step_by(step) {
            let row = ((y - top) as f32 / k) as usize * w;
            for x in (from..to).step_by(step) {
                let (p, q) = (a[y as usize * w + x as usize], b[row + ((x - left) as f32 / k) as usize]);
                (n, sa, sb, aa, bb, ab) = (n + 1.0, sa + p, sb + q, aa + p * p, bb + q * q, ab + p * q);
            }
        }
        let (va, vb) = (aa / n - sa / n * (sa / n), bb / n - sb / n * (sb / n));
        // of a page with next to nothing on it nobody can tell
        if va < 9.0 || vb < 9.0 { 0.0 } else { (ab / n - sa / n * (sb / n)) / (va * vb).sqrt() }
    };
    let mut best = (0f32, 0f32, 0, 0);
    for k in [0.66, 0.68, 0.70] {
        for top in ((h as f32 * 0.13) as i32..=(h as f32 * 0.18) as i32).step_by(2) {
            for left in (-(w as i32) * 3 / 10..w as i32 * 72 / 100).step_by(2) {
                let v = like(k, top, left);
                if v > best.0 {
                    best = (v, k, top, left);
                }
            }
        }
    }
    if best.0 <= 0.0 {
        return 0.0;
    }
    let near = (-1..=1).flat_map(|i| (-1..=1).map(move |j| (i, j)));
    let card = near.map(|(i, j)| like(best.1, best.2 + i, best.3 + j)).fold(best.0, f32::max);
    if like(1.0, 0, 0).abs() + 0.1 >= card { 0.0 } else { card }
}

/// How much of the width a field near the bottom takes that stands alone, 0 to 1, and its upper edge as a part of the height.
/// It is lighter or darker than what lies above and below it alike: the last row between two thin lines of a list is no
/// field. Nor is a button, with its word in the middle, or the last one of an action sheet, close below the others. None of 130
/// pictures of ordinary pages has one, but an app's own search or message field looks the same.
pub fn wide_field(t: Thumb) -> (f32, f32) {
    let (w, h) = (t.width, t.height);
    if w < 20 || h < 40 || t.px.len() < w * h {
        return (0.0, 0.0);
    }
    let pt = crate::point_scale((w * 8) as u32, (h * 8) as u32) / 8.0;
    let cols = (w as f32 * 0.1) as usize..(w as f32 * 0.9) as usize;
    // below the last row it goes on as it is there
    let step = |y: usize, x: usize, n: usize| t.px[(y + n).min(h - 1) * w + x] as i32 - t.px[(y - n) * w + x] as i32;
    let part = |y: usize, n: usize, f: &dyn Fn(usize) -> bool| if y < n || y + 1 >= h { 0.0 } else { cols.clone().filter(|x| f(*x)).count() as f32 / cols.len() as f32 };
    let edge: Vec<f32> = (0..h).map(|y| part(y, 1, &|x| step(y, x, 1).abs() > LEVEL)).collect();
    // it is as bright 3 rows on, which a thin line is not
    let up: Vec<f32> = (0..h).map(|y| part(y, 3, &|x| step(y, x, 2) > LEVEL && step(y, x, 3) > LEVEL)).collect();
    let down: Vec<f32> = (0..h).map(|y| part(y, 3, &|x| step(y, x, 2) < -LEVEL && step(y, x, 3) < -LEVEL)).collect();
    let (low, high) = ((38.0 * pt) as usize, (52.0 * pt).ceil() as usize);
    let mut best = (0f32, 0f32);
    for y in (h as f32 * 0.84) as usize..h {
        for k in low..=high {
            if y + k + 1 < h {
                let v = up[y].min(down[y + k]).max(down[y].min(up[y + k])).min(edge[y]).min(edge[y + k]);
                // its own edge takes up to 3 rows. A row of a list or a sheet has another one close above it
                let alone = || edge[y - k..y + 3].iter().filter(|e| **e >= 0.5).count() <= 3;
                if v > best.0 && alone() && !is_button(t, y + 4..(y + k).saturating_sub(3)) {
                    best = (v, y as f32 / h as f32);
                }
            }
        }
    }
    best
}

/// The rows inside a field have something in the middle of the width only: a button's word. A search field begins at the side,
/// with its text or a sign, and an empty one has nothing.
fn is_button(t: Thumb, rows: std::ops::Range<usize>) -> bool {
    let cols = (t.width as f32 * 0.08) as usize..(t.width as f32 * 0.92) as usize;
    let mut all: Vec<u8> = rows.clone().flat_map(|y| t.px[y * t.width..][cols.clone()].iter().copied()).collect();
    if all.is_empty() {
        return false;
    }
    let n = all.len() / 2;
    let ground = *all.select_nth_unstable(n).1 as i32;
    let ink: Vec<usize> = cols.clone().filter(|x| rows.clone().any(|y| (t.px[y * t.width + x] as i32 - ground).abs() > 2 * LEVEL)).collect();
    let (from, to) = (t.width as f32 * 0.25, t.width as f32 * 0.75);
    ink.first().zip(ink.last()).is_some_and(|(a, b)| *a as f32 > from && (*b as f32) < to)
}

/// The clock of the lock screen, which Notification Center has, too. `height` is the picture's.
pub fn big_clock(lines: &[TextLine], height: u32) -> bool {
    let h = height as f32;
    // the status bar's clock is about 0.02 of the height
    lines.iter().any(|l| crate::recognise::is_clock(&l.text) && l.bounds.h > 0.05 * h && l.bounds.y < 0.4 * h)
}

/// The same without a small one in the status bar, which every app has, also one with a big time on its page. Taken for true, not
/// seen: that a real Notification Center has none.
pub fn lone_clock(lines: &[TextLine], height: u32) -> bool {
    big_clock(lines, height) && small_clock(lines, height).is_none()
}

/// The clock of the status bar, and where it is.
pub fn small_clock(lines: &[TextLine], height: u32) -> Option<Rect> {
    let h = height as f32;
    lines.iter().find(|l| crate::recognise::is_clock(&l.text) && l.bounds.h < 0.04 * h && l.bounds.y < 0.07 * h).map(|l| l.bounds)
}

/// Whether that clock still stands in its place `at`, also when a sign of it is misread. Elsewhere a time is one of a message.
pub fn clock_stays(lines: &[TextLine], at: Rect, height: u32) -> bool {
    let (h, c) = (height as f32, at.center());
    let near = |r: &Rect| (r.center().0 - c.0).abs() < 0.03 * h && (r.center().1 - c.1).abs() < 0.01 * h && r.h < 0.04 * h;
    lines.iter().any(|l| near(&l.bounds) && l.text.chars().filter(char::is_ascii_digit).count() >= 3)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 160 x 347, as a phone of 428 x 926 points gives it.
    fn page(f: impl Fn(f32, f32) -> u8) -> Vec<u8> {
        (0..347).flat_map(|y| (0..160).map(move |x| (x, y))).map(|(x, y)| f(x as f32 / 160.0, y as f32 / 347.0)).collect()
    }

    fn thumb(px: &[u8]) -> Thumb<'_> {
        Thumb { px, width: 160, height: 347 }
    }

    #[test]
    fn cards_are_told_from_lists() {
        let cards = page(|x, y| if (0.15..0.83).contains(&y) && ((0.16..0.84).contains(&x) || x < 0.1) { 235 } else { 90 });
        assert!(card_edge(thumb(&cards)) > 0.9);
        let list = page(|x, y| if (0.3..0.9).contains(&y) && (0.045..0.955).contains(&x) { 235 } else { 90 });
        let split = page(|x, _| if x < 0.4 { 235 } else { 90 });
        let dialog = page(|x, y| if (0.4..0.6).contains(&y) && (0.15..0.85).contains(&x) { 235 } else { 90 });
        for (what, p) in [("list", list), ("split", split), ("dialog", dialog)] {
            assert!(card_edge(thumb(&p)) < 0.5, "{what}: {}", card_edge(thumb(&p)));
        }
        // three buttons on the smallest phone
        let dialog = page(|x, y| if (0.325..0.675).contains(&y) && (0.14..0.86).contains(&x) { 246 } else { 170 });
        assert!(card_edge(thumb(&dialog)) < 0.1, "{}", card_edge(thumb(&dialog)));
    }

    /// Words are made of what the numbers of row and column give, always the same.
    fn written(x: f32, y: f32, lines: usize, seed: usize) -> bool {
        let (l, c) = ((y * 25.0) as usize, (x * 80.0) as usize);
        (3..3 + lines).contains(&l) && y * 25.0 % 1.0 < 0.4 && (0.09..0.9).contains(&x) && (l * 31 + c * 17 + seed * 7).wrapping_mul(2_654_435_761) >> 7 & 3 != 0
    }

    #[test]
    fn a_light_card_over_a_light_one_is_the_page_before() {
        let app = |lines: usize, seed: usize| move |x: f32, y: f32| if written(x, y, lines, seed) { 90 } else if (0.32..0.38).contains(&y) { 225 } else { 255 };
        let (one, other) = (app(6, 1), app(18, 5));
        let cards = page(|x, y| {
            let at = |left: f32| (0.15..0.83).contains(&y).then(|| ((x - left) / 0.68, (y - 0.15) / 0.68)).filter(|p| (0.0..1.0).contains(&p.0));
            at(0.56).map(|p| one(p.0, p.1)).or(at(-0.04).map(|p| other(p.0, p.1))).unwrap_or(128)
        });
        let (before, new) = (page(one), page(other));
        assert!(card_edge(thumb(&cards)) < 0.6, "this is about cards without an edge: {}", card_edge(thumb(&cards)));
        let is = smaller(thumb(&cards), thumb(&before));
        let not = smaller(thumb(&new), thumb(&before)).max(smaller(thumb(&before), thumb(&new))).max(smaller(thumb(&before), thumb(&before)));
        assert!(is > 0.85 && not < 0.6, "{is} {not}");
        // a box and hardly anything else, in other colours
        let plain = |ground: u8, all: u8| page(move |x, y| if (0.32..0.5).contains(&y) && (0.14..0.86).contains(&x) { all } else { ground });
        let same = smaller(thumb(&plain(140, 240)), thumb(&plain(250, 235))).max(smaller(thumb(&plain(55, 240)), thumb(&plain(140, 240))));
        assert!(same < 0.6, "{same}");
    }

    #[test]
    fn a_field_at_the_bottom_and_nothing_higher_up() {
        let field = |at: f32| page(move |x, y| if (at..at + 0.0475).contains(&y) && (0.04..0.96).contains(&x) { 235 } else { 200 });
        let found = wide_field(thumb(&field(0.92)));
        assert!(found.0 > 0.9 && (found.1 - 0.92).abs() < 0.01 && wide_field(thumb(&field(0.5))).0 < 0.1, "{found:?}");
        // the last button of an action sheet, with and without its word, and a button alone
        let word = |x: f32, y: f32| (0.4..0.6).contains(&x) && ((y * 347.0) as usize).is_multiple_of(2);
        for (word_shows, others) in [(true, true), (false, true), (true, false)] {
            let sheet = page(move |x, y| {
                let on = (0.9..0.955).contains(&y) || others && (0.68..0.89).contains(&y);
                if !on || !(0.02..0.98).contains(&x) { 170 } else if word_shows && (0.92..0.935).contains(&y) && word(x, y) { 60 } else { 246 }
            });
            assert!(wide_field(thumb(&sheet)).0 < 0.1, "word {word_shows}, others {others}: {:?}", wide_field(thumb(&sheet)));
        }
        let search = page(|x, y| if !(0.92..0.9675).contains(&y) || !(0.04..0.96).contains(&x) { 200 } else if (0.935..0.95).contains(&y) && (0.1..0.25).contains(&x) { 130 } else { 255 });
        assert!(wide_field(thumb(&search)).0 > 0.9);
        // the last rows of a list, wherever they stop, with lines that the small picture shows faintly
        for off in 0..20 {
            let list = page(move |x, y| {
                let row = (y * 347.0).round() as usize + off;
                if !(0.04..0.96).contains(&x) { 243 } else if row.is_multiple_of(19) { 242 } else { 255 }
            });
            assert!(wide_field(thumb(&list)).0 < 0.1, "{off}: {:?}", wide_field(thumb(&list)));
        }
        for (w, h) in [(0, 0), (3, 3), (160, 400)] {
            let t = Thumb { px: &[0; 40], width: w, height: h };
            assert_eq!((card_edge(t), wide_field(t)), (0.0, (0.0, 0.0)));
        }
    }
}
