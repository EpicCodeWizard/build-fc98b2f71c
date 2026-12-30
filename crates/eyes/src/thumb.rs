//! Luma at 1/8 size: every output pixel is the mean of its 8x8 block, so nothing small is skipped.

pub fn size(w: usize, h: usize) -> (usize, usize) {
    (w.div_ceil(8), h.div_ceil(8))
}

/// Fills `out` with `size(w, h)` pixels. Blocks cut off at the right and bottom edges average
/// what they have.
pub fn shrink(y: &[u8], stride: usize, w: usize, h: usize, out: &mut Vec<u8>) {
    let (tw, th) = size(w, h);
    out.clear();
    out.resize(tw * th, 0);
    if tw == 0 || th == 0 {
        return;
    }
    assert!(stride >= w && y.len() >= (h - 1) * stride + w);
    let avx2 = std::arch::is_x86_feature_detected!("avx2");
    for (i, row) in out.chunks_exact_mut(tw).enumerate() {
        let band = &y[i * 8 * stride..];
        let rows = (h - i * 8).min(8);
        let done = match rows {
            // SAFETY: AVX2 was just found, and the band holds 8 rows of at least w pixels
            8 if avx2 => unsafe { band_avx2(band, stride, w, row) },
            // SAFETY: as above; SSE2 is part of x86-64
            8 => unsafe { band_sse2(band, stride, w, row) },
            _ => 0,
        };
        for (x, o) in row.iter_mut().enumerate().skip(done) {
            let (a, b) = (x * 8, (x * 8 + 8).min(w));
            let sum: u32 = (0..rows).flat_map(|r| &band[r * stride + a..r * stride + b]).map(|&p| p as u32).sum();
            let n = (rows * (b - a)) as u32;
            *o = ((sum + n / 2) / n) as u8;
        }
    }
}

/// Returns the output pixels written, a multiple of 4.
///
/// # Safety
/// The CPU has AVX2, and `band` holds 8 rows: `7 * stride + w` bytes.
#[target_feature(enable = "avx2")]
unsafe fn band_avx2(band: &[u8], stride: usize, w: usize, out: &mut [u8]) -> usize {
    use std::arch::x86_64::*;
    let n = w / 32;
    let zero = _mm256_setzero_si256();
    // the low byte of each 64-bit sum, to the front of its half
    let pick = _mm256_setr_epi8(
        0, 8, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, 0, 8, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1,
    );
    for i in 0..n {
        let mut sum = _mm256_set1_epi64x(32);
        for r in 0..8 {
            // SAFETY: i * 32 + 32 <= w, inside row r
            let v = unsafe { _mm256_loadu_si256(band.as_ptr().add(r * stride + i * 32).cast()) };
            sum = _mm256_add_epi64(sum, _mm256_sad_epu8(v, zero));
        }
        let b = _mm256_shuffle_epi8(_mm256_srli_epi64::<6>(sum), pick);
        let lo = _mm256_extract_epi16::<0>(b) as u16;
        let hi = _mm256_extract_epi16::<8>(b) as u16;
        out[i * 4..i * 4 + 2].copy_from_slice(&lo.to_le_bytes());
        out[i * 4 + 2..i * 4 + 4].copy_from_slice(&hi.to_le_bytes());
    }
    n * 4
}

/// Returns the output pixels written, a multiple of 2.
///
/// # Safety
/// `band` holds 8 rows: `7 * stride + w` bytes.
unsafe fn band_sse2(band: &[u8], stride: usize, w: usize, out: &mut [u8]) -> usize {
    use std::arch::x86_64::*;
    let n = w / 16;
    for i in 0..n {
        // SAFETY: SSE2 is part of x86-64; i * 16 + 16 <= w, inside each row
        unsafe {
            let mut sum = _mm_set1_epi64x(32);
            for r in 0..8 {
                let v = _mm_loadu_si128(band.as_ptr().add(r * stride + i * 16).cast());
                sum = _mm_add_epi64(sum, _mm_sad_epu8(v, _mm_setzero_si128()));
            }
            let s = _mm_srli_epi64::<6>(sum);
            out[i * 2] = _mm_cvtsi128_si32(s) as u8;
            out[i * 2 + 1] = _mm_extract_epi16::<4>(s) as u8;
        }
    }
    n * 2
}

