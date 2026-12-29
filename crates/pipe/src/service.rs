//! What the observer implements and the pipe server calls.

use std::sync::Arc;

use proto::wire::{Call, Image};
use proto::PhoneInfo;

/// One connected shim. `id` is never reused within an observer.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Client {
    pub id: u64,
    /// The MCP client's own name, such as `claude-code`.
    pub name: String,
    pub pid: u32,
}

/// `body` is the tool's structured result; images leave through shared memory.
#[derive(Clone, Debug, Default)]
pub struct Answer {
    pub body: serde_json::Value,
    pub images: Vec<Image<Arc<[u8]>>>,
}

impl Answer {
    /// Body only, no image.
    pub fn json(body: &impl serde::Serialize) -> proto::Result<Answer> {
        let body = serde_json::to_value(body).map_err(|e| proto::Error::new(proto::Code::Internal, format!("cannot encode the result: {e}")))?;
        Ok(Answer { body, images: Vec::new() })
    }
}

/// What the idle timer looks at. Must be cheap: read about once a second.
#[derive(Clone, Debug, Default)]
pub struct Status {
    pub phones: Vec<PhoneInfo>,
    pub paused: bool,
    /// Work that must outlive its client, such as a recording: no idle exit meanwhile.
    pub busy: bool,
}

pub trait Service: Send + Sync {
    /// Runs one tool call on its own thread; calls from one or many clients may overlap.
    /// `progress(done, total, note)`. Poll `cancelled` between actions: it also turns true when
    /// the client is gone.
    fn call(&self, client: &Client, call: Call, progress: &dyn Fn(f64, f64, String), cancelled: &dyn Fn() -> bool) -> proto::Result<Answer>;
    /// Release its lease and any input it holds. Its running calls see `cancelled`.
    fn client_gone(&self, client: &Client);
    /// Last call before the process exits: finish or cancel the batch, release input, stop
    /// capture, give the phone back to Apple's driver. May be called twice.
    fn retire(&self);
    /// The process was told to stop: from now on nothing more is sent to a phone, and all input is released. Running calls
    /// see `cancelled` too, and say how far they got. `retire` follows.
    fn stopping(&self) {}
    /// `stop --finish`: the step that runs may end, but nothing is repeated or waited for in it, and no other one begins.
    fn finishing(&self) {}
    /// `iphone-mcp pause` and `resume`: takes effect at once and releases all input.
    fn paused(&self, on: bool);
    fn status(&self) -> Status;
}
