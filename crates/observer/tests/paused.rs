//! What `pause` and `stop` mean for everything that is no input: the phone stays as it is, and looking goes on.

mod common;

use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use common::*;
use pipe::Service;
use proto::wire::Call;
use proto::*;
use serde_json::{Value, json};

const PHOTO: &str = "DCIM/100APPLE/IMG_0001.JPG";

struct Dir(PathBuf);

impl Dir {
    fn new() -> Dir {
        let d = std::env::temp_dir().join(format!("iphone-mcp-paused-{}", pipe::win::random_token()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("a.txt"), "hello").unwrap();
        std::fs::write(d.join("a.ipa"), "PK").unwrap();
        Dir(d)
    }

    fn at(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().into()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn cmd<T: serde::de::DeserializeOwned>(v: Value) -> T {
    serde_json::from_value(v.clone()).unwrap_or_else(|e| panic!("{v}: {e}"))
}

/// Every call that is built, and whether it goes on while paused.
fn all(d: &Dir) -> Vec<(Call, bool)> {
    let phone = None::<String>;
    let apps = |v| Call::Apps { phone: phone.clone(), cmd: cmd(v) };
    let device = |v| Call::Device { phone: phone.clone(), cmd: cmd(v) };
    let logs = |v| Call::Logs { phone: phone.clone(), cmd: cmd(v) };
    let files = |v| Call::Files { phone: phone.clone(), cmd: cmd(v) };
    let notes = |v| Call::Notifications { phone: phone.clone(), cmd: cmd(v) };
    let setup = |a: &str| Call::Setup(cmd(json!({ "action": a, "confirm": true })));
    vec![
        (Call::Phones(PhonesArgs::default()), true),
        (Call::Screen(cmd(json!({ "force": true }))), true),
        (Call::Diagnose { phone: None }, true),
        (setup("status"), true),
        (setup("next"), false),
        (setup("repair"), false),
        (setup("forget"), false),
        (setup("wireless"), false),
        (setup("cable"), false),
        (batch(json!([{ "do": "home" }]), "none"), false),
        (batch(json!([{ "do": "wait", "ms": 1 }]), "none"), false),
        (apps(json!({ "action": "list" })), true),
        (apps(json!({ "action": "install", "path": d.at("a.ipa"), "confirm": true })), false),
        (apps(json!({ "action": "uninstall", "bundle_id": "com.example.buddy", "confirm": true })), false),
        (device(json!({ "action": "battery" })), true),
        (device(json!({ "action": "storage" })), true),
        (device(json!({ "action": "orientation" })), true),
        (device(json!({ "action": "jobs" })), true),
        (device(json!({ "action": "last_batch" })), true),
        (device(json!({ "action": "usb_mode", "mode": "apple", "confirm": true })), false),
        (device(json!({ "action": "reboot", "confirm": true })), false),
        (device(json!({ "action": "shut_down", "confirm": true })), false),
        (device(json!({ "action": "sleep" })), false),
        (device(json!({ "action": "post_notification", "name": "com.example.x", "confirm": true })), false),
        (logs(json!({ "action": "system", "seconds": 1, "max_lines": 3 })), true),
        (logs(json!({ "action": "crash_list" })), true),
        (logs(json!({ "action": "crash_pull", "name": "Buddy-2026-12-26.ips", "to": d.at("crash.ips") })), true),
        (logs(json!({ "action": "packets", "seconds": 1, "to": d.at("x.pcap"), "confirm": true })), false),
        (files(json!({ "action": "pull", "path": "Downloads/note.txt", "to": d.at("note.txt") })), true),
        (files(json!({ "action": "push", "from": d.at("a.txt"), "path": "Downloads/a.txt" })), false),
        (files(json!({ "action": "delete", "path": PHOTO, "confirm": true })), false),
        (notes(json!({ "action": "list" })), true),
        (notes(json!({ "action": "clear", "app": "Mail", "label": "Clear" })), true),
        (notes(json!({ "action": "clear", "app": "Mail", "label": "Clear", "confirm": true })), false),
        (notes(json!({ "action": "perform", "id": 1, "label": "Clear", "confirm": true })), false),
        (Call::Record { phone: None, cmd: cmd(json!({ "action": "status" })) }, true),
        (Call::Record { phone: None, cmd: cmd(json!({ "action": "start", "to": d.at("a.mp4") })) }, false),
    ]
}

#[test]
fn paused_the_phone_stays_as_it_is_and_reading_goes_on() {
    let (r, d) = (rig(), Dir::new());
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    r.sim.notify(Notification {
        id: 1, app_id: "com.apple.mobilemail".into(), app: "Mail".into(), title: "A".into(), subtitle: String::new(), message: "b".into(), date: String::new(),
        category: "email".into(), pre_existing: false, positive: None, negative: Some("Clear".into()),
    });
    r.obs.paused(true);
    let n = r.sim.inputs();
    for (c, reads) in all(&d) {
        match r.call(c.clone()) {
            Ok(_) => assert!(reads, "{c:?} went on"),
            Err(e) => assert!(!reads && e.code == Code::ControlPaused, "{c:?}: {e:?}"),
        }
    }
    assert_eq!((r.sim.inputs(), r.sim.calls(), r.pc.switches.load(Relaxed)), (n, Vec::new(), 0));
    assert!(r.sim.has_file(PHOTO) && !r.sim.has_file("Downloads/a.txt") && r.sim.latest_recording().is_none());
    assert!(!d.0.join("x.pcap").exists());
    r.obs.paused(false);
    r.call(Call::Files { phone: None, cmd: cmd(json!({ "action": "push", "from": d.at("a.txt"), "path": "Downloads/a.txt" })) }).unwrap();
    assert!(r.sim.has_file("Downloads/a.txt"));
}

/// Half way through a copy or the way of an app to the phone: it ends there, and nothing half is left under its name.
#[test]
fn what_is_under_way_ends_cleanly() {
    for stop in [false, true] {
        for (call, what) in [(json!({ "action": "push", "path": "Downloads/a.txt" }), "a.txt"), (json!({ "action": "install", "confirm": true }), "a.ipa")] {
            let (r, d) = (rig(), Dir::new());
            r.sim.copies_slowly(Duration::from_millis(200));
            let mut v = call.clone();
            v[if what == "a.txt" { "from" } else { "path" }] = d.at(what).into();
            if what == "a.txt" {
                v["path"] = "Downloads/a.txt".into();
            }
            let c = if what == "a.txt" { Call::Files { phone: None, cmd: cmd(v) } } else { Call::Apps { phone: None, cmd: cmd(v) } };
            let e = std::thread::scope(|s| {
                let t = s.spawn(|| r.call(c).map(drop).unwrap_err());
                std::thread::sleep(Duration::from_millis(500));
                if stop { r.obs.stopping() } else { r.obs.paused(true) }
                t.join().unwrap()
            });
            assert!(e.code == if stop { Code::Cancelled } else { Code::ControlPaused } && e.detail.contains("stopped in the middle"), "{what} {stop}: {e:?}");
            assert!(!r.sim.has_file("Downloads/a.txt") && r.sim.calls().is_empty(), "{what} {stop}");
        }
    }
}

/// The user takes the phone: what they do is not for the video, and what there is of it can be had.
#[test]
fn a_pause_ends_the_recording() {
    let (r, d) = (rig(), Dir::new());
    r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "wait_for", "stable": true }]));
    let record = |v| r.call(Call::Record { phone: None, cmd: cmd(v) });
    record(json!({ "action": "start", "to": d.at("a.mp4") })).unwrap();
    r.obs.paused(true);
    assert!(eventually(|| r.sim.latest_recording().is_none()));
    let a = record(json!({ "action": "stop" })).unwrap().body;
    assert!(a["file"].as_str().unwrap().ends_with("a.mp4") && a["note"].as_str().unwrap().contains("paused"), "{a}");
}
