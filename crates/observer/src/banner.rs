//! Text in a notification is not text of the page: "Delivered" can stand in the banner of another app. iOS says nowhere that
//! a banner is up, so it is told by what it looks like. Where that is no help, the text counts as a banner's: whoever asks
//! learns the line and its place, and can look.

use std::time::Duration;

use phone::Frame;
use vision::{Rect, TextLine, Thumb, point_scale};

use crate::motion::{Path, changes};

/// What the phone tells about its notifications. Sharing them is up to the user, so often it tells nothing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum News {
    None,
    Came,
    Unknown,
}

/// A banner goes away by itself after some 5 seconds. That is common knowledge and was not measured here, and one that is
/// touched stays longer: hence three times as long. Banners set to stay until they are swiped away are told by their looks.
pub const UP: Duration = Duration::from_secs(15);

/// Banners lie above this, in points: under the camera at the lowest, with four lines of text.
const ZONE: f32 = 165.0;
/// They begin above this: on phones with a camera in the screen, and on those with a Home button or lying on their side.
/// The first card or row of a page is lower, under its bar.
const BEGINS: (f32, f32) = (75.0, 35.0);
/// From there to its first line.
const PADDING: f32 = 15.0;
/// Nothing of the page lies as close to the side as a card's edge, and no title as far from it as a banner's text, which
/// stands beside an icon. In points.
const ICON: f32 = 44.0;
/// The same, with room for a first line that the reader missed. A page's first row stands lower: under its bar, which is 44
/// points high.
const LOWEST: f32 = 35.0;
/// The large title of a page has letters from here on, a banner's text never. In points.
const LARGE: f32 = 24.0;
/// Luma that makes an edge. Video compression alone stays under it.
const EDGE: f32 = 6.0;

/// The text at `at` in `f` may belong to a banner. `base`: the screen before, if there was one without the text.
///
/// If one came, everything in its place may be its text. If none did, or nobody knows, the looks decide, and without the
/// phone's word a text also has to look like a title to pass.
pub fn may_be(at: Rect, lines: &[TextLine], f: &Frame, base: Option<&Frame>, path: &Path, news: News) -> bool {
    let p = f.planes();
    let (w, h, pt) = (p.width as f32, p.height as f32, point_scale(p.width, p.height));
    if at.center().1 > (ZONE * pt).min(h * 0.45) {
        return false;
    }
    let begins = pt * if h > w * 1.9 { BEGINS.0 } else { BEGINS.1 };
    if news == News::Came || news == News::Unknown && first_line(at, lines, pt) < begins + LOWEST * pt && !is_title(at, lines, w, pt) {
        return true;
    }
    base.is_some_and(|b| came_alone(at, f, b, path, begins)) || is_card(at, Thumb::of(&**f), pt, begins) || beside_icon(at, lines, w, pt, begins)
}

/// Where a banner lies if one is up, seen from a finger that passes at `x`.
fn probe(x: f32, w: f32, h: f32, pt: f32) -> Rect {
    let begins = pt * if h > w * 1.9 { BEGINS.0 } else { BEGINS.1 };
    Rect::new(x - 10.0 * pt, begins + 10.0 * pt, 20.0 * pt, 20.0 * pt)
}

/// Something at this height can lie under a banner.
pub fn in_zone(y: f32, w: f32, h: f32) -> bool {
    y < (ZONE * point_scale(w as u32, h as u32)).min(h * 0.45)
}

/// By its looks a banner is up, one that a finger would meet that goes from `from` up to `top`. `base`: a picture from before.
pub fn on_the_way(x: f32, top: f32, f: &Frame, base: &Frame, path: &Path) -> bool {
    let p = f.planes();
    let (w, h, pt) = (p.width as f32, p.height as f32, point_scale(p.width, p.height));
    in_zone(top, w, h) && (is_card(probe(x, w, h, pt), Thumb::of(&**f), pt, probe(x, w, h, pt).y - 10.0 * pt) || changes(Thumb::of(&**base), &**f, path).is_some_and(|v| came_as_card(v, w, h, pt)))
}

