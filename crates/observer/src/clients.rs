//! Which clients are connected. What one of them left behind, its next connection may ask for: it has the same name. Two
//! windows of one program have the same name, too, and are two clients.

use std::collections::HashMap;
use std::sync::Mutex;

use pipe::Client;

use crate::lock;

#[derive(Default)]
pub(crate) struct Here(Mutex<HashMap<u64, String>>);

impl Here {
    pub(crate) fn came(&self, c: &Client) {
        lock(&self.0).entry(c.id).or_insert_with(|| c.name.clone());
    }

    pub(crate) fn left(&self, id: u64) {
        lock(&self.0).remove(&id);
    }

    pub(crate) fn is_here(&self, id: u64) -> bool {
        lock(&self.0).contains_key(&id)
    }

    /// Whether `c` may have what the client `id`, called `name`, did.
    pub(crate) fn owns(&self, c: &Client, id: u64, name: &str) -> bool {
        c.id == id || c.name == name && !lock(&self.0).contains_key(&id)
    }

    /// Another connected client has the same name.
    pub(crate) fn has_twin(&self, c: &Client) -> bool {
        lock(&self.0).iter().any(|(id, name)| *id != c.id && *name == c.name)
    }
}
