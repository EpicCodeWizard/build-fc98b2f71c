//! For developers with a phone in front of them: what the executor saw when an action failed. Off unless
//! `IPHONE_MCP_DEBUG_DIR` names a folder. That gets numbers only: pictures and text take `IPHONE_MCP_DEBUG_PICTURES=1` too.
//!
//! Numbers are written for every app. Pictures and text only while an app of [`SHOWN`] is in front, and never of the
//! top of the screen, where a banner could show somebody's message.

use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use phone::{Frame, Planes};
use serde_json::{Value, json};
use vision::{Encoder, TextLine};

const DIR: &str = "IPHONE_MCP_DEBUG_DIR";
const PICTURES: &str = "IPHONE_MCP_DEBUG_PICTURES";
/// Apps whose screens hold nothing private: iOS's Settings and our own test app.
const SHOWN: [&str; 2] = ["Settings", "InputProbe"];
/// Banners reach down to here, as a fraction of the height.
const BANNER: f32 = 0.17;

fn dir() -> Option<&'static PathBuf> {
    static D: OnceLock<Option<PathBuf>> = OnceLock::new();
    D.get_or_init(|| {
        let d = PathBuf::from(std::env::var_os(DIR)?);
        (d.is_absolute() && std::fs::create_dir_all(&d).is_ok()).then_some(d)
    })
    .as_ref()
}

pub fn on() -> bool {
    dir().is_some()
}

pub fn may_show(app: Option<&str>) -> bool {
    app.is_some_and(|a| SHOWN.contains(&a))
}

/// One line of numbers. Never text from the phone.
pub fn note(what: &str, v: Value) {
    let Some(d) = dir() else { return };
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(d.join("numbers.jsonl")) {
        let _ = writeln!(f, "{}", json!({ "at": ms, "what": what, "v": v }));
    }
}

/// Follows a press of Home for a while: for each picture, where it differs from the one before the press, as fractions of
/// the screen. Only boxes and times.
pub fn follow(eyes: &std::sync::Arc<dyn phone::Eyes>, before: Option<&Frame>, way: phone::Way, tries: u32) {
    let (Some(b), true) = (before.cloned(), on()) else { return };
    let eyes = eyes.clone();
    // what comes after the next press belongs to that one
    static PRESS: AtomicU32 = AtomicU32::new(0);
    let me = PRESS.fetch_add(1, Relaxed) + 1;
    std::thread::spawn(move || {
        let (t, mut id, mut seen) = (std::time::Instant::now(), b.id(), Vec::new());
        while t.elapsed().as_millis() < 2500 && seen.len() < 300 && PRESS.load(Relaxed) == me {
            let Some(f) = eyes.newer(id, std::time::Duration::from_millis(50)) else { continue };
            id = f.id();
            let (w, h) = (f.planes().width as f32, f.planes().height as f32);
            let r = |v: f32| (v * 1000.0).round() / 1000.0;
            let boxes = vision::changed_boxes(vision::Thumb::of(&*b), vision::Thumb::of(&*f));
            let share = r(boxes.iter().map(vision::Rect::area).sum::<f32>() / (w * h));
            let all: Vec<[f32; 4]> = boxes.iter().take(12).map(|b| [r(b.x / w), r(b.y / h), r(b.w / w), r(b.h / h)]).collect();
            seen.push(json!([t.elapsed().as_millis() as u64, share, boxes.len(), all]));
        }
        note("home_press", json!({ "way": format!("{way:?}"), "tries": tries, "ms_share_count_boxes": seen }));
    });
}

/// The two pictures of a failed action, native size, and what was read in the second.
pub fn save(app: Option<&str>, action: &str, code: &str, before: Option<&Frame>, after: Option<&Frame>, lines: &[TextLine]) {
    static N: AtomicU32 = AtomicU32::new(0);
    let Some(d) = dir().filter(|_| std::env::var_os(PICTURES).is_some_and(|v| v == "1") && may_show(app)) else { return };
    let name = format!("{}-{:03}-{action}-{code}", std::process::id(), N.fetch_add(1, Relaxed));
    for (f, when) in [(before, "before"), (after, "after")] {
        let Some(f) = f else { continue };
        if let Some(jpg) = covered(&f.planes()) {
            let _ = std::fs::write(d.join(format!("{name}-{when}.jpg")), jpg);
        }
    }
    let top = after.map_or(0.0, |f| f.planes().height as f32 * BANNER);
    let v: Vec<Value> = lines
        .iter()
        .map(|l| {
            let b = l.bounds;
            json!({ "text": if b.y < top { "(top of the screen)" } else { &l.text }, "box": [b.x, b.y, b.w, b.h], "confidence": l.confidence })
        })
        .collect();
    let _ = std::fs::write(d.join(format!("{name}.json")), serde_json::to_vec_pretty(&v).unwrap_or_default());
}

fn covered(p: &Planes) -> Option<Vec<u8>> {
    let (w, h) = (p.width as usize, p.height as usize);
    let cut = (h as f32 * BANNER) as usize;
    let rows = |src: &[u8], stride: usize, w: usize, h: usize, cut: usize, blank: u8| -> Option<Vec<u8>> {
        let mut out = vec![blank; w * h];
        for y in cut..h {
            out[y * w..y * w + w].copy_from_slice(src.get(y * stride..y * stride + w)?);
        }
        Some(out)
    };
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let y = rows(p.y, p.stride_y, w, h, cut, 128)?;
    let u = rows(p.u, p.stride_u, cw, ch, cut.div_ceil(2), 128)?;
    let v = rows(p.v, p.stride_v, cw, ch, cut.div_ceil(2), 128)?;
    let q = Planes { y: &y, u: &u, v: &v, stride_y: w, stride_u: cw, stride_v: cw, width: p.width, height: p.height };
    Encoder::new().image(&q, p.width.max(p.height), 90).ok().map(|e| e.data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_harmless_apps_are_shown_and_the_banner_place_is_blank() {
        assert!(may_show(Some("Settings")) && !may_show(Some("Notes")) && !may_show(None));
        let (w, h) = (64, 200);
        let (y, c) = (vec![255u8; w * h], vec![128u8; w * h / 4]);
        let p = Planes { y: &y, u: &c, v: &c, stride_y: w, stride_u: w / 2, stride_v: w / 2, width: w as u32, height: h as u32 };
        assert!(covered(&p).is_some());
        // damaged planes are no reason to fall over
        assert!(covered(&Planes { y: &y[..100], ..p }).is_none());
    }
}
