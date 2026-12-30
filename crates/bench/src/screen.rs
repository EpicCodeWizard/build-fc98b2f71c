//! A made-up Settings-like screen. The bench keeps its own, so that a change to another crate's
//! test pictures never looks like a change in speed.

use std::sync::Arc;
use std::time::Instant;

use ab_glyph::{Font, FontVec, PxScale, ScaleFont, point};
use phone::{Frame, Picture, Planes};
use vision::Rect;

#[derive(Clone)]
pub struct Screen {
    id: u64,
    pub w: usize,
    pub h: usize,
    pub y: Vec<u8>,
    u: Vec<u8>,
    v: Vec<u8>,
    thumb: Vec<u8>,
    pub rows: Vec<(String, Rect)>,
    pub icons: Vec<Rect>,
}

impl Picture for Screen {
    fn id(&self) -> u64 {
        self.id
    }
    fn at(&self) -> Instant {
        Instant::now()
    }
    fn planes(&self) -> Planes<'_> {
        let c = self.w.div_ceil(2);
        Planes { y: &self.y, u: &self.u, v: &self.v, stride_y: self.w, stride_u: c, stride_v: c, width: self.w as u32, height: self.h as u32 }
    }
    fn thumb(&self) -> (&[u8], usize, usize) {
        (&self.thumb, self.w / 8, self.h / 8)
    }
}

const NAMES: [&str; 24] = [
    "Airplane Mode", "Battery", "Cellular", "Control Center", "Display & Brightness", "Emergency", "Focus", "General", "Home Screen", "Keyboard",
    "Language & Region", "Maps", "Notifications", "Passwords", "Personal Hotspot", "Privacy", "Reminders", "Screen Time", "Shortcuts", "Sounds & Haptics",
    "Storage", "Translate", "Wallpaper", "Weather",
];
const PAGE: u8 = 242;
const CARD: [u8; 3] = [255, 128, 128];

pub fn font() -> Option<FontVec> {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    ["segoeui.ttf", "arial.ttf"].iter().find_map(|f| FontVec::try_from_vec(std::fs::read(format!(r"{root}\Fonts\{f}")).ok()?).ok())
}

impl Screen {
    /// `turn` picks another set of rows. The size of a point follows from the picture's.
    pub fn new(id: u64, w: usize, h: usize, turn: usize, font: Option<&FontVec>) -> Screen {
        let k = vision::point_scale(w as u32, h as u32);
        let c = w.div_ceil(2) * h.div_ceil(2);
        let mut s = Screen { id, w, h, y: vec![PAGE; w * h], u: vec![128; c], v: vec![128; c], thumb: Vec::new(), rows: Vec::new(), icons: Vec::new() };
        s.text(font, "Settings", 16.0 * k, 100.0 * k, 34.0 * k);
        let (row, top) = (44.0 * k, 150.0 * k);
        for i in 0..((h as f32 - top) / row) as usize {
            let y = top + i as f32 * row;
            // a gap between groups of six
            if i % 7 == 6 {
                continue;
            }
            s.fill(16.0 * k, y, w as f32 - 32.0 * k, row - k.max(1.0), CARD);
            let icon = Rect::new(28.0 * k, y + 8.0 * k, 28.0 * k, 28.0 * k);
            s.icon(icon, i + turn * 5);
            let name = NAMES[(i + turn * 7) % NAMES.len()];
            let b = s.text(font, name, 70.0 * k, y + row / 2.0, 17.0 * k);
            if i % 3 == 0 {
                s.text(font, if (i + turn).is_multiple_of(2) { "On" } else { "Off" }, w as f32 - 70.0 * k, y + row / 2.0, 17.0 * k);
            }
            s.rows.push((name.into(), b));
            s.icons.push(icon);
        }
        s.finish()
    }

    /// The same screen with row `i`'s label wiped, as a later picture.
    pub fn wiped(&self, id: u64, i: usize) -> Screen {
        let mut s = self.clone();
        s.id = id;
        let b = s.rows[i % s.rows.len()].1;
        s.fill(b.x, b.y, b.w, b.h, CARD);
        s.finish()
    }

