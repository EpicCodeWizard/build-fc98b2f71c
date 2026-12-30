//! A finger that stays down while somebody looks at the picture, and characters past the keyboard. Only for a phone that is
//! known to take this PC's mice: where it lost them, moves arrive with gaps.
//!
//! No default bodies on purpose: a wrapper that forgets one has to fail to compile.

use std::time::Duration;

use proto::Result;

use crate::Point;

/// Which way of the picture the thing moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Across,
    Down,
}

/// What a finger does that would otherwise come up as a tap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Out {
    /// A little along the axis and back: a list, a wheel or a card takes it for the start of a drag, and ends where it was.
    Rub,
    /// Far off across the axis: a slider keeps its value there.
    Aside,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grip {
    pub axis: Axis,
    pub out: Out,
    /// What the thing keeps for itself before it follows, in points. None: as lists do.
    pub slop: Option<f64>,
    /// Points per second on the way, at most. The peak is 1.9 times that. A guess.
    pub speed: f64,
    /// The finger rests this long before it leaves. None: as long as for a list.
    pub rest: Option<Duration>,
}

impl Grip {
    /// Measured on an iPhone, 223 strokes of 4 rows: after a rest under 180 ms 15 of 184 wheels ran on by 9 to 30 rows, after a
    /// longer one none of 39.
    pub fn wheel() -> Grip {
        Grip { axis: Axis::Down, out: Out::Rub, slop: None, speed: 800.0, rest: Some(Duration::from_millis(220)) }
    }

    /// Follows from the first point on. One built on a pan doesn't: [`Hold::followed`] finds out.
    pub fn slider(axis: Axis) -> Grip {
        Grip { axis, out: Out::Aside, slop: Some(0.0), speed: 400.0, rest: None }
    }

    pub fn card(axis: Axis) -> Grip {
        Grip { axis, out: Out::Rub, slop: None, speed: 800.0, rest: None }
    }

    /// Something picked up, that other things make room for.
    pub fn carried() -> Grip {
        Grip { axis: Axis::Down, out: Out::Rub, slop: Some(0.0), speed: 300.0, rest: None }
    }
}

/// What the picture shows of something pressed for long.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seen {
    NotYet,
    Lifted,
    /// A menu came instead.
    Menu,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Carried {
    /// Let go over the goal. Whether it stays there only the picture tells.
    Dropped,
    /// Let go in place, so the menu stays open.
    Menu,
    /// Nothing lifted in time; nothing was moved.
    NotLifted,
}

/// Whether the phone listens to the report for any character.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Characters {
    /// This PC doesn't offer it.
    #[default]
    Off,
    /// Offered, but the phone didn't subscribe: it may still go by the layout it saw when it was paired.
    NotTaken,
    /// Subscribed. Whether anything appears only the screen tells.
    Taken,
}

/// A finger that is down. However it ends, it comes up neither as a tap nor in motion; dropped, it goes back to its start
/// first. Other input fails with `phone_busy` as long as it is there.
pub trait Hold: Send {
    /// From where it was pressed, in points of the picture.
    fn finger(&self) -> (f64, f64);
    /// How long it can still stay down and end well.
    fn left(&self) -> Duration;
    /// Points it can go from here along the axis, towards smaller and larger places.
    fn room(&self) -> (f64, f64);
    /// This far from where it is. Refused, with the finger still down, if there is no room or time.
    fn by(&mut self, dx_pt: f64, dy_pt: f64) -> Result<()>;
    fn to(&mut self, p: Point) -> Result<()>;
    /// The thing gets to this many points from where it was at the start, along the axis: the slop is added.
    fn content(&mut self, pt: f64) -> Result<()>;
    /// Like `content`, but only so far that it can't pass the place while the scale of the thing isn't known. True if it went
    /// all the way; else look, tell `followed`, and go on.
    fn approach(&mut self, pt: f64) -> Result<bool>;
    /// How far the thing really is from its start now. False: nothing followed.
    fn followed(&mut self, content_pt: f64) -> bool;
    fn wait(&self, d: Duration) -> Result<()>;
    /// Up, where the finger is.
    fn lift(self: Box<Self>) -> Result<()>;
    /// Up without any move, even as a tap: for a menu that a long press opened.
    fn lift_still(self: Box<Self>) -> Result<()>;
    /// Nothing followed the finger: up only far from the start.
    fn lift_lost(self: Box<Self>) -> Result<()>;
    /// Back to where it was pressed, then up.
    fn back(self: Box<Self>) -> Result<()>;
}

pub trait Fingers: Send + Sync {
    fn hold(&self, p: Point, grip: Grip) -> Result<Box<dyn Hold>>;
    /// Turns a wheel by whole rows in one stroke, without a fling: as many of `rows` (down the list, or up if negative) as fit
    /// on the screen, at most `most`. `row_pt`: the way of one row, from the picture. `p`: better not the middle row, where a
    /// lost move could open a field. Says how many; look before the next.
    fn rows(&self, p: Point, row_pt: f64, rows: i32, most: u32) -> Result<i32>;
    /// Tap, press again at once, stay for `hold`, then along `path` in `took`, and up without speed: so one finger zooms a map.
    /// The second press comes in time for iOS to count both as one, or it fails with nothing dragged but the place tapped.
    fn tap_then_drag(&self, p: Point, path: &[Point], hold: Duration, took: Duration) -> Result<()>;
    /// Presses until `seen` tells that the thing lifted, for `most` at the longest, then carries it to `to`, stays for `rest`
    /// and lets go. An error of `seen` ends the press, with the thing back at its start.
    fn carry(&self, p: Point, to: Point, most: Duration, rest: Duration, seen: &mut dyn FnMut() -> Result<Seen>) -> Result<Carried>;
    fn characters(&self) -> Characters;
    /// Sends a text as characters, also when the phone hasn't proven that it takes them. Ok says that every report arrived, not
    /// that anything appeared: look, and tell `unicode_works`. Never to be sent again another way in the same action.
    fn try_unicode(&self, s: &str) -> Result<()>;
    /// The same, and `watch` is asked in between as by `text_watched`.
    fn try_unicode_watched(&self, s: &str, watch: &mut dyn FnMut(usize) -> Result<crate::Typing>) -> Result<()>;
    /// Whether they were seen to appear on this phone. None: nobody has looked yet.
    fn unicode_proven(&self) -> Option<bool>;
    /// What the screen showed after `try_unicode`, on this version of iOS. Save the tuning.
    fn unicode_works(&self, ios: &str, yes: bool);
    /// The version the phone runs now: with another one the characters have to be tried anew.
    fn on_ios(&self, ios: &str);
}
