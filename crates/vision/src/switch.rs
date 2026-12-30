use crate::look::{apart, native, tint, Colour, Look, CELL};
use crate::{direction, Planes, Rect, TextLine};

/// A switch that looks like Apple's: a pill with one bright knob at an end.
#[derive(Clone, Debug, PartialEq)]
pub struct Switch {
    pub bounds: Rect,
    /// The text it belongs to: that of its row.
    pub label: Option<String>,
    /// None when the knob's side and the track's colour contradict each other, or one alone isn't enough.
    pub on: Option<bool>,
    /// Why `on` is None, else what it rests on.
    pub why: &'static str,
}

/// Apple's sizes in points: 51 x 31, and 63 x 28 from iOS 26 (a guess, from other people's measurements). They don't
/// follow the text size. The rest is room for Display Zoom.
const HIGH: (f32, f32) = (23.0, 40.0);
const SHAPE: (f32, f32) = (1.45, 2.6);
/// Tint of a coloured track, and the most a grey one has. Faded green has 35.
const COLOURED: f32 = 16.0;
const GREY: f32 = 9.0;
/// Off, the track is a shade of what it lies on. A track tinted black or white is further away.
const SHADE: u8 = 70;

struct Pill {
    right: bool,
    track: Colour,
    ground: Colour,
}

/// `hint` is the phone's direction if known: true for right-to-left.
pub fn switches(p: &Planes, lines: &[TextLine], hint: Option<bool>) -> Vec<Switch> {
    let Some(look) = Look::new(p) else { return Vec::new() };
    let mut found: Vec<(Rect, Pill)> = Vec::new();
    for b in look.outlines(7, &[]) {
        let r = native(&b);
        let (w, h) = (r.w / CELL / look.k, r.h / CELL / look.k);
        if h < HIGH.0 || h > HIGH.1 || w < SHAPE.0 * h || w > SHAPE.1 * h || lines.iter().any(|l| r.contains(l.bounds.center()) && word(&l.text)) {
            continue;
        }
        if let Some(p) = pill(&look, &r.scaled(1.0 / CELL)) {
            found.push((r, p));
        }
    }
    let page = direction::page(lines);
    let rows: Vec<_> = found.iter().map(|(r, _)| label(r, lines, &found)).collect();
    let states: Vec<_> = found.iter().zip(&rows).map(|((_, p), row)| state(p, row.as_ref().map(|r| r.1), page, hint)).collect();
    // an app may have turned its rows and not the switches in them
    let turned = states.iter().any(|s| s.1 == SAYS_OFF || s.1 == SAYS_ON);
    found
        .iter()
        .zip(rows)
        .zip(states)
        .map(|(((r, _), row), (on, why))| {
            let (on, why) = if turned && why == ALONE { (None, "another switch here has its knob on the wrong side") } else { (on, why) };
            Switch { bounds: *r, label: row.map(|r| r.0), on, why }
        })
        .collect()
}

const SAYS_OFF: &str = "the knob says off, the colour says on";
const SAYS_ON: &str = "the knob says on, the grey track says off";
const ALONE: &str = "knob alone";

/// Something written in a control, and not the round knob itself, which is read as "O)", "OD" or "e)", nor the I and O
/// that "On/Off Labels" puts there.
fn word(s: &str) -> bool {
    let s: String = s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    s.chars().count() > 2 || matches!(s.as_str(), "on" | "an" | "no")
}

