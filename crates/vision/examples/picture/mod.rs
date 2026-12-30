//! A JPEG or PNG as the capture would give it.

use capture::color::Rgb;
use capture::Planes;

pub struct Picture {
    pub w: usize,
    pub h: usize,
    pub y: Vec<u8>,
    u: Vec<u8>,
    v: Vec<u8>,
}

impl Picture {
    pub fn open(path: &str) -> Result<Picture, String> {
        let data = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
        let (px, w, h) = if data.starts_with(&[0xff, 0xd8]) {
            capture::jpeg::decode(&data, Rgb::Rgb)?
        } else {
            let mut d = png::Decoder::new(std::io::Cursor::new(data));
            d.set_transformations(png::Transformations::normalize_to_color8());
            let mut r = d.read_info().map_err(|e| format!("{path}: {e}"))?;
            let mut b = vec![0; r.output_buffer_size().ok_or("too large")?];
            let i = r.next_frame(&mut b).map_err(|e| format!("{path}: {e}"))?;
            let n = i.color_type.samples();
            // grey stays grey, and a fourth value is opacity
            let px = b[..i.buffer_size()].chunks_exact(n).flat_map(|c| if n < 3 { [c[0]; 3] } else { [c[0], c[1], c[2]] }).collect();
            (px, i.width, i.height)
        };
        let (w, h) = (w as usize, h as usize);
        let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
        let mut p = Picture { w, h, y: vec![0; w * h], u: vec![0; cw * ch], v: vec![0; cw * ch] };
        for r in 0..h {
            for c in 0..w {
                let i = (r * w + c) * 3;
                let [a, b, d] = [px[i] as f32, px[i + 1] as f32, px[i + 2] as f32];
                p.y[r * w + c] = (0.299 * a + 0.587 * b + 0.114 * d).round() as u8;
                p.u[r / 2 * cw + c / 2] = (128.0 - 0.1687 * a - 0.3313 * b + 0.5 * d).round().clamp(0.0, 255.0) as u8;
                p.v[r / 2 * cw + c / 2] = (128.0 + 0.5 * a - 0.4187 * b - 0.0813 * d).round().clamp(0.0, 255.0) as u8;
            }
        }
        Ok(p)
    }
    pub fn planes(&self) -> Planes<'_> {
        let c = self.w.div_ceil(2);
        Planes { y: &self.y, u: &self.u, v: &self.v, stride_y: self.w, stride_u: c, stride_v: c, width: self.w as u32, height: self.h as u32 }
    }
}
