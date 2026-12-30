//! AssistiveTouch's floating button and its menu, for a tap that must not land on the one and open the other. Neither
//! needs a text: the menu speaks the phone's language.

use crate::look::{apart, tint, Look, CELL};
use crate::{Planes, Rect, TextLine};

#[derive(Clone, Debug, PartialEq)]
pub struct Floating {
    pub bounds: Rect,
    /// 0 to 1. From 0.8 on it hangs at a side of the screen with its frame in sight. Below, something that only looks
    /// like it: enough to tap beside it, not to refuse.
    pub sure: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Menu {
    pub bounds: Rect,
    /// What is written in it, with the place of each text.
    pub items: Vec<TextLine>,
}

/// Its side in points. None of the numbers here has been measured on a phone.
const SIDE: (usize, usize) = (46, 70);
/// How much lighter its disc is than the square around it. It fades when nobody uses it.
const LIGHTER: f32 = 14.0;
/// From the side of the screen where it hangs.
const HANGS: f32 = 14.0;

/// The floating button in one picture: a light grey disc in the middle of a darker square, without colour. On black, or
/// very faint, its square can't be seen: then `sure` is low or there is no answer.
pub fn floating(p: &Planes) -> Option<Floating> {
    let look = Look::new(p)?;
    let (k, w, h) = (look.k, look.w as f32, look.h as f32);
    let ring = |x: f32, y: f32, r: f32| -> [u8; 16] {
        std::array::from_fn(|i| {
            let t = (i as f32 + 0.5) * std::f32::consts::TAU / 16.0;
            look.at(x + r * k * t.cos(), y + r * k * t.sin())[0]
        })
    };
    let mean = |v: &[u8]| v.iter().map(|v| *v as f32).sum::<f32>() / v.len() as f32;
    let spread = |v: &[u8]| v.iter().max().unwrap_or(&0) - v.iter().min().unwrap_or(&0);
    let mut best: Option<(f32, Floating)> = None;
    let mut knobs: Option<Vec<Rect>> = None;
    let step = (1.5 * k).max(1.0);
    let half = SIDE.0 as f32 / 2.0 * k;
    let mut y = half;
    while y < h - half {
        let mut x = half;
        while x < w - half {
            // cheap first: the disc against one point of the square on each side
            let c = look.at(x, y);
            let near = |dx: f32, dy: f32| look.at(x + dx * k, y + dy * k)[0];
            let around = [near(20.0, 0.0), near(-20.0, 0.0), near(0.0, 20.0), near(0.0, -20.0)];
            if around.iter().all(|v| c[0] as f32 >= *v as f32 + 0.7 * LIGHTER) && tint(c) < 14.0 {
                let (disc, square) = (ring(x, y, 7.0), ring(x, y, 20.0));
                let step = mean(&disc) - mean(&square);
                // faded, it lets through what lies below, but is lighter all the way round
                let round = (0..16).filter(|i| disc[*i] as f32 >= square[*i] as f32 + 0.5 * LIGHTER).count();
                if spread(&disc) <= 26 && round >= 14 && step >= LIGHTER {
                    // its middle is where opposite sides are alike
                    let off = (0..8).map(|i| square[i].abs_diff(square[i + 8]) as f32).sum::<f32>() / 8.0;
                    if let Some((side, seen)) = side(&look, x, y) {
                        let hangs = (x / k - side / 2.0).min((w - x) / k - side / 2.0) <= HANGS;
                        let sure = match (hangs, seen) {
                            (true, 3..) => 0.9,
                            (_, 3..) => 0.6,
                            (true, _) => 0.5,
                            _ => 0.0,
                        };
                        // the knob of a switch, with the next ones close above and below
                        if sure >= 0.8 {
                            let knobs = knobs.get_or_insert_with(|| crate::switches(p, &[], None).into_iter().map(|s| s.bounds).collect());
                            if knobs.iter().any(|r| r.contains((x * CELL, y * CELL))) {
                                x += step;
                                continue;
                            }
                        }
                        let score = sure * 100.0 + step.min(60.0) - off;
                        if sure > 0.0 && best.as_ref().is_none_or(|b| score > b.0) {
                            let s = side * k;
                            best = Some((score, Floating { bounds: Rect::new(x - s / 2.0, y - s / 2.0, s, s).scaled(CELL), sure }));
                        }
                    }
                }
            }
            x += step;
        }
        y += step;
    }
    best.map(|b| b.1)
}

/// The side of the square around a middle, in points, and on how many of its four sides its edge shows.
fn side(look: &Look, x: f32, y: f32) -> Option<(f32, usize)> {
    let k = look.k;
    let mut best: Option<(f32, usize, u32)> = None;
    for s in SIDE.0..=SIDE.1 {
        let d = s as f32 / 2.0 * k;
        let (mut n, mut strong) = (0, 0);
        const FOUR: [(f32, f32); 4] = [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)];
        // from beside the disc to the edge it is one surface; a knob has its track on one side only
        let light = |(dx, dy): (f32, f32), r: f32| look.at(x + dx * r, y + dy * r)[0];
        if FOUR.iter().any(|d4| light(*d4, 20.0 * k).abs_diff(light(*d4, d - 2.0 * k)) > 40) {
            continue;
        }
        for (dx, dy) in FOUR {
            // the edge is straight for the middle third of each side
            let steps: Vec<u32> = (-4..=4)
                .filter_map(|i| {
                    let along = i as f32 * d / 14.0;
                    let at = |r: f32| (x + dx * r + dy * along, y + dy * r + dx * along);
                    let (a, b) = (at(d - 1.5 * k), at(d + 1.5 * k));
                    look.has(b.0, b.1).then(|| apart(look.at(a.0, a.1), look.at(b.0, b.1)))
                })
                .collect();
            if steps.len() == 9 && steps.iter().filter(|s| **s >= 7).count() >= 8 {
                n += 1;
                strong += steps.iter().sum::<u32>() / 9;
            }
        }
        if best.is_none_or(|b| (n, strong) > (b.1, b.2)) {
            best = Some((s as f32, n, strong));
        }
    }
    best.map(|b| (b.0, b.1))
}

