//! The phone's own switches that this PC turned on, and giving them back: when a phone is forgotten, and by the uninstall.

use std::collections::HashMap;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use phone::{Device, Switch};
use proto::{Code, Error, Result};

use crate::host::Kept;

/// Off, whoever did it. A phone that doesn't say how it stands isn't taken for off.
fn off(d: &dyn Device) -> Result<()> {
    match d.switch(Switch::AssistiveTouch)? {
        Some(false) => Ok(()),
        Some(true) => d.set_switch(Switch::AssistiveTouch, false),
        None => Err(Error::new(Code::DeviceError, "The iPhone doesn't say how this setting stands")),
    }
}

/// What to tell the user about the one of ours.
fn told(off: bool) -> String {
    if off {
        "AssistiveTouch is off again, as this PC had turned it on".into()
    } else {
        "This PC had turned on AssistiveTouch and could not turn it off again, which needs the cable. By hand: Settings > Accessibility > Touch > AssistiveTouch".into()
    }
}

/// Everything of this phone back to what the user had, and what became of it. What is done is no longer noted.
pub(crate) fn give_back(k: &mut Kept, d: Option<&dyn Device>) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(was) = k.lent
        && !d.is_some_and(|d| crate::touch::back(k, d).is_ok())
    {
        out.push(crate::touch::still_out(was));
    }
    if k.assistive {
        let done = d.is_some_and(|d| off(d).is_ok());
        k.assistive = !done;
        out.push(told(done));
    }
    out
}

fn owed(k: &Kept) -> bool {
    k.assistive || k.lent.is_some()
}

/// The same for all these phones.
pub fn give_all_back(kept: &mut HashMap<String, Kept>, phone: &dyn Fn(&str) -> Option<Arc<dyn Device>>) -> Vec<String> {
    let all = kept.iter_mut().filter(|k| owed(k.1));
    all.flat_map(|(udid, k)| give_back(k, phone(udid).as_deref())).collect()
}

/// `work` on a thread of its own, for at most `most`. Then `hurry` is called, and it has `grace` to come to an end. Without an
/// answer by then: what the user can do by hand. An uninstall must never hang on a phone.
pub fn within(most: Duration, grace: Duration, kept: &HashMap<String, Kept>, work: impl FnOnce() -> Vec<String> + Send + 'static, hurry: impl FnOnce()) -> Vec<String> {
    let by_hand = || kept.values().flat_map(|k| give_back(&mut k.clone(), None)).collect::<Vec<_>>();
    if by_hand().is_empty() {
        return Vec::new();
    }
    let (tx, rx) = mpsc::channel();
    if std::thread::Builder::new().name("switches".into()).spawn(move || drop(tx.send(work()))).is_err() {
        return by_hand();
    }
    rx.recv_timeout(most)
        .or_else(|_| {
            hurry();
            rx.recv_timeout(grace)
        })
        .unwrap_or_else(|_| by_hand())
}
