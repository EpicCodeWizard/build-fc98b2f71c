//! Two iPhones on one PC, used at once: what is meant for one never reaches the other, and what Bluetooth does to both at once
//! waits until nobody is in the middle of something.

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use common::*;
use observer::Observer;
use pipe::Service;
use proto::wire::Call;
use proto::*;
use serde_json::{Value, json};
use testkit::{Place, Sim};

/// Two clients, each with an iPhone of their own.
fn two() -> (Rig, [Sim; 2]) {
    let ids = Arc::default();
    let sims = ["SIM-A", "SIM-B"].map(|u| Sim::sharing_ids(testkit::Config { udid: u.into(), name: format!("{u} phone"), ..Default::default() }, Arc::clone(&ids)));
    let pc = pc(sims.to_vec());
    let obs = Arc::new(Observer::new(pc.clone(), quick()));
    let user = User::default();
    user.sits_at(&obs, |_| Some(true));
    (Rig { pc, sim: sims[0].clone(), obs, me: client(1, "one"), user }, sims)
}

fn on(phone: &str, actions: Value) -> Call {
    let Call::Batch(b) = flat(actions) else { unreachable!() };
    Call::Batch(BatchArgs { phone: Some(phone.into()), observe: Some(Observe::None), ..b })
}

impl Rig {
    #[track_caller]
    fn does(&self, who: &pipe::Client, phone: &str, actions: Value) -> BatchResult {
        let a = self.call_as(who, on(phone, actions), &|| false).unwrap_or_else(|e| panic!("{phone}: {e:?}"));
        let b: BatchResult = serde_json::from_value(a.body).unwrap();
        assert!(b.ok, "{phone}: {b:?}");
        b
    }

    fn refused(&self, who: &pipe::Client, c: Call) -> Error {
        self.call_as(who, c, &|| false).map(|a| a.body).unwrap_err()
    }
}

fn repair(phone: &str) -> Call {
    Call::Setup(SetupArgs { action: SetupAction::Repair, phone: Some(phone.into()), confirm: false })
}

fn app(s: &Sim) -> Place {
    s.ui(|u| u.place.clone())
}

#[test]
fn with_two_and_none_named_nothing_is_done() {
    let (r, [a, b]) = two();
    // it doesn't help that only one of them is ready
    for ready in [true, false] {
        r.pc.change(1, |p| p.trusted = ready);
        let look = Call::Screen(ScreenArgs::default());
        let reboot = Call::Device { phone: None, cmd: DeviceCmd::Reboot { confirm: true } };
        let next = Call::Setup(SetupArgs { action: SetupAction::Repair, ..Default::default() });
        for c in [batch(json!([{ "do": "home" }]), "none"), look, reboot, next, Call::Diagnose { phone: None }] {
            let e = r.refused(&r.me, c);
            assert!(e.code == Code::BadRequest && e.closest.len() == 2 && e.detail.contains("nothing was done"), "{ready}: {e:?}");
        }
    }
    assert_eq!((a.inputs(), b.inputs(), a.calls().len() + b.calls().len(), r.pc.renewed()), (0, 0, 0, 0));
    r.pc.change(1, |p| p.trusted = true);
    // chosen once by this client, and only for it
    r.setup(json!({ "action": "select", "phone": "SIM-B phone" })).unwrap();
    r.good(json!([{ "do": "open_app", "name": "Notes" }]));
    assert_eq!((app(&a), app(&b), a.inputs()), (Place::Home, Place::App("Notes".into()), 0));
    assert_eq!(r.refused(&client(2, "two"), batch(json!([{ "do": "home" }]), "none")).code, Code::BadRequest);
}

