//! Which places on this PC the tools take. What counts as one is tested in `winbase::place`; here, that every tool asks.

mod common;

use common::*;
use proto::wire::Call;
use proto::*;
use serde_json::{Value, json};

fn cmd<T: serde::de::DeserializeOwned>(v: Value) -> T {
    serde_json::from_value(v.clone()).unwrap_or_else(|e| panic!("{v}: {e}"))
}

/// Every call that writes to `p`, or reads from it.
fn writes(p: &str) -> [(&'static str, Call); 5] {
    let files = |v| Call::Files { phone: None, cmd: cmd(v) };
    let logs = |v| Call::Logs { phone: None, cmd: cmd(v) };
    [
        ("pull", files(json!({ "action": "pull", "path": "Downloads/note.txt", "to": p }))),
        ("pull some", files(json!({ "action": "pull", "path": "Downloads", "match": "*.txt", "to": p }))),
        ("crash_pull", logs(json!({ "action": "crash_pull", "name": "Buddy-2026-12-26.ips", "to": p }))),
        ("packets", logs(json!({ "action": "packets", "seconds": 1, "to": p, "confirm": true }))),
        ("record", Call::Record { phone: None, cmd: cmd(json!({ "action": "start", "to": p })) }),
    ]
}

fn sends(p: &str) -> [(&'static str, Call); 2] {
    [
        ("push", Call::Files { phone: None, cmd: cmd(json!({ "action": "push", "from": p, "path": "Downloads/new.bin" })) }),
        ("install", Call::Apps { phone: None, cmd: cmd(json!({ "action": "install", "path": p, "confirm": true })) }),
    ]
}

#[test]
fn every_tool_asks_whether_it_may_write_or_send() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    let home = std::env::var("USERPROFILE").unwrap();
    let start = format!(r"{home}\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup\iphone-mcp-test.cmd");
    let there = std::env::temp_dir().join(format!("iphone-mcp-there-{}", std::process::id()));
    std::fs::write(&there, "mine").unwrap();
    for bad in [&*start, r"C:\Windows\iphone-mcp-test.txt", r"\\127.0.0.1\iphone-mcp-test\a.txt", r"C:\work\..\a.txt", r"C:\work\a.txt:x", &format!(r"{home}\.ssh\iphone-mcp-test")] {
        for (what, c) in writes(bad).into_iter().chain(sends(bad)) {
            let e = r.call(c).map(drop).expect_err(what);
            assert_eq!(e.code, Code::NotPermitted, "{what} {bad}: {e:?}");
        }
        assert!(!std::path::Path::new(bad).exists(), "{bad}");
    }
    assert!(r.sim.latest_recording().is_none() && !r.sim.has_file("Downloads/new.bin") && r.sim.calls().is_empty());
    // what is there is never replaced
    for (what, c) in writes(there.to_str().unwrap()) {
        let e = r.call(c).map(drop).expect_err(what);
        assert_eq!(e.code, Code::BadRequest, "{what}: {e:?}");
    }
    assert_eq!(std::fs::read(&there).unwrap(), b"mine");
    // an ordinary file goes without a question
    r.call(sends(there.to_str().unwrap())[0].1.clone()).unwrap();
    assert!(r.sim.has_file("Downloads/new.bin"));
    std::fs::remove_file(there).unwrap();
}
