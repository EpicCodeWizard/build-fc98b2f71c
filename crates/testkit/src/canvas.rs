//! Draws a list of shapes to I420. Coordinates are points; the canvas scales them to pixels.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use fontdue::{Font, FontSettings, Metrics};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }

    pub fn has(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    pub fn meets(&self, o: &Rect) -> bool {
        self.x < o.x + o.w && o.x < self.x + self.w && self.y < o.y + o.h && o.y < self.y + self.h
    }

    pub fn within(&self, o: &Rect) -> bool {
        self.x >= o.x && self.y >= o.y && self.x + self.w <= o.x + o.w && self.y + self.h <= o.y + o.h
    }

    pub fn centre(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    /// Full-range BT.601, what a JPEG holds.
    fn yuv(self) -> [f32; 3] {
        let (r, g, b) = (self.0 as f32, self.1 as f32, self.2 as f32);
        [
            0.299 * r + 0.587 * g + 0.114 * b,
            128.0 - 0.168_736 * r - 0.331_264 * g + 0.5 * b,
            128.0 + 0.5 * r - 0.418_688 * g - 0.081_312 * b,
        ]
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// `a` is the opacity.
    Fill { r: Rect, radius: f32, c: Rgb, a: f32 },
    /// `y` is the baseline.
    Text { x: f32, y: f32, size: f32, c: Rgb, bold: bool, s: String },
    /// Eight dots, one brighter.
    Spinner { x: f32, y: f32, phase: u8 },
}

type Glyph = (Metrics, Vec<u8>);

struct Fonts {
    faces: [Font; 2],
    glyphs: Mutex<HashMap<(char, u32, bool), Glyph>>,
}

fn fonts() -> &'static Fonts {
    static F: OnceLock<Fonts> = OnceLock::new();
    F.get_or_init(|| {
        let dir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
        let load = |n: &str| {
            let b = std::fs::read(format!(r"{dir}\Fonts\{n}")).expect("a Windows font");
            Font::from_bytes(b, FontSettings::default()).expect("a readable font")
        };
        Fonts { faces: [load("segoeui.ttf"), load("segoeuib.ttf")], glyphs: Mutex::default() }
    })
}

/// Width of a line of text in points.
pub fn text_width(s: &str, size: f32, bold: bool) -> f32 {
    let f = &fonts().faces[bold as usize];
    s.chars().map(|c| f.metrics(c, size).advance_width).sum()
}

#[derive(Clone)]
pub struct Image {
    pub y: Vec<u8>,
    pub u: Vec<u8>,
    pub v: Vec<u8>,
    pub w: usize,
    pub h: usize,
    pub thumb: Vec<u8>,
}

impl Image {
    /// As the phone sends it when the app is turned: a place `(x, y)` of a wide page of `w` x `h` comes to `(h - 1 - y, x)` with
    /// its top on the right, and to `(y, w - 1 - x)` with its top on the left. Written out here once more, so that a mistake in the
    /// product's own turning shows.
    pub fn sent_upright(&self, quarter: u8) -> Image {
        let lay = |from: &[u8], w: usize, h: usize| {
            let mut to = vec![0; w * h];
            for (y, row) in from.chunks_exact(w).enumerate().take(h) {
                for (x, v) in row.iter().enumerate() {
                    let (a, b) = if quarter == 3 { (h - 1 - y, x) } else { (y, w - 1 - x) };
                    to[b * h + a] = *v;
                }
            }
            to
        };
        let (w, h) = (self.w, self.h);
        Image { y: lay(&self.y, w, h), u: lay(&self.u, w / 2, h / 2), v: lay(&self.v, w / 2, h / 2), w: h, h: w, thumb: lay(&self.thumb, w / 8, h / 8) }
    }
}

pub struct Canvas {
    pub img: Image,
    scale: f32,
    /// Only this part is drawn, in pixels: x and y from and to, whole blocks of 8.
    clip: [usize; 4],
}

impl Op {
    /// Where it can leave a mark, in points.
    fn bounds(&self) -> Rect {
        match self {
            Op::Fill { r, .. } => *r,
            Op::Text { x, y, size, bold, s, .. } => Rect::new(x - size, y - size * 1.3, text_width(s, *size, *bold) + size * 2.0, size * 2.0),
            Op::Spinner { x, y, .. } => Rect::new(x - 14.0, y - 14.0, 28.0, 28.0),
        }
    }
}

fn mix(d: &mut u8, s: f32, a: f32) {
    *d = (*d as f32 + (s - *d as f32) * a + 0.5) as u8;
}

impl Canvas {
    /// `w` and `h` in pixels, both even.
    pub fn new(w: usize, h: usize, scale: f32) -> Canvas {
        let c = w / 2 * (h / 2);
        let thumb = vec![0; w / 8 * (h / 8)];
        Canvas { img: Image { y: vec![0; w * h], u: vec![128; c], v: vec![128; c], w, h, thumb }, scale, clip: [0, w, 0, h] }
    }

    /// Starts from the last picture, and draws only where `new` differs from the `old` shapes. A spinner or a pointer
    /// then costs little, even in an unoptimised build.
    pub fn after(last: &Image, scale: f32, old: &[Op], new: &[Op]) -> Canvas {
        let same = old.iter().zip(new).take_while(|(a, b)| a == b).count();
        let tail = old[same..].iter().rev().zip(new[same..].iter().rev()).take_while(|(a, b)| a == b).count();
        let odd = old[same..old.len() - tail].iter().chain(&new[same..new.len() - tail]).map(Op::bounds);
        let (mut x0, mut x1, mut y0, mut y1) = (f32::MAX, 0.0f32, f32::MAX, 0.0f32);
        for r in odd {
            (x0, x1, y0, y1) = (x0.min(r.x), x1.max(r.x + r.w), y0.min(r.y), y1.max(r.y + r.h));
        }
        let from = |v: f32| (v * scale - 2.0).max(0.0) as usize / 8 * 8;
        let to = |v: f32, most: usize| (((v * scale + 2.0).max(0.0) as usize).div_ceil(8) * 8).min(most);
        Canvas { img: last.clone(), scale, clip: [from(x0), to(x1, last.w), from(y0), to(y1, last.h)] }
    }

    pub fn draw(mut self, ops: &[Op]) -> Image {
        for op in ops {
            match op {
                Op::Fill { r, radius, c, a } => self.fill(r, *radius, *c, *a),
                Op::Text { x, y, size, c, bold, s } => self.text(*x, *y, *size, *c, *bold, s),
                Op::Spinner { x, y, phase } => {
                    for i in 0..8u8 {
                        let t = i as f32 * std::f32::consts::FRAC_PI_4;
                        let grey = if i == *phase % 8 { 90 } else { 190 };
                        let (dx, dy) = (t.cos() * 9.0, t.sin() * 9.0);
                        self.fill(&Rect::new(x + dx - 2.0, y + dy - 2.0, 4.0, 4.0), 2.0, Rgb(grey, grey, grey), 1.0);
                    }
                }
            }
        }
        self.shrink();
        self.img
    }

    fn fill(&mut self, r: &Rect, radius: f32, c: Rgb, a: f32) {
        let s = self.scale;
        let [cy, cu, cv] = c.yuv();
        let (w, h) = (self.img.w, self.img.h);
        let px = |v: f32, most: usize| (v * s).round().clamp(0.0, most as f32) as usize;
        let [cx0, cx1, cy0, cy1] = self.clip;
        let (x0, x1, y0, y1) = (px(r.x, w), px(r.x + r.w, w), px(r.y, h).max(cy0), px(r.y + r.h, h).min(cy1));
        let rad = radius * s;
        for y in y0..y1 {
            // how far this row is into a rounded corner decides how much it is cut on each side
            let into = (rad - (y as f32 + 0.5 - r.y * s)).max(y as f32 + 0.5 - ((r.y + r.h) * s - rad)).max(0.0);
            let cut = if rad > 0.0 { (rad - (rad * rad - into * into).max(0.0).sqrt()) as usize } else { 0 };
            let (a0, a1) = ((x0 + cut).max(cx0), x1.saturating_sub(cut).min(cx1));
            if a0 >= a1 {
                continue;
            }
            let row = &mut self.img.y[y * w + a0..y * w + a1];
            if a >= 1.0 {
                row.fill((cy + 0.5) as u8);
            } else {
                row.iter_mut().for_each(|d| mix(d, cy, a));
            }
            if y % 2 == 0 {
                let (c0, c1) = (y / 2 * (w / 2) + a0 / 2, y / 2 * (w / 2) + a1 / 2);
                for (plane, v) in [(&mut self.img.u, cu), (&mut self.img.v, cv)] {
                    if a >= 1.0 {
                        plane[c0..c1].fill((v + 0.5) as u8);
                    } else {
                        plane[c0..c1].iter_mut().for_each(|d| mix(d, v, a));
                    }
                }
            }
        }
    }

    fn text(&mut self, x: f32, y: f32, size: f32, c: Rgb, bold: bool, s: &str) {
        let (f, px) = (fonts(), size * self.scale);
        let [cy, cu, cv] = c.yuv();
        let w = self.img.w as i32;
        let [cx0, cx1, cy0, cy1] = self.clip.map(|v| v as i32);
        let mut pen = x * self.scale;
        let base = (y * self.scale).round() as i32;
        let mut glyphs = f.glyphs.lock().unwrap();
        for ch in s.chars() {
            let (m, bits) = glyphs.entry((ch, (px * 4.0) as u32, bold)).or_insert_with(|| f.faces[bold as usize].rasterize(ch, px));
            let (gx, gy) = (pen.round() as i32 + m.xmin, base - m.height as i32 - m.ymin);
            pen += m.advance_width;
            if gx >= cx1 || gx + (m.width as i32) < cx0 {
                continue;
            }
            for (j, row) in bits.chunks_exact(m.width.max(1)).enumerate() {
                let yy = gy + j as i32;
                if !(cy0..cy1).contains(&yy) {
                    continue;
                }
                for (i, &k) in row.iter().enumerate() {
                    let xx = gx + i as i32;
                    if k == 0 || !(cx0..cx1).contains(&xx) {
                        continue;
                    }
                    let a = k as f32 / 255.0;
                    mix(&mut self.img.y[(yy * w + xx) as usize], cy, a);
                    if yy % 2 == 0 && xx % 2 == 0 {
                        let at = (yy / 2 * (w / 2) + xx / 2) as usize;
                        mix(&mut self.img.u[at], cu, a);
                        mix(&mut self.img.v[at], cv, a);
                    }
                }
            }
        }
    }

    /// Averages of whole 8 x 8 blocks.
    fn shrink(&mut self) {
        let (w, tw) = (self.img.w, self.img.w / 8);
        let [x0, x1, y0, y1] = self.clip;
        let cols = x0 / 8..(x1 / 8).min(tw);
        let mut sums = vec![0u32; tw];
        for ty in y0 / 8..(y1 / 8).min(self.img.h / 8) {
            sums.fill(0);
            for y in ty * 8..ty * 8 + 8 {
                for tx in cols.clone() {
                    let at = y * w + tx * 8;
                    // whole words add up quicker than bytes in an unoptimised build
                    let v = self.img.y[at..at + 8].try_into().map_or(0, u64::from_le_bytes);
                    let pairs = (v & 0x00ff_00ff_00ff_00ff) + (v >> 8 & 0x00ff_00ff_00ff_00ff);
                    sums[tx] += (pairs.wrapping_mul(0x0001_0001_0001_0001) >> 48) as u32;
                }
            }
            for tx in cols.clone() {
                self.img.thumb[ty * tw + tx] = (sums[tx] / 64) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawing_what_changed_gives_the_same_picture() {
        let c = |v| Rgb(v, 200, 90);
        let fill = |x, y, a| Op::Fill { r: Rect::new(x, y, 60.0, 30.0), radius: 9.0, c: c(40), a };
        let text = |s: &str| Op::Text { x: 12.0, y: 70.0, size: 17.0, c: c(0), bold: false, s: s.into() };
        let base = Op::Fill { r: Rect::new(0.0, 0.0, 200.0, 300.0), radius: 0.0, c: c(240), a: 1.0 };
        let steps = [
            vec![base.clone(), fill(10.0, 10.0, 1.0), text("Hello")],
            vec![base.clone(), fill(10.0, 10.0, 1.0), text("Help you"), fill(100.0, 200.0, 0.5)],
            vec![base.clone(), text("Help you"), fill(103.0, 207.0, 0.5), Op::Spinner { x: 100.0, y: 100.0, phase: 3 }],
            vec![base.clone(), text("Help you"), fill(103.0, 207.0, 0.5), Op::Spinner { x: 100.0, y: 100.0, phase: 4 }],
        ];
        let (w, h) = (400, 600);
        let mut last = Canvas::new(w, h, 2.0).draw(&steps[0]);
        for v in steps.windows(2) {
            let part = Canvas::after(&last, 2.0, &v[0], &v[1]).draw(&v[1]);
            let whole = Canvas::new(w, h, 2.0).draw(&v[1]);
            assert!(part.y == whole.y && part.u == whole.u && part.v == whole.v && part.thumb == whole.thumb);
            last = part;
        }
    }
}