    /// With a pointer: a grey, see-through disc about 19 points wide.
    pub fn with_pointer(&self, id: u64) -> Screen {
        let mut s = self.clone();
        s.id = id;
        let r = (9.5 * vision::point_scale(s.w as u32, s.h as u32)) as isize;
        let (cx, cy) = (s.w as isize / 2, s.h as isize / 2);
        for dy in -r..=r {
            for dx in -r..=r {
                if dx * dx + dy * dy < r * r {
                    let p = &mut s.y[(cy + dy) as usize * s.w + (cx + dx) as usize];
                    *p = (*p as f32 * 0.45 + 128.0 * 0.55) as u8;
                }
            }
        }
        s.finish()
    }

    pub fn frame(self) -> Frame {
        Arc::new(self)
    }

    fn finish(mut self) -> Screen {
        let mut t = std::mem::take(&mut self.thumb);
        vision::make_thumb(&self.planes(), &mut t);
        self.thumb = t;
        self
    }

    fn fill(&mut self, x: f32, y: f32, w: f32, h: f32, [l, u, v]: [u8; 3]) {
        let (x0, x1) = (x.max(0.0) as usize, ((x + w) as usize).min(self.w));
        let (y0, y1) = (y.max(0.0) as usize, ((y + h) as usize).min(self.h));
        if x0 >= x1 {
            return;
        }
        let c = self.w.div_ceil(2);
        for r in y0..y1 {
            self.y[r * self.w..][x0..x1].fill(l);
            self.u[r / 2 * c..][x0 / 2..x1 / 2].fill(u);
            self.v[r / 2 * c..][x0 / 2..x1 / 2].fill(v);
        }
    }

    /// Squares in a pattern that differs from icon to icon.
    fn icon(&mut self, r: Rect, n: usize) {
        self.fill(r.x, r.y, r.w, r.h, [90 + (n * 37 % 100) as u8, (n * 61 % 200 + 28) as u8, (n * 97 % 200 + 28) as u8]);
        let cell = r.w / 6.0;
        let bits = (n as u32 + 1).wrapping_mul(0x9E37_79B1);
        for i in 0..16 {
            if bits >> (i + 8) & 1 == 1 {
                self.fill(r.x + cell * (1 + i % 4) as f32, r.y + cell * (1 + i / 4) as f32, cell, cell, [250, 128, 128]);
            }
        }
    }

    /// `y` is the middle of the line. Returns what it covers.
    fn text(&mut self, font: Option<&FontVec>, s: &str, x: f32, y: f32, size: f32) -> Rect {
        let Some(f) = font else { return Rect::new(x, y - size / 2.0, size * s.len() as f32 / 2.0, size) };
        let scale = PxScale::from(size * f.height_unscaled() / f.units_per_em().unwrap_or(1000.0));
        let sf = f.as_scaled(scale);
        let base = y + (sf.ascent() + sf.descent()) / 2.0;
        let mut pen = x;
        for ch in s.chars() {
            let id = f.glyph_id(ch);
            if let Some(o) = f.outline_glyph(id.with_scale_and_position(scale, point(pen, base))) {
                let b = o.px_bounds();
                o.draw(|gx, gy, a| {
                    let (px, py) = (b.min.x as i64 + gx as i64, b.min.y as i64 + gy as i64);
                    if (0..self.w as i64).contains(&px) && (0..self.h as i64).contains(&py) {
                        let p = &mut self.y[py as usize * self.w + px as usize];
                        *p = (*p as f32 * (1.0 - a.min(1.0))) as u8;
                    }
                });
            }
            pen += sf.h_advance(id);
        }
        Rect::new(x, base - sf.ascent(), pen - x, sf.ascent() - sf.descent())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_size_draws() {
        let f = font();
        for (w, h) in [(1284, 2778), (1179, 2556), (750, 1334), (1334, 750), (641, 1137)] {
            let s = Screen::new(1, w, h, 1, f.as_ref());
            assert!(s.rows.len() > 3, "{w}x{h}");
            let p = s.planes();
            assert_eq!(p.y.len(), w * h);
            assert!(vision::changed(vision::Thumb::of(&s), vision::Thumb::of(&s.wiped(2, 0))), "{w}x{h}");
        }
    }
}
