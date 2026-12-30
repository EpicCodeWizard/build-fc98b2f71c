//! Which line of text an agent means. A label of its own beats the same words inside another line, and words in a
//! breadcrumb or a sentence are no label at all.

use proto::TextMatch;
use vision::{Found, Match, TextLine, TextQuery};

/// How many near misses an error names, and how long each may be: enough to choose from, no more of the screen.
const NAMED: usize = 3;
const LONG: usize = 40;

#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
enum Kind {
    /// Only for the error.
    Poor,
    /// The words are in a short line with others: maybe the label, unless a better one shows up.
    Part,
    /// The whole line, or the label at the start of a row whose value stands apart from it.
    Label,
}

pub struct Pick {
    pub found: Found,
    /// Nothing better can turn up.
    pub sure: bool,
}

/// Scores of `vision::find_all`: a whole line is above this, and words inside one above the next.
const WHOLE: f32 = 0.96;
const WORDS: f32 = 0.88;

fn breadcrumb(line: &str) -> bool {
    ['\u{2192}', '\u{203a}', '\u{bb}', '\u{25b8}', '\u{27a1}'].iter().any(|c| line.contains(*c)) || ["->", "=>", " > "].iter().any(|s| line.contains(s))
}

fn letters(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// The reader ends a line at an arrow, so a breadcrumb arrives as small labels side by side, under the larger name of
/// what they lead to.
fn piece(l: &TextLine, all: &[TextLine]) -> Kind {
    let (b, h) = (l.bounds, l.bounds.h);
    let beside = |o: &&TextLine| {
        let gap = if o.bounds.x > b.x { o.bounds.x - b.right() } else { b.x - o.bounds.right() };
        (o.bounds.center().1 - b.center().1).abs() < 0.5 * h && gap > 0.0 && gap < 3.0 * h && (0.6..1.6).contains(&(o.bounds.h / h)) && letters(&o.text).len() > 1
    };
    let Some(near) = all.iter().find(beside) else { return Kind::Label };
    let start = b.x.min(near.bounds.x);
    let name = |o: &TextLine| {
        let gap = b.y - o.bounds.bottom();
        gap > -0.3 * h && gap < 1.8 * h && (o.bounds.x - start).abs() < 2.0 * h && o.bounds.h > 1.1 * h
    };
    if all.iter().any(name) { Kind::Poor } else { Kind::Part }
}

fn kind(l: &TextLine, m: &Match, asked: &str, all: &[TextLine]) -> Kind {
    if m.score > WHOLE {
        return piece(l, all);
    }
    if breadcrumb(&m.line) {
        return Kind::Poor;
    }
    if m.score <= WORDS {
        // a close spelling is the reader's slip, but "Keyboards" is another row than "Keyboard"
        let (a, b) = (letters(asked), letters(&m.line));
        let another = a.starts_with(&b) || b.contains(&a);
        return if another || m.score > 0.82 { Kind::Poor } else { Kind::Part };
    }
    let more = m.line.split_whitespace().count().saturating_sub(asked.split_whitespace().count());
    let first = m.bounds.x <= l.bounds.x + l.bounds.h * 0.5;
    let next = l.words.iter().map(|w| w.bounds.x).filter(|x| *x >= m.bounds.right()).min_by(f32::total_cmp);
    if first && next.is_some_and(|x| x - m.bounds.right() > l.bounds.h * 1.5) {
        return Kind::Label;
    }
    // the reader takes the icon at the start of a row for a letter or two
    let icon = l.words.iter().take_while(|w| w.bounds.right() <= m.bounds.x).map(|w| (w.text.chars().count(), w.bounds.right())).collect::<Vec<_>>();
    if let [(n, right)] = icon[..]
        && n <= 3
        && m.bounds.x - right > l.bounds.h * 0.6
        && next.is_none()
    {
        return Kind::Label;
    }
    let sentence = more > 3 && m.line.trim_end().ends_with(['.', '!', '?', ',', ':']);
    if sentence || more > if first { 4 } else { 2 } { Kind::Poor } else { Kind::Part }
}

/// The other label that a target stands below, or right of.
#[derive(Clone, Copy)]
pub enum Beside<'a> {
    Below(&'a str),
    RightOf(&'a str),
}

impl<'a> Beside<'a> {
    fn label(self) -> &'a str {
        match self {
            Beside::Below(l) | Beside::RightOf(l) => l,
        }
    }
}

/// The nearest match in the column under the other label, or in the row to its right, by real overlap of the boxes. Where
/// two are about equally near, or the other label is there twice, all of them are given back: nothing is guessed.
fn beside(lines: &[TextLine], q: &TextQuery, side: Beside) -> Found {
    let a = match vision::find(lines, &side.label().into()) {
        Found::One(m) => m.bounds,
        other => return other,
    };
    let all = vision::find_all(lines, &TextQuery { nth: None, near: None, ..q.clone() });
    let overlap = |a0: f32, a1: f32, b0: f32, b1: f32| a1.min(b1) - a0.max(b0);
    let mut there: Vec<(f32, Match)> = all
        .iter()
        .filter(|m| m.bounds.iou(&a) < 0.3)
        .filter_map(|m| {
            let b = m.bounds;
            match side {
                Beside::Below(_) => (overlap(a.x, a.right(), b.x, b.right()) >= 0.3 * a.w.min(b.w) && b.center().1 > a.bottom()).then(|| ((b.y - a.bottom()).max(0.0), m.clone())),
                Beside::RightOf(_) => (overlap(a.y, a.bottom(), b.y, b.bottom()) >= 0.5 * a.h.min(b.h) && b.center().0 > a.right() && b.x > a.right() - 0.3 * a.h).then(|| ((b.x - a.right()).max(0.0), m.clone())),
            }
        })
        .collect();
    there.sort_by(|x, y| x.0.total_cmp(&y.0));
    let Some((first, _)) = there.first() else { return Found::None { closest: brief(all.into_iter().map(|m| m.line).collect()) } };
    let near = first + (0.75 * a.h).max(0.25 * first);
    let mut same: Vec<Match> = there.into_iter().take_while(|t| t.0 <= near).map(|t| t.1).collect();
    match same.len() {
        1 => Found::One(same.remove(0)),
        _ => Found::Ambiguous(same),
    }
}

pub fn pick(lines: &[TextLine], q: &TextQuery) -> Pick {
    pick_beside(lines, q, None)
}

pub fn pick_beside(lines: &[TextLine], q: &TextQuery, side: Option<Beside>) -> Pick {
    let find = |lines: &[TextLine]| match side {
        Some(s) => beside(lines, q, s),
        None => vision::find(lines, q),
    };
    let cut = |found| match found {
        Found::None { closest } => Found::None { closest: brief(closest) },
        f => f,
    };
    if q.matching != TextMatch::Best {
        return Pick { found: cut(find(lines)), sure: true };
    }
    let alone = TextQuery { nth: None, near: None, ..q.clone() };
    let kinds: Vec<Option<Kind>> = lines.iter().map(|l| vision::find_all(std::slice::from_ref(l), &alone).first().map(|m| kind(l, m, &q.text, lines))).collect();
    // the same words a little smaller are a subtitle or a caption; twice as large, a page's heading
    let tallest = lines.iter().zip(&kinds).filter(|(_, k)| **k == Some(Kind::Label)).map(|(l, _)| l.bounds.h).fold(0.0, f32::max);
    let kinds: Vec<Option<Kind>> = lines
        .iter()
        .zip(kinds)
        .map(|(l, k)| if k == Some(Kind::Label) && (0.6..0.87).contains(&(l.bounds.h / tallest)) { Some(Kind::Part) } else { k })
        .collect();
    let best = kinds.iter().flatten().copied().fold(Kind::Poor, |a, b| if b > a { b } else { a });
    let is_near = |l: &TextLine| q.near.as_deref().or(side.map(Beside::label)).is_some_and(|n| letters(n) == letters(&l.text));
    // lines that hold the words but aren't meant are left out; all others stay, as `near` may name one
    let rest: Vec<TextLine> = lines.iter().zip(&kinds).filter(|(l, k)| k.is_none_or(|k| k == best && k > Kind::Poor) || is_near(l)).map(|(l, _)| l.clone()).collect();
    let found = match find(&rest) {
        Found::None { closest } => {
            let poor = lines.iter().zip(&kinds).filter(|(_, k)| **k == Some(Kind::Poor)).map(|(l, _)| l.text.clone());
            Found::None { closest: brief(poor.chain(closest).collect()) }
        }
        f => f,
    };
    // two halves of a wrapped label are found as one, and only when no single line has it
    Pick { sure: best != Kind::Part, found }
}

/// A candidate with what stands beside or above it, to tell equal ones apart.
pub fn in_context(text: &str, at: vision::Rect, lines: &[TextLine]) -> String {
    let others = || lines.iter().filter(|l| l.bounds.iou(&at) < 0.3 && letters(&l.text).len() > 1);
    let row = others().filter(|l| (l.bounds.center().1 - at.center().1).abs() < 0.5 * at.h).min_by(|a, b| (a.bounds.x - at.x).abs().total_cmp(&(b.bounds.x - at.x).abs()));
    let above = || others().filter(|l| l.bounds.bottom() <= at.y + 0.3 * at.h).max_by(|a, b| a.bounds.y.total_cmp(&b.bounds.y));
    let short = |s: &str| s.chars().take(20).collect::<String>();
    match row {
        Some(l) => format!("{} beside '{}'", short(text), short(&l.text)),
        None => above().map_or_else(|| short(text), |l| format!("{} below '{}'", short(text), short(&l.text))),
    }
}

pub fn brief(v: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for s in v {
        let s = if s.chars().count() > LONG { s.chars().take(LONG).chain(['\u{2026}']).collect() } else { s };
        if !out.contains(&s) {
            out.push(s);
        }
    }
    out.truncate(NAMED);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use vision::{Rect, Word};

    /// Words 10 wide per letter, 10 apart, or as far as `gap` before the word after `|`.
    fn line(text: &str, y: f32) -> TextLine {
        let (mut x, mut words) = (20.0, Vec::new());
        for w in text.split_whitespace() {
            if w == "|" {
                x += 200.0;
                continue;
            }
            let n = w.chars().count() as f32 * 10.0;
            words.push(Word { text: w.into(), bounds: Rect::new(x, y, n, 20.0) });
            x += n + 10.0;
        }
        TextLine { text: text.replace("| ", ""), bounds: Rect::new(20.0, y, x - 30.0, 20.0), confidence: 1.0, words }
    }

    fn y(p: &Pick) -> Option<f32> {
        match &p.found {
            Found::One(m) => Some(m.bounds.y),
            _ => None,
        }
    }

    #[test]
    fn a_row_beats_a_breadcrumb_whatever_their_order() {
        let v = [line("VPN", 100.0), line("General \u{2192} VPN & Device Management", 130.0), line("General", 800.0)];
        let p = pick(&v, &"General".into());
        assert_eq!((y(&p), p.sure), (Some(800.0), true));
        // alone, the breadcrumb is only named
        let p = pick(&v[..2], &"General".into());
        assert!(matches!(&p.found, Found::None { closest } if closest[0].starts_with("General")), "{:?}", p.found);
        // however the reader took the arrow
        for s in ["General -> VPN & Device Management", "General > VPN", "General + VPN & Device Management"] {
            assert_eq!(y(&pick(&[line(s, 1.0)], &"General".into())), None, "{s}");
        }
    }

    #[test]
    fn plurals_and_sentences_are_other_things() {
        assert_eq!(y(&pick(&[line("Keyboards", 1.0), line("Keyboard", 50.0)], &"Keyboard".into())), Some(50.0));
        assert_eq!(y(&pick(&[line("Keyboards", 1.0)], &"Keyboard".into())), None);
        assert_eq!(y(&pick(&[line("Keyboard", 1.0)], &"Keyboards".into())), None);
        assert_eq!(y(&pick(&[line("Turn on Bluetooth to connect to accessories.", 1.0)], &"Bluetooth".into())), None);
        // the agent can still ask for it
        let q = TextQuery { matching: TextMatch::Contains, ..TextQuery::from("Bluetooth") };
        assert_eq!(y(&pick(&[line("Turn on Bluetooth to connect to accessories.", 1.0)], &q)), Some(1.0));
    }

    #[test]
    fn a_value_beside_the_label_does_not_matter_and_other_words_make_it_unsure() {
        let p = pick(&[line("Wi-Fi | Home Network 5G", 1.0)], &"Wi-Fi".into());
        assert_eq!((y(&p), p.sure), (Some(1.0), true));
        let p = pick(&[line("Battery Health", 1.0)], &"Battery".into());
        assert_eq!((y(&p), p.sure), (Some(1.0), false));
        // a slip of the reader
        let p = pick(&[line("Accessibilitv", 1.0)], &"Accessibility".into());
        assert_eq!((y(&p), p.sure), (Some(1.0), false));
    }

    #[test]
    fn an_icon_that_was_read_as_letters_is_no_part_of_the_label() {
        let word = |t: &str, x: f32| Word { text: t.into(), bounds: Rect::new(x, 0.0, t.len() as f32 * 10.0, 20.0) };
        let row = |icon: &str, at: f32| TextLine { text: format!("{icon} Privacy & Security"), bounds: Rect::new(20.0, 0.0, 300.0, 20.0), confidence: 1.0, words: vec![word(icon, 20.0), word("Privacy", at), word("&", at + 80.0), word("Security", at + 100.0)] };
        assert!(pick(&[row("U", 60.0)], &"Privacy & Security".into()).sure);
        assert!(!pick(&[row("My", 50.0)], &"Privacy & Security".into()).sure);
    }

    #[test]
    fn near_and_nth_still_choose_among_equals() {
        let v = [line("Edit", 100.0), line("Edit | x", 200.0), line("Home edit", 205.0), line("Work", 300.0), line("Edit", 310.0)];
        assert!(matches!(pick(&v, &"Edit".into()).found, Found::Ambiguous(_)));
        assert_eq!(y(&pick(&v, &TextQuery { near: Some("Work".into()), .."Edit".into() })), Some(310.0));
        assert_eq!(y(&pick(&v, &TextQuery { nth: Some(1), .."Edit".into() })), Some(100.0));
    }

    #[test]
    fn pieces_of_a_breadcrumb_are_no_labels() {
        let small = |t: &str, x: f32| TextLine { text: t.into(), bounds: Rect::new(x, 130.0, t.len() as f32 * 8.0, 14.0), confidence: 1.0, words: Vec::new() };
        let mut v = vec![line("Hardware Keyboard", 105.0), small("General", 20.0), small("Keyboard", 96.0)];
        assert!(matches!(pick(&v, &"General".into()).found, Found::None { .. }));
        // the name above holds the word, which is worth a second look at most
        assert!(!pick(&v, &"Keyboard".into()).sure);
        v.push(line("Keyboard", 300.0));
        let p = pick(&v, &"Keyboard".into());
        assert_eq!((y(&p), p.sure), (Some(300.0), true));
        // buttons side by side stand further apart, and a Back arrow is no neighbour
        let v = [line("< | x", 1.0), line("Cancel", 100.0), TextLine { bounds: Rect::new(200.0, 100.0, 20.0, 20.0), ..line("OK", 100.0) }];
        assert!(pick(&v, &"Cancel".into()).sure);
    }

    #[test]
    fn a_smaller_copy_gives_way_but_a_heading_does_not_win() {
        let tall = |h: f32, y: f32| TextLine { bounds: Rect::new(20.0, y, 70.0, h), ..line("Battery", y) };
        assert_eq!(y(&pick(&[tall(15.0, 10.0), tall(20.0, 200.0)], &"Battery".into())), Some(200.0));
        assert!(matches!(pick(&[tall(40.0, 10.0), tall(20.0, 200.0)], &"Battery".into()).found, Found::Ambiguous(_)));
    }

    #[test]
    fn equal_ones_are_told_apart_by_their_surroundings() {
        let v = [line("Home", 100.0), line("Edit", 130.0), line("Edit", 300.0), TextLine { bounds: Rect::new(300.0, 300.0, 50.0, 20.0), ..line("Work", 300.0) }];
        assert_eq!(in_context("Edit", v[1].bounds, &v), "Edit below 'Home'");
        assert_eq!(in_context("Edit", v[2].bounds, &v), "Edit beside 'Work'");
    }

    fn at(text: &str, x: f32, y: f32, h: f32) -> TextLine {
        let w = text.chars().count() as f32 * h * 0.5;
        TextLine { text: text.into(), bounds: Rect::new(x, y, w, h), confidence: 1.0, words: Vec::new() }
    }

    fn chosen(v: &[TextLine], side: Beside) -> Option<(f32, f32)> {
        match pick_beside(v, &"Edit".into(), Some(side)).found {
            Found::One(m) => Some((m.bounds.x, m.bounds.y)),
            _ => None,
        }
    }

    fn several(v: &[TextLine], side: Beside) -> usize {
        match pick_beside(v, &"Edit".into(), Some(side)).found {
            Found::Ambiguous(v) => v.len(),
            _ => 0,
        }
    }

    #[test]
    fn below_and_right_of_go_by_the_column_and_the_row() {
        // a grid: two columns, two rows, at a normal and at a large text size
        for h in [20.0, 60.0] {
            let v = [at("Work", 20.0, 100.0, h), at("Home", 500.0, 100.0, h), at("Edit", 20.0, 100.0 + 3.0 * h, h), at("Edit", 500.0, 100.0 + 3.0 * h, h), at("Edit", 20.0, 100.0 + 9.0 * h, h)];
            assert_eq!(chosen(&v, Beside::Below("Work")), Some((20.0, 100.0 + 3.0 * h)));
            assert_eq!(chosen(&v, Beside::Below("Home")), Some((500.0, 100.0 + 3.0 * h)));
            assert_eq!(chosen(&v, Beside::RightOf("Work")), None, "nothing in that row");
        }
        // two columns under one wide heading are equally near
        let v = [at("All of your accounts on this phone", 20.0, 100.0, 40.0), at("Edit", 40.0, 180.0, 20.0), at("Edit", 500.0, 182.0, 20.0)];
        assert_eq!(several(&v, Beside::Below("All of your accounts on this phone")), 2);
        // two that stand close together under each other, seen from far above
        let v = [at("Work", 20.0, 100.0, 20.0), at("Edit", 20.0, 600.0, 20.0), at("Edit", 20.0, 660.0, 20.0)];
        assert_eq!(several(&v, Beside::Below("Work")), 2);
        // the label twice: nobody knows which
        let v = [at("Work", 20.0, 100.0, 20.0), at("Work", 20.0, 500.0, 20.0), at("Edit", 300.0, 100.0, 20.0)];
        assert_eq!((chosen(&v, Beside::RightOf("Work")), several(&v, Beside::RightOf("Work"))), (None, 2));
    }

    #[test]
    fn right_of_on_a_lying_screen_and_with_right_to_left_text() {
        // landscape: rows are long, and the next row is close
        let v = [at("Wi-Fi", 100.0, 200.0, 40.0), at("Edit", 2400.0, 200.0, 40.0), at("Edit", 2400.0, 260.0, 40.0), at("Edit", 700.0, 205.0, 40.0)];
        assert_eq!(chosen(&v, Beside::RightOf("Wi-Fi")), Some((700.0, 205.0)));
        // half a row lower is another row
        let v = [at("Wi-Fi", 100.0, 200.0, 40.0), at("Edit", 700.0, 235.0, 40.0)];
        assert_eq!(chosen(&v, Beside::RightOf("Wi-Fi")), None);
        // right to left: the control stands left of its label, which is not right of it
        let rtl = "\u{5e2}\u{5d1}\u{5d5}\u{5d3}\u{5d4}";
        let v = [at(rtl, 900.0, 100.0, 20.0), at("Edit", 40.0, 100.0, 20.0), at("Edit", 900.0, 160.0, 20.0)];
        assert_eq!(chosen(&v, Beside::RightOf(rtl)), None);
        assert_eq!(chosen(&v, Beside::Below(rtl)), Some((900.0, 160.0)));
    }

    #[test]
    fn errors_quote_little() {
        let v = brief(vec!["x".repeat(500), "a".into(), "a".into(), "b".into(), "c".into()]);
        assert_eq!((v.len(), v[0].chars().count()), (3, 41));
    }
}
