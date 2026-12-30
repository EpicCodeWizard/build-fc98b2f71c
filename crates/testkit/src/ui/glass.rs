//! What real fingers do, as measured on an iPhone 14 Plus with iOS 26.4.2: nothing while Zoom is off or AssistiveTouch on,
//! and elsewhere under Zoom's window.

use super::*;

/// iOS's slop.
const SLOP: f32 = 10.0;

#[derive(Default)]
pub struct Glass {
    pub(super) down: Vec<(f32, f32)>,
    from: Vec<(f32, f32)>,
    /// How many were down at most since the first came, and when.
    most: usize,
    since: f64,
    /// When three tapped last.
    three: Option<f64>,
    /// How far the Home Screen's page is pushed aside.
    pub(super) pushed: f32,
    /// Gestures by the number of their fingers.
    pub gestures: [u32; 4],
}

impl Ui {
    /// The window's middle and how far it reaches.
    fn window(&self) -> Rect {
        let (w, h) = self.size();
        Rect::new(w * 0.17, h * 0.47, w * 0.83, h * 0.32)
    }

    /// These fingers are down now.
    pub fn fingers(&mut self, at: &[(f32, f32)]) {
        if !self.zoom || self.assistive || !self.display_on {
            return;
        }
        let (r, mid) = (self.window(), self.window().centre());
        let bent = self.magnified;
        let at: Vec<_> = at.iter().map(|p| if bent && r.has(p.0, p.1) { ((p.0 + mid.0) / 2.0, (p.1 + mid.1) / 2.0) } else { *p }).collect();
        let was = std::mem::replace(&mut self.glass.down, at.clone());
        if was.is_empty() && !at.is_empty() {
            (self.glass.from, self.glass.most, self.glass.since) = (at.clone(), 0, self.now);
        }
        if at.len() > self.glass.most {
            (self.glass.most, self.glass.from) = (at.len(), at.clone());
            if at.len() == 2 {
                // it was no tap and no drag
                self.drag = None;
            }
        }
        match (self.glass.most, at.len()) {
            (_, 0) if was.is_empty() => {}
            (n, 0) => {
                self.glass.gestures[n.min(3)] += 1;
                self.glass.pushed = 0.0;
                if n == 1 {
                    self.up();
                } else if n == 2 {
                    if let Some(own) = self.own_page() {
                        own.pinched();
                    }
                } else if n == 3 && self.now - self.glass.since < 0.3 {
                    if self.glass.three.take().is_some_and(|t| self.now - t < 0.5) {
                        self.magnified = !self.magnified || self.stuck_window;
                    } else {
                        self.glass.three = Some(self.now);
                    }
                }
            }
            (1, 1) if was.is_empty() => self.down(at[0]),
            (1, 1) => {
                let dx = at[0].0 - self.glass.from[0].0;
                if self.place == Place::Home {
                    self.glass.pushed = if dx.abs() > SLOP { dx - SLOP * dx.signum() } else { 0.0 };
                }
                self.drag_to(at[0]);
            }
            (2, 2) => {
                let f = &self.glass.from;
                let mid = |a: (f32, f32), b: (f32, f32)| ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
                let way = |a: (f32, f32), b: (f32, f32)| (b.0 - a.0, b.1 - a.1);
                let (a, b) = (way(f[0], f[1]), way(at[0], at[1]));
                let scale = b.0.hypot(b.1) / a.0.hypot(a.1).max(1.0);
                let degrees = (b.1.atan2(b.0) - a.1.atan2(a.0)).to_degrees();
                let degrees = (degrees + 540.0).rem_euclid(360.0) - 180.0;
                let (about, to) = (mid(f[0], f[1]), mid(at[0], at[1]));
                if let Some(own) = self.own_page() {
                    own.pinch(about, to, scale, degrees);
                }
            }
            _ => {}
        }
    }

    pub fn gestures(&self) -> [u32; 4] {
        self.glass.gestures
    }
}
