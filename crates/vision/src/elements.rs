use crate::blobs::{blobs, Blob};
use crate::find::order_by;
use crate::geom::{point_scale, shape_step};
use crate::plane::Plane;
use crate::{switches, Planes, Rect, TextLine};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElementKind {
    Text,
    Icon,
    Switch,
    Field,
    Button,
}

impl ElementKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ElementKind::Text => "text",
            ElementKind::Icon => "icon",
            ElementKind::Switch => "switch",
            ElementKind::Field => "field",
            ElementKind::Button => "button",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    /// From 1, in reading order.
    pub id: u32,
    pub kind: ElementKind,
    /// Its text; for a switch the row's text and `on`, `off` or that it is unclear; for an icon the text beside or under it.
    pub label: String,
    pub bounds: Rect,
}

/// Text lines, icon-like shapes and switches of one picture. The same screen always gets the same numbers.
pub fn elements(p: &Planes, lines: &[TextLine]) -> Vec<Element> {
    elements_in(p, lines, None)
}

/// The same with the phone's direction, if known, for the switches: see [`switches`].
pub fn elements_in(p: &Planes, lines: &[TextLine], hint: Option<bool>) -> Vec<Element> {
    let short = p.width.min(p.height) as f32;
    let k = point_scale(p.width, p.height);
    let n = shape_step(k);
    let mut out: Vec<Element> = Vec::new();
    let mut spent = vec![false; lines.len()];
    let mut add = |kind, label: String, bounds| out.push(Element { id: 0, kind, label, bounds });
    let switches = switches(p, lines, hint);
    for s in &switches {
        // the knob, read as a letter
        (0..lines.len()).filter(|i| s.bounds.contains(lines[*i].bounds.center())).for_each(|i| spent[i] = true);
        let state = s.on.map_or("on or off is unclear", |on| if on { "on" } else { "off" });
        add(ElementKind::Switch, s.label.as_ref().map_or(state.into(), |l| format!("{l}, {state}")), s.bounds);
    }
    for b in &shapes(p, lines, n, k) {
        let r = Rect::new(b.x as f32, b.y as f32, b.w as f32, b.h as f32).scaled(n as f32);
        let inside: Vec<usize> = (0..lines.len()).filter(|&i| r.contains(lines[i].bounds.center())).collect();
        if switches.iter().any(|s| s.bounds.iou(&r) > 0.5) {
            continue;
        }
        if let Some(&first) = inside.first() {
            // a shape around text: a key, a button or a field, unless it is a card or a table row
            let text = inside.iter().fold(Rect::default(), |u, &i| u.union(&lines[i].bounds));
            let label = lines[first].text.as_str();
            let bar = r.h > 23.0 * k && r.h < 72.0 * k && r.w < 0.97 * short && text.h > 0.2 * r.h;
            let centred = (text.center().0 - r.center().0).abs() < 0.08 * r.w;
            let kind = if bar && inside.len() == 1 && label.to_lowercase().starts_with("search") {
                ElementKind::Field
            } else if bar && centred && inside.len() == 1 {
                ElementKind::Button
            } else {
                continue;
            };
            add(kind, label.into(), r);
            spent[first] = true;
            continue;
        }
        let (long, thin) = (r.w.max(r.h), r.w.min(r.h));
        if long < 15.0 * k || long > LARGEST_ICON * k || thin < 7.7 * k || long > 3.0 * thin {
            continue;
        }
        let under = (0..lines.len()).find(|&i| {
            let l = &lines[i].bounds;
            (l.center().0 - r.center().0).abs() < 0.2 * r.w.max(l.w) && l.y >= r.bottom() - 4.0 && l.y - r.bottom() < 0.4 * r.h && l.w < 2.2 * r.w
        });
        if let Some(i) = under {
            spent[i] = true;
            add(ElementKind::Icon, lines[i].text.clone(), r);
            continue;
        }
        let beside = lines
            .iter()
            .filter(|l| {
                let gap = l.bounds.x - r.right();
                (l.bounds.center().1 - r.center().1).abs() < 0.5 * r.h && (-4.0..26.0 * k).contains(&gap)
            })
            .min_by(|a, b| a.bounds.x.total_cmp(&b.bounds.x));
        add(ElementKind::Icon, beside.map(|l| l.text.clone()).unwrap_or_default(), r);
    }
    for (l, _) in lines.iter().zip(&spent).filter(|(_, s)| !**s) {
        out.push(Element { id: 0, kind: ElementKind::Text, label: l.text.clone(), bounds: l.bounds });
    }
    order_by(&mut out, |e| e.bounds, |e| if e.kind == ElementKind::Switch { e.label.rsplit_once(", ").map_or("", |l| l.0) } else { &e.label });
    for (i, e) in out.iter_mut().enumerate() {
        e.id = i as u32 + 1;
    }
    out
}

/// In points: app icons are 60 to 68, small widgets 158.
const LARGEST_ICON: f32 = 137.0;

