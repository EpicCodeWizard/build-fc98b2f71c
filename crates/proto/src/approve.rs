//! The question that only the user answers, before something reaches other people or can't be undone.
//!
//! One question is one press, or a task that names every one of its presses. The observer owns it: it opens it, counts its time and takes the first answer. The AI's client,
//! the terminal only shows it and passes on what the user chose, and the local page only shows it. Silence is a no.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// For a heading or a sign. `what` says it exactly.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Act {
    Send,
    Call,
    Buy,
    Book,
    /// Gives a permission, signs in, installs, or opens a link into an app.
    Allow,
    Delete,
    Other,
}

/// All of it is plain text to be shown as it is: no markup, and `to`, `text` and `app` can hold anything that somebody else
/// wrote. Never into a log or the activity list, which take `act` and the count of characters at most.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    /// Below 2^53, and not used again after a restart.
    pub id: u64,
    pub act: Act,
    /// What a yes lets happen, once: "Tap 'Send'".
    pub what: String,
    /// The person, group or shop, as the screen shows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// What goes out, as the screen shows it. Secrets are only counted here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    pub phone: String,
    /// Why, in the agent's own words. Say that they are the agent's: they can be wrong, or not its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The program that wants it.
    pub client: String,
    /// In ms since 1970. After `until` it counts as a no.
    pub asked: u64,
    pub until: u64,
}

/// Where an answer came from. The observer decides this by the connection, not by what the answer says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    /// The AI's own program, which asked the user in its window.
    Client,
    Terminal,
    Page,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Settled {
    Yes,
    No,
    /// Nobody answered in time.
    TimedOut,
    /// Taken back: stop, pause, a locked phone, a cancelled call, or the screen is no longer the one it was about.
    Withdrawn,
}
