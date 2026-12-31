//! Pipe messages. One message: a u32 LE length, then that many bytes of JSON. Images go through a
//! shared-memory section the observer makes per client; the reply names a span in it.

use serde::{Deserialize, Serialize};

use crate::approve::{Place, Question, Settled};
use crate::tool::*;
use crate::{Activity, Error};

/// Raised with any change to these types.
pub const VERSION: u32 = 7;
pub const MAX_MESSAGE: u32 = 16 << 20;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ToObserver {
    Hello { version: u32, build: u64, client: String, pid: u32 },
    Call {
        id: u64,
        call: Call,
        #[serde(default)]
        asks: Asks,
    },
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
    /// From the user's terminal: `Activity` follows for what is done from now on, after the last few lines from before.
    Watch,
    /// `iphone-mcp view`: open the live page. Only the program sends this and never a tool, so no agent's call and nothing
    /// that comes in from outside of this PC can reach the page.
    ///
    /// `control`: with that page the user can take the phone in their own hands. Not for a program that an agent started.
    View { control: bool },
    /// Which questions wait for the user: answered with `Questions`. With `watch`, again after every change, until the connection
    /// closes; while anybody watches, a call that needs a yes waits for it instead of coming back at once.
    Questions { watch: bool },
    /// What the user chose, never an agent. Answered with `Settled`, or with `NotTaken`.
    Answer { id: u64, yes: bool, place: Place },
    /// The program that was told to show a question can't, although it said so: the call comes back with what the user can do
    /// instead.
    NotShown { id: u64 },
}

/// Whether the program behind a call can show the user a question ([`FromObserver::Ask`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Asks {
    #[default]
    No,
    /// While the call waits.
    Now,
    /// Only with an answer: the call comes back at once with [`crate::Code::NeedsApproval`], and is made again with the user's
    /// choice.
    After,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum FromObserver {
    /// `section`: the shared-memory name for this client's images, and its size.
    Welcome { version: u32, build: u64, section: String, section_len: u64 },
    Progress { id: u64, done: f64, total: f64, note: String },
    Reply { id: u64, result: Result<Reply, Error> },
    /// What the user decided is in force, and all input is let go of.
    Decided,
    Activity(Activity),
    /// The page's address, with a key that works once.
    View { address: Result<String, Error> },
    /// Show this to the user. Only to the program whose call it is about, and only if that said it can.
    Ask { call: u64, question: Question },
    /// All that are open, oldest first.
    Questions { open: Vec<Question> },
    /// It is over: take it off the screen. To whoever answered, watches or was asked. `by` for a yes or a no.
    Settled { id: u64, how: Settled, by: Option<Place> },
    /// This answer changed nothing: somebody was faster, its time was over, or this program may not answer. One plain sentence.
    NotTaken { id: u64, why: String },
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
    /// The same without starting anything or moving the pointer: for `iphone-mcp doctor`, and no tool.
    CheckUp { phone: String },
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
