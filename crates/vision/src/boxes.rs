//! Questions and sheets in front of a page, with their buttons. iOS's own and an app's can't be told apart by looking.

use std::cell::{LazyCell, OnceCell};

use crate::look::{apart, tint, Colour, Look, CELL};
use crate::{point_scale, similarity, Planes, Rect, TextLine};

#[derive(Clone, Debug, PartialEq)]
pub struct PopupButton {
    /// Empty when the buttons of this question can't be read. Then none of them may be pressed.
    pub label: String,
    /// The whole button, not only its text.
    pub bounds: Rect,
    /// 0 to 1. Under 0.7 it is only coloured text without an outline.
    pub sure: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Popup {
    pub bounds: Rect,
    /// What it says, without the buttons.
    pub text: String,
    /// In reading order. Never empty.
    pub buttons: Vec<PopupButton>,
    /// 0 to 1.
    pub sure: f32,
}

impl Popup {
    /// The one button with this label. None when there is none, or more than one.
    pub fn button(&self, label: &str) -> Option<&PopupButton> {
        let mut v = self.buttons.iter().filter(|b| !b.label.is_empty() && similarity(&b.label, label) >= 0.999);
        let one = v.next()?;
        v.next().is_none().then_some(one)
    }
}

/// In points.
const LEAST: (f32, f32) = (170.0, 76.0);
const BUTTON: (f32, f32) = (28.0, 110.0);
/// What stands above it isn't dimmed with the rest.
const STATUS: f32 = 60.0;

/// The question or sheet in front of the page, if there is one with buttons. A mere card of the page isn't one: either
/// the page around it is darkened, or `before`, a picture from before it came, shows the same page without it.
pub fn popup(now: &Planes, lines: &[TextLine], before: Option<&Planes>) -> Option<Popup> {
    search(now, lines, before, None)
}

/// The first box with buttons that `takes` wants. Nothing proves that it isn't a card of the page, so this is for a press that must
/// not hit a question unasked. `takes` is also told whether it stands like one: in the middle and clearly narrower than the page.
pub fn popup_shape(now: &Planes, lines: &[TextLine], takes: &dyn Fn(&Popup, bool) -> bool) -> Option<Popup> {
    search(now, lines, None, Some(takes))
}

/// Everything outlined or filled that is at least as high as a button, the smallest first.
pub fn drawn(now: &Planes, lines: &[TextLine]) -> Vec<Rect> {
    let Some(look) = Look::new(now) else { return Vec::new() };
    let k = point_scale(now.width, now.height);
    let mut v = look.boxes(6, lines, &look.fills());
    v.retain(|b| b.h >= 20.0 * k);
    v.sort_by(|a, b| a.area().total_cmp(&b.area()));
    v
}

fn search(now: &Planes, lines: &[TextLine], before: Option<&Planes>, shape: Option<&dyn Fn(&Popup, bool) -> bool>) -> Option<Popup> {
    let look = Look::new(now)?;
    // only looked at when there is something with buttons
    let old = LazyCell::new(|| Some(Behind { look: Look::new(before?).filter(|o| (o.w, o.h) == (look.w, look.h))?, edges: OnceCell::new() }));
    let k = point_scale(now.width, now.height);
    let (pw, ph) = (now.width as f32, now.height as f32);
    let fills = look.fills();
    let boxes = look.boxes(6, lines, &fills);
    let holds = |r: &Rect| lines.iter().any(|l| r.contains(l.bounds.center()));
    let fits = |b: &Rect| b.w > LEAST.0 * k && b.h > BUTTON.0 * k && b.w < 0.985 * pw && b.h < 0.95 * ph && holds(b);
    let whole = joined(fills, k);
    // a part between two of its lines isn't a box of its own
    let part = |b: &Rect| {
        let near = |a: f32, b: f32| (a - b).abs() < 2.5 * k;
        whole.iter().any(|w| w.area() > 1.1 * b.area() && w.iou(b) > 0.9 * b.area() / w.area() && (near(w.x, b.x) || near(w.right(), b.right())) && (near(w.y, b.y) || near(w.bottom(), b.bottom()) || near(w.w, b.w)))
    };
    let mut areas: Vec<Rect> = boxes.iter().copied().filter(|b| !part(b)).chain(whole.iter().copied()).filter(fits).collect();
    areas.extend(sheet(&look, k));
    // the smallest one first: a card holds its rows, and a sheet its cards
    areas.sort_by(|a, b| a.area().total_cmp(&b.area()));
    // buttons in a panel aren't questions of their own
    let inside = |r: &Rect| r.h < LEAST.1 * k && areas.iter().any(|o| o.area() > 1.2 * r.area() && o.intersect(r).area() > 0.98 * r.area());
    for r in areas.iter().copied().filter(|r| !inside(r)) {
        // Cancel in a box of its own, below or above
        let apart: Vec<(&Rect, &TextLine)> = boxes
            .iter()
            .filter(|b| !part(b) && (b.x - r.x).abs() < 4.0 * k && (b.w - r.w).abs() < 4.0 * k && ((3.0 * k..16.0 * k).contains(&(b.y - r.bottom())) || (3.0 * k..16.0 * k).contains(&(r.y - b.bottom()))))
            .filter_map(|b| Some((b, only(b, lines)?)))
            // two fields under each other look like this too, but their text stands at one side
            .filter(|(b, l)| (l.bounds.center().0 - b.center().0).abs() < 0.08 * b.w)
            .collect();
        let bounds = apart.iter().fold(r, |u, b| u.union(b.0));
        if bounds.h < LEAST.1 * k {
            continue;
        }
        let (mut buttons, first) = buttons(&look, &r, lines, &boxes, k);
        buttons.extend(apart.iter().map(|(b, l)| PopupButton { label: l.text.clone(), bounds: **b, sure: 0.9 }));
        if buttons.is_empty() {
            continue;
        }
        // these two look at the whole picture, so they come last
        let darkened = darkened(&look, &r, &bounds, k);
        let came = old.as_ref().is_some_and(|o| came(o, &look, &r, &bounds, k));
        let stands = darkened || came;
        // a header with a line under it ends like a sheet as wide as the screen
        if !stands && (shape.is_none() || bounds.w >= 0.985 * pw) {
            continue;
        }
        let said = |l: &&TextLine| r.contains(l.bounds.center()) && !buttons.iter().any(|b| b.bounds.contains(l.bounds.center()));
        let mut text: Vec<TextLine> = lines.iter().filter(said).cloned().collect();
        crate::reading_order(&mut text);
        let text = text.iter().map(|l| l.text.trim()).collect::<Vec<_>>().join(" ");
        crate::find::order_by(&mut buttons, |b| b.bounds, |b| &b.label);
        let least = buttons.iter().map(|b| b.sure).fold(1.0, f32::min);
        let sure: f32 = if darkened && came { 0.95 } else { 0.85 };
        let p = Popup { bounds, text, buttons, sure: if first { sure.min(least + 0.1) } else { sure.min(0.7) } };
        let like_one = (bounds.center().0 - pw / 2.0).abs() < 8.0 * k && (0.4 * pw..0.88 * pw).contains(&bounds.w) && bounds.h < 0.7 * ph;
        if stands || shape.is_some_and(|takes| takes(&p, like_one)) {
            return Some(p);
        }
    }
    None
}

/// Plain areas that thin lines cut apart, put together again.
fn joined(mut v: Vec<(Rect, Colour)>, k: f32) -> Vec<Rect> {
    let near = |a: f32, b: f32| (a - b).abs() < 2.5 * k;
    let fits = |a: &Rect, b: &Rect| {
        let side = near(a.y, b.y) && near(a.h, b.h) && (near(a.right(), b.x) || near(b.right(), a.x));
        // one end may be hidden by what floats there
        let over = (near(a.x, b.x) || near(a.right(), b.right())) && a.w.min(b.w) > 0.6 * a.w.max(b.w) && (near(a.bottom(), b.y) || near(b.bottom(), a.y));
        side || over
    };
    v.retain(|a| a.0.h > 20.0 * k);
    let mut i = 0;
    while i < v.len() {
        match (0..v.len()).find(|&j| j != i && apart(v[i].1, v[j].1) <= 8 && fits(&v[i].0, &v[j].0)) {
            Some(j) => {
                let u = v[i].0.union(&v[j].0);
                v[i.min(j)].0 = u;
                v.remove(i.max(j));
                i = 0;
            }
            None => i += 1,
        }
    }
    v.into_iter().map(|a| a.0).collect()
}

fn only<'a>(b: &Rect, lines: &'a [TextLine]) -> Option<&'a TextLine> {
    let mut v = lines.iter().filter(|l| b.contains(l.bounds.center()));
    let l = v.next()?;
    v.next().is_none().then_some(l)
}

