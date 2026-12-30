//! The arrow that leads back to the page before.

use crate::blobs::blobs;
use crate::look::{apart, Colour, Look, CELL};
use crate::{direction, Planes, Rect, TextLine};

#[derive(Clone, Debug, PartialEq)]
pub struct Arrow {
    pub bounds: Rect,
    /// The word behind it, if it has one: mostly the name of the page before.
    pub word: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Back {
    One(Arrow),
    /// No such arrow. An X, Cancel or Done may be there: they aren't Back.
    None,
    /// Something is there, but it isn't sure to lead back.
    Unsure(&'static str),
}

/// In points: the arrow's own size, with or without a ring around it. The one that leads back to another app stands in
/// the status bar and is a small filled triangle.
const HIGH: (f32, f32) = (12.0, 30.0);
/// Arrows of one pair differ less in height, and stand less far apart from one line.
const PAIR: f32 = 0.25;

struct Mark {
    r: Rect,
    left: bool,
}

/// `hint` is the phone's direction if known: true for right-to-left. The language of the page decides; the hint only
/// helps on a page without letters.
pub fn back_arrow(p: &Planes, lines: &[TextLine], hint: Option<bool>) -> Back {
    let Some(look) = Look::new(p) else { return Back::None };
    let k = look.k;
    let marks = marks(&look, look.h as f32 / 4.0);
    // the status bar's row, by its clock
    let status = |r: &Rect| {
        let cy = r.center().1 * CELL;
        lines.iter().any(|l| l.bounds.center().1 < 62.0 * k * CELL && (l.bounds.center().1 - cy).abs() < 7.0 * k * CELL && clock(&l.text))
    };
    let letters = lines.iter().map(|l| l.text.as_str()).filter(|s| s.chars().any(char::is_alphabetic)).count() > 0;
    let mirrored = match direction::page(lines) {
        Some(d) => Some(d),
        None if !letters => hint,
        None => None,
    };
    let w = look.w as f32;
    // next to the edge; in landscape the notch may take its part
    let reach = if look.w > look.h { 116.0 } else { 56.0 } * k;
    let near = |m: &&Mark, right: bool| if right { !m.left && w - m.r.right() < reach } else { m.left && m.r.x < reach };
    let v: Vec<&Mark> = marks.iter().filter(|m| near(m, false) || near(m, true)).collect();
    if v.is_empty() {
        return Back::None;
    }
    let Some(mirrored) = mirrored else { return Back::Unsure("it isn't clear which way this page is read") };
    let v: Vec<&Mark> = v.into_iter().filter(|m| near(m, mirrored)).collect();
    let Some(first) = v.first() else { return Back::None };
    if v.len() > 1 {
        return Back::Unsure("more than one arrow");
    }
    if status(&first.r) {
        return Back::Unsure("an arrow in the status bar's row leads to another app");
    }
    // two that point apart: months, pages, tracks
    let partner = marks.iter().any(|m| m.left != first.left && (m.r.center().1 - first.r.center().1).abs() < 6.0 * k && (m.r.h - first.r.h).abs() < PAIR * first.r.h);
    if partner {
        return Back::Unsure("one of a pair of arrows, as for months or pages");
    }
    let word = lines
        .iter()
        .filter(|l| {
            let b = l.bounds.scaled(1.0 / CELL);
            let gap = if mirrored { first.r.x - b.right() } else { b.x - first.r.right() };
            (b.center().1 - first.r.center().1).abs() < 6.0 * k && (-1.0..12.0 * k).contains(&gap)
        })
        .map(|l| l.text.trim_start_matches(['<', '‹', '〈', ' ']).to_string())
        .next();
    Back::One(Arrow { bounds: first.r.scaled(CELL), word })
}

fn clock(s: &str) -> bool {
    let d = s.chars().filter(|c| c.is_numeric()).count();
    (3..=4).contains(&d) && s.contains([':', '.', '٫', '：'])
}

/// Chevrons in the upper `most` rows, with or without a shaft, in cells.
fn marks(look: &Look, most: f32) -> Vec<Mark> {
    let (w, h) = (look.w, (most as usize).min(look.h));
    let k = look.k;
    // a stroke is what differs from both sides alike, to the left and right or above and below; areas aren't
    let d = (6.5 * k).round();
    let stroke = |c: Colour, a: Colour, b: Colour| apart(c, a) > 34 && apart(c, b) > 34 && apart(a, b) < 24;
    let mut mask = vec![0u8; w * h];
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32, y as f32);
            let c = look.at(fx, fy);
            mask[y * w + x] = (stroke(c, look.at(fx - d, fy), look.at(fx + d, fy)) || stroke(c, look.at(fx, fy - d), look.at(fx, fy + d))) as u8;
        }
    }
    let found = blobs(&mut mask.clone(), w);
    let mut v = Vec::new();
    for b in found {
        let (bw, bh) = (b.w as f32 / k, b.h as f32 / k);
        if bh < HIGH.0 || bh > HIGH.1 || bw < 0.38 * bh || bw > 1.35 * bh {
            continue;
        }
        let rows: Vec<Vec<(f32, f32)>> = (b.y..b.y + b.h).map(|y| runs(&mask[y * w + b.x..][..b.w])).collect();
        for left in [true, false] {
            if chevron(&rows, b.w as f32, left) {
                v.push(Mark { r: Rect::new(b.x as f32, b.y as f32, b.w as f32, b.h as f32), left });
            }
        }
    }
    v
}

