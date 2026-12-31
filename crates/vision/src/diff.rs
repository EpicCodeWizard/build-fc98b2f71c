use std::time::{Duration, Instant};

use crate::plane::Plane;
use crate::{Planes, Rect};

/// Native pixels per thumb pixel.
const CELL: usize = 8;
/// A thumb pixel that moved by more than this changed. Video compression alone stays under it.
const DELTA: u8 = 6;
/// Changes about this far apart belong together, in points.
const TILE: f32 = 11.0;
/// The largest region that may move on a still screen, in points: a guess that fits a 37 point
/// spinner and the 19 point pointer smeared along its glide.
const SMALL: f32 = 68.0;
const TOO_MANY: usize = 32;

/// Luma at 1/8 size, as [`phone::Picture::thumb`] returns it.
#[derive(Clone, Copy)]
pub struct Thumb<'a> {
    pub px: &'a [u8],
    pub width: usize,
    pub height: usize,
}

impl<'a> Thumb<'a> {
    pub fn of(p: &'a dyn phone::Picture) -> Thumb<'a> {
        p.thumb().into()
    }
    fn valid(&self) -> bool {
        self.width.checked_mul(self.height).is_some_and(|n| n > 0 && self.px.len() >= n)
    }
    fn row(&self, y: usize) -> &'a [u8] {
        &self.px[y * self.width..][..self.width]
    }
    fn comparable(&self, o: &Thumb) -> bool {
        self.valid() && o.valid() && (self.width, self.height) == (o.width, o.height)
    }
    fn scale(&self) -> f32 {
        crate::point_scale((self.width * CELL) as u32, (self.height * CELL) as u32)
    }
    fn whole(&self) -> Rect {
        Rect::new(0.0, 0.0, (self.width * CELL) as f32, (self.height * CELL) as f32)
    }
}

impl<'a> From<(&'a [u8], usize, usize)> for Thumb<'a> {
    fn from((px, width, height): (&'a [u8], usize, usize)) -> Self {
        Thumb { px, width, height }
    }
}

/// Averages every 8x8 block of luma into `out`, and returns the thumb's `(width, height)`:
/// the picture's divided by 8, rounded down.
pub fn make_thumb(p: &Planes, out: &mut Vec<u8>) -> (usize, usize) {
    let Some(y) = Plane::luma(p) else {
        out.clear();
        return (0, 0);
    };
    let (w, h) = (y.w / CELL, y.h / CELL);
    out.resize(w * h, 0);
    if w == 0 {
        return (w, h);
    }
    for (ty, d) in out.chunks_exact_mut(w).enumerate() {
        let rows: [&[u8]; 8] = std::array::from_fn(|r| y.row(ty * CELL + r));
        thumb_row(&rows, d);
    }
    (w, h)
}

fn thumb_row(rows: &[&[u8]; 8], d: &mut [u8]) {
    #[cfg(not(target_arch = "x86_64"))]
    let done = 0;
    #[cfg(target_arch = "x86_64")]
    let done = {
        use std::arch::x86_64::*;
        let n = d.len() / 2;
        for i in 0..n {
            // SAFETY: SSE2 is always there; 16 * i + 16 <= 8 * d.len() <= every row's length
            unsafe {
                let zero = _mm_setzero_si128();
                let mut s = _mm_set1_epi64x(32);
                for r in rows {
                    debug_assert!(r.len() >= 16 * i + 16);
                    s = _mm_add_epi64(s, _mm_sad_epu8(_mm_loadu_si128(r.as_ptr().add(16 * i).cast()), zero));
                }
                s = _mm_srli_epi64::<6>(s);
                d[2 * i] = _mm_cvtsi128_si32(s) as u8;
                d[2 * i + 1] = _mm_extract_epi16::<4>(s) as u8;
            }
        }
        2 * n
    };
    for (x, o) in d.iter_mut().enumerate().skip(done) {
        let s: u32 = rows.iter().flat_map(|r| &r[x * CELL..][..CELL]).map(|&v| v as u32).sum();
        *o = ((s + 32) / 64) as u8;
    }
}

