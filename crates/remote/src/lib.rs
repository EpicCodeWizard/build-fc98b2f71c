//! The PC's end of remote access: an MCP client reaches this PC through a small relay, to which only this PC connects,
//! outwards. Nothing on this PC listens to the internet.
//!
//! The relay is not trusted more than needed. It could be taken over, so every call is checked here again: the client's key,
//! size, rate and time. What a call may do is decided by the caller of [`link::run`].

pub mod frame;
pub mod keys;
pub mod link;
mod net;
pub mod register;
pub mod store;

pub use net::Relay;

/// The relay to use when the user names none. The one place where it stands.
pub const RELAY: Option<&str> = Some("https://jabbit-relay-production.up.railway.app");
