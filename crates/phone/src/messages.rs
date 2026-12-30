//! The phone's notifications and its player over Bluetooth. Titles and texts are fetched only of an app that somebody named.
//!
//! No default bodies on purpose: a wrapper that forgets one has to fail to compile.

use std::fmt;
use std::time::Duration;

use proto::{Notification, Result, Tri};

/// How many notifications of an app the phone shows. Nothing of what they say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppCount {
    pub app_id: String,
    pub app: String,
    pub count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotificationOverview {
    pub apps: Vec<AppCount>,
    /// False: the phone is still telling.
    pub complete: bool,
}

/// How far the phone's notifications have come. Nothing of what they say, nor from which app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Arrived {
    /// Goes up as soon as the phone says that one came or changed, before it is known of which app, and stays up when it
    /// goes. Also over a reconnect it never goes down. One that was there before the connection doesn't count. 0: none yet.
    pub number: u64,
    /// How long ago that one came. None: none came yet.
    pub ago: Option<Duration>,
}

/// Of one app.
pub struct ReadOut {
    /// Newest first. Only those the phone shows now.
    pub notifications: Vec<Notification>,
    /// So many more of this app are there, but the phone didn't read them out.
    pub unread: usize,
}

/// Without what they say.
impl fmt::Debug for ReadOut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ReadOut({} read, {} not)", self.notifications.len(), self.unread)
    }
}

/// A one-time code. Printing it shows nothing.
#[derive(Clone, PartialEq, Eq)]
pub struct OneTimeCode {
    pub code: String,
    pub app: String,
    pub app_id: String,
    /// Since it reached this PC, by this PC's clock.
    pub age: Duration,
}

impl fmt::Debug for OneTimeCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "OneTimeCode(of {}, {} s old)", self.app_id, self.age.as_secs())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pressed {
    /// The notification is gone, as it should be after its negative action.
    Gone,
    /// The phone took it. iOS doesn't tell what came of it.
    Sent,
}

/// What clearing an app would press: the exact labels, in the phone's language, and which have each.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clearing {
    pub app: String,
    /// With the ids, which end when a notification changes.
    pub labels: Vec<(String, Vec<u32>)>,
    /// Without a button that could clear them, with two of the same label, or not read out by the phone.
    pub without: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stopped {
    Cancelled,
    /// A call came in.
    Call,
    /// The connection ended. The ids are no longer valid, so it doesn't go on by itself.
    Lost,
    /// The phone took the last one and didn't say that it is gone.
    NotConfirmed,
    /// So many at a time and no more.
    Enough,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cleared {
    /// The phone said each of these is gone, after our press.
    pub cleared: usize,
    /// Gone before it was their turn, or changed: not pressed.
    pub vanished: usize,
    pub refused: usize,
    /// Pressed, but nobody said it is gone.
    pub not_confirmed: usize,
    /// With this label and still there, new ones included.
    pub left: usize,
    pub stopped: Option<Stopped>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayState {
    Paused,
    Playing,
    /// Rewinding or going fast forward.
    Winding,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Play {
    Play,
    Pause,
    Next,
    Previous,
    /// 0 to 1. Ends on the phone's step at or below it.
    Volume(f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Played {
    Yes,
    /// Nothing was sent.
    Already,
    /// It was sent, and the player didn't show that it did it. Not to be sent again without a look.
    NotConfirmed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlayOutcome {
    pub done: Played,
    pub player: Option<String>,
    pub state: Option<PlayState>,
    pub volume: Option<f32>,
    /// It was paused before and plays now, though the wish wasn't to play.
    pub started: bool,
}

#[derive(Clone, Default, PartialEq)]
pub struct Playing {
    /// The player's name on the phone. None: there is none.
    pub player: Option<String>,
    /// None: the player doesn't say, or nothing that makes sense.
    pub state: Option<PlayState>,
    pub volume: Option<f32>,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// Seconds.
    pub position: Option<f32>,
    pub duration: Option<f32>,
}

/// Without what is played.
impl fmt::Debug for Playing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Playing({:?}, {:?})", self.state, self.volume)
    }
}

/// Every call that waits ends early when it is cancelled.
pub trait Messages: Send + Sync {
    /// Whether the phone shares its notifications.
    fn state(&self) -> Tri;
    /// Which apps have notifications on the phone, and how many. Reads none.
    fn overview(&self) -> Result<NotificationOverview>;
    /// The notifications of one app, by its bundle id or exact name.
    fn read(&self, app: &str, cancelled: &dyn Fn() -> bool) -> Result<ReadOut>;
    /// The next new one of this app that passes.
    fn next(&self, app: &str, pass: &dyn Fn(&Notification) -> bool, most: Duration, cancelled: &dyn Fn() -> bool) -> Result<Notification>;
    /// Never blocks. None: it can't be told, as the phone doesn't share, isn't connected, or still tells what it showed when
    /// it connected.
    fn arrived(&self) -> Option<Arrived>;
    /// Waits for a new notification of this app without reading it. One that came after `since`, a number from
    /// [`Messages::arrived`], counts as soon as the phone said of which app it is, even if it is gone again. None: only one that comes from now on.
    fn arrives(&self, app: &str, since: Option<u64>, most: Duration, cancelled: &dyn Fn() -> bool) -> Result<()>;
    /// The newest one-time code of this app that is not older than 5 minutes and came after this PC connected, or the next
    /// one that comes. Two senders with codes at once are an error, which names none.
    fn code(&self, app: &str, most: Duration, cancelled: &dyn Fn() -> bool) -> Result<OneTimeCode>;
    /// Lets this app be read until `forget`.
    fn allow(&self, app: &str) -> Result<()>;
    /// Drops what was read of this app, and asks for no more.
    fn forget(&self, app: &str) -> Result<()>;
    /// Whether a call is coming in. None: the phone doesn't tell this PC.
    fn calling(&self) -> Option<bool>;
    /// What was read of this notification already, to show the user what a press would answer. Reads nothing new.
    fn known(&self, _id: u32) -> Option<Notification> {
        None
    }
    /// Presses the button with exactly this label, once. The id ends when the notification changes, so what is pressed says
    /// what the user saw. What it does is up to the app: it can answer a call or open
    /// something, so it needs the user's yes.
    fn press(&self, id: u32, label: &str, confirm: bool) -> Result<Pressed>;
    /// What there is to clear of this app, by the exact labels. Presses nothing, and reads neither title nor text.
    fn clearing(&self, app: &str, cancelled: &dyn Fn() -> bool) -> Result<Clearing>;
    /// Presses the button with exactly this label on these notifications of the app, the ids being those that `clearing`
    /// gave and the user said yes to, one after the other, and counts only those the phone then says are gone. Never one
    /// that changed since, never a call, and never a second time.
    fn clear(&self, app: &str, label: &str, ids: &[u32], confirm: bool, cancelled: &dyn Fn() -> bool) -> Result<Cleared>;
    /// Try again now: the user turned sharing on, or the phone was paired again.
    fn retry(&self);
    /// Bundle ids with their app names: the first notification of a known app needs one round trip
    /// less, and `Messages` is understood before one came.
    fn know_apps(&self, names: Vec<(String, String)>);
    /// What the phone's player does. Its title is asked for only by this.
    fn playing(&self, cancelled: &dyn Fn() -> bool) -> Result<Playing>;
    /// One wish to the player. Cancelled: nothing more is sent.
    fn player(&self, what: Play, app: Option<&str>, confirm: bool, cancelled: &dyn Fn() -> bool) -> Result<PlayOutcome>;
}
