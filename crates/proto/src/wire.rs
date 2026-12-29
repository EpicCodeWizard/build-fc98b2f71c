//! Pipe messages. One message: a u32 LE length, then that many bytes of JSON. Images go through a
//! shared-memory section the observer makes per client; the reply names a span in it.

use serde::{Deserialize, Serialize};

use crate::tool::*;
use crate::Error;

/// Raised with any change to these types.
pub const VERSION: u32 = 4;
pub const MAX_MESSAGE: u32 = 16 << 20;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ToObserver {
    Hello { version: u32, build: u64, client: String, pid: u32 },
    Call { id: u64, call: Call },
    /// Stops the call with this id between two actions, and releases all input.
    Cancel { id: u64 },
    /// From a newer build: finish the current batch, then exit.
    Retire,
    /// Exit now: running calls end between two reports, with everything let go. One that doesn't know this drops the
    /// connection, so `Retire` goes before it.
    Stop,
    /// The same, but the step that runs may end first. `Stop` follows if that takes too long.
    Finish,
    /// The user paused or resumed control: read again what is written down. It says nothing itself, so nobody can lift a
    /// pause with it.
    Decided,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum FromObserver {
    /// `section`: the shared-memory name for this client's images, and its size.
    Welcome { version: u32, build: u64, section: String, section_len: u64 },
    Progress { id: u64, done: f64, total: f64, note: String },
    Reply { id: u64, result: Result<Reply, Error> },
    /// What the user decided is in force, and all input is let go of.
    Decided,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "tool", content = "args", rename_all = "snake_case")]
pub enum Call {
    Phones(PhonesArgs),
    Setup(SetupArgs),
    Batch(BatchArgs),
    Screen(ScreenArgs),
    Apps { phone: Option<String>, cmd: AppsCmd },
    Notifications { phone: Option<String>, cmd: NotificationsCmd },
    Device { phone: Option<String>, cmd: DeviceCmd },
    Logs { phone: Option<String>, cmd: LogsCmd },
    Files { phone: Option<String>, cmd: FilesCmd },
    Record { phone: Option<String>, cmd: RecordCmd },
    Media { phone: Option<String>, cmd: MediaCmd },
    Scripts { cmd: ScriptsCmd },
    Diagnose { phone: Option<String> },
}

/// `body` is the tool's structured result ([`BatchResult`], [`View`], [`SetupResult`], ...).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Reply {
    pub body: serde_json::Value,
    pub images: Vec<Image<Span>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Image<D> {
    /// `image/jpeg` or `image/png`.
    pub mime: String,
    pub width: u32,
    pub height: u32,
    pub data: D,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    pub offset: u64,
    pub len: u64,
}
