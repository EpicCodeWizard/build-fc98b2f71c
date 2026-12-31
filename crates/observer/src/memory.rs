//! What each client has seen: which image it holds, so coordinates can be turned back and nothing is sent twice.

use std::collections::{HashMap, HashSet, VecDeque};

use phone::Picture;
use proto::{Observe, Region};
use vision::{Element, Rect, Thumb, Tints};

/// From pixels of a returned image to native ones.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Map {
    pub x: f32,
    pub y: f32,
    pub kx: f32,
    pub ky: f32,
}

impl Map {
    /// `area` of the picture shown as a `w` x `h` image.
    pub fn new(area: Rect, w: u32, h: u32) -> Map {
        Map { x: area.x, y: area.y, kx: area.w / w.max(1) as f32, ky: area.h / h.max(1) as f32 }
    }

    pub fn native(&self, p: [f32; 2]) -> (f32, f32) {
        (self.x + p[0] * self.kx, self.y + p[1] * self.ky)
    }

    pub fn native_rect(&self, r: Region) -> Rect {
        let (x, y) = self.native([r[0], r[1]]);
        Rect::new(x, y, r[2] * self.kx, r[3] * self.ky)
    }

    pub fn shown(&self, r: Rect) -> Region {
        [(r.x - self.x) / self.kx, (r.y - self.y) / self.ky, r.w / self.kx, r.h / self.ky].map(f32::round)
    }
}

/// One view a client was given.
#[derive(Clone)]
pub struct Shown {
    pub frame: u64,
    pub map: Map,
    /// It was the whole screen as an image, or what had changed since one.
    pub image: bool,
    /// The whole screen at half size.
    pub small: bool,
    /// Native size.
    pub size: (u32, u32),
    thumb: Vec<u8>,
    tw: usize,
    th: usize,
    pub tints: Tints,
}

impl Shown {
    pub fn new(p: &dyn Picture, map: Map, image: bool) -> Shown {
        let ((t, tw, th), pl) = (p.thumb(), p.planes());
        Shown { frame: p.id(), map, image, small: false, size: (pl.width, pl.height), thumb: t.to_vec(), tw, th, tints: Tints::of(&pl) }
    }

    pub fn at_half(self, small: bool) -> Shown {
        Shown { small, ..self }
    }

    pub fn thumb(&self) -> Thumb<'_> {
        Thumb { px: &self.thumb, width: self.tw, height: self.th }
    }
}

const KEEP: usize = 8;

/// The last whole view a client got, in words too: what `changes` is told against.
#[derive(Clone)]
pub struct Base {
    pub shown: Shown,
    pub lines: std::sync::Arc<Vec<vision::TextLine>>,
    /// Where our pointer stood in that picture.
    pub pointer: Option<(f32, f32)>,
    /// Answers told against it since.
    pub told: u8,
}

/// One client's view of one phone.
#[derive(Clone, Default)]
pub struct Sight {
    shown: VecDeque<Shown>,
    pub elements: Vec<Element>,
    /// The picture `elements` were found in.
    pub elements_of: Option<Shown>,
    /// It has asked for `changes`, so the words of its images are read and kept.
    pub wants_changes: bool,
    pub base: Option<Base>,
}

impl Sight {
    pub fn push(&mut self, s: Shown) {
        if self.shown.len() == KEEP {
            self.shown.pop_front();
        }
        self.shown.push_back(s);
    }

    pub fn last(&self) -> Option<&Shown> {
        self.shown.back()
    }

    pub fn frame(&self, id: u64) -> Option<&Shown> {
        self.shown.iter().rev().find(|s| s.frame == id)
    }

    /// The last whole screen it knows, at whatever size.
    pub fn known(&self) -> Option<&Shown> {
        self.shown.iter().rev().find(|s| s.image || s.small)
    }

    /// The last whole screen it got as an image.
    pub fn image(&self) -> Option<&Shown> {
        self.shown.iter().rev().find(|s| s.image)
    }
}

#[derive(Default)]
pub struct Memory {
    pub default_view: Observe,
    /// It was told that the status bar in the picture is not real.
    pub told_demo: bool,
    pub selected: Option<String>,
    /// Whose memory this is.
    pub who: Option<pipe::Client>,
    /// The phone its last call was about.
    pub last: Option<String>,
    pub sights: HashMap<String, Sight>,
    /// What it was told to do to bring a phone in reach. `next` waits only for a step the user knows of.
    pub told: Option<String>,
    /// What it was last shown that clearing notifications would press, and may now ask the user about.
    pub clearing: Option<Named>,
    /// What it typed into a phone, which no note of its may repeat.
    pub typed: Vec<String>,
    /// The apps whose notes it was told.
    pub noted: HashSet<String>,
    /// The step of its last batch that changed nothing, and on which phone.
    pub dud: Option<(String, proto::Do)>,
    /// The same for a tap that changed nothing though the pointer was seen to get there.
    pub silent: Option<(String, proto::Do)>,
}

/// Of one phone and app: the labels with the ids of the notifications.
pub struct Named {
    pub udid: String,
    pub app: String,
    pub labels: Vec<(String, Vec<u32>)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_pixels_become_native_ones_and_back() {
        let whole = Map::new(Rect::new(0.0, 0.0, 1284.0, 2778.0), 592, 1280);
        let (x, y) = whole.native([296.0, 640.0]);
        assert!((x - 642.0).abs() < 0.01 && (y - 1389.0).abs() < 0.01);
        // a zoomed cut-out
        let cut = Map::new(Rect::new(100.0, 200.0, 300.0, 600.0), 600, 1200);
        assert_eq!(cut.native([10.0, 20.0]), (105.0, 210.0));
        assert_eq!(cut.shown(cut.native_rect([10.0, 20.0, 30.0, 40.0])), [10.0, 20.0, 30.0, 40.0]);
    }
}
