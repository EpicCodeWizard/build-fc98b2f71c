//! `observe: "changes"`: what differs in words from the last whole view that a client was given. The pixels decide what
//! differs; the reader only says it. Whenever words can't say all of it, the whole screen goes instead.

use vision::{Rect, TextLine, point_scale};

/// So many such answers in a row, then the whole screen again: the client may not have the earlier one any more.
pub const MOST_IN_A_ROW: u8 = 3;
/// With more lines than this gone or new it is another screen.
const MOST_LINES: usize = 12;
/// A text caret, in points. It blinks, and says nothing.
const CARET: (f32, f32) = (4.0, 40.0);
/// Half the pointer's disc in points, with room for the blocks in which changes come.
const POINTER: f32 = 14.0;

#[derive(Debug, PartialEq)]
pub enum Delta {
    /// Not a pixel differs but where our pointer is or was.
    Same,
    /// Indices into the old lines that are gone, and into the new ones that came.
    Lines { gone: Vec<usize>, new: Vec<usize> },
}

/// `said`: the letters of an answer in words. Given only if it is under half of what the whole costs, in tokens.
pub fn clearly_less(said: usize, whole_tokens: usize) -> bool {
    said / 4 * 2 < whole_tokens
}

/// Wholly where our pointer stood or stands.
fn ours(b: &Rect, pointer: [Option<(f32, f32)>; 2], pt: f32) -> bool {
    let r = POINTER * pt;
    pointer.iter().flatten().any(|p| b.x >= p.0 - r && b.right() <= p.0 + r && b.y >= p.1 - r && b.bottom() <= p.1 + r)
}

fn caret(b: &Rect, pt: f32) -> bool {
    b.w <= CARET.0 * pt + 8.0 && b.h <= CARET.1 * pt
}

/// A change of colour that tells nothing: under our pointer, or in a box of `changed` that is a caret.
pub fn ignored(cell: &Rect, changed: &[Rect], pointer: [Option<(f32, f32)>; 2], size: (u32, u32)) -> bool {
    let pt = point_scale(size.0, size.1);
    ours(cell, pointer, pt) || changed.iter().any(|b| caret(b, pt) && b.contains(cell.center()))
}

/// `changed`: the boxes in which the two pictures differ. `pointer`: where it stood then and stands now.
/// None: words can't say it.
pub fn between(old: &[TextLine], new: &[TextLine], changed: &[Rect], pointer: [Option<(f32, f32)>; 2], size: (u32, u32)) -> Option<Delta> {
    let pt = point_scale(size.0, size.1);
    let changed: Vec<Rect> = changed.iter().copied().filter(|b| !ours(b, pointer, pt)).collect();
    if changed.is_empty() {
        return Some(Delta::Same);
    }
    let touched = |l: &TextLine| changed.iter().any(|b| !b.intersect(&l.bounds).is_empty());
    let has = |v: &[TextLine], l: &TextLine| v.iter().any(|o| o.text == l.text && o.bounds.iou(&l.bounds) > 0.5);
    // a line where no pixel changed is the same, however it was read this time
    let differ = |v: &[TextLine], other: &[TextLine]| v.iter().enumerate().filter(|(_, l)| touched(l) && !has(other, l)).map(|(i, _)| i).collect::<Vec<_>>();
    let (gone, came) = (differ(old, new), differ(new, old));
    if gone.len() + came.len() == 0 || gone.len() + came.len() > MOST_LINES {
        return None;
    }
    let said: Vec<Rect> = gone.iter().map(|i| old[*i].bounds).chain(came.iter().map(|i| new[*i].bounds)).map(|r| r.grow(6.0 * pt)).collect();
    changed.iter().all(|b| caret(b, pt) || covered(*b, &said)).then_some(Delta::Lines { gone, new: came })
}

/// No part of `b` lies outside all of `by`. Changes come in blocks of 8 pixels, so that is the step.
fn covered(b: Rect, by: &[Rect]) -> bool {
    let steps = |from: f32, long: f32| (0..(long / 8.0).ceil().max(1.0) as usize).map(move |i| (from + 8.0 * i as f32 + 4.0).min(from + long - 0.5));
    steps(b.y, b.h).all(|y| steps(b.x, b.w).all(|x| by.iter().any(|r| r.contains((x, y)))))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (u32, u32) = (1284, 2778);

    fn line(text: &str, y: f32) -> TextLine {
        TextLine { text: text.into(), bounds: Rect::new(100.0, y, 300.0, 48.0), confidence: 1.0, words: Vec::new() }
    }

    fn old() -> Vec<TextLine> {
        vec![line("Edit", 200.0), line("Wi-Fi", 600.0), line("Bluetooth", 800.0)]
    }

    fn at(changed: &[Rect], new: &[TextLine]) -> Option<Delta> {
        between(&old(), new, changed, [Some((1200.0, 2600.0)), None], SIZE)
    }

    #[test]
    fn words_that_changed_are_told() {
        let mut new = old();
        new[0].text = "Done".into();
        assert_eq!(at(&[Rect::new(96.0, 200.0, 200.0, 48.0)], &new), Some(Delta::Lines { gone: vec![0], new: vec![0] }));
        // a row that left
        assert_eq!(at(&[Rect::new(96.0, 800.0, 312.0, 48.0)], &old()[..2]), Some(Delta::Lines { gone: vec![2], new: vec![] }));
    }

    #[test]
    fn what_words_cannot_say_is_never_left_out() {
        let mut new = old();
        new[0].text = "Done".into();
        let words = Rect::new(96.0, 200.0, 200.0, 48.0);
        // a switch beside a row, a picture, a highlight wider than the line
        for other in [Rect::new(1000.0, 600.0, 150.0, 90.0), Rect::new(0.0, 1200.0, 1284.0, 400.0), Rect::new(0.0, 580.0, 1284.0, 96.0)] {
            assert_eq!(at(&[other], &old()), None, "{other:?} alone");
            assert_eq!(at(&[words, other], &new), None, "{other:?} beside a word");
        }
        // read the same, but it looks different
        assert_eq!(at(&[words], &old()), None);
    }

    #[test]
    fn same_only_without_any_change_but_our_pointer() {
        assert_eq!(at(&[], &old()), Some(Delta::Same));
        assert_eq!(at(&[Rect::new(1176.0, 2576.0, 48.0, 48.0)], &old()), Some(Delta::Same));
        // as small, where the pointer isn't
        assert_eq!(at(&[Rect::new(600.0, 600.0, 48.0, 48.0)], &old()), None);
    }

    #[test]
    fn a_reader_that_slips_where_nothing_changed_is_not_believed() {
        let mut new = old();
        new[1].text = "Wl-Fi".into();
        new[0].text = "Done".into();
        assert_eq!(at(&[Rect::new(96.0, 200.0, 200.0, 48.0)], &new), Some(Delta::Lines { gone: vec![0], new: vec![0] }));
    }

    #[test]
    fn words_are_given_only_where_they_save_much() {
        // beside a picture of some 1,400 tokens, and beside a text view of 40
        assert!(clearly_less(600, 1400));
        assert!(!clearly_less(600, 40) && !clearly_less(200, 100));
    }

    #[test]
    fn another_screen_is_shown_whole() {
        let many: Vec<_> = (0..14).map(|i| line(&format!("row {i}"), 200.0 + 60.0 * i as f32)).collect();
        assert_eq!(between(&[], &many, &[Rect::new(90.0, 190.0, 320.0, 900.0)], [None, None], SIZE), None);
    }
}