/// From the upper edge of a sheet as wide as the screen to the bottom.
fn sheet(look: &Look, k: f32) -> Option<Rect> {
    let (w, h) = (look.w as f32, look.h as f32);
    let c = look.k;
    (0..(0.85 * h) as usize).map(|y| y as f32).filter(|y| *y > 0.05 * h).find_map(|y| {
        let step = (0..24).filter(|i| {
            let x = w * (0.15 + 0.7 * (*i as f32 + 0.5) / 24.0);
            apart(look.at(x, y), look.at(x, y - 2.0)) > 10
        });
        if step.count() < 23 {
            return None;
        }
        let inside = look.colour(&Rect::new(0.2 * w, y + 2.0 * c, 0.6 * w, 4.0 * c))?;
        // round at both corners, plain further in: a bar or a picture has square ones
        let round = [1.0, w - 2.0].iter().all(|x| apart(look.at(*x, y + 1.5 * c), inside) > 10 && apart(look.at(*x, y + 60.0 * c), look.at(w / 2.0, y + 4.0 * c)) <= 10);
        round.then(|| Rect::new(0.0, y * CELL, w * CELL, (h - y) * CELL))
    }).filter(|r| r.h > LEAST.1 * k)
}

/// What floats over everything, undarkened, in points: AssistiveTouch's button, or our own pointer.
const FLOATING: f32 = 68.0;

