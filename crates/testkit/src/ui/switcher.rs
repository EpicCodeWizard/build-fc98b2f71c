//! The app switcher.

use super::*;

/// From one card of the switcher to the next, as a part of the width.
pub(super) const CARDS: f32 = 0.6;

impl Ui {
    pub fn switcher(&mut self) {
        if !self.locked() {
            self.place = Place::Switcher;
            // measured: the card of the app that was in front stands at 0.9 of the width
            self.fan = if self.recent.len() > 1 { self.size().0 as f64 * 0.4 } else { 0.0 };
            self.begin(Move::Fade);
        }
    }

    /// A card of the switcher: each lies over the older one to its left.
    pub(super) fn card(&self, i: usize) -> Rect {
        let (w, h) = self.size();
        // measured: 0.68 of the screen, its middle at 0.49
        Rect::new(w * 0.16 - i as f32 * w * CARDS + self.fan as f32, h * 0.15, w * 0.68, h * 0.68)
    }
}
