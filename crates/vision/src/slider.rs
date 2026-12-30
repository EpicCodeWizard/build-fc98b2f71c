use crate::look::{apart, tint, Look, CELL};
use crate::{Planes, Rect};

#[derive(Clone, Debug, PartialEq)]
pub struct Slider {
    pub track: Rect,
    pub upright: bool,
    /// None: only the end of the filled part shows. A progress bar looks the same.
    pub knob: Option<Rect>,
    /// 0 to 1 from the left, or from the bottom, whichever way the page is read.
    pub share: f32,
    /// `share` may be off by this much.
    pub within: f32,
    /// Shares at which marks stand along the track.
    pub ticks: Vec<f32>,
    pub sure: f32,
}

/// In points.
const THICK: (f32, f32) = (1.6, 11.0);
const LEAST: f32 = 80.0;
/// Half a knob's height.
const HALF: (f32, f32) = (5.0, 21.0);

/// The slider at `at`: a point on its knob or its track.
pub fn slider(p: &Planes, at: (f32, f32)) -> Result<Slider, &'static str> {
    let look = Look::new(p).ok_or("no picture")?;
    let at = (at.0 / CELL, at.1 / CELL);
    if !look.has(at.0, at.1) {
        return Err("outside the picture");
    }
    let level = lying(&look, at);
    let turned = look.turned();
    let upright = lying(&turned, (at.1, at.0)).map(|s| Slider {
        track: flip(&s.track),
        knob: s.knob.map(|k| flip(&k)),
        upright: true,
        share: 1.0 - s.share,
        ticks: s.ticks.iter().rev().map(|t| 1.0 - t).collect(),
        ..s
    });
    match (level, upright) {
        (Ok(_), Ok(_)) => Err("two bars cross here"),
        (Ok(s), _) | (_, Ok(s)) => Ok(s),
        (Err(a), Err(b)) => Err(if a == NONE { b } else { a }),
    }
}

const NONE: &str = "no slider here";

fn flip(r: &Rect) -> Rect {
    Rect::new(r.y, r.x, r.h, r.w)
}

struct Row<'a> {
    look: &'a Look,
    y: f32,
}

impl Row<'_> {
    /// How thick the bar is at `x`, in cells: from where it meets the ground above to where it does below. None where no
    /// bar is, or where something higher stands.
    fn thick(&self, x: f32) -> Option<(f32, f32)> {
        let (l, k) = (self.look, self.look.k);
        let c = l.at(x, self.y);
        let d = 0.5 * THICK.1 * k + 3.0 * k;
        if !l.has(x, self.y - d) || !l.has(x, self.y + d) {
            return None;
        }
        let (a, b) = (l.at(x, self.y - d), l.at(x, self.y + d));
        if apart(c, a) <= 9 || apart(c, b) <= 9 || apart(a, b) > 14 {
            return None;
        }
        let reach = |s: f32, g| (1..=d as usize).map(|i| i as f32).find(|i| apart(l.at(x, self.y + s * i), g) * 2 <= apart(c, g)).unwrap_or(d);
        Some((reach(-1.0, a), reach(1.0, b)))
    }

    /// Half the height of what stands at `x`, if it is as high above as below: a knob, seen by its edge or its shadow.
    /// The second answer is for one with a picture on it, whose edge is only found from outside.
    fn half(&self, x: f32) -> [Option<f32>; 2] {
        let (l, k) = (self.look, self.look.k);
        let c = l.at(x, self.y);
        let edge = |s: f32| (1..=(HALF.1 * k + 2.0) as usize).map(|i| i as f32).find(|i| l.has(x, self.y + s * i) && apart(l.at(x, self.y + s * i), c) >= 4);
        let fits = |a: f32, b: f32| ((a - b).abs() <= 3.5 * k && (HALF.0 * k..=HALF.1 * k).contains(&((a + b) / 2.0))).then_some((a + b) / 2.0);
        let near = edge(-1.0).zip(edge(1.0)).and_then(|(a, b)| fits(a, b));
        let far = |s: f32| {
            let most = (HALF.1 + 2.0) * k;
            let ground = l.at(x, self.y + s * most);
            (1..most as usize).rev().map(|i| i as f32).find(|i| l.has(x, self.y + s * i) && apart(l.at(x, self.y + s * i), ground) > 24)
        };
        [near, far(-1.0).zip(far(1.0)).and_then(|(a, b)| fits(a, b))]
    }
}

