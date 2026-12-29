//! What the observer needs from a phone, as blocking traits. `capture`, `input`, `bt` and `device`
//! implement them for a real phone, `testkit` for a simulated one.

mod fingers;
mod inspect;
mod messages;
mod private;
mod recording;

use std::sync::Arc;
use std::time::{Duration, Instant};

pub use capture::Planes;
pub use fingers::*;
pub use inspect::*;
pub use messages::*;
pub use private::*;
pub use recording::*;
use proto::*;

/// One decoded picture. Native size, in the orientation the phone sent it.
pub trait Picture: Send + Sync {
    /// Grows by one per picture for as long as the observer runs, across capture restarts.
    fn id(&self) -> u64;
    fn at(&self) -> Instant;
    fn planes(&self) -> Planes<'_>;
    /// Luma at 1/8 size, made in the decode pass: `(pixels, width, height)`, no padding.
    fn thumb(&self) -> (&[u8], usize, usize);
}
pub type Frame = Arc<dyn Picture>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoState {
    Stopped,
    Starting,
    /// Pictures come, or the screen is still (a still screen sends none).
    Live,
    /// The session is up but nothing came since it started.
    NoSignal,
    /// All black: a protected screen, or the display is off.
    Black,
    Lost,
}

pub trait Eyes: Send + Sync {
    /// Starts capture if it is stopped, and keeps it warm from now.
    fn wake(&self) -> Result<()>;
    fn state(&self) -> VideoState;
    /// Never an old one while decoding catches up.
    fn latest(&self) -> Option<Frame>;
    /// The first picture after `id`, or None when none came in time.
    fn newer(&self, id: u64, wait: Duration) -> Option<Frame>;
    /// One of the last few full pictures.
    fn recent(&self, id: u64) -> Option<Frame>;
    fn record_start(&self, to: &std::path::Path, audio: bool) -> Result<()>;
    /// The file and its length in seconds.
    fn record_stop(&self) -> Result<(std::path::PathBuf, f64)>;
    /// Seconds so far.
    fn recording(&self) -> Option<f64>;
    fn stop(&self);
}

/// A place on the picture as fractions of its width and height, from the top left.
pub type Point = (f64, f64);

/// Pointer and keyboard of one phone. Every call returns once the phone's radio took the last
/// report, not when the screen reacted. Everything held is released on drop, on error, and after
/// 10 s by a watchdog.
pub trait Hands: Fingers {
    /// The phone listens to our reports.
    fn ready(&self) -> bool;
    /// Quarter turns from portrait to the picture's orientation, clockwise.
    fn set_rotation(&self, quarter_turns: u8);
    /// Moves the pointer and waits out its glide.
    fn point(&self, p: Point) -> Result<()>;
    /// `count` taps in a row at one place.
    fn tap(&self, p: Point, count: u32) -> Result<()>;
    fn press(&self, p: Point) -> Result<()>;
    fn release(&self) -> Result<()>;
    fn long_press(&self, p: Point, hold: Duration) -> Result<()>;
    /// Down at the first point, `hold`, through the rest in `took`, stay for `rest`, up.
    /// `rest` zero keeps the speed at release (a flick).
    fn drag(&self, path: &[Point], hold: Duration, took: Duration, rest: Duration) -> Result<()>;
    /// Moves the content by exactly this many points with a finger that starts at `p`; positive
    /// reveals content further right and down. The place has to be content that scrolls: a finger
    /// on a slider or a map moves that. `fling` lets go in motion: faster and only about as far.
    fn scroll(&self, p: Point, dx_pt: f64, dy_pt: f64, fling: bool) -> Result<()>;
    /// A real mouse wheel at a place, for views a finger doesn't scroll and places where a finger
    /// would move something else. Never a drag: it is what is left when `scroll` moved nothing. iOS
    /// accelerates it, so its distance is rough. Positive `down` and `right` reveal content further
    /// down and right.
    fn wheel(&self, p: Point, down: i32, right: i32) -> Result<()>;
    /// The wheel by a distance in points, to within a few percent. It presses nothing, so whatever gets lost on the way
    /// to the phone, no row or switch is touched.
    fn roll(&self, p: Point, dx_pt: f64, dy_pt: f64) -> Result<()>;
    /// The times between the turns of the last `roll`, asked for and real. For measurements.
    fn gaps(&self) -> Vec<(Duration, Duration)> {
        Vec::new()
    }
    /// Out of the way, at an edge.
    fn park(&self) -> Result<()>;
    /// Types with no loss. `untypable_text` lists characters the layout can't make, before typing any.
    fn text(&self, s: &str) -> Result<()>;
    /// `return`, `cmd+a`.
    fn key(&self, chord: &str) -> Result<()>;
    fn home(&self) -> Result<()>;
    fn spotlight(&self) -> Result<()>;
    fn app_switcher(&self) -> Result<()>;
    fn system(&self, item: SystemMenu) -> Result<()>;
    /// The screen didn't answer the last `home`, `spotlight`, `app_switcher` or `system` call: the
    /// next one does it another way, and that way stays. False when every way was tried.
    fn next_way(&self) -> bool {
        false
    }
    /// What a call of "home", "spotlight" or "app_switcher" would use now. Any other name: the function called last.
    fn way(&self, _what: &str) -> Way {
        Way::First
    }
    /// That function goes back to the order that new phones start with.
    fn forget_way(&self, _what: &str) {}
    fn keyboard(&self, mode: KeyboardMode) -> Result<()>;
    /// Releases every key and button now. Safe from any thread, also during another call, which then fails.
    fn release_all(&self);
    /// A pointer move too small to see, to keep the phone awake.
    fn nudge(&self) -> Result<()>;
}

