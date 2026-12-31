//! The program `usbcheck`: it stays with our own app and files, and goes on after an interruption.

mod mock;
#[path = "../examples/usbcheck.rs"]
#[allow(dead_code)]
mod program;

use std::sync::atomic::Ordering::SeqCst;
use std::sync::Arc;
use std::time::Duration;

use mock::{dict, UDID};
use plist::{Dictionary, Value};
use program::{verdict, End, Run};

struct Dir(std::path::PathBuf);
impl Dir {
    fn new() -> Dir {
        let d = std::env::temp_dir().join(format!("iphone-mcp-usbcheck-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&d).unwrap();
        Dir(d)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn phone() -> Arc<mock::Phone> {
    let m = mock::phone();
    m.clock.store(1_700_000_100, SeqCst);
    m.files.lock().unwrap().insert("/Documents".into(), None);
    m.file("/Documents/theirs.jsonl", 1_900_000_000, b"kept");
    *m.battery.lock().unwrap() = Some(dict! { "CycleCount": 312, "DesignCapacity": 4300, "NominalChargeCapacity": 3900, "Temperature": 2900, "Voltage": 4100, "ExternalConnected": true, "IsCharging": false, "Serial": "SECRET" });
    m
}

fn go(m: &Arc<mock::Phone>, d: &Dir) -> (Result<End, String>, String) {
    again(m, d, None)
}

fn again(m: &Arc<mock::Phone>, d: &Dir, step: Option<&str>) -> (Result<End, String>, String) {
    let mut out = Vec::new();
    let p = m.mux().phone(UDID);
    let r = Run { phone: &p, app: "com.x.shares", folder: &d.0, apart: Duration::ZERO }.all(step, &mut out);
    (r, String::from_utf8(out).unwrap())
}

fn ours(m: &mock::Phone) -> usize {
    m.files.lock().unwrap().keys().filter(|k| k.contains("usbcheck")).count()
}

fn line<'a>(text: &'a str, step: &str) -> &'a str {
    text.lines().find(|l| l.starts_with(&format!("{step}: "))).unwrap()
}

#[test]
fn only_our_app_and_our_files() {
    let (m, d) = (phone(), Dir::new());
    let (r, text) = go(&m, &d);
    assert!(r.is_ok(), "{r:?}");
    for s in ["app", "files", "battery", "power", "storage"] {
        assert!(line(&text, s).contains(": pass, "), "{text}");
    }
    // the simulated phone's clock stands still in 2023
    assert!(line(&text, "clock").contains("FAIL, clock -") && r == Ok(End { passed: 5, failed: 1, skipped: 0 }), "{text}");
    assert_eq!((ours(&m), m.files.lock().unwrap()["/Documents/theirs.jsonl"].clone()), (0, Some(b"kept".to_vec())));
    let asked = m.asked.lock().unwrap().clone();
    assert!(!asked.iter().any(|a| a == "Browse" || a.starts_with("PidList") || a.starts_with("StartActivity")), "{asked:?}");
    let looked: Vec<_> = asked.iter().filter(|a| a.starts_with("Lookup ")).collect();
    assert_eq!(looked, ["Lookup com.x.shares", "Lookup not.there.iphonemcp"]);
    for secret in ["SECRET", "com.x.shares", UDID, "aa:bb:cc", "Test phone", "theirs"] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }
    // what passed isn't done again
    let (r, text) = go(&m, &d);
    assert!(line(&text, "files").contains("skipped") && line(&text, "clock").contains("FAIL"));
    assert_eq!(r, Ok(End { passed: 0, failed: 1, skipped: 5 }));
    // unless it is asked for, and then nothing else is
    let (r, text) = again(&m, &d, Some("storage"));
    assert!(r == Ok(End { passed: 1, failed: 0, skipped: 0 }) && text.lines().count() == 1 && line(&text, "storage").contains(" 5: TotalDiskCapacity="), "{text}");
}

#[test]
fn an_interrupted_run_is_cleaned_up_by_the_next() {
    let (m, d) = (phone(), Dir::new());
    std::fs::create_dir(d.0.join("usbcheck")).unwrap();
    std::fs::write(d.0.join("usbcheck/state.txt"), "passed v5 app\npass storage\nfile usbcheck-1-1.txt\nfile ../theirs.jsonl\nfile theirs.jsonl\n").unwrap();
    m.file("/Documents/usbcheck-1-1.txt", 1, b"left");
    m.file("/Documents/usbcheck-9-1.txt", 1, b"not written down");
    let (_, text) = go(&m, &d);
    assert!(line(&text, "app").contains("skipped") && line(&text, "storage").contains(": pass, ") && line(&text, "files").contains("pass, 2 files"), "{text}");
    let f = m.files.lock().unwrap();
    assert!(!f.contains_key("/Documents/usbcheck-1-1.txt") && f.contains_key("/Documents/usbcheck-9-1.txt") && f.contains_key("/Documents/theirs.jsonl"));
}

#[test]
fn nothing_is_asked_when_the_phone_is_wanted() {
    for f in ["DROP", "STOP"] {
        let (m, d) = (phone(), Dir::new());
        std::fs::write(d.0.join(f), "").unwrap();
        assert!(go(&m, &d).0.is_err());
        assert!(m.asked.lock().unwrap().is_empty() && ours(&m) == 0);
    }
}

#[test]
fn only_our_id_is_taken() {
    assert!(program::is_ours("com.iphonemcp.inputprobe") && program::is_ours("AB12.com.iphonemcp.inputprobe"));
    assert!(!["com.bank", "", "xcom.iphonemcp.inputprobe", "com.iphonemcp.inputprobe.other"].iter().any(|i| program::is_ours(i)));
}

#[test]
fn the_battery_alone_is_read_every_time() {
    let (m, d) = (phone(), Dir::new());
    std::fs::create_dir(d.0.join("usbcheck")).unwrap();
    std::fs::write(d.0.join("usbcheck/state.txt"), "passed v5 battery\n").unwrap();
    let p = m.mux().phone(UDID);
    for _ in 0..2 {
        assert_eq!(program::level(&p, &d.0).unwrap(), "battery 81 charging yes");
    }
    // no pairing, and no other service than lockdown
    let asked = m.asked.lock().unwrap().clone();
    assert!(!asked.iter().any(|a| a.starts_with("pair") || a.starts_with("Lookup") || a == "Browse" || a.starts_with("IORegistry")), "{asked:?}");
    *m.without.lock().unwrap() = vec!["com.apple.mobile.battery"];
    assert!(program::level(&p, &d.0).is_ok_and(|s| s == "battery ? charging ?") || program::level(&p, &d.0).is_err());
    std::fs::write(d.0.join("DROP"), "").unwrap();
    m.asked.lock().unwrap().clear();
    assert!(program::level(&p, &d.0).is_err() && m.asked.lock().unwrap().is_empty());
}

#[test]
fn only_a_run_that_did_everything_says_passed() {
    let end = |passed, failed, skipped| End { passed, failed, skipped };
    let says = |e, a| verdict(&e, a);
    assert!(says(end(6, 0, 0), None).0.starts_with("PASSED") && says(end(6, 0, 0), None).1 == 0);
    for (e, a) in [(end(1, 0, 5), None), (end(0, 0, 6), None), (end(5, 1, 0), None), (end(0, 0, 0), None), (end(1, 0, 0), Some("storage")), (end(0, 1, 0), Some("storage"))] {
        assert!(!says(e, a).0.starts_with("PASSED"));
    }
    assert_eq!((says(end(1, 0, 5), None).1, says(end(5, 1, 0), None).1, says(end(1, 0, 0), Some("storage")).1), (4, 1, 0));
}
