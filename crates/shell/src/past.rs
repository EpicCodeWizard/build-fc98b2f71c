//! The history that outlives a session. It holds how something was done, never with what: names of commands, choices,
//! numbers, switches and names of apps. A line with a label, a typed text, an address, a path or a code isn't written down;
//! the arrow keys still have it until the shell ends.

use std::path::Path;

use proto::item::TARGET;
use serde_json::Value;

use crate::grammar::{Step, What};
use crate::words::{self, Kind};

const MOST: usize = 500;

fn harmless(command: &str, field: &str, v: &Value) -> bool {
    let Some(c) = words::named(command).into_iter().next() else { return false };
    let app = matches!((command, field), ("open_app" | "close_app", "name")) || field == "app";
    match c.field(field).map(|f| &f.kind) {
        // places say what was pressed, and on a keypad that is a code
        _ if TARGET.contains(&field) => false,
        Some(Kind::Choice(_) | Kind::Yes | Kind::Number | Kind::Time(_)) => true,
        Some(Kind::List(few)) if !few.is_empty() => true,
        // a single key can be a letter of a password
        Some(Kind::Word) if field == "keys" => v.as_str().is_some_and(|k| k.contains('+') && k.len() > 3),
        Some(Kind::Text) => app,
        _ => false,
    }
}

fn may_be_kept(s: &Step) -> bool {
    match &s.what {
        What::Exit => false,
        What::Help(_) => false,
        What::Call { name, args, .. } => !matches!(*name, "type" | "code") && args.iter().all(|(k, v)| harmless(name, k, v) || k == "detail"),
    }
}

/// Marked as secret, so not even the arrow keys bring it back.
pub fn is_secret(v: &[Step]) -> bool {
    v.iter().any(|s| matches!(&s.what, What::Call { args, .. } if args.get("sensitive") == Some(&Value::Bool(true))))
}

pub fn load(file: &Path) -> Vec<String> {
    let t = std::fs::read_to_string(file).unwrap_or_default();
    let v: Vec<String> = t.lines().filter(|l| !l.trim().is_empty()).map(crate::say::safe).collect();
    v[v.len().saturating_sub(MOST)..].to_vec()
}

/// Adds the line if all of it may be kept. Losing the history is no reason to disturb anybody.
pub fn keep(file: &Path, steps: &[Step]) {
    if steps.is_empty() || !steps.iter().all(may_be_kept) {
        return;
    }
    let line = steps.iter().map(|s| s.line.replace('\n', " ")).collect::<Vec<_>>().join("; ");
    if let Some(d) = file.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    // two shells write one file: the one waits while the other reads and writes it
    let held = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(file.with_extension("lock"));
    if let Ok(f) = &held {
        let _ = f.lock();
    }
    let mut v = load(file);
    v.retain(|l| *l != line);
    v.push(line);
    let from = v.len().saturating_sub(MOST);
    let _ = std::fs::write(file, v[from..].join("\n") + "\n");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grammar::read;

    #[test]
    fn only_how_and_never_with_what() {
        let kept = |l: &str| read(l).unwrap().iter().all(may_be_kept);
        for l in ["home", "open Notes", "scroll down 2", "screen", "info with=battery", "key cmd+shift+a", "system_menu volume_up", "apps", "wait 2s", "close_app Notes", "setup repair"] {
            assert!(kept(l), "{l}");
        }
        for l in [
            "type hello", "type \"\" replace=yes", "tap Anna", "tap 100 200", "open Notes; type secret", "open_url https://a.example/?token=1", "key a", "key 7", "wait_for \"Your code is 123456\"",
            "home expect=Anna", "pull /DCIM/1.jpg D:\\files\\1.jpg", "notifications Messages match=Anna", "code Messages", "screen find=Anna", "home phone=\"Anna's iPhone\"", "picture D:\\files\\a.jpg",
        ] {
            assert!(!kept(l), "{l}");
        }
        assert!(is_secret(&read("type x sensitive=yes").unwrap()) && !is_secret(&read("type x").unwrap()));
    }

    #[test]
    fn two_shells_lose_none_of_each_others_lines() {
        let f = std::env::temp_dir().join(format!("shell-past-two-{}", std::process::id())).join("h.txt");
        std::thread::scope(|s| {
            for shell in 1..=8 {
                let f = &f;
                s.spawn(move || (0..25).for_each(|i| keep(f, &read(&format!("wait {}ms", shell * 1000 + i)).unwrap())));
            }
        });
        assert_eq!(load(&f).len(), 200);
        std::fs::remove_dir_all(f.parent().unwrap()).unwrap();
    }

    #[test]
    fn the_file_holds_the_last_ones_once() {
        let f = std::env::temp_dir().join(format!("shell-past-{}", std::process::id())).join("h.txt");
        for l in ["home", "open Notes", "type hunter2", "tap Anna", "home", "open Notes; tap Anna"] {
            keep(&f, &read(l).unwrap());
        }
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "open Notes\nhome\n");
        for i in 0..MOST + 20 {
            keep(&f, &read(&format!("wait {}ms", i + 100)).unwrap());
        }
        assert_eq!(load(&f).len(), MOST);
        std::fs::remove_dir_all(f.parent().unwrap()).unwrap();
    }
}
