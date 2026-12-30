//! What the phone is asked over USB: apps, files, crashes and the phone itself.

mod common;

use std::time::{Duration, Instant};

use common::*;
use proto::wire::Call;
use proto::*;
use serde_json::{Value, json};

struct Dir(std::path::PathBuf);
impl Dir {
    fn new(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("iphone-mcp-usb-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        Dir(d)
    }
    fn path(&self) -> &str {
        self.0.to_str().unwrap()
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn apps(r: &Rig, v: Value) -> Result<Value> {
    r.call(Call::Apps { phone: None, cmd: serde_json::from_value(v).unwrap() }).map(|a| a.body)
}
fn files(r: &Rig, v: Value) -> Result<Value> {
    r.call(Call::Files { phone: None, cmd: serde_json::from_value(v).unwrap() }).map(|a| a.body)
}
fn logs(r: &Rig, v: Value) -> Result<Value> {
    r.call(Call::Logs { phone: None, cmd: serde_json::from_value(v).unwrap() }).map(|a| a.body)
}
fn device(r: &Rig, v: Value) -> Result<Value> {
    r.call(Call::Device { phone: None, cmd: serde_json::from_value(v).unwrap() }).map(|a| a.body)
}

fn names(v: &Value) -> Vec<&str> {
    v.as_array().unwrap().iter().map(|a| a["name"].as_str().unwrap()).collect()
}

#[test]
fn what_identifies_the_phone_is_only_told_when_asked() {
    let r = rig();
    let v = device(&r, json!({ "action": "info" })).unwrap();
    assert!(v["percent"] == 81 && v["free_bytes"].is_u64() && v["time_zone"].is_string(), "{v}");
    assert!(v["available_bytes"].as_u64() > v["free_bytes"].as_u64() && v["storage_note"].is_string());
    let id = &r.sim.config().udid;
    assert!(!v.to_string().contains(&**id) && v.get("bluetooth_address").is_none() && v.get("battery").is_none() && v.get("orientation").is_none());
    let v = device(&r, json!({ "action": "info", "ids": true, "battery": true, "orientation": true })).unwrap();
    assert!(v["udid"] == **id && v["battery"]["cycles"] == 312 && v["orientation"] == "portrait", "{v}");
    assert!(v.get("missing").is_none());
}

#[test]
fn apps_with_sizes_places_and_whether_they_run() {
    let r = rig();
    let all = |v: Value| apps(&r, v).unwrap()["apps"].clone();
    let v = all(json!({ "action": "list", "system": true, "sizes": true, "limit": 2 }));
    let size = |i: usize| v[i]["app_bytes"].as_u64().unwrap();
    assert!(names(&v).len() == 2 && size(0) >= size(1));
    assert!(apps(&r, json!({ "action": "list", "system": true, "limit": 2 })).unwrap()["note"].as_str().unwrap().starts_with("2 of "));
    // names of folders only for an app that was named
    assert_eq!(apps(&r, json!({ "action": "list", "where": true })).unwrap_err().code, Code::BadRequest);
    let v = all(json!({ "action": "list", "query": "com.example.buddy", "where": true }));
    assert!(v[0]["where"].is_string(), "{v}");

    r.good(json!([{ "do": "open_app", "name": "Notes" }]));
    let v = all(json!({ "action": "list", "system": true, "running": true }));
    assert!(names(&v).contains(&"Notes") && !names(&v).contains(&"Clock") && v[0]["running"] == true, "{v}");
}

#[test]
fn waiting_for_an_app() {
    let r = rig();
    let v = apps(&r, json!({ "action": "wait", "app": "notes" })).unwrap();
    assert!(v["installed"] == true && v["bundle_id"] == "com.apple.mobilenotes" && v["note"].is_string());
    let t = Instant::now();
    let e = apps(&r, json!({ "action": "wait", "app": "Not there", "seconds": 1 })).unwrap_err();
    assert!(e.code == Code::WaitTimeout && e.retryable && t.elapsed() < WAIT, "{e:?}");
    // it arrives meanwhile
    std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_millis(500));
            r.sim.ui(|u| u.twin = Some("Fresh"));
        });
        let v = apps(&r, json!({ "action": "wait", "app": "Fresh", "seconds": 60 })).unwrap();
        assert!(v["bundle_id"] == "com.example.twin" && v["note"].is_null());
    });
    // two of one name are not told apart by it
    r.sim.ui(|u| u.twin = Some("Notes"));
    let e = apps(&r, json!({ "action": "wait", "app": "Notes" })).unwrap_err();
    assert!(e.code == Code::BadRequest && e.closest.len() == 2, "{e:?}");
}