/// A cell whose colour moved by more than this changed. A cell is the mean of 16 samples, so the video's noise mostly
/// cancels out. Guessed low: what may be a colour and not noise brings the whole picture.
const TINT: u8 = 4;

/// The two colour planes in the thumb's cells. A thumb alone shows nothing of grey turning green at the same brightness.
#[derive(Clone, Default)]
pub struct Tints {
    u: Vec<u8>,
    v: Vec<u8>,
    w: usize,
}

impl Tints {
    pub fn of(p: &Planes) -> Tints {
        let Some([u, v]) = Plane::chroma(p) else { return Tints::default() };
        // the colour planes have half the size already
        let (u, w, _) = u.shrink(CELL / 2);
        Tints { u, v: v.shrink(CELL / 2).0, w }
    }

    /// The cells whose colour differs, in native pixels. None: the two can't be compared.
    pub fn differ(&self, o: &Tints) -> Option<Vec<Rect>> {
        if self.w == 0 || (self.w, self.u.len(), self.v.len()) != (o.w, o.u.len(), o.v.len()) {
            return None;
        }
        let over = |i: usize| self.u[i].abs_diff(o.u[i]) > TINT || self.v[i].abs_diff(o.v[i]) > TINT;
        let cell = |i: usize| Rect::new((i % self.w * CELL) as f32, (i / self.w * CELL) as f32, CELL as f32, CELL as f32);
        Some((0..self.u.len()).filter(|&i| over(i)).map(cell).collect())
    }
}

#[inline]
fn any_over(a: &[u8], b: &[u8]) -> bool {
    // no early exit inside a chunk, so it vectorises
    a.iter().zip(b).fold(0u8, |m, (&x, &y)| m.max(x.abs_diff(y))) > DELTA
}

/// Anything visible changed. Different sizes always count as changed.
pub fn changed(a: Thumb, b: Thumb) -> bool {
    !a.comparable(&b) || (0..a.height).any(|y| any_over(a.row(y), b.row(y)))
}

/// Something changed inside `area` (native pixels). For stale-frame checks.
pub fn changed_in(a: Thumb, b: Thumb, area: Rect) -> bool {
    if !a.comparable(&b) {
        return true;
    }
    let Some((x, y, w, h)) = area.scaled(1.0 / CELL as f32).pixels(a.width, a.height) else { return false };
    (y..y + h).any(|r| any_over(&a.row(r)[x..x + w], &b.row(r)[x..x + w]))
}

/// Where, as merged boxes in native pixels, top to bottom. Empty when nothing changed.
pub fn changed_boxes(a: Thumb, b: Thumb) -> Vec<Rect> {
    if !a.comparable(&b) {
        return vec![if b.valid() { b.whole() } else { Rect::default() }];
    }
    let mut v = regions(a, b, usize::MAX).unwrap_or_default();
    // boxes may overlap though their cells don't touch
    let mut again = true;
    while again {
        again = false;
        'pairs: for i in 0..v.len() {
            for j in i + 1..v.len() {
                if v[i].intersect(&v[j]).area() > 0.0 {
                    let o = v.swap_remove(j);
                    v[i] = v[i].union(&o);
                    again = true;
                    break 'pairs;
                }
            }
        }
    }
    if v.len() > TOO_MANY {
        v = vec![v.iter().fold(Rect::default(), |u, r| u.union(r))];
    }
    v.sort_by(|p, q| p.y.total_cmp(&q.y).then(p.x.total_cmp(&q.x)));
    v
}

