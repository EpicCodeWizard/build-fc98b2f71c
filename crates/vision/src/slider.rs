use crate::look::{apart, median, tint, Colour, Look, CELL};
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

/// Nothing lies where the knob will be at `share`: a picture taken then would show it. Something small at one side of it, such as a
/// mark, doesn't count.
pub fn slider_room(p: &Planes, s: &Slider, share: f32) -> bool {
    let (Some(look), Some(knob)) = (Look::new(p), s.knob) else { return true };
    let (look, track, knob, share) = if s.upright { (look.turned(), flip(&s.track), flip(&knob), 1.0 - share) } else { (look, s.track, knob, share) };
    let (track, knob, k) = (track.scaled(1.0 / CELL), knob.scaled(1.0 / CELL), look.k);
    let y = track.center().1;
    let middle = track.x + knob.w / 2.0 + share.clamp(0.0, 1.0) * (track.w - knob.w);
    // it stands there itself now, with its shadow
    let own = |x: f32| x >= knob.x - 6.0 * k && x <= knob.right() + 6.0 * k;
    let d = (0.5 * THICK.1 + 3.0) * k;
    [-1.0f32, 1.0].iter().all(|side| {
        let beside: Vec<Colour> = (track.x as usize..track.right() as usize).map(|x| x as f32).filter(|x| !own(*x)).map(|x| look.at(x, y + side * d)).collect();
        let Some(ground) = middle_colour(&beside) else { return true };
        let y = y + side * (knob.h / 2.0 + 2.0 * k);
        let taken = [-0.35, 0.0, 0.35].iter().map(|q| middle + q * knob.w).filter(|x| !own(*x) && look.has(*x, y) && apart(look.at(*x, y), ground) > 14).count();
        taken < 2
    })
}

fn middle_colour(v: &[Colour]) -> Option<Colour> {
    let of = |i: usize| median(&mut v.iter().map(|c| c[i]).collect::<Vec<u8>>());
    Some([of(0)?, of(1)?, of(2)?])
}

const NONE: &str = "no slider here";
const COVERED: &str = "something lies over its track or beside the end of it, so where it ends can't be told";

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

struct Bar<'a> {
    row: &'a Row<'a>,
    runs: &'a [(usize, usize)],
    main: (usize, usize),
    /// From end to end, as found.
    span: (f32, f32),
    usual: f32,
}

impl Bar<'_> {
    /// It ends there in that direction, and isn't only lost there: `thick` needs the same ground on both sides, and a button, a
    /// card or a label beside the bar takes that away, as does what lies over it. A share would then count from a wrong end.
    fn ends(&self, s: f32, knob: bool) -> bool {
        let x = if s > 0.0 { self.span.1 } else { self.span.0 };
        let (l, k, y) = (self.row.look, self.row.look.k, self.row.y);
        let at = |i: f32| x + s * i - if s > 0.0 { 0.0 } else { 1.0 };
        let near = (3.0 * k).ceil();
        if !l.has(at(near), y) {
            return true;
        }
        // the bar itself still shows: other than what is right above and below it. A knob's shadow is round and does not
        let high = self.usual / 2.0 + 2.0 * k;
        let c = l.at(at(near), y);
        if [-high, high].iter().all(|d| apart(c, l.at(at(near), y + d)) > 9) {
            return false;
        }
        // there is the ground that it lies on, as beside its nearest part. A knob's shadow reaches some points
        let mut parts = self.runs.iter().filter(|r| r.0 as f32 >= self.span.0 && r.1 as f32 <= self.span.1 && (r.1 - r.0) as f32 >= 5.0 * k);
        let part = if s > 0.0 { parts.next_back() } else { parts.next() }.unwrap_or(&self.main);
        let (a, b) = (part.0 as f32, part.1 as f32);
        let inside = if s > 0.0 { b - 1.0 - 2.0 * k } else { a + 2.0 * k }.clamp(a, b - 1.0);
        let d = 0.5 * THICK.1 * k + 3.0 * k;
        let ground = [l.at(inside, y - d), l.at(inside, y + d)];
        let far = if knob { 9.0 } else { 5.0 } * k;
        let mut free = (near as i32 - 1..=far as i32).map(|i| at(i as f32)).filter(|x| l.has(*x, y));
        if !free.any(|x| ground.iter().any(|g| apart(l.at(x, y), *g) <= 14)) {
            return false;
        }
        // nor does it go on behind something of the ground's own colour
        let own = l.at(inside, y);
        !self.runs.iter().any(|r| {
            let (from, to) = if s > 0.0 { (r.0 as f32 - x, r.0 as f32 + 2.0 * k) } else { (x - r.1 as f32, r.1 as f32 - 1.0 - 2.0 * k) };
            (0.0..70.0 * k).contains(&from) && (r.1 - r.0) as f32 >= 14.0 * k && apart(l.at(to, y), own) <= 12
        })
    }
}

