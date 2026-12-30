//! Which app is in front is always read from the iPhone's log: there is no switch for it. Seen from outside: only with the
//! log does `open_app` know that the right app came up.

mod common;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use common::*;
use observer::blocked::Blocked;
use serde_json::json;

/// A list as the program has it, with nothing of the user's on it.
fn empty_list() -> Blocked {
    static N: AtomicU32 = AtomicU32::new(0);
    let d = std::env::temp_dir().join(format!("iphone-mcp-front-log-{}-{}", std::process::id(), N.fetch_add(1, Relaxed)));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("apps.json"), r#"{"block":[],"allow":[],"revoked":{}}"#).unwrap();
    Blocked::at(d.join("apps.json"))
}

/// What `open_app` of Notes answers.
fn opened(config: observer::Config) -> String {
    let r = rig_alone(config);
    let (b, a) = r.batch(json!([{ "do": "open_app", "name": "Notes" }]));
    assert!(b.ok, "{b:?}");
    a.body.to_string()
}

#[test]
fn with_a_list_that_holds_nothing_the_log_is_read() {
    assert!(!opened(observer::Config { blocked: empty_list(), ..quick() }).contains("not proven"));
}

#[test]
fn the_programs_settings_read_the_log_whatever_the_list() {
    assert!(observer::Config::default().front_log);
}

#[test]
fn without_the_log_the_answer_names_the_cable_and_no_setting() {
    let said = opened(quick());
    assert!(said.contains("not proven") && said.contains("needs the cable") && !said.contains("IPHONE_MCP"), "{said}");
}

fn files(at: &Path, all: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(at).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            files(&p, all);
        } else if p.extension().is_some_and(|x| x == "rs" || x == "md" || x == "txt" || x == "json") {
            all.push(p);
        }
    }
}

/// The help and the errors are made of these files. README and docs are searched by the program's own test, `cli/tests/readme.rs`,
/// as a build machine may get the crates only.
#[test]
fn the_setting_that_was_has_left_no_trace() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut all = Vec::new();
    for c in std::fs::read_dir(root.join("crates")).unwrap().flatten() {
        if c.path().join("src").is_dir() {
            files(&c.path().join("src"), &mut all);
        }
    }
    assert!(all.len() > 100, "{}", all.len());
    for f in all {
        let text = String::from_utf8_lossy(&std::fs::read(&f).unwrap()).into_owned();
        assert!(!text.contains("FRONT_LOG"), "{}", f.display());
    }
}