/// Connected groups of changed cells. None once there are more than `most`.
fn regions(a: Thumb, b: Thumb, most: usize) -> Option<Vec<Rect>> {
    let tile = ((TILE * a.scale() / CELL as f32).round() as usize).max(1);
    let (tw, th) = (a.width.div_ceil(tile), a.height.div_ceil(tile));
    // per tile the changed cells' extent: x0, y0, x1, y1; x1 == 0 means none
    let mut tiles: Vec<[u16; 4]> = Vec::new();
    for y in 0..a.height {
        let (ra, rb) = (a.row(y), b.row(y));
        if !any_over(ra, rb) {
            continue;
        }
        if tiles.is_empty() {
            tiles = vec![[u16::MAX, u16::MAX, 0, 0]; tw * th];
        }
        let row = &mut tiles[y / tile * tw..][..tw];
        for (x, (p, q)) in ra.iter().zip(rb).enumerate() {
            if p.abs_diff(*q) > DELTA {
                let t = &mut row[x / tile];
                *t = [t[0].min(x as u16), t[1].min(y as u16), t[2].max(x as u16 + 1), y as u16 + 1];
            }
        }
    }
    let (mut out, mut stack) = (Vec::new(), Vec::new());
    for i in 0..tiles.len() {
        if tiles[i][2] == 0 {
            continue;
        }
        if out.len() == most {
            return None;
        }
        let mut u = tiles[i];
        tiles[i][2] = 0;
        stack.push(i);
        while let Some(t) = stack.pop() {
            let (tx, ty) = (t % tw, t / tw);
            for ny in ty.saturating_sub(1)..(ty + 2).min(th) {
                for nx in tx.saturating_sub(1)..(tx + 2).min(tw) {
                    let n = &mut tiles[ny * tw + nx];
                    if n[2] != 0 {
                        u = [u[0].min(n[0]), u[1].min(n[1]), u[2].max(n[2]), u[3].max(n[3])];
                        n[2] = 0;
                        stack.push(ny * tw + nx);
                    }
                }
            }
        }
        let [x0, y0, x1, y1] = u.map(|v| v as f32 * CELL as f32);
        out.push(Rect::new(x0, y0, x1 - x0, y1 - y0));
    }
    Some(out)
}

/// Nothing moved, apart from a few small regions: a spinner, a cursor, the pointer disc.
pub fn still(a: Thumb, b: Thumb) -> bool {
    if !a.comparable(&b) {
        return false;
    }
    // where the disc was, where it is, a cursor and a spinner
    const FEW: usize = 4;
    let most = SMALL * a.scale();
    regions(a, b, FEW).is_some_and(|v| v.iter().all(|r| r.w <= most && r.h <= most))
}

/// Nobody has touched it: apart from the status bar only our pointer has come or gone at its place, or a caret blinks. A letter that
/// is typed is wider than a caret, all but the thinnest.
pub fn untouched(a: Thumb, b: Thumb, pointer: Option<(f32, f32)>) -> bool {
    if !a.comparable(&b) {
        return false;
    }
    let pt = a.scale();
    // with the clock beside the camera, and above everything
    let bar = if a.height < a.width * 2 { 24.0 } else { 62.0 };
    let bar = if a.height > a.width { bar * pt } else { 24.0 * pt };
    let near = |r: &Rect| pointer.is_some_and(|p| r.grow(12.0 * pt).contains(p)) && r.w <= 40.0 * pt && r.h <= 40.0 * pt;
    let caret = |r: &Rect| r.w <= 2.0 * CELL as f32 && r.h <= 44.0 * pt;
    let mut carets = 0;
    regions(a, b, 12).is_some_and(|v| {
        v.iter().all(|r| {
            r.bottom() <= bar || near(r) || caret(r) && {
                carets += 1;
                carets == 1
            }
        })
    })
}

/// All black: a protected screen, or the display is off.
pub fn is_black(t: Thumb) -> bool {
    // limited-range black is 16
    t.valid() && t.px[..t.width * t.height].iter().fold(0, |m, &v| m.max(v)) <= 20
}

/// Tells when the screen has settled. Feed it every new picture's thumb in order.
#[derive(Default)]
pub struct Stability {
    /// The first picture that showed the present screen. Comparing with it and not with the
    /// previous picture catches slow fades.
    anchor: Vec<u8>,
    size: (usize, usize),
    since: Option<Instant>,
    frames: u32,
    moved: bool,
}