/// Nothing foreign lies over it or close to it: beside the whole of the bar and past both its ends there is one ground, the knob
/// stands on that ground, and the bar has one colour on either side of it. AssistiveTouch's button is none of these, and has a disc in
/// its middle that looks like a knob, so a share would be told from it, or from an end that it hides. `k` cells are a point.
fn bare(look: &Look, y: f32, span: (f32, f32), knob: &Rect, usual: f32) -> bool {
    let k = look.k;
    let (x0, x1) = span;
    // the shadow of a knob goes that far
    let rim = 6.0 * k;
    let (left, right) = (knob.x - rim, knob.right() + rim);
    let at_end = [knob.x <= x0 + k, knob.right() >= x1 - k];
    let past = |end: bool| 8.0 * k + if end { 3.0 * k } else { k };
    let (from, to) = ((x0 - past(at_end[0])).max(0.0) as usize, (x1 + past(at_end[1])).min(look.w as f32 - 1.0) as usize);
    let d = (0.5 * THICK.1 + 3.0) * k;
    let mut grounds = Vec::new();
    for side in [y - d, y + d] {
        if side < 0.0 || side >= look.h as f32 {
            return false;
        }
        let v: Vec<Colour> = (from..=to).map(|x| x as f32).filter(|x| *x < left || *x > right).map(|x| look.at(x, side)).collect();
        let Some(g) = middle_colour(&v) else { return false };
        if v.iter().any(|c| apart(*c, g) > 14) {
            return false;
        }
        grounds.push(g);
    }
    let ground = |x: f32, y: f32| grounds.iter().any(|g| apart(look.at(x, y), *g) <= 14);
    // on its own line past the ends
    for (s, x, knob) in [(-1.0, x0 - 1.0, at_end[0]), (1.0, x1, at_end[1])] {
        let (near, far) = if knob { (6.0, 9.0) } else { (3.0, 8.0) };
        let mut places = ((near * k) as usize + 1..=(far * k) as usize).map(|i| x + s * i as f32).filter(|x| look.has(*x, y));
        if places.any(|x| !ground(x, y)) {
            return false;
        }
    }
    let (c, half) = (knob.center().0, knob.h / 2.0);
    for more in [4.5, 5.5] {
        let off = half + more * k;
        if [-off, off].iter().all(|d| look.has(c, y + d) && !ground(c, y + d)) {
            return false;
        }
    }
    // another knob, or the real one beside what was taken for it, breaks the colour
    [(x0 + 3.0 * k, left), (right, x1 - 3.0 * k)].iter().all(|(a, b)| {
        let v: Vec<Colour> = if b - a < 2.0 { Vec::new() } else { (*a as usize..=*b as usize).map(|x| look.at(x as f32, y)).collect() };
        // a neutral place in the middle, from which it fills to the knob, is one change and no more
        middle_colour(&v).is_none_or(|m| v.iter().all(|c| apart(*c, m) <= 24) || one_step(&v, usual))
    })
}