#[test]
fn every_answer_and_every_line_says_which_phone() {
    let (r, _) = two();
    let lines = r.obs.watch_activity().unwrap();
    let a = r.call(on("SIM-B", json!([{ "do": "home" }]))).unwrap().body;
    assert_eq!(a["on_phone"], "SIM-B phone");
    // an error, too: this one has nothing else in it that tells
    r.pc.change(0, |p| p.mode = UsbMode::Apple);
    r.pc.admin.store(false, Relaxed);
    let e = r.refused(&r.me, on("SIM-A", json!([{ "do": "home" }])));
    assert!(e.detail.contains("SIM-A phone"), "{e:?}");
    r.pc.change(0, |p| p.mode = UsbMode::Control);
    let seen: Vec<_> = std::iter::from_fn(|| lines.recv_timeout(Duration::from_secs(5)).ok()).take(2).collect();
    assert!(seen[0].phone.ends_with("...IM-B") && seen[1].phone.ends_with("...IM-A"), "{seen:?}");
    // the log holds nothing personal
    assert!(seen.iter().all(|l| !l.phone.contains("phone")), "{seen:?}");
    // with one there is nothing to tell apart
    r.pc.change(0, |p| p.on_usb = false);
    let a = r.call(on("SIM-B", json!([{ "do": "home" }]))).unwrap().body;
    assert!(a.get("on_phone").is_none(), "{a}");
}

#[test]
fn both_are_used_at_once_and_nothing_strays() {
    let (r, [a, b]) = two();
    let (one, two) = (client(1, "one"), client(2, "two"));
    [&a, &b].into_iter().for_each(|s| s.ui(|u| u.recent.clear()));
    std::thread::scope(|s| {
        s.spawn(|| {
            for _ in 0..3 {
                // another app in between, as one opens where it was left
                r.does(&one, "SIM-A", json!([{ "do": "open_app", "name": "Settings" }, { "do": "tap", "text": "General", "expect": "Software Update" }, { "do": "home" }, { "do": "open_app", "name": "Photos" }, { "do": "home" }]));
            }
            r.does(&one, "SIM-A", json!([{ "do": "open_app", "name": "Settings" }]));
        });
        s.spawn(|| {
            for _ in 0..3 {
                r.does(&two, "SIM-B", json!([{ "do": "open_app", "name": "Notes" }, { "do": "home" }]));
            }
            r.does(&two, "SIM-B", json!([{ "do": "open_app", "name": "Notes" }]));
        });
    });
    assert_eq!((app(&a), app(&b)), (Place::App("Settings".into()), Place::App("Notes".into())));
    // nothing of the other one's was ever open, and nothing of it was tapped
    let seen = |s: &Sim| s.ui(|u| (u.recent.clone(), u.stack.clone()));
    assert_eq!((seen(&a), seen(&b)), ((vec!["Settings", "Photos"], vec!["Settings"]), (vec!["Notes"], vec!["Notes"])));
    // each has the phone of its own, and not the other's
    let e = r.refused(&one, on("SIM-B", json!([{ "do": "home" }])));
    assert!(e.code == Code::PhoneBusy && e.detail.contains("two") && e.detail.contains("SIM-B"), "{e:?}");
    // one leaves, and nothing happens to the other
    let before = b.inputs();
    r.obs.client_gone(&one);
    assert!(eventually(|| r.obs.status().phones.iter().any(|p| p.id == "SIM-A" && p.controlled_by.is_none())));
    assert!(r.obs.status().phones.iter().any(|p| p.id == "SIM-B" && p.controlled_by.as_deref() == Some("two")));
    assert!(b.inputs() >= before && app(&b) == Place::App("Notes".into()));
}

