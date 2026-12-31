//! A film strip: a few moments of a recording side by side in one small picture.

use capture::color::Rgb;
use capture::jpeg::{Subsampling, decode, encode};
use phone::Strip;
use vision::{DEFAULT_QUALITY, Encoder, Thumb};

/// Long edge of one moment. At four of them a model still gets the strip in its own size.
const EDGE: u32 = 640;
const GAP: u32 = 8;
/// Moments in memory, about 25 KB each.
const MOST: usize = 400;
/// Share of the screen below which nothing happened, such as a clock or a caret.
const NEWS: f32 = 0.002;
/// Patches of 28 pixels that a model takes without shrinking the picture.
const PATCHES: u32 = 1568;

struct Moment {
    at: f64,
    jpeg: Vec<u8>,
    size: (u32, u32),
    /// Share of the screen that is another than in the one before.
    change: f32,
    after_gap: bool,
}

/// A moment that may come into the strip, already as small as it is there.
pub struct Small {
    jpeg: Vec<u8>,
    size: (u32, u32),
    thumb: (Vec<u8>, usize, usize),
}

/// Makes the moments small.
pub struct Shrinker {
    encoder: Encoder,
    last: (Vec<u8>, usize, usize),
}

impl Shrinker {
    pub fn new() -> Shrinker {
        Shrinker { encoder: Encoder::new(), last: Default::default() }
    }

    /// None: nothing has happened since the last one.
    pub fn small(&mut self, p: &dyn phone::Picture) -> Option<Small> {
        let t = Thumb::of(p);
        if share(view(&self.last), t) < NEWS {
            return None;
        }
        let e = self.encoder.image(&p.planes(), EDGE, DEFAULT_QUALITY).ok()?;
        self.last = (t.px.to_vec(), t.width, t.height);
        Some(Small { jpeg: e.data, size: (e.width, e.height), thumb: self.last.clone() })
    }

    /// The last one is not in the strip, so the next one is news, even if it looks the same.
    pub fn forget(&mut self) {
        self.last = Default::default();
    }
}

fn view(t: &(Vec<u8>, usize, usize)) -> Thumb<'_> {
    Thumb { px: &t.0, width: t.1, height: t.2 }
}

pub struct Film {
    kept: Vec<Moment>,
    wanted: usize,
    /// Of the last one kept.
    thumb: (Vec<u8>, usize, usize),
    gap: bool,
}

impl Film {
    pub fn new(wanted: usize) -> Film {
        Film { kept: Vec::new(), wanted: wanted.clamp(2, 6), thumb: Default::default(), gap: false }
    }

    /// Something private follows.
    pub fn gap(&mut self) {
        self.gap = true;
    }

    pub fn add(&mut self, s: Small, at: f64) {
        let change = share(view(&self.thumb), view(&s.thumb));
        if change < NEWS {
            return;
        }
        self.thumb = s.thumb;
        let after_gap = std::mem::take(&mut self.gap);
        self.kept.push(Moment { at, jpeg: s.jpeg, size: s.size, change, after_gap });
        if self.kept.len() > MOST {
            self.thin();
        }
    }

    /// Every second one goes. What it had changed and hidden counts for the next one.
    fn thin(&mut self) {
        let (mut change, mut gap, mut n) = (0.0, false, 0);
        self.kept.retain_mut(|m| {
            n += 1;
            if n % 2 == 0 {
                (change, gap) = (m.change, m.after_gap);
                return false;
            }
            m.change = (m.change + std::mem::take(&mut change)).min(1.0);
            m.after_gap |= std::mem::take(&mut gap);
            true
        });
    }

    /// Drops what came from `at` on.
    pub fn cut(&mut self, at: f64) {
        self.kept.retain(|m| m.at < at);
    }

    /// None when there is nothing to show.
    pub fn strip(&self) -> Option<Strip> {
        let changes: Vec<f32> = self.kept.iter().map(|m| m.change).collect();
        let mut n = self.wanted;
        loop {
            let picked = choose(&changes, n);
            let sizes: Vec<_> = picked.iter().map(|&i| self.kept[i].size).collect();
            let (w, h) = extent(&sizes)?;
            if n > 1 && w.div_ceil(28) * h.div_ceil(28) > PATCHES {
                n -= 1;
                continue;
            }
            return self.draw(&picked, w, h);
        }
    }

