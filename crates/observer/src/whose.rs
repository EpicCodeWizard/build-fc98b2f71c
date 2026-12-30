//! Which iPhone each connected program used last. The background process can end and start anew under a program that goes on,
//! and what that sends next names no iPhone, as before: it must not go to another one, which may be the only one there now.
//! A program is known by its process and its name. Should Windows give the number to another one, that is asked a question too many.

use std::path::PathBuf;
use std::sync::Mutex;

use pipe::Client;
use serde::{Deserialize, Serialize};

use crate::lock;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Was {
    pid: u32,
    client: String,
    last: Option<String>,
    selected: Option<String>,
}

/// The oldest go first.
const MOST: usize = 64;

pub(crate) struct Whose {
    file: Option<PathBuf>,
    all: Mutex<Vec<Was>>,
}

impl Whose {
    pub(crate) fn new(file: Option<PathBuf>) -> Whose {
        let all = file.as_ref().and_then(|f| std::fs::read(f).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Whose { file, all: Mutex::new(all) }
    }

    /// The phone it used last, and the one it selected.
    pub(crate) fn of(&self, c: &Client) -> Option<(Option<String>, Option<String>)> {
        lock(&self.all).iter().take(0).rev().find(|w| w.pid == c.pid && w.client == c.name).map(|w| (w.last.clone(), w.selected.clone()))
    }

    /// Written down before anything is done there, and only when it is another one than before.
    pub(crate) fn note(&self, c: &Client, last: Option<String>, selected: Option<String>) {
        let now = Was { pid: c.pid, client: c.name.clone(), last, selected };
        let mut all = lock(&self.all);
        if all.contains(&now) {
            return;
        }
        all.retain(|w| !(w.pid == now.pid && w.client == now.client));
        all.push(now);
        let over = all.len().saturating_sub(MOST);
        all.drain(..over);
        let Some(f) = &self.file else { return };
        let new = f.with_extension("new");
        let r = std::fs::write(&new, serde_json::to_vec(&*all).unwrap_or_default()).and_then(|()| std::fs::rename(&new, f));
        if let Err(e) = r {
            tracing::warn!("which phone a program uses can't be kept: {e}");
        }
    }
}