/// How a system function was asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// The one that new phones start with.
    First,
    Key,
    /// A finger. It moves the screen even where it leads nowhere.
    Gesture,
}

#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub name: String,
    pub model: String,
    pub ios: String,
    pub udid: String,
    pub bluetooth_address: Option<String>,
    pub language: Option<String>,
    pub locked: Option<bool>,
    pub time: Option<String>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Battery {
    pub percent: u32,
    pub charging: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Storage {
    pub total: u64,
    pub free: u64,
}

pub struct FileEntry {
    pub name: String,
    pub dir: bool,
    pub size: u64,
    pub modified: Option<String>,
}

/// Device services over USB. Reconnects by itself: a capture restart drops every connection.
pub trait Device: Inspect {
    fn facts(&self) -> Result<Facts>;
    fn battery(&self) -> Result<Battery>;
    fn storage(&self) -> Result<Storage>;
    /// Quarter turns clockwise from portrait.
    fn orientation(&self) -> Result<u8>;
    fn apps(&self, system: bool) -> Result<Vec<AppInfo>>;
    fn install(&self, ipa: &std::path::Path, progress: &dyn Fn(u32)) -> Result<()>;
    fn uninstall(&self, bundle_id: &str) -> Result<()>;
    /// Passes lines that match until `stop` returns true.
    fn syslog(&self, process: Option<&str>, contains: Option<&str>, line: &mut dyn FnMut(String), stop: &dyn Fn() -> bool) -> Result<()>;
    fn crashes(&self) -> Result<Vec<FileEntry>>;
    fn crash_pull(&self, name: &str, to: &std::path::Path) -> Result<u64>;
    /// Returns how many packets, not bytes.
    fn packets(&self, to: &std::path::Path, stop: &dyn Fn() -> bool) -> Result<u64>;
    /// `app` None: the media folder. Otherwise that app's shared documents.
    fn ls(&self, app: Option<&str>, path: &str) -> Result<Vec<FileEntry>>;
    fn pull(&self, app: Option<&str>, path: &str, to: &std::path::Path) -> Result<u64>;
    fn push(&self, app: Option<&str>, from: &std::path::Path, path: &str) -> Result<u64>;
    fn delete(&self, app: Option<&str>, path: &str) -> Result<()>;
    fn reboot(&self) -> Result<()>;
    fn shut_down(&self) -> Result<()>;
    fn sleep(&self) -> Result<()>;
    fn post(&self, name: &str) -> Result<()>;
}
