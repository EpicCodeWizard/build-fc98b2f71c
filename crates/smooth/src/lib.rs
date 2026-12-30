//! Turns bursty input into reports a phone can follow: [`IosScroller`] and [`Scroller`] for wheel
//! and pan, [`finger`] for scrolling by touch, [`KeyStream`] for keys. Pure logic: time comes in as a parameter, nothing allocates per event.
//!
//! Pacing is the caller's: ask for one report per connection event, send it, and ask again once
//! the link has taken it. A report that waits in the Bluetooth stack can no longer be smoothed.

//!
//! iOS takes the distance of a wheel scroll from the spacing of the reports: use [`IosScroller`] for
//! an iPhone. [`Scroller`] is for a host where it is the sum of the values; its API is unchanged.

#![forbid(unsafe_code)]

pub mod finger;
pub mod ios;
pub mod keys;
pub mod scroll;

pub use ios::IosScroller;
pub use keys::{Full, KeyConfig, KeyReport, KeyStream, Shortcut, WINDOWS_TO_IOS};
pub use scroll::{Scroll, ScrollConfig, Scroller};

/// Microseconds on any monotonic clock.
pub type Micros = u64;
