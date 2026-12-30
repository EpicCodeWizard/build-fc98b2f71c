//! Apple Media Service: what plays on the phone, and separate commands to play and to pause it.
//!
//! Off unless [`crate::inbox::Options::media`] is set: nobody has seen it work yet beside our keyboard, mice and
//! notifications. [`player`] says what keeps music from starting by accident.

pub mod gatt;
pub mod player;
pub mod wire;
