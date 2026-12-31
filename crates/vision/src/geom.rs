/// Pixels per point of a native picture, either way up. Every size in this crate is in points
/// times this. A guess with Display Zoom on, where points are up to a fifth larger.
pub fn point_scale(width: u32, height: u32) -> f32 {
    match width.min(height) {
        // the 12 and 13 mini draw 375 points at 3x and shrink that to their panel
        1080 => 2.88,
        // SE, XR, 11 are 750 and 828 across, 3x phones at least 1125
        s if s < 1000 => 2.0,
        _ => 3.0,
    }
}

/// Why a place doesn't tell which control is meant.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Unclear {
    No(&'static str),
    /// These two are as near to it.
    Two(Rect, Rect),
}

impl Unclear {
    /// A place is read off an image and may be off by this much, in points: what is further away by no more than that is as near.
    pub(crate) const SAME: f32 = 2.0;
}

impl From<&'static str> for Unclear {
    fn from(why: &'static str) -> Unclear {
        Unclear::No(why)
    }
}

impl std::fmt::Display for Unclear {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            Unclear::No(why) => why,
            Unclear::Two(..) => "two are as near to this place",
        })
    }
}

/// How far to shrink a picture to look for shapes: about 1.3 points or less per pixel.
pub(crate) fn shape_step(scale: f32) -> usize {
    if scale < 2.5 { 2 } else { 4 }
}

/// A box in native picture pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
    pub fn area(&self) -> f32 {
        self.w.max(0.0) * self.h.max(0.0)
    }
    /// Also true for NaN sizes.
    pub fn is_empty(&self) -> bool {
        !(self.w > 0.0 && self.h > 0.0)
    }
    pub fn contains(&self, p: (f32, f32)) -> bool {
        p.0 >= self.x && p.0 < self.right() && p.1 >= self.y && p.1 < self.bottom()
    }
    pub fn intersect(&self, o: &Rect) -> Rect {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        Rect::new(x, y, (self.right().min(o.right()) - x).max(0.0), (self.bottom().min(o.bottom()) - y).max(0.0))
    }
    pub fn union(&self, o: &Rect) -> Rect {
        if self.is_empty() {
            return *o;
        }
        if o.is_empty() {
            return *self;
        }
        let (x, y) = (self.x.min(o.x), self.y.min(o.y));
        Rect::new(x, y, self.right().max(o.right()) - x, self.bottom().max(o.bottom()) - y)
    }
    pub fn iou(&self, o: &Rect) -> f32 {
        let i = self.intersect(o).area();
        let u = self.area() + o.area() - i;
        if u > 0.0 { i / u } else { 0.0 }
    }
    /// Grown by `d` on every side.
    pub fn grow(&self, d: f32) -> Rect {
        Rect::new(self.x - d, self.y - d, self.w + 2.0 * d, self.h + 2.0 * d)
    }
    /// Converts between picture and returned-image pixels.
    pub fn scaled(&self, k: f32) -> Rect {
        Rect::new(self.x * k, self.y * k, self.w * k, self.h * k)
    }
    /// The whole pixels it touches inside a `w` x `h` picture: `(x, y, w, h)`, or None if there are none.
    pub(crate) fn pixels(&self, w: usize, h: usize) -> Option<(usize, usize, usize, usize)> {
        // float to int casts saturate and send NaN to 0
        let (x0, y0) = (self.x.floor().max(0.0) as usize, self.y.floor().max(0.0) as usize);
        let (x1, y1) = ((self.right().ceil().max(0.0) as usize).min(w), (self.bottom().ceil().max(0.0) as usize).min(h));
        (x1 > x0 && y1 > y0).then(|| (x0, y0, x1 - x0, y1 - y0))
    }
}

impl From<[f32; 4]> for Rect {
    fn from(r: [f32; 4]) -> Rect {
        Rect::new(r[0], r[1], r[2], r[3])
    }
}

impl From<Rect> for [f32; 4] {
    fn from(r: Rect) -> [f32; 4] {
        [r.x, r.y, r.w, r.h]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_of_real_phones() {
        for (w, h, k) in [(750, 1334, 2.0), (828, 1792, 2.0), (1080, 2340, 2.88), (1125, 2436, 3.0), (1179, 2556, 3.0), (1260, 2736, 3.0), (1320, 2868, 3.0)] {
            assert_eq!((point_scale(w, h), point_scale(h, w)), (k, k));
        }
    }

    #[test]
    fn pixels_clip() {
        assert_eq!(Rect::new(-5.0, 1.5, 10.0, 2.0).pixels(100, 100), Some((0, 1, 5, 3)));
        for r in [Rect::new(100.0, 0.0, 5.0, 5.0), Rect::new(f32::NAN, 0.0, 1.0, f32::NAN), Rect::new(5.0, 5.0, -3.0, 2.0), Rect::default()] {
            assert_eq!(r.pixels(100, 100), None);
        }
        assert_eq!(Rect::new(0.0, 0.0, f32::INFINITY, 1e30).pixels(9, 9), Some((0, 0, 9, 9)));
    }
}