/// A lying one. Everything in cells.
fn lying(look: &Look, at: (f32, f32)) -> Result<Slider, &'static str> {
    let (k, w) = (look.k, look.w);
    let runs = |y: f32| {
        let row = Row { look, y };
        let mut v: Vec<(usize, usize)> = Vec::new();
        for x in 0..w {
            if row.thick(x as f32).is_some_and(|t| (THICK.0 * k..=THICK.1 * k).contains(&(t.0 + t.1 - 1.0))) {
                match v.last_mut() {
                    Some(l) if x - l.1 <= (1.5 * k) as usize => l.1 = x + 1,
                    _ => v.push((x, x + 1)),
                }
            }
        }
        v.retain(|r| r.1 - r.0 >= 2);
        v
    };
    // the row where the bar shows the longest, in its middle
    let mut best: Option<(usize, f32, Vec<(usize, usize)>)> = None;
    let near = (24.0 * k) as i32;
    let rows: Vec<(usize, f32, Vec<(usize, usize)>)> = (-near..=near)
        .map(|d| at.1.floor() + d as f32)
        .filter(|y| *y > 1.0 && *y < look.h as f32 - 2.0)
        .map(|y| {
            let v = runs(y);
            (v.iter().map(|r| r.1 - r.0).max().unwrap_or(0), y, v)
        })
        .collect();
    let most = rows.iter().map(|r| r.0).max().unwrap_or(0);
    let same: Vec<_> = rows.into_iter().filter(|r| r.0 as f32 >= 0.97 * most as f32).collect();
    let mid = same.len() / 2;
    if let Some(r) = same.into_iter().nth(mid) {
        best = Some(r);
    }
    let Some((_, y, runs)) = best else { return Err(NONE) };
    let row = Row { look, y };
    let Some(main) = runs.iter().enumerate().max_by_key(|(_, r)| r.1 - r.0).map(|x| x.0) else { return Err(NONE) };

    let (a, b) = runs[main];
    let mut t: Vec<f32> = (a..b).filter_map(|x| row.thick(x as f32)).map(|t| t.0 + t.1 - 1.0).collect();
    t.sort_by(f32::total_cmp);
    let Some(&usual) = t.get(t.len() / 2) else { return Err(NONE) };
    // a short piece beyond a knob may be its shadow, which goes on above and below
    let real = |r: &(usize, usize)| {
        let x = (r.0 + r.1) as f32 / 2.0;
        let c = look.at(x, y);
        let d = usual / 2.0 + 2.0 * k;
        [-d, d].iter().all(|d| 2 * apart(c, look.at(x, y + d)) > apart(c, look.at(x, y + 5.0 * d.signum() * k + d)))
    };
    // knobs stand in gaps of the bar
    let knob_in = |a: f32, b: f32| -> Option<Rect> {
        row.half((a + b) / 2.0).into_iter().flatten().find_map(|half| {
            let shape = (b - a) / (2.0 * half);
            // of a round one the outer parts are hardly higher than the bar
            let least = if half < 9.0 * k { 0.2 } else { 0.7 };
            let wide = if shape < 1.15 { 2.0 * half } else { b - a };
            (least..=2.4).contains(&shape).then(|| Rect::new((a + b - wide) / 2.0, y - half, wide, 2.0 * half))
        })
    };
    let (mut x0, mut x1) = (runs[main].0 as f32, runs[main].1 as f32);
    let mut knobs: Vec<Rect> = Vec::new();
    // a picture on the knob makes short runs of its own
    let short = |r: &(usize, usize)| ((r.1 - r.0) as f32) < 14.0 * k;
    let right: Vec<_> = runs[main + 1..].iter().collect();
    let left: Vec<_> = runs[..main].iter().rev().collect();
    let beyond = |v: &[&(usize, usize)]| v.iter().position(|r| !short(r)).unwrap_or(0);
    let skip = beyond(&right);
    for r in right.into_iter().skip(skip) {
        match knob_in(x1, r.0 as f32) {
            Some(mut b) => {
                // the thin rim of a round end
                if ((r.1 - r.0) as f32) < 3.0 * k {
                    b.w = r.1 as f32 - b.x;
                }
                x1 = if real(r) { r.1 as f32 } else { b.right() };
                knobs.push(b);
            }
            None => break,
        }
    }
    let skip = beyond(&left);
    for r in left.into_iter().skip(skip) {
        match knob_in(r.1 as f32, x0) {
            Some(mut b) => {
                if ((r.1 - r.0) as f32) < 3.0 * k {
                    b = Rect::new(r.0 as f32, b.y, b.right() - r.0 as f32, b.h);
                }
                x0 = if real(r) { r.0 as f32 } else { b.x };
                knobs.push(b);
            }
            None => break,
        }
    }
    // or at an end, where only its far side has no bar
    let mut at_end = false;
    if knobs.is_empty() {
        for (end, s) in [(x0, -1.0f32), (x1, 1.0f32)] {
            let far = (5..=(48.0 * k) as usize).map(|i| i as f32).find(|i| look.has(end + s * i, y) && apart(look.at(end + s * i, y), look.at(end + s * 4.0, y)) >= 4);
            if let Some(b) = far.and_then(|f| knob_in(end.min(end + s * f), end.max(end + s * f))) {
                knobs.push(b);
                at_end = true;
            }
        }
    }
    // a small one is a thicker place of the bar
    let thick: Vec<(f32, f32)> = (x0 as usize..x1 as usize).filter_map(|x| row.thick(x as f32).map(|t| (x as f32, t.0 + t.1 - 1.0))).collect();
    if knobs.is_empty() {
        let high: Vec<f32> = thick.iter().filter(|t| t.1 > usual + 2.5 * k).map(|t| t.0).collect();
        if let (Some(a), Some(b)) = (high.first(), high.last()) {
            if (4.0 * k..30.0 * k).contains(&(b - a)) && high.len() as f32 > 0.8 * (b - a) {
                knobs.push(Rect::new(*a, y - (b - a) / 2.0, b - a + 1.0, b - a + 1.0));
            }
        }
    }
    // each edge may be off by a cell, and the filled part measures otherwise than the rest
    let even = thick.iter().filter(|t| (t.1 - usual).abs() <= (1.2 * k).max(2.0) || knobs.iter().any(|b| t.0 >= b.x - k && t.0 <= b.right() + k)).count();
    if (even as f32) < 0.9 * thick.len() as f32 {
        return Err(NONE);
    }
    for b in &knobs {
        (x0, x1) = (x0.min(b.x), x1.max(b.right()));
    }
    let long = x1 - x0;
    if long < LEAST * k || at.0 < x0 - 10.0 * k || at.0 > x1 + 10.0 * k {
        return Err(NONE);
    }
    if knobs.len() > 1 {
        return Err("two knobs");
    }
    let out = |r: Rect| r.scaled(CELL);
    let track = out(Rect::new(x0, y - usual / 2.0, long, usual));
    if let Some(b) = knobs.first() {
        let travel = long - b.w;
        if travel < 0.5 * long {
            return Err("the knob is too large for this bar");
        }
        let share = ((b.x - x0) / travel).clamp(0.0, 1.0);
        // Apple's knob stops with its edge at the end of the track. An app's own may go on until its middle is there;
        // away from the ends nothing tells which, so take what lies between and say so
        let other = ((b.center().0 - x0) / long).clamp(0.0, 1.0);
        let face = look.colour(&Rect::new(b.center().0 - 0.3 * b.w, y - 0.3 * b.h, 0.6 * b.w, 0.6 * b.h));
        let apples = face.is_some_and(|c| c[0] > 225 && tint(c) < 10.0);
        let ends = b.x - x0 < 1.5 * k || x1 - b.right() < 1.5 * k;
        let (share, doubt) = if apples || ends { (share, 0.0) } else { ((share + other) / 2.0, (share - other).abs() / 2.0) };
        let ticks = ticks(look, y, usual, x0 + b.w / 2.0, travel);
        return Ok(Slider { track, upright: false, knob: Some(out(*b)), share, within: doubt + 1.5 / travel, ticks, sure: if at_end { 0.8 } else { 0.9 } });
    }
    // without one: the one place where the colour changes
    let colour = |x: f32| look.at(x, y);
    let mut change = Vec::new();
    let mut x = x0 + 2.0;
    while x + 4.0 < x1 {
        if apart(colour(x), colour(x + 3.0)) > 24 {
            change.push(x + 1.5);
            x += 6.0;
        } else {
            x += 1.0;
        }
    }
    match change[..] {
        [c] => Ok(Slider { track, upright: false, knob: None, share: (c - x0) / long, within: 2.0 / long, ticks: ticks(look, y, usual, x0, long), sure: 0.5 }),
        [] => Err("a plain bar without a knob"),
        _ => Err("a bar of many colours"),
    }
}

