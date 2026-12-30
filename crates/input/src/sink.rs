//! Where reports go. The radio implements this for a phone; tests record what was sent.

use std::time::Duration;

use bt::hid::EncodedReport;
use proto::Result;

pub use phone::Characters;

pub trait Sink: Send + Sync {
    /// Blocks until the radio took the report for this one phone. An error leaves it unknown
    /// whether the phone got it.
    fn send(&self, r: EncodedReport) -> Result<()>;
    /// The phone listens to the keyboard and the pointer.
    fn ready(&self) -> bool;
    /// It is a touch screen just now, and has no mouse.
    fn touches(&self) -> bool {
        false
    }
    fn characters(&self) -> Characters {
        Characters::Off
    }
    /// The link's connection interval now: one report fits in each.
    fn interval(&self) -> Option<Duration>;
    /// Publishes the HID service or takes it away, for every phone on this PC.
    fn attach(&self, on: bool) -> Result<()>;
}
