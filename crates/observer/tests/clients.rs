//! Two phones, two clients, and a PC on which our driver can't be used: whose phone, recording and batch it is.

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use common::*;
use observer::Observer;
use phone::Eyes;
use pipe::Service;
use proto::wire::Call;
use proto::*;
use serde_json::json;
use testkit::Sim;

fn two() -> (Rig, Sim) {
    let ids = Arc::default();
    let sims: Vec<_> = ["SIM-A", "SIM-B"].map(|u| Sim::sharing_ids(testkit::Config { udid: u.into(), name: u.into(), ..Default::default() }, Arc::clone(&ids))).into();
    let pc = pc(sims.clone());
    let obs = Arc::new(Observer::new(pc.clone(), quick()));
    let user = User::default();
    user.sits_at(&obs, |_| Some(true));
    (Rig { pc, sim: sims[0].clone(), obs, me: client(1, "tester"), user }, sims[1].clone())
}

fn delete(phone: Option<&str>) -> Call {
    Call::Files { phone: phone.map(Into::into), cmd: FilesCmd::Delete { app: None, path: "Downloads/note.txt".into(), confirm: true } }
}

#[test]
fn a_call_that_names_no_phone_never_goes_to_another_one() {
    let (r, b) = two();
    r.pc.change(1, |p| (p.on_usb, p.mode) = (false, UsbMode::Apple));
    r.pc.admin.store(true, Relaxed);
    r.good(json!([{ "do": "open_app", "name": "Notes" }]));
    // the user takes the cable to the other iPhone
    r.pc.change(0, |p| p.on_usb = false);
    r.pc.change(1, |p| p.on_usb = true);
    let reboot = Call::Device { phone: None, cmd: DeviceCmd::Reboot { confirm: true } };
    for c in [batch(json!([{ "do": "home" }]), "none"), delete(None), reboot] {
        let e = r.call(c).map(drop).unwrap_err();
        assert!(e.code == Code::BadRequest && e.detail.contains("SIM-A") && e.detail.contains("`phone`") && e.closest[0].contains("SIM-B"), "{e:?}");
    }
    assert!(r.setup(json!({ "action": "next" })).unwrap_err().closest[0].contains("SIM-B"));
    assert_eq!((b.inputs(), b.calls().len(), r.pc.switches.load(Relaxed)), (0, 0, 0));
    // a question about the wrong phone would be worse than none
    std::thread::sleep(Duration::from_millis(300));
    assert!(r.user.asked().is_empty(), "{:?}", r.user.asked());
    // the user said so, and from then on it is that one
    r.call(delete(Some("SIM-B"))).unwrap();
    assert!(r.call(delete(None)).map(drop).unwrap_err().detail.contains("No such file"));
    let q = r.user.asked();
    assert!(q.len() == 2 && q.iter().all(|q| q.phone == "SIM-B" && q.what.contains("Downloads/note.txt")), "{q:?}");
    // somebody who used none yet gets the only one there is
    r.call_as(&client(2, "other"), Call::Device { phone: None, cmd: DeviceCmd::Orientation }, &|| false).unwrap();
}

fn start() -> Call {
    Call::Record { phone: None, cmd: RecordCmd::Start { to: r"C:\never-written.mp4".into(), audio: false, seconds: None, frames: None } }
}

fn stop() -> Call {
    Call::Record { phone: None, cmd: RecordCmd::Stop }
}

#[test]
fn a_recording_belongs_to_the_client_that_started_it() {
    let r = rig();
    let other = client(2, "other");
    r.good(json!([{ "do": "open_app", "name": "Notes" }]));
    // while the first one has the phone, nobody else records it
    let e = r.call_as(&other, start(), &|| false).map(drop).unwrap_err();
    assert_eq!(e.code, Code::PhoneBusy, "{e:?}");
    r.call(start()).unwrap();
    let e = r.call_as(&other, stop(), &|| false).map(drop).unwrap_err();
    assert!(e.code == Code::PhoneBusy && !e.detail.contains("never-written"), "{e:?}");
    assert!(r.sim.recording().is_some());
    // also when it is over: its place on the disk is not for others, but for the same client when it is back
    r.obs.client_gone(&r.me);
    assert!(eventually(|| r.sim.recording().is_none()));
    let e = r.call_as(&other, stop(), &|| false).map(|a| a.body).unwrap_err();
    assert!(!e.detail.contains("never-written"), "{e:?}");
    let back = r.call_as(&client(3, "tester"), stop(), &|| false).unwrap().body;
    assert!(back["file"].as_str().unwrap().contains("never-written"), "{back}");
}