/// Whether a dark veil lies on the page: nothing around the box is as bright as white paper or white letters, but
/// something is half as bright. `own` is the box with what belongs to it.
fn darkened(look: &Look, r: &Rect, own: &Rect, k: f32) -> bool {
    let Some(ground) = look.colour(&r.scaled(1.0 / CELL)) else { return false };
    // a light box is itself what white looks like here
    let white = if ground[0] > 180 { ground[0] as f32 } else { 255.0 };
    let own = own.scaled(1.0 / CELL).grow(12.0 * look.k);
    let (mut bright, mut half) = (Vec::new(), 0u32);
    let kind: [u8; 256] = std::array::from_fn(|v| match v as f32 / white {
        // a veil of iOS leaves 0.84 of white, and the video's light fringes around letters reach 0.9
        v if v >= 0.93 => 2,
        v if v >= 0.4 => 1,
        _ => 0,
    });
    for y in (STATUS * k / CELL) as usize..look.h {
        for (x, v) in look.light(y).iter().enumerate() {
            let p = (x as f32, y as f32);
            match kind[*v as usize] {
                0 => {}
                _ if own.contains(p) => {}
                1 => half += 1,
                _ => bright.push(p),
            }
        }
    }
    // a few cells may be anything
    let few = 30.0 * look.k * look.k;
    // the brightest spot of its size may float above the veil; on a page without one there is more
    let side = FLOATING * look.k;
    let tile = |p: &(f32, f32)| ((p.0 / side * 2.0) as usize, (p.1 / side * 2.0) as usize);
    let (nx, ny) = ((look.w as f32 / side * 2.0) as usize + 2, (look.h as f32 / side * 2.0) as usize + 2);
    let mut count = vec![0u32; nx * ny];
    for p in &bright {
        let (x, y) = tile(p);
        count[y * nx + x] += 1;
    }
    // squares of half its size, three by three, so that it fits wherever it stands
    let around = |x: usize, y: usize| (y..(y + 3).min(ny)).map(|b| count[b * nx + x..b * nx + (x + 3).min(nx)].iter().sum::<u32>()).sum::<u32>();
    let most = (0..ny).flat_map(|y| (0..nx).map(move |x| (x, y))).max_by_key(|(x, y)| around(*x, *y));
    let Some((sx, sy)) = most else { return false };
    let spot: Vec<&(f32, f32)> = bright.iter().filter(|p| (sx..sx + 3).contains(&tile(p).0) && (sy..sy + 3).contains(&tile(p).1)).collect();
    let across = |f: fn(&(f32, f32)) -> f32| {
        let v = spot.iter().map(|p| f(p));
        v.clone().fold(f32::MIN, f32::max) - v.fold(f32::MAX, f32::min)
    };
    let floats = !spot.is_empty() && across(|p| p.0) <= side && across(|p| p.1) <= side;
    let left = bright.len() - if floats { spot.len() } else { 0 };
    (left as f32) <= few && half as f32 > few
}

/// The picture from before, and the edges of both.
struct Behind {
    look: Look,
    edges: OnceCell<(Vec<u8>, Vec<u8>)>,
}

/// Whether `r` has an edge that wasn't there, over a page that is still the same.
fn came(before: &Behind, now: &Look, r: &Rect, own: &Rect, k: f32) -> bool {
    let old = &before.look;
    let c = r.scaled(1.0 / CELL);
    let (dx, dy) = (24.0 * now.k, (24.0 * now.k).min(c.h / 4.0));
    let edge = |look: &Look| {
        let mut n = (0, 0);
        let mut see = |a: (f32, f32), b: (f32, f32)| {
            if look.has(a.0, a.1) && look.has(b.0, b.1) {
                n.1 += 1;
                n.0 += (apart(look.at(a.0, a.1), look.at(b.0, b.1)) > 4) as u32;
            }
        };
        let mut x = c.x + dx;
        while x < c.right() - dx {
            see((x, c.y - 2.0), (x, c.y + 1.5));
            see((x, c.bottom() - 2.0), (x, c.bottom() + 2.0));
            x += 2.0;
        }
        let mut y = c.y + dy;
        while y < c.bottom() - dy {
            see((c.x - 2.0, y), (c.x + 1.5, y));
            see((c.right() - 2.0, y), (c.right() + 2.0, y));
            y += 2.0;
        }
        n.0 as f32 / (n.1 as f32).max(1.0)
    };
    if edge(now) < 0.7 || edge(old) > 0.4 {
        return false;
    }
    // edges of the page behind survive a veil, but not a change of page
    let (a, b) = before.edges.get_or_init(|| (old.edges(24, &[]), now.edges(10, &[])));
    let own = own.scaled(1.0 / CELL).grow(12.0 * now.k);
    let (mut had, mut kept) = (0u32, 0u32);
    for y in (STATUS * k / CELL) as usize..now.h {
        for x in 0..now.w {
            if a[y * now.w + x] > 0 && !own.contains((x as f32, y as f32)) {
                had += 1;
                kept += b[y * now.w + x] as u32;
            }
        }
    }
    had < 40 || kept as f32 > 0.8 * had as f32
}