/// These changes make up something as wide as a card, and higher than a title, that begins where banners do.
fn came_as_card(mut v: Vec<Rect>, w: f32, h: f32, pt: f32) -> bool {
    let begins = pt * if h > w * 1.9 { BEGINS.0 } else { BEGINS.1 };
    v.retain(|r| r.y < ZONE * pt);
    while let Some(mut card) = v.pop() {
        // it is in pieces when the card has the page's own colour: an icon, and lines of text
        while let Some(i) = v.iter().position(|r| !r.intersect(&card.grow(24.0 * pt)).is_empty()) {
            card = card.union(&v.swap_remove(i));
        }
        if card.w > w * 0.5 && card.h > 35.0 * pt && card.y < begins + PADDING * pt {
            return true;
        }
    }
    false
}

/// The line that the words are in.
fn whole(at: Rect, lines: &[TextLine]) -> Rect {
    lines.iter().map(|l| l.bounds).find(|b| b.contains(at.center())).unwrap_or(at)
}

/// Lines right above and below.
fn close<'a>(at: Rect, lines: &'a [TextLine], pt: f32) -> impl Iterator<Item = Rect> + 'a {
    lines.iter().map(|l| l.bounds).filter(move |b| {
        let gap = (b.y - at.bottom()).max(at.y - b.bottom());
        b.iou(&at) < 0.3 && gap > -0.3 * at.h && gap < 14.0 * pt
    })
}

/// Where the lines begin that `at` is one of. Those of a banner follow each other closely from its top on.
fn first_line(at: Rect, lines: &[TextLine], pt: f32) -> f32 {
    let mut top = whole(at, lines);
    while let Some(b) = close(top, lines, pt).find(|b| b.y < top.y - 1.0 && b.x < top.right() && top.x < b.right()) {
        top = b;
    }
    top.y
}

/// Large, or in the middle with no line right above or below. A banner has two lines at least, and long ones fill its width,
/// so that they stand in the middle too. A title with a subtitle can't be told from that.
fn is_title(at: Rect, lines: &[TextLine], w: f32, pt: f32) -> bool {
    let me = whole(at, lines);
    if me.h >= LARGE * pt {
        return true;
    }
    (me.center().0 - w / 2.0).abs() < 6.0 * pt && close(me, lines, pt).next().is_none()
}

/// A piece as large as a card changed at the top, and next to nothing below it.
fn came_alone(at: Rect, f: &Frame, base: &Frame, path: &Path, begins: f32) -> bool {
    let Some(mut v) = changes(Thumb::of(&**base), &**f, path) else { return false };
    let p = f.planes();
    let (w, h, pt) = (p.width as f32, p.height as f32, point_scale(p.width, p.height));
    // it is in pieces when the card has the page's own colour: an icon, and lines of text
    let mut card = at;
    while let Some(i) = v.iter().position(|r| r.bottom() < h * 0.5 && !r.intersect(&card.grow(24.0 * pt)).is_empty()) {
        card = card.union(&v.swap_remove(i));
    }
    let rest = v.iter().map(Rect::area).sum::<f32>() / (w * h);
    rest < 0.1 && card.w > w * 0.5 && card.h > 40.0 * pt && card.y < begins + PADDING * pt
}

/// Two edges at the same distance from both sides, and one that runs above the text from one to the other.
fn is_card(at: Rect, t: Thumb, pt: f32, begins: f32) -> bool {
    let cell = |v: f32| (v / 8.0).max(0.0) as usize;
    if t.width < 20 || t.height < 20 || t.px.len() < t.width * t.height {
        return false;
    }
    let px = |x: usize, y: usize| t.px[y.min(t.height - 1) * t.width + x.min(t.width - 1)] as f32;
    let rows = cell(at.y)..(cell(at.bottom()) + 1).min(t.height);
    // on every row of the text, so a round button beside it is none
    let upright = |x: usize| rows.clone().all(|y| (px(x, y) - px(x + 1, y)).abs() > EDGE || (px(x, y) - px(x + 2, y)).abs() > EDGE);
    let tall = (at.h * 0.5).max(10.0 * pt);
    let (above, below) = (cell((at.y - tall).max(0.0)), cell(at.bottom() + tall));
    let goes_on = |x: usize| [above, below].iter().any(|&y| (px(x, y) - px(x + 2, y)).abs() > EDGE);
    let right = |x: usize| t.width.checked_sub(x + 3);
    let sides = (0..cell(at.x).min(t.width / 3)).filter(|&x| upright(x) && goes_on(x));
    for x in sides {
        // the two edges needn't fall on the same block
        let Some(r) = right(x).and_then(|r| (r.saturating_sub(1)..=r + 1).find(|&r| r > cell(at.right()) && upright(r) && goes_on(r))) else { continue };
        let line = |y: usize| {
            let (from, to) = (x + 4, r.saturating_sub(3));
            let n = (from..to).filter(|&c| (px(c, y) - px(c, y + 2)).abs() > EDGE).count();
            to > from && n * 10 >= (to - from) * 8
        };
        if (0..cell(at.y.min(begins))).any(line) {
            return true;
        }
    }
    false
}

