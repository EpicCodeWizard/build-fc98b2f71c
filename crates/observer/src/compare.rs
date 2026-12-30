//! `assert same_as`: whether the screen looks as in a picture that was saved before. Says where it differs, or that it
//! can't tell; never "the same" when something was seen that only may be harmless.

use phone::Planes;
use proto::{Code, Error, Region, Result};
use vision::{Rect, TextLine, point_scale};

/// A picture as it is saved: every pixel, in RGB.
#[derive(Clone, PartialEq)]
pub struct Photo {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
    /// What it was taken on: model, iOS, language, time.
    pub facts: Vec<(String, String)>,
}

/// Marks our own files.
const MAKER: &str = "iphone-mcp";
/// A phone's picture has at most 4 million pixels.
const MOST_PIXELS: usize = 12_000_000;
/// The fact that always differs.
pub const TIME: &str = "Taken";

impl Photo {
    pub fn of(p: &Planes) -> Result<Photo> {
        use capture::{color, decode::ColorInfo};
        let (w, h) = (p.width as usize, p.height as usize);
        let mut px = vec![0; w * h * 3];
        // read as in every other image that leaves here
        let c = ColorInfo { full_range: true, matrix: 6, primaries: 2, transfer: 2 };
        color::i420_to_rgb(p, &c, color::Rgb::Rgb, &mut px, w * 3).map_err(broken)?;
        Ok(Photo { w, h, px, facts: Vec::new() })
    }

    pub fn png(&self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        let made = |e: png::EncodingError| broken(e.to_string());
        let mut e = png::Encoder::new(&mut out, self.w as u32, self.h as u32);
        e.set_color(png::ColorType::Rgb);
        e.set_compression(png::Compression::Balanced);
        e.add_text_chunk("Software".into(), MAKER.into()).map_err(made)?;
        for (k, v) in &self.facts {
            e.add_itxt_chunk(k.clone(), v.clone()).map_err(made)?;
        }
        let mut w = e.write_header().map_err(made)?;
        w.write_image_data(&self.px).map_err(made)?;
        w.finish().map_err(made)?;
        Ok(out)
    }

    pub fn jpg(&self) -> Result<Vec<u8>> {
        use capture::jpeg::{Subsampling, encode};
        encode(&self.px, self.w as u32, self.h as u32, self.w * 3, capture::color::Rgb::Rgb, 95, Subsampling::S444).map_err(broken)
    }

    /// Only a file this server wrote: others were made in other ways, and are nobody's business here.
    pub fn from_png(b: &[u8]) -> Result<Photo> {
        let bad = |why: &str| Error::new(Code::BadRequest, format!("That file can't be compared with: {why}"));
        let limits = png::Limits { bytes: MOST_PIXELS * 4 };
        let mut r = png::Decoder::new_with_limits(std::io::Cursor::new(b), limits).read_info().map_err(|_| bad("it is no readable PNG"))?;
        let i = r.info();
        let (w, h) = (i.width as usize, i.height as usize);
        if !i.uncompressed_latin1_text.iter().any(|t| t.keyword == "Software" && t.text == MAKER) {
            return Err(bad("only pictures saved with `save_to` as .png will do"));
        }
        if w < 16 || h < 16 || w.saturating_mul(h) > MOST_PIXELS || (i.color_type, i.bit_depth) != (png::ColorType::Rgb, png::BitDepth::Eight) {
            return Err(bad("it is not a phone's screen"));
        }
        let facts = i.utf8_text.iter().filter_map(|t| Some((t.keyword.clone(), t.get_text().ok()?))).collect();
        let mut px = vec![0; w * h * 3];
        r.next_frame(&mut px).map_err(|_| bad("it is damaged"))?;
        Ok(Photo { w, h, px, facts })
    }

    /// Back to brightness and colour, as [`Photo::of`] took them.
    pub fn planes(&self) -> [Vec<u8>; 3] {
        let (cw, ch) = (self.w.div_ceil(2), self.h.div_ceil(2));
        let at = |x: usize, y: usize| {
            let i = (y.min(self.h - 1) * self.w + x.min(self.w - 1)) * 3;
            [self.px[i] as i32, self.px[i + 1] as i32, self.px[i + 2] as i32]
        };
        let y = (0..self.w * self.h).map(|i| self.luma(i % self.w, i / self.w) as u8).collect();
        let (mut u, mut v) = (Vec::with_capacity(cw * ch), Vec::with_capacity(cw * ch));
        for (cy, cx) in (0..ch).flat_map(|y| (0..cw).map(move |x| (y, x))) {
            let [r, g, b] = at(cx * 2, cy * 2);
            u.push((128 + (-169 * r - 331 * g + 500 * b) / 1000).clamp(0, 255) as u8);
            v.push((128 + (500 * r - 419 * g - 81 * b) / 1000).clamp(0, 255) as u8);
        }
        [y, u, v]
    }