/// The buttons in `r`, and whether it was clear which part is text.
fn buttons(look: &Look, r: &Rect, lines: &[TextLine], boxes: &[Rect], k: f32) -> (Vec<PopupButton>, bool) {
    let own: Vec<&TextLine> = lines.iter().filter(|l| r.contains(l.bounds.center())).collect();
    let mid = |l: &TextLine, b: &Rect| (l.bounds.center().0 - b.center().0).abs() < 0.08 * b.w;
    let (mut v, clear) = between_rules(look, r, &own, k);
    // filled or outlined ones
    for b in boxes {
        let high = (BUTTON.0 * k..64.0 * k).contains(&b.h);
        // a strip of the panel itself reaches one of its sides
        let within = b.x > r.x + 3.0 * k && b.right() < r.right() - 3.0 * k;
        if high && within && r.contains(b.center()) && b.w > 28.0 * k && !v.iter().any(|o| o.bounds.contains(b.center()) || b.contains(o.bounds.center())) {
            if let Some(l) = only(b, lines).filter(|l| mid(l, b)) {
                v.push(PopupButton { label: l.text.clone(), bounds: *b, sure: 0.9 });
            }
        }
    }
    // coloured words in the middle, below everything that is said
    let taken = |l: &TextLine, v: &[PopupButton]| v.iter().any(|b| b.bounds.contains(l.bounds.center()));
    let mut low: Vec<&&TextLine> = own.iter().filter(|l| !taken(l, &v)).collect();
    low.sort_by(|a, b| b.bounds.y.total_cmp(&a.bounds.y));
    for l in low {
        let coloured = look.ink(&l.bounds).is_some_and(|(g, i)| tint(i) > 28.0 && tint(g) < 20.0 && apart(g, i) > 60);
        let alone = own.iter().filter(|o| (o.bounds.center().1 - l.bounds.center().1).abs() < l.bounds.h).count() == 1;
        if !coloured || !alone || !mid(l, r) || v.is_empty() && l.bounds.y < r.center().1 {
            break;
        }
        v.push(PopupButton { label: l.text.clone(), bounds: l.bounds.grow(10.0 * k).intersect(r), sure: 0.6 });
    }
    (v, clear)
}