/// The same app on both, each with its own letter: every touch and every key is counted where it lands, round by round.
#[test]
fn each_touch_and_each_key_lands_on_its_own_phone() {
    let (r, sims) = two();
    let who = [client(1, "one"), client(2, "two")];
    let ids = ["SIM-A", "SIM-B"];
    for (w, id) in who.iter().zip(ids) {
        r.does(w, id, json!([{ "do": "open_app", "name": "Notes" }]));
    }
    let count = |s: &Sim| s.ui(|u| (u.touches, u.note.clone(), u.place.clone()));
    let at_first: Vec<_> = sims.iter().map(count).collect();
    for round in 1..=12u32 {
        // both begin at the same moment
        let go = std::sync::Barrier::new(2);
        std::thread::scope(|s| {
            for ((w, id), letter) in who.iter().zip(ids).zip(["a", "b"]) {
                let (r, go) = (&r, &go);
                s.spawn(move || {
                    go.wait();
                    let tap = json!({ "do": "tap", "at": [300, 600] });
                    r.does(w, id, json!([tap, { "do": "type", "text": letter.repeat(3) }, tap, { "do": "type", "text": letter }]));
                });
            }
        });
        for ((s, was), letter) in sims.iter().zip(&at_first).zip(["a", "b"]) {
            let want = (was.0 + 2 * round, letter.repeat(4 * round as usize), Place::App("Notes".into()));
            assert!(eventually(|| count(s) == want), "round {round}: {:?} instead of {want:?}", count(s));
        }
    }
    // and while one works alone, nothing at all reaches the other
    let still = sims[1].inputs() - sims[1].nudges();
    r.does(&who[0], ids[0], json!([{ "do": "tap", "at": [300, 600] }, { "do": "type", "text": "a" }, { "do": "home" }]));
    assert_eq!((sims[1].inputs() - sims[1].nudges(), count(&sims[1]).2), (still, Place::App("Notes".into())));
}

#[test]
fn a_batch_goes_on_only_where_it_was_begun() {
    let (r, [a, b]) = two();
    let c = on("SIM-A", json!([{ "do": "tap", "text": "Nowhere" }, { "do": "home" }]));
    let stopped: BatchResult = serde_json::from_value(r.call(c).unwrap().body).unwrap();
    let id = stopped.resume.expect("something to go on with");
    let (na, nb) = (a.inputs(), b.inputs());
    let go = |phone: Option<&str>| Call::Batch(BatchArgs { phone: phone.map(Into::into), actions: vec![Do::Skip.into()], resume: Some(id.clone()), observe: Some(Observe::None), ..Default::default() });
    let e = r.refused(&r.me, go(Some("SIM-B")));
    assert!(e.code == Code::BadRequest && e.detail.contains("SIM-A phone"), "{e:?}");
    assert_eq!((a.inputs(), b.inputs()), (na, nb));
    let done: BatchResult = serde_json::from_value(r.call(go(None)).unwrap().body).unwrap();
    assert!(done.ok && a.inputs() > na && b.inputs() == nb, "{done:?}");
}

