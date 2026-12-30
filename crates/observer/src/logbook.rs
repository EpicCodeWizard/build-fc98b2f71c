//! What goes into the activity log: the agent's own words for what it did, never anything read from the phone. What an agent
//! types is only counted, also when it uses the same words again to say where to tap.

use std::collections::{HashSet, VecDeque};
use std::hash::{BuildHasher, RandomState};
use std::sync::Mutex;

use proto::wire::Call;
use proto::*;

use crate::lock;
use crate::plan;

const MOST: usize = 8000;
/// Longer pieces of a text than this are not looked for one by one.
const WORDS: usize = 6;
const LABEL: usize = 40;

/// What was typed lately, as numbers from which nobody gets the words back.
#[derive(Default)]
pub struct Typed {
    key: RandomState,
    all: Mutex<(HashSet<u64>, VecDeque<u64>)>,
}

fn words(t: &str) -> Vec<String> {
    t.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
}

impl Typed {
    fn number(&self, w: &[String]) -> u64 {
        self.key.hash_one(w)
    }

    pub fn note(&self, text: &str) {
        let mut new = Vec::new();
        for part in std::iter::once(text).chain(text.lines()) {
            let w = words(part);
            if !w.is_empty() {
                new.push(self.number(&w));
            }
        }
        let w = words(text);
        // one common word of a sentence is a likely name of a button, and tells nothing of it
        (2..=WORDS).for_each(|n| new.extend(w.windows(n).map(|p| self.number(p))));
        new.extend(w.iter().filter(|w| w.chars().any(|c| c.is_ascii_digit())).map(|w| self.number(std::slice::from_ref(w))));
        let mut a = lock(&self.all);
        for n in new {
            if a.0.insert(n) {
                a.1.push_back(n);
            }
        }
        while a.1.len() > MOST {
            if let Some(n) = a.1.pop_front() {
                a.0.remove(&n);
            }
        }
    }

    /// Part of it was typed.
    fn has(&self, label: &str) -> bool {
        let w = words(label);
        let a = lock(&self.all);
        (1..=w.len()).any(|n| w.windows(n).any(|p| a.0.contains(&self.number(p))))
    }

    /// None: it isn't written down.
    fn label(&self, t: &str) -> Option<String> {
        let letters = t.chars().filter(|c| c.is_alphabetic()).count();
        // keys of a keypad and of a keyboard, which spell something one by one
        if letters == 0 || t.trim().chars().count() < 2 || self.has(t) {
            return None;
        }
        // a code, a card, a number to call
        let many = t.chars().filter(|c| c.is_numeric()).count() >= 4;
        let t: String = t.chars().map(|c| if many && c.is_numeric() { '\u{2022}' } else { c }).take(LABEL).collect();
        Some(format!("'{t}'"))
    }

    fn on(&self, t: &Target) -> String {
        t.text.as_ref().and_then(|t| self.label(t)).unwrap_or_default()
    }

    /// `seen`: the action ran on a screen that may be shown. Otherwise only names of apps are left.
    pub fn target(&self, a: &Do, seen: bool) -> String {
        let on = |t: &Target| if seen { self.on(t) } else { String::new() };
        match a {
            Do::OpenApp { name, .. } | Do::CloseApp { name } => name.chars().take(LABEL).collect(),
            Do::Tap { target, .. } | Do::DoubleTap { target } | Do::LongPress { target, .. } | Do::Press { target } | Do::Move { target, .. } | Do::Pinch { target, .. } => on(target),
            Do::ScrollTo { target, .. } | Do::Reveal { target, .. } | Do::Choose { target, .. } | Do::Pick { target, .. } | Do::SetSlider { target, .. } => on(target),
            Do::SetSwitch { target, on: up } => format!("{} {}", on(target), if *up { "on" } else { "off" }).trim().into(),
            Do::Drag { from, .. } => on(from),
            Do::Swipe { direction, .. } | Do::Scroll { direction, .. } => format!("{direction:?}").to_lowercase(),
            Do::Answer { text, .. } if seen => self.label(text).unwrap_or_default(),
            Do::Type { text, into, sensitive, code_from, .. } => {
                let what = match (code_from, sensitive, text.chars().count()) {
                    (Some(_), ..) => "a one-time code".into(),
                    (_, true, _) => "a secret".into(),
                    (.., 1) => "1 character".into(),
                    (.., n) => format!("{n} characters"),
                };
                match into.as_ref().map(on).filter(|t| !t.is_empty()) {
                    Some(t) => format!("{what} into {t}"),
                    None => what,
                }
            }
            Do::Key { keys, times } => {
                let last = keys.rsplit('+').next().unwrap_or_default().trim();
                let held = ["cmd", "command", "ctrl", "control"].iter().any(|m| keys.to_lowercase().split('+').any(|k| k.trim() == *m));
                // a letter alone is typing
                let k = if held || last.chars().count() > 1 { keys.chars().take(LABEL).collect() } else { "1 character".into() };
                match times {
                    Some(n) if *n > 1 => format!("{k}, {n} times"),
                    _ => k,
                }
            }
            // the rest of an address can hold a key, or what somebody looks for
            Do::OpenUrl { url, .. } => {
                let u = url.to_lowercase();
                let web = u.strip_prefix("https://").or_else(|| u.strip_prefix("http://")).unwrap_or(&u);
                let host = web.split(['/', '?', '#']).next().unwrap_or_default().rsplit('@').next().unwrap_or_default().split(':').next().unwrap_or_default();
                if host.contains('.') { host.chars().take(LABEL).collect() } else { "a link into an app".into() }
            }
            Do::SystemMenu { item } => plan::item(*item).replace('_', " "),
            Do::Wait { ms } => format!("{:.1} s", *ms as f64 / 1000.0),
            _ => String::new(),
        }
    }