/// It goes from one plain colour to another once.
fn one_step(v: &[Colour], thick: f32) -> bool {
    let (Some(a), Some(b)) = (v.first(), v.last()) else { return true };
    let first = v.iter().take_while(|c| apart(**c, *a) <= 24).count();
    let last = v.iter().rev().take_while(|c| apart(**c, *b) <= 24).count();
    // the blend between the two is thinner than the bar
    (first + last) as f32 + thick.max(3.0) >= v.len() as f32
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
    // the row where most of the bar shows, in its middle. Its longest part alone doesn't tell: a button above or below one end hides that
    // in some rows, and the thin rim of the bar's other side can be the longest there
    let mut best: Option<(usize, f32, Vec<(usize, usize)>)> = None;
    let near = (24.0 * k) as i32;
    let rows: Vec<(usize, f32, Vec<(usize, usize)>)> = (-near..=near)
        .map(|d| at.1.floor() + d as f32)
        .filter(|y| *y > 1.0 && *y < look.h as f32 - 2.0)
        .map(|y| {
            let v = runs(y);
            (v.iter().map(|r| r.1 - r.0).filter(|l| *l as f32 >= 5.0 * k).sum(), y, v)
        })
        .collect();
    let most = rows.iter().map(|r| r.0).max().unwrap_or(0);
    let same: Vec<_> = rows.into_iter().filter(|r| r.0 as f32 >= 0.97 * most as f32).collect();
    let mid = same.len() / 2;
    if let Some(r) = same.into_iter().nth(mid) {
        best = Some(r);
    }
    let Some((_, mut y, mut found)) = best else { return Err(NONE) };
    // a button above or below hides the ground in all rows but the bar's rim, where the last points beside a knob are missing and 98 % is
    // told as 100. So go to the middle of the bar, which its longest part shows
    let row = Row { look, y };
    let mut off: Vec<f32> = found.iter().max_by_key(|r| r.1 - r.0).map_or(0..0, |r| r.0..r.1).filter_map(|x| row.thick(x as f32)).map(|t| t.1 - t.0).collect();
    off.sort_by(f32::total_cmp);
    let off = off.get(off.len() / 2).map_or(0.0, |o| (o / 2.0).trunc());
    if off != 0.0 {
        y += off;
        found = runs(y);
    }
    let runs = found;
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
    // a wide one is as high beside its middle, unlike a button with a disc on it
    let even_high = |a: f32, b: f32, half: f32| [0.25, 0.75].iter().all(|q| row.half(a + (b - a) * q).into_iter().flatten().any(|h| (h - half).abs() <= 0.25 * half + 1.0));
    // knobs stand in gaps of the bar
    let knob_in = |a: f32, b: f32| -> Option<Rect> {
        row.half((a + b) / 2.0).into_iter().flatten().find_map(|half| {
            let shape = (b - a) / (2.0 * half);
            // of a round one the outer parts are hardly higher than the bar
            let least = if half < 9.0 * k { 0.2 } else { 0.7 };
            let wide = if shape < 1.15 { 2.0 * half } else { b - a };
            ((least..=2.4).contains(&shape) && (shape < 1.15 || even_high(a, b, half))).then(|| Rect::new((a + b - wide) / 2.0, y - half, wide, 2.0 * half))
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
    let bar = Bar { row: &row, runs: &runs, main: runs[main], span: (x0, x1), usual };
    if !(bar.ends(-1.0, knobs.iter().any(|b| b.x <= x0 + k)) && bar.ends(1.0, knobs.iter().any(|b| b.right() >= x1 - k))) {
        return Err(COVERED);
    }
    if knobs.first().is_some_and(|b| !bare(look, y, (x0, x1), b, usual)) {
        return Err(COVERED);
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

    /// Every whole percent on every size of phone, light and dark, both ways round: with nothing near it is told, and with
    /// AssistiveTouch's button at an end, on the knob, on the track or close to one of them it is right or not told. Seen on a small
    /// phone, where the button hung right under the end: 66 was told as 70.
    #[test]
    fn every_percent_with_the_button_anywhere() {
        let (wrong, told, hidden) = (std::sync::Mutex::new(Vec::new()), std::sync::atomic::AtomicU32::new(0), std::sync::Mutex::new(std::collections::BTreeMap::new()));
        std::thread::scope(|t| {
            for phone in [SMALL, TALL, PLUS] {
                for (dark, right) in [(false, false), (true, false), (false, true), (true, true)] {
                    let (wrong, told, hidden) = (&wrong, &told, &hidden);
                    t.spawn(move || {
                        let s = Style { phone, dark, right, ..PLAIN }.low();
                        for p in 0..=100usize {
                            let kind = [Kind::Disc, Kind::Wide][p % 2];
                            let half = [14.0, 19.0][p % 2];
                            for case in 0..4 {
                                let mut ui = Ui::new(s);
                                let y = ui.rows(120.0, 1)[0];
                                let (share, long) = (p as f32 / 100.0, ui.w - 64.0);
                                let c = put(&mut ui, kind, 32.0, y, long, share, 0);
                                let seen = c.0 / ui.k;
                                let (left, end) = (32.0, 32.0 + long);
                                // over the longer part of the track, between the knob and the end
                                let mid = if seen - left > end - seen { (left + seen - half) / 2.0 } else { (seen + half + end) / 2.0 };
                                let n = p + case;
                                let place = match case {
                                    0 => None,
                                    // right on it
                                    1 => Some(([left, end, seen, mid][n % 4], y)),
                                    // above or below, touching it or not
                                    2 => Some(([left + 6.0, end - 6.0, seen + 20.0, mid][n % 4], y + [-34.0, -29.0, 28.0, 31.0, 36.0][n % 5])),
                                    // beside an end or the knob
                                    _ => Some(([left - 24.0, end + 24.0, seen - 38.0, seen + 38.0][n % 4], y + [-9.0, 0.0, 9.0][n % 3])),
                                };
                                if let Some((x, y)) = place {
                                    ui.floats(x, y);
                                }
                                // the finger goes to the knob, or beside it if that is hidden
                                let r = see(&mut ui, seen, y);
                                let what = format!("{phone:?} dark {dark} right {right} {kind:?} {p} %, button at {place:?}");
                                match r {
                                    Ok(r) => {
                                        told.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                        let hides = |x: f32| place.is_some_and(|b| case == 1 && (x - b.0).abs() < 20.0);
                                        if (r.share - share).abs() > 0.015 {
                                            wrong.lock().unwrap().push(format!("{what}: told {:.1}", r.share * 100.0));
                                        } else if [left + 2.0, end - 2.0, seen].into_iter().any(hides) {
                                            wrong.lock().unwrap().push(format!("{what}: told although an end or the knob is hidden"));
                                        }
                                    }
                                    Err(e) => {
                                        let lay = ["no button", "right on it", "above or below", "beside"][case];
                                        *hidden.lock().unwrap().entry((lay, e)).or_insert(0u32) += 1;
                                        if place.is_none() {
                                            wrong.lock().unwrap().push(format!("{what}: {e}"));
                                        }
                                    }
                                }
                            }
                        }
                    });
                }
            }
        });
        let wrong = wrong.into_inner().unwrap();
        println!("ENDS told {told:?}, wrong {}", wrong.len());
        for ((place, why), n) in hidden.into_inner().unwrap() {
            println!("ENDS not told, button {place}: {n} times \"{why}\"");
        }
        assert!(wrong.is_empty(), "CASES {}:\n{}", wrong.len(), wrong.join("\n"));
    }

    /// The button hangs a little below an end: the knob can be told where it is, and would be hidden there.
    #[test]
    fn the_place_that_it_would_go_to_is_free() {
        for dark in [false, true] {
            let mut ui = Ui::new(Style { dark, ..PLAIN });
            let y = ui.rows(120.0, 1)[0];
            let long = ui.w - 64.0;
            let c = put(&mut ui, Kind::Disc, 32.0, y, long, 0.3, 0);
            ui.floats(32.0 + long - 14.0, y + 40.0);
            let x = c.0 / ui.k;
            let r = see(&mut ui, x, y).unwrap();
            let free = [0.0, 0.29, 0.5, 0.7, 1.0].map(|share| slider_room(&ui.planes(), &r, share));
            assert_eq!(free, [true, true, true, true, false], "{dark}");
        }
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