    fn cells(&self) -> Cells {
        let (w, h) = (self.w.div_ceil(CELL), self.h.div_ceil(CELL));
        let mut v = Vec::with_capacity(w * h);
        for cy in 0..h {
            for cx in 0..w {
                let (mut s, mut n) = ([0i32; 3], 0);
                for y in cy * CELL..(cy * CELL + CELL).min(self.h) {
                    let row = &self.px[(y * self.w + cx * CELL) * 3..(y * self.w + (cx * CELL + CELL).min(self.w)) * 3];
                    for p in row.chunks_exact(3) {
                        (s[0], s[1], s[2], n) = (s[0] + p[0] as i32, s[1] + p[1] as i32, s[2] + p[2] as i32, n + 1);
                    }
                }
                let [r, g, b] = s.map(|s| s / n);
                // brightness, and two colour differences that brightness alone would miss
                v.push([(299 * r + 587 * g + 114 * b) / 1000, (b - g) / 2, (r - g) / 2]);
            }
        }
        Cells { w, v }
    }

    fn luma(&self, x: usize, y: usize) -> i32 {
        let i = (y * self.w + x) * 3;
        (299 * self.px[i] as i32 + 587 * self.px[i + 1] as i32 + 114 * self.px[i + 2] as i32) / 1000
    }

    /// The part of both pictures at `r`, side by side, `self` on the left.
    pub fn beside(&self, o: &Photo, r: Rect) -> Result<vision::Encoded> {
        use capture::jpeg::{Subsampling, encode};
        const GAP: usize = 8;
        let r = r.intersect(&Rect::new(0.0, 0.0, self.w.min(o.w) as f32, self.h.min(o.h) as f32));
        let (x, y, w, h) = (r.x as usize, r.y as usize, r.w as usize, r.h as usize);
        if w == 0 || h == 0 {
            return Err(broken("nothing to show".into()));
        }
        let wide = w * 2 + GAP;
        let mut px = vec![128u8; wide * h * 3];
        for row in 0..h {
            for (p, at) in [(self, 0), (o, w + GAP)] {
                let from = ((y + row) * p.w + x) * 3;
                px[(row * wide + at) * 3..][..w * 3].copy_from_slice(&p.px[from..from + w * 3]);
            }
        }
        let data = encode(&px, wide as u32, h as u32, wide * 3, capture::color::Rgb::Rgb, 90, Subsampling::S444).map_err(broken)?;
        Ok(vision::Encoded { mime: "image/jpeg", width: wide as u32, height: h as u32, data })
    }
}

fn broken(e: String) -> Error {
    Error::new(Code::Internal, format!("The picture could not be made: {e}"))
}

/// Pixels of a cell's side. The noise of the video averages out over it, and the thinnest stroke still shows.
const CELL: usize = 4;
/// Steps by which a cell's brightness and colours may differ between two pictures of one screen. Guesses, to be measured.
const NOISE: [i32; 3] = [10, 7, 7];
/// Changes this close belong together, in points.
const NEAR: f32 = 12.0;
/// A caret, or what is left of a scroll bar, is this thin, and as high as a line. So is an l or a 1.
const THIN: f32 = 4.0;
const LINE: std::ops::RangeInclusive<f32> = 12.0..=40.0;
/// Places that are named.
const NAMED: usize = 5;

struct Cells {
    w: usize,
    v: Vec<[i32; 3]>,
}

fn differ(a: &[i32; 3], b: &[i32; 3]) -> bool {
    (0..3).any(|i| (a[i] - b[i]).abs() > NOISE[i])
}

#[derive(Default)]
pub struct Options {
    /// Native pixels. None: all of it.
    pub region: Option<Rect>,
    pub ignore: Vec<Rect>,
    /// Percent of the compared area that may differ.
    pub most: f32,
    /// Where our own pointer rests, if it shows.
    pub pointer: Option<Rect>,
}

