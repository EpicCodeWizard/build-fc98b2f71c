use fast_image_resize::Resizer;

use crate::plane::Plane;
use crate::{Planes, Rect};

/// In points.
const LEAST_SIDE: f32 = 4.0;
const SCALES: [f32; 6] = [0.9, 1.1, 0.82, 1.21, 0.75, 1.33];
const MOST: usize = 16;

/// A cut-out to look for later, kept as luma.
#[derive(Clone)]
pub struct Template {
    px: Vec<u8>,
    w: usize,
    h: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub bounds: Rect,
    /// Correlation, up to 1. Above 0.85 is the same icon.
    pub score: f32,
}

impl Template {
    pub const THRESHOLD: f32 = 0.85;

    /// None when `area` is under 4 points a side inside the picture, or one flat colour.
    pub fn cut(p: &Planes, area: Rect) -> Option<Template> {
        let y = Plane::luma(p)?;
        let (x0, y0, w, h) = area.pixels(y.w, y.h)?;
        if (w.min(h) as f32) < LEAST_SIDE * crate::point_scale(p.width, p.height) {
            return None;
        }
        let (px, ..) = y.crop(x0, y0, w, h)?.shrink(1);
        Kernel::new(&px, w, h)?;
        Some(Template { px, w, h })
    }

    /// Places that look like it at 0.75 to 1.33 times its size, best first, at most 16. The other
    /// sizes are only tried when its own finds nothing certain.
    pub fn find(&self, p: &Planes, area: Option<Rect>, threshold: f32) -> Vec<Hit> {
        let Some(luma) = Plane::luma(p) else { return Vec::new() };
        let Some((ax, ay, aw, ah)) = area.unwrap_or(Rect::new(0.0, 0.0, luma.w as f32, luma.h as f32)).pixels(luma.w, luma.h) else { return Vec::new() };
        let Some(luma) = luma.crop(ax, ay, aw, ah) else { return Vec::new() };
        let small = self.w.min(self.h);
        // small enough to be fast, large enough to tell icons apart
        let n = (small / 14).clamp(1, 8).max(self.w.max(self.h).div_ceil(64));
        let coarse = Search::new(luma, n);
        let fine = if n > 1 { Some(Search::new(luma, (n / 4).max(1))) } else { None };
        let mut hits = Vec::new();
        self.at_scale(1.0, &coarse, fine.as_ref(), threshold, &mut hits);
        if !hits.iter().any(|h: &Hit| h.score >= threshold.max(0.92)) {
            for s in SCALES {
                self.at_scale(s, &coarse, fine.as_ref(), threshold, &mut hits);
            }
        }
        let mut hits = distinct(hits);
        hits.truncate(MOST);
        for h in &mut hits {
            h.bounds.x += ax as f32;
            h.bounds.y += ay as f32;
        }
        hits
    }

    fn sized(&self, s: f32, n: usize) -> Option<Kernel> {
        let f = |v: usize| ((v as f32 * s / n as f32).round() as usize).max(1);
        let (w, h) = (f(self.w), f(self.h));
        let mut px = Vec::new();
        Plane::new(&self.px, self.w, self.w, self.h)?.scale(&mut Resizer::new(), w, h, &mut px).ok()?;
        Kernel::new(&px, w, h)
    }

    fn at_scale(&self, s: f32, coarse: &Search, fine: Option<&Search>, threshold: f32, out: &mut Vec<Hit>) {
        let Some(k) = self.sized(s, coarse.n) else { return };
        // half a cell off costs correlation, so be lenient until the fine pass
        let floor = if fine.is_some() { threshold - 0.3 } else { threshold };
        let found = distinct(coarse.all(&k, floor));
        let Some(fine) = fine else {
            out.extend(found);
            return;
        };
        let Some(k) = self.sized(s, fine.n) else { return };
        for h in found {
            let mut at = ((h.bounds.x / fine.n as f32) as isize, (h.bounds.y / fine.n as f32) as isize);
            let mut best = Hit { score: -1.0, ..h };
            // steps that halve, each covering what the one before skipped
            let mut step = (coarse.n / fine.n).max(1) as isize;
            while step > 0 {
                let mid = at;
                for (dx, dy) in (-1..=1).flat_map(|y| (-1..=1).map(move |x| (x, y))) {
                    let (x, y) = (mid.0 + dx * step, mid.1 + dy * step);
                    if x < 0 || y < 0 {
                        continue;
                    }
                    let v = fine.score(&k, x as usize, y as usize);
                    if v > best.score {
                        best = fine.hit(&k, x as usize, y as usize, v);
                        at = (x, y);
                    }
                }
                step /= 2;
            }
            if best.score >= threshold {
                out.push(best);
            }
        }
    }
}

