use std::sync::{mpsc, Mutex, TryLockError};
use std::time::Duration;

use ::windows::core::{Interface, HSTRING};
use ::windows::Globalization::Language;
use ::windows::Graphics::Imaging::{BitmapAlphaMode, BitmapBufferAccessMode, BitmapPixelFormat, SoftwareBitmap};
use ::windows::Media::Ocr::{OcrEngine, OcrResult};
use ::windows::Win32::System::WinRT::IMemoryBufferByteAccess;
use fast_image_resize::Resizer;

use super::crop::{bands, Band};
use super::{split_row, Ocr, TextLine, Word};
use crate::plane::Plane;
use crate::{point_scale, reading_order, Planes, Rect};

/// `Windows.Media.Ocr`: part of Windows, no download. On 62 made-up screens it found 98.9% of the
/// labels, against 99.2% for PP-OCRv6 tiny at many times the time. It never reads colon-separated hex
/// (a MAC address) or a single 0 on its own.
pub struct WindowsOcr {
    /// One per band.
    engines: Vec<OcrEngine>,
    /// Held during a read: an engine fails when asked again before it is done.
    busy: Mutex<()>,
    /// The longest side it takes.
    most: usize,
    tune: Tune,
}

/// Rows added under every crop, with a dashed line in them. On a sparse crop the engine sees a slant
/// of up to 8 degrees that isn't there, turns the picture and loses text; the line keeps it level.
/// Took recall from 98.2 to 98.9%.
const RULER: usize = 24;

/// Found by measuring, see `examples/ocr.rs --sweep`. Reading dark crops inverted changed nothing.
#[doc(hidden)]
#[derive(Clone, Copy, Debug)]
pub struct Tune {
    pub bands: usize,
    /// Pixels per point the engine gets, 0 for the phone's own. More didn't help small areas either.
    pub density: f32,
}

impl WindowsOcr {
    /// `languages` in order of preference (`en-US`). Falls back to the user's profile languages.
    pub fn new(languages: &[&str]) -> Result<WindowsOcr, String> {
        let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
        // the user keeps a core
        Self::tuned(languages, Tune { bands: cores.saturating_sub(1).clamp(1, 8), density: 2.0 })
    }

    #[doc(hidden)]
    pub fn tuned(languages: &[&str], tune: Tune) -> Result<WindowsOcr, String> {
        let err = |e: ::windows::core::Error| format!("Windows text recognition: {e}");
        let make = || -> ::windows::core::Result<OcrEngine> {
            for l in languages {
                // a tag Windows doesn't know is no reason to go without
                let Ok(l) = Language::CreateLanguage(&HSTRING::from(*l)) else { continue };
                if OcrEngine::IsLanguageSupported(&l)? {
                    return OcrEngine::TryCreateFromLanguage(&l);
                }
            }
            OcrEngine::TryCreateFromUserProfileLanguages()
        };
        let engines = (0..tune.bands.max(1)).map(|_| make()).collect::<Result<Vec<_>, _>>().map_err(err)?;
        let most = (OcrEngine::MaxImageDimension().map_err(err)? as usize).max(1000);
        let ocr = WindowsOcr { engines, busy: Mutex::new(()), most, tune };
        // the first read loads the model
        let blank = vec![255u8; 200 * 64];
        for e in &ocr.engines {
            ocr.begin(e, &Plane::new(&blank, 200, 200, 64).expect("sized"), 1.0).and_then(|op| op.join()).map_err(err)?;
        }
        Ok(ocr)
    }

