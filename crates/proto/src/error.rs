//! Stable error codes.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Code {
    ObserverUnavailable,
    NoPhone,
    PhoneNotReady,
    PhoneBusy,
    PhoneLocked,
    /// The phone doesn't say whether it is locked, for now. Try again.
    LockUnknown,
    NotTrusted,
    AdminRequired,
    WrongUsbMode,
    UsbSwitchFailed,
    BluetoothUnavailable,
    BondStale,
    AssistivetouchOff,
    NotificationsOff,
    TargetNotFound,
    AmbiguousTarget,
    StaleFrame,
    WaitTimeout,
    AssertFailed,
    UntypableText,
    ProtectedScreen,
    CaptureLost,
    /// The pointer was moved, and no picture shows it: the newest one may be an old one, so nothing more was sent.
    #[schemars(skip)]
    PictureStalled,
    ControlPaused,
    /// Another program on this PC holds the phone.
    PhoneInUse,
    /// A call or a question came up, so nothing more was sent.
    Interrupted,
    /// A gated action without `confirm: true`, or something this server never does.
    NotPermitted,
    /// It waits for the user's yes, and nothing was sent. The same step again goes on once they gave it.
    #[schemars(skip)]
    NeedsApproval,
    /// The user said no.
    #[schemars(skip)]
    Declined,
    BadRequest,
    Cancelled,
    /// It was sent, and nothing proves that it worked. Never sent again by itself.
    #[schemars(skip)]
    NotConfirmed,
    /// One of the texts in `stop_on` came.
    #[schemars(skip)]
    StoppedOn,
    /// What should prove the action was true before, so nothing was sent.
    #[schemars(skip)]
    AlreadyThere,
    /// A device service failed; `detail` says which.
    DeviceError,
    Internal,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Error {
    pub code: Code,
    /// One plain sentence.
    pub detail: String,
    pub retryable: bool,
    /// Set when a person has to do something: exactly what.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_action: Option<String>,
    /// `target_not_found`: near misses. `ambiguous_target`: the candidates.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub closest: Vec<String>,
    /// The one next step, where the code alone doesn't tell it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn new(code: Code, detail: impl Into<String>) -> Error {
        use Code::*;
        let retryable = matches!(code, ObserverUnavailable | PhoneBusy | StaleFrame | WaitTimeout | CaptureLost | TargetNotFound | DeviceError | LockUnknown | NeedsApproval);
        Error { code, detail: detail.into(), retryable, user_action: None, closest: Vec::new(), next: None }
    }

    /// Nothing was sent.
    pub fn not_built(what: &str) -> Error {
        Error::new(Code::BadRequest, format!("{what} is not built yet. Nothing was sent"))
    }

    pub fn user(mut self, action: impl Into<String>) -> Error {
        self.user_action = Some(action.into());
        self
    }

    pub fn next(mut self, step: impl Into<String>) -> Error {
        self.next = Some(step.into());
        self
    }

    pub fn closest(mut self, v: Vec<String>) -> Error {
        self.closest = v;
        self
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.detail)
    }
}

impl std::error::Error for Error {}