/// Outlined shapes outside the text.
fn shapes(p: &Planes, lines: &[TextLine], n: usize, k: f32) -> Vec<Blob> {
    let (Some(luma), Some(chroma)) = (Plane::luma(p), Plane::chroma(p)) else { return Vec::new() };
    let (y, w, h) = luma.shrink(n);
    let [u, v] = chroma.map(|c| c.shrink(n / 2));
    let mut edge = vec![0u8; w * h];
    let mut mark = |px: &[u8], pw: usize, ph: usize, most: u8| {
        let (cw, ch) = (w.min(pw), h.min(ph));
        for y in 0..ch.saturating_sub(1) {
            let (a, b) = (&px[y * pw..][..cw], &px[(y + 1) * pw..][..cw]);
            let row = &mut edge[y * w..][..cw];
            for x in 0..cw.saturating_sub(1) {
                row[x] |= ((a[x].abs_diff(a[x + 1]) > most) | (a[x].abs_diff(b[x]) > most)) as u8;
            }
        }
    };
    mark(&y, w, h, 10);
    mark(&u.0, u.1, u.2, 8);
    mark(&v.0, v.1, v.2, 8);
    for l in lines {
        if let Some((x, y, bw, bh)) = l.bounds.grow(n as f32).scaled(1.0 / n as f32).pixels(w, h) {
            for r in y..y + bh {
                edge[r * w + x..][..bw].fill(0);
            }
        }
    }
    let mut v = blobs(&mut edge, w);
    v.retain(|b| b.w > 3 && b.h > 3);
    v.sort_by_key(|b| std::cmp::Reverse(b.w * b.h));
    // the glyph inside an icon is part of it, but a card isn't one
    let limit = (LARGEST_ICON * k / n as f32) as usize;
    let mut kept: Vec<Blob> = Vec::new();
    for b in v {
        let inner = kept.iter().any(|k| k.w <= limit && b.x >= k.x && b.y >= k.y && b.x + b.w <= k.x + k.w && b.y + b.h <= k.y + k.h);
        if !inner {
            kept.push(b);
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::find::tests::line;
    use crate::synth::Pic;

    fn pill(p: &mut Pic, x: usize, y: usize, on: bool) {
        let track = if on { 150.0 } else { 232.0 };
        for i in 0..60 {
            p.round(x as f32 + 46.0 + i as f32, y as f32 + 46.0, 92.0, 46.0, track, 1.0);
        }
        p.round(x as f32 + if on { 106.0 } else { 46.0 }, y as f32 + 46.0, 80.0, 40.0, 255.0, 1.0);
    }

    fn screen() -> (Pic, Vec<TextLine>) {
        let mut p = Pic::new(1284, 2778, 255);
        pill(&mut p, 1060, 300, true);
        pill(&mut p, 1060, 450, false);
        // an app icon with its name under it
        p.round(200.0, 800.0, 180.0, 40.0, 90.0, 1.0);
        p.round(200.0, 800.0, 90.0, 45.0, 240.0, 1.0);
        // a filled button
        p.rect(100, 2300, 1084, 150, 110);
        // an icon alone
        p.round(1150.0, 1400.0, 70.0, 35.0, 30.0, 1.0);
        p.rect(0, 600, 1284, 1, 200);
        let l = vec![line("Bluetooth", 60.0, 326.0), line("Airplane", 60.0, 476.0), line("Safari", 145.0, 905.0), line("Continue", 560.0, 2355.0)];
        (p, l)
    }

    #[test]
    fn kinds_labels_and_order() {
        let (p, l) = screen();
        let e = elements(&p.planes(), &l);
        let got: Vec<_> = e.iter().map(|e| (e.id, e.kind.as_str(), e.label.as_str())).collect();
        assert_eq!(
            got,
            [(1, "text", "Bluetooth"), (2, "switch", "Bluetooth, on"), (3, "text", "Airplane"), (4, "switch", "Airplane, off"), (5, "icon", "Safari"), (6, "icon", ""), (7, "button", "Continue")]
        );
        assert!(e[4].bounds.iou(&Rect::new(110.0, 710.0, 180.0, 180.0)) > 0.85);
        assert!(e[6].bounds.iou(&Rect::new(100.0, 2300.0, 1084.0, 150.0)) > 0.9);
        let mut l = l;
        l.reverse();
        assert_eq!(elements(&p.planes(), &l), e);
    }

    #[test]
    fn small_and_sideways_phones() {
        for (w, h) in [(750, 1334), (1334, 750)] {
            let mut p = Pic::new(w, h, 255);
            // 51 x 31 points at 2x
            for i in 0..40 {
                p.round(531.0 + i as f32, 331.0, 62.0, 31.0, 150.0, 1.0);
            }
            p.round(571.0, 331.0, 54.0, 27.0, 255.0, 1.0);
            p.round(130.0, 560.0, 120.0, 28.0, 90.0, 1.0);
            let e = elements(&p.planes(), &[line("Wi-Fi", 40.0, 311.0), line("Maps", 90.0, 630.0)]);
            let got: Vec<_> = e.iter().map(|e| (e.kind.as_str(), e.label.as_str())).collect();
            assert_eq!(got, [("text", "Wi-Fi"), ("switch", "Wi-Fi, on"), ("icon", "Maps")], "{w}");
        }
    }

    #[test]
    fn odd_pictures() {
        assert!(elements(&Pic::new(3, 3, 0).planes(), &[]).is_empty());
        let p = Pic::new(400, 400, 9);
        assert_eq!(elements(&p.planes(), &[line("far away", 9000.0, -50.0)]).len(), 1);
        let mut r = crate::synth::Rng(4);
        let mut p = Pic::new(300, 500, 0);
        p.y.iter_mut().for_each(|v| *v = r.next() as u8);
        elements(&p.planes(), &[]);
    }
}
