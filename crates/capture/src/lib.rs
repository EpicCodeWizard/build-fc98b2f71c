//! The phone's screen: the QuickTime ("Valeria") session over USB, and the CPU decoder that turns
//! its H.264 into I420.

pub mod color;
pub mod decode;
pub mod ingest;
pub mod jpeg;
pub mod log;
pub mod nal;
pub mod options;
pub mod tuning;
pub mod valeria;

#[macro_export]
macro_rules! info { ($($a:tt)*) => { $crate::__logging::info!($crate::__logging::console::mirror(); $($a)*) } }
#[macro_export]
macro_rules! warn { ($($a:tt)*) => { $crate::__logging::warn!($crate::__logging::console::mirror(); $($a)*) } }
#[macro_export]
macro_rules! error { ($($a:tt)*) => { $crate::__logging::error!($crate::__logging::console::mirror(); $($a)*) } }
#[macro_export]
macro_rules! verbose { ($($a:tt)*) => { $crate::__logging::verbose!($crate::__logging::console::mirror(); $($a)*) } }

#[doc(hidden)]
pub use logging as __logging;

pub use ::usb;
pub use decode::{Codec, DecodeOptions, Decoder, Frame, OwnedFrame, Planes};
pub use logging::{frame, qpc, spsc};
pub use winbase::{arena, precise_sleep};
