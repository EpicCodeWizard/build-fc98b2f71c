//! Screens for tests, drawn in points and in colour. Everything is given as on a left-to-right phone and mirrored
//! when the page is right-to-left. What is written comes back as the text reader would give it.

use std::sync::OnceLock;

use ab_glyph::{point, Font, FontVec, PxScale, ScaleFont};

use crate::{Planes, Rect, TextLine, Word};

pub type Rgb = [u8; 3];
pub const GREEN: Rgb = [52, 199, 89];
pub const BLUE: Rgb = [0, 122, 255];
pub const RED: Rgb = [255, 59, 48];
pub const WHITE: Rgb = [255, 255, 255];
pub const BLACK: Rgb = [0, 0, 0];

/// Width and height in points, pixels per point.
pub const SMALL: (f32, f32, f32) = (375.0, 667.0, 2.0);
/// The upper part of taller ones: only the width and the scale tell a reader what it looks at.
pub const TALL: (f32, f32, f32) = (393.0, 580.0, 3.0);
pub const PLUS: (f32, f32, f32) = (440.0, 580.0, 3.0);
pub const WIDE: (f32, f32, f32) = (667.0, 375.0, 2.0);

#[derive(Clone, Copy, Debug)]
pub struct Style {
    pub phone: (f32, f32, f32),
    pub dark: bool,
    pub contrast: bool,
    pub right: bool,
    /// The size of body text. 17 is the default, 53 the largest.
    pub body: f32,
}

pub const PLAIN: Style = Style { phone: TALL, dark: false, contrast: false, right: false, body: 17.0 };

impl Style {
    /// A strip of the same phone, just high enough to tell its scale.
    pub fn low(self) -> Style {
        let (w, _, k) = self.phone;
        Style { phone: (w, if k > 2.5 { 336.0 } else { 300.0 }, k), ..self }
    }
}

/// Drawing takes most of the time, so without VISION_ALL=1 only every third case is looked at.
fn thin<T>(v: Vec<T>) -> Vec<T> {
    let all = std::env::var_os("VISION_ALL").is_some();
    // not always the same one of three that belong together
    v.into_iter().enumerate().filter(|(i, _)| all || i % 3 == i / 3 % 3).map(|x| x.1).collect()
}

/// Light and dark, both directions, normal and high contrast, on every phone.
pub fn styles() -> Vec<Style> {
    let mut v = Vec::new();
    let style = |phone, i: u8| Style { phone, dark: i & 1 > 0, right: i & 2 > 0, contrast: i & 4 > 0, body: 17.0 };
    for phone in [SMALL, TALL, WIDE] {
        v.extend((0..8).map(|i| style(phone, i)));
    }
    v.extend([0, 3].map(|i| style(PLUS, i)));
    let step = if std::env::var_os("VISION_ALL").is_some() { 1 } else { 3 };
    v.into_iter().step_by(step).collect()
}

#[derive(Clone, Copy)]
pub enum At {
    Start,
    Mid,
    End,
}

pub struct Ui {
    pub s: Style,
    pub w: f32,
    pub h: f32,
    pub k: f32,
    pw: usize,
    ph: usize,
    px: Vec<Rgb>,
    y: Vec<u8>,
    u: Vec<u8>,
    v: Vec<u8>,
    pub lines: Vec<TextLine>,
}

fn font() -> &'static FontVec {
    static F: OnceLock<FontVec> = OnceLock::new();
    F.get_or_init(|| FontVec::try_from_vec(std::fs::read("C:/Windows/Fonts/segoeui.ttf").expect("Windows' own font")).expect("a font"))
}

/// What Windows itself reads on it, instead of what was drawn. None on a PC without its text reader.
pub fn read(ui: &Ui) -> Option<Vec<TextLine>> {
    use crate::Ocr;
    static O: OnceLock<Option<crate::WindowsOcr>> = OnceLock::new();
    Some(O.get_or_init(|| crate::WindowsOcr::new(&["en-US"]).ok()).as_ref()?.read(&ui.planes(), None))
}

