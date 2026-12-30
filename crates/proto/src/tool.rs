//! Arguments and results of every tool.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{Action, Code, Error, Observe, Region};

// phones and setup

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PhoneState {
    Unplugged,
    Plugged,
    Trusted,
    DriverReady,
    Streaming,
    BtAdvertising,
    BtBonded,
    HidReady,
    PointerVerified,
    Ready,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Tri {
    On,
    Off,
    #[default]
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum UsbMode {
    /// Screen and input tools work.
    Control,
    /// iTunes and Apple Devices work.
    Apple,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PhoneInfo {
    /// Pass this as `phone`.
    pub id: String,
    pub name: String,
    pub model: String,
    pub ios: String,
    pub state: PhoneState,
    pub locked: Option<bool>,
    pub notifications: Tri,
    pub usb_mode: Option<UsbMode>,
    /// The client controlling it now.
    pub controlled_by: Option<String>,
    /// What the user has to do next, when not ready.
    pub next_step: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct PhonesArgs {
    /// `text`, once, if you can't view images: default views are then text with positions.
    pub default_view: Option<Observe>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SetupAction {
    /// Do what the PC can, wait up to 25 s for the user's step, then return the next one.
    #[default]
    Next,
    Status,
    /// Use the phone given in `phone`.
    Select,
    /// Fix Bluetooth, starting with what needs no user.
    Repair,
    /// Remove this phone's pairing from this PC. Needs `confirm`.
    Forget,
    /// Mirror the screen over Wi-Fi instead of the cable. Needs `confirm`.
    Wireless,
    /// Stop mirroring over Wi-Fi and use the cable again.
    Cable,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct SetupArgs {
    pub action: SetupAction,
    pub phone: Option<String>,
    /// The user agreed to what the last step asked for.
    pub confirm: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SetupResult {
    pub phone: Option<PhoneInfo>,
    pub ready: bool,
    /// Tell the user this, in your own words.
    pub step: Option<String>,
    /// The PC is already watching for the step to be done: call `next` again right away.
    pub watching: bool,
    /// The step needs the user's yes: call again with `confirm: true` once they agree.
    pub needs_confirm: bool,
    /// What was found or done, short.
    pub notes: Vec<String>,
}

// looking and acting

#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct BatchArgs {
    pub phone: Option<String>,
    pub actions: Vec<Action>,
    /// The one view returned at the end. Default `image`.
    pub observe: Option<Observe>,
    /// Only this area in the last view.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(skip)]
    pub region: Option<Region>,
    /// Lines the phone logs while the steps run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(skip)]
    pub log: Option<LogWish>,
    /// A video of these steps, as an MP4 on this PC.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(skip)]
    pub record_to: Option<String>,
    /// The id of a stopped batch: go on at the step that failed. `actions` replaces that step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(skip)]
    pub resume: Option<String>,
    /// The whole list again and again, until something holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(skip)]
    pub repeat: Option<Repeat>,
}

/// Rounds of a batch.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Repeat {
    /// `text` or `gone`. Looked at before each round, so none is begun if it holds already.
    pub until: crate::Condition,
    /// Rounds at most, 1 to 20.
    pub max: u32,
}

/// What became of them.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Rounds {
    /// Those that ran to their end.
    pub done: u32,
    /// Steps in one round.
    pub steps: usize,
    /// It ended between two rounds: no step of the next one was begun.
    #[serde(default)]
    pub between: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct LogWish {
    pub process: Option<String>,
    pub contains: Option<String>,
    /// Default 40.
    pub max: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Detail {
    #[default]
    Image,
    Text,
    Elements,
    /// The picture at half its size.
    #[schemars(skip)]
    Small,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ScreenArgs {
    pub phone: Option<String>,
    pub detail: Option<Detail>,
    /// Only this area, enlarged from the phone's full resolution.
    pub zoom: Option<Region>,
    /// `text` only: only this area.
    pub region: Option<Region>,
    /// `text` only: add positions.
    pub boxes: bool,
    /// Find this label and return its positions.
    pub find: Option<String>,
    /// Report what changed since this frame.
    pub diff: Option<u64>,
    /// `elements` only: also return the image with numbers drawn on it.
    pub overlay: bool,
    /// Save this area as a template; the result has its id.
    pub save_template: Option<Region>,
    /// Return an image even if nothing changed since the last one.
    pub force: bool,
    /// Apple's demo status bar (9:41, full) on or off. Cable only; capture restarts for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub demo: Option<bool>,
    /// The picture at full size into this file on this PC, and only its path back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(skip)]
    pub save_to: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Line {
    pub text: String,
    /// In pixels of the image size given in the result.
    #[serde(rename = "box")]
    pub bounds: Region,
    pub confidence: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Element {
    pub id: u32,
    /// `text`, `icon`, `switch`, `field` or `button`.
    pub kind: String,
    pub label: String,
    #[serde(rename = "box")]
    pub bounds: Region,
}

/// The one view in a result. Image bytes travel beside it (see [`crate::wire::Reply`]).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct View {
    pub frame_id: u64,
    /// Coordinates in this view, and in the next actions, refer to an image this big.
    pub width: u32,
    pub height: u32,
    /// Nothing changed since the image this client already has.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unchanged: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<Line>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub elements: Vec<Element>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changed: Option<Vec<Region>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    /// One line for the agent, such as a protected screen or a reminder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The file the picture went into.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved_to: Option<String>,
}

/// What became of a step that did not end well.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing was sent.
    NotSent,
    /// Input went out, and it failed: some of it may have been done.
    Sent,
    /// Input went out, and whether it worked can't be told.
    NotConfirmed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Failed {
    pub index: usize,
    /// Input of this step reached the phone, or may have.
    #[serde(default)]
    pub sent: bool,
    #[serde(flatten)]
    pub error: Error,
}

impl Failed {
    pub fn outcome(&self) -> Outcome {
        match (self.sent, self.error.code) {
            (_, Code::NotConfirmed) => Outcome::NotConfirmed,
            (true, _) => Outcome::Sent,
            (false, _) => Outcome::NotSent,
        }
    }
}

/// What a wait, an `expect` or an `assert` with `soft` found.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Checked {
    pub index: usize,
    /// What was asked.
    pub what: String,
    /// None: it can't be told.
    pub ok: Option<bool>,
    /// The line it was found in, or the closest one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<String>,
    /// Where the words are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<Region>,
    /// From the input before it, or from when the wait began. None: an `assert`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_ms: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct TimingMs {
    pub input: f32,
    pub waiting_on_phone: f32,
    pub vision: f32,
    pub encode: f32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct BatchResult {
    pub ok: bool,
    /// Actions done, skipped ones included.
    pub completed: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<Failed>,
    pub ms: f32,
    pub timing_ms: TimingMs,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<View>,
    /// Such as what `verify` found different.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// The bundle ID of the app in front, if it is known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub front: Option<String>,
    /// What each `read` found.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reads: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<Checked>,
    /// For the lines asked for with `log`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub log: Vec<String>,
    /// The video of `record_to`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video: Option<String>,
    /// The id for `resume`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resume: Option<String>,
    /// With `repeat`. Steps are counted on from round to round.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rounds: Option<Rounds>,
}

// device tools

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum AppsCmd {
    /// User apps by default.
    List {
        #[serde(default)]
        system: bool,
        /// Name or bundle ID contains this.
        #[serde(default)]
        query: Option<String>,
        /// Only those that run now.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[schemars(skip)]
        running: bool,
        /// With their sizes, the largest first.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[schemars(skip)]
        sizes: bool,
        /// With the page or folder of the Home Screen.
        #[serde(default, rename = "where", skip_serializing_if = "std::ops::Not::not")]
        #[schemars(skip)]
        place: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[schemars(skip)]
        limit: Option<u32>,
    },
    /// Until this app is installed. By its bundle ID only that app is looked up; a name needs the list of all apps.
    #[schemars(skip)]
    Wait {
        app: String,
        #[serde(default)]
        seconds: Option<u32>,
    },
    /// A signed .ipa on this PC. Needs `confirm: true`.
    Install {
        path: String,
        #[serde(default)]
        confirm: bool,
    },
    /// Needs `confirm: true`.
    /// The user is asked to let a blocked app through for a while.
    #[schemars(skip)]
    Ask {
        app: String,
        reason: String,
    },
    /// One line learned about an app, for a later agent.
    #[schemars(skip)]
    Note {
        app: String,
        text: String,
    },
    Uninstall {
        bundle_id: String,
        #[serde(default)]
        confirm: bool,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct AppInfo {
    pub bundle_id: String,
    pub name: String,
    pub version: String,
    pub system: bool,
    pub file_sharing: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum DeviceCmd {
    Info {
        /// Cycles, capacity and temperature.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[schemars(skip)]
        battery: bool,
        /// UDID and Bluetooth address.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[schemars(skip)]
        ids: bool,
        /// How it is held.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[schemars(skip)]
        orientation: bool,
    },
    /// Copies and installs that go on.
    #[schemars(skip)]
    Jobs,
    /// What the last batch of this client did, for when its answer got lost.
    #[schemars(skip)]
    LastBatch,
    Battery,
    Storage,
    Orientation,
    /// `control` for screen tools; `apple` while the user needs iTunes, Apple Devices, a backup, a sync or a photo import on
    /// this PC. Takes several seconds.
    UsbMode {
        mode: UsbMode,
        /// Switch even during a recording or file transfer, which ends it.
        #[serde(default)]
        force: bool,
        /// The user knows that Windows is about to ask for administrator permission. Only needed when an answer says so.
        #[serde(default)]
        confirm: bool,
    },
    /// Needs `confirm: true`.
    Reboot {
        #[serde(default)]
        confirm: bool,
    },
    /// Needs `confirm: true`.
    ShutDown {
        #[serde(default)]
        confirm: bool,
    },
    Sleep,
    /// Post a Darwin notification. Needs `confirm: true`.
    PostNotification {
        name: String,
        #[serde(default)]
        confirm: bool,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum LogsCmd {
    /// Collect system log lines for a while.
    System {
        /// Default 5, most 60.
        #[serde(default)]
        seconds: Option<u32>,
        #[serde(default)]
        process: Option<String>,
        #[serde(default)]
        contains: Option<String>,
        /// Default 200.
        #[serde(default)]
        max_lines: Option<u32>,
    },
    CrashList {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[schemars(skip)]
        app: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[schemars(skip)]
        limit: Option<u32>,
    },
    /// The newest crash of an app in short.
    #[schemars(skip)]
    Crash {
        app: String,
        /// So many. Default 1.
        #[serde(default)]
        newest: Option<u32>,
    },
    /// Copy one crash report to this PC.
    CrashPull { name: String, to: String },
    /// Capture the phone's network traffic to a .pcap file. Needs `confirm: true`.
    Packets {
        seconds: u32,
        to: String,
        #[serde(default)]
        confirm: bool,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum FilesCmd {
    /// Without `app`: photos and media. With `app`: that app's shared files.
    List {
        #[serde(default)]
        app: Option<String>,
        path: String,
        /// Only the newest so many.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[schemars(skip)]
        newest: Option<u32>,
        /// Only from this day on, `2026-12-27`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[schemars(skip)]
        since: Option<String>,
        /// Only these names; `*` and `?` stand for anything.
        #[serde(default, rename = "match", skip_serializing_if = "Option::is_none")]
        #[schemars(skip)]
        matching: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[schemars(skip)]
        limit: Option<u32>,
    },
    Pull {
        #[serde(default)]
        app: Option<String>,
        path: String,
        to: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[schemars(skip)]
        newest: Option<u32>,
        #[serde(default, rename = "match", skip_serializing_if = "Option::is_none")]
        #[schemars(skip)]
        matching: Option<String>,
        /// The user agreed to copy these photos.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[schemars(skip)]
        confirm: bool,
    },
    /// A file pushed to DCIM may not show up in Photos.
    Push {
        #[serde(default)]
        app: Option<String>,
        from: String,
        path: String,
    },
    /// Needs `confirm: true`.
    Delete {
        #[serde(default)]
        app: Option<String>,
        path: String,
        #[serde(default)]
        confirm: bool,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum RecordCmd {
    /// Record the screen to an MP4.
    Start {
        to: String,
        #[serde(default)]
        audio: bool,
        /// It ends by itself then. Default 600.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[schemars(skip)]
        seconds: Option<u32>,
        /// So many moments of it in one picture when it stops, 2 to 6. They are kept from the start on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[schemars(skip)]
        frames: Option<u8>,
    },
    Stop,
    Status,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum NotificationsCmd {
    /// Without `app`: only how many each app has.
    List {
        /// Name or bundle ID.
        #[serde(default)]
        app: Option<String>,
        #[serde(default)]
        contains: Option<String>,
        /// Default 20.
        #[serde(default)]
        limit: Option<u32>,
    },
    /// Wait for the next new one of `app`.
    Wait {
        #[serde(default)]
        app: Option<String>,
        #[serde(default)]
        contains: Option<String>,
        /// Default 30, most 110.
        #[serde(default)]
        seconds: Option<u32>,
    },
    /// Press its button with exactly this label: its `positive` or `negative`. Needs `confirm: true`.
    Perform {
        id: u32,
        label: String,
        #[serde(default)]
        confirm: bool,
    },
    /// Clear those of `app` with this button. Without `confirm: true`: counts per label.
    #[schemars(skip)]
    Clear {
        app: String,
        #[serde(default)]
        label: Option<String>,
        #[serde(default)]
        confirm: bool,
    },
    /// The newest one-time code of `app`, at most 5 minutes old, or the next to come.
    Code {
        /// Also an older one.
        #[serde(default)]
        any_age: bool,
        /// Its digits too: the user is asked.
        #[serde(default)]
        #[schemars(skip)]
        digits: bool,
        #[serde(default)]
        app: Option<String>,
        #[serde(default)]
        seconds: Option<u32>,
    },
}

/// What plays on the phone.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum MediaCmd {
    Get,
    /// Needs `confirm: true`. `app`: only if this is the app that would play.
    Play {
        #[serde(default)]
        app: Option<String>,
        #[serde(default)]
        confirm: bool,
    },
    Pause,
    /// While it is paused this can start it, and needs `confirm: true`.
    Next {
        #[serde(default)]
        confirm: bool,
    },
    /// As `next`.
    Previous {
        #[serde(default)]
        confirm: bool,
    },
    /// 0 to 1. Louder than half needs `confirm: true`.
    Volume {
        level: f32,
        #[serde(default)]
        confirm: bool,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum ScriptsCmd {
    List,
    /// Keep a batch that ran to its end. Needs `confirm: true`.
    Save {
        name: String,
        /// Of that batch.
        id: String,
        #[serde(default)]
        confirm: bool,
    },
    /// Needs `confirm: true`.
    Delete {
        name: String,
        #[serde(default)]
        confirm: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Notification {
    /// Only valid while the phone stays connected.
    pub id: u32,
    pub app_id: String,
    pub app: String,
    pub title: String,
    pub subtitle: String,
    pub message: String,
    pub date: String,
    pub category: String,
    /// It was there before this PC connected.
    pub pre_existing: bool,
    pub positive: Option<String>,
    pub negative: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Check {
    pub name: String,
    pub ok: bool,
    pub detail: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Diagnosis {
    pub healthy: bool,
    /// The one root cause.
    pub cause: Option<Error>,
    /// The PC can fix it alone: call `setup` with this action.
    pub fix: Option<SetupAction>,
    pub checks: Vec<Check>,
    /// The slowest recent stages: name, p50 ms, p95 ms.
    pub timings: Vec<(String, f32, f32)>,
}