    pub fn note_all(&self, actions: &[Action]) {
        for a in actions {
            if let Do::Type { text, .. } = &a.what {
                self.note(text);
            }
        }
    }
}

/// The name and target of a call that isn't a batch. None: it doesn't touch the phone.
pub fn call(c: &Call) -> Option<(String, String)> {
    let tool = match c {
        Call::Batch(a) => return Some(("batch".into(), format!("of {} steps", a.actions.len()))),
        Call::Phones(_) | Call::Device { cmd: DeviceCmd::LastBatch | DeviceCmd::Jobs, .. } => return None,
        Call::Screen(_) => return Some(("look".into(), String::new())),
        Call::Diagnose { .. } => return Some(("diagnose".into(), String::new())),
        Call::Setup(_) => "setup",
        Call::Apps { .. } => "apps",
        Call::Notifications { .. } => "notifications",
        Call::Device { .. } => "device",
        Call::Logs { .. } => "logs",
        Call::Files { .. } => "files",
        Call::Record { .. } => "recording",
        Call::Media { .. } => "media",
        Call::Scripts { .. } => "scripts",
    };
    // only the name of what was asked for: paths, texts and names in it can be private
    let v = serde_json::to_value(c).ok()?;
    let a = &v["args"];
    let action = a["cmd"]["action"].as_str().or_else(|| a["action"].as_str()).unwrap_or_default();
    Some((format!("{tool} {action}").trim().into(), String::new()))
}

pub fn failed(e: &Error) -> String {
    let code = serde_json::to_value(e.code).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
    format!("failed: {code}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn t(k: &Typed, a: serde_json::Value) -> String {
        k.target(&serde_json::from_value(a).unwrap(), true)
    }

    #[test]
    fn what_was_typed_is_only_counted_and_its_words_name_nothing() {
        let k = Typed::default();
        let text = "Lunch with Anna Kowalski?\nBring kf7Qz2 please";
        k.note(text);
        k.note("Rosebud");
        assert_eq!(t(&k, json!({ "do": "type", "text": text })), format!("{} characters", text.chars().count()));
        for l in ["Lunch with Anna Kowalski?", "with anna", "Anna Kowalski", "kf7Qz2", "Code kf7qz2 here", "ROSEBUD", "Edit Rosebud", "bring KF7QZ2 please"] {
            assert_eq!(t(&k, json!({ "do": "tap", "text": l })), "", "{l}");
        }
        // one word of a sentence is a word like any other
        assert_eq!(t(&k, json!({ "do": "tap", "text": "Lunch" })), "'Lunch'");
        assert_eq!(t(&k, json!({ "do": "type", "text": "x", "into": { "text": "Message" } })), "1 character into 'Message'");
        assert_eq!(t(&k, json!({ "do": "type", "text": "hunter2", "sensitive": true, "into": { "text": "Password" } })), "a secret into 'Password'");
        assert_eq!(t(&k, json!({ "do": "type", "text": "", "code_from": "Bank", "into": { "text": "Code" } })), "a one-time code into 'Code'");
    }

    #[test]
    fn no_code_no_keypad_and_no_address() {
        let k = Typed::default();
        for (l, want) in [("4", ""), ("a", ""), ("482913", ""), ("482 913", ""), ("Code 482913", "'Code \u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}'"), ("iPhone 16", "'iPhone 16'"), ("OK", "'OK'")] {
            assert_eq!(t(&k, json!({ "do": "tap", "text": l })), want, "{l}");
        }
        for (u, want) in [("https://example.com/a?token=x", "example.com"), ("https://me:pw@example.com:8/", "example.com"), ("maps://?q=home", "a link into an app"), ("example.com/secret", "example.com"), ("tel:+4912345", "a link into an app")] {
            assert_eq!(t(&k, json!({ "do": "open_url", "url": u })), want, "{u}");
        }
        for (key, want) in [("h", "1 character"), ("shift+h", "1 character"), ("cmd+a", "cmd+a"), ("return", "return")] {
            assert_eq!(t(&k, json!({ "do": "key", "keys": key })), want);
        }
    }

    #[test]
    fn on_a_screen_that_is_not_shown_only_apps_have_names() {
        let k = Typed::default();
        let hidden = |a| k.target(&serde_json::from_value(a).unwrap(), false);
        assert_eq!(hidden(json!({ "do": "tap", "text": "Message from Anna" })), "");
        assert_eq!(hidden(json!({ "do": "answer", "text": "Allow" })), "");
        assert_eq!(hidden(json!({ "do": "type", "text": "abc", "into": { "text": "To: Anna" } })), "3 characters");
        assert_eq!(hidden(json!({ "do": "close_app", "name": "Notes" })), "Notes");
    }

    #[test]
    fn calls() {
        let c = Call::Files { phone: Some("Anna's iPhone".into()), cmd: serde_json::from_value(json!({ "action": "list", "path": "/secret" })).unwrap() };
        assert_eq!(call(&c), Some(("files list".into(), "".into())));
        assert_eq!(call(&Call::Phones(Default::default())), None);
        assert_eq!(failed(&Error::new(Code::PhoneLocked, "Secret from Anna")), "failed: phone_locked");
    }
}
