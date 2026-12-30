//! Everything that crosses the pipe between the shim and the observer. Pure types: no I/O, no
//! Windows. The MCP schemas are generated from the argument types, so doc comments here are what
//! the agent reads.

pub mod action;
mod activity;
pub mod approve;
pub mod error;
pub mod item;
mod planned;
pub mod tested;
pub mod tool;
pub mod wire;

pub use action::*;
pub use activity::Activity;
pub use error::*;
pub use tool::*;