/// `r` in cells.
fn pill(look: &Look, r: &Rect) -> Option<Pill> {
    let (cy, half) = (r.center().1, r.h / 2.0);
    let k = look.k;
    let part = |x: f32, y: f32, w: f32, h: f32| look.colour(&Rect::new(x - w / 2.0, y - h / 2.0, w, h));
    // the middle of a round knob; on a longer one it is still knob
    let (l, m) = (part(r.x + half, cy, 4.0 * k, 4.0 * k)?, part(r.right() - half, cy, 4.0 * k, 4.0 * k)?);
    let right = m[0] > l[0];
    let (knob, track) = if right { (m, l) } else { (l, m) };
    if knob[0] < 110 || tint(knob) > GREY || knob[0] - track[0] < 12 {
        return None;
    }
    let side = |d: f32| if right { r.right() - d } else { r.x + d };
    let far = |d: f32| if right { r.x + d } else { r.right() - d };
    // the knob is one plain colour, nearly as high as the pill, and has the track all around it
    if look.share(&Rect::new(side(half) - 0.3 * half, cy - 0.65 * half, 0.6 * half, 1.3 * half), knob, 14) < 0.9 {
        return None;
    }
    // the track is as high as the knob, unlike in Android's, and round at the end, unlike a check box
    let near = |x: f32, y: f32| apart(look.at(x, y), track) <= 24;
    if !near(far(half), cy - 0.75 * half) || !near(far(half), cy + 0.75 * half) || !near(far(0.25 * half), cy) {
        return None;
    }
    // a thin rim of track runs around the knob. Where a screen is shown with its colours turned round, the light part is the
    // track and has none: then the sides would be mixed up
    let rim = |x: f32, y: f32| {
        let c = look.at(x, y);
        apart(c, track) < apart(c, knob)
    };
    // the video's fringes make the outline up to 2 points too wide
    if ![1.0, 1.7, 2.4, 3.1].iter().any(|d| rim(side(d * k), cy) || rim(side(half), r.y + d * k)) {
        return None;
    }
    let ground = look.at(far(half), r.y - 2.0 * k);
    // half a circle leaves this place free, a corner of up to 9 points doesn't
    let d = 0.1 * r.h;
    for y in [r.y + d, r.bottom() - d - 1.0] {
        let c = look.at(far(d), y);
        if apart(c, ground) >= apart(c, track) {
            return None;
        }
    }
    // past the knob comes track again, so this isn't half of a two-part button
    let knob_end = (1..r.w as usize).map(|i| i as f32).find(|i| *i > half && apart(look.at(side(*i), cy), knob) > 12)?;
    (knob_end < 0.75 * r.w).then_some(Pill { right, track, ground })
}

/// The text of the switch's row, and whether it stands to the right of it.
fn label(r: &Rect, lines: &[TextLine], all: &[(Rect, Pill)]) -> Option<(String, bool)> {
    let gap = |l: &Rect| (r.x - l.right()).max(l.x - r.right());
    let own = |l: &&TextLine| {
        let y = l.bounds.center().1;
        // a second line may stand above or below the middle
        (y - r.center().1).abs() < 0.9 * r.h && gap(&l.bounds) >= -2.0 && !all.iter().any(|(o, _)| o != r && (o.center().1 - y).abs() < (r.center().1 - y).abs())
    };
    let v: Vec<_> = lines.iter().filter(own).collect();
    // the row starts with its name: of several texts the one furthest from the switch, and of those the upper
    let right = |l: &TextLine| l.bounds.x > r.x;
    let far = v.iter().map(|l| gap(&l.bounds)).fold(f32::MIN, f32::max);
    let mut start: Vec<_> = v.iter().filter(|l| gap(&l.bounds) + l.bounds.w.min(40.0) >= far || (l.bounds.x - v[0].bounds.x).abs() < 6.0).collect();
    start.sort_by(|a, b| a.bounds.y.total_cmp(&b.bounds.y));
    let first = *start.first()?;
    v.iter().all(|l| right(l) == right(first)).then(|| (first.text.clone(), right(first)))
}

