use fast_image_resize::Resizer;

use crate::plane::Plane;
use crate::{Element, Planes, Rect};

pub const DEFAULT_LONG_EDGE: u32 = 1280;
pub const DEFAULT_QUALITY: u8 = 80;

/// Zooming further only blurs.
const MOST_ZOOM: f32 = 4.0;
/// PNG is tried up to this many pixels: about 160 x 400.
const PNG_PIXELS: usize = 64_000;

pub struct Encoded {
    /// `image/jpeg` or `image/png`.
    pub mime: &'static str,
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// The size of a `w` x `h` picture scaled down to `long_edge`. Never larger than the picture.
pub fn fit(w: u32, h: u32, long_edge: u32) -> (u32, u32) {
    let long = w.max(h);
    if long <= long_edge || long == 0 {
        return (w, h);
    }
    let f = |v: u32| ((v as u64 * long_edge as u64 + long as u64 / 2) / long as u64).max(1) as u32;
    (f(w), f(h))
}

/// Keeps its scaler and buffers between pictures. One per thread that encodes.
pub struct Encoder {
    y: Scaled,
    u: Scaled,
    v: Scaled,
    even: Vec<u8>,
    limited: bool,
}

#[derive(Default)]
struct Scaled {
    r: Resizer,
    px: Vec<u8>,
}

impl Default for Encoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Encoder {
    pub fn new() -> Encoder {
        Encoder { y: Scaled::default(), u: Scaled::default(), v: Scaled::default(), even: Vec::new(), limited: false }
    }
    /// JPEG treats luma as 0..=255. Set false for a stream that signals 16..=235, or it looks washed out.
    pub fn full_range(&mut self, yes: bool) {
        self.limited = !yes;
    }
    /// The whole picture, scaled to `long_edge`, as JPEG.
    pub fn image(&mut self, p: &Planes, long_edge: u32, quality: u8) -> Result<Encoded, String> {
        let (w, h) = fit(p.width, p.height, long_edge);
        self.scale(p, None, w, h)?;
        self.jpeg(w, h, quality)
    }
    /// `area` cut from the native picture and scaled to `long_edge`, at most 4 times enlarged. PNG
    /// when that is smaller. `area` is clipped to the picture first; the second value is what was
    /// really cut.
    pub fn zoom(&mut self, p: &Planes, area: Rect, long_edge: u32, quality: u8) -> Result<(Encoded, Rect), String> {
        let (x, y, w, h) = area.pixels(p.width as usize, p.height as usize).ok_or("the area is outside the picture")?;
        // even edges keep colour and luma aligned
        let (x0, y0) = (x & !1, y & !1);
        let (cw, ch) = ((x + w).next_multiple_of(2).min(p.width as usize) - x0, (y + h).next_multiple_of(2).min(p.height as usize) - y0);
        let k = (long_edge.max(1) as f32 / cw.max(ch) as f32).min(MOST_ZOOM);
        let size = |v: usize| ((v as f32 * k).round() as u32).max(1);
        let (dw, dh) = (size(cw), size(ch));
        self.scale(p, Some((x0, y0, cw, ch)), dw, dh)?;
        let mut e = self.jpeg(dw, dh, quality)?;
        if (dw * dh) as usize <= PNG_PIXELS {
            if let Ok(png) = self.png(dw, dh) {
                if png.data.len() <= e.data.len() {
                    e = png;
                }
            }
        }
        Ok((e, Rect::new(x0 as f32, y0 as f32, cw as f32, ch as f32)))
    }
    /// The whole picture with each element's box and number drawn on it.
    pub fn overlay(&mut self, p: &Planes, elements: &[Element], long_edge: u32, quality: u8) -> Result<Encoded, String> {
        let (w, h) = fit(p.width, p.height, long_edge);
        self.scale(p, None, w, h)?;
        let k = w as f32 / p.width as f32;
        let mut c = Canvas { y: &mut self.y.px, u: &mut self.u.px, v: &mut self.v.px, w: w as usize, h: h as usize };
        for e in elements {
            c.frame(e.bounds.scaled(k));
        }
        for e in elements {
            c.tag(e.bounds.scaled(k), e.id);
        }
        self.jpeg(w, h, quality)
    }

