//! Just enough image reading for the checks: the test page, its mark, and what changed.

use capture::Planes;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Colour {
    Magenta,
    Green,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

fn chroma<'a>(p: &'a Planes<'_>) -> impl Iterator<Item = (usize, usize, u8, u8)> + 'a {
    let (w, h) = (p.width as usize / 2, p.height as usize / 2);
    (0..h).flat_map(move |y| (0..w).map(move |x| (x, y, p.u[y * p.stride_u + x], p.v[y * p.stride_v + x])))
}

fn yellow(u: u8, v: u8) -> bool {
    u < 100 && (100..160).contains(&v)
}

/// The test page's yellow background, as fractions of the frame.
pub fn page(p: &Planes) -> Option<Rect> {
    let (w, h) = (p.width as usize / 2, p.height as usize / 2);
    let (mut rows, mut cols) = (vec![0usize; h], vec![0usize; w]);
    for (x, y, u, v) in chroma(p) {
        if yellow(u, v) {
            rows[y] += 1;
            cols[x] += 1;
        }
    }
    let span = |v: &[usize], full: usize| {
        let on = |n: &usize| *n * 2 > full;
        Some((v.iter().position(on)?, v.iter().rposition(on)? + 1))
    };
    let (y0, y1) = span(&rows, w)?;
    let (x0, x1) = span(&cols, h)?;
    let f = |a: usize, n: usize| a as f64 / n as f64;
    Some(Rect { x0: f(x0, w), y0: f(y0, h), x1: f(x1, w), y1: f(y1, h) })
}

/// The mark the page draws at the last touch: its colour and centre as fractions of the frame.
pub fn mark(p: &Planes) -> Option<(Colour, f64, f64)> {
    let (w, h) = (p.width as f64 / 2.0, p.height as f64 / 2.0);
    let mut sums = [(0u64, 0u64, 0u64); 2];
    for (x, y, u, v) in chroma(p) {
        let i = match (u, v) {
            (165.., 165..) => 0,
            (..=105, ..=95) => 1,
            _ => continue,
        };
        sums[i].0 += 1;
        sums[i].1 += x as u64;
        sums[i].2 += y as u64;
    }
    let i = (sums[1].0 > sums[0].0) as usize;
    let (n, sx, sy) = sums[i];
    if n < 400 {
        return None;
    }
    let c = |s: u64, full: f64| (s as f64 / n as f64 + 0.5) / full;
    Some(([Colour::Magenta, Colour::Green][i], c(sx, w), c(sy, h)))
}

/// Pixels whose luma differs by more than 20 inside a square around (`fx`, `fy`): how many, and the
/// box they fill in pixels. None when the frames differ in size.
pub fn changed_near(a: &Planes, b: &Planes, fx: f64, fy: f64, half: usize) -> Option<(usize, [usize; 4])> {
    if (a.width, a.height) != (b.width, b.height) {
        return None;
    }
    let (w, h) = (a.width as usize, a.height as usize);
    let (cx, cy) = ((fx * w as f64) as usize, (fy * h as f64) as usize);
    let (mut n, mut bx) = (0, [usize::MAX, usize::MAX, 0, 0]);
    for y in cy.saturating_sub(half)..(cy + half).min(h) {
        for x in cx.saturating_sub(half)..(cx + half).min(w) {
            if a.y[y * a.stride_y + x].abs_diff(b.y[y * b.stride_y + x]) > 20 {
                n += 1;
                bx = [bx[0].min(x), bx[1].min(y), bx[2].max(x + 1), bx[3].max(y + 1)];
            }
        }
    }
    Some((n, bx))
}

/// Mean luma over a sparse grid; near 16 (limited range) means black.
pub fn brightness(p: &Planes) -> f64 {
    let (mut s, mut n) = (0u64, 0u64);
    for y in (0..p.height as usize).step_by(16) {
        for x in (0..p.width as usize).step_by(16) {
            s += p.y[y * p.stride_y + x] as u64;
            n += 1;
        }
    }
    s as f64 / n.max(1) as f64
}

/// The eight ways the pointer's axes can lie on the picture (rotations and mirrors).
pub const AXES: [&str; 8] = ["x,y", "1-x,y", "x,1-y", "1-x,1-y", "y,x", "1-y,x", "y,1-x", "1-y,1-x"];

/// Where a command at (`x`, `y`) lands on the picture under map `m`.
pub fn apply(m: usize, x: f64, y: f64) -> (f64, f64) {
    let (a, b) = if m < 4 { (x, y) } else { (y, x) };
    (if m & 1 == 0 { a } else { 1.0 - a }, if m & 2 == 0 { b } else { 1.0 - b })
}

/// The command that lands at (`x`, `y`).
pub fn invert(m: usize, x: f64, y: f64) -> (f64, f64) {
    let (a, b) = (if m & 1 == 0 { x } else { 1.0 - x }, if m & 2 == 0 { y } else { 1.0 - y });
    if m < 4 { (a, b) } else { (b, a) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture with a yellow page from row 20% to 90% and one mark on it.
    fn picture(w: usize, h: usize, at: (f64, f64), uv: (u8, u8)) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let (cw, ch) = (w / 2, h / 2);
        let (mut u, mut v) = (vec![128u8; cw * ch], vec![128u8; cw * ch]);
        for y in ch / 5..ch * 9 / 10 {
            for x in 0..cw {
                (u[y * cw + x], v[y * cw + x]) = (72, 133);
            }
        }
        let (cx, cy) = ((at.0 * cw as f64) as usize, (at.1 * ch as f64) as usize);
        for y in cy - 20..cy + 20 {
            for x in cx - 20..cx + 20 {
                (u[y * cw + x], v[y * cw + x]) = uv;
            }
        }
        (vec![200; w * h], u, v)
    }

    fn planes<'a>(p: &'a (Vec<u8>, Vec<u8>, Vec<u8>), w: usize, h: usize) -> Planes<'a> {
        Planes { y: &p.0, u: &p.1, v: &p.2, stride_y: w, stride_u: w / 2, stride_v: w / 2, width: w as u32, height: h as u32 }
    }

    #[test]
    fn finds_the_page_and_the_mark() {
        for (uv, colour) in [((214, 230), Colour::Magenta), ((63, 52), Colour::Green)] {
            let d = picture(1284, 2778, (0.3, 0.6), uv);
            let p = planes(&d, 1284, 2778);
            let r = page(&p).unwrap();
            assert!((r.y0 - 0.2).abs() < 0.002 && (r.y1 - 0.9).abs() < 0.002 && r.x0 == 0.0 && r.x1 == 1.0, "{r:?}");
            let (c, x, y) = mark(&p).unwrap();
            assert_eq!(c, colour);
            // within one pixel of the drawn centre
            assert!((x - 0.3).abs() * 1284.0 < 2.0 && (y - 0.6).abs() * 2778.0 < 2.0, "{x} {y}");
        }
        let blank = picture(1284, 2778, (0.3, 0.6), (72, 133));
        assert!(mark(&planes(&blank, 1284, 2778)).is_none());
    }

    #[test]
    fn every_axis_map_inverts() {
        for (m, name) in AXES.iter().enumerate() {
            let (x, y) = invert(m, 0.2, 0.7);
            let (a, b) = apply(m, x, y);
            assert!((a - 0.2).abs() < 1e-12 && (b - 0.7).abs() < 1e-12, "{name}");
        }
        assert_eq!(apply(5, 0.25, 0.75), (0.25, 0.25)); // 1-y,x
    }
}