/// Start and end of each stretch.
fn runs(row: &[u8]) -> Vec<(f32, f32)> {
    let mut v: Vec<(f32, f32)> = Vec::new();
    for (x, c) in row.iter().enumerate() {
        if *c > 0 {
            match v.last_mut() {
                Some(l) if l.1 == x as f32 => l.1 += 1.0,
                _ => v.push((x as f32, x as f32 + 1.0)),
            }
        }
    }
    v
}

/// Two straight arms that meet at a tip halfway up, on the left or the right, with nothing between their ends but perhaps
/// a shaft out of the tip.
fn chevron(rows: &[Vec<(f32, f32)>], w: f32, left: bool) -> bool {
    let n = rows.len() as f32;
    // measured from the side of the tip
    let from = |r: &(f32, f32)| if left { *r } else { (w - r.1, w - r.0) };
    let mut arms: Vec<(f32, f32, f32)> = Vec::new();
    let mut shaft = 0;
    for (i, r) in rows.iter().enumerate() {
        // how far from the middle, 0 to 1
        let d = ((i as f32 + 0.5) / n * 2.0 - 1.0).abs();
        let Some(a) = r.iter().map(from).min_by(|a, b| a.0.total_cmp(&b.0)) else { return false };
        if d < 0.2 {
            if a.0 > 0.2 * w {
                return false;
            }
            shaft += (a.1 - a.0 > 0.8 * w) as usize;
            continue;
        }
        if r.len() > 1 {
            return false;
        }
        arms.push((d, (a.0 + a.1) / 2.0, a.1 - a.0));
    }
    if arms.len() < 6 {
        return false;
    }
    // the arms of the wide form end before its shaft does
    let reach = arms.iter().map(|a| a.1 + a.2 / 2.0).fold(0.0, f32::max);
    if shaft == 0 && reach < 0.93 * w || shaft > 0 && !(0.35 * w..0.8 * w).contains(&reach) || shaft == 0 && w > 0.8 * n {
        return false;
    }
    // middle of the stroke = a + b * distance, for both arms alike
    let m = arms.len() as f32;
    let (sd, sx) = (arms.iter().map(|a| a.0).sum::<f32>() / m, arms.iter().map(|a| a.1).sum::<f32>() / m);
    let b = arms.iter().map(|a| (a.0 - sd) * (a.1 - sx)).sum::<f32>() / arms.iter().map(|a| (a.0 - sd).powi(2)).sum::<f32>().max(1e-6);
    // the ends are cut off round
    let worst = arms.iter().filter(|a| a.0 < 0.88).map(|a| (a.1 - sx - b * (a.0 - sd)).abs()).fold(0.0, f32::max);
    let thick = arms.iter().map(|a| a.2).fold(0.0, f32::max);
    // a filled triangle grows thicker, a bracket bends
    b > 0.18 * n && b < 0.75 * n && worst < 0.055 * n + 0.5 && thick < 0.62 * reach
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw::*;

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Form {
        Alone,
        Word,
        /// In a round button of glass, iOS 26.
        Ring,
        Shaft,
    }

    /// Pointing back: left, or right on a mirrored page. Its real place.
    fn arrow(ui: &mut Ui, x: f32, y: f32, size: f32, c: Rgb, back: bool) -> Rect {
        let w = size * 0.55;
        let (tip, end) = if back { (x, x + w) } else { (x + w, x) };
        ui.stroke((tip, y), (end, y - size / 2.0), size * 0.13, c);
        ui.stroke((tip, y), (end, y + size / 2.0), size * 0.13, c);
        ui.real(x, y - size / 2.0, w, size)
    }

    fn page(s: Style, form: Option<Form>, colours: Option<(Rgb, Rgb)>) -> (Ui, Rect) {
        let mut ui = Ui::new(s);
        let bar = if s.phone == WIDE { 30.0 } else if s.phone == SMALL { 42.0 } else { 80.0 };
        let mut c = if s.dark { [10, 132, 255] } else { BLUE };
        if let Some((ground, on)) = colours {
            ui.rect(0.0, 0.0, ui.w, bar + 22.0, 0.0, ground);
            c = on;
        }
        if s.phone != WIDE {
            ui.clock();
        }
        let ink = ui.ink();
        let x = if s.phone == WIDE { 70.0 } else { 12.0 };
        let mut r = Rect::default();
        match form {
            Some(Form::Alone) => r = arrow(&mut ui, x, bar, 20.0, c, true),
            Some(Form::Word) => {
                r = arrow(&mut ui, x, bar, 20.0, c, true);
                ui.text(if s.right { "عام" } else { "General" }, x + 18.0, bar, 17.0, c, At::Start);
            }
            Some(Form::Ring) => {
                let fill = if s.dark { [44, 44, 46] } else { WHITE };
                ui.shadow(x + 4.0, bar - 22.0, 44.0, 44.0, 22.0);
                ui.rect(x + 4.0, bar - 22.0, 44.0, 44.0, 22.0, fill);
                r = arrow(&mut ui, x + 20.0, bar, 18.0, ink, true);
            }
            Some(Form::Shaft) => {
                ui.stroke((x, bar), (x + 19.0, bar), 2.2, c);
                ui.stroke((x, bar), (x + 8.5, bar - 8.0), 2.2, c);
                ui.stroke((x, bar), (x + 8.5, bar + 8.0), 2.2, c);
                r = ui.real(x, bar - 8.0, 19.0, 16.0);
            }
            None => {}
        }
        let title = if s.right { "حول هذا" } else { "About this" };
        ui.text(title, ui.w / 2.0, bar, 17.0, if colours.is_some() { c } else { ink }, At::Mid);
        let n = if s.phone == WIDE { 4 } else { 8 };
        for y in ui.rows(bar + 50.0, n) {
            ui.text(if s.right { "الإعدادات العامة" } else { "Settings and more" }, 32.0, y, 17.0, ink, At::Start);
            // rows that open pages
            let g = ui.faint();
            let x = ui.w - 40.0;
            arrow(&mut ui, x, y, 12.0, g, false);
        }
        (ui, r)
    }

    fn see(ui: &mut Ui, hint: Option<bool>) -> Back {
        ui.done();
        back_arrow(&ui.planes(), &ui.lines, hint)
    }

    #[test]
    fn every_form_in_every_style() {
        let mut cases = Vec::new();
        for s in styles() {
            for form in [Form::Alone, Form::Word, Form::Ring, Form::Shaft] {
                for colours in [None, Some(([20, 60, 140], WHITE)), Some(([250, 210, 60], BLACK))] {
                    if form != Form::Ring || colours.is_none() {
                        cases.push((s, form, colours));
                    }
                }
            }
        }
        each(cases, |(s, form, colours)| {
            let (mut ui, r) = page(*s, Some(*form), *colours);
            let Back::One(a) = see(&mut ui, None) else { panic!("{:?}", see(&mut ui, None)) };
            // with a shaft, its head is enough
            let there = if *form == Form::Shaft { r.grow(3.0 * ui.k).contains(a.bounds.center()) } else { a.bounds.iou(&r) > 0.5 };
            assert!(there, "{a:?} {r:?}");
            let word = (*form == Form::Word).then_some(if s.right { "عام" } else { "General" });
            assert_eq!(a.word.as_deref(), word);
        });
    }

    #[test]
    fn no_arrow_no_find() {
        let (mut n, mut bad) = (0, Vec::new());
        let mut look = |ui: &mut Ui, name: &str| {
            if let Back::One(b) = see(ui, None) {
                bad.push(format!("{name} {:?}: {b:?}", ui.s));
            }
            n += 1;
        };
        for s in styles() {
            let bar = if s.phone == WIDE { 30.0 } else if s.phone == SMALL { 42.0 } else { 80.0 };
            let new = || page(s, None, None).0;
            look(&mut new(), "a first page");
            let mut ui = new();
            let ink = ui.ink();
            ui.stroke((16.0, bar - 7.0), (30.0, bar + 7.0), 2.2, ink);
            ui.stroke((16.0, bar + 7.0), (30.0, bar - 7.0), 2.2, ink);
            look(&mut ui, "X");
            let mut ui = new();
            ui.text(if s.right { "إلغاء" } else { "Cancel" }, 16.0, bar, 17.0, BLUE, At::Start);
            look(&mut ui, "Cancel");
            for (from, to) in [(16.0, 60.0), (ui.w * 0.05, ui.w * 0.95 - 11.0)] {
                let mut ui = new();
                arrow(&mut ui, from, bar + 28.0, 18.0, BLUE, true);
                arrow(&mut ui, to, bar + 28.0, 18.0, BLUE, false);
                look(&mut ui, "months");
            }
            let mut ui = new();
            // the triangle of the link back to another app
            for i in 0..8 {
                let d = i as f32 / 2.0;
                ui.stroke((16.0 + d, 48.0 - d), (16.0 + d, 48.0 + d), 1.2, ink);
            }
            ui.text(if s.right { "البريد" } else { "Mail" }, 24.0, 48.0, 12.0, ink, At::Start);
            look(&mut ui, "link to another app");
            let mut ui = new();
            for i in 0..3 {
                ui.stroke((16.0, bar - 6.0 + 6.0 * i as f32), (34.0, bar - 6.0 + 6.0 * i as f32), 2.0, ink);
            }
            look(&mut ui, "menu");
            let mut ui = new();
            ui.unread("(", 16.0, bar, 22.0, ink, At::Start);
            look(&mut ui, "bracket");
            let mut ui = new();
            ui.unread("K", 16.0, bar, 24.0, ink, At::Start);
            look(&mut ui, "letter");
            let mut ui = new();
            // a filled play triangle, mirrored
            for i in 0..16 {
                let d = i as f32 / 2.0;
                ui.stroke((16.0 + d * 1.4, bar - d), (16.0 + d * 1.4, bar + d), 1.4, ink);
            }
            look(&mut ui, "triangle");
        }
        assert!(bad.is_empty() && n >= 10 * styles().len(), "CASES {} of {n}:\n{}", bad.len(), bad.join("\n"));
    }

    #[test]
    fn direction_decides() {
        // an arrow to the left on an Arabic page leads on, not back
        let s = Style { right: true, ..PLAIN };
        let (mut ui, _) = page(s, None, None);
        let w = ui.w;
        arrow(&mut ui, w - 23.0, 80.0, 20.0, BLUE, false);
        assert!(!matches!(see(&mut ui, None), Back::One(_)));
        // no letters: only with the phone's own direction
        let mut ui = Ui::new(PLAIN);
        ui.clock();
        arrow(&mut ui, 12.0, 80.0, 20.0, BLUE, true);
        ui.done();
        assert!(matches!(back_arrow(&ui.planes(), &ui.lines, None), Back::Unsure(_)));
        assert!(matches!(back_arrow(&ui.planes(), &ui.lines, Some(false)), Back::One(_)));
        assert_eq!(back_arrow(&ui.planes(), &ui.lines, Some(true)), Back::None);
        // both scripts in equal parts
        ui.text("Hello", 20.0, 200.0, 17.0, BLACK, At::Start);
        ui.text("مرحبا", 20.0, 240.0, 17.0, BLACK, At::Start);
        assert!(matches!(see(&mut ui, Some(false)), Back::Unsure(_)));
    }

    #[test]
    fn an_arrow_beside_the_clock_is_another_apps() {
        let mut ui = Ui::new(PLAIN);
        ui.clock();
        ui.text("Some words here", 20.0, 200.0, 17.0, BLACK, At::Start);
        arrow(&mut ui, 12.0, 28.0, 14.0, BLACK, true);
        assert!(matches!(see(&mut ui, None), Back::Unsure(_)));
    }
}
