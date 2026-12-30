//! The phone's own switches that this PC turned on, and giving them back: when a phone is forgotten, and by the uninstall.

use std::collections::HashMap;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use phone::{Device, Switch};
use proto::{Code, Error, Result};

use crate::host::Kept;

const ALL: [Switch; 2] = [Switch::AssistiveTouch, Switch::Zoom];

fn name(s: Switch) -> &'static str {
    match s {
        Switch::AssistiveTouch => "AssistiveTouch",
        Switch::Zoom => "Zoom",
    }
}

pub(crate) fn mark(k: &mut Kept, s: Switch) -> &mut bool {
    match s {
        Switch::AssistiveTouch => &mut k.assistive,
        Switch::Zoom => &mut k.zoom,
    }
}

/// Those that are on because of us.
pub(crate) fn ours(k: &Kept) -> impl Iterator<Item = Switch> {
    let mut k = k.clone();
    ALL.into_iter().filter(move |s| *mark(&mut k, *s))
}

/// Off, whoever did it. A phone that doesn't say how it stands isn't taken for off.
pub(crate) fn off(d: &dyn Device, s: Switch) -> Result<()> {
    match d.switch(s)? {
        Some(false) => Ok(()),
        Some(true) => d.set_switch(s, false),
        None => Err(Error::new(Code::DeviceError, "The iPhone doesn't say how this setting stands")),
    }
}

/// What to tell the user about one of ours.
pub(crate) fn told(s: Switch, off: bool) -> String {
    let place = if s == Switch::AssistiveTouch { "Touch > AssistiveTouch" } else { "Zoom" };
    if off {
        format!("{} is off again, as this PC had turned it on", name(s))
    } else {
        format!("This PC had turned on {} and could not turn it off again, which needs the cable. By hand: Settings > Accessibility > {place}", name(s))
    }
}

/// Turns off everything of ours on all these phones, and says what became of it. What was turned off is no longer noted.
pub fn give_all_back(kept: &mut HashMap<String, Kept>, phone: &dyn Fn(&str) -> Option<Arc<dyn Device>>) -> Vec<String> {
    let mut out = Vec::new();
    for (udid, k) in kept.iter_mut().filter(|k| ours(k.1).next().is_some()) {
        let d = phone(udid);
        for s in ours(&k.clone()) {
            let done = d.as_ref().is_some_and(|d| off(&**d, s).is_ok());
            if done {
                *mark(k, s) = false;
            }
            out.push(told(s, done));
        }
    }
    out
}

/// `work` on a thread of its own, for at most `most`. Then `hurry` is called, and it has `grace` to come to an end. Without an
/// answer by then: what the user can do by hand. An uninstall must never hang on a phone.
pub fn within(most: Duration, grace: Duration, kept: &HashMap<String, Kept>, work: impl FnOnce() -> Vec<String> + Send + 'static, hurry: impl FnOnce()) -> Vec<String> {
    let by_hand = || kept.values().flat_map(ours).map(|s| told(s, false)).collect::<Vec<_>>();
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
