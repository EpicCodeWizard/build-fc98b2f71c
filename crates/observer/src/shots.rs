//! Encoded images of recent pictures. Whoever needs one first makes it; a second one waits for the first.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock};

use phone::Frame;
use proto::{Code, Error, Result};
use vision::{Encoded, Encoder, Rect, Thumb};

use crate::lock;
use crate::motion::{Path, changes};

#[derive(Clone)]
pub struct Shot {
    pub width: u32,
    pub height: u32,
    pub mime: &'static str,
    pub data: Arc<[u8]>,
}

impl From<Encoded> for Shot {
    fn from(e: Encoded) -> Shot {
        Shot { width: e.width, height: e.height, mime: e.mime, data: e.data.into() }
    }
}

type Slot = Arc<OnceLock<std::result::Result<Shot, String>>>;

pub struct Shots {
    edge: u32,
    quality: u8,
    recent: Mutex<VecDeque<(u64, Slot)>>,
    encoders: Mutex<Vec<Encoder>>,
}

impl Shots {
    pub fn new(edge: u32, quality: u8) -> Shots {
        Shots { edge, quality, recent: Mutex::default(), encoders: Mutex::default() }
    }

    fn with<R>(&self, f: impl FnOnce(&mut Encoder) -> R) -> R {
        let mut e = lock(&self.encoders).pop().unwrap_or_default();
        let r = f(&mut e);
        lock(&self.encoders).push(e);
        r
    }

    pub fn forget(&self) {
        lock(&self.recent).clear();
    }

    /// The whole picture at the default size.
    pub fn whole(&self, f: &Frame) -> Result<Shot> {
        let slot = {
            let mut v = lock(&self.recent);
            match v.iter().find(|s| s.0 == f.id()) {
                Some(s) => s.1.clone(),
                None => {
                    if v.len() == 4 {
                        v.pop_front();
                    }
                    let s = Slot::default();
                    v.push_back((f.id(), s.clone()));
                    s
                }
            }
        };
        slot.get_or_init(|| self.with(|e| e.image(&f.planes(), self.edge, self.quality)).map(Shot::from)).clone().map_err(broken)
    }

    pub fn zoom(&self, f: &Frame, area: Rect) -> Result<(Shot, Rect)> {
        self.with(|e| e.zoom(&f.planes(), area, self.edge, self.quality)).map(|(e, r)| (e.into(), r)).map_err(broken)
    }

    /// The whole picture at half the default size: a quarter of the tokens. In a test one model still read all text of 11 points.
    pub fn small(&self, f: &Frame) -> Result<Shot> {
        self.with(|e| e.image(&f.planes(), self.edge / 2, self.quality)).map(Shot::from).map_err(broken)
    }

    /// A part at the scale of [`Shots::whole`], or half of that if `small`. Also what was really cut.
    pub fn part(&self, f: &Frame, area: Rect, small: bool) -> Result<(Shot, Rect)> {
        let p = f.planes();
        let area = area.intersect(&Rect::new(0.0, 0.0, p.width as f32, p.height as f32));
        let edge = area.w.max(area.h) * self.edge as f32 / p.width.max(p.height).max(self.edge) as f32 * if small { 0.5 } else { 1.0 };
        self.with(|e| e.zoom(&p, area, edge.round() as u32, self.quality)).map(|(e, r)| (e.into(), r)).map_err(broken)
    }

    /// Every pixel, at a quality that hides nothing.
    pub fn full(&self, f: &Frame) -> Result<Shot> {
        self.with(|e| e.image(&f.planes(), u32::MAX, 95)).map(Shot::from).map_err(broken)
    }

    pub fn overlay(&self, f: &Frame, elements: &[vision::Element]) -> Result<Shot> {
        self.with(|e| e.overlay(&f.planes(), elements, self.edge, self.quality)).map(Shot::from).map_err(broken)
    }
}

/// What to show of a screen to somebody who has an earlier picture of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum News {
    Nothing,
    /// Everything that changed is in here, native pixels.
    Part(Rect),
    /// The whole picture, and why.
    All(&'static str),
}

/// Around a change, so that it can be recognised, in points.
const AROUND: f32 = 16.0;
/// Above this share of the screen a cut saves too little.
const MUCH: f32 = 0.5;