/// Lines right under each other that all begin as far in as beside an icon, or end so, where people write to the left.
fn beside_icon(at: Rect, lines: &[TextLine], w: f32, pt: f32, begins: f32) -> bool {
    let whole = whole(at, lines);
    close(at, lines, pt).filter(|b| b.center().1 < ZONE * pt).any(|b| {
        // a list of the page has such rows too, but lower
        if b.y.min(whole.y) > begins + PADDING * pt {
            return false;
        }
        let left = (b.x - whole.x).abs() < 4.0 * pt && whole.x > ICON * pt && whole.x < 0.35 * w;
        let (r, s) = (w - b.right(), w - whole.right());
        let right = (r - s).abs() < 4.0 * pt && s > ICON * pt && s < 0.35 * w;
        // centred lines have both alike
        let centred = (b.center().0 - w / 2.0).abs() < 6.0 * pt && (whole.center().0 - w / 2.0).abs() < 6.0 * pt;
        (left || right) && !centred
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 160;
    const H: usize = 340;

    struct Shot(Vec<u8>);

    impl Shot {
        fn new(light: u8) -> Shot {
            Shot(vec![light; W * H])
        }
        /// In blocks.
        fn fill(mut self, x: usize, y: usize, w: usize, h: usize, v: u8) -> Shot {
            (y..y + h).for_each(|y| self.0[y * W + x..][..w].fill(v));
            self
        }
        fn card(&self, at: Rect) -> bool {
            is_card(at, Thumb { px: &self.0, width: W, height: H }, 3.0, 225.0)
        }
    }

    #[test]
    fn what_came_at_the_top_is_a_card_or_a_title() {
        let (w, h, pt) = (1284.0, 2778.0, 3.0);
        let at = |x: f32, y: f32, w: f32, h: f32| Rect::new(x * pt, y * pt, w * pt, h * pt);
        assert!(came_as_card(vec![at(8.0, 50.0, 412.0, 84.0)], w, h, pt));
        // in pieces, beside a wheel that turned
        assert!(came_as_card(vec![at(22.0, 74.0, 36.0, 36.0), at(72.0, 74.0, 150.0, 14.0), at(72.0, 96.0, 220.0, 14.0), at(180.0, 300.0, 70.0, 200.0)], w, h, pt));
        assert!(!came_as_card(vec![at(60.0, 66.0, 300.0, 30.0)], w, h, pt), "a title that tells the new value");
        assert!(!came_as_card(vec![at(180.0, 100.0, 70.0, 200.0)], w, h, pt), "the wheel itself");
        assert!(!came_as_card(Vec::new(), w, h, pt));
    }

    /// A line of text in the zone, in pixels at 3 to a point.
    const TEXT: Rect = Rect::new(240.0, 260.0, 400.0, 50.0);

    #[test]
    fn a_card_is_told_by_its_edges() {
        for (page, card) in [(242, 255), (20, 60), (128, 100)] {
            assert!(Shot::new(page).fill(3, 20, 154, 28, card).card(TEXT), "{page} {card}");
        }
        assert!(!Shot::new(242).card(TEXT));
        // a page's own bar goes from side to side
        assert!(!Shot::new(242).fill(0, 0, W, 45, 255).card(TEXT));
        // round buttons on both sides of a title, and a card of the page under it
        assert!(!Shot::new(242).fill(6, 27, 16, 16, 255).fill(138, 27, 16, 16, 255).fill(6, 52, 148, 200, 255).card(TEXT));
        // the first card of a page that has a bar above it
        assert!(!Shot::new(242).fill(6, 30, 148, 200, 255).card(TEXT));
        // a picture that fills the top
        assert!(!Shot::new(242).fill(0, 0, W, 60, 90).card(TEXT));
        assert!(!is_card(TEXT, Thumb { px: &[1, 2, 3], width: W, height: H }, 3.0, 225.0));
    }

    fn line(x: f32, y: f32, w: f32) -> TextLine {
        TextLine { text: "a".into(), bounds: Rect::new(x, y, w, 50.0), confidence: 1.0, words: Vec::new() }
    }

    #[test]
    fn lines_beside_an_icon_are_a_banners() {
        let w = 1284.0;
        let two = |a: TextLine, b: TextLine| beside_icon(a.bounds, &[a.clone(), b], w, 3.0, 225.0);
        assert!(two(line(210.0, 200.0, 300.0), line(212.0, 262.0, 700.0)));
        // from right to left
        assert!(two(line(774.0, 200.0, 300.0), line(372.0, 262.0, 700.0)));
        // a list with icons under the page's bar
        assert!(!two(line(210.0, 330.0, 300.0), line(212.0, 392.0, 700.0)));
        // a large title with its first lines, a centred title with its subtitle, a title alone
        assert!(!two(line(60.0, 260.0, 300.0), line(60.0, 330.0, 700.0)));
        assert!(!two(line(492.0, 200.0, 300.0), line(442.0, 262.0, 400.0)));
        assert!(!beside_icon(TEXT, &[], w, 3.0, 225.0));
    }

    #[test]
    fn lines_are_followed_up_to_the_first() {
        // a banner's name, and two lines of text
        let v = [line(210.0, 200.0, 300.0), line(212.0, 262.0, 700.0), line(212.0, 324.0, 500.0), line(210.0, 700.0, 300.0)];
        assert_eq!(first_line(v[2].bounds, &v, 3.0), 200.0);
        assert_eq!(first_line(v[3].bounds, &v, 3.0), 700.0);
        // a row under a page's bar and the title in it are apart
        let v = [line(500.0, 230.0, 300.0), line(90.0, 350.0, 700.0)];
        assert_eq!(first_line(v[1].bounds, &v, 3.0), 350.0);
    }

    /// Without the phone's word: no text of a banner passes for a title, whatever its length, on any screen, with an icon
    /// beside it or without. Titles do.
    #[test]
    fn a_banners_text_is_no_title() {
        let screens = [(320.0, 2.0), (375.0, 2.0), (375.0, 3.0), (393.0, 3.0), (440.0, 3.0), (667.0, 2.0), (956.0, 3.0)];
        let at = |x: f32, y: f32, w: f32, h: f32, pt: f32| TextLine { text: "a".into(), bounds: Rect::new(x * pt, y * pt, w * pt, h * pt), confidence: 1.0, words: Vec::new() };
        for (w, pt) in screens {
            // on a phone on its side the card is in the middle
            let (card, wide) = if w > 500.0 { ((w - 400.0) / 2.0, 400.0) } else { (8.0, w - 16.0) };
            for (indent, icon) in [(14.0, false), (64.0, true)] {
                let most = wide - indent - 14.0;
                for name in [30.0, 80.0, most * 0.5, most] {
                    let mut long = 20.0;
                    while long <= most {
                        // written to the right, and to the left
                        for rtl in [false, true] {
                            let x = |l: f32| if rtl { w - card - indent - l } else { card + indent };
                            let v = [at(x(name), 62.0, name, 15.0, pt), at(x(long), 81.0, long, 15.0, pt)];
                            for l in &v {
                                assert!(!is_title(l.bounds, &v, w * pt, pt), "{w} {pt} icon {icon} {name} {long} {rtl}");
                            }
                        }
                        long += 7.0;
                    }
                }
            }
            for long in [20.0, 90.0, 200.0] {
                let v = [at((w - long) / 2.0, 70.0, long, 17.0, pt), at(16.0, 70.0, 40.0, 17.0, pt), at(20.0, 130.0, 200.0, 17.0, pt)];
                assert!(is_title(v[0].bounds, &v, w * pt, pt), "{w} {long}");
                // with a subtitle nobody can tell
                let v = [at((w - long) / 2.0, 62.0, long, 17.0, pt), at((w - 120.0) / 2.0, 81.0, 120.0, 12.0, pt)];
                assert!(!is_title(v[0].bounds, &v, w * pt, pt));
            }
            let v = [at(16.0, 100.0, 150.0, 30.0, pt), at(20.0, 140.0, 200.0, 17.0, pt)];
            assert!(is_title(v[0].bounds, &v, w * pt, pt));
        }
    }
}
