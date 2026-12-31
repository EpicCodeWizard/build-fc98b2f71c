use proto::TextMatch;

use crate::direction;
use crate::{Rect, TextLine};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextQuery {
    pub text: String,
    pub matching: TextMatch,
    /// From 1, top to bottom.
    pub nth: Option<u32>,
    /// Prefer the match closest to this label.
    pub near: Option<String>,
    /// Native pixels.
    pub region: Option<Rect>,
}

impl From<&str> for TextQuery {
    fn from(text: &str) -> Self {
        TextQuery { text: text.into(), ..Default::default() }
    }
}

impl TextQuery {
    /// None when the target has no `text`. `scale` turns the client's image pixels into native ones.
    pub fn of(t: &proto::Target, scale: f32) -> Option<TextQuery> {
        Some(TextQuery {
            text: t.text.clone()?,
            matching: t.matching.unwrap_or_default(),
            nth: t.nth,
            near: t.near.clone(),
            region: t.region.map(|r| Rect::from(r).scaled(scale)),
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    /// The matched words as read.
    pub text: String,
    /// The whole line they are in.
    pub line: String,
    /// Around the matched words only. Its centre is where to tap.
    pub bounds: Rect,
    /// 1 is an exact whole line, above 0.9 exact words inside one, below that part of a word or a
    /// close spelling.
    pub score: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Found {
    One(Match),
    /// Equally good, top to bottom. Never one entry.
    Ambiguous(Vec<Match>),
    /// Near misses for the error, best first.
    None { closest: Vec<String> },
}

const WHOLE: f32 = 1.0;
const WORDS: f32 = 0.95;
const PART: f32 = 0.86;
/// Close spellings score their similarity times this.
const FUZZY: f32 = 0.8;
const FUZZY_FLOOR: f32 = 0.78;
/// Taken off for another case, and for look-alike letters or spacing.
const CASE: f32 = 0.01;
const LOOSE: f32 = 0.03;

/// Text folded for comparing, with where each kept character came from.
struct Folded {
    c: Vec<char>,
    /// `(word, position in the word from 0 to 1, end of it)`.
    at: Vec<(usize, f32, f32)>,
}

/// Lower case, plain quotes and dashes, dots for an ellipsis.
fn plain(c: char, mut out: impl FnMut(char)) {
    match c {
        '\u{2018}' | '\u{2019}' | '\u{201b}' | '\u{2032}' | '`' | '\u{b4}' => out('\''),
        '\u{201c}' | '\u{201d}' | '\u{201f}' | '\u{2033}' => out('"'),
        '\u{2010}'..='\u{2015}' | '\u{2212}' => out('-'),
        '\u{2026}' => (0..3).for_each(|_| out('.')),
        '\u{200b}'..='\u{200f}' | '\u{feff}' | '\u{ad}' => {}
        c => c.to_lowercase().for_each(out),
    }
}

/// Look-alikes become one letter; punctuation is dropped.
fn loose(c: char, mut out: impl FnMut(char)) {
    plain(c, |c| match c {
        'i' | 'l' | '1' | '|' | '!' | 'í' | 'ı' => out('l'),
        'o' | '0' => out('o'),
        c if c.is_alphanumeric() => out(c),
        // symbols such as + and % carry meaning, unlike quotes, dots and dashes
        '+' | '%' | '&' | '@' | '#' | '$' | '€' | '£' | '=' | '*' | '<' | '>' => out(c),
        _ => {}
    });
}

fn strict_text(s: &str) -> String {
    let mut o = String::new();
    for w in s.split_whitespace() {
        if !o.is_empty() {
            o.push(' ');
        }
        w.chars().for_each(|c| plain(c, |c| o.push(c)));
    }
    o
}

fn loose_text(s: &str) -> Vec<char> {
    let mut o = Vec::new();
    s.chars().for_each(|c| loose(c, |c| o.push(c)));
    if o.is_empty() {
        // all punctuation: compare it as it is
        s.chars().filter(|c| !c.is_whitespace()).for_each(|c| plain(c, |c| o.push(c)));
    }
    o
}

fn fold(line: &TextLine) -> Folded {
    let mut f = Folded { c: Vec::new(), at: Vec::new() };
    let mut whole = [(line.text.as_str(), 0)];
    let words: &mut dyn Iterator<Item = (&str, usize)> =
        if line.words.is_empty() { &mut whole.iter_mut().map(|w| *w) } else { &mut line.words.iter().enumerate().map(|(i, w)| (w.text.as_str(), i)) };
    for (w, i) in words {
        let n = w.chars().count().max(1) as f32;
        for (k, c) in w.chars().enumerate() {
            loose(c, |c| {
                f.c.push(c);
                f.at.push((i, k as f32 / n, (k + 1) as f32 / n));
            });
        }
    }
    f
}

fn word_box(line: &TextLine, i: usize) -> Rect {
    line.words.get(i).map_or(line.bounds, |w| w.bounds)
}

/// Around folded characters `from..to`.
fn cut(line: &TextLine, f: &Folded, from: usize, to: usize) -> (Rect, String) {
    let ((w0, x0, _), (w1, _, x1)) = (f.at[from], f.at[to - 1]);
    let mut r = Rect::default();
    let mut text = String::new();
    for w in w0..=w1 {
        let b = word_box(line, w);
        let (s, e) = (if w == w0 { x0 } else { 0.0 }, if w == w1 { x1 } else { 1.0 });
        r = r.union(&Rect::new(b.x + b.w * s, b.y, b.w * (e - s), b.h));
        let t = line.words.get(w).map_or(line.text.as_str(), |w| w.text.as_str());
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(t);
    }
    (r, text)
}

/// The match to act on, with `nth` and `near` applied.
pub fn find(lines: &[TextLine], q: &TextQuery) -> Found {
    let all = find_all(lines, q);
    let Some(best) = all.first().map(|m| m.score) else {
        return Found::None { closest: closest(lines, q) };
    };
    let tol = if best <= FUZZY { 0.03 } else { 0.004 };
    let top_down = |mut v: Vec<Match>| {
        v.sort_by(|a, b| a.bounds.y.total_cmp(&b.bounds.y).then(a.bounds.x.total_cmp(&b.bounds.x)));
        v
    };
    let tier: Vec<Match> = all.iter().filter(|m| m.score >= best - tol).cloned().collect();
    if let Some(n) = q.nth {
        let i = n.max(1) as usize - 1;
        // the best kind first; when it has too few, everything that holds the words
        let v = if i < tier.len() { tier } else { all.into_iter().filter(|m| best <= FUZZY || m.score > FUZZY).collect() };
        let v = top_down(v);
        return match v.get(i) {
            Some(m) => Found::One(m.clone()),
            None => Found::None { closest: v.into_iter().take(5).map(|m| short(&m.line)).collect() },
        };
    }
    if tier.len() == 1 || (q.near.is_some() && anchor(lines, q).is_some()) {
        // `find_all` put the nearest first
        return Found::One(tier.into_iter().next().expect("best came from it"));
    }
    Found::Ambiguous(top_down(tier))
}

/// Every match, best first. Ignores `nth`; `near` orders equal ones.
pub fn find_all(lines: &[TextLine], q: &TextQuery) -> Vec<Match> {
    let strict = strict_text(&q.text);
    let want = loose_text(&q.text);
    let trimmed = q.text.trim();
    if want.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<Match> = Vec::new();
    let inside = |r: &Rect| q.region.is_none_or(|a| a.contains(r.center()));
    for l in lines {
        let f = fold(l);
        line_matches(l, &f, q.matching, trimmed, &strict, &want, &mut |m| {
            if inside(&m.bounds) {
                out.push(m)
            }
        });
    }
    if out.is_empty() && want.len() >= 6 {
        // a label that wraps onto a second line
        for (a, b) in wrapped(lines) {
            let j = join(a, b);
            if q.matching != TextMatch::Fuzzy && loose_text(&j.text) == want && inside(&j.bounds) {
                out.push(Match { text: j.text.clone(), line: j.text, bounds: j.bounds, score: WHOLE - LOOSE });
            }
        }
    }
    let from = anchor(lines, q);
    out.sort_by(|a, b| {
        b.score.total_cmp(&a.score).then_with(|| match &from {
            Some(n) => distance(&a.bounds, n).total_cmp(&distance(&b.bounds, n)),
            None => a.bounds.y.total_cmp(&b.bounds.y).then(a.bounds.x.total_cmp(&b.bounds.x)),
        })
    });
    // one piece of text read twice
    let mut kept: Vec<Match> = Vec::with_capacity(out.len());
    for m in out {
        if !kept.iter().any(|k| k.bounds.iou(&m.bounds) > 0.5) {
            kept.push(m);
        }
    }
    kept
}

fn line_matches(l: &TextLine, f: &Folded, mode: TextMatch, asked: &str, strict: &str, want: &[char], add: &mut dyn FnMut(Match)) {
    let n = want.len();
    let have = if f.c.is_empty() { loose_text(&l.text) } else { Vec::new() };
    if f.c == want || (f.c.is_empty() && have == want) {
        let line = l.text.trim();
        let off = if line == asked { 0.0 } else if strict_text(line) == strict { CASE } else { LOOSE };
        add(Match { text: l.text.clone(), line: l.text.clone(), bounds: l.bounds, score: WHOLE - off });
        return;
    }
    if mode == TextMatch::Exact || f.c.is_empty() {
        return;
    }
    let mut hit = false;
    if mode != TextMatch::Fuzzy && f.c.len() > n {
        let mut i = 0;
        while i + n <= f.c.len() {
            if f.c[i..i + n] != *want {
                i += 1;
                continue;
            }
            let starts = i == 0 || f.at[i - 1].0 != f.at[i].0 || f.at[i].1 == 0.0;
            let ends = i + n == f.c.len() || f.at[i + n].0 != f.at[i + n - 1].0;
            // "on" is inside "Contacts", but nobody means that
            if (starts && ends) || n >= 3 || mode == TextMatch::Contains {
                let (bounds, text) = cut(l, f, i, i + n);
                let off = if text.contains(asked) { 0.0 } else if strict_text(&text).contains(strict) { CASE } else { LOOSE };
                add(Match { text, line: l.text.clone(), bounds, score: if starts && ends { WORDS } else { PART } - off });
                hit = true;
            }
            i += n;
        }
    }
    if hit || mode == TextMatch::Contains || n < 4 {
        return;
    }
    if let Some((s, from, to)) = close(f, want) {
        if s >= FUZZY_FLOOR {
            let (bounds, text) = cut(l, f, from, to);
            add(Match { text, line: l.text.clone(), bounds, score: s * FUZZY });
        }
    }
}

/// The run of whole words closest to `want`: similarity and its folded range.
fn close(f: &Folded, want: &[char]) -> Option<(f32, usize, usize)> {
    let mut starts: Vec<usize> = (0..f.c.len()).filter(|&i| i == 0 || f.at[i].0 != f.at[i - 1].0).collect();
    starts.push(f.c.len());
    let mut best: Option<(f32, usize, usize)> = None;
    for a in 0..starts.len() - 1 {
        for b in a + 1..starts.len() {
            let (from, to) = (starts[a], starts[b]);
            let len = to - from;
            if len * 3 < want.len() * 2 {
                continue;
            }
            if len * 2 > want.len() * 3 {
                break;
            }
            let have = &f.c[from..to];
            // "iOS 18" is not a misspelt "iOS 19"
            if !have.iter().filter(|c| c.is_numeric()).eq(want.iter().filter(|c| c.is_numeric())) {
                continue;
            }
            let s = ratio(have, want);
            if best.is_none_or(|b| s > b.0) {
                best = Some((s, from, to));
            }
        }
    }
    best
}

fn ratio(a: &[char], b: &[char]) -> f32 {
    let most = a.len().max(b.len());
    if most == 0 {
        return 1.0;
    }
    1.0 - edits(a, b) as f32 / most as f32
}

/// Levenshtein. `rn` read as `m` is one slip, not two.
fn edits(a: &[char], b: &[char]) -> usize {
    let mut rows = [(0..=b.len()).collect::<Vec<usize>>(), vec![0; b.len() + 1], vec![0; b.len() + 1]];
    for i in 1..=a.len() {
        rows.rotate_right(1);
        let [cur, prev, prev2] = &mut rows;
        // after the first turn `prev` is row i - 1 and `prev2` row i - 2
        cur[0] = i;
        for j in 1..=b.len() {
            let mut d = (prev[j - 1] + (a[i - 1] != b[j - 1]) as usize).min(prev[j] + 1).min(cur[j - 1] + 1);
            if i >= 2 && a[i - 2] == 'r' && a[i - 1] == 'n' && b[j - 1] == 'm' {
                d = d.min(prev2[j - 1] + 1);
            }
            if j >= 2 && b[j - 2] == 'r' && b[j - 1] == 'n' && a[i - 1] == 'm' {
                d = d.min(prev[j - 2] + 1);
            }
            cur[j] = d;
        }
    }
    rows[0][b.len()]
}

/// 0 to 1, forgiving case, spacing, quotes, ellipses and look-alike letters.
pub fn similarity(a: &str, b: &str) -> f32 {
    ratio(&loose_text(a), &loose_text(b))
}

fn closest(lines: &[TextLine], q: &TextQuery) -> Vec<String> {
    let want = loose_text(&q.text);
    let mut v: Vec<(f32, String)> = Vec::new();
    for l in lines {
        let f = fold(l);
        let s = close(&f, &want).map_or(0.0, |c| c.0).max(ratio(&f.c, &want));
        if s >= 0.4 && !v.iter().any(|x| x.1 == l.text) {
            v.push((s, l.text.clone()));
        }
    }
    v.sort_by(|a, b| b.0.total_cmp(&a.0));
    v.into_iter().take(5).map(|x| short(&x.1)).collect()
}

fn short(s: &str) -> String {
    match s.char_indices().nth(80) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.into(),
    }
}

fn anchor(lines: &[TextLine], q: &TextQuery) -> Option<Rect> {
    let near = TextQuery::from(q.near.as_deref()?);
    find_all(lines, &near).first().map(|m| m.bounds)
}

/// Gap between boxes. The same row counts as closer than the next one.
fn distance(a: &Rect, b: &Rect) -> f32 {
    let gap = |a0: f32, a1: f32, b0: f32, b1: f32| (b0 - a1).max(a0 - b1).max(0.0);
    let dx = gap(a.x, a.right(), b.x, b.right());
    let dy = gap(a.y, a.bottom(), b.y, b.bottom());
    // centres break ties inside a row
    dx + 6.0 * dy + 0.01 * (a.center().1 - b.center().1).abs()
}

fn wrapped(lines: &[TextLine]) -> impl Iterator<Item = (&TextLine, &TextLine)> {
    lines.iter().flat_map(move |a| {
        lines
            .iter()
            .filter(move |b| {
                let (p, q) = (&a.bounds, &b.bounds);
                let gap = q.y - p.bottom();
                q.y > p.center().1 && gap < p.h && p.x.max(q.x) < p.right().min(q.right()) && (p.h - q.h).abs() < 0.5 * p.h
            })
            .map(move |b| (a, b))
    })
}

fn join(a: &TextLine, b: &TextLine) -> TextLine {
    TextLine {
        text: format!("{} {}", a.text, b.text),
        bounds: a.bounds.union(&b.bounds),
        confidence: a.confidence.min(b.confidence),
        words: a.words.iter().chain(&b.words).cloned().collect(),
    }
}

/// Sorts top to bottom, and within a row the way it is read: from the right where its letters are mostly Hebrew or
/// Arabic, and on a page that is.
pub fn reading_order(lines: &mut [TextLine]) {
    order_by(lines, |l| l.bounds, |l| &l.text);
}

/// Returns the length of each row.
pub(crate) fn order_by<T>(v: &mut [T], bounds: impl Fn(&T) -> Rect, text: impl Fn(&T) -> &str) -> Vec<usize> {
    let page = direction::mostly_right(v.iter().map(&text));
    v.sort_by(|a, b| bounds(a).center().1.total_cmp(&bounds(b).center().1));
    let (mut i, mut rows) = (0, Vec::new());
    while i < v.len() {
        rows.push(row_len(&v[i..], &bounds));
        let row = i..i + rows[rows.len() - 1];
        i = row.end;
        let row = &mut v[row];
        if direction::row(row.iter().map(&text), page) {
            row.sort_by(|a, b| bounds(b).right().total_cmp(&bounds(a).right()));
        } else {
            row.sort_by(|a, b| bounds(a).x.total_cmp(&bounds(b).x));
        }
    }
    rows
}

/// How many of `v`, sorted by centre, are on the first one's row.
fn row_len<T>(v: &[T], bounds: &impl Fn(&T) -> Rect) -> usize {
    let first = bounds(&v[0]);
    let mut n = 1;
    while n < v.len() {
        let b = bounds(&v[n]);
        if b.center().1 - first.center().1 > 0.4 * first.h.min(b.h) {
            break;
        }
        n += 1;
    }
    n
}

/// Lines in reading order; pieces of one row are joined by two spaces.
pub fn plain_text(lines: &[TextLine]) -> String {
    let mut v: Vec<&TextLine> = lines.iter().collect();
    let rows = order_by(&mut v, |l| l.bounds, |l| &l.text);
    let mut out = String::new();
    let mut i = 0;
    for n in rows {
        for (k, l) in v[i..i + n].iter().enumerate() {
            out.push_str(if k > 0 { "  " } else if i > 0 { "\n" } else { "" });
            out.push_str(l.text.trim());
        }
        i += n;
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::Word;

    /// Words 20 px a letter, 40 px high.
    pub fn line(text: &str, x: f32, y: f32) -> TextLine {
        let mut words = Vec::new();
        let mut at = x;
        for w in text.split(' ') {
            let n = w.chars().count() as f32 * 20.0;
            words.push(Word { text: w.into(), bounds: Rect::new(at, y, n, 40.0) });
            at += n + 10.0;
        }
        TextLine { text: text.into(), bounds: Rect::new(x, y, at - 10.0 - x, 40.0), confidence: 1.0, words }
    }

    fn one(lines: &[TextLine], q: impl Into<TextQuery>) -> Match {
        match find(lines, &q.into()) {
            Found::One(m) => m,
            o => panic!("{o:?}"),
        }
    }

    #[test]
    fn whole_lines_beat_words_beat_parts() {
        let l = [line("Generally off", 0.0, 0.0), line("See General", 0.0, 100.0), line("General", 60.0, 200.0)];
        assert_eq!(one(&l, "General").bounds, l[2].bounds);
        assert_eq!(one(&l, "general").bounds, l[2].bounds);
        let m = one(&l[..2], "General");
        assert_eq!((m.text.as_str(), m.bounds), ("General", l[1].words[1].bounds));
        let m = one(&l[..1], "General");
        assert_eq!(m.bounds, Rect::new(0.0, 0.0, 140.0, 40.0));
        assert_eq!(find_all(&l, &"General".into()).len(), 3);
    }

    #[test]
    fn forgives_what_ocr_gets_wrong() {
        for (seen, asked) in [
            ("Wi-Fi", "WiFi"), ("Wi-Fi", "wi–fi"), ("lnstall", "Install"), ("Terminal 1", "Terminal l"), ("0K", "OK"),
            ("Don\u{2019}t Allow", "Don't Allow"), ("More...", "More…"), ("More", "More…"), ("Soft ware Update", "Software Update"),
            ("SoftwareUpdate", "Software Update"), ("lCloud", "iCloud"), ("Modem Firmware", "Modern Firmware"),
        ] {
            let l = [line(seen, 0.0, 0.0), line("Privacy", 0.0, 90.0)];
            assert_eq!(one(&l, asked).line, seen, "{asked}");
        }
    }

    #[test]
    fn numbers_and_short_words_are_not_guessed() {
        let l = [line("iOS 18", 0.0, 0.0), line("Contacts", 0.0, 50.0), line("Code 482913", 0.0, 100.0)];
        for q in ["iOS 19", "on", "Code 482918", "Zebra", "", "  "] {
            assert!(matches!(find(&l, &q.into()), Found::None { .. }), "{q}");
        }
        let q = TextQuery { matching: TextMatch::Contains, ..TextQuery::from("on") };
        assert_eq!(one(&l, q).line, "Contacts");
    }

    #[test]
    fn matching_modes() {
        let l = [line("Software Updates", 0.0, 0.0)];
        let q = |m| TextQuery { matching: m, ..TextQuery::from("Software Update") };
        assert!(matches!(find(&l, &q(TextMatch::Exact)), Found::None { closest } if closest == ["Software Updates"]));
        assert_eq!(one(&l, q(TextMatch::Best)).text, "Software Updates");
        assert_eq!(one(&l, q(TextMatch::Contains)).text, "Software Updates");
        assert!(one(&l, q(TextMatch::Fuzzy)).score < 0.8);
    }

    #[test]
    fn equal_matches_are_ambiguous_until_told_which() {
        let l = [line("Edit", 900.0, 500.0), line("Home", 0.0, 100.0), line("Edit", 900.0, 100.0), line("Work", 0.0, 500.0), line("Edit photo", 0.0, 900.0)];
        let Found::Ambiguous(v) = find(&l, &"Edit".into()) else { panic!() };
        assert_eq!(v.iter().map(|m| m.bounds.y).collect::<Vec<_>>(), [100.0, 500.0]);
        let q = |nth, near: Option<&str>| TextQuery { nth, near: near.map(Into::into), ..TextQuery::from("Edit") };
        assert_eq!(one(&l, q(Some(2), None)).bounds.y, 500.0);
        assert_eq!(one(&l, q(Some(3), None)).bounds.y, 900.0);
        assert!(matches!(find(&l, &q(Some(4), None)), Found::None { .. }));
        assert_eq!(one(&l, q(None, Some("Work"))).bounds.y, 500.0);
        assert_eq!(one(&l, q(None, Some("Home"))).bounds.y, 100.0);
        assert!(matches!(find(&l, &q(None, Some("Nowhere"))), Found::Ambiguous(_)));
        let q = TextQuery { region: Some(Rect::new(800.0, 400.0, 400.0, 300.0)), ..TextQuery::from("Edit") };
        assert_eq!(one(&l, q).bounds.y, 500.0);
    }

    #[test]
    fn a_wrapped_label_is_found() {
        let l = [line("Allow While", 0.0, 0.0), line("Using App", 0.0, 50.0), line("Using App", 0.0, 900.0)];
        assert_eq!(one(&l, "Allow While Using App").bounds, l[0].bounds.union(&l[1].bounds));
    }

    #[test]
    fn a_double_reading_counts_once() {
        let mut b = line("Edit", 2.0, 1.0);
        b.text = "Edit".into();
        assert_eq!(one(&[line("Edit", 0.0, 0.0), b], "Edit").bounds.x, 0.0);
    }

    #[test]
    fn order_and_text() {
        let mut l = [line("9:41", 0.0, 0.0), line("Off", 900.0, 104.0), line("Bluetooth", 0.0, 100.0), line("Cellular", 0.0, 200.0)];
        l.reverse();
        assert_eq!(plain_text(&l), "9:41\nBluetooth  Off\nCellular");
        reading_order(&mut l);
        assert_eq!(l.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["9:41", "Bluetooth", "Off", "Cellular"]);
        assert_eq!(plain_text(&[]), "");
    }

    #[test]
    fn right_to_left_rows_start_on_the_right() {
        let mut l = [line("الإعدادات", 700.0, 0.0), line("الشبكة", 900.0, 100.0), line("متصل", 60.0, 102.0), line("Wi-Fi", 900.0, 200.0), line("HomeNet", 60.0, 200.0), line("٣", 60.0, 300.0), line("9:41", 700.0, 301.0)];
        l.reverse();
        assert_eq!(plain_text(&l), "الإعدادات\nالشبكة  متصل\nWi-Fi  HomeNet\n9:41  ٣");
        reading_order(&mut l);
        assert_eq!(l.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["الإعدادات", "الشبكة", "متصل", "Wi-Fi", "HomeNet", "9:41", "٣"]);
        // one quoted row on an English page
        let mut l = [line("Settings and more", 0.0, 0.0), line("Network", 0.0, 100.0), line("On", 900.0, 100.0), line("مرحبا", 900.0, 200.0), line("أهلا", 0.0, 200.0)];
        l.reverse();
        assert_eq!(plain_text(&l), "Settings and more\nNetwork  On\nمرحبا  أهلا");
    }

    #[test]
    fn similarity_range() {
        assert_eq!(similarity("Wi-Fi", "WIFI"), 1.0);
        assert_eq!(similarity("", ""), 1.0);
        assert!(similarity("General", "Privacy") < 0.4);
        assert!((similarity("modern", "modem") - 5.0 / 6.0).abs() < 1e-5);
    }

    #[test]
    fn random_text_never_panics() {
        let mut r = crate::synth::Rng(5);
        let pool: Vec<char> = "aIl1O0 .…’é漢İ\u{200b}ßrnm-|".chars().collect();
        let mut s = || (0..r.next() % 12).map(|_| pool[r.next() as usize % pool.len()]).collect::<String>();
        for _ in 0..3000 {
            let l = [line(&s(), 0.0, 0.0), line(&s(), 5.0, 45.0), TextLine { words: vec![], ..line(&s(), 0.0, 90.0) }];
            for matching in [TextMatch::Exact, TextMatch::Best, TextMatch::Contains, TextMatch::Fuzzy] {
                find(&l, &TextQuery { matching, near: Some(s()), ..TextQuery::from(s().as_str()) });
            }
        }
    }
}