/// The screen now: two pictures, the second at least half a second later, and the text of the first.
pub struct Now<'a> {
    pub photo: &'a Photo,
    pub later: &'a Photo,
    pub lines: &'a [TextLine],
}

#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    pub at: Rect,
    /// What stood there, and what does now.
    pub was: String,
    pub is: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    Same,
    Differs {
        /// Percent of the compared area.
        share: f32,
        spots: Vec<Spot>,
        places: usize,
        /// Everything stands this many points lower than in the saved picture; higher when negative.
        lower: Option<f32>,
    },
    /// It is not at rest.
    Moving(Vec<Rect>),
    /// Only something as thin as a caret differs.
    Thin(Vec<Rect>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    pub verdict: Verdict,
    /// The line with the time, which was left out.
    pub clock: Option<Rect>,
    /// Our own pointer shows in one of them, and its place was left out.
    pub pointer: Option<Rect>,
    /// `iOS was 26.3, is 26.4.2`.
    pub other: Vec<String>,
}

/// `old_lines`: the text of the saved picture.
pub fn compare(old: &Photo, old_lines: &[TextLine], now: &Now, o: &Options) -> Result<Outcome> {
    let new = now.photo;
    if (old.w, old.h) != (new.w, new.h) {
        let turned = (old.w, old.h) == (new.h, new.w);
        let why = if turned { "the phone was held the other way" } else { "it was made on a phone with another screen, or with other display settings" };
        return Err(Error::new(Code::BadRequest, format!("The saved picture has {} x {} pixels, the screen {} x {}: {why}", old.w, old.h, new.w, new.h)));
    }
    let all = Rect::new(0.0, 0.0, new.w as f32, new.h as f32);
    let mut pointer = None;
    let done = |verdict, clock, pointer| Ok(Outcome { verdict, clock, pointer, other: others(&old.facts, &new.facts) });
    if (new.w, new.h) != (now.later.w, now.later.h) {
        return done(Verdict::Moving(vec![all]), None, pointer);
    }
    let scale = point_scale(new.w as u32, new.h as u32);
    let clock = clock(old_lines, now.lines, new, scale);
    let (a, b, c) = (old.cells(), new.cells(), now.later.cells());
    let area = o.region.unwrap_or(all);
    // what touches a left-out part belongs to it
    let out: Vec<Rect> = o.ignore.iter().copied().chain(clock).chain(o.pointer).map(|r| r.grow(CELL as f32 / 2.0)).collect();
    let counts: Vec<bool> = (0..b.v.len())
        .map(|i| {
            let m = (((i % b.w) * CELL + CELL / 2) as f32, ((i / b.w) * CELL + CELL / 2) as f32);
            area.contains(m) && !out.iter().any(|r| r.contains(m))
        })
        .collect();
    let compared = counts.iter().filter(|c| **c).count();
    if compared == 0 {
        return Err(Error::new(Code::BadRequest, "Nothing is left to compare: the area is empty or all of it is ignored"));
    }
    let mask = |a: &Cells, b: &Cells| -> Vec<bool> { (0..b.v.len()).map(|i| counts[i] && differ(&a.v[i], &b.v[i])).collect() };

    if let Some(r) = o.pointer {
        let there = |i: &usize| r.contains((((i % b.w) * CELL) as f32, ((i / b.w) * CELL) as f32));
        pointer = (0..b.v.len()).filter(there).any(|i| differ(&a.v[i], &b.v[i]) || differ(&b.v[i], &c.v[i])).then_some(r);
    }
    let near = (NEAR * scale / CELL as f32).ceil() as usize;
    let moving = groups(&mask(&b, &c), b.w, near);
    if !moving.is_empty() {
        return done(Verdict::Moving(moving.into_iter().take(NAMED).collect()), clock, pointer);
    }
    let diff = mask(&a, &b);
    let n = diff.iter().filter(|d| **d).count();
    let share = n as f32 * 100.0 / compared as f32;
    if n == 0 || share <= o.most {
        return done(Verdict::Same, clock, pointer);
    }
    let boxes = groups(&diff, b.w, near);
    let thin = |r: &Rect| r.w <= THIN * scale + CELL as f32 && LINE.contains(&(r.h / scale));
    if boxes.iter().all(thin) {
        return done(Verdict::Thin(boxes.into_iter().take(NAMED).collect()), clock, pointer);
    }
    let lower = if share > 1.0 { shifted(old, new, &area.intersect(&all), scale) } else { None };
    let text = |l: &[TextLine], r: &Rect| l.iter().filter(|l| l.bounds.intersect(r).area() > 0.0).map(|l| l.text.as_str()).collect::<Vec<_>>().join(" ");
    let places = boxes.len();
    let spots = boxes.into_iter().take(NAMED).map(|at| Spot { at, was: text(old_lines, &at), is: text(now.lines, &at) }).collect();
    done(Verdict::Differs { share, spots, places, lower }, clock, pointer)
}