/// In points. A phone's menu is about square; both are guesses with much room.
const MENU: (f32, f32) = (220.0, 420.0);

/// The panel, in cells, and its colour.
fn panel(a: &Look, b: &Look) -> Option<(Rect, [u8; 3])> {
    if (a.w, a.h) != (b.w, b.h) {
        return None;
    }
    let (w, h, k) = (b.w, b.h, b.k);
    let new = |x: usize, y: usize| apart(a.at(x as f32, y as f32), b.at(x as f32, y as f32)) > 10;
    let (mut columns, mut rows, mut all) = (vec![0u32; w], vec![0u32; h], 0u32);
    for y in 0..h {
        for x in (0..w).filter(|x| new(*x, y)) {
            columns[x] += 1;
            rows[y] += 1;
            all += 1;
        }
    }
    // the vanished button and the like fill only a few of its rows and columns
    let ends = |v: &[u32]| {
        let least = v.iter().max()? / 2;
        Some((v.iter().position(|n| *n > least)? as f32, v.iter().rposition(|n| *n > least)? as f32 + 1.0))
    };
    let ((x0, x1), (y0, y1)) = (ends(&columns)?, ends(&rows)?);
    let r = Rect::new(x0, y0, x1 - x0, y1 - y0);
    let size = MENU.0 * k..MENU.1 * k;
    if !size.contains(&r.w) || !size.contains(&r.h) || !(0.75..1.34).contains(&(r.w / r.h)) {
        return None;
    }
    let (mx, my) = r.center();
    if (mx - w as f32 / 2.0).abs() > 0.06 * w as f32 || (my - h as f32 / 2.0).abs() > 0.15 * h as f32 {
        return None;
    }
    let inside = (y0 as usize..y1 as usize).map(|y| (x0 as usize..x1 as usize).filter(|x| new(*x, y)).count() as u32).sum::<u32>();
    if (inside as f32) < 0.6 * r.area() || (all - inside) as f32 > 0.06 * (w * h) as f32 {
        return None;
    }
    let ground = b.colour(&r)?;
    if ground[0] > 130 || tint(ground) > 24.0 {
        return None;
    }
    Some((r, ground))
}