    fn draw(&self, picked: &[usize], w: u32, h: u32) -> Option<Strip> {
        let stride = w as usize * 3;
        let mut px = vec![128u8; stride * h as usize];
        let (mut at, mut gaps, mut before) = (0usize, Vec::new(), 0);
        let down = lies(self.kept[*picked.first()?].size);
        for (n, &i) in picked.iter().enumerate() {
            let m = &self.kept[i];
            let (rgb, mw, mh) = decode(&m.jpeg, Rgb::Rgb).ok()?;
            let (x, y) = if down { (0, at) } else { (at, 0) };
            for (r, row) in rgb.chunks_exact(mw as usize * 3).enumerate() {
                px[(y + r) * stride + x * 3..][..row.len()].copy_from_slice(row);
            }
            label(&mut px, w as usize, h as usize, x, y, &clock(m.at));
            at += (if down { mh } else { mw } + GAP) as usize;
            if n > 0 && self.kept[before + 1..=i].iter().any(|m| m.after_gap) {
                gaps.push(n);
            }
            before = i;
        }
        let jpeg = encode(&px, w, h, stride, Rgb::Rgb, DEFAULT_QUALITY, Subsampling::S420).ok()?;
        Some(Strip { jpeg, width: w, height: h, times: picked.iter().map(|&i| self.kept[i].at).collect(), after_gap: gaps })
    }
}

/// How much of `b` is not as in `a`. Another size is all of it.
fn share(a: Thumb, b: Thumb) -> f32 {
    if (a.width, a.height) != (b.width, b.height) || b.px.is_empty() {
        return 1.0;
    }
    a.px.iter().zip(b.px).filter(|(a, b)| a.abs_diff(**b) > 8).count() as f32 / b.px.len() as f32
}

/// `n` of the moments: the first, the last, and between them equal steps of change, so that still stretches fall
/// together and a sudden change shows with both its sides.
fn choose(changes: &[f32], n: usize) -> Vec<usize> {
    let last = changes.len().saturating_sub(1);
    if changes.len() <= n {
        return (0..changes.len()).collect();
    }
    if n < 2 {
        return vec![last];
    }
    // change up to each one; the first has nothing before it
    let mut sum = 0.0;
    let upto: Vec<f32> = changes.iter().enumerate().map(|(i, c)| if i == 0 { 0.0 } else { sum += c; sum }).collect();
    let mut picked = vec![0];
    for k in 1..n - 1 {
        let want = sum * k as f32 / (n - 1) as f32;
        let i = upto.partition_point(|&u| u < want).min(last);
        let i = if i > 0 && want - upto[i - 1] < upto[i] - want { i - 1 } else { i };
        // each one once, with room for the ones that follow
        let low = picked[k - 1] + 1;
        picked.push(i.clamp(low, last - (n - 1 - k)));
    }
    picked.push(last);
    picked
}

fn lies((w, h): (u32, u32)) -> bool {
    w > h
}

fn extent(sizes: &[(u32, u32)]) -> Option<(u32, u32)> {
    let down = lies(*sizes.first()?);
    let gaps = GAP * (sizes.len() as u32 - 1);
    let (long, wide) = (|f: fn(&(u32, u32)) -> u32| sizes.iter().map(f).sum::<u32>() + gaps, |f: fn(&(u32, u32)) -> u32| sizes.iter().map(f).max().unwrap_or(0));
    Some(if down { (wide(|s| s.0), long(|s| s.1)) } else { (long(|s| s.0), wide(|s| s.1)) })
}

fn clock(s: f64) -> String {
    let tenths = (s * 10.0).round().max(0.0) as u64;
    format!("{}:{:02}.{}", tenths / 600, tenths / 10 % 60, tenths % 10)
}

/// 3 x 5 dots, one digit of the number for each row.
const DIGITS: [u16; 10] = [0o75557, 0o26227, 0o71747, 0o71717, 0o55711, 0o74717, 0o74757, 0o71122, 0o75757, 0o75717];

