//! Actions that have a form and nothing behind it. `Call::planned` refuses them before a phone is looked for.

use super::*;

pub(super) fn not_built(a: &Do) -> Error {
    Error::not_built(&format!("`{}`", plan::name(a)))
}
