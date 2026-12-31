//! What a phone can be asked beyond [`crate::Device`], over the same services. Nothing here looks at the screen or sends
//! input. A phone that doesn't offer a service answers with an error that says so in plain words: iOS versions differ.
//!
//! No default bodies on purpose: a wrapper that forgets one has to fail to compile.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use proto::{AppInfo, Error, Result};

pub trait Inspect: Send + Sync {
    /// Everything about the phone in one call. Never fails for a part that is missing: that is named.
    fn overview(&self) -> Result<Overview>;
    fn battery_health(&self) -> Result<BatteryHealth>;
    /// Whether an app's process is there. It says nothing about being in front.
    fn running(&self, bundle_id: &str) -> Result<Running>;
    /// Installed apps that have a process now.
    fn running_apps(&self) -> Result<Vec<RunningApp>>;
    /// Biggest first. Adding up an app's data takes a full phone long, so this ends after `most` with what it has.
    fn app_sizes(&self, most: Duration) -> Result<AppSizes>;
    /// One app by its exact bundle id, without reading the list of the others. None: it isn't there, or iOS hides it.
    fn one_app(&self, bundle_id: &str) -> Result<Option<OneApp>>;
    /// Where apps are in the Home Screen's stored layout, by bundle id. For telling the user, not for finding an icon: pages
    /// can be hidden, and widgets are not counted. An app that isn't listed is in the App Library only, or hidden.
    fn places(&self) -> Result<Vec<(String, Place)>>;
    /// Which app is in front, from now on. All callers share one stream, which ends with the last of them. Open it
    /// before the action it has to prove: there is no history.
    fn front(&self) -> Result<Arc<dyn Front>>;
    /// Collects the log of the steps that follow. The phone answered when this returns, so nothing of the first is missed.
    fn log_steps(&self, filter: LogFilter) -> Result<Box<dyn StepLog>>;
    fn list(&self, ask: &FileAsk) -> Result<Listing>;
    /// Copies into the folder `to`, which is made if it is missing. An error is about all of it; what went wrong with one
    /// file is in the result.
    fn pull_some(&self, ask: &FileAsk, to: &Path, how: &PullHow, stop: &dyn Fn() -> bool) -> Result<Pulled>;
    /// Newest first.
    fn crash_short(&self, ask: &CrashAsk, stop: &dyn Fn() -> bool) -> Result<Vec<CrashShort>>;
}

/// Why the phone's charger does nothing although there is power.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoCharge {
    /// The phone holds its level for now: a charge limit, or optimised charging, which goes on later. Not a fault.
    Held,
    /// Another code, whose meaning isn't known.
    Other(i64),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Overview {
    pub name: Option<String>,
    pub model: Option<String>,
    pub ios: Option<String>,
    pub locked: Option<bool>,
    pub percent: Option<u32>,
    pub charging: Option<bool>,
    /// On power, whether or not it charges.
    pub plugged_in: Option<bool>,
    pub full: Option<bool>,
    /// Only looked for when it is plugged in, not full and not charging.
    pub no_charge: Option<NoCharge>,
    pub total_bytes: Option<u64>,
    /// Free now. Settings may show more, as it counts what iOS could delete.
    /// At this moment.
    pub free_bytes: Option<u64>,
    /// The larger number that iOS gives as available. What it counts isn't documented; perhaps also what iOS can clear.
    pub available_bytes: Option<u64>,
    /// Quarter turns clockwise from portrait. None also when the phone itself doesn't know.
    pub orientation: Option<u8>,
    pub language: Option<String>,
    pub locale: Option<String>,
    pub hours_24: Option<bool>,
    pub time_zone: Option<String>,
    pub time: Option<String>,
    /// They identify the phone: only show them when asked.
    pub udid: String,
    pub bluetooth_address: Option<String>,
    /// Names of the fields above that the phone didn't give.
    pub missing: Vec<&'static str>,
}