/// Boxes around marked cells that are at most about `near` apart, the largest first.
fn groups(mask: &[bool], w: usize, near: usize) -> Vec<Rect> {
    // whole tiles of that size hang together with their neighbours
    let (near, h) = (near.max(1), mask.len() / w.max(1));
    let (tw, th) = (w.div_ceil(near), h.div_ceil(near));
    let mut tiles: Vec<Option<[usize; 4]>> = vec![None; tw * th];
    for (i, _) in mask.iter().enumerate().filter(|(_, m)| **m) {
        let (x, y) = (i % w, i / w);
        let t = tiles[y / near * tw + x / near].get_or_insert([x, y, x, y]);
        *t = [t[0].min(x), t[1].min(y), t[2].max(x), t[3].max(y)];
    }
    let mut out = Vec::new();
    for first in 0..tiles.len() {
        let Some(mut all) = tiles[first].take() else { continue };
        let mut todo = vec![first];
        while let Some(i) = todo.pop() {
            let (x, y) = (i % tw, i / tw);
            for ny in y.saturating_sub(1)..(y + 2).min(th) {
                for nx in x.saturating_sub(1)..(x + 2).min(tw) {
                    if let Some(t) = tiles[ny * tw + nx].take() {
                        all = [all[0].min(t[0]), all[1].min(t[1]), all[2].max(t[2]), all[3].max(t[3])];
                        todo.push(ny * tw + nx);
                    }
                }
            }
        }
        let [x0, y0, x1, y1] = all.map(|v| (v * CELL) as f32);
        out.push(Rect::new(x0, y0, x1 - x0 + CELL as f32, y1 - y0 + CELL as f32));
    }
    out.sort_by(|a, b| b.area().total_cmp(&a.area()));
    out
}

/// How far the same content stands lower, in points. None: it isn't just that.
fn shifted(old: &Photo, new: &Photo, area: &Rect, scale: f32) -> Option<f32> {
    let most = (60.0 * scale) as i32;
    let columns: Vec<usize> = (area.x as usize..area.right() as usize).step_by(7).collect();
    let lines = |p: &Photo| -> Vec<Vec<i32>> { (area.y as usize..area.bottom() as usize).map(|y| columns.iter().map(|&x| p.luma(x, y)).collect()).collect() };
    let (a, b) = (lines(old), lines(new));
    let n = b.len() as i32;
    // share of the points that differ when `new` is taken `d` lower
    let odd = |d: i32, step: usize| -> f32 {
        let (mut diff, mut of) = (0u32, 0u32);
        for y in (d.max(0)..n.min(n + d)).step_by(step) {
            for (p, q) in a[(y - d) as usize].iter().zip(&b[y as usize]) {
                diff += ((p - q).abs() > 24) as u32;
                of += 1;
            }
        }
        if of == 0 { 1.0 } else { diff as f32 / of as f32 }
    };
    let best = (-most..=most).filter(|d| *d != 0 && d.abs() < n / 2).min_by(|p, q| odd(*p, 5).total_cmp(&odd(*q, 5)))?;
    // bars that stay where they are leave a rest
    (odd(best, 1) < 0.35 * odd(0, 1)).then(|| (best as f32 / scale * 10.0).round() / 10.0)
}

/// The whole width at the height of the status bar's time, if both pictures show one in the same place.
fn clock(old: &[TextLine], new: &[TextLine], p: &Photo, scale: f32) -> Option<Rect> {
    let (a, b) = (time_line(old, scale)?, time_line(new, scale)?);
    if (a.center().1 - b.center().1).abs() > a.h.max(b.h) * 0.5 {
        return None;
    }
    let r = a.union(&b);
    let top = (r.y - r.h * 0.4).max(0.0);
    Some(Rect::new(0.0, top, p.w as f32, r.bottom() + r.h * 0.4 - top))
}

