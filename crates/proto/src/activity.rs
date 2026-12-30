use serde::{Deserialize, Serialize};

/// One line of the activity log. Nothing in it was read from the phone, and typed text is only a count of characters.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Activity {
    /// When it began, in milliseconds since 1970 (UTC).
    pub at: u64,
    /// Who asked for it: the MCP client's own name, or `you`.
    pub client: String,
    /// Which iPhone, by its model and the end of its id, while more than one is connected.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub phone: String,
    pub action: String,
    /// In the agent's own words. Empty: none, or one that is not written down.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub target: String,
    /// `done`, `proven`, `skipped`, or `failed: ` and the code of the error.
    pub result: String,
    pub ms: u64,
}