fn label(px: &mut [u8], w: usize, h: usize, x: usize, y: usize, s: &str) {
    const DOT: usize = 3;
    let mut fill = |x: usize, y: usize, fw: usize, fh: usize, v: u8| {
        for r in y..(y + fh).min(h) {
            px[(r * w + x.min(w)) * 3..(r * w + (x + fw).min(w)) * 3].fill(v);
        }
    };
    fill(x, y, (s.len() * 4 + 1) * DOT, 7 * DOT, 0);
    for (i, c) in s.bytes().enumerate() {
        let g = match c {
            b':' => 0o02020,
            b'.' => 0o00002,
            d => DIGITS[(d - b'0') as usize],
        };
        for bit in (0..15).filter(|b| g >> (14 - b) & 1 == 1) {
            fill(x + (1 + i * 4 + bit % 3) * DOT, y + (1 + bit / 3) * DOT, DOT, DOT, 255);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(f: &mut Film, p: &dyn phone::Picture, at: f64) {
        f.add(Shrinker::new().small(p).unwrap(), at);
    }
    use std::time::Instant;

    struct Pic(Vec<u8>, Vec<u8>, usize, usize);

    impl Pic {
        fn new(w: usize, h: usize, draw: impl Fn(usize, usize) -> u8) -> Pic {
            let y: Vec<u8> = (0..w * h).map(|i| draw(i % w, i / w)).collect();
            let t = (0..w / 8 * (h / 8)).map(|i| y[i / (w / 8) * 8 * w + i % (w / 8) * 8]).collect();
            Pic(y, t, w, h)
        }
    }

    impl phone::Picture for Pic {
        fn id(&self) -> u64 {
            1
        }
        fn at(&self) -> Instant {
            Instant::now()
        }
        fn planes(&self) -> capture::Planes<'_> {
            static GREY: [u8; 1 << 20] = [128; 1 << 20];
            let c = self.2 / 2;
            capture::Planes { y: &self.0, u: &GREY, v: &GREY, stride_y: self.2, stride_u: c, stride_v: c, width: self.2 as u32, height: self.3 as u32 }
        }
        fn thumb(&self) -> (&[u8], usize, usize) {
            (&self.1, self.2 / 8, self.3 / 8)
        }
    }

    fn flat(v: u8) -> Pic {
        Pic::new(592, 1280, |_, _| v)
    }

    #[test]
    fn moments_follow_change_and_not_time() {
        // a cut in the middle of small steps shows with both its sides
        let mut c = vec![0.01; 20];
        c[12] = 0.9;
        assert_eq!(choose(&c, 4), [0, 11, 12, 19]);
        // constant movement: equal steps
        assert_eq!(choose(&[0.5; 31], 4), [0, 10, 20, 30]);
        assert_eq!(choose(&[0.5; 3], 4), [0, 1, 2]);
        assert_eq!(choose(&[0.5; 9], 1), [8]);
        assert!(choose(&[], 4).is_empty());
        for n in 2..=6 {
            for (at, len) in [(1, 7), (6, 7), (3, 100), (99, 100)] {
                let mut c = vec![0.0; len];
                c[at] = 1.0;
                let p = choose(&c, n);
                assert!(p.len() == n && p.windows(2).all(|w| w[0] < w[1]) && p[0] == 0 && p[n - 1] == len - 1, "{p:?}");
            }
        }
    }

    #[test]
    fn a_still_screen_is_one_moment_and_a_caret_none() {
        let mut f = Film::new(4);
        for i in 0..50 {
            put(&mut f, &Pic::new(592, 1280, |x, y| if i % 2 == 0 && x < 3 && y < 40 { 0 } else { 200 }), i as f64 / 10.0);
        }
        assert_eq!(f.kept.len(), 1);
        let s = f.strip().unwrap();
        assert_eq!((s.width, s.height, s.times), (296, 640, vec![0.0]));
    }

    #[test]
    fn the_strip_shows_its_moments_in_order_and_names_the_gap() {
        let mut f = Film::new(4);
        for (i, v) in [30, 90, 150, 210].into_iter().enumerate() {
            if i == 2 {
                f.gap();
            }
            put(&mut f, &flat(v), i as f64 * 60.0);
        }
        let s = f.strip().unwrap();
        assert_eq!((s.width, s.height), (296 * 4 + 24, 640));
        assert!(s.width.div_ceil(28) * s.height.div_ceil(28) <= 1024, "about 1,000 tokens");
        assert_eq!((s.times, s.after_gap), (vec![0.0, 60.0, 120.0, 180.0], vec![2]));
        let (px, w, _) = decode(&s.jpeg, Rgb::Rgb).unwrap();
        for (i, v) in [30u8, 90, 150, 210].into_iter().enumerate() {
            let at = (400 * w as usize + i * 304 + 150) * 3;
            assert!(px[at].abs_diff(v) < 4, "{} is not {v}", px[at]);
        }
    }

    #[test]
    fn a_phone_on_its_side_is_stacked_and_a_strip_never_too_large() {
        let mut f = Film::new(6);
        for i in 0..12 {
            put(&mut f, &Pic::new(1280, 592, |_, _| i * 20), i as f64);
        }
        let s = f.strip().unwrap();
        assert!(s.width == 640 && s.height > s.width && s.width.div_ceil(28) * s.height.div_ceil(28) <= PATCHES);
        // turned while it ran: both keep their shape
        put(&mut f, &flat(250), 20.0);
        assert!(f.strip().is_some());
        // an SE is wider
        let mut f = Film::new(6);
        (0..12).for_each(|i| put(&mut f, &Pic::new(752, 1336, |_, _| i * 20), i as f64));
        let s = f.strip().unwrap();
        assert!(s.width.div_ceil(28) * s.height.div_ceil(28) <= PATCHES && s.times.len() < 6);
    }

    #[test]
    fn a_long_one_keeps_its_ends_and_its_gaps() {
        let mut f = Film::new(4);
        for i in 0..1500u32 {
            if i == 700 {
                f.gap();
            }
            put(&mut f, &Pic::new(16, 32, |_, _| if i % 2 == 0 { 0 } else { 200 }), i as f64);
        }
        assert!(f.kept.len() <= MOST && f.kept.iter().filter(|m| m.after_gap).count() == 1);
        let s = f.strip().unwrap();
        assert!(s.times[0] == 0.0 && s.times[3] > 1490.0 && s.after_gap.len() == 1);
        assert!(Film::new(4).strip().is_none());
        assert_eq!((clock(0.04), clock(75.26), clock(3600.0)), ("0:00.0".into(), "1:15.3".into(), "60:00.0".into()));
    }
}