/// Best first, one per place.
fn distinct(mut v: Vec<Hit>) -> Vec<Hit> {
    v.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut out: Vec<Hit> = Vec::new();
    for h in v {
        if out.len() == 2 * MOST {
            break;
        }
        if !out.iter().any(|o| o.bounds.iou(&h.bounds) > 0.25) {
            out.push(h);
        }
    }
    out
}

/// A template at one scale, with its mean taken off.
struct Kernel {
    px: Vec<i16>,
    w: usize,
    h: usize,
    norm: f64,
}

impl Kernel {
    fn new(px: &[u8], w: usize, h: usize) -> Option<Kernel> {
        let n = (w * h) as i64;
        let mean = (px.iter().map(|&v| v as i64).sum::<i64>() + n / 2) / n;
        let px: Vec<i16> = px.iter().map(|&v| v as i16 - mean as i16).collect();
        let sq: i64 = px.iter().map(|&v| v as i64 * v as i64).sum();
        // under 3 levels of spread there is nothing to recognise
        (sq > 9 * n).then_some(Kernel { px, w, h, norm: (sq as f64).sqrt() })
    }
}

/// A shrunk picture with running sums, to normalise any window at once.
struct Search {
    n: usize,
    px: Vec<i16>,
    w: usize,
    h: usize,
    sum: Vec<u32>,
    sq: Vec<u64>,
}

impl Search {
    fn new(p: Plane, n: usize) -> Search {
        let (px, w, h) = p.shrink(n);
        let mut s = Search { n, px: px.iter().map(|&v| v as i16).collect(), w, h, sum: vec![0; (w + 1) * (h + 1)], sq: vec![0; (w + 1) * (h + 1)] };
        for y in 0..h {
            let (mut a, mut b) = (0u32, 0u64);
            for x in 0..w {
                let v = px[y * w + x] as u32;
                a = a.wrapping_add(v);
                b += (v * v) as u64;
                let i = (y + 1) * (w + 1) + x + 1;
                s.sum[i] = s.sum[i - w - 1].wrapping_add(a);
                s.sq[i] = s.sq[i - w - 1] + b;
            }
        }
        s
    }

    fn hit(&self, k: &Kernel, x: usize, y: usize, score: f32) -> Hit {
        let n = self.n as f32;
        Hit { bounds: Rect::new(x as f32, y as f32, k.w as f32, k.h as f32).scaled(n), score }
    }

    fn score(&self, k: &Kernel, x: usize, y: usize) -> f32 {
        if x + k.w > self.w || y + k.h > self.h {
            return -1.0;
        }
        let s = self.w + 1;
        let (a, b, c, d) = (y * s + x, y * s + x + k.w, (y + k.h) * s + x, (y + k.h) * s + x + k.w);
        let n = (k.w * k.h) as f64;
        let sum = self.sum[d].wrapping_sub(self.sum[b]).wrapping_sub(self.sum[c]).wrapping_add(self.sum[a]) as f64;
        let var = (self.sq[d] + self.sq[a] - self.sq[b] - self.sq[c]) as f64 - sum * sum / n;
        if var <= 9.0 * n {
            return -1.0;
        }
        let mut dot = 0i64;
        for (r, t) in k.px.chunks_exact(k.w).enumerate() {
            let row = &self.px[(y + r) * self.w + x..][..k.w];
            // a row of 8-bit products fits i32
            dot += row.iter().zip(t).map(|(&a, &b)| a as i32 * b as i32).sum::<i32>() as i64;
        }
        // the kernel's mean is only zero up to rounding
        let rest = k.px.iter().map(|&v| v as i64).sum::<i64>() as f64 * sum / n;
        ((dot as f64 - rest) / (k.norm * var.sqrt())) as f32
    }

