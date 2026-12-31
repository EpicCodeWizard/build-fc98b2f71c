//! Short texts one by one. In a whole picture Windows' recogniser leaves out most single digits and many numbers of two;
//! the same drawn three times side by side it reads. Three equal copies are no proof: whoever asks has to check the answer.

use fast_image_resize::Resizer;

use super::{Ocr, Word};
use crate::plane::Plane;
use crate::{Planes, Rect};

/// What is written gets this high, in pixels; the engine is given pictures under 1000 pixels as they are.
const HIGH: f32 = 44.0;
const GAP: usize = 24;
const EDGE: usize = 40;
const LINE: usize = 110;
const AT_ONCE: usize = 8;

/// One text of a picture, dark on white.
struct Cut {
    px: Vec<u8>,
    w: usize,
    h: usize,
}

fn cut(luma: &Plane, r: &Rect) -> Option<Cut> {
    let (x, y, w, h) = r.grow(0.25 * r.h).pixels(luma.w, luma.h)?;
    let part = luma.crop(x, y, w, h)?;
    let mut all: Vec<u8> = (0..h).flat_map(|y| part.row(y).iter().copied()).collect();
    let mut sorted = all.clone();
    let mid = sorted.len() / 2;
    let ground = *sorted.select_nth_unstable(mid).1;
    let most = all.iter().map(|v| v.abs_diff(ground)).max()?;
    // nothing there, or cut off: "Wed" without its W reads as "ed", three times over
    let drawn = |v: &u8| v.abs_diff(ground) as u32 * 4 > most as u32;
    if most < 14 || all.chunks_exact(w).any(|l| [&l[0], &l[w - 1]].into_iter().any(drawn)) {
        return None;
    }
    all.iter_mut().for_each(|v| *v = 255 - (v.abs_diff(ground) as u32 * 255 / most as u32) as u8);
    let k = HIGH / r.h.max(1.0);
    let (tw, th) = (((w as f32 * k) as usize).max(1), ((h as f32 * k) as usize).clamp(1, LINE - 20));
    let mut px = Vec::new();
    Plane::new(&all, w, w, h)?.scale(&mut Resizer::new(), tw, th, &mut px).ok()?;
    Some(Cut { px, w: tw, h: th })
}

/// What the three copies agree on. `slots`: where each begins, and how wide it is.
fn thrice(mut words: Vec<&Word>, slots: [f32; 3], wide: f32) -> Option<String> {
    words.sort_by(|a, b| a.bounds.x.total_cmp(&b.bounds.x));
    if words.iter().any(|w| w.bounds.w > wide + GAP as f32) {
        // read as one word: 999
        let all: Vec<char> = words.iter().flat_map(|w| w.text.chars()).filter(|c| !c.is_whitespace()).collect();
        let n = all.len() / 3;
        return ((1..=4).contains(&n) && all.len() == 3 * n && all[..n] == all[n..2 * n] && all[..n] == all[2 * n..]).then(|| all[..n].iter().collect());
    }
    let copy = |x: f32| {
        let own = words.iter().filter(|w| (x - 0.5 * GAP as f32..x + wide + 0.5 * GAP as f32).contains(&w.bounds.center().0));
        own.map(|w| w.text.trim()).collect::<Vec<_>>().join(" ")
    };
    let [a, b, c] = slots.map(copy);
    (!a.is_empty() && a == b && a == c).then_some(a)
}

/// The text in each of these places, tight around what is written there. None where the copies don't agree.
pub(super) fn read_each(o: &dyn Ocr, p: &Planes, places: &[Rect]) -> Vec<Option<String>> {
    let Some(luma) = Plane::luma(p) else { return vec![None; places.len()] };
    let mut out = Vec::with_capacity(places.len());
    for part in places.chunks(AT_ONCE) {
        let cuts: Vec<Option<Cut>> = part.iter().map(|r| cut(&luma, r)).collect();
        let w = cuts.iter().flatten().map(|c| 3 * c.w + 2 * GAP + 2 * EDGE).max().unwrap_or(0);
        if w == 0 {
            out.extend(part.iter().map(|_| None));
            continue;
        }
        let (w, h) = (w.next_multiple_of(2), (part.len() * LINE + EDGE).next_multiple_of(2));
        let mut y = vec![255u8; w * h];
        for (i, c) in cuts.iter().enumerate().filter_map(|(i, c)| Some((i, c.as_ref()?))) {
            for copy in 0..3 {
                let (x0, y0) = (EDGE + copy * (c.w + GAP), EDGE / 2 + i * LINE + (LINE - c.h) / 2);
                for (n, row) in c.px.chunks_exact(c.w).enumerate() {
                    y[(y0 + n) * w + x0..][..c.w].copy_from_slice(row);
                }
            }
        }
        let grey = vec![128u8; w / 2 * (h / 2)];
        let lines = o.read(&Planes { y: &y, u: &grey, v: &grey, stride_y: w, stride_u: w / 2, stride_v: w / 2, width: w as u32, height: h as u32 }, None);
        out.extend(cuts.iter().enumerate().map(|(i, c)| {
            let c = c.as_ref()?;
            let top = (EDGE / 2 + i * LINE) as f32;
            let own = lines.iter().flat_map(|l| &l.words).filter(|w| (top..top + LINE as f32).contains(&w.bounds.center().1)).collect();
            thrice(own, [0, 1, 2].map(|n| (EDGE + n * (c.w + GAP)) as f32), c.w as f32)
        }));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_copies_have_to_agree() {
        let w = |t: &str, x: f32, w: f32| Word { text: t.into(), bounds: Rect::new(x, 10.0, w, 40.0) };
        let read = |v: &[Word]| thrice(v.iter().collect(), [40.0, 124.0, 208.0], 60.0);
        assert_eq!(read(&[w("10", 50.0, 40.0), w("10", 218.0, 40.0), w("10", 134.0, 40.0)]).as_deref(), Some("10"));
        assert_eq!(read(&[w("999", 45.0, 200.0)]).as_deref(), Some("9"));
        assert_eq!(read(&[w("99", 45.0, 120.0), w("9", 210.0, 30.0)]).as_deref(), Some("9"));
        assert_eq!(read(&[w("8", 50.0, 30.0), w("8", 134.0, 30.0)]), None);
        assert_eq!(read(&[w("8", 50.0, 30.0), w("8", 134.0, 30.0), w("6", 218.0, 30.0)]), None);
        assert_eq!(read(&[w("9999", 45.0, 200.0)]), None);
        assert_eq!(read(&[]), None);
    }

    #[test]
    fn what_is_cut_off_is_not_read() {
        let (w, h) = (120, 60);
        let mut y = vec![0u8; w * h];
        // upright strokes, as thin as those of digits
        for (r, x) in (20..40).flat_map(|r| [30, 50, 86].map(|x| (r, x))) {
            y[r * w + x..r * w + x + 4].fill(200);
        }
        let p = Plane::new(&y, w, w, h).unwrap();
        assert!(cut(&p, &Rect::new(30.0, 20.0, 60.0, 20.0)).is_some());
        assert!(cut(&p, &Rect::new(37.0, 20.0, 53.0, 20.0)).is_none(), "its first stroke is cut");
        assert!(cut(&p, &Rect::new(30.0, 20.0, 53.0, 20.0)).is_none(), "its last stroke is cut");
        assert!(cut(&p, &Rect::new(2.0, 2.0, 20.0, 10.0)).is_none(), "nothing there");
    }
}