/// Cells between thin lines, as in the questions up to iOS 18 and in action sheets.
fn between_rules(look: &Look, r: &Rect, own: &[&TextLine], k: f32) -> (Vec<PopupButton>, bool) {
    let c = r.scaled(1.0 / CELL);
    let inset = 14.0 * look.k;
    let far = |a: Colour, b: Colour| apart(a, b) > 4;
    // where a thin line runs through nearly all of it, in text-free cells
    let level = |y: f32, x0: f32, x1: f32| {
        let n = 40;
        let hit = (0..n).filter(|i| {
            let x = x0 + (x1 - x0) * (*i as f32 + 0.5) / n as f32;
            far(look.at(x, y), look.at(x, y - 2.0)) && far(look.at(x, y), look.at(x, y + 2.0)) && !far(look.at(x, y - 2.0), look.at(x, y + 2.0))
        });
        hit.count() as f32 >= 0.9 * n as f32
    };
    let mut ys = vec![c.y];
    let mut y = c.y + 8.0 * look.k;
    while y < c.bottom() - 8.0 * look.k {
        if level(y, c.x + inset, c.right() - inset) {
            ys.push(y);
            y += 8.0 * look.k;
        } else {
            y += 1.0;
        }
    }
    if ys.len() < 2 {
        return (Vec::new(), true);
    }
    ys.push(c.bottom());
    let mut cells: Vec<(Rect, Vec<&TextLine>)> = Vec::new();
    for w in ys.windows(2) {
        let (y0, y1) = (w[0] + 3.0, w[1] - 3.0);
        let upright = |x: f32| {
            let n = 20;
            let hit = (0..n).filter(|i| {
                let y = y0 + (y1 - y0) * (*i as f32 + 0.5) / n as f32;
                far(look.at(x, y), look.at(x - 2.0, y)) && far(look.at(x, y), look.at(x + 2.0, y)) && !far(look.at(x - 2.0, y), look.at(x + 2.0, y))
            });
            hit.count() >= 18
        };
        let mut xs = vec![c.x];
        let mut x = c.x + 40.0 * look.k;
        while x < c.right() - 40.0 * look.k {
            if upright(x) {
                xs.push(x);
                x += 40.0 * look.k;
            } else {
                x += 1.0;
            }
        }
        xs.push(c.right());
        for v in xs.windows(2) {
            let b = Rect::new(v[0], w[0], v[1] - v[0], w[1] - w[0]).scaled(CELL);
            cells.push((b, own.iter().filter(|l| b.contains(l.bounds.center())).copied().collect()));
        }
    }
    let button = |(b, l): &(Rect, Vec<&TextLine>)| {
        let ok = (BUTTON.0 * k..BUTTON.1 * k).contains(&b.h) && (1..=3).contains(&l.len()) && l.iter().all(|l| (l.bounds.center().0 - b.center().0).abs() < 0.08 * b.w);
        ok.then(|| PopupButton { label: l.iter().map(|l| l.text.trim()).collect::<Vec<_>>().join(" "), bounds: *b, sure: 0.9 })
    };
    // the uppermost cell is what is said, unless it looks just like the buttons under it
    let mut clear = true;
    let mut from = 1;
    if let [(a, la), rest @ ..] = &cells[..] {
        if let ([one], Some((b, lb))) = (&la[..], rest.first()) {
            let like = (a.h - b.h).abs() < 0.12 * b.h && lb.iter().all(|l| (l.bounds.h - one.bounds.h).abs() < 0.4 * l.bounds.h);
            if like {
                from = 0;
                clear = rest.len() > 1;
            }
        }
    }
    let mut v: Vec<PopupButton> = cells[from..].iter().filter_map(button).collect();
    // in a script that the text reader doesn't know one gives nothing, and what the others give is rubbish
    if !v.is_empty() {
        let blank = |(b, l): &&(Rect, Vec<&TextLine>)| l.is_empty() && v.iter().any(|o| (o.bounds.h - b.h).abs() < 0.1 * b.h);
        let more: Vec<_> = cells[from..].iter().filter(blank).map(|(b, _)| PopupButton { label: String::new(), bounds: *b, sure: 0.5 }).collect();
        if !more.is_empty() {
            v.extend(more);
            v.iter_mut().for_each(|b| (b.label, b.sure) = (String::new(), 0.5));
        }
    }
    (v, clear)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw::*;

    fn behind(ui: &mut Ui) {
        ui.clock();
        let ink = ui.ink();
        let right = ui.s.right;
        ui.text(if right { "التقويم" } else { "Calendar" }, 20.0, 80.0, 26.0, ink, At::Start);
        let n = if ui.s.phone == WIDE { 5 } else { 9 };
        for (i, y) in ui.rows(110.0, n).into_iter().enumerate() {
            let b = ui.s.body.min(24.0);
            ui.text(if right { "حدث في التقويم" } else { ["Delete", "Dentist", "Lunch with Anna", "Allow", "Gym"][i % 5] }, 32.0, y, b, ink, At::Start);
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Look3 {
        /// Centred, thin lines, up to iOS 18.
        Ruled,
        /// Capsules, iOS 26.
        Capsules,
        /// From the bottom, Cancel apart.
        Actions,
        /// Small, beside its button, iOS 26.
        Small,
    }

    /// AssistiveTouch's button as it was measured on a phone: dark, with a light disc. And our pointer.
    fn float(ui: &mut Ui, x: f32, y: f32) {
        ui.glass(x - 30.0, y - 30.0, 60.0, 60.0, 15.0, [40, 40, 44], 0.85);
        ui.glass(x - 20.0, y - 20.0, 40.0, 40.0, 20.0, [130, 130, 134], 0.8);
        ui.glass(x - 14.0, y - 14.0, 28.0, 28.0, 14.0, WHITE, 0.95);
        ui.glass(x - 50.0, y + 24.0, 19.0, 19.0, 9.5, [128, 128, 128], 0.55);
    }

    /// Returns the whole box and each button's area.
    fn ask(ui: &mut Ui, look: Look3, title: &str, text: &str, names: &[&str]) -> (Rect, Vec<Rect>) {
        let (ink, b) = (ui.ink(), ui.s.body);
        let panel = if ui.s.dark { [44, 44, 46] } else { [249, 249, 249] };
        let rule = mix(panel, if ui.s.dark { WHITE } else { BLACK }, 0.18);
        let blue = if ui.s.dark { [10, 132, 255] } else { BLUE };
        let cell = (b * 1.5 + 18.0).max(44.0);
        let two = names.len() == 2 && b < 24.0 && look != Look3::Actions;
        let rows = if two { 1.0 } else { names.len() as f32 };
        let head = 40.0 + b * 1.3 + if text.is_empty() { 0.0 } else { b * 1.3 };
        let mut v = Vec::new();
        match look {
            Look3::Ruled => {
                let (w, h) = (270.0, head + rows * cell);
                let (x, y) = ((ui.w - w) / 2.0, (ui.h - h) / 2.0);
                let hidden = ui.real(x, y, w, h);
                ui.cover(hidden);
                ui.rect(x, y, w, h, 14.0, panel);
                ui.text(title, ui.w / 2.0, y + 18.0 + b * 0.6, b, ink, At::Mid);
                if !text.is_empty() {
                    ui.text(text, ui.w / 2.0, y + 18.0 + b * 1.8, b * 0.76, ink, At::Mid);
                }
                ui.rect(x, y + head, w, 0.34, 0.0, rule);
                if two {
                    ui.rect(x + w / 2.0, y + head, 0.34, cell, 0.0, rule);
                }
                for (i, n) in names.iter().enumerate() {
                    let (bx, by, bw) = if two { (x + w / 2.0 * i as f32, y + head, w / 2.0) } else { (x, y + head + cell * i as f32, w) };
                    if i > 0 && !two {
                        ui.rect(x, by, w, 0.34, 0.0, rule);
                    }
                    ui.text(n, bx + bw / 2.0, by + cell / 2.0, b, if n.starts_with("Del") { RED } else { blue }, At::Mid);
                    v.push(ui.real(bx, by, bw, cell));
                }
                (ui.real(x, y, w, h), v)
            }
            Look3::Capsules | Look3::Small => {
                let w = if look == Look3::Small { 230.0 } else { 310.0 };
                let gap = 10.0;
                let h = head + rows * (cell + gap) + 12.0;
                let (x, y) = if look == Look3::Small { (ui.w - w - 14.0, (ui.h - h - 40.0).max(60.0)) } else { ((ui.w - w) / 2.0, (ui.h - h) / 2.0) };
                let hidden = ui.real(x, y, w, h);
                ui.cover(hidden);
                ui.rect(x, y, w, h, 30.0, panel);
                ui.text(title, x + 24.0, y + 18.0 + b * 0.6, b, ink, At::Start);
                if !text.is_empty() {
                    ui.text(text, x + 24.0, y + 18.0 + b * 1.8, b * 0.76, ink, At::Start);
                }
                let fill = mix(panel, if ui.s.dark { WHITE } else { [120, 120, 128] }, 0.16);
                for (i, n) in names.iter().enumerate() {
                    let bw = if two { (w - 24.0 - gap) / 2.0 } else { w - 24.0 };
                    let (bx, by) = if two { (x + 12.0 + (bw + gap) * i as f32, y + head) } else { (x + 12.0, y + head + (cell + gap) * i as f32) };
                    let main = i == names.len() - 1;
                    ui.rect(bx, by, bw, cell, cell / 2.0, if main { blue } else { fill });
                    ui.text(n, bx + bw / 2.0, by + cell / 2.0, b, if main { WHITE } else { ink }, At::Mid);
                    v.push(ui.real(bx, by, bw, cell));
                }
                (ui.real(x, y, w, h), v)
            }
            Look3::Actions => {
                let (x, w) = (8.0, ui.w - 16.0);
                let high = (b * 1.5 + 30.0).max(57.0);
                let top = if title.is_empty() { 0.0 } else { 42.0 };
                let n = names.len() - 1;
                let last = ui.h - 20.0 - high;
                let y = last - 8.0 - high * n as f32 - top;
                let hidden = ui.real(x, y, w, last + high - y);
                ui.cover(hidden);
                ui.rect(x, y, w, top + high * n as f32, 13.0, panel);
                if top > 0.0 {
                    let g = ui.grey();
                    ui.text(title, ui.w / 2.0, y + 21.0, 13.0, g, At::Mid);
                }
                for (i, s) in names.iter().enumerate() {
                    let by = if i == n { last } else { y + top + high * i as f32 };
                    if i == n {
                        ui.rect(x, by, w, high, 13.0, panel);
                    } else if i > 0 || top > 0.0 {
                        ui.rect(x, by, w, 0.34, 0.0, rule);
                    }
                    ui.text(s, ui.w / 2.0, by + high / 2.0, b * 1.15, blue, At::Mid);
                    v.push(ui.real(x, by, w, high));
                }
                (ui.real(x, y, w, last + high - y), v)
            }
        }
    }

    const ASKS: [(&str, &str, &[&str]); 5] = [
        ("Delete", "This can't be undone.", &["Cancel", "Delete"]),
        ("Save this password?", "", &["Not Now", "Save"]),
        ("Allow Maps to use your place?", "Used to show the way.", &["Allow Once", "While Using the App", "Don\u{2019}t Allow"]),
        ("حذف", "لا يمكن التراجع", &["إلغاء", "حذف"]),
        ("Termin löschen?", "Er wird entfernt.", &["Abbrechen", "Löschen"]),
    ];

    #[test]
    fn every_look_in_every_style() {
        let mut all = styles();
        all.extend([false, true].map(|right| Style { body: 28.0, right, ..PLAIN }));
        let cases: Vec<_> = all.into_iter().enumerate().flat_map(|(i, s)| [Look3::Ruled, Look3::Capsules, Look3::Actions, Look3::Small].map(|l| (i, s, l))).collect();
        each(cases, |(i, s, look)| {
            let (s, look) = (*s, *look);
            let (title, text, names) = ASKS[if s.right { 3 } else if s.body > 20.0 { 0 } else { [0, 1, 2, 4][i % 4] }];
            if s.phone == WIDE && names.len() > 2 {
                return;
            }
            let mut ui = Ui::new(s);
            behind(&mut ui);
            let mut old = Ui::new(s);
            behind(&mut old);
            old.done();
            // iOS 26 darkens little or not at all
            let veil = matches!(look, Look3::Ruled | Look3::Actions);
            if veil {
                ui.dim(0.3);
            }
            let (r, want) = ask(&mut ui, look, title, text, names);
            ui.done();
            let before = old.planes();
            for before in if veil { vec![None, Some(&before)] } else { vec![Some(&before)] } {
                let p = popup(&ui.planes(), &ui.lines, before).unwrap_or_else(|| panic!("none, before: {}", before.is_some()));
                assert!(p.bounds.iou(&r) > 0.93, "{:?} {r:?}", p.bounds);
                assert_eq!(p.buttons.len(), names.len(), "{p:?}");
                for (n, w) in names.iter().zip(&want) {
                    let b = p.button(n).unwrap_or_else(|| panic!("{n} {p:?}"));
                    assert!(b.bounds.iou(w) > 0.8, "{b:?} {w:?}");
                }
                // the one from the bottom has only a title
                assert_eq!(p.text, if look == Look3::Actions { title.into() } else { [title, text].join(" ").trim().to_string() });
            }
        });
    }

    #[test]
    fn with_what_windows_reads() {
        let cases: Vec<_> = english().into_iter().enumerate().flat_map(|(i, s)| [Look3::Ruled, Look3::Capsules, Look3::Actions, Look3::Small].map(|l| (i, s, l))).collect();
        each(cases, |(i, s, look)| {
            let (title, text, names) = ASKS[i % 2];
            let mut old = Ui::new(*s);
            behind(&mut old);
            let mut ui = Ui::new(*s);
            behind(&mut ui);
            if matches!(look, Look3::Ruled | Look3::Actions) {
                ui.dim(0.3);
            }
            let (_, want) = ask(&mut ui, *look, title, text, names);
            ui.done();
            old.done();
            let Some(lines) = read(&ui) else { return };
            let p = popup(&ui.planes(), &lines, Some(&old.planes())).expect("a question");
            for (n, w) in names.iter().zip(&want) {
                match p.button(n) {
                    Some(b) => assert!(b.bounds.iou(w) > 0.8, "{b:?} {w:?}"),
                    None => assert!(!lines.iter().any(|l| l.text == *n && w.contains(l.bounds.center())), "{n} {p:?}"),
                }
            }
        });
    }

    /// AssistiveTouch is always on where this runs, and its button stays bright over a darkened page.
    #[test]
    fn with_the_floating_button() {
        let cases: Vec<_> = styles().into_iter().flat_map(|s| [Look3::Ruled, Look3::Capsules, Look3::Actions, Look3::Small].into_iter().flat_map(move |l| [false, true].map(|over| (s, l, over)))).collect();
        each(cases, |(s, look, over)| {
            let (title, text, names) = ASKS[if s.right { 3 } else { 0 }];
            let draw = |asked: bool, at: (f32, f32)| {
                let mut ui = Ui::new(*s);
                behind(&mut ui);
                let mut b = (Rect::default(), Vec::new());
                if asked {
                    if matches!(look, Look3::Ruled | Look3::Actions) {
                        ui.dim(0.3);
                    }
                    b = ask(&mut ui, *look, title, text, names);
                }
                float(&mut ui, at.0, at.1);
                ui.done();
                (ui, b)
            };
            // in a corner, or on the side of the box, beside its title
            let (first, (r, _)) = draw(true, (40.0, 100.0));
            let side = first.flip(r.scaled(1.0 / first.k));
            let at = if *over { (side.x.max(24.0), side.y + 32.0) } else if side.y > 160.0 { (first.w - 40.0, 110.0) } else { (36.0, first.h - 34.0) };
            let (ui, (r, want)) = draw(true, at);
            let (old, _) = draw(false, at);
            let before = old.planes();
            let veil = matches!(look, Look3::Ruled | Look3::Actions);
            for before in if veil { vec![None, Some(&before)] } else { vec![Some(&before)] } {
                let p = popup(&ui.planes(), &ui.lines, before).unwrap_or_else(|| panic!("none, before: {}", before.is_some()));
                assert!(p.bounds.iou(&r) > 0.9, "{:?} {r:?}", p.bounds);
                assert_eq!(p.buttons.len(), names.len(), "{p:?}");
                assert!(names.iter().zip(&want).all(|(n, w)| p.button(n).is_some_and(|b| b.bounds.iou(w) > 0.8)), "{p:?}");
            }
            assert_eq!(popup(&old.planes(), &old.lines, None), None);
        });
    }

    #[test]
    fn a_title_like_a_button_is_no_button() {
        // the first row of an action sheet without a title is one
        let mut ui = Ui::new(PLAIN);
        behind(&mut ui);
        ui.dim(0.3);
        ask(&mut ui, Look3::Actions, "", "", &["Take Photo", "Photo Library", "Cancel"]);
        ui.done();
        let p = popup(&ui.planes(), &ui.lines, None).unwrap();
        assert_eq!(p.buttons.iter().map(|b| b.label.as_str()).collect::<Vec<_>>(), ["Take Photo", "Photo Library", "Cancel"]);
        // twice the same label: none is chosen
        let mut ui = Ui::new(PLAIN);
        behind(&mut ui);
        ui.dim(0.3);
        ask(&mut ui, Look3::Ruled, "Which one?", "", &["Work", "Work", "Home"]);
        ui.done();
        let p = popup(&ui.planes(), &ui.lines, None).unwrap();
        assert_eq!((p.button("Work"), p.buttons.len()), (None, 3));
    }

    #[test]
    fn a_sheet_with_plain_words_for_buttons() {
        for dark in [false, true] {
            let s = Style { dark, ..PLAIN };
            let mut old = Ui::new(s);
            behind(&mut old);
            let mut ui = Ui::new(s);
            behind(&mut ui);
            ui.dim(0.3);
            let (h, c, ink) = (ui.h, if dark { [44, 44, 46] } else { WHITE }, ui.ink());
            let hidden = ui.real(0.0, h - 380.0, ui.w, 420.0);
            ui.cover(hidden);
            ui.rect(0.0, h - 380.0, ui.w, 420.0, 12.0, c);
            ui.text("Use a passkey?", ui.w / 2.0, h - 300.0, 24.0, ink, At::Mid);
            ui.rect(30.0, h - 170.0, ui.w - 60.0, 50.0, 12.0, BLUE);
            ui.text("Continue", ui.w / 2.0, h - 145.0, 17.0, WHITE, At::Mid);
            ui.text("Not Now", ui.w / 2.0, h - 90.0, 17.0, BLUE, At::Mid);
            old.done();
            ui.done();
            let p = popup(&ui.planes(), &ui.lines, Some(&old.planes())).unwrap();
            assert_eq!(p.buttons.iter().map(|b| (b.label.as_str(), b.sure > 0.7)).collect::<Vec<_>>(), [("Continue", true), ("Not Now", false)]);
            assert_eq!(p.text, "Use a passkey?");
        }
    }

    #[test]
    fn ordinary_pages_have_none() {
        let mut n = 0;
        for s in styles() {
            let pages: [fn(&mut Ui); 5] = [
                behind,
                |ui| {
                    // a card with a button on it
                    ui.clock();
                    let (c, ink) = (ui.card(), ui.ink());
                    ui.rect(20.0, 120.0, ui.w - 40.0, 180.0, 16.0, c);
                    ui.text("Welcome back", 40.0, 150.0, 20.0, ink, At::Start);
                    ui.rect(40.0, 230.0, ui.w - 80.0, 48.0, 12.0, BLUE);
                    ui.text("Continue", ui.w / 2.0, 254.0, 17.0, WHITE, At::Mid);
                },
                |ui| {
                    // the same on a dark page of its own
                    ui.rect(0.0, 0.0, ui.w, ui.h, 0.0, [20, 24, 40]);
                    ui.text("9:41", 42.0, 28.0, 16.0, WHITE, At::Start);
                    ui.text("Your plan", 40.0, 90.0, 24.0, WHITE, At::Start);
                    ui.rect(20.0, 120.0, ui.w - 40.0, 180.0, 16.0, WHITE);
                    ui.rect(40.0, 230.0, ui.w - 80.0, 48.0, 12.0, BLUE);
                    ui.text("Upgrade", ui.w / 2.0, 254.0, 17.0, WHITE, At::Mid);
                },
                |ui| {
                    // keys
                    let (h, w) = (ui.h, ui.w);
                    let (c, ink) = (ui.card(), ui.ink());
                    for i in 0..12 {
                        let (x, y) = (6.0 + (w - 8.0) / 3.0 * (i % 3) as f32, h - 230.0 + 54.0 * (i / 3) as f32);
                        ui.rect(x, y, (w - 8.0) / 3.0 - 6.0, 46.0, 5.0, c);
                        ui.text(&format!("{}", i + 1), x + (w - 8.0) / 6.0 - 3.0, y + 23.0, 22.0, ink, At::Mid);
                    }
                },
                |_| {},
            ];
            for (i, draw) in pages.iter().enumerate() {
                let mut ui = Ui::new(s);
                draw(&mut ui);
                ui.done();
                assert_eq!(popup(&ui.planes(), &ui.lines, None), None, "{i} {s:?}");
                // the same page before, and another one
                assert_eq!(popup(&ui.planes(), &ui.lines, Some(&ui.planes())), None, "{i} {s:?}");
                let mut other = Ui::new(s);
                pages[(i + 1) % 2](&mut other);
                if i < 2 {
                    assert_eq!(popup(&ui.planes(), &ui.lines, Some(&other.done().planes())), None, "{i} {s:?} after another page");
                }
                n += 1;
            }
        }
        assert_eq!(n, 5 * styles().len());
    }
}
