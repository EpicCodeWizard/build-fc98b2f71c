//! Recording the screen with limits, and without what nobody may see.
//!
//! No default bodies on purpose: a wrapper that forgets one has to fail to compile.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use proto::Result;

use crate::LastPrivate;

/// Up to when all that came is fine, in QPC ticks.
pub type Sure = Arc<dyn Fn() -> u64 + Send + Sync>;

/// Where a recording ends by itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    pub seconds: u32,
    /// Of the file.
    pub bytes: u64,
    /// That stay free on the disk.
    pub free: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { seconds: 600, bytes: 4 << 30, free: 1 << 30 }
    }
}

/// What to record, and how.
#[derive(Clone, Default)]
pub struct Order {
    pub audio: bool,
    pub limits: Limits,
    /// In a private time the video stands still, and no picture that came in it or shortly before gets into the file, however
    /// late it is handed over. Whoever sends the input that leads to something private has to say so first: a screen that
    /// comes up unannounced is kept out only if it is said within 0.4 s of its first picture, as after 0.45 s pictures are
    /// written. On a busy PC that can be too late. None: everything is recorded.
    pub private: Option<LastPrivate>,
    /// What came later than it says waits in memory. If that is never found fine, it is not in the file.
    pub sure: Option<Sure>,
    /// Moments for a film strip, 2 to 6. 0: none.
    pub film: u8,
}

/// A few moments in one picture.
#[derive(Clone, Debug, PartialEq)]
pub struct Strip {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// Seconds of each moment, left to right, or top to bottom for a phone on its side.
    pub times: Vec<f64>,
    /// Moments before which something private was left out.
    pub after_gap: Vec<usize>,
}

/// What became of a recording.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Recorded {
    pub file: PathBuf,
    pub seconds: f64,
    pub bytes: u64,
    /// From and to, in seconds: something private was on the screen, and the video stands still.
    pub hidden: Vec<(f64, f64)>,
    /// Why it ended before anybody stopped it, in one sentence.
    pub ended: Option<String>,
    pub strip: Option<Strip>,
    /// Somebody took the name meanwhile, and `file` has a number.
    pub renamed: bool,
}

pub trait Recorder: Send + Sync {
    /// Includes the picture on screen now, however long ago it came. Never over an existing file. The file has its name only
    /// once the recording was ended by one of the calls below; if this program dies before, nothing is left.
    fn record(&self, to: &Path, order: Order) -> Result<()>;
    /// Puts the picture on screen now into a running recording, and returns when it is in. A screen that has stood still since
    /// before a private time was over is not in it yet, as the phone sends nothing new.
    fn record_now(&self);
    /// Stops the recording, or says how it ended before.
    fn record_end(&self) -> Result<Recorded>;
    /// Stops it at once, and takes out of the file what came from `at` on, however long ago that is. In QPC ticks. From any thread at any time: a recording that is just being started or stopped is cut or deleted, too, and
    /// then its own caller hears of it. An error if nothing is left, or if it had ended by itself after `at`: then the file
    /// is deleted.
    fn record_end_before(&self, at: u64) -> Result<Recorded>;
}