/// Whether a panel like the open menu's came up since `before`. It needs no text, so it can be asked of every picture.
pub fn menu_panel(before: &Planes, now: &Planes) -> bool {
    Look::new(before).zip(Look::new(now)).is_some_and(|(a, b)| panel(&a, &b).is_some())
}

/// The open menu, from a picture `before` it: a dark, about square panel in the middle of the screen that came over a
/// page which stayed the same, with a small picture over each of its texts. A question has none of those.
pub fn assistive_menu(before: &Planes, now: &Planes, lines: &[TextLine]) -> Option<Menu> {
    let (a, b) = (Look::new(before)?, Look::new(now)?);
    let (r, ground) = panel(&a, &b)?;
    let k = b.k;
    let r = r.scaled(CELL);
    let p = k * CELL;
    // each text has its picture above it, in the upper part of its own place
    let pictured = |l: &&TextLine| {
        let (cx, _) = l.bounds.center();
        let above = Rect::new(cx - 16.0 * p, l.bounds.y - 42.0 * p, 32.0 * p, 38.0 * p);
        let other = 1.0 - b.share(&above.scaled(1.0 / CELL), ground, 24);
        above.y > r.y && (0.12..0.97).contains(&other) && !lines.iter().any(|o| above.contains(o.bounds.center()))
    };
    let items: Vec<TextLine> = lines.iter().filter(|l| r.contains(l.bounds.center())).cloned().collect();
    let with: Vec<&TextLine> = items.iter().filter(pictured).collect();
    let apart_by = |f: fn(&Rect) -> f32| {
        let v: Vec<f32> = with.iter().map(|l| f(&l.bounds)).collect();
        v.iter().copied().fold(f32::MIN, f32::max) - v.iter().copied().fold(f32::MAX, f32::min)
    };
    // in more than one column and more than one row
    let spread = with.len() >= 3 && apart_by(|b| b.center().0) > 0.25 * r.w && apart_by(|b| b.center().1) > 0.15 * r.h;
    (spread && 2 * with.len() > items.len()).then_some(Menu { bounds: r, items })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw::*;

    fn page(ui: &mut Ui) {
        ui.clock();
        let ink = ui.ink();
        let right = ui.s.right;
        ui.text(if right { "الإعدادات" } else { "Settings" }, 20.0, 80.0, 28.0, ink, At::Start);
        for (i, y) in ui.rows(110.0, if ui.h < 400.0 { 5 } else { 10 }).into_iter().enumerate() {
            ui.rect(30.0, y - 14.5, 29.0, 29.0, 6.5, [BLUE, GREEN, RED, [142, 142, 147]][i % 4]);
            ui.rect(38.0, y - 6.5, 13.0, 13.0, 6.5, WHITE);
            ui.text(if right { "شبكة" } else { ["Wi-Fi", "Bluetooth", "Battery"][i % 3] }, 74.0, y, 17.0, ink, At::Start);
            if i % 3 == 1 {
                let x = ui.w - 83.0;
                ui.rect(x, y - 15.5, 51.0, 31.0, 15.5, GREEN);
                ui.rect(x + 22.0, y - 13.5, 27.0, 27.0, 13.5, WHITE);
            }
        }
    }

    fn photo(ui: &mut Ui) {
        for i in 0..60 {
            for j in 0..12 {
                let c = [(40 + i * 3) as u8, (90 + j * 9) as u8, (200 - i * 2) as u8];
                ui.rect(ui.w / 12.0 * j as f32, ui.h / 60.0 * i as f32, ui.w / 12.0 + 1.0, ui.h / 60.0 + 1.0, 0.0, c);
            }
        }
    }

    /// `strong` 1 in use, less when it has faded.
    fn button(ui: &mut Ui, x: f32, y: f32, side: f32, strong: f32) -> Rect {
        let k = side / 60.0;
        ui.glass(x - side / 2.0, y - side / 2.0, side, side, 15.0 * k, [40, 40, 44], 0.75 * strong);
        for (r, c, a) in [(20.0, [130, 130, 134], 0.6), (14.0, [235, 235, 237], 0.9)] {
            ui.glass(x - r * k, y - r * k, 2.0 * r * k, 2.0 * r * k, r * k, c, a * strong);
        }
        ui.real(x - side / 2.0, y - side / 2.0, side, side)
    }

    #[test]
    fn the_button_in_one_picture() {
        let mut cases = Vec::new();
        for s in styles() {
            for (place, side) in [((0.0, 0.3), 54.0), ((1.0, 0.55), 60.0), ((1.0, 0.85), 60.0)] {
                for (behind, strong) in [(false, 1.0), (true, 1.0), (true, 0.6), (false, 0.6)] {
                    cases.push((s, place, side, behind, strong));
                }
            }
        }
        each(cases, |(s, place, side, pic, strong)| {
            let mut ui = Ui::new(*s);
            if *pic { photo(&mut ui) } else { page(&mut ui) }
            let x = if place.0 < 0.5 { 6.0 + side / 2.0 } else { ui.w - 6.0 - side / 2.0 };
            let y = (ui.h * place.1).clamp(70.0, ui.h - 40.0);
            let r = button(&mut ui, x, y, *side, *strong);
            ui.done();
            let f = floating(&ui.planes());
            if !pic && (s.dark || *strong < 1.0) {
                // dark on black, or faded over coloured icons: it may be missed, but no wrong place may come out as sure
                assert!(f.as_ref().is_none_or(|f| f.sure < 0.8 || f.bounds.iou(&r) > 0.5), "{f:?} {r:?}");
                return;
            }
            let f = f.expect("the button");
            assert!(f.bounds.iou(&r) > 0.7 && f.sure >= 0.8, "{f:?} {r:?}");
        });
    }

    #[test]
    fn nothing_else_is_surely_the_button() {
        let pages: [(&str, fn(&mut Ui)); 6] = [
            ("settings", page),
            ("switches of all colours, close together", |ui| {
                ui.rect(0.0, 0.0, ui.w, ui.h, 0.0, BLACK);
                for i in 0..((ui.h - 40.0) / 47.0) as usize {
                    let (x, y, on) = (ui.w - 69.0, 20.0 + 47.0 * i as f32, i % 3 > 0);
                    let track = if on { [[125, 80, 45], GREEN, [225, 120, 255], [245, 155, 95], [110, 110, 110]][i % 5] } else { [107, 107, 115] };
                    ui.rect(x, y, 51.0, 31.0, 15.5, track);
                    ui.rect(x + if on { 22.0 } else { 2.0 }, y + 2.0, 27.0, 27.0, 13.5, if i % 7 > 4 { [128, 128, 128] } else { WHITE });
                }
            }),
            ("a photo", photo),
            ("app icons with white discs", |ui| {
                photo(ui);
                for i in 0..12 {
                    let (x, y) = (27.0 + (ui.w - 114.0) / 3.0 * (i % 4) as f32, 70.0 + 90.0 * (i / 4) as f32);
                    ui.rect(x, y, 60.0, 60.0, 14.0, [[30, 30, 32], BLUE, [90, 90, 94]][i % 3]);
                    ui.rect(x + 16.0, y + 16.0, 28.0, 28.0, 14.0, WHITE);
                }
            }),
            ("a round button to record", |ui| {
                ui.rect(0.0, 0.0, ui.w, ui.h, 0.0, [20, 20, 22]);
                ui.rect(ui.w / 2.0 - 34.0, ui.h - 90.0, 68.0, 68.0, 34.0, [90, 90, 94]);
                ui.rect(ui.w / 2.0 - 26.0, ui.h - 82.0, 52.0, 52.0, 26.0, WHITE);
            }),
            ("a round button to add", |ui| {
                page(ui);
                let (x, y) = (ui.w - 72.0, ui.h - 80.0);
                ui.rect(x, y, 56.0, 56.0, 28.0, BLUE);
                ui.stroke((x + 28.0, y + 18.0), (x + 28.0, y + 38.0), 3.0, WHITE);
                ui.stroke((x + 18.0, y + 28.0), (x + 38.0, y + 28.0), 3.0, WHITE);
            }),
        ];
        let cases: Vec<_> = styles().into_iter().flat_map(|s| (0..pages.len()).map(move |i| (s, i))).collect();
        each(cases, |(s, i)| {
            let mut ui = Ui::new(*s);
            pages[*i].1(&mut ui);
            ui.done();
            let f = floating(&ui.planes());
            assert!(f.as_ref().is_none_or(|f| f.sure < 0.8), "{}: {f:?}", pages[*i].0);
        });
    }

    fn menu(ui: &mut Ui, names: &[&str], columns: usize) -> Rect {
        let side = 300.0f32.min(ui.h - 60.0);
        let (x, y) = ((ui.w - side) / 2.0, (ui.h - side) / 2.0);
        let hidden = ui.real(x, y, side, side);
        ui.cover(hidden);
        ui.glass(x, y, side, side, 34.0, [48, 48, 52], 0.94);
        let cell = side / columns as f32;
        for (i, n) in names.iter().enumerate() {
            // in three columns the middle stays free, as on a phone
            let i = if columns == 3 { [1, 3, 5, 7, 0, 2, 6, 8][i] } else { i };
            let high = side / if columns == 3 { 3.0 } else { names.len().div_ceil(2) as f32 };
            let (cx, cy) = (x + cell * (i % columns) as f32 + cell / 2.0, y + high * (i / columns) as f32 + high / 2.0);
            ui.rect(cx - 15.0, cy - 26.0, 30.0, 30.0, 8.0, [225, 225, 230]);
            ui.text(n, cx, cy + 18.0, 12.0, WHITE, At::Mid);
        }
        hidden
    }

    #[test]
    fn the_menu_in_any_language() {
        let names: [&[&str]; 3] = [&["Notification Center", "Device", "Control Center", "Home"], &["مركز الإشعارات", "الجهاز", "مركز التحكم", "الرئيسية"], &["通知センター", "デバイス", "コントロール", "ホーム", "カスタム", "Siri"]];
        let cases: Vec<_> = styles().into_iter().flat_map(|s| [(0, 3), (1, 3), (2, 3), (0, 2)].map(|m| (s, m))).collect();
        each(cases, |(s, (n, columns))| {
            let mut old = Ui::new(*s);
            page(&mut old);
            let (x, y) = (old.w - 36.0, old.h * 0.6);
            button(&mut old, x, y, 60.0, 1.0);
            old.done();
            let mut ui = Ui::new(*s);
            page(&mut ui);
            let r = menu(&mut ui, names[*n], *columns);
            ui.done();
            let m = assistive_menu(&old.planes(), &ui.planes(), &ui.lines).expect("the menu");
            assert!(m.bounds.iou(&r) > 0.9 && m.items.len() == names[*n].len(), "{m:?} {r:?}");
            assert_eq!(assistive_menu(&old.planes(), &old.planes(), &old.lines), None);
            // another page, or a question, is none
            let mut other = Ui::new(*s);
            photo(&mut other);
            other.done();
            assert_eq!(assistive_menu(&old.planes(), &other.planes(), &[]), None);
            let mut asked = Ui::new(*s);
            page(&mut asked);
            let (w, h) = (270.0, 250.0);
            let (x, y) = ((asked.w - w) / 2.0, (asked.h - h) / 2.0);
            let hidden = asked.real(x, y, w, h);
            asked.cover(hidden);
            asked.rect(x, y, w, h, 14.0, [44, 44, 46]);
            for (i, t) in ["Allow this?", "It is needed.", "Once", "Always", "Never"].iter().enumerate() {
                asked.text(t, asked.w / 2.0, y + 25.0 + 50.0 * i as f32, 17.0, WHITE, At::Mid);
            }
            asked.done();
            assert_eq!(assistive_menu(&old.planes(), &asked.planes(), &asked.lines), None);
        });
    }
}
