//! What the observer needs from a phone, as blocking traits. `capture`, `input`, `bt` and `device`
//! implement them for a real phone, `testkit` for a simulated one.

mod fingers;
mod inspect;
mod live;
mod messages;
mod private;
mod recording;
mod turn;

use std::sync::Arc;
use std::time::{Duration, Instant};

pub use capture::Planes;
pub use fingers::*;
pub use inspect::*;
pub use live::*;
pub use messages::*;
pub use private::*;
pub use recording::*;
pub use turn::*;
use proto::*;

/// One decoded picture. Native size, in the orientation the phone sent it unless it says otherwise.
pub trait Picture: Send + Sync {
    /// Grows by one per picture for as long as the observer runs, across capture restarts.
    fn id(&self) -> u64;
    fn at(&self) -> Instant;
    fn planes(&self) -> Planes<'_>;
    /// Luma at 1/8 size, made in the decode pass: `(pixels, width, height)`, no padding.
    fn thumb(&self) -> (&[u8], usize, usize);
    /// The phone sent it upright although the app in it lies on its side, and it was turned by this many quarters, 1 or 3.
    fn turned(&self) -> u8 {
        0
    }
    /// The one that was turned.
    fn original(&self) -> Option<Frame> {
        None
    }
}
pub type Frame = Arc<dyn Picture>;

/// A small luma picture, 1/8 of the frame, kept for 5 s.
#[derive(Debug)]
pub struct Small {
    pub id: u64,
    /// When its last byte came from the phone.
    pub at: Instant,
    pub width: usize,
    pub height: usize,
    pub luma: Vec<u8>,
}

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
    /// Every picture after this one as a small one, oldest first. If the first one isn't the next, some are gone: they are kept for
    /// 5 s, and not over a new start of the capture.
    fn small(&self, after: u64) -> Vec<Arc<Small>>;
    fn record_start(&self, to: &std::path::Path, audio: bool) -> Result<()>;
    /// The file and its length in seconds.
    fn record_stop(&self) -> Result<(std::path::PathBuf, f64)>;
    /// Seconds so far.
    fn recording(&self) -> Option<f64>;
    /// Apple's demo status bar or the phone's real one. A running capture starts anew for it.
    fn demo_bar(&self, on: bool) -> Result<()>;
    fn stop(&self);
}

/// A place on the picture as fractions of its width and height, from the top left.
pub type Point = (f64, f64);

/// What somebody who watches a text being typed wants next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Typing {
    GoOn,
    /// The pointer goes a little aside and back, with no key down, and the same is asked again.
    ShowPointer,
}

/// Pointer and keyboard of one phone. Every call returns once the phone's radio took the last
/// report, not when the screen reacted. Everything held is released on drop, on error, and after
/// 10 s by a watchdog.
pub trait Hands: Fingers + Live {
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
    /// The same, and `watch` is told after each character but the last how many are out for certain. The next one waits for
    /// its answer; an error ends the typing there, with every key up.
    fn text_watched(&self, s: &str, watch: &mut dyn FnMut(usize) -> Result<Typing>) -> Result<()>;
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

/// What the phone tells by itself about its lock and its display. It says that something changed, never to what.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    /// From now on changes are told. Comes again after each break, and what changed in the break was not told.
    Listening,
    Lock,
    Display,
}

/// The two settings of the phone that a PC may turn on and off for this program, each after a yes of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Switch {
    /// iOS shows a PC's pointer only through it.
    AssistiveTouch,
    /// iOS is said to take a PC's touch screen only while it is on.
    Zoom,
}

/// Device services over USB. Reconnects by itself: a capture restart drops every connection.
pub trait Device: Inspect {
    fn facts(&self) -> Result<Facts>;
    /// Whether the phone says it is locked, asked now. None: it doesn't tell. False with the display off is possible: a
    /// phone without a passcode is never locked in this sense.
    fn locked(&self) -> Result<Option<bool>> {
        Ok(self.facts()?.locked)
    }
    /// Passes notices until `stop` returns true.
    fn lock_notices(&self, _on: &mut dyn FnMut(Notice), _stop: &dyn Fn() -> bool) -> Result<()> {
        Err(Error::new(Code::DeviceError, "This phone doesn't tell when it locks"))
    }
    fn battery(&self) -> Result<Battery>;
    fn storage(&self) -> Result<Storage>;
    /// Quarter turns clockwise from portrait.
    fn orientation(&self) -> Result<u8>;
    /// How a switch stands, as the phone says it. None: it doesn't say.
    fn switch(&self, which: Switch) -> Result<Option<bool>>;
    /// Only with the user's yes, and only over the cable. Zoom is refused if the phone says that it would enlarge.
    fn set_switch(&self, which: Switch, on: bool) -> Result<()>;
    fn apps(&self, system: bool) -> Result<Vec<AppInfo>>;
    /// `stop` ends it with `cancelled` as long as the phone hasn't begun to install, and nothing is left on the phone then.
    fn install(&self, ipa: &std::path::Path, progress: &dyn Fn(u32), stop: &dyn Fn() -> bool) -> Result<()>;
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
    /// `stop` ends it with `cancelled`. A half file is taken away again; if that fails, the error says where it lies.
    fn push(&self, app: Option<&str>, from: &std::path::Path, path: &str, stop: &dyn Fn() -> bool) -> Result<u64>;
    fn delete(&self, app: Option<&str>, path: &str) -> Result<()>;
    fn reboot(&self) -> Result<()>;
    fn shut_down(&self) -> Result<()>;
    fn sleep(&self) -> Result<()>;
    fn post(&self, name: &str) -> Result<()>;
}
