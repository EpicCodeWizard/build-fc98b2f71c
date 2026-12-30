//! Input as it happens, for a person who works the phone from this PC: each move, press and turn of the wheel for itself, as
//! soon as the radio takes it. A gesture that is known from its start to its end belongs to [`crate::Hands`].
//!
//! No default bodies on purpose, as for [`crate::Fingers`].

use proto::Result;

use crate::Point;

/// What is pressed. Another way to the phone that has fingers takes `LEFT` for one that is down.
pub const LEFT: u8 = 1;
pub const RIGHT: u8 = 2;

pub trait Live: Send + Sync {
    /// The pointer goes there, with whatever is pressed. Only the last place counts for whoever is behind: nothing is waited for
    /// but the radio, and right after a release the phone.
    fn live_to(&self, p: Point) -> Result<()>;
    /// Exactly these are down from here on, at `p`. Before a new press the pointer rests there as long as the phone needs.
    fn live_buttons(&self, p: Point, buttons: u8) -> Result<()>;
    /// So much further, in points of the content, added to what is left of before: nothing of the way gets lost. Sends one report
    /// at most. True: more is to come, ask again with nothing added.
    fn live_wheel(&self, p: Point, dx_pt: f64, dy_pt: f64) -> Result<bool>;
    /// Exactly these modifiers and this key are down from here on: HID's bits and usage, 0 for no key. The phone repeats a key by
    /// itself. A key that comes while another is down takes its place.
    fn live_keys(&self, mods: u8, key: u8) -> Result<()>;
    /// Exactly these fingers are on the glass from here on. Each keeps its place in the list from down to up; None is up. Only while
    /// [`crate::Fingers::touches`]. Waits for the link's beat, so no more come than the phone takes.
    fn live_fingers(&self, at: [Option<Point>; 3]) -> Result<()>;
    /// The person is still there: what is down stays down for as long again as anything may.
    fn live_on(&self);
}
