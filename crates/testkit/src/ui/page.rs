//! Pages that come with their own state and behaviour, one file each: they take the whole screen of our probe app and get
//! all input that isn't iOS's. A test opens one with [`Ui::show`] and asks it afterwards what happened.

use std::any::Any;

use super::*;

/// Places are points, times seconds since the phone was made.
pub trait Page: Any + Send {
    fn draw(&self, s: &mut Scene, size: (f32, f32), now: f64);
    /// A place that `draw` marked with [`Scene::hit`] was tapped. None: a tap beside all of them.
    fn tap(&mut self, _hit: Option<u32>, _p: (f32, f32), _now: f64) {}
    /// A finger came down; it may become a tap.
    fn down(&mut self, _p: (f32, f32), _now: f64) {}
    /// It moves, held down.
    fn drag(&mut self, _p: (f32, f32), _now: f64) {}
    /// It left after a drag or a long press. A tap comes to `tap` instead.
    fn up(&mut self, _p: (f32, f32), _now: f64) {}
    /// Points to go down and to the right, with the pointer at `p`.
    fn wheel(&mut self, _p: (f32, f32), _down: f64, _right: f64, _now: f64) {}
    fn typed(&mut self, _c: char, _now: f64) {}
    /// False: iOS or the app around it may use this key.
    fn key(&mut self, _chord: &str, _now: f64) -> bool {
        false
    }
    /// Time passed.
    fn advance(&mut self, _now: f64) {}
    /// Light and dark are its own affair, and the phone's mode changes nothing.
    fn own_colours(&self) -> bool {
        false
    }
    /// It moves, or is about to change by itself, so new pictures are needed.
    fn busy(&self, _now: f64) -> bool {
        false
    }
}

impl Ui {
    /// Opens the probe app with this page over everything in it.
    pub fn show(&mut self, p: impl Page) {
        self.page = Some(Box::new(p));
        self.stack = vec!["InputProbe"];
        self.place = Place::App("InputProbe".into());
    }

    /// The page that is shown, to look into or to change.
    pub fn page<P: Page>(&mut self) -> &mut P {
        let p: &mut dyn Any = self.page.as_deref_mut().expect("no page is shown");
        p.downcast_mut().expect("another page is shown")
    }

    /// Only while nothing of iOS lies over it.
    pub(super) fn own_page(&mut self) -> Option<&mut dyn Page> {
        let front = matches!(self.place, Place::App(_)) && self.stack.first() == Some(&"InputProbe") && self.popup.is_none() && self.assist.is_none();
        self.page.as_deref_mut().filter(|_| front)
    }
}

impl Scene {
    /// `Page::tap` gets this number for a tap in `r`. Later ones lie over earlier ones.
    pub fn hit(&mut self, r: Rect, id: u32) {
        self.hits.push((r, Act::Page(id)));
    }
}