fn time_line(lines: &[TextLine], scale: f32) -> Option<Rect> {
    let l = lines.iter().filter(|l| l.text.split_whitespace().any(is_time)).min_by(|a, b| a.bounds.y.total_cmp(&b.bounds.y))?;
    let b = l.bounds;
    // status bars are at most 62 points high, and nothing stands above them
    let top = b.center().1 < 62.0 * scale && b.h < 26.0 * scale;
    (top && lines.iter().all(|o| o.bounds.bottom() > b.y)).then_some(b)
}

fn is_time(w: &str) -> bool {
    let w = w.trim_matches(|c: char| !c.is_numeric());
    let Some((h, m)) = w.split_once([':', '.', '\u{2236}', '\u{ff1a}', '\u{66b}']) else { return false };
    let n = |s: &str, most: u32, len: std::ops::RangeInclusive<usize>| {
        let d: Option<Vec<u32>> = s.chars().map(digit).collect();
        d.is_some_and(|d| len.contains(&d.len()) && d.iter().fold(0, |n, d| n * 10 + d) < most)
    };
    n(h, 24, 1..=2) && n(m, 60, 2..=2)
}

/// Also Arabic, Persian and Indian ones, which iOS uses for its clock.
fn digit(c: char) -> Option<u32> {
    c.to_digit(10).or_else(|| [0x660, 0x6f0, 0x966, 0x9e6].iter().find_map(|z| (c as u32).checked_sub(*z).filter(|d| *d < 10)))
}

fn others(old: &[(String, String)], new: &[(String, String)]) -> Vec<String> {
    let differs = |(k, v): &(String, String)| {
        let n = new.iter().find(|n| n.0 == *k).filter(|n| n.1 != *v && k != TIME)?;
        Some(format!("{k} was {v}, is {}", n.1))
    };
    old.iter().filter_map(differs).collect()
}

impl Outcome {
    pub fn holds(&self) -> bool {
        self.verdict == Verdict::Same
    }

    /// The first place that differs with a little around it, if it is small enough to show both sides of it.
    pub fn worth_seeing(&self) -> Option<Rect> {
        const MOST: f32 = 300_000.0;
        let Verdict::Differs { spots, lower: None, .. } = &self.verdict else { return None };
        spots.first().map(|s| s.at.grow(40.0)).filter(|r| r.area() <= MOST)
    }