#[test]
fn two_windows_of_one_client_are_two_clients() {
    let r = rig();
    let (one, two) = (client(1, "claude-code"), client(2, "claude-code"));
    let last = |c: &pipe::Client| r.call_as(c, Call::Device { phone: None, cmd: DeviceCmd::LastBatch }, &|| false).unwrap().body;
    // both are there
    assert!(last(&two)["batch"].is_null());
    r.call_as(&one, batch(json!([{ "do": "open_app", "name": "Notes" }]), "none"), &|| false).unwrap();
    assert!(last(&two)["batch"].is_null(), "{}", last(&two));
    assert_eq!(last(&one)["batch"], "r1");
    // a client that was started anew finds it again
    r.obs.client_gone(&one);
    assert_eq!(last(&client(3, "claude-code"))["batch"], "r1");
}

#[test]
fn a_driver_that_cannot_be_used_is_not_put_on_the_phone() {
    let r = rig();
    r.pc.change(0, |p| p.mode = UsbMode::Apple);
    r.pc.admin.store(true, Relaxed);
    r.pc.incomplete.store(true, Relaxed);
    let control = Call::Device { phone: None, cmd: DeviceCmd::UsbMode { mode: UsbMode::Control, force: false, confirm: true } };
    for c in [batch(json!([{ "do": "home" }]), "none"), control] {
        let e = r.call(c).map(drop).unwrap_err();
        assert!(e.detail.contains("libusb0.dll not found") && e.detail.contains("not changed") && e.user_action.is_some(), "{e:?}");
    }
    assert_eq!((r.pc.switches.load(Relaxed), r.pc.phones.lock().unwrap()[0].mode), (0, UsbMode::Apple));
    // the way back is always open
    r.pc.change(0, |p| p.mode = UsbMode::Control);
    r.call(Call::Device { phone: None, cmd: DeviceCmd::UsbMode { mode: UsbMode::Apple, force: false, confirm: true } }).unwrap();
}

/// A call of a client that has left ends after the same client has come to the phone again.
#[test]
fn an_old_call_does_not_end_a_new_lease() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Notes" }]));
    let wait = |ms: u64| batch(json!([{ "do": "wait", "ms": ms }]), "none");
    std::thread::scope(|s| {
        let old = s.spawn(|| r.call(wait(1500)).map(drop));
        std::thread::sleep(Duration::from_millis(500));
        r.obs.client_gone(&r.me);
        // waits for its turn, and has the phone from now on
        let new = s.spawn(|| r.call(wait(1500)).map(drop));
        let _ = old.join().unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let e = r.call_as(&client(2, "other"), wait(1), &|| false).map(drop).unwrap_err();
        assert_eq!(e.code, Code::PhoneBusy);
        new.join().unwrap().unwrap();
    });
    r.good(json!([{ "do": "wait", "ms": 1 }]));
}

/// Before iOS 17 AssistiveTouch may well be on, and no pointer shows.
#[test]
fn an_old_ios_is_not_taken_for_a_setting() {
    for (ios, old) in [("16.7.12", true), ("15.8.4", true), ("17.0.1", false), ("26.4.2", false), ("", false)] {
        let r = rig();
        *r.pc.ios.lock().unwrap() = Some(ios.into());
        r.pc.links.lock().unwrap().clear();
        r.sim.ui(|u| u.assistive = false);
        let s = r.next_until(|s| s.step.as_ref().is_some_and(|s| s.contains("AssistiveTouch") || s.contains("iOS 17")));
        let step = s.step.unwrap();
        assert_eq!((step.contains("iOS 17 or newer") && step.contains(&format!("has iOS {ios},")), step.contains("AssistiveTouch")), (old, !old), "{ios}: {step}");
        let e = r.call(batch(json!([{ "do": "home" }]), "none")).map(drop).unwrap_err();
        assert_eq!(e.code, if old { Code::PhoneNotReady } else { Code::AssistivetouchOff });
        assert_eq!(e.detail.contains("iOS 17 or newer"), old, "{e:?}");
        // the same of a phone that was ready once
        let r = rig();
        *r.pc.ios.lock().unwrap() = Some(ios.into());
        r.sim.ui(|u| u.assistive = false);
        let d = r.call(Call::Diagnose { phone: None }).unwrap().body.to_string();
        assert_eq!((d.contains("iOS 17 or newer"), d.contains("AssistiveTouch is off")), (old, !old), "{d}");
    }
}

