//! The other half of the gate: hands that take no press, key or drag unless [`crate::exec`] looked at it first. Whoever adds
//! a way to the phone and forgets the gate gets an error, not a message that was sent.

use std::sync::{Arc, Mutex};

use proto::{Code, Error, Result};

use crate::lock;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Kind {
    #[default]
    Shut,
    /// Everything but what presses: letters, drags, keys other than Return.
    Rest,
    /// That, and a finger that takes hold of something and moves it, such as the knob of a slider. It was looked at where it goes.
    Hold,
    Finger,
    Return,
    /// The user's own hands, which need nobody's yes.
    User,
}

#[derive(Default)]
pub(crate) struct Pass(Mutex<Kind>);

/// Shuts it again on drop.
pub(crate) struct Opened(Arc<Pass>);

impl Drop for Opened {
    fn drop(&mut self) {
        *lock(&self.0.0) = Kind::Shut;
    }
}

fn refused() -> Error {
    Error::new(Code::Internal, "This input didn't go through the check for what needs the user's yes, so it was not sent")
}

impl Pass {
    /// Never of an agent's hands: only `Unit::users_hands` has one.
    pub fn of_the_user() -> Pass {
        Pass(Mutex::new(Kind::User))
    }

    pub fn open(self: &Arc<Self>, k: impl Into<Kind>) -> Opened {
        *lock(&self.0) = k.into();
        Opened(self.clone())
    }

    /// Letters, drags, keys.
    pub fn any(&self) -> Result<()> {
        if *lock(&self.0) == Kind::Shut { Err(refused()) } else { Ok(()) }
    }

    pub fn finger(&self) -> Result<()> {
        if matches!(*lock(&self.0), Kind::Finger | Kind::User) { Ok(()) } else { Err(refused()) }
    }

    /// A finger that stays down.
    pub fn hold(&self) -> Result<()> {
        if *lock(&self.0) == Kind::Hold { Ok(()) } else { self.finger() }
    }

    pub fn key(&self, chord: &str) -> Result<()> {
        if !presses_return(chord) {
            return self.any();
        }
        if matches!(*lock(&self.0), Kind::Return | Kind::User) { Ok(()) } else { Err(refused()) }
    }

    pub fn text(&self, s: &str) -> Result<()> {
        if s.contains(['\n', '\r']) { self.key("return") } else { self.any() }
    }
}

/// Keys that send: Return with whatever else is held, and Mail's own.
pub(crate) fn presses_return(chord: &str) -> bool {
    let k: Vec<String> = chord.to_ascii_lowercase().split('+').map(|p| p.trim().to_owned()).collect();
    crate::plan::Key::of(chord).is_return() || k.iter().any(|p| p == "d") && k.iter().any(|p| p == "shift") && k.len() > 2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_shut_unless_somebody_looked() {
        let p = Arc::new(Pass::default());
        assert!(p.any().is_err() && p.finger().is_err() && p.key("a").is_err() && p.text("a").is_err());
        {
            let _o = p.open(Kind::Rest);
            assert!(p.any().is_ok() && p.key("cmd+a").is_ok() && p.text("a").is_ok());
            assert!(p.finger().is_err() && p.hold().is_err() && p.key("cmd+Return").is_err() && p.key("cmd+shift+d").is_err() && p.text("a\nb").is_err());
        }
        assert!(p.any().is_err());
        {
            let _o = p.open(Kind::Return);
            assert!(p.key("return").is_ok() && p.finger().is_err());
        }
        {
            let _o = p.open(Kind::Hold);
            assert!(p.hold().is_ok() && p.any().is_ok() && p.finger().is_err() && p.key("return").is_err());
        }
        let _o = p.open(Kind::Finger);
        assert!(p.finger().is_ok() && p.hold().is_ok() && p.key("enter").is_err());
    }

    /// Every place in this crate that gets the hands of a phone, so that a new one is looked at. All but the listed ones go through
    /// `Exec::input`, and those send no more than what is said here.
    #[test]
    fn nobody_else_has_hands() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = std::collections::BTreeMap::new();
        let mut dirs = vec![root.clone()];
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(d).unwrap().map(|e| e.unwrap().path()) {
                if e.is_dir() {
                    dirs.push(e);
                } else if e.extension().is_some_and(|x| x == "rs") {
                    let s = std::fs::read_to_string(&e).unwrap().replace("\r\n", "\n");
                    let code = &s[..s.rfind("#[cfg(test)]\nmod tests").unwrap_or(s.len())];
                    let n = [".hands()", "host.hands(", ".key_as(", "users_hands("].map(|w| code.lines().filter(|l| !l.trim_start().starts_with("//")).map(|l| l.matches(w).count()).sum::<usize>());
                    if n != [0; 4] {
                        found.insert(e.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/"), n);
                    }
                }
            }
        }
        let known = [
            // Cmd+A and Cmd+H, inside of `Exec::input`
            ("exec/field.rs", [0, 0, 1, 0]),
            // only asks why there are none
            ("exec/press.rs", [1, 0, 0, 0]),
            // for a batch that only waits
            ("exec/run.rs", [1, 0, 0, 0]),
            ("exec/system.rs", [0, 0, 1, 0]),
            // for `Exec` itself
            ("lib.rs", [1, 0, 0, 0]),
            // only asks whether its phone is back
            ("onair.rs", [1, 0, 0, 0]),
            // what the two above end in
            ("real.rs", [0, 0, 1, 0]),
            // the pointer goes to a place, to see it move
            ("setup.rs", [0, 1, 0, 0]),
            // makes the hands, the nudge that keeps the phone awake, and the pointer that goes back before a finger is let go of
            ("unit.rs", [2, 1, 0, 1]),
            // the live page, while the user has control
            ("user.rs", [0, 0, 0, 1]),
        ];
        let known: std::collections::BTreeMap<String, [usize; 4]> = known.into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
        assert_eq!(found, known);
    }
}