    fn scale(&mut self, p: &Planes, cut: Option<(usize, usize, usize, usize)>, w: u32, h: u32) -> Result<(), String> {
        let bad = "the picture's planes are too short";
        let (mut y, [mut u, mut v]) = (Plane::luma(p).ok_or(bad)?, Plane::chroma(p).ok_or(bad)?);
        if let Some((cx, cy, cw, ch)) = cut {
            y = y.crop(cx, cy, cw, ch).ok_or(bad)?;
            let c = (cx / 2, cy / 2, cw.div_ceil(2), ch.div_ceil(2));
            u = u.crop(c.0, c.1, c.2, c.3).ok_or(bad)?;
            v = v.crop(c.0, c.1, c.2, c.3).ok_or(bad)?;
        }
        let (w, h) = (w as usize, h as usize);
        y.scale(&mut self.y.r, w, h, &mut self.y.px)?;
        u.scale(&mut self.u.r, w.div_ceil(2), h.div_ceil(2), &mut self.u.px)?;
        v.scale(&mut self.v.r, w.div_ceil(2), h.div_ceil(2), &mut self.v.px)?;
        if self.limited {
            let l: [u8; 256] = std::array::from_fn(|i| (((i as i32 - 16) * 255 + 109) / 219).clamp(0, 255) as u8);
            let c: [u8; 256] = std::array::from_fn(|i| (128.0 + (i as f32 - 128.0) * 255.0 / 224.0).round().clamp(0.0, 255.0) as u8);
            self.y.px.iter_mut().for_each(|v| *v = l[*v as usize]);
            self.u.px.iter_mut().chain(&mut self.v.px).for_each(|v| *v = c[*v as usize]);
        }
        Ok(())
    }

    fn planes(&self, width: u32, height: u32) -> Planes<'_> {
        let c = width.div_ceil(2) as usize;
        Planes { y: &self.y.px, u: &self.u.px, v: &self.v.px, stride_y: width as usize, stride_u: c, stride_v: c, width, height }
    }

    fn jpeg(&mut self, width: u32, height: u32, quality: u8) -> Result<Encoded, String> {
        let mut even = std::mem::take(&mut self.even);
        let mut p = self.planes(width, height);
        // TurboJPEG reads luma up to an even width and height
        if width % 2 + height % 2 > 0 {
            let w = width as usize;
            even.clear();
            for row in self.y.px.chunks_exact(w).chain((height % 2 == 1).then(|| &self.y.px[self.y.px.len() - w..])) {
                even.extend_from_slice(row);
                if w % 2 == 1 {
                    even.push(row[w - 1]);
                }
            }
            (p.y, p.stride_y) = (&even, w.next_multiple_of(2));
        }
        let data = capture::jpeg::encode_i420(&p, quality);
        self.even = even;
        let data = data?;
        Ok(Encoded { mime: "image/jpeg", width, height, data })
    }

    fn png(&self, width: u32, height: u32) -> Result<Encoded, String> {
        use capture::{color, decode::ColorInfo};
        let stride = width as usize * 3;
        let mut rgb = vec![0; stride * height as usize];
        // the same reading of the colours as a JPEG viewer's
        let c = ColorInfo { full_range: true, matrix: 6, primaries: 2, transfer: 2 };
        color::i420_to_rgb(&self.planes(width, height), &c, color::Rgb::Rgb, &mut rgb, stride)?;
        let mut data = Vec::with_capacity(rgb.len() / 4);
        let mut e = png::Encoder::new(&mut data, width, height);
        e.set_color(png::ColorType::Rgb);
        e.set_compression(png::Compression::Fast);
        e.write_header().and_then(|mut w| w.write_image_data(&rgb)).map_err(|e| format!("PNG: {e}"))?;
        Ok(Encoded { mime: "image/png", width, height, data })
    }
}

struct Canvas<'a> {
    y: &'a mut [u8],
    u: &'a mut [u8],
    v: &'a mut [u8],
    w: usize,
    h: usize,
}

/// A strong red, and white, as Y, U, V.
const RED: [u8; 3] = [90, 100, 235];
const WHITE: [u8; 3] = [255, 128, 128];

/// 3 x 5 digits, one row per 3 bits from the top.
const DIGITS: [u16; 10] = [0o75557, 0o26227, 0o71747, 0o71717, 0o55711, 0o74717, 0o74757, 0o71122, 0o75757, 0o75717];