#[test]
fn photos_are_counted_and_need_a_yes() {
    let r = rig();
    let v = files(&r, json!({ "action": "list", "path": "DCIM" })).unwrap();
    assert!(v["total"] == 1 && v["files"].as_array().unwrap().is_empty() && v["note"].is_string(), "{v}");
    let v = files(&r, json!({ "action": "list", "path": "DCIM", "newest": 5 })).unwrap();
    assert_eq!(names(&v["files"]), ["100APPLE/IMG_0001.JPG"]);

    let d = Dir::new("photos");
    for what in [json!({ "newest": 1 }), json!({ "match": "*.jpg" }), json!({})] {
        let single = what == json!({});
        let mut v = json!({ "action": "pull", "path": if single { "DCIM/100APPLE/IMG_0001.JPG" } else { "DCIM" }, "to": d.path() });
        v.as_object_mut().unwrap().extend(what.as_object().unwrap().clone());
        assert_eq!(files(&r, v.clone()).unwrap_err().code, Code::NotPermitted, "{v}");
        assert!(!d.0.exists());
    }
    let ask = json!({ "action": "pull", "path": "DCIM", "to": d.path(), "newest": 1, "confirm": true });
    let v = files(&r, ask.clone()).unwrap();
    assert!(v["complete"] == true && v["bytes"] == 1000 && v["saved"] == json!(["IMG_0001.JPG"]), "{v}");
    // never replaced
    let v = files(&r, ask).unwrap();
    assert!(v["complete"] == false && v["failed"][0]["why"].is_string(), "{v}");
}

#[test]
fn a_day_has_to_be_one() {
    let r = rig();
    for bad in ["yesterday", "2026-02-30"] {
        assert_eq!(files(&r, json!({ "action": "list", "path": "DCIM", "since": bad })).unwrap_err().code, Code::BadRequest);
    }
    files(&r, json!({ "action": "list", "path": "DCIM", "since": "2026-12-27" })).unwrap();
}

#[test]
fn crashes_in_short() {
    let r = rig();
    let v = logs(&r, json!({ "action": "crash", "app": "Buddy" })).unwrap();
    assert!(v["crashes"][0]["exception"] == "EXC_CRASH SIGABRT" && v["crashes"][0].get("version").is_none() && v["note"].is_null(), "{v}");
    let v = logs(&r, json!({ "action": "crash", "app": "Notes" })).unwrap();
    assert!(v["crashes"].as_array().unwrap().is_empty() && v["note"].is_string());
    let list = |v: Value| logs(&r, v).unwrap()["total"].clone();
    assert_eq!((list(json!({ "action": "crash_list", "app": "com.example.buddy" })), list(json!({ "action": "crash_list", "app": "Notes" }))), (json!(1), json!(0)));
}

#[test]
fn a_known_id_needs_no_list_of_the_others() {
    let r = rig();
    let start = r.sim.lists();
    let v = apps(&r, json!({ "action": "wait", "app": "com.example.buddy" })).unwrap();
    assert!(v["name"] == "Buddy" && v["installed"] == true, "{v}");
    let v = apps(&r, json!({ "action": "list", "query": "com.apple.mobilenotes", "sizes": true })).unwrap();
    assert!(names(&v["apps"]) == ["Notes"] && v["apps"][0]["app_bytes"] == 5_000_000, "{v}");
    let e = apps(&r, json!({ "action": "wait", "app": "com.example.none", "seconds": 1 })).unwrap_err();
    assert!(e.code == Code::WaitTimeout && e.detail.contains("has to be exact"), "{e:?}");
    assert_eq!(r.sim.lists(), start);
    // it arrives meanwhile, and a list from before is not used again
    apps(&r, json!({ "action": "list" })).unwrap();
    r.sim.ui(|u| u.twin = Some("Fresh"));
    apps(&r, json!({ "action": "wait", "app": "com.example.twin" })).unwrap();
    assert!(names(&apps(&r, json!({ "action": "list" })).unwrap()["apps"]).contains(&"Fresh"));
    // a name does need it
    let before = r.sim.lists();
    apps(&r, json!({ "action": "wait", "app": "Buddy" })).unwrap();
    assert_eq!(r.sim.lists(), before + 1);
    // an id that isn't there is still a word to look for
    let v = apps(&r, json!({ "action": "list", "query": "com.example.bud" })).unwrap();
    assert_eq!(names(&v["apps"]), ["Buddy"]);
}

#[test]
fn a_phone_that_holds_its_level_says_so() {
    let r = rig();
    let info = || device(&r, json!({ "action": "info" })).unwrap();
    assert!(info().get("not_charging").is_none());
    r.sim.ui(|u| u.hold = Some(phone::NoCharge::Held));
    let v = info();
    assert!(v["charging"] == false && v["plugged_in"] == true && v["not_charging"].as_str().unwrap().contains("held at 81 % by the phone itself for now (a charge limit or optimised charging)"), "{v}");
    // a code that nobody knows is not explained
    r.sim.ui(|u| u.hold = Some(phone::NoCharge::Other(16)));
    let v = info();
    let s = v["not_charging"].as_str().unwrap();
    assert!(s.contains("code 16") && !s.contains("limit"), "{s}");
}