    fn all(&self, k: &Kernel, floor: f32) -> Vec<Hit> {
        if k.w > self.w || k.h > self.h {
            return Vec::new();
        }
        let rows = self.h - k.h + 1;
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8).min(rows.div_ceil(16));
        let part = |from: usize, to: usize| {
            let mut v = Vec::new();
            for y in from..to {
                for x in 0..=self.w - k.w {
                    let s = self.score(k, x, y);
                    if s >= floor {
                        v.push(self.hit(k, x, y, s));
                    }
                }
            }
            v
        };
        if threads < 2 {
            return part(0, rows);
        }
        std::thread::scope(|s| {
            let t: Vec<_> = (0..threads).map(|i| s.spawn(move || part(rows * i / threads, rows * (i + 1) / threads))).collect();
            t.into_iter().flat_map(|t| t.join().unwrap_or_default()).collect()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synth::Pic;

    fn icon(p: &mut Pic, x: f32, y: f32, k: f32) {
        p.round(x + 60.0 * k, y + 60.0 * k, 120.0 * k, 26.0 * k, 60.0, 1.0);
        p.round(x + 45.0 * k, y + 50.0 * k, 40.0 * k, 20.0 * k, 230.0, 1.0);
        p.rect((x + 70.0 * k) as usize, (y + 30.0 * k) as usize, (14.0 * k) as usize, (60.0 * k) as usize, 200);
    }

    fn near(h: &Hit, r: Rect) -> bool {
        (h.bounds.x - r.x).abs() <= 6.0 && (h.bounds.y - r.y).abs() <= 6.0 && h.bounds.iou(&r) > 0.8
    }

    #[test]
    fn finds_it_moved_scaled_and_twice() {
        let mut a = Pic::new(750, 1334, 245);
        icon(&mut a, 100.0, 300.0, 1.0);
        let t = Template::cut(&a.planes(), Rect::new(100.0, 300.0, 120.0, 120.0)).unwrap();
        let mut b = Pic::new(750, 1334, 235);
        icon(&mut b, 503.0, 1001.0, 1.0);
        icon(&mut b, 203.0, 401.0, 1.0);
        b.round(400.0, 700.0, 120.0, 26.0, 60.0, 1.0);
        let h = t.find(&b.planes(), None, Template::THRESHOLD);
        assert_eq!(h.len(), 2, "{h:?}");
        assert!(h.iter().any(|h| near(h, Rect::new(503.0, 1001.0, 120.0, 120.0))) && h.iter().any(|h| near(h, Rect::new(203.0, 401.0, 120.0, 120.0))));
        assert_eq!(t.find(&b.planes(), Some(Rect::new(450.0, 950.0, 300.0, 300.0)), 0.85).len(), 1);

        let mut c = Pic::new(750, 1334, 245);
        icon(&mut c, 400.0, 500.0, 1.2);
        let h = t.find(&c.planes(), None, Template::THRESHOLD);
        assert!(near(&h[0], Rect::new(400.0, 500.0, 144.0, 144.0)), "{h:?}");
        assert!(t.find(&Pic::new(750, 1334, 245).planes(), None, 0.85).is_empty());
    }

    #[test]
    fn nothing_to_cut() {
        let mut p = Pic::new(200, 200, 90);
        assert!(Template::cut(&p.planes(), Rect::new(10.0, 10.0, 50.0, 50.0)).is_none());
        p.rect(10, 10, 20, 20, 250);
        assert!(Template::cut(&p.planes(), Rect::new(10.0, 10.0, 50.0, 6.0)).is_none());
        assert!(Template::cut(&p.planes(), Rect::new(900.0, 10.0, 50.0, 50.0)).is_none());
        let t = Template::cut(&p.planes(), Rect::new(0.0, 0.0, 200.0, 200.0)).unwrap();
        // larger than the picture it is looked for in
        assert!(t.find(&Pic::new(50, 50, 0).planes(), None, 0.8).is_empty());
    }
}