/// `row`: the label stands to the right.
fn state(p: &Pill, row: Option<bool>, page: Option<bool>, hint: Option<bool>) -> (Option<bool>, &'static str) {
    // the label's side, unless what is known of the page speaks against it
    let known = hint.or(page);
    let mirrored = match (row, known) {
        (Some(r), Some(k)) if r != k => return (None, "the switch stands on the wrong side for this language"),
        (Some(d), _) | (None, Some(d)) => d,
        (None, None) => return (None, "it isn't clear which way this page is read"),
    };
    let knob = p.right != mirrored;
    let t = tint(p.track);
    if t >= COLOURED {
        return if knob { (Some(true), "knob and colour") } else { (None, SAYS_OFF) };
    }
    if t > GREY {
        return (None, "the colour of the track is neither clear nor grey");
    }
    if p.track[0].abs_diff(p.ground[0]) <= SHADE {
        return if knob { (None, SAYS_ON) } else { (Some(false), "knob and colour") };
    }
    // black or white says nothing by itself
    if known == Some(mirrored) { (Some(knob), ALONE) } else { (None, "a track without colour, and it isn't clear which way this page is read") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw::*;

    #[derive(Clone, Copy, Debug)]
    enum Shape {
        Old,
        /// iOS 26.
        Long,
    }

    fn sw(ui: &mut Ui, shape: Shape, y: f32, on: bool, tint: Rgb, alpha: f32) -> Rect {
        let (w, h, kw, m) = match shape {
            Shape::Old => (51.0, 31.0, 27.0, 2.0),
            Shape::Long => (63.0, 28.0, 39.0, 2.0),
        };
        let x = ui.w - 32.0 - w;
        let card = ui.card();
        let off = if ui.s.dark { [57, 57, 61] } else { [233, 233, 235] };
        let track = mix(card, if on { tint } else { off }, alpha);
        ui.rect(x, y - h / 2.0, w, h, h / 2.0, track);
        ui.rect(if on { x + w - m - kw } else { x + m }, y - h / 2.0 + m, kw, h - 2.0 * m, h / 2.0 - m, mix(card, WHITE, alpha));
        if ui.s.contrast {
            // the marks of "On/Off Labels"
            let mark = if on { WHITE } else { ui.grey() };
            if on { ui.rect(x + 9.0, y - 5.0, 1.2, 10.0, 0.6, mark) } else { ui.frame(x + w - 16.0, y - 5.0, 10.0, 10.0, 5.0, 1.0, mark, track) }
        }
        ui.real(x, y - h / 2.0, w, h)
    }

    const NAMES: [(&str, &str); 4] = [("Wi-Fi", "الشبكة"), ("Mobile Data", "بيانات الهاتف"), ("Low Power Mode", "وضع توفير الطاقة"), ("Alarm", "المنبه")];

    /// Every style, 2 shapes, 5 tints, both states.
    #[test]
    fn hundreds_of_switches() {
        let tints = [GREEN, BLUE, RED, [255, 204, 0], [88, 86, 214]];
        let mut known = 0;
        for (i, s) in styles().into_iter().enumerate() {
            for shape in [Shape::Old, Shape::Long] {
                let mut ui = Ui::new(s);
                ui.clock();
                let mut want = Vec::new();
                let ys: Vec<f32> = if s.phone == WIDE { ui.rows(40.0, 7) } else { ui.rows(120.0, 10) };
                for (j, y) in ys.iter().enumerate() {
                    let name = NAMES[j % 4];
                    let ink = ui.ink();
                    let label = format!("{} {j}", if s.right { name.1 } else { name.0 });
                    ui.text(&label, 32.0, *y, s.body, ink, At::Start);
                    let on = (i + j) % 2 == 0;
                    want.push((label, on, sw(&mut ui, shape, *y, on, tints[j % 5], 1.0)));
                }
                ui.done();
                let mut got = switches(&ui.planes(), &ui.lines, None);
                got.sort_by(|a, b| a.bounds.y.total_cmp(&b.bounds.y));
                assert_eq!(got.len(), want.len(), "{s:?} {shape:?} {got:?}");
                for (g, (label, on, r)) in got.iter().zip(&want) {
                    assert_eq!((g.label.as_deref(), g.on), (Some(label.as_str()), Some(*on)), "{s:?} {shape:?} {g:?}");
                    assert!(g.bounds.iou(r) > 0.85, "{:?} {r:?}", g.bounds);
                    known += 1;
                }
            }
        }
        assert!(known >= 16 * styles().len(), "{known}");
    }

    #[test]
    fn with_what_windows_reads() {
        each(english(), |s| {
            let mut ui = Ui::new(*s);
            let ys: Vec<f32> = ui.rows(100.0, 5);
            for (j, y) in ys.iter().enumerate() {
                let ink = ui.ink();
                ui.text(["Wi-Fi", "Mobile Data", "Low Power Mode", "Alarm", "Private Address"][j], 32.0, *y, 17.0, ink, At::Start);
                sw(&mut ui, if j % 2 == 0 { Shape::Old } else { Shape::Long }, *y, j % 3 == 0, GREEN, 1.0);
            }
            ui.done();
            let Some(lines) = read(&ui) else { return };
            let mut v = switches(&ui.planes(), &lines, None);
            v.sort_by(|a, b| a.bounds.y.total_cmp(&b.bounds.y));
            let got: Vec<_> = v.iter().map(|s| (s.label.as_deref().unwrap_or(""), s.on)).collect();
            assert_eq!(got, [("Wi-Fi", Some(true)), ("Mobile Data", Some(false)), ("Low Power Mode", Some(false)), ("Alarm", Some(true)), ("Private Address", Some(false))]);
        });
    }

    fn one(s: Style, label: &str, draw: impl FnOnce(&mut Ui, f32)) -> (Ui, Vec<Switch>) {
        let mut ui = Ui::new(s);
        let y = ui.rows(200.0, 1)[0];
        let ink = ui.ink();
        ui.text(label, 32.0, y, s.body, ink, At::Start);
        draw(&mut ui, y);
        ui.done();
        let v = switches(&ui.planes(), &ui.lines, None);
        (ui, v)
    }

    #[test]
    fn a_disabled_one_is_still_read() {
        for dark in [false, true] {
            for on in [false, true] {
                let (_, v) = one(Style { dark, ..PLAIN }, "Wi-Fi", |ui, y| { sw(ui, Shape::Old, y, on, GREEN, 0.5); });
                // faded, an off switch may be too pale to see; it must not be read wrong
                assert!(v.iter().all(|s| s.on == Some(on)), "{dark} {on} {v:?}");
                assert!(!on || v.len() == 1);
            }
        }
    }

    #[test]
    fn a_track_without_colour_needs_the_direction() {
        let black = |right, label: &str, hint| {
            let s = Style { right, ..PLAIN };
            let mut ui = Ui::new(s);
            let y = ui.rows(200.0, 1)[0];
            ui.text(label, 32.0, y, 17.0, BLACK, At::Start);
            sw(&mut ui, Shape::Old, y, true, BLACK, 1.0);
            ui.done();
            let on = switches(&ui.planes(), &ui.lines, hint)[0].on;
            let said = on.map_or("on or off is unclear", |on| if on { "on" } else { "off" });
            let e = crate::elements_in(&ui.planes(), &ui.lines, hint).into_iter().find(|e| e.kind == crate::ElementKind::Switch);
            assert_eq!(e.unwrap().label, format!("{label}, {said}"));
            on
        };
        assert_eq!(black(false, "Wi-Fi", None), Some(true));
        assert_eq!(black(true, "الشبكة", None), Some(true));
        // mirrored, but the only text is Latin: could as well be a switch in front of its label
        assert_eq!(black(true, "Wi-Fi", None), None);
        assert_eq!(black(true, "Wi-Fi", Some(true)), Some(true));
        assert_eq!(black(true, "100", None), None);
    }

    /// Seen on a phone: names on the right, switches on the left, but their knobs as in English.
    #[test]
    fn rows_turned_and_switches_not() {
        let mut ui = Ui::new(Style { dark: true, ..PLAIN }.low());
        ui.rect(0.0, 0.0, ui.w, ui.h, 0.0, BLACK);
        for (i, (name, track, on)) in [("Apple", GREEN, true), ("Avocado", [107, 107, 115], false), ("Banana", [175, 175, 180], true)].into_iter().enumerate() {
            let y = 200.0 + 47.0 * i as f32;
            ui.text(name, ui.w - 80.0, y, 17.0, WHITE, At::Start);
            ui.rect(20.0, y - 15.5, 51.0, 31.0, 15.5, track);
            ui.rect(if on { 42.0 } else { 22.0 }, y - 13.5, 27.0, 27.0, 13.5, WHITE);
        }
        ui.done();
        let v = switches(&ui.planes(), &ui.lines, Some(true));
        assert!(v.len() == 3 && v.iter().all(|s| s.on.is_none()), "{v:?}");
    }

    /// Smart Invert, or an app of that taste: dark knobs on light tracks. Not seen is fine, the wrong side isn't.
    #[test]
    fn colours_turned_round_are_never_read_the_wrong_way() {
        for (s, off) in styles().into_iter().flat_map(|s| [(s, 198), (s, 28)]) {
            for on in [false, true] {
                let mut ui = Ui::new(s);
                let y = ui.rows(200.0, 1)[0];
                let ink = ui.ink();
                ui.text(if s.right { "الشبكة" } else { "Wi-Fi" }, 32.0, y, 17.0, ink, At::Start);
                let x = ui.w - 83.0;
                ui.rect(x, y - 15.5, 51.0, 31.0, 15.5, if on { [203, 56, 166] } else { [off, off, off] });
                ui.rect(if on { x + 22.0 } else { x + 2.0 }, y - 13.5, 27.0, 27.0, 13.5, if off == 28 { [90, 90, 90] } else { BLACK });
                ui.done();
                let v = switches(&ui.planes(), &ui.lines, None);
                assert!(v.iter().all(|w| w.on.is_none_or(|o| o == on)), "{s:?} {off} {on} {v:?}");
            }
        }
    }

    /// AssistiveTouch's button over any part of it or close by: not seen is fine, the wrong side isn't.
    #[test]
    fn under_the_floating_button_it_is_never_read_the_wrong_way() {
        let mut wrong = Vec::new();
        for s in [SMALL, TALL].into_iter().flat_map(|phone| [false, true].map(|dark| Style { phone, dark, ..PLAIN }.low())) {
            for (shape, w) in [(Shape::Old, 51.0), (Shape::Long, 63.0)] {
                for on in [false, true] {
                    for i in 0..35 {
                        let (dx, dy) = ((i % 7) as f32 * 14.0 - 42.0, (i / 7) as f32 * 20.0 - 40.0);
                        let (_, v) = one(s, "Wi-Fi", |ui, y| {
                            sw(ui, shape, y, on, GREEN, 1.0);
                            ui.floats(ui.w - 32.0 - w / 2.0 + dx, y + dy);
                        });
                        if v.iter().any(|v| v.on == Some(!on)) {
                            wrong.push(format!("{s:?} {shape:?} on {on}, button {dx} {dy} beside: {v:?}"));
                        }
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "CASES {}:\n{}", wrong.len(), wrong.join("\n"));
    }

    #[test]
    fn contradictions_are_unknown() {
        // the knob on the side of off, on a green track
        let (_, v) = one(PLAIN, "Wi-Fi", |ui, y| {
            let x = ui.w - 83.0;
            ui.rect(x, y - 15.5, 51.0, 31.0, 15.5, GREEN);
            ui.rect(x + 2.0, y - 13.5, 27.0, 27.0, 13.5, WHITE);
        });
        assert_eq!((v.len(), v[0].on), (1, None));
        // on, with the grey of off
        let (_, v) = one(PLAIN, "Wi-Fi", |ui, y| { sw(ui, Shape::Old, y, true, [233, 233, 235], 1.0); });
        assert_eq!((v.len(), v[0].on), (1, None));
        // a switch in front of an English label
        let mut ui = Ui::new(Style { right: true, ..PLAIN });
        let y = ui.rows(200.0, 1)[0];
        ui.text("Remind me every day", 32.0, y, 17.0, BLACK, At::Start);
        sw(&mut ui, Shape::Old, y, true, GREEN, 1.0);
        ui.done();
        assert_eq!(switches(&ui.planes(), &ui.lines, None)[0].on, None);
    }

    #[test]
    fn lookalikes_are_no_switches() {
        let cases: [(&str, fn(&mut Ui, f32)); 8] = [
            ("Android's: the knob is higher than the track", |ui, y| {
                let x = ui.w - 83.0;
                ui.rect(x, y - 8.0, 50.0, 16.0, 8.0, GREEN);
                ui.rect(x + 22.0, y - 14.0, 28.0, 28.0, 14.0, WHITE);
            }),
            ("square", |ui, y| {
                let x = ui.w - 83.0;
                ui.rect(x, y - 15.5, 51.0, 31.0, 0.0, GREEN);
                ui.rect(x + 22.0, y - 13.5, 27.0, 27.0, 0.0, WHITE);
            }),
            ("a word in it", |ui, y| {
                let x = ui.w - 83.0;
                ui.rect(x, y - 15.5, 51.0, 31.0, 15.5, GREEN);
                ui.text("ON", x + 25.0, y, 13.0, WHITE, At::Mid);
            }),
            ("a button", |ui, y| {
                let x = ui.w - 83.0;
                ui.rect(x, y - 15.5, 60.0, 31.0, 15.5, BLUE);
            }),
            ("two-part button", |ui, y| {
                let x = ui.w - 92.0;
                ui.rect(x, y - 16.0, 60.0, 32.0, 9.0, [227, 227, 232]);
                ui.rect(x + 2.0, y - 14.0, 28.0, 28.0, 7.0, WHITE);
                ui.stroke((x + 10.0, y - 5.0), (x + 22.0, y + 5.0), 2.0, BLACK);
                ui.stroke((x + 40.0, y - 5.0), (x + 50.0, y + 5.0), 2.0, BLACK);
            }),
            ("dark knob, as with inverted colours", |ui, y| {
                let x = ui.w - 83.0;
                ui.rect(x, y - 15.5, 51.0, 31.0, 15.5, [203, 56, 166]);
                ui.rect(x + 22.0, y - 13.5, 27.0, 27.0, 13.5, BLACK);
            }),
            ("check mark", |ui, y| {
                let x = ui.w - 60.0;
                ui.stroke((x, y), (x + 5.0, y + 6.0), 2.0, BLUE);
                ui.stroke((x + 5.0, y + 6.0), (x + 15.0, y - 7.0), 2.0, BLUE);
            }),
            ("a picture with a light half", |ui, y| {
                let x = ui.w - 92.0;
                ui.rect(x, y - 16.0, 60.0, 32.0, 4.0, [90, 120, 80]);
                ui.rect(x + 30.0, y - 16.0, 30.0, 32.0, 4.0, [250, 250, 250]);
            }),
        ];
        for (name, draw) in cases {
            for s in [PLAIN, Style { dark: true, ..PLAIN }, Style { phone: SMALL, ..PLAIN }] {
                let (_, v) = one(s.low(), "Wi-Fi", draw);
                assert!(v.is_empty(), "{name} {s:?}: {v:?}");
            }
        }
    }

    /// As on a real phone in the dark: "off" is a light grey there, a disabled one is darker as a whole, and the text
    /// reader takes a round knob for a letter.
    #[test]
    fn as_a_phone_shows_them() {
        for (track, knob, on) in [([107, 107, 115], WHITE, false), ([125, 80, 45], [128, 128, 128], true), ([87, 240, 109], WHITE, true)] {
            for read in ["O)", "OD", "e)", "0"] {
                let mut ui = Ui::new(Style { dark: true, ..PLAIN }.low());
                ui.rect(0.0, 0.0, ui.w, ui.h, 0.0, BLACK);
                ui.text("Avocado", 20.0, 200.0, 17.0, WHITE, At::Start);
                let x = ui.w - 69.0;
                ui.rect(x, 184.5, 51.0, 31.0, 15.5, track);
                ui.rect(x + if on { 22.0 } else { 2.0 }, 186.5, 27.0, 27.0, 13.5, knob);
                let r = ui.real(x + 4.0, 188.0, 40.0, 24.0);
                ui.lines.push(TextLine { text: read.into(), bounds: r, confidence: 0.8, words: Vec::new() });
                ui.done();
                let v = switches(&ui.planes(), &ui.lines, None);
                assert_eq!((v.len(), v[0].on, v[0].label.as_deref()), (1, Some(on), Some("Avocado")), "{read} {v:?}");
                let e = crate::elements(&ui.planes(), &ui.lines);
                assert!(!e.iter().any(|e| e.label == read), "{e:?}");
            }
        }
    }

    #[test]
    fn labels_of_two_lines_and_large_text() {
        for right in [false, true] {
            let s = Style { right, body: 40.0, ..PLAIN };
            let mut ui = Ui::new(s);
            let y = ui.rows(200.0, 2);
            let names = if right { ["الشبكة", "المنبه"] } else { ["Wi-Fi", "Alarm"] };
            for (i, n) in names.iter().enumerate() {
                ui.text(n, 32.0, y[i], 40.0, BLACK, At::Start);
                sw(&mut ui, Shape::Old, y[i], i == 0, GREEN, 1.0);
            }
            // a name with a smaller line under it
            let y = ui.rows(400.0, 1)[0];
            ui.text(if right { "مشاركة" } else { "Share" }, 32.0, y - 9.0, 17.0, BLACK, At::Start);
            ui.text(if right { "مع العائلة" } else { "With family only" }, 32.0, y + 11.0, 12.0, [138, 138, 142], At::Start);
            sw(&mut ui, Shape::Long, y, false, GREEN, 1.0);
            ui.done();
            let v = switches(&ui.planes(), &ui.lines, None);
            let got: Vec<_> = v.iter().map(|s| (s.label.clone().unwrap(), s.on)).collect();
            let third = if right { "مشاركة" } else { "Share" };
            assert_eq!(got, [(names[0].into(), Some(true)), (names[1].into(), Some(false)), (third.into(), Some(false))]);
        }
    }
}