    /// `shown`: from native pixels to those of the agent's picture.
    pub fn words(&self, shown: impl Fn(Rect) -> Region) -> String {
        let at = |r: &Rect| {
            let [x, y, w, h] = shown(*r);
            format!("[{x},{y},{w},{h}]")
        };
        let list = |v: &[Rect]| v.iter().map(at).collect::<Vec<_>>().join(", ");
        let mut s = match &self.verdict {
            Verdict::Same => "same".to_owned(),
            Verdict::Moving(v) => format!("not sure: it still moves at {}. Wait, or leave that out with `ignore`", list(v)),
            Verdict::Thin(v) => format!("not sure: only something thin differs, a text cursor or a narrow character, at {}", list(v)),
            Verdict::Differs { share, spots, places, lower } => {
                let share = if *share < 0.1 { "less than 0.1".into() } else { format!("{share:.1}") };
                let head = format!("differs: {share}% in {places} place{}", if *places == 1 { "" } else { "s" });
                let one = |p: &Spot| at(&p.at) + &if p.was == p.is { String::new() } else { format!(" \"{}\" -> \"{}\"", p.was, p.is) };
                match lower {
                    Some(d) => format!("{head}. The content stands {} pt {}", d.abs(), if *d > 0.0 { "lower" } else { "higher" }),
                    None => format!("{head}: {}", spots.iter().map(one).collect::<Vec<_>>().join(", ")),
                }
            }
        };
        if let Some(c) = &self.clock {
            s += &format!(". Left out: the line with the time {}", at(c));
        }
        if let Some(p) = &self.pointer {
            s += &format!(". Left out: our own pointer's place {}", at(p));
        }
        if !self.other.is_empty() {
            s += &format!(". Note: {}", self.other.join(", "));
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 1284;
    const H: usize = 2778;

    /// A page drawn in points of a phone at 3x.
    #[derive(Clone)]
    struct Page(Photo);

    impl Page {
        fn new() -> Page {
            let mut p = Page(Photo { w: W, h: H, px: vec![250; W * H * 3], facts: Vec::new() });
            p.number(30, 18, "0941", [0, 0, 0]);
            for i in 0..8 {
                p.rect(20, 120 + i * 60, 388, 1, [200, 200, 200]);
                p.number(30, 140 + i * 60, &format!("{}", 1200 + i * 37), [20, 20, 20]);
            }
            p.rect(350, 700, 40, 24, [52, 199, 89]);
            p
        }
        fn rect(&mut self, x: usize, y: usize, w: usize, h: usize, c: [u8; 3]) {
            for r in y * 3..(y + h) * 3 {
                self.0.px[(r * W + x * 3) * 3..(r * W + (x + w) * 3) * 3].chunks_exact_mut(3).for_each(|p| p.copy_from_slice(&c));
            }
        }
        /// Digits of 9 x 15 points.
        fn number(&mut self, x: usize, y: usize, s: &str, c: [u8; 3]) {
            const DIGITS: [u16; 10] = [0o75557, 0o26227, 0o71747, 0o71717, 0o55711, 0o74717, 0o74757, 0o71122, 0o75757, 0o75717];
            for (i, d) in s.bytes().enumerate() {
                for bit in (0..15).filter(|b| DIGITS[(d - b'0') as usize] >> (14 - b) & 1 == 1) {
                    self.rect(x + i * 11 + bit % 3 * 3, y + bit / 3 * 3, 3, 3, c);
                }
            }
        }
        /// The page `px` lower, under a status bar that stays.
        fn down(&self, px: usize) -> Page {
            let mut n = self.clone();
            let (top, by) = (54 * 3 * W * 3, px * W * 3);
            let end = self.0.px.len();
            n.0.px[top + by..].copy_from_slice(&self.0.px[top..end - by]);
            n
        }
    }

    /// As a video does it: a lossy coding, and a little noise.
    fn sent(p: &Page, seed: u32) -> Photo {
        use capture::{color::Rgb, jpeg::*};
        let j = encode(&p.0.px, W as u32, H as u32, W * 3, Rgb::Rgb, 85, Subsampling::S420).unwrap();
        let mut px = decode(&j, Rgb::Rgb).unwrap().0;
        let mut x = seed;
        px.iter_mut().for_each(|v| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *v = v.saturating_add_signed((x >> 24) as i8 / 24);
        });
        Photo { px, ..p.0.clone() }
    }

    fn line(t: &str, x: f32, y: f32) -> TextLine {
        TextLine { text: t.into(), bounds: Rect::new(x * 3.0, y * 3.0, 120.0, 45.0), confidence: 1.0, words: Vec::new() }
    }

    fn plain(r: Rect) -> Region {
        [r.x, r.y, r.w, r.h]
    }

    /// Both with the text they are given.
    fn with(a: &Page, la: &[TextLine], b: &Page, lb: &[TextLine], o: &Options) -> Outcome {
        let (now, later) = (sent(b, 5), sent(b, 9));
        compare(&sent(a, 1), la, &Now { photo: &now, later: &later, lines: lb }, o).unwrap()
    }

    fn run(a: &Page, b: &Page, o: &Options) -> Outcome {
        with(a, &[line("9:41", 30.0, 18.0)], b, &[line("9:42", 30.0, 18.0)], o)
    }

    fn check(a: &Page, b: &Page) -> Verdict {
        run(a, b, &Options::default()).verdict
    }

    #[test]
    fn noise_alone_is_the_same() {
        let p = Page::new();
        assert_eq!(check(&p, &p), Verdict::Same);
    }

    #[test]
    fn one_digit_a_colour_and_a_hairline_are_found() {
        let p = Page::new();
        let mut d = p.clone();
        d.rect(30, 140, 44, 15, [250, 250, 250]);
        d.number(30, 140, "1208", [20, 20, 20]);
        let v = with(&p, &[line("Total 1200", 30.0, 140.0)], &d, &[line("Total 1208", 30.0, 140.0)], &Options::default());
        let Verdict::Differs { spots, places: 1, share, lower: None } = &v.verdict else { panic!("{v:?}") };
        assert!(*share < 0.1 && spots[0].at.x > 180.0 && spots[0].at.bottom() < 480.0, "{v:?}");
        assert!(v.words(plain).ends_with("\"Total 1200\" -> \"Total 1208\""), "{}", v.words(plain));

        // red instead of a green that is just as bright
        let (mut c, mut e) = (p.clone(), p.clone());
        c.rect(100, 600, 8, 8, [0, 140, 0]);
        e.rect(100, 600, 8, 8, [255, 7, 7]);
        assert!(matches!(check(&c, &e), Verdict::Differs { places: 1, .. }));

        let mut h = p.clone();
        h.0.px[(1900 * W + 60) * 3..(1900 * W + 1100) * 3].fill(150);
        assert!(matches!(check(&p, &h), Verdict::Differs { places: 1, .. }), "a line of one pixel");
    }

    #[test]
    fn a_caret_or_a_narrow_letter_is_not_sure_but_a_dot_is_a_difference() {
        let p = Page::new();
        let mut d = p.clone();
        d.rect(200, 300, 2, 22, [0, 122, 255]);
        let v = run(&p, &d, &Options::default());
        assert!(matches!(v.verdict, Verdict::Thin(_)) && !v.holds(), "{v:?}");
        // but not when more than that differs
        d.rect(100, 600, 30, 30, [0, 0, 0]);
        assert!(matches!(check(&p, &d), Verdict::Differs { places: 2, .. }));
        let mut d = p.clone();
        d.rect(200, 300, 2, 2, [20, 20, 20]);
        assert!(matches!(check(&p, &d), Verdict::Differs { places: 1, .. }));
    }

    #[test]
    fn a_page_that_stands_lower_is_told_as_that() {
        let p = Page::new();
        let by = |a: &Page, b: &Page| match check(a, b) {
            Verdict::Differs { lower, .. } => lower,
            v => panic!("{v:?}"),
        };
        assert_eq!(by(&p, &p.down(36)), Some(12.0));
        assert!(by(&p.down(37), &p).is_some_and(|d| (d + 12.3).abs() < 0.11));
        by(&p, &p.down(1)); // one pixel is no noise
        let mut other = Page::new();
        other.rect(0, 100, 428, 700, [30, 30, 30]);
        assert_eq!(by(&p, &other), None);
    }

    #[test]
    fn the_line_with_the_time_is_left_out_only_if_both_have_it() {
        let p = Page::new();
        let mut d = p.clone();
        d.rect(30, 18, 60, 15, [250, 250, 250]);
        d.number(30, 18, "1258", [0, 0, 0]);
        let v = run(&p, &d, &Options::default());
        assert!(v.holds() && v.clock.is_some_and(|c| c.w == W as f32 && c.y > 0.0 && c.bottom() < 54.0 * 3.0), "{v:?}");
        assert!(v.words(plain).starts_with("same. Left out"));
        // unreadable in one of them
        let v = with(&p, &[line("9:41", 30.0, 18.0)], &d, &[], &Options::default());
        assert!(!v.holds() && v.clock.is_none());
        // a time in the page is no clock
        assert!(time_line(&[line("Title", 100.0, 10.0), line("9:41", 30.0, 30.0)], 3.0).is_none());
        assert!(time_line(&[line("9:41", 30.0, 90.0)], 3.0).is_none());
        for (t, yes) in [("9:41", true), ("21.07", true), ("\u{669}:\u{664}\u{661}", true), ("(9:41)", true), ("25:10", false), ("9:4", false), ("9:61", false), ("1.234", false), ("v2", false)] {
            assert_eq!(is_time(t), yes, "{t}");
        }
    }

    #[test]
    fn our_pointer_at_the_edge_is_no_difference_but_is_told() {
        let p = Page::new();
        let mut d = p.clone();
        d.rect(412, 470, 16, 18, [120, 120, 124]);
        let o = || Options { pointer: Some(Rect::new(1230.0, 1380.0, 54.0, 160.0)), ..Options::default() };
        let v = run(&p, &d, &o());
        assert!(v.holds() && v.words(plain).contains("our own pointer"), "{v:?}");
        assert!(run(&p, &p, &o()).pointer.is_none());
        assert!(!run(&p, &d, &Options::default()).holds());
    }

    #[test]
    fn what_moves_is_not_sure_and_can_be_ignored() {
        let p = Page::new();
        let mut q = p.clone();
        q.rect(100, 500, 60, 60, [90, 20, 20]);
        let (now, later, old) = (sent(&p, 5), sent(&q, 9), sent(&p, 1));
        let v = |o: Options| compare(&old, &[], &Now { photo: &now, later: &later, lines: &[] }, &o).unwrap();
        let m = v(Options::default());
        assert!(matches!(&m.verdict, Verdict::Moving(m) if m.len() == 1 && m[0].x == 300.0), "{m:?}");
        assert!(v(Options { ignore: vec![Rect::new(290.0, 1490.0, 200.0, 200.0)], ..Options::default() }).holds());
        assert!(v(Options { region: Some(Rect::new(0.0, 0.0, 1284.0, 1400.0)), ..Options::default() }).holds());
    }

    #[test]
    fn most_allows_a_share_and_other_sizes_are_refused() {
        let p = Page::new();
        let mut d = p.clone();
        d.rect(100, 600, 30, 30, [0, 0, 0]);
        assert!(run(&p, &d, &Options { most: 1.0, ..Options::default() }).holds());
        assert!(!run(&p, &d, &Options { most: 0.1, ..Options::default() }).holds());
        let blank = |w: usize, h: usize| Photo { w, h, px: vec![0; w * h * 3], facts: Vec::new() };
        let n = Now { photo: &p.0, later: &p.0, lines: &[] };
        assert!(compare(&blank(750, 1334), &[], &n, &Options::default()).unwrap_err().detail.contains("another screen"));
        assert!(compare(&blank(H, W), &[], &n, &Options::default()).unwrap_err().detail.contains("other way"));
        let turning = Now { photo: &p.0, later: &blank(H, W), lines: &[] };
        assert!(matches!(compare(&p.0, &[], &turning, &Options::default()).unwrap().verdict, Verdict::Moving(_)));
        let o = Options { region: Some(Rect::new(9000.0, 0.0, 5.0, 5.0)), ..Options::default() };
        assert!(compare(&p.0, &[], &n, &o).is_err());
    }

    #[test]
    fn a_file_brings_back_every_pixel_and_where_it_was_made() {
        let fact = |k: &str, v: &str| (k.to_owned(), v.to_owned());
        let old = Photo { facts: vec![fact("iOS", "26.3"), fact("Language", "日本語"), fact(TIME, "a")], ..Page::new().0 };
        let b = old.png().unwrap();
        let back = Photo::from_png(&b).unwrap();
        assert!(back == old);
        let [y, u, v] = back.planes();
        let p = Planes { y: &y, u: &u, v: &v, stride_y: W, stride_u: W / 2, stride_v: W / 2, width: W as u32, height: H as u32 };
        let again = Photo::of(&p).unwrap();
        assert!(again.px.iter().zip(&back.px).filter(|(a, b)| a.abs_diff(**b) > 6).count() < back.px.len() / 200, "only where colours meet");
        let new = Photo { facts: vec![fact("iOS", "26.4.2"), fact("Language", "日本語"), fact(TIME, "b")], ..old.clone() };
        let v = compare(&back, &[], &Now { photo: &new, later: &new, lines: &[] }, &Options::default()).unwrap();
        assert_eq!((v.verdict, v.other), (Verdict::Same, vec!["iOS was 26.3, is 26.4.2".to_owned()]));
        // cut off, damaged, or not ours
        let mut x = 7u32;
        for i in 0..200 {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let mut c = b.clone();
            if i % 2 == 0 { c.truncate(x as usize % c.len()) } else { c[x as usize % 900] ^= 1 << (x >> 29) }
            let _ = Photo::from_png(&c);
        }
        assert!(Photo::from_png(&b[..b.len() / 2]).is_err());
        let mut other = Vec::new();
        let mut e = png::Encoder::new(&mut other, 64, 64);
        e.set_color(png::ColorType::Rgb);
        e.write_header().unwrap().write_image_data(&[0; 64 * 64 * 3]).unwrap();
        assert!(Photo::from_png(&other).is_err_and(|e| e.detail.contains("save_to")));
        assert!(Photo::from_png(b"GIF89a").is_err());
    }

    #[test]
    fn both_sides_of_a_difference_fit_in_one_picture() {
        let p = Page::new().0;
        let e = p.beside(&p, Rect::new(1200.0, 2700.0, 300.0, 300.0)).unwrap();
        assert_eq!((e.width, e.height), (84 * 2 + 8, 78));
        assert!(p.beside(&p, Rect::new(5000.0, 0.0, 9.0, 9.0)).is_err());
    }
}