impl Canvas<'_> {
    fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, c: [u8; 3]) {
        let (x0, y0) = (x.clamp(0, self.w as i32) as usize, y.clamp(0, self.h as i32) as usize);
        let (x1, y1) = (x.saturating_add(w).clamp(0, self.w as i32) as usize, y.saturating_add(h).clamp(0, self.h as i32) as usize);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        for r in y0..y1 {
            self.y[r * self.w..][x0..x1].fill(c[0]);
        }
        let cw = self.w.div_ceil(2);
        for r in y0 / 2..y1.div_ceil(2) {
            self.u[r * cw..][x0 / 2..x1.div_ceil(2)].fill(c[1]);
            self.v[r * cw..][x0 / 2..x1.div_ceil(2)].fill(c[2]);
        }
    }
    fn frame(&mut self, r: Rect) {
        let (x, y, w, h) = (r.x as i32, r.y as i32, r.w as i32, r.h as i32);
        for (x, y, w, h) in [(x, y, w, 2), (x, y + h - 2, w, 2), (x, y, 2, h), (x + w - 2, y, 2, h)] {
            self.fill(x, y, w, h, RED);
        }
    }
    fn tag(&mut self, r: Rect, n: u32) {
        const PX: i32 = 3;
        let s = n.to_string();
        let (w, h) = ((s.len() as i32 * 4 + 1) * PX, 7 * PX);
        // left of the box, or over its corner when there is no room
        let x = if r.x as i32 >= w { r.x as i32 - w } else { r.x as i32 };
        let y = (r.y as i32).min(self.h as i32 - h).max(0);
        self.fill(x, y, w, h, RED);
        for (i, d) in s.bytes().enumerate() {
            let g = DIGITS[(d - b'0') as usize];
            for bit in 0..15 {
                if g >> (14 - bit) & 1 == 1 {
                    let (cx, cy) = (bit % 3, bit / 3);
                    self.fill(x + (1 + i as i32 * 4 + cx) * PX, y + (1 + cy) * PX, PX, PX, WHITE);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synth::Pic;
    use crate::ElementKind;

    #[test]
    fn sizes() {
        assert_eq!(fit(1284, 2778, 1280), (592, 1280));
        assert_eq!(fit(2778, 1284, 1280), (1280, 592));
        assert_eq!(fit(100, 50, 1280), (100, 50));
        assert_eq!(fit(1, 5000, 100), (1, 100));
        assert_eq!(fit(0, 0, 100), (0, 0));
    }

    #[test]
    fn image_is_a_jpeg_of_the_right_size_and_shade() {
        let mut p = Pic::new(1284, 2778, 240);
        p.rect(0, 0, 1284, 1389, 20);
        let e = Encoder::new().image(&p.planes(), 1280, 80).unwrap();
        assert_eq!((e.mime, e.width, e.height), ("image/jpeg", 592, 1280));
        let (px, w, h) = capture::jpeg::decode(&e.data, capture::color::Rgb::Rgb).unwrap();
        assert_eq!((w, h), (592, 1280));
        let at = |x: usize, y: usize| px[(y * 592 + x) * 3 + 1] as i32;
        assert!((at(300, 200) - 20).abs() < 6 && (at(300, 1100) - 240).abs() < 6);
    }

    #[test]
    fn limited_range_is_stretched() {
        let mut e = Encoder::new();
        e.full_range(false);
        let mut p = Pic::new(64, 64, 235);
        p.rect(0, 0, 64, 32, 16);
        let j = e.image(&p.planes(), 64, 95).unwrap();
        let (px, ..) = capture::jpeg::decode(&j.data, capture::color::Rgb::Rgb).unwrap();
        assert!(px[0] < 4 && px[px.len() - 1] > 251);
    }

    #[test]
    fn zoom_clips_and_enlarges() {
        let mut p = Pic::new(1284, 2778, 255);
        p.rect(1200, 2700, 84, 78, 0);
        let mut e = Encoder::new();
        let (z, r) = e.zoom(&p.planes(), Rect::new(1101.0, 2601.0, 900.0, 900.0), 640, 80).unwrap();
        assert_eq!(r, Rect::new(1100.0, 2600.0, 184.0, 178.0));
        assert_eq!((z.width, z.height), (640, 619));
        // a small flat cut is smaller as PNG
        let (z, _) = e.zoom(&p.planes(), Rect::new(0.0, 0.0, 40.0, 40.0), 1280, 80).unwrap();
        assert_eq!((z.width, z.mime), (160, "image/png"));
        for bad in [Rect::new(1284.0, 0.0, 5.0, 5.0), Rect::new(f32::NAN, 0.0, f32::NAN, 1.0), Rect::new(10.0, 10.0, -4.0, 9.0)] {
            assert!(e.zoom(&p.planes(), bad, 640, 80).is_err());
        }
    }

    #[test]
    fn odd_sizes_and_short_planes() {
        let p = Pic::new(101, 77, 128);
        let mut e = Encoder::new();
        assert_eq!(e.image(&p.planes(), 50, 80).unwrap().width, 50);
        assert!(e.zoom(&p.planes(), Rect::new(99.0, 75.0, 2.0, 2.0), 50, 80).is_ok());
        for (w, h) in [(101, 77), (101, 76), (100, 77), (1, 1), (1, 9)] {
            let j = e.image(&Pic::new(w, h, 200).planes(), 999, 80).unwrap();
            let (px, jw, jh) = capture::jpeg::decode(&j.data, capture::color::Rgb::Rgb).unwrap();
            assert_eq!((jw as usize, jh as usize), (w, h));
            assert!(px.iter().all(|v| v.abs_diff(200) < 4));
        }
        let mut s = p.planes();
        s.v = &s.v[..10];
        assert!(e.image(&s, 50, 80).is_err());
    }

    #[test]
    fn overlay_draws_and_never_leaves_the_picture() {
        let p = Pic::new(642, 1389, 255);
        let el = |id, r| Element { id, kind: ElementKind::Icon, label: String::new(), bounds: r };
        let all = [el(1, Rect::new(200.0, 300.0, 200.0, 100.0)), el(987, Rect::new(-50.0, 1380.0, 9000.0, 90.0)), el(3, Rect::new(640.0, 1388.0, 1.0, 1.0))];
        let mut e = Encoder::new();
        e.overlay(&p.planes(), &all, 1389, 90).unwrap();
        assert_eq!(e.y.px[300 * 642 + 300], RED[0]);
        assert_eq!(e.y.px[350 * 642 + 300], 255);
    }
}
