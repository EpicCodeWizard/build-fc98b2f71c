//! The local connection between the shim and the observer: a named pipe for messages
//! ([`proto::wire`]) and one shared-memory section per client for images.
//!
//! Both are readable only from the logon session that made them. Each end has one reader thread;
//! writers share the handle, so a call, its cancel and its progress never wait for each other.

#![deny(unsafe_op_in_unsafe_fn)]

pub mod client;
pub mod family;
pub mod frame;
pub mod hold;
mod ring;
mod section;
pub mod server;
mod service;
pub mod win;

pub use client::{ConnectError, Connection, Event, Hello, connect_or_start};
pub use server::{Server, guarded, is_guarded};
pub use service::*;

/// The observer's pipe in this logon session.
pub fn observer_pipe() -> Result<String, String> {
    observer_pipe_of(winbase::before::NAME)
}

/// The same of the version from before, which had another name.
pub fn observer_pipe_of(name: &str) -> Result<String, String> {
    let sid = win::logon_sid()?;
    // S-1-5-5-X-Y: X-Y names the logon session, as pipe names are shared by the whole PC
    let session = sid.strip_prefix("S-1-5-5-").unwrap_or(&sid);
    Ok(winbase::instance::name(&format!(r"\\.\pipe\{name}.observer.{session}")))
}

/// This exe's build number: its write time in seconds. A newer build replaces an older observer.
pub fn build_id() -> u64 {
    std::env::current_exe()
        .and_then(|p| p.metadata())
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}