/// As the phone reports it. No percentage of health: Settings computes that in a way of its own.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BatteryHealth {
    pub cycles: Option<u32>,
    pub design_mah: Option<u32>,
    /// What it holds when full now.
    pub full_mah: Option<u32>,
    pub celsius: Option<f32>,
    pub millivolts: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Running {
    /// Its process ids. After a restart they are others.
    Yes(Vec<u32>),
    No,
    /// Something runs that may be it or another app, and why that can't be told.
    Unsure(&'static str),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunningApp {
    pub bundle_id: String,
    pub name: String,
    pub pids: Vec<u32>,
    /// Another installed app has a process of the same name, so it may be that one.
    pub shared_name: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppSize {
    pub bundle_id: String,
    pub name: String,
    pub app_bytes: u64,
    /// Its documents and data. None: the phone didn't say.
    pub data_bytes: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppSizes {
    pub apps: Vec<AppSize>,
    /// Apps that there was no time for.
    pub not_asked: usize,
}

#[derive(Clone, Debug)]
pub struct OneApp {
    pub info: AppInfo,
    pub app_bytes: Option<u64>,
    pub data_bytes: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    Dock,
    /// From 1.
    Page(u32),
    /// Its page, None for the dock, and its name.
    Folder(Option<u32>, String),
}

/// What SpringBoard's log says about the app in front.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum FrontApp {
    /// At the start, after a break of the stream, and after a line that can't be read. Never read it as "none".
    #[default]
    Unknown,
    /// SpringBoard said that no app is in front: Home, the lock screen, the app switcher or Spotlight over Home.
    Nobody,
    /// Its bundle id. Control Center, a call or a question of iOS may still cover it.
    App(String),
}

/// Lines come at the end of iOS's animation, and say nothing about whether the app has loaded. One that comes proves
/// something, one that doesn't proves nothing: always have an end for the wait, and call the outcome "not sure" then.
pub trait Front: Send + Sync {
    fn now(&self) -> FrontApp;
    /// Like `now`, but asks the phone first whether the stream is still that of the living SpringBoard. For proofs.
    fn sure(&self) -> FrontApp;
    /// When anything last came from it, also about something else. None: nothing yet, or it doesn't say.
    fn heard(&self) -> Option<std::time::Instant> {
        None
    }
    /// The changes after this one, as far as they are kept, with their numbers and when the line about each came. If the first
    /// number isn't the next one, or `mark` is behind this one, some are missing, and what they said isn't known.
    fn told(&self, _mark: u64) -> Vec<(u64, std::time::Instant, FrontApp)> {
        Vec::new()
    }
    /// Grows with each change. Take it before the action, for `wait`.
    fn mark(&self) -> u64;
    /// The first state after `mark` that passes, also one that is over already. None: nothing did in time.
    fn wait(&self, mark: u64, most: Duration, pass: &dyn Fn(&FrontApp) -> bool, cancelled: &dyn Fn() -> bool) -> Option<FrontApp>;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Debug,
    Info,
    #[default]
    Notice,
    Error,
    Fault,
}

/// `process` or `contains` is required.
#[derive(Clone, Debug, Default)]
pub struct LogFilter {
    /// Exact, ignoring case. If it runs already, no other process's lines leave the phone.
    pub process: Option<String>,
    pub contains: Option<String>,
    /// This and worse. Below `Notice`, iOS makes every process on the phone write more while this is open.
    pub least: Level,
    /// Default 40, which is also the most.
    pub max: Option<usize>,
    /// Texts to take out, such as what was typed as `sensitive`.
    pub hide: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogLine {
    /// Of the step that ran when the line arrived. That is approximate: it was logged a little earlier.
    pub step: usize,
    pub process: String,
    pub level: Level,
    pub category: String,
    /// At most 200 characters, with addresses, long numbers and keys taken out. That is a help and no guarantee.
    pub text: String,
    /// How often it came in a row.
    pub times: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StepLines {
    pub lines: Vec<LogLine>,
    /// Lines that passed the filter, those that were too many included.
    pub passed: usize,
    /// Steps during which the stream was interrupted: lines of these may be missing.
    pub gaps: Vec<usize>,
    /// Records in a form this program doesn't know.
    pub unreadable: usize,
}

pub trait StepLog: Send {
    /// Lines from now on belong to this step.
    fn step(&self, n: usize);
    /// Waits for late lines, 1.5 s at most.
    fn finish(self: Box<Self>) -> StepLines;
}

/// Which files. Without `newest`, `since`, `matching` and `names`: all of them.
#[derive(Clone, Debug, Default)]
pub struct FileAsk {
    /// None: the media folder. Otherwise that app's shared documents.
    pub app: Option<String>,
    pub path: String,
    /// So many, by the date the phone made the file. That is not always when a photo was taken.
    pub newest: Option<usize>,
    /// Made at or after this, in seconds since 1970.
    pub since: Option<i64>,
    /// `*` and `?`, ignoring case.
    pub matching: Option<String>,
    /// Exactly these, as a listing names them.
    pub names: Vec<String>,
    /// Entries in a listing. Default 20, at most 200.
    pub limit: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kind {
    /// Upper case, empty for none.
    pub ext: String,
    pub count: usize,
    pub bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileItem {
    /// Below the path that was asked for.
    pub name: String,
    pub dir: bool,
    /// Of all its parts.
    pub size: u64,
    pub made: Option<String>,
    pub changed: Option<String>,
    /// In the photo folder: the files that make up one picture, such as HEIC, MOV and AAE.
    pub parts: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listing {
    pub files: usize,
    pub folders: usize,
    pub bytes: u64,
    /// Most files first.
    pub kinds: Vec<Kind>,
    /// How many items the question fits, of which `items` are the first.
    pub found: usize,
    pub items: Vec<FileItem>,
    /// The photo folder is only counted unless the question narrows it down.
    pub counts_only: bool,
    /// Files that the phone didn't describe.
    pub unknown: usize,
}

#[derive(Clone, Debug, Default)]
pub struct PullHow {
    /// The user agreed to copying from the photo folder.
    pub confirm: bool,
    /// Default 2 GB.
    pub max_bytes: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saved {
    /// On the phone, below the path that was asked for.
    pub name: String,
    pub to: PathBuf,
    pub bytes: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Pulled {
    pub saved: Vec<Saved>,
    pub bytes: u64,
    /// Already on this PC with the same size and date.
    pub same: Vec<String>,
    pub failed: Vec<(String, Error)>,
    /// The copying ended before these, and why.
    pub not_done: Vec<String>,
    pub ended: Option<Error>,
}

#[derive(Clone, Debug, Default)]
pub struct CrashAsk {
    /// Bundle id, name or process name.
    pub app: String,
    /// Default 1, at most 10.
    pub newest: Option<usize>,
    /// Only reports of crashes at or after this, in seconds since 1970.
    pub since: Option<i64>,
    /// Keep looking for this long if there is none: iOS writes a report some seconds after the crash.
    pub wait: Duration,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CrashShort {
    /// For `crash_pull`.
    pub file: String,
    pub app: String,
    pub bundle_id: String,
    pub version: String,
    pub build: String,
    /// As in the report, with the phone's time zone.
    pub time: String,
    /// `crash`, or what else iOS files there: `memory`, `hang` and so on. Only a crash has the rest.
    pub kind: String,
    /// `EXC_CRASH SIGABRT`
    pub exception: String,
    /// `SPRINGBOARD 0x8badf00d (took too long to start or stop)`
    pub reason: String,
    /// What the app or its runtime said, cut like log lines.
    pub message: String,
    /// Number of the crashed thread.
    pub thread: Option<u32>,
    /// The app's own frames, at most 6: `MyApp+0x1a2c0` or `MyApp function+12`.
    pub frames: Vec<String>,
    /// To find the symbols for the frames.
    pub image_uuid: String,
}
