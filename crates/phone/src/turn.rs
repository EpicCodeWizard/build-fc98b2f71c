//! Quarter turns between the picture as the phone sends it and as somebody would hold it to read.

/// A plane turned so that what lies on its side stands upright. 3: its top is on the right, 1: on the left, as the phone
/// counts. `w` and `h` are those of `from`; the result is `h` wide and has no padding.
pub fn turn_plane(from: &[u8], (w, h): (usize, usize), stride: usize, quarter: u8) -> Vec<u8> {
    let mut to = vec![0u8; w * h];
    // small squares, or every byte would come from another line of memory
    const N: usize = 32;
    for y0 in (0..h).step_by(N) {
        for x0 in (0..w).step_by(N) {
            for y in y0..(y0 + N).min(h) {
                let row = &from[y * stride + x0..][..N.min(w - x0)];
                for (x, v) in (x0..).zip(row) {
                    let (i, line) = if quarter == 3 { (y, w - 1 - x) } else { (h - 1 - y, x) };
                    to[line * h + i] = *v;
                }
            }
        }
    }
    to
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_top_comes_to_the_top() {
        // 3 wide, 2 high, with one byte of padding; the letters read downwards on the right
        let p = b"dea_cfb_";
        // its top on the right: the right column becomes the first line, read from above
        assert_eq!(turn_plane(p, (3, 2), 4, 3), b"abefdc");
        // its top on the left: the left column, read from below
        assert_eq!(turn_plane(p, (3, 2), 4, 1), b"cdfeba");
        // one undoes the other
        let there = turn_plane(p, (3, 2), 4, 3);
        assert_eq!(turn_plane(&there, (2, 3), 2, 1), b"deacfb");
    }

    #[test]
    fn a_large_one_byte_by_byte() {
        let (w, h, stride) = (101, 67, 104);
        let v = |x: usize, y: usize| (x * 7 + y * 13 + x * y) as u8;
        let from: Vec<u8> = (0..stride * h).map(|i| if i % stride < w { v(i % stride, i / stride) } else { 255 }).collect();
        let (right, left) = (turn_plane(&from, (w, h), stride, 3), turn_plane(&from, (w, h), stride, 1));
        for line in 0..w {
            for i in 0..h {
                assert_eq!((right[line * h + i], left[line * h + i]), (v(w - 1 - line, i), v(line, h - 1 - i)), "{line} {i}");
            }
        }
    }
}