/// The left-to-right ones, light and dark, that English is read on.
pub fn english() -> Vec<Style> {
    styles().into_iter().filter(|s| !s.right).collect()
}

/// Runs `f` for every case and tells which ones failed.
pub fn each<T: std::fmt::Debug>(cases: impl IntoIterator<Item = T>, mut f: impl FnMut(&T)) {
    let (mut n, mut bad) = (0, Vec::new());
    let cases: Vec<T> = cases.into_iter().collect();
    for c in if cases.len() > 30 { thin(cases) } else { cases } {
        n += 1;
        if let Err(e) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&c))) {
            let why = e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
            bad.push(format!("{c:?}: {why}"));
        }
    }
    assert!(bad.is_empty(), "CASES {} of {n}:\n{}", bad.len(), bad.join("\n"));
}

pub fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    std::array::from_fn(|i| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t).round() as u8)
}

impl Ui {
    pub fn new(s: Style) -> Ui {
        let (w, h, k) = s.phone;
        let (pw, ph) = ((w * k) as usize, (h * k) as usize);
        let mut ui = Ui { s, w, h, k, pw, ph, px: Vec::new(), y: Vec::new(), u: Vec::new(), v: Vec::new(), lines: Vec::new() };
        ui.px = vec![ui.page(); pw * ph];
        ui
    }
    pub fn page(&self) -> Rgb {
        if self.s.dark { BLACK } else { [242, 242, 247] }
    }
    pub fn card(&self) -> Rgb {
        if self.s.dark { [28, 28, 30] } else { WHITE }
    }
    pub fn ink(&self) -> Rgb {
        if self.s.dark { WHITE } else { BLACK }
    }
    pub fn grey(&self) -> Rgb {
        match (self.s.dark, self.s.contrast) {
            (false, false) => [138, 138, 142],
            (false, true) => [108, 108, 112],
            (true, false) => [152, 152, 159],
            (true, true) => [174, 174, 178],
        }
    }
    /// What an empty field asks for.
    pub fn faint(&self) -> Rgb {
        mix(self.card(), self.grey(), 0.55)
    }
    pub fn rule(&self) -> Rgb {
        match (self.s.dark, self.s.contrast) {
            (false, false) => [198, 198, 200],
            (false, true) => [150, 150, 154],
            (true, false) => [56, 56, 58],
            (true, true) => [110, 110, 114],
        }
    }

    /// Where this really is, in points.
    pub fn flip(&self, r: Rect) -> Rect {
        if self.s.right { Rect::new(self.w - r.right(), r.y, r.w, r.h) } else { r }
    }
    /// The same in native pixels.
    pub fn real(&self, x: f32, y: f32, w: f32, h: f32) -> Rect {
        self.flip(Rect::new(x, y, w, h)).scaled(self.k)
    }