/// `old`: the last picture this client got, and its size. `way`: of our own pointer, which is no change.
pub fn news(old: Option<(Thumb, (u32, u32))>, f: &dyn phone::Picture, way: &Path) -> News {
    let Some((thumb, size)) = old else { return News::All("there is no earlier picture to compare with") };
    let p = f.planes();
    if size != (p.width, p.height) {
        return News::All("the phone was turned");
    }
    let Some(boxes) = changes(thumb, f, way) else { return News::All("the picture has another size") };
    let whole = Rect::new(0.0, 0.0, p.width as f32, p.height as f32);
    let all = boxes.iter().fold(Rect::default(), |a, b| a.union(b));
    if all.is_empty() {
        return News::Nothing;
    }
    let part = all.grow(AROUND * vision::point_scale(p.width, p.height)).intersect(&whole);
    if part.area() > MUCH * whole.area() { News::All("most of it changed") } else { News::Part(part) }
}

fn broken(e: String) -> Error {
    Error::new(Code::Internal, format!("The image could not be made: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    const W: usize = 1284;
    const H: usize = 2778;

    /// White, with grey boxes in native pixels.
    struct Drawn(Vec<u8>, Vec<u8>, (usize, usize));

    impl Drawn {
        fn new((w, h): (usize, usize), boxes: &[(usize, usize, usize, usize)]) -> Arc<Drawn> {
            let mut y = vec![240; w * h];
            for &(bx, by, bw, bh) in boxes {
                (by..by + bh).for_each(|r| y[r * w + bx..][..bw].fill(60));
            }
            let mut d = Drawn(y, Vec::new(), (w, h));
            let mut t = Vec::new();
            vision::make_thumb(&phone::Picture::planes(&d), &mut t);
            d.1 = t;
            Arc::new(d)
        }
    }

    impl phone::Picture for Drawn {
        fn id(&self) -> u64 {
            self.2.0 as u64
        }
        fn at(&self) -> Instant {
            Instant::now()
        }
        fn planes(&self) -> phone::Planes<'_> {
            static GREY: [u8; W * H] = [128; W * H];
            let (w, h) = self.2;
            phone::Planes { y: &self.0, u: &GREY, v: &GREY, stride_y: w, stride_u: w.div_ceil(2), stride_v: w.div_ceil(2), width: w as u32, height: h as u32 }
        }
        fn thumb(&self) -> (&[u8], usize, usize) {
            (&self.1, self.2.0 / 8, self.2.1 / 8)
        }
    }

    fn told(old: &Drawn, new: &Drawn) -> News {
        news(Some((Thumb::of(old), (old.2.0 as u32, old.2.1 as u32))), new, &Path::default())
    }

    #[test]
    fn only_what_changed_or_all_of_it_with_the_reason() {
        let up = (W, H);
        let page = Drawn::new(up, &[(100, 300, 800, 60)]);
        assert_eq!(told(&page, &page), News::Nothing);
        let News::Part(r) = told(&page, &Drawn::new(up, &[(100, 300, 800, 60), (1000, 1200, 120, 80)])) else { panic!() };
        assert!(r.x < 1000.0 && r.right() > 1120.0 && r.y < 1200.0 && r.bottom() > 1280.0 && r.area() < 60_000.0, "{r:?}");
        // two places far apart are one large part
        assert_eq!(told(&page, &Drawn::new(up, &[(100, 300, 800, 60), (0, 200, 100, 80), (1100, 2500, 100, 80)])), News::All("most of it changed"));
        assert_eq!(told(&page, &Drawn::new((H, W), &[])), News::All("the phone was turned"));
        assert!(matches!(news(None, &*page, &Path::default()), News::All(_)));
    }

    #[test]
    fn a_part_keeps_the_scale_of_the_whole_picture_and_small_is_half() {
        let shots = Shots::new(1280, 80);
        let f: Frame = Drawn::new((W, H), &[(100, 300, 800, 60)]);
        let whole = shots.whole(&f).unwrap();
        assert_eq!((whole.width, whole.height), (592, 1280));
        let (part, cut) = shots.part(&f, Rect::new(200.0, 1000.0, 1284.0, 400.0), false).unwrap();
        assert_eq!((cut.x, cut.w), (200.0, 1084.0), "nothing outside the picture");
        assert!((part.width as f32 / cut.w - 592.0 / 1284.0).abs() < 0.003, "{} of {}", part.width, cut.w);
        let (half, _) = shots.part(&f, Rect::new(200.0, 1000.0, 1284.0, 400.0), true).unwrap();
        assert!(half.width.abs_diff(part.width / 2) <= 1);
        let small = shots.small(&f).unwrap();
        assert_eq!((small.width, small.height), (296, 640));
        let full = shots.full(&f).unwrap();
        assert_eq!((full.width, full.height), (W as u32, H as u32));
        // an SE's picture hardly gets smaller
        let se: Frame = Drawn::new((750, 1334), &[]);
        let (part, _) = shots.part(&se, Rect::new(0.0, 0.0, 750.0, 100.0), false).unwrap();
        assert_eq!(part.width, shots.whole(&se).unwrap().width);
    }
}
