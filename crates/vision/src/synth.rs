//! Pictures for tests.

use std::time::Instant;

use crate::{Planes, Thumb};

pub struct Pic {
    pub w: usize,
    pub h: usize,
    pub y: Vec<u8>,
    pub u: Vec<u8>,
    pub v: Vec<u8>,
    pub thumb: Vec<u8>,
    pub id: u64,
}

impl Pic {
    pub fn new(w: usize, h: usize, luma: u8) -> Pic {
        let c = w.div_ceil(2) * h.div_ceil(2);
        Pic { w, h, y: vec![luma; w * h], u: vec![128; c], v: vec![128; c], thumb: Vec::new(), id: 0 }
    }
    pub fn rect(&mut self, x: usize, y: usize, w: usize, h: usize, luma: u8) {
        for r in y..(y + h).min(self.h) {
            self.y[r * self.w..][x..(x + w).min(self.w)].fill(luma);
        }
    }
    /// Blends `luma` over a rounded box: `radius` half the side makes a circle.
    pub fn round(&mut self, cx: f32, cy: f32, side: f32, radius: f32, luma: f32, alpha: f32) {
        let half = side / 2.0;
        for y in (cy - half - 1.0).max(0.0) as usize..((cy + half + 2.0) as usize).min(self.h) {
            for x in (cx - half - 1.0).max(0.0) as usize..((cx + half + 2.0) as usize).min(self.w) {
                let dx = ((x as f32 + 0.5 - cx).abs() - (half - radius)).max(0.0);
                let dy = ((y as f32 + 0.5 - cy).abs() - (half - radius)).max(0.0);
                let a = (radius - dx.hypot(dy) + 0.5).clamp(0.0, 1.0) * alpha;
                let p = &mut self.y[y * self.w + x];
                *p = (*p as f32 * (1.0 - a) + luma * a) as u8;
            }
        }
    }
    pub fn planes(&self) -> Planes<'_> {
        let c = self.w.div_ceil(2);
        Planes { y: &self.y, u: &self.u, v: &self.v, stride_y: self.w, stride_u: c, stride_v: c, width: self.w as u32, height: self.h as u32 }
    }
    pub fn finish(mut self, id: u64) -> Pic {
        let mut t = Vec::new();
        crate::make_thumb(&self.planes(), &mut t);
        self.thumb = t;
        self.id = id;
        self
    }
    pub fn thumb(&self) -> Thumb<'_> {
        Thumb { px: &self.thumb, width: self.w / 8, height: self.h / 8 }
    }
}

impl phone::Picture for Pic {
    fn id(&self) -> u64 {
        self.id
    }
    fn at(&self) -> Instant {
        Instant::now()
    }
    fn planes(&self) -> Planes<'_> {
        Pic::planes(self)
    }
    fn thumb(&self) -> (&[u8], usize, usize) {
        (&self.thumb, self.w / 8, self.h / 8)
    }
}

/// xorshift, for noise and fuzzing.
pub struct Rng(pub u64);
impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}
