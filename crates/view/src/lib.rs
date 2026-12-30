//! What the user sees of the agents' work: the activity log, and a page on this PC that shows the phone while it is used.
//!
//! The page is for the user, but an agent with a browser could open it as well: it never shows more than the agent may see.
//! That is decided behind [`Source`]; nothing here looks at a phone.

#![deny(unsafe_op_in_unsafe_fn)]

pub mod activity;
mod front;
mod http;
mod input;
mod server;
mod ws;

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

pub use activity::Log;
pub use input::{Act, At, Input};
pub use server::{Limits, View};

/// What goes on, in the words the page knows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    #[default]
    Ready,
    Working,
    Paused,
    /// The user has the phone in their own hands, from a control page.
    Yours,
    /// The process ends.
    Stopped,
    /// Because the user dropped the phone. The page finds that out itself.
    Dropped,
}

/// Why there is no picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Hidden {
    /// Nobody asked the phone for pictures yet.
    Off,
    Starting,
    /// They should come, and don't.
    Lost,
    /// Black: the display is off, or the app hides its screen.
    Black,
    Locked,
    /// The phone doesn't say whether it is locked.
    Unsure,
    /// Spotlight, the app switcher, or a way through one of them.
    Private,
}

#[derive(Clone)]
pub struct Shown {
    /// Grows with each picture.
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub jpeg: Arc<[u8]>,
}

/// One look. Neither `hidden` nor `picture`: nothing changed since the last one.
#[derive(Clone, Default)]
pub struct Look {
    pub state: State,
    /// Whose turn it is.
    pub client: Option<String>,
    pub hidden: Option<Hidden>,
    pub picture: Option<Shown>,
    /// What waits for the user's yes or no. The page only shows it: an agent with a browser could press a button here.
    pub questions: Vec<proto::approve::Question>,
}

pub trait Source: Send + Sync {
    /// Somebody begins to look, or nobody does any more. Between the two it may start the pictures, and ends what it started.
    fn watched(&self, _on: bool) {}
    /// Waits up to `wait` for a picture after `after`. It must neither wake the phone nor keep it awake.
    fn look(&self, after: u64, wait: Duration) -> Look;
    fn activity(&self) -> Arc<Log>;
    /// The phones the user could take, by name: (id, name). The page asks which if there are several.
    fn phones(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    /// The user wants the phone for themselves. Control is paused by then. Err: one sentence for them, why not.
    fn take(&self, _which: Option<&str>) -> Result<Box<dyn Hands>, String> {
        Err("This copy of iphone-mcp has no iPhone.".into())
    }
    /// As `look`, for the page that has control: also Spotlight and the like, as the user could not use them otherwise. Never a
    /// locked phone.
    fn look_yours(&self, after: u64, wait: Duration) -> Look {
        self.look(after, wait)
    }
}

/// The phone while the user has it. Dropped, everything is let go of and it is given back.
pub trait Hands: Send {
    /// Asked several times a second. Err: it is over, and one sentence for the user why.
    fn beat(&mut self) -> Result<(), String>;
    /// Returns once the phone's radio took it. True: something of it is still to go, ask with None soon.
    fn act(&mut self, i: Option<Input>) -> Result<bool, String>;
    /// Something the user should know, that doesn't end it: said once.
    fn note(&mut self) -> Option<String> {
        None
    }
    /// Whether the PC is a touch screen for the phone just now. None: it can't be one, so the page offers no switch.
    fn touch(&self) -> Option<bool> {
        None
    }
    /// Lets go of everything, at once and from any thread, also while `act` runs.
    fn letting_go(&self) -> Arc<dyn Fn() + Send + Sync>;
}

/// What the page's buttons do. Each returns once it is in force.
pub trait Buttons: Send + Sync {
    /// Agents can look, but send nothing.
    fn pause(&self) -> Result<(), String>;
    /// The same, because the user takes the phone in their own hands. It lasts as long.
    fn pause_for_user(&self) -> Result<(), String> {
        self.pause()
    }
    /// Everything lets go at once, and nothing starts again until the user says so in a terminal.
    fn drop_phone(&self) -> Result<(), String>;
    /// A word from the user to the agent that works now, or to the next one. It never answers a question. Gives its number.
    fn say(&self, _text: &str) -> Result<u64, String> {
        Err("not built".into())
    }
    /// Whether an agent has got it. None: unknown, or too old.
    fn said(&self, _id: u64) -> Option<bool> {
        None
    }
    /// The user dropped the phone, here or in a terminal.
    fn is_off(&self) -> bool;
}

fn lock<T: ?Sized>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
