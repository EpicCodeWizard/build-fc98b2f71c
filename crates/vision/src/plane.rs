//! One 8-bit plane with a stride, and scaling out of it.

use fast_image_resize::pixels::U8;
use fast_image_resize::{FilterType, ImageView, ResizeAlg, ResizeOptions, Resizer};

use crate::Planes;

/// A window into a plane. `px` holds at least `(h - 1) * stride + w` bytes and `w <= stride`,
/// which [`Plane::new`] checks.
#[derive(Clone, Copy)]
pub(crate) struct Plane<'a> {
    px: &'a [u8],
    stride: usize,
    pub w: usize,
    pub h: usize,
}

impl<'a> Plane<'a> {
    pub fn new(px: &'a [u8], stride: usize, w: usize, h: usize) -> Option<Plane<'a>> {
        (w > 0 && h > 0 && stride >= w && px.len() >= (h - 1).checked_mul(stride)?.checked_add(w)?).then_some(Plane { px, stride, w, h })
    }
    pub fn luma(p: &Planes<'a>) -> Option<Plane<'a>> {
        Plane::new(p.y, p.stride_y, p.width as usize, p.height as usize)
    }
    /// The colour planes, half size rounded up.
    pub fn chroma(p: &Planes<'a>) -> Option<[Plane<'a>; 2]> {
        let (w, h) = (p.width.div_ceil(2) as usize, p.height.div_ceil(2) as usize);
        Some([Plane::new(p.u, p.stride_u, w, h)?, Plane::new(p.v, p.stride_v, w, h)?])
    }
    pub fn crop(&self, x: usize, y: usize, w: usize, h: usize) -> Option<Plane<'a>> {
        if x.checked_add(w)? > self.w || y.checked_add(h)? > self.h {
            return None;
        }
        Plane::new(self.px.get(y * self.stride + x..)?, self.stride, w, h)
    }
    #[inline]
    pub fn row(&self, y: usize) -> &'a [u8] {
        &self.px[y * self.stride..][..self.w]
    }

    /// Scales into `out`, tightly packed. A box filter down, a sharper cubic up.
    pub fn scale(&self, r: &mut Resizer, w: usize, h: usize, out: &mut Vec<u8>) -> Result<(), String> {
        if w == 0 || h == 0 {
            return Err("scale: empty size".into());
        }
        out.resize(w * h, 0);
        if (w, h) == (self.w, self.h) {
            for (y, d) in out.chunks_exact_mut(w).enumerate() {
                d.copy_from_slice(self.row(y));
            }
            return Ok(());
        }
        let f = if w < self.w || h < self.h { FilterType::Box } else { FilterType::CatmullRom };
        let mut d = fast_image_resize::images::TypedImage::<U8>::from_buffer(w as u32, h as u32, out).map_err(|e| format!("scale: {e:?}"))?;
        r.resize_typed(self, &mut d, &ResizeOptions::new().resize_alg(ResizeAlg::Convolution(f))).map_err(|e| format!("scale: {e:?}"))
    }

    /// The mean of every `n` x `n` block, tightly packed: `(pixels, width, height)`, rounded down.
    pub fn shrink(&self, n: usize) -> (Vec<u8>, usize, usize) {
        let (w, h) = (self.w / n, self.h / n);
        let mut out = vec![0u8; w * h];
        if n == 1 {
            for y in 0..h {
                out[y * w..][..w].copy_from_slice(self.row(y));
            }
            return (out, w, h);
        }
        let mut sums = vec![0u32; w];
        let area = (n * n) as u32;
        for y in 0..h {
            sums.fill(0);
            for r in 0..n {
                let row = self.row(y * n + r);
                for (s, c) in sums.iter_mut().zip(row.chunks_exact(n)) {
                    *s += c.iter().map(|&v| v as u32).sum::<u32>();
                }
            }
            for (o, s) in out[y * w..][..w].iter_mut().zip(&sums) {
                *o = ((s + area / 2) / area) as u8;
            }
        }
        (out, w, h)
    }
}

// SAFETY: every row given out is exactly `w` pixels long
unsafe impl ImageView for Plane<'_> {
    type Pixel = U8;
    fn width(&self) -> u32 {
        self.w as u32
    }
    fn height(&self) -> u32 {
        self.h as u32
    }
    fn iter_rows(&self, start: u32) -> impl Iterator<Item = &[U8]> {
        (start as usize..self.h).map(move |y| {
            let r = self.row(y);
            // SAFETY: `U8` is `repr(C)` around one u8
            unsafe { std::slice::from_raw_parts(r.as_ptr().cast::<U8>(), r.len()) }
        })
    }
}


#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn a_short_plane_is_refused() {
        assert!(Plane::new(&[0; 11], 4, 4, 3).is_none());
        assert!(Plane::new(&[0; 11], 4, 3, 3).is_some());
        assert!(Plane::new(&[], usize::MAX, 4, 3).is_none());
        assert!(Plane::new(&[0; 11], 4, 3, 3).unwrap().crop(2, 0, 2, 1).is_none());
    }

    #[test]
    fn shrink_averages() {
        let px: Vec<u8> = (0..16).collect();
        let (s, w, h) = Plane::new(&px, 4, 4, 4).unwrap().shrink(2);
        assert_eq!((w, h), (2, 2));
        assert_eq!(s, [3, 5, 11, 13]);
    }
}