impl Stability {
    pub fn new() -> Stability {
        Stability::default()
    }
    /// Forgets the past, for the moment an action is sent.
    pub fn reset(&mut self) {
        (self.since, self.frames, self.moved) = (None, 0, false);
    }
    /// Returns [`Stability::frames`] after this picture.
    pub fn push(&mut self, t: Thumb, at: Instant) -> u32 {
        if !t.valid() {
            return self.frames;
        }
        let seen = self.frames > 0;
        if seen && still(Thumb { px: &self.anchor, width: self.size.0, height: self.size.1 }, t) {
            self.frames = self.frames.saturating_add(1);
        } else {
            self.moved |= seen;
            self.anchor.clear();
            self.anchor.extend_from_slice(&t.px[..t.width * t.height]);
            (self.size, self.since, self.frames) = ((t.width, t.height), Some(at), 1);
        }
        self.frames
    }
    /// Pictures in a row, the newest included, that show the same screen. 0 before the first one.
    pub fn frames(&self) -> u32 {
        self.frames
    }
    /// How long the screen has looked like this. A still phone sends no pictures, so this grows without them.
    pub fn still_for(&self, now: Instant) -> Duration {
        self.since.map_or(Duration::ZERO, |s| now.saturating_duration_since(s))
    }
    /// Something beyond small regions moved since the last reset.
    pub fn moved(&self) -> bool {
        self.moved
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synth::{Pic, Rng};

    fn pic(f: impl FnOnce(&mut Pic)) -> Pic {
        let mut p = Pic::new(1284, 2778, 250);
        f(&mut p);
        p.finish(0)
    }

    #[test]
    fn what_the_colours_cost_a_picture() {
        let (y, c) = (vec![100u8; 1284 * 2778], vec![128u8; 642 * 1389]);
        let p = Planes { y: &y, u: &c, v: &c, stride_y: 1284, stride_u: 642, stride_v: 642, width: 1284, height: 2778 };
        let t = std::time::Instant::now();
        for _ in 0..200 {
            std::hint::black_box(super::Tints::of(std::hint::black_box(&p)));
        }
        eprintln!("TINTS {:?} a picture of 1284x2778", t.elapsed() / 200);
    }

    #[test]
    fn thumb_is_the_mean_of_each_block() {
        let mut r = Rng(7);
        let mut p = Pic::new(141, 50, 0);
        p.y.iter_mut().for_each(|v| *v = r.next() as u8);
        let mut t = vec![9; 3];
        assert_eq!(make_thumb(&p.planes(), &mut t), (17, 6));
        for ty in 0..6 {
            for tx in 0..17 {
                let s: u32 = (0..64).map(|i| p.y[(ty * 8 + i / 8) * 141 + tx * 8 + i % 8] as u32).sum();
                assert_eq!(t[ty * 17 + tx] as u32, (s + 32) / 64);
            }
        }
        assert_eq!(make_thumb(&Pic::new(5, 5, 1).planes(), &mut t), (0, 0));
        let mut short = p.planes();
        short.y = &short.y[..99];
        assert_eq!(make_thumb(&short, &mut t), (0, 0));
    }

    #[test]
    fn boxes_surround_what_changed() {
        let a = pic(|_| {});
        let b = pic(|p| {
            p.rect(80, 160, 40, 40, 0);
            p.rect(800, 2000, 300, 64, 100);
        });
        assert!(!changed(a.thumb(), a.thumb()) && changed_boxes(a.thumb(), a.thumb()).is_empty());
        assert!(changed(a.thumb(), b.thumb()));
        assert_eq!(changed_boxes(a.thumb(), b.thumb()), [Rect::new(80.0, 160.0, 40.0, 40.0), Rect::new(800.0, 2000.0, 304.0, 64.0)]);
        assert!(changed_in(a.thumb(), b.thumb(), Rect::new(100.0, 180.0, 4.0, 4.0)));
        assert!(!changed_in(a.thumb(), b.thumb(), Rect::new(300.0, 180.0, 90.0, 90.0)));
    }

    #[test]
    fn a_clock_a_caret_and_our_pointer_are_no_touch() {
        let a = pic(|_| {});
        let at = Some((640.0, 1500.0));
        for (what, x, y, w, h, pointer, free) in [
            ("the clock", 130, 80, 120, 50, None, true),
            ("a caret", 300, 900, 6, 70, None, true),
            ("our pointer", 612, 1472, 57, 57, at, true),
            ("the same without one of ours", 612, 1472, 57, 57, None, false),
            ("elsewhere", 112, 2000, 57, 57, at, false),
            ("a letter", 300, 900, 28, 40, None, false),
            ("a title below the bar", 500, 220, 200, 60, None, false),
            ("a line of a chat", 60, 2300, 600, 60, at, false),
        ] {
            let b = pic(|p| p.rect(x, y, w, h, 0));
            assert_eq!(untouched(a.thumb(), b.thumb(), pointer), free, "{what}");
        }
        assert!(!untouched(a.thumb(), Pic::new(2778, 1284, 250).finish(0).thumb(), at), "turned");
    }

    #[test]
    fn compression_noise_is_no_change() {
        let mut r = Rng(3);
        let a = pic(|_| {});
        let b = pic(|p| p.y.iter_mut().for_each(|v| *v = v.wrapping_add((r.next() % 11) as u8).wrapping_sub(5)));
        assert!(!changed(a.thumb(), b.thumb()));
    }

    #[test]
    fn small_movers_leave_it_still() {
        let a = pic(|p| {
            p.round(300.0, 900.0, 57.0, 28.5, 120.0, 0.5);
            p.rect(200, 500, 6, 60, 60);
        });
        let b = pic(|p| {
            p.round(900.0, 1900.0, 57.0, 28.5, 120.0, 0.5);
            p.round(640.0, 1400.0, 110.0, 55.0, 150.0, 0.8);
        });
        assert!(changed(a.thumb(), b.thumb()) && still(a.thumb(), b.thumb()));
        let c = pic(|p| p.rect(0, 400, 1284, 120, 200));
        assert!(!still(a.thumb(), c.thumb()));
        // many small ones are an animation
        let d = pic(|p| (0..6).for_each(|i| p.rect(100, 300 + i * 200, 60, 60, 0)));
        assert!(!still(a.thumb(), d.thumb()));
    }

    #[test]
    fn still_is_judged_in_points() {
        for (w, h, k) in [(750, 1334, 2.0), (1334, 750, 2.0), (1179, 2556, 3.0), (2556, 1179, 3.0)] {
            let blank = Pic::new(w, h, 250).finish(0);
            let mover = |side: f32| {
                let mut p = Pic::new(w, h, 250);
                p.round(200.0 * k, 200.0 * k, side * k, side * k / 2.0, 90.0, 1.0);
                p.finish(0)
            };
            assert!(still(blank.thumb(), mover(37.0).thumb()) && !still(blank.thumb(), mover(90.0).thumb()), "{w}x{h}");
        }
    }

    #[test]
    fn stability_counts_and_sees_slow_fades() {
        let t0 = Instant::now();
        let at = |i: u64| t0 + Duration::from_millis(16 * i);
        let mut s = Stability::new();
        let a = pic(|_| {});
        assert_eq!((s.push(a.thumb(), at(0)), s.push(a.thumb(), at(1)), s.push(a.thumb(), at(2))), (1, 2, 3));
        assert_eq!(s.still_for(at(10)), Duration::from_millis(160));
        assert!(!s.moved());
        // each step is below the threshold, the sum is not
        for i in 0..20 {
            let f = pic(|p| p.rect(0, 0, 1284, 2778, 250 - 3 * i as u8));
            s.push(f.thumb(), at(11 + i));
        }
        assert!(s.moved() && s.frames() <= 3);
        s.reset();
        assert_eq!((s.frames(), s.moved(), s.still_for(at(99))), (0, false, Duration::ZERO));
    }

    #[test]
    fn odd_input() {
        let a = pic(|_| {});
        let b = Pic::new(2778, 1284, 250).finish(0);
        assert!(changed(a.thumb(), b.thumb()) && !still(a.thumb(), b.thumb()));
        assert_eq!(changed_boxes(a.thumb(), b.thumb()).len(), 1);
        let bad = Thumb { px: &[1, 2], width: 50, height: 50 };
        assert!(changed(bad, bad) && !is_black(bad));
        assert!(is_black(Pic::new(64, 64, 16).finish(0).thumb()) && !is_black(a.thumb()));
        assert_eq!(Stability::new().push(bad, Instant::now()), 0);
    }
}