/// Marks at equal distances beside the bar.
fn ticks(look: &Look, y: f32, thick: f32, from: f32, travel: f32) -> Vec<f32> {
    let k = look.k;
    let mut best: Vec<f32> = Vec::new();
    for d in (1..=(20.0 * k) as usize).map(|d| thick / 2.0 + 1.5 * k + d as f32) {
        for s in [-1.0, 1.0] {
            let (y, a, b) = (y + s * d, from - 3.0 * k, from + travel + 3.0 * k);
            if !look.has(a, y) || !look.has(b, y) {
                continue;
            }
            // a mark differs from both sides of itself
            let on = |x: f32| apart(look.at(x, y), look.at(x - 3.0 * k, y)) > 20 && apart(look.at(x, y), look.at(x + 3.0 * k, y)) > 20;
            let mut v: Vec<(f32, f32)> = Vec::new();
            for x in (a as usize..b as usize).map(|x| x as f32).filter(|x| on(*x)) {
                match v.last_mut() {
                    Some(l) if x - l.1 <= 1.0 => l.1 = x,
                    _ => v.push((x, x)),
                }
            }
            let c: Vec<f32> = v.iter().map(|v| (v.0 + v.1 + 1.0) / 2.0).collect();
            if c.len() < 3 || c.len() <= best.len() {
                continue;
            }
            let step = (c[c.len() - 1] - c[0]) / (c.len() - 1) as f32;
            if step > 5.0 * k && step * (c.len() - 1) as f32 > 0.7 * travel && c.windows(2).all(|w| (w[1] - w[0] - step).abs() < 0.12 * step) {
                best = c;
            }
        }
    }
    best.into_iter().map(|x| ((x - from) / travel).clamp(0.0, 1.0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw::*;

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Kind {
        /// The white disc up to iOS 18.
        Disc,
        /// The wide knob of iOS 26.
        Wide,
        /// A coloured one of an app.
        Blue,
        /// Small, as on a video.
        Dot,
        /// None, the fill ends.
        Bare,
    }
    const KINDS: [Kind; 5] = [Kind::Disc, Kind::Wide, Kind::Blue, Kind::Dot, Kind::Bare];

    /// `share` from the left as it is seen. The knob's middle in pixels.
    fn put(ui: &mut Ui, kind: Kind, x: f32, y: f32, long: f32, share: f32, ticks: usize) -> (f32, f32) {
        let (kw, kh, t) = match kind {
            Kind::Disc => (28.0, 28.0, 4.0),
            Kind::Wide => (38.0, 24.0, 6.0),
            Kind::Blue => (22.0, 22.0, 5.0),
            Kind::Dot => (12.0, 12.0, 3.0),
            Kind::Bare => (0.0, 0.0, 6.0),
        };
        // drawn as on a left-to-right page: the mirrored one fills from the right
        let s = if ui.s.right { 1.0 - share } else { share };
        let c = x + kw / 2.0 + (long - kw) * s;
        let grey = mix(ui.card(), if ui.s.dark { WHITE } else { [120, 120, 128] }, if ui.s.contrast { 0.35 } else { 0.2 });
        ui.rect(x, y - t / 2.0, long, t, t / 2.0, grey);
        ui.rect(x, y - t / 2.0, c - x, t, t / 2.0, BLUE);
        for i in 0..ticks {
            let g = ui.grey();
            ui.rect(x + kw / 2.0 + (long - kw) * i as f32 / (ticks - 1) as f32 - 1.0, y + 16.0, 2.0, 4.0, 0.0, g);
        }
        let knob = match kind {
            Kind::Blue | Kind::Dot => BLUE,
            _ => WHITE,
        };
        if kind != Kind::Bare {
            if knob == WHITE {
                ui.shadow(c - kw / 2.0, y - kh / 2.0, kw, kh, kh / 2.0);
            }
            ui.rect(c - kw / 2.0, y - kh / 2.0, kw, kh, kh / 2.0, knob);
        }
        ui.real(c, y, 0.0, 0.0).center()
    }

    /// In points.
    fn see(ui: &mut Ui, x: f32, y: f32) -> Result<Slider, &'static str> {
        ui.done();
        slider(&ui.planes(), (x * ui.k, y * ui.k))
    }

    #[test]
    fn every_kind_in_every_style() {
        let mut cases = Vec::new();
        for s in styles() {
            for kind in KINDS {
                let all = [0.0, 0.03, 0.31, 1.0, 0.5, 0.77, 0.98];
                let n = cases.len();
                let some = [n % 7, (n + 3) % 7, (n + 5) % 7].map(|i| all[i]);
                cases.extend(some.into_iter().filter(|x| kind != Kind::Bare || (0.02..0.99).contains(x)).map(|x| (s.low(), kind, x)));
            }
        }
        each(cases, |(s, kind, share)| {
            let mut ui = Ui::new(*s);
            let y = ui.rows(180.0, 1)[0];
            let long = ui.w - 64.0;
            let c = put(&mut ui, *kind, 32.0, y, long, *share, 0);
            let x = (c.0 / ui.k + 9.0).min(ui.w - 34.0);
            let r = see(&mut ui, x, y).unwrap();
            // at the ends it has to be exact
            let own = matches!(kind, Kind::Blue | Kind::Dot);
            let most = if *share == 0.0 || *share == 1.0 { 0.002 } else if own { r.within + 0.5 / long } else { 2.5 / long };
            assert!((r.share - share).abs() <= most && r.within < if own { 0.04 } else { 0.012 }, "{r:?}");
            assert!((r.share - share).abs() <= 1.6 * r.within, "said {}: {r:?}", r.within);
            assert_eq!((r.knob.is_some(), r.upright, r.ticks.len()), (*kind != Kind::Bare, false, 0), "{r:?}");
            assert_eq!(r.sure > 0.6, *kind != Kind::Bare);
        });
    }

    #[test]
    fn upright_and_with_ticks() {
        for dark in [false, true] {
            let s = Style { dark, ..PLAIN };
            for share in [0.0, 0.25, 0.8, 1.0] {
                let mut ui = Ui::new(s);
                let c = ui.card();
                ui.rect(20.0, 100.0, 350.0, 420.0, 12.0, c);
                let (x, y, long) = (190.0, 130.0, 300.0);
                let m = y + 14.0 + (long - 28.0) * (1.0 - share);
                let g = mix(c, if dark { WHITE } else { [120, 120, 128] }, 0.25);
                ui.rect(x - 2.0, y, 4.0, long, 2.0, g);
                ui.rect(x - 2.0, m, 4.0, y + long - m, 2.0, BLUE);
                ui.shadow(x - 14.0, m - 14.0, 28.0, 28.0, 14.0);
                ui.rect(x - 14.0, m - 14.0, 28.0, 28.0, 14.0, WHITE);
                let r = see(&mut ui, x, 300.0).unwrap();
                assert!(r.upright && (r.share - share).abs() < 0.01, "{share} {r:?}");
            }
            for n in [5, 11] {
                let mut ui = Ui::new(s);
                let y = ui.rows(180.0, 1)[0];
                put(&mut ui, Kind::Disc, 32.0, y, 329.0, 0.5, n);
                let r = see(&mut ui, 100.0, y).unwrap();
                // the one under the knob's shadow may be missed only if all are
                assert_eq!(r.ticks.len(), n, "{dark} {r:?}");
                assert!(r.ticks.iter().enumerate().all(|(i, t)| (t - i as f32 / (n - 1) as f32).abs() < 0.012), "{r:?}");
            }
        }
    }

    #[test]
    fn neutral_in_the_middle() {
        let mut ui = Ui::new(PLAIN);
        let y = ui.rows(180.0, 1)[0];
        ui.rect(32.0, y - 3.0, 330.0, 6.0, 3.0, [220, 220, 224]);
        ui.rect(197.0, y - 3.0, 80.0, 6.0, 0.0, BLUE);
        ui.shadow(258.0, y - 12.0, 38.0, 24.0, 12.0);
        ui.rect(258.0, y - 12.0, 38.0, 24.0, 12.0, WHITE);
        let r = see(&mut ui, 277.0, y).unwrap();
        assert!((r.share - (277.0 - 32.0 - 19.0) / (330.0 - 38.0)).abs() < 0.01, "{r:?}");
    }

    /// Seen on a phone: the same slider was lost when it lay two pixels lower. The filled part measures a little thinner
    /// there than the rest: five cells and seven, where both edges fall into the middle of a cell.
    #[test]
    fn wherever_it_falls_on_the_pixels() {
        for s in styles() {
            for i in 0..12 {
                let mut ui = Ui::new(Style { right: false, ..s }.low());
                let (y, c) = (150.0 + i as f32 / 8.0, 100.0 + i as f32 / 6.0);
                let ground = ui.page();
                ui.rect(c, y - 2.1, 320.0 - c, 4.2, 2.1, mix(ground, [120, 120, 128], 0.36));
                ui.rect(20.0, y - 1.9, c - 20.0, 3.8, 1.9, BLUE);
                ui.shadow(c - 14.0, y - 14.0, 28.0, 28.0, 14.0);
                ui.rect(c - 14.0, y - 14.0, 28.0, 28.0, 14.0, WHITE);
                let r = see(&mut ui, c, y).unwrap_or_else(|e| panic!("{s:?} {i}: {e}"));
                assert!((r.share - (c - 34.0) / 272.0).abs() < 0.015, "{s:?} {i}: {r:?}");
            }
        }
    }

    /// Both seen on a phone: a knob with a leaf on it, and an app's own one whose middle goes to the very ends.
    #[test]
    fn a_picture_on_the_knob_and_one_that_goes_further() {
        for dark in [false, true] {
            let mut ui = Ui::new(Style { dark, ..PLAIN }.low());
            let (y, c) = (150.0, 91.0);
            let grey = if dark { [56, 56, 58] } else { [220, 220, 224] };
            let ground = ui.page();
            ui.rect(20.0, y - 2.0, 353.0, 4.0, 2.0, grey);
            ui.rect(20.0, y - 2.0, c - 20.0, 4.0, 2.0, BLUE);
            ui.rect(c - 17.0, y - 17.0, 34.0, 34.0, 17.0, BLUE);
            ui.rect(c - 8.0, y - 6.0, 11.0, 9.0, 4.0, ground);
            ui.rect(c - 1.0, y - 1.0, 9.0, 8.0, 3.0, ground);
            let r = see(&mut ui, c, y).unwrap();
            let want = (c - 17.0 - 20.0) / (353.0 - 34.0);
            assert!((r.share - want).abs() <= r.within && r.within < 0.05, "{dark} {want} {r:?}");

            let mut ui = Ui::new(Style { dark, ..PLAIN }.low());
            let c = 36.0 + 320.0 * 0.15;
            ui.rect(36.0, y - 3.0, 320.0, 6.0, 3.0, if dark { [90, 90, 90] } else { [200, 200, 204] });
            ui.rect(c - 14.0, y - 14.0, 28.0, 28.0, 14.0, [245, 155, 95]);
            let r = see(&mut ui, c, y).unwrap();
            assert!((r.share - 0.15).abs() <= r.within && r.within < 0.03, "{dark} {r:?}");
        }
    }

    #[test]
    fn what_is_no_slider() {
        let mut bad = Vec::new();
        for s in styles() {
            let cases: [(&str, fn(&mut Ui, f32)); 9] = [
                ("nothing", |_, _| {}),
                ("a line between rows", |ui, y| {
                    let c = ui.rule();
                    ui.rect(32.0, y, ui.w - 48.0, 0.34, 0.0, c);
                }),
                ("a full bar", |ui, y| ui.rect(32.0, y - 2.0, ui.w - 64.0, 4.0, 2.0, BLUE)),
                ("text", |ui, y| {
                    let c = ui.ink();
                    ui.text("How long should it take until this happens", 32.0, y, 15.0, c, At::Start);
                }),
                ("a switch", |ui, y| {
                    ui.rect(172.0, y - 15.5, 51.0, 31.0, 15.5, GREEN);
                    ui.rect(194.0, y - 13.5, 27.0, 27.0, 13.5, WHITE);
                }),
                ("two knobs", |ui, y| {
                    ui.rect(32.0, y - 2.0, ui.w - 64.0, 4.0, 2.0, BLUE);
                    for x in [120.0, 230.0] {
                        ui.shadow(x, y - 14.0, 28.0, 28.0, 14.0);
                        ui.rect(x, y - 14.0, 28.0, 28.0, 14.0, WHITE);
                    }
                }),
                ("dots of a page", |ui, y| {
                    let c = ui.grey();
                    for i in 0..5 {
                        ui.rect(160.0 + 16.0 * i as f32, y - 3.5, 7.0, 7.0, 3.5, c);
                    }
                }),
                ("a button", |ui, y| ui.rect(32.0, y - 20.0, ui.w - 64.0, 40.0, 10.0, BLUE)),
                ("a steps bar in many colours", |ui, y| {
                    for (i, c) in [RED, GREEN, BLUE, [255, 204, 0]].iter().enumerate() {
                        ui.rect(32.0 + 70.0 * i as f32, y - 3.0, 70.0, 6.0, 0.0, *c);
                    }
                }),
            ];
            for (name, draw) in cases {
                let mut ui = Ui::new(s.low());
                let y = ui.rows(180.0, 1)[0];
                draw(&mut ui, y);
                ui.done();
                for x in [60.0, 190.0] {
                    let to = ui.real(x, y, 0.0, 0.0).center();
                    if let Ok(r) = slider(&ui.planes(), to) {
                        bad.push(format!("{name} {s:?} {r:?}"));
                    }
                }
            }
        }
        assert!(bad.is_empty(), "CASES {}:\n{}", bad.len(), bad.join("\n"));
    }
}