    fn begin(&self, engine: &OcrEngine, p: &Plane, k: f32) -> ::windows::core::Result<::windows_future::IAsyncOperation<OcrResult>> {
        let ((w, h), (fw, fh)) = (scaled(p.w, p.h, k), padded(p.w, p.h, k));
        let mut px = Vec::new();
        p.scale(&mut Resizer::new(), w, h, &mut px).map_err(|e| ::windows::core::Error::new(::windows::Win32::Foundation::E_FAIL, e))?;
        let bmp = SoftwareBitmap::CreateWithAlpha(BitmapPixelFormat::Gray8, fw as i32, fh as i32, BitmapAlphaMode::Ignore)?;
        {
            let buf = bmp.LockBuffer(BitmapBufferAccessMode::Write)?;
            let d = buf.GetPlaneDescription(0)?;
            let reference = buf.CreateReference()?;
            let access: IMemoryBufferByteAccess = reference.cast()?;
            let (mut at, mut len) = (std::ptr::null_mut(), 0u32);
            // SAFETY: the reference keeps the memory alive until it is closed below
            let out = unsafe {
                access.GetBuffer(&mut at, &mut len)?;
                std::slice::from_raw_parts_mut(at, len as usize)
            };
            let stride = d.Stride.max(0) as usize;
            let pad = px[0];
            for (y, row) in out.get_mut(d.StartIndex.max(0) as usize..).unwrap_or_default().chunks_mut(stride.max(1)).take(fh).enumerate() {
                let n = fw.min(row.len());
                row[..n].fill(pad);
                if y < h && w <= n {
                    row[..w].copy_from_slice(&px[y * w..][..w]);
                } else if (fh - 14..fh - 10).contains(&y) {
                    row[..n].chunks_mut(16).step_by(2).for_each(|d| d.fill(pad ^ 0x80));
                }
            }
            reference.Close()?;
            buf.Close()?;
        }
        engine.RecognizeAsync(&bmp)
    }
}

fn scaled(w: usize, h: usize, k: f32) -> (usize, usize) {
    let f = |v: usize| ((v as f32 * k).round() as usize).max(1);
    (f(w), f(h))
}

/// What the engine gets. It refuses pictures under 40 pixels a side.
fn padded(w: usize, h: usize, k: f32) -> (usize, usize) {
    let (w, h) = scaled(w, h, k);
    (w.max(48), h.max(48) + RULER)
}

impl Ocr for WindowsOcr {
    fn read(&self, p: &Planes, area: Option<Rect>) -> Vec<TextLine> {
        self.read_unless(p, area, &|| false).unwrap_or_default()
    }

    fn read_unless(&self, p: &Planes, area: Option<Rect>, cancelled: &dyn Fn() -> bool) -> Option<Vec<TextLine>> {
        let whole = Rect::new(0.0, 0.0, p.width as f32, p.height as f32);
        let Some(luma) = Plane::luma(p) else { return Some(Vec::new()) };
        let Some((x0, y0, w, h)) = area.unwrap_or(whole).pixels(luma.w, luma.h) else { return Some(Vec::new()) };
        let luma = luma.crop(x0, y0, w, h)?;
        let scale = point_scale(p.width, p.height);
        let k = if self.tune.density > 0.0 { self.tune.density / scale } else { 1.0 };
        let list = bands(&luma, self.engines.len(), scale);
        let longest = list.iter().map(|b| b.h.max(w)).max().unwrap_or(1);
        let k = k.min((self.most - 2 * RULER) as f32 / longest as f32);
        let (tx, rx) = mpsc::channel();
        let _busy = loop {
            match self.busy.try_lock() {
                Ok(g) => break g,
                Err(TryLockError::Poisoned(g)) => break g.into_inner(),
                Err(TryLockError::WouldBlock) if cancelled() => return None,
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(1)),
            }
        };
        let mut ops = Vec::with_capacity(list.len());
        let mut failed = false;
        for (i, (b, e)) in list.iter().zip(&self.engines).enumerate() {
            failed |= cancelled();
            if failed {
                break;
            }
            let op = luma.crop(0, b.y, w, b.h).and_then(|part| self.begin(e, &part, k).ok());
            let tx = tx.clone();
            match op {
                Some(op) if op.when(move |r| drop(tx.send((i, r)))).is_ok() => ops.push(op),
                _ => failed = true,
            }
        }
        drop(tx);
        let mut lines = Vec::new();
        let mut left = ops.len();
        let mut stopped = false;
        // even a cancelled engine has to finish before it can be used again
        while left > 0 {
            if !stopped && (failed || cancelled()) {
                (stopped, failed) = (true, true);
                ops.iter().for_each(|op| drop(op.Cancel()));
            }
            match rx.recv_timeout(Duration::from_millis(2)) {
                Ok((i, r)) => {
                    left -= 1;
                    failed |= stopped || r.and_then(|r| collect(&r, &list[i], k, scale, (x0 as f32, y0 as f32), &mut lines)).is_err();
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    failed = true;
                    break;
                }
            }
        }
        if failed {
            return None;
        }
        dedupe(&mut lines);
        reading_order(&mut lines);
        Some(lines)
    }
}