/// The question named one iPhone, so the yes is for that one. Counter-check: without the id in `Grant` SIM-B opens it.
#[test]
fn a_yes_for_a_blocked_app_holds_on_the_phone_it_was_asked_for() {
    let ids = Arc::default();
    let sims = ["SIM-A", "SIM-B"].map(|u| Sim::sharing_ids(testkit::Config { udid: u.into(), name: "Same name".into(), ..Default::default() }, Arc::clone(&ids)));
    let pc = pc(sims.to_vec());
    let dir = std::env::temp_dir().join(format!("iphone-mcp-several-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let obs = Arc::new(Observer::new(pc.clone(), observer::Config { blocked: observer::blocked::Blocked::at(dir.join("apps.json")), ..quick() }));
    let user = User::default();
    user.sits_at(&obs, |_| Some(true));
    let r = Rig { pc, sim: sims[0].clone(), obs, me: client(1, "one"), user };
    let open = |phone: &str| serde_json::from_value::<BatchResult>(r.call(on(phone, json!([{ "do": "open_app", "name": "Settings" }]))).unwrap().body).unwrap();
    let not = |b: BatchResult| b.failed.is_some_and(|f| f.error.code == Code::NotPermitted);
    assert!(not(open("SIM-A")) && not(open("SIM-B")));
    let ask = |phone: &str| Call::Apps { phone: Some(phone.into()), cmd: AppsCmd::Ask { app: "Settings".into(), reason: "The task turns Wi-Fi off".into() } };
    r.call(ask("SIM-A")).unwrap();
    assert!(open("SIM-A").ok);
    let n = sims[1].inputs();
    assert!(not(open("SIM-B")));
    assert_eq!((sims[1].inputs(), app(&sims[1])), (n, Place::Home));
    // for the other one the user is asked as well, and two of one name are told apart
    r.call(ask("SIM-B")).unwrap();
    assert!(open("SIM-B").ok);
    let q: Vec<String> = r.user.asked().into_iter().map(|q| q.phone).collect();
    assert!(q.len() == 2 && q[0].starts_with("Same name (") && q[0].ends_with("...IM-A)") && q[1].ends_with("...IM-B)"), "{q:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Connecting again drops both phones. Counter-check: without `alone_on_air` in `repair` this fails at the first assertion.
#[test]
fn bluetooth_is_not_renewed_under_the_other_ones_hands() {
    let (r, [_, b]) = two();
    let (one, two) = (client(1, "one"), client(2, "two"));
    r.does(&two, "SIM-B", json!([{ "do": "open_app", "name": "Settings" }]));
    std::thread::scope(|s| {
        let busy = s.spawn(|| {
            r.does(&two, "SIM-B", json!([{ "do": "wait", "ms": 3000 }]));
            assert_eq!(r.pc.renewed(), 0, "in the middle of the other one's batch");
        });
        std::thread::sleep(Duration::from_millis(700));
        let mend = s.spawn(|| r.call_as(&one, repair("SIM-A"), &|| false).unwrap());
        // the pointer of the new connection sleeps, and the tap arrives all the same
        std::thread::sleep(Duration::from_millis(300));
        r.does(&client(2, "two"), "SIM-B", json!([{ "do": "tap", "text": "General", "expect": "Software Update" }]));
        busy.join().unwrap();
        mend.join().unwrap();
    });
    assert_eq!(r.pc.renewed(), 1);
    // and again for one that is woken only now
    r.call_as(&one, repair("SIM-A"), &|| false).unwrap();
    r.does(&two, "SIM-B", json!([{ "do": "tap", "text": "About", "expect": "Serial Number" }]));
    assert_eq!(b.ui(|u| u.stack.last().copied()), Some("About"));
}

/// A finger that `press` leaves down between two calls is work, too.
#[test]
fn nor_while_a_finger_is_down_there() {
    let (r, [_, b]) = two();
    let (one, two) = (client(1, "one"), client(2, "two"));
    r.does(&two, "SIM-B", json!([{ "do": "open_app", "name": "Settings" }]));
    r.does(&two, "SIM-B", json!([{ "do": "press", "text": "General" }]));
    assert!(b.held());
    std::thread::scope(|s| {
        let mend = s.spawn(|| r.call_as(&one, repair("SIM-A"), &|| false).unwrap());
        std::thread::sleep(Duration::from_millis(1500));
        assert!(b.held() && r.pc.renewed() == 0);
        // whoever has the finger down may take it away: that begins nothing
        let _ = r.call_as(&two, on("SIM-B", json!([{ "do": "release" }])), &|| false);
        mend.join().unwrap();
    });
    assert!(!b.held() && r.pc.renewed() == 1);
}

#[test]
fn the_keyboard_is_not_taken_from_both_for_one() {
    let (r, [a, b]) = two();
    let detach = json!([{ "do": "keyboard", "value": "detach" }]);
    let e = r.refused_in(&r.me, on("SIM-A", detach.clone()));
    assert!(e.code == Code::NotPermitted && e.detail.contains("SIM-B phone"), "{e:?}");
    assert_eq!((a.inputs(), b.inputs()), (0, 0));
    // alone it may
    r.pc.bonds.lock().unwrap().retain(|b| b.1 == 0);
    r.does(&r.me, "SIM-A", detach);
}

impl Rig {
    /// The error of a batch's step.
    #[track_caller]
    fn refused_in(&self, who: &pipe::Client, c: Call) -> Error {
        let v = self.call_as(who, c, &|| false).unwrap().body;
        serde_json::from_value::<BatchResult>(v).unwrap().failed.expect("a step that failed").error
    }
}

/// Whether a PC's Bluetooth holds two is not known, so the user hears of it when the second one doesn't come.
#[test]
fn a_second_one_that_does_not_connect_is_told_why_it_may_be() {
    let (r, [_, b]) = two();
    b.fault(testkit::Fault::BluetoothLost);
    let step = |phone: &str| r.setup(json!({ "action": "status", "phone": phone })).unwrap().step;
    let s = step("SIM-B").unwrap();
    assert!(s.contains("only one iPhone at a time") && s.contains("'SIM-A phone'"), "{s}");
    assert_eq!(step("SIM-A"), None);
    r.does(&r.me, "SIM-A", json!([{ "do": "home" }]));
}

#[test]
fn one_is_paused_and_the_other_goes_on() {
    let (r, [a, b]) = two();
    let (one, two) = (client(1, "one"), client(2, "two"));
    r.does(&one, "SIM-A", json!([{ "do": "open_app", "name": "Settings" }]));
    std::thread::scope(|s| {
        let held = s.spawn(|| r.call_as(&one, on("SIM-A", json!([{ "do": "press", "text": "General" }, { "do": "wait", "ms": 8000 }])), &|| false));
        let other = s.spawn(|| r.does(&two, "SIM-B", json!([{ "do": "wait", "ms": 2500 }, { "do": "open_app", "name": "Notes" }])));
        assert!(eventually(|| a.held()));
        let t = Instant::now();
        r.obs.paused_phones(vec!["SIM-A".into()]);
        assert!(!a.held() && t.elapsed() < Duration::from_secs(1), "let go of at once");
        let v: BatchResult = serde_json::from_value(held.join().unwrap().unwrap().body).unwrap();
        assert_eq!(v.failed.unwrap().error.code, Code::ControlPaused);
        other.join().unwrap();
    });
    assert_eq!(app(&b), Place::App("Notes".into()));
    let before = a.inputs();
    let sleep = Call::Device { phone: Some("SIM-A".into()), cmd: DeviceCmd::Sleep };
    for c in [on("SIM-A", json!([{ "do": "home" }])), sleep, repair("SIM-A")] {
        let e = r.refused(&one, c);
        assert!(e.code == Code::ControlPaused && e.user_action.as_ref().unwrap().contains("resume \"SIM-A phone\""), "{e:?}");
    }
    assert_eq!((a.inputs(), a.calls().len()), (before, 0));
    // looking stays open
    r.call_as(&one, Call::Screen(ScreenArgs { phone: Some("SIM-A".into()), ..Default::default() }), &|| false).unwrap();
    r.obs.paused_phones(Vec::new());
    r.does(&one, "SIM-A", json!([{ "do": "home" }]));
    // and a pause of all is one of both
    r.obs.paused(true);
    for p in ["SIM-A", "SIM-B"] {
        assert_eq!(r.refused(&one, on(p, json!([{ "do": "home" }]))).code, Code::ControlPaused, "{p}");
    }
}

/// The user's word is there before the phone is: by its name, in whatever letters.
#[test]
fn a_pause_by_name_waits_for_its_phone() {
    let (r, [a, _]) = two();
    r.obs.paused_phones(vec!["sim-a PHONE".into()]);
    let e = r.refused(&r.me, on("SIM-A", json!([{ "do": "home" }])));
    assert_eq!((e.code, a.inputs()), (Code::ControlPaused, 0), "{e:?}");
    r.does(&r.me, "SIM-B", json!([{ "do": "home" }]));
}

#[test]
fn stop_lets_go_of_both() {
    let (r, sims) = two();
    let who = [client(1, "one"), client(2, "two")];
    for (w, p) in who.iter().zip(["SIM-A", "SIM-B"]) {
        r.does(w, p, json!([{ "do": "open_app", "name": "Settings" }]));
    }
    std::thread::scope(|s| {
        for (w, p) in who.iter().zip(["SIM-A", "SIM-B"]) {
            let r = &r;
            s.spawn(move || r.call_as(w, on(p, json!([{ "do": "press", "text": "General" }, { "do": "wait", "ms": 8000 }])), &|| false));
        }
        assert!(eventually(|| sims.iter().all(Sim::held)));
        let t = Instant::now();
        r.obs.stopping();
        assert!(sims.iter().all(|s| !s.held()) && t.elapsed() < Duration::from_secs(1));
    });
    assert_eq!(r.pc.switches.load(Relaxed), 0);
}

/// The background process ends, and starts anew under a client that knows nothing of it. Meanwhile the user has taken the cable
/// to the other iPhone. Counter-check: with `whose` left out, the last batch reboots and presses on the wrong phone.
#[test]
fn after_a_new_start_an_unnamed_call_still_means_the_phone_from_before() {
    let file = std::env::temp_dir().join(format!("last-phones-{}.json", pipe::win::random_token()));
    let (r, [a, b]) = two();
    let anew = || {
        let obs = Arc::new(Observer::new(r.pc.clone(), observer::Config { whose: Some(file.clone()), ..quick() }));
        r.user.sits_at(&obs, |_| Some(true));
        obs
    };
    let home = || batch(json!([{ "do": "home" }]), "none");
    let call = |o: &Arc<Observer>, c: &pipe::Client, x: Call| o.call(c, x, &|_, _, _| {}, &|| false).map(|a| a.body);
    let (me, picky) = (pipe::Client { pid: 71, ..client(1, "one") }, pipe::Client { pid: 72, ..client(2, "two") });
    let plug = |a: bool, b: bool| {
        r.pc.change(0, |p| p.on_usb = a);
        r.pc.change(1, |p| p.on_usb = b);
    };
    plug(true, false);
    let first = anew();
    call(&first, &me, home()).unwrap();
    plug(true, true);
    call(&first, &picky, Call::Setup(SetupArgs { action: SetupAction::Select, phone: Some("SIM-A".into()), confirm: false })).unwrap();
    // it dies: nobody is told, and nothing is handed back
    drop(first);
    plug(false, true);
    let second = anew();
    let before = (a.inputs(), b.inputs());
    // the ids of connections begin anew as well
    let (me, picky) = (pipe::Client { id: 9, ..me }, pipe::Client { id: 8, ..picky });
    let reboot = || Call::Device { phone: None, cmd: DeviceCmd::Reboot { confirm: true } };
    for c in [home(), reboot()] {
        let e = call(&second, &me, c).unwrap_err();
        assert!(e.code == Code::BadRequest && e.detail.contains("used until now") && e.closest[0].contains("SIM-B"), "{e:?}");
    }
    assert!(call(&second, &picky, home()).is_err(), "it had selected the other one");
    assert_eq!(((a.inputs(), b.inputs()), b.calls().len()), (before, 0));
    // somebody else, who never used one, gets the only one there is
    let new = pipe::Client { pid: 73, ..client(3, "one") };
    call(&second, &new, home()).unwrap();
    second.client_gone(&new);
    // and whoever says which is understood
    call(&second, &me, on("SIM-B", json!([{ "do": "home" }]))).unwrap();
    call(&second, &me, home()).unwrap();
    let _ = std::fs::remove_file(&file);
}

/// The switch waits for its turn, and the user says pause meanwhile. Counter-check: without `may_change` behind `my_turn` the
/// driver is switched.
#[test]
fn a_driver_switch_that_waited_is_not_done_after_a_pause() {
    for alone in [false, true] {
        let (r, _) = two();
        r.pc.admin.store(true, Relaxed);
        let one = client(1, "one");
        let switch = Call::Device { phone: Some("SIM-A".into()), cmd: DeviceCmd::UsbMode { mode: UsbMode::Apple, force: true, confirm: true } };
        std::thread::scope(|s| {
            let long = s.spawn(|| r.call_as(&one, on("SIM-A", json!([{ "do": "wait", "ms": 6000 }])), &|| false));
            assert!(eventually(|| r.obs.status().busy));
            let waits = s.spawn(|| r.call_as(&one, switch.clone(), &|| false).map(|a| a.body));
            std::thread::sleep(Duration::from_millis(1000));
            if alone { r.obs.paused_phones(vec!["SIM-A".into()]) } else { r.obs.paused(true) }
            let e = waits.join().unwrap().unwrap_err();
            assert_eq!(e.code, Code::ControlPaused, "{e:?}");
            let _ = long.join().unwrap();
        });
        assert_eq!((r.pc.switches.load(Relaxed), r.pc.phones.lock().unwrap()[0].mode), (0, UsbMode::Control), "{alone}");
    }
}