#[test]
fn asleep_is_only_said_when_the_phone_says_that_it_is_locked() {
    let sleep = |says: Option<Option<bool>>| {
        let r = rig();
        r.sim.ui(|u| u.says_locked = says);
        let v = r.call(Call::Device { phone: None, cmd: DeviceCmd::Sleep }).unwrap().body;
        assert_eq!(r.sim.calls(), ["sleep"], "told once");
        v
    };
    assert_eq!(sleep(None)["asleep"], true);
    let awake = sleep(Some(Some(false)));
    assert!(awake["asleep"].is_null() && awake["note"].as_str().unwrap().contains("Not proven") && awake["note"].as_str().unwrap().contains("no passcode"), "{awake}");
    let silent = sleep(Some(None));
    assert!(silent["asleep"].is_null() && silent["note"].as_str().unwrap().contains("doesn't answer"), "{silent}");
}

/// A client that says nothing for a while loses the phone. What the next one does there is none of its video.
#[test]
fn a_recording_ends_when_another_client_takes_the_phone_over() {
    let sim = Sim::new(Default::default());
    let pc = pc(vec![sim.clone()]);
    let obs = Arc::new(Observer::new(pc.clone(), observer::Config { lease: Duration::from_millis(1200), ..quick() }));
    let user = User::default();
    user.sits_at(&obs, |_| Some(true));
    let r = Rig { pc, sim, obs, me: client(1, "tester"), user };
    let other = client(2, "other");
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    r.call(start()).unwrap();
    std::thread::sleep(Duration::from_millis(600));
    // looking is no taking over
    r.call_as(&other, Call::Record { phone: None, cmd: RecordCmd::Status }, &|| false).unwrap();
    assert!(r.sim.recording().is_some());
    std::thread::sleep(Duration::from_millis(1500));
    let a = r.call_as(&other, batch(json!([{ "do": "home" }]), "none"), &|| false).unwrap();
    assert!(a.body["ok"] == true, "{}", a.body);
    assert!(r.sim.recording().is_none(), "it films what the other one does");
    // the file is its owner's, in `stop` and in `start`
    let e = r.call_as(&other, stop(), &|| false).map(drop).unwrap_err();
    assert!(!e.detail.contains("never-written"), "{e:?}");
    std::thread::sleep(Duration::from_millis(1500));
    // told once, by itself
    let b = r.good(json!([{ "do": "wait", "ms": 10 }]));
    let why = "Another client took over the phone";
    assert!(b.notes.iter().any(|n| n.contains(why) && n.contains("`stop` gives the file")), "{b:?}");
    let b = r.good(json!([{ "do": "wait", "ms": 10 }]));
    assert!(!b.notes.iter().any(|n| n.contains(why)), "{b:?}");
    let s = r.call(stop()).unwrap().body;
    assert!(s["file"].as_str().unwrap().contains("never-written") && s["note"].as_str().unwrap().contains(why), "{s}");
}

/// Its inbox gave up on the old bond, and the new one has the same id.
#[test]
fn after_pairing_anew_the_notifications_are_asked_for_again() {
    let r = rig();
    r.good(json!([{ "do": "home" }]));
    let asked = r.pc.inboxes.load(Relaxed);
    r.good(json!([{ "do": "home" }]));
    assert_eq!(r.pc.inboxes.load(Relaxed), asked);
    r.pc.pairings.fetch_add(1, Relaxed);
    r.good(json!([{ "do": "home" }]));
    assert_eq!(r.pc.inboxes.load(Relaxed), asked + 1);
}

/// 64 places for one PC, not for all the clients it ever had.
#[test]
fn templates_of_a_client_that_left_make_room() {
    let r = rig();
    r.screen(json!({ "force": true })).unwrap();
    let at = r.at("Weather");
    let save = json!({ "save_template": [at[0] - 40.0, at[1] - 75.0, 80.0, 60.0] });
    for _ in 0..64 {
        r.screen(save.clone()).unwrap();
    }
    assert_eq!(r.screen(save.clone()).map(drop).unwrap_err().code, Code::BadRequest);
    r.obs.client_gone(&r.me);
    let next = client(2, "next");
    let call = |v: serde_json::Value| r.call_as(&next, Call::Screen(serde_json::from_value(v).unwrap()), &|| false);
    call(json!({ "force": true })).unwrap();
    call(save).unwrap();
}
