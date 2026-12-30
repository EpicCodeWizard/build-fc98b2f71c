//! Decoded pictures to RGB on the CPU (yuvutils-rs, SIMD picked at run time).

use crate::decode::{ColorInfo, Planes};
use yuvutils_rs::{YuvPlanarImage, YuvRange, YuvStandardMatrix};

/// BT.709 unless the stream says BT.601, or says nothing and has fewer than 720 lines.
pub fn matrix_for(c: &ColorInfo, height: u32) -> YuvStandardMatrix {
    if c.matrix == 5 || c.matrix == 6 || (c.matrix == 2 && height != 0 && height < 720) {
        YuvStandardMatrix::Bt601
    } else {
        YuvStandardMatrix::Bt709
    }
}

fn range(c: &ColorInfo) -> YuvRange {
    if c.full_range {
        YuvRange::Full
    } else {
        YuvRange::Limited
    }
}

fn planar<'a>(p: &Planes<'a>) -> YuvPlanarImage<'a, u8> {
    YuvPlanarImage {
        y_plane: p.y,
        y_stride: p.stride_y as u32,
        u_plane: p.u,
        u_stride: p.stride_u as u32,
        v_plane: p.v,
        v_stride: p.stride_v as u32,
        width: p.width,
        height: p.height,
    }
}

/// Output pixel layout of the RGB conversions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rgb {
    /// B, G, R, 255.
    Bgra,
    Rgba,
    Rgb,
    Bgr,
}

impl Rgb {
    pub fn bytes(self) -> usize {
        match self {
            Rgb::Bgra | Rgb::Rgba => 4,
            Rgb::Rgb | Rgb::Bgr => 3,
        }
    }
}

fn i420_rgb(img: &YuvPlanarImage<u8>, c: &ColorInfo, m: YuvStandardMatrix, out: Rgb, dst: &mut [u8], stride: usize) -> Result<(), String> {
    let (r, s) = (range(c), stride as u32);
    match out {
        Rgb::Bgra => yuvutils_rs::yuv420_to_bgra(img, dst, s, r, m),
        Rgb::Rgba => yuvutils_rs::yuv420_to_rgba(img, dst, s, r, m),
        Rgb::Rgb => yuvutils_rs::yuv420_to_rgb(img, dst, s, r, m),
        Rgb::Bgr => yuvutils_rs::yuv420_to_bgr(img, dst, s, r, m),
    }
    .map_err(|e| format!("I420 to {out:?}: {e:?}"))
}

/// I420 (a decoded picture) to packed RGB; `dst` holds `stride * height` bytes. Planar input
/// always runs the 13-bit (Balanced) kernels.
pub fn i420_to_rgb(p: &Planes, c: &ColorInfo, out: Rgb, dst: &mut [u8], stride: usize) -> Result<(), String> {
    i420_rgb(&planar(p), c, matrix_for(c, p.height), out, dst, stride)
}