    fn dot(&mut self, x: i32, y: i32, c: Rgb, a: f32) {
        if x >= 0 && y >= 0 && (x as usize) < self.pw && (y as usize) < self.ph && a > 0.0 {
            let p = &mut self.px[y as usize * self.pw + x as usize];
            *p = mix(*p, c, a.min(1.0));
        }
    }

    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, c: Rgb) {
        self.glass(x, y, w, h, radius, c, 1.0);
    }
    #[allow(clippy::too_many_arguments)]
    pub fn glass(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, c: Rgb, alpha: f32) {
        let r = self.real(x, y, w, h);
        let radius = (radius * self.k).min(r.w / 2.0).min(r.h / 2.0);
        let ((cx, cy), (hw, hh)) = (r.center(), (r.w / 2.0 - radius, r.h / 2.0 - radius));
        for py in r.y.floor() as i32..=r.bottom() as i32 {
            for px in r.x.floor() as i32..=r.right() as i32 {
                let (dx, dy) = ((px as f32 + 0.5 - cx).abs() - hw, (py as f32 + 0.5 - cy).abs() - hh);
                let out = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius;
                self.dot(px, py, c, (0.5 - out).clamp(0.0, 1.0) * alpha);
            }
        }
    }
    /// AssistiveTouch's floating button around a middle, which is not turned round with a mirrored page.
    pub fn floats(&mut self, x: f32, y: f32) {
        let x = if self.s.right { self.w - x } else { x };
        self.glass(x - 27.0, y - 27.0, 54.0, 54.0, 14.0, [60, 60, 66], 0.75);
        for (r, a) in [(20.0, 0.12), (16.5, 0.25), (13.0, 0.85)] {
            self.glass(x - r, y - r, 2.0 * r, 2.0 * r, r, [230, 230, 230], a);
        }
    }
    /// A soft dark halo, as under a knob.
    pub fn shadow(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32) {
        for i in 0..6 {
            let d = i as f32 * 0.7;
            self.glass(x - d, y - d + 1.0, w + 2.0 * d, h + 2.0 * d, radius + d, BLACK, 0.025);
        }
    }
    pub fn frame(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, line: f32, c: Rgb, inside: Rgb) {
        self.rect(x, y, w, h, radius, c);
        self.rect(x + line, y + line, w - 2.0 * line, h - 2.0 * line, (radius - line).max(0.0), inside);
    }
    /// A straight stroke with round ends.
    pub fn stroke(&mut self, a: (f32, f32), b: (f32, f32), wide: f32, c: Rgb) {
        let f = |p: (f32, f32)| (if self.s.right { self.w - p.0 } else { p.0 } * self.k, p.1 * self.k);
        let ((ax, ay), (bx, by), r) = (f(a), f(b), wide * self.k / 2.0);
        for py in (ay.min(by) - r) as i32 - 1..=(ay.max(by) + r) as i32 + 1 {
            for px in (ax.min(bx) - r) as i32 - 1..=(ax.max(bx) + r) as i32 + 1 {
                let (x, y) = (px as f32 + 0.5, py as f32 + 0.5);
                let l = (bx - ax).powi(2) + (by - ay).powi(2);
                let t = (((x - ax) * (bx - ax) + (y - ay) * (by - ay)) / l.max(1e-6)).clamp(0.0, 1.0);
                let d = (x - ax - t * (bx - ax)).hypot(y - ay - t * (by - ay));
                self.dot(px, py, c, (r - d + 0.5).clamp(0.0, 1.0));
            }
        }
    }

    /// `y` is the middle of the text, `x` its start, middle or end. It is remembered as read.
    pub fn text(&mut self, s: &str, x: f32, y: f32, size: f32, c: Rgb, at: At) -> Rect {
        self.write(s, x, y, size, 1.0, c, at, true)
    }
    /// Written, but the reader misses it.
    pub fn unread(&mut self, s: &str, x: f32, y: f32, size: f32, c: Rgb, at: At) -> Rect {
        self.write(s, x, y, size, 1.0, c, at, false)
    }
    /// `flat` squeezes its height, as on the rim of a wheel.
    #[allow(clippy::too_many_arguments)]
    pub fn write(&mut self, s: &str, x: f32, y: f32, size: f32, flat: f32, c: Rgb, at: At, read: bool) -> Rect {
        let f = font();
        let em = size * self.k * f.height_unscaled() / f.units_per_em().unwrap_or(2048.0);
        let scale = PxScale { x: em, y: em * flat };
        let sf = f.as_scaled(scale);
        let wide = |s: &str| s.chars().map(|c| sf.h_advance(f.glyph_id(c))).sum::<f32>();
        let whole = wide(s);
        let x = if self.s.right { self.w - x } else { x } * self.k;
        let from = match (at, self.s.right) {
            (At::Mid, _) => x - whole / 2.0,
            (At::Start, false) | (At::End, true) => x,
            _ => x - whole,
        };
        let base = y * self.k + size * self.k * 0.35 * flat;
        // right-to-left words stand from the right
        let right = crate::right_to_left([s]) == Some(true);
        let mut words = Vec::new();
        let mut pen = if right { from + whole } else { from };
        for w in s.split(' ') {
            let n = wide(w);
            let start = if right { pen - n } else { pen };
            let (mut at, mut b) = (start, Rect::default());
            for ch in w.chars() {
                let id = f.glyph_id(ch);
                if let Some(o) = f.outline_glyph(id.with_scale_and_position(scale, point(at, base))) {
                    let r = o.px_bounds();
                    b = b.union(&Rect::new(r.min.x, r.min.y, r.width(), r.height()));
                    let mut dots = Vec::new();
                    o.draw(|gx, gy, a| dots.push((r.min.x as i32 + gx as i32, r.min.y as i32 + gy as i32, a)));
                    dots.into_iter().for_each(|(x, y, a)| self.dot(x, y, c, a));
                }
                at += sf.h_advance(id);
            }
            words.push(Word { text: w.into(), bounds: b });
            pen = if right { start - wide(" ") } else { pen + n + wide(" ") };
        }
        let bounds = words.iter().fold(Rect::default(), |u, w| u.union(&w.bounds));
        if read {
            self.lines.push(TextLine { text: s.into(), bounds, confidence: 0.9, words });
        }
        bounds
    }

    /// What was written here can't be read any more, as something lies on it.
    pub fn cover(&mut self, r: Rect) {
        self.lines.retain(|l| !r.contains(l.bounds.center()));
    }
    /// Everything so far a bit darker, as behind a question.
    pub fn dim(&mut self, by: f32) {
        self.px.iter_mut().for_each(|c| *c = mix(*c, BLACK, by));
    }

    /// Call after drawing, before looking.
    pub fn done(&mut self) -> &Ui {
        let (cw, ch) = (self.pw.div_ceil(2), self.ph.div_ceil(2));
        self.y = self.px.iter().map(|c| (0.299 * c[0] as f32 + 0.587 * c[1] as f32 + 0.114 * c[2] as f32).round() as u8).collect();
        let (mut u, mut v) = (vec![0; cw * ch], vec![0; cw * ch]);
        for y in 0..ch {
            for x in 0..cw {
                let mut s = [0.0f32; 3];
                for (a, b) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let c = self.px[(2 * y + b).min(self.ph - 1) * self.pw + (2 * x + a).min(self.pw - 1)];
                    (0..3).for_each(|i| s[i] += c[i] as f32 / 4.0);
                }
                u[y * cw + x] = (128.0 - 0.1687 * s[0] - 0.3313 * s[1] + 0.5 * s[2]).round().clamp(0.0, 255.0) as u8;
                v[y * cw + x] = (128.0 + 0.5 * s[0] - 0.4187 * s[1] - 0.0813 * s[2]).round().clamp(0.0, 255.0) as u8;
            }
        }
        (self.u, self.v) = (u, v);
        self
    }
    pub fn planes(&self) -> Planes<'_> {
        assert!(!self.y.is_empty(), "call done() first");
        let c = self.pw.div_ceil(2);
        Planes { y: &self.y, u: &self.u, v: &self.v, stride_y: self.pw, stride_u: c, stride_v: c, width: self.pw as u32, height: self.ph as u32 }
    }

    /// A card of rows 44 points high or more, from the top `y`. Returns the middle of each row.
    pub fn rows(&mut self, y: f32, n: usize) -> Vec<f32> {
        let (w, high, card, rule) = (self.w, self.row(), self.card(), self.rule());
        self.rect(16.0, y, w - 32.0, high * n as f32, 10.0, card);
        for i in 1..n {
            self.rect(32.0, y + high * i as f32, w - 48.0, 0.34, 0.0, rule);
        }
        (0..n).map(|i| y + high * (i as f32 + 0.5)).collect()
    }
    pub fn row(&self) -> f32 {
        (self.s.body * 1.3 + 22.0).max(44.0)
    }
    pub fn clock(&mut self) {
        let ink = self.ink();
        let y = if self.s.phone == SMALL { 10.0 } else { 28.0 };
        // the status bar isn't mirrored for the clock's digits, but its place is
        self.text("9:41", 42.0, y, if self.s.phone == SMALL { 12.0 } else { 16.0 }, ink, At::Start);
    }
}
