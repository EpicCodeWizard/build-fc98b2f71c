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