/// Nothing but black, apart from one spot the size of the pointer.
pub fn is_black(luma: &[u8], w: usize, full_range: bool) -> bool {
    const SPOT: usize = 9; // 57 px on the phone, plus the blocks it only touches
    let floor = if full_range { 8 } else { 24 };
    let lit = luma.iter().fold(0u32, |n, &p| n + (p > floor) as u32) as usize;
    if lit == 0 {
        return !luma.is_empty();
    }
    if lit > SPOT * SPOT {
        return false;
    }
    let (mut x0, mut x1, mut y0, mut y1) = (usize::MAX, 0, usize::MAX, 0);
    for (i, _) in luma.iter().enumerate().filter(|(_, p)| **p > floor) {
        let (x, y) = (i % w, i / w);
        (x0, x1, y0, y1) = (x0.min(x), x1.max(x), y0.min(y), y1.max(y));
    }
    x1 - x0 < SPOT && y1 - y0 < SPOT
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slow(y: &[u8], stride: usize, w: usize, h: usize) -> Vec<u8> {
        let (tw, th) = size(w, h);
        let mut v = Vec::new();
        for ty in 0..th {
            for tx in 0..tw {
                let (mut s, mut n) = (0u32, 0u32);
                for r in ty * 8..(ty * 8 + 8).min(h) {
                    for c in tx * 8..(tx * 8 + 8).min(w) {
                        s += y[r * stride + c] as u32;
                        n += 1;
                    }
                }
                v.push(((s + n / 2) / n) as u8);
            }
        }
        v
    }

    #[test]
    fn matches_the_plain_mean_at_any_size() {
        let mut x = 7u32;
        let mut noise = |n: usize| -> Vec<u8> {
            (0..n)
                .map(|_| {
                    x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (x >> 24) as u8
                })
                .collect()
        };
        for (w, h, pad) in [(1284, 2778, 12), (1, 1, 0), (7, 9, 3), (16, 8, 0), (33, 17, 31), (64, 64, 0), (100, 8, 28)] {
            let stride = w + pad;
            let y = noise(stride * h);
            let y = &y[..(h - 1) * stride + w];
            let mut out = Vec::new();
            shrink(y, stride, w, h, &mut out);
            assert_eq!(out, slow(y, stride, w, h), "{w}x{h}");
            // the fallback gives the same
            if h >= 8 {
                let mut row = vec![0; w.div_ceil(8)];
                // SAFETY: 8 full rows are there
                let n = unsafe { band_sse2(y, stride, w, &mut row) };
                assert_eq!(row[..n], out[..n]);
            }
        }
        let mut out = Vec::new();
        shrink(&[], 0, 0, 0, &mut out);
        assert!(out.is_empty());
    }

    /// `cargo test --release -p eyes cost -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn cost_at_native_size() {
        let y = vec![77u8; 1312 * 2778];
        let mut out = Vec::new();
        let t = std::time::Instant::now();
        (0..500).for_each(|_| shrink(&y, 1312, 1284, 2778, &mut out));
        eprintln!("thumb: {:?}", t.elapsed() / 500);
    }

    #[test]
    fn black_with_a_pointer_is_black_and_a_status_bar_is_not() {
        let (w, h) = (161, 348);
        let mut p = vec![16u8; w * h];
        assert!(is_black(&p, w, false));
        assert!(!is_black(&p, w, true));
        for y in 100..107 {
            p[y * w + 40..y * w + 47].fill(120);
        }
        assert!(is_black(&p, w, false));
        p[3 * w + 20..3 * w + 34].fill(200);
        assert!(!is_black(&p, w, false));
        assert!(!is_black(&vec![128; w * h], w, false));
        assert!(!is_black(&[], 0, false));
    }
}