fn collect(r: &OcrResult, b: &Band, k: f32, near: f32, origin: (f32, f32), out: &mut Vec<TextLine>) -> ::windows::core::Result<()> {
    // the engine may straighten the crop first, and then gives places in the turned one
    let turn = r.TextAngle().and_then(|a| a.Value()).unwrap_or(0.0).to_radians() as f32;
    let (sin, cos) = turn.sin_cos();
    let (fw, fh) = padded(b.w, b.h, k);
    let mid = (fw as f32 / 2.0 / k, fh as f32 / 2.0 / k);
    for l in r.Lines()? {
        let mut words = Vec::new();
        for w in l.Words()? {
            let (t, r) = (w.Text()?.to_string_lossy(), w.BoundingRect()?);
            let mut bounds = Rect::new(r.X / k, r.Y / k, r.Width / k, r.Height / k);
            if turn != 0.0 {
                let (dx, dy) = (bounds.center().0 - mid.0, bounds.center().1 - mid.1);
                bounds.x = mid.0 + dx * cos - dy * sin - bounds.w / 2.0;
                bounds.y = mid.1 + dx * sin + dy * cos - bounds.h / 2.0;
            }
            words.push(Word { text: t, bounds });
        }
        let y = words.iter().fold(Rect::default(), |u, w| u.union(&w.bounds));
        if y.y > b.h as f32 {
            continue;
        }
        // sliced by the cut: the neighbour band has it whole
        if (b.torn_top && y.y < near) || (b.torn_bottom && y.bottom() > b.h as f32 - near) {
            continue;
        }
        for w in &mut words {
            w.bounds.x += origin.0;
            w.bounds.y += origin.1 + b.y as f32;
        }
        split_row(words, out);
    }
    Ok(())
}

/// Lines two overlapping bands both read.
fn dedupe(v: &mut Vec<TextLine>) {
    let mut i = 0;
    while i < v.len() {
        let b = v[i].bounds;
        let twice = v[..i].iter().any(|o| o.bounds.intersect(&b).area() > 0.5 * o.bounds.area().min(b.area()));
        if twice {
            v.swap_remove(i);
        } else {
            i += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synth::Pic;

    #[test]
    fn unknown_languages_fall_back() {
        // no recogniser at all is possible on a stripped Windows; a bad tag must not be the reason
        assert_eq!(WindowsOcr::new(&["not a tag", "xx-XX"]).is_ok(), WindowsOcr::new(&[]).is_ok());
    }

    #[test]
    fn tiny_and_broken_input() {
        let Ok(o) = WindowsOcr::new(&["en-US"]) else { return };
        let p = Pic::new(9, 7, 0);
        assert!(o.read(&p.planes(), None).is_empty());
        assert!(o.read(&p.planes(), Some(Rect::new(50.0, 0.0, 9.0, 9.0))).is_empty());
        let mut s = p.planes();
        s.y = &s.y[..5];
        assert!(o.read(&s, None).is_empty());
        assert!(o.read_unless(&Pic::new(600, 900, 255).planes(), None, &|| true).is_none());
    }
}
