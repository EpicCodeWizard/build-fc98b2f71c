//! Connected regions of a byte mask.

#[derive(Clone, Copy, Debug)]
pub(crate) struct Blob {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
    pub count: usize,
}

/// 8-connected groups of non-zero cells, top to bottom. Clears `mask`.
pub(crate) fn blobs(mask: &mut [u8], w: usize) -> Vec<Blob> {
    let mut out = Vec::new();
    if w == 0 {
        return out;
    }
    let h = mask.len() / w;
    let mut stack = Vec::new();
    for i in 0..w * h {
        if mask[i] == 0 {
            continue;
        }
        mask[i] = 0;
        stack.push(i);
        let (mut x0, mut y0, mut x1, mut y1, mut count) = (i % w, i / w, 0, 0, 0);
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
            count += 1;
            for ny in y.saturating_sub(1)..(y + 2).min(h) {
                for nx in x.saturating_sub(1)..(x + 2).min(w) {
                    let n = &mut mask[ny * w + nx];
                    if *n != 0 {
                        *n = 0;
                        stack.push(ny * w + nx);
                    }
                }
            }
        }
        out.push(Blob { x: x0, y: y0, w: x1 - x0 + 1, h: y1 - y0 + 1, count });
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn groups() {
        let mut m = [1, 0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 1];
        let b = super::blobs(&mut m, 4);
        assert_eq!(b.iter().map(|b| (b.x, b.y, b.w, b.h, b.count)).collect::<Vec<_>>(), [(0, 0, 2, 2, 2), (3, 0, 1, 1, 1), (3, 2, 1, 1, 1)]);
        assert_eq!(m, [0; 12]);
    }
}
