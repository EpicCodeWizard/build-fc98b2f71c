//! The capture console and its hot-path events.

use logging::console;

pub use logging::frame::{EVENTS, Ev, EvSrc, hot_event};

pub fn verbose() -> bool {
    console::mirror().verbose()
}

pub fn quit() -> bool {
    console::mirror().quit()
}
