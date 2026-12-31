//! Leases, setup, looking, services, diagnosis.

mod common;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::*;
use observer::{Config, Kept, Observer, Pace, Radio, Trusting};
use phone::Device;
use pipe::Service;
use proto::wire::Call;
use proto::*;
use serde_json::{Value, json};
use testkit::{Fault, Model, Place, Popup, Sim};

fn body(a: pipe::Answer) -> serde_json::Value {
    a.body
}

#[test]
fn an_image_is_sent_once() {
    let r = rig();
    let (v, a) = r.screen(json!({})).unwrap();
    assert!(!v.unchanged && a.images.len() == 1);
    let (v, a) = r.screen(json!({})).unwrap();
    assert!(v.unchanged && a.images.is_empty());
    assert_eq!(r.screen(json!({ "force": true })).unwrap().1.images.len(), 1);
    // another client has seen nothing yet
    let a = r.call_as(&client(2, "other"), Call::Screen(ScreenArgs::default()), &|| false).unwrap();
    assert_eq!(a.images.len(), 1);
    // text of a screen it can read by itself: answered, with a reminder; a region has a purpose
    let (v, a) = r.screen(json!({ "detail": "text" })).unwrap();
    assert!(a.images.is_empty() && v.text.unwrap().contains("Settings") && v.note.is_some() && v.lines.is_empty());
    let (v, _) = r.screen(json!({ "detail": "text", "region": [0, 80, 592, 200] })).unwrap();
    assert!(v.note.is_none());
    // the clock is in this one
    let (v, _) = r.screen(json!({ "detail": "text", "region": [0, 0, 592, 200] })).unwrap();
    assert!(v.note.unwrap().contains("zoom"));
    let (v, _) = r.screen(json!({ "detail": "text", "boxes": true })).unwrap();
    assert!(v.note.is_none() && !v.lines.is_empty());
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    assert!(r.screen(json!({})).unwrap().0.unchanged, "a batch ends with the image");
    // from afar several conversations are one client: the picture comes although it was sent before
    let wait = |force| Call::Batch(BatchArgs { actions: vec![serde_json::from_value(json!({ "do": "wait", "ms": 50 })).unwrap()], force, ..Default::default() });
    assert_eq!(r.call(wait(false)).unwrap().images.len(), 0);
    assert_eq!(r.call(wait(true)).unwrap().images.len(), 1);
    assert_eq!(r.screen(json!({ "zoom": [0, 0, 0, 1] })).unwrap_err().code, Code::BadRequest);
}

#[test]
fn a_client_without_eyes_gets_text_everywhere() {
    let r = rig();
    r.call(Call::Phones(PhonesArgs { default_view: Some(Observe::Text) })).unwrap();
    let (v, a) = r.screen(json!({})).unwrap();
    assert!(a.images.is_empty() && v.lines.iter().any(|l| l.text == "Notes"));
    let a = r.call(Call::Batch(BatchArgs { actions: vec![Do::Wait { ms: 20 }.into()], ..Default::default() })).unwrap();
    let b: BatchResult = serde_json::from_value(a.body).unwrap();
    assert!(a.images.is_empty() && !b.view.unwrap().lines.is_empty());
    // some clients say this and can see: when something is wrong they get both
    let a = r.call(Call::Batch(BatchArgs { actions: vec![Do::Home.into()], ..Default::default() })).unwrap();
    let b: BatchResult = serde_json::from_value(a.body).unwrap();
    assert!(b.notes[0].starts_with("Not sure") && a.images.len() == 1 && !b.view.unwrap().lines.is_empty());
}

#[test]
fn diff_names_what_changed() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    let id = r.screen(json!({ "force": true })).unwrap().0.frame_id;
    assert_eq!(r.screen(json!({ "diff": id })).unwrap().0.changed.unwrap().len(), 0);
    let at = r.at("Airplane Mode");
    r.batch_observe(json!([{ "do": "tap", "text": "Airplane Mode" }]), "none");
    let boxes = r.screen(json!({ "diff": id })).unwrap().0.changed.unwrap();
    assert!(boxes.iter().any(|b| b[1] < at[1] && b[1] + b[3] > at[1] - 5.0), "{boxes:?} {at:?}");
    assert_eq!(r.screen(json!({ "diff": 12_345_678 })).unwrap_err().code, Code::StaleFrame);
}

#[test]
fn one_client_controls_at_a_time() {
    let mut cfg = quick();
    cfg.lease = Duration::from_secs(8);
    let r = rig_with(testkit::Config::default(), cfg);
    let other = client(2, "other");
    r.good(json!([{ "do": "home" }]));
    let e = r.call_as(&other, batch(json!([{ "do": "home" }]), "none"), &|| false).unwrap_err();
    assert!(e.code == Code::PhoneBusy && e.detail.contains("tester") && e.retryable);
    // looking needs no lease
    r.call_as(&other, Call::Screen(ScreenArgs::default()), &|| false).unwrap();
    // the holder's own batch may take longer than the lease
    r.good(json!([{ "do": "wait", "ms": 9000 }]));
    assert!(r.obs.status().phones.iter().all(|p| p.controlled_by.as_deref() == Some("tester")));
    assert!(eventually(|| r.call_as(&other, batch(json!([{ "do": "home" }]), "none"), &|| false).is_ok()));
    // gone means gone at once
    r.obs.client_gone(&other);
    r.good(json!([{ "do": "home" }]));
    assert!(eventually(|| r.pc.done.lock().unwrap().iter().any(|d| d == "slow")));
}

#[test]
fn a_leased_phone_stays_awake() {
    let mut cfg = quick();
    cfg.nudge = Duration::from_millis(300);
    cfg.lease = Duration::from_secs(15);
    let r = rig_with(testkit::Config { auto_lock: Some(Duration::from_secs(6)), ..Default::default() }, cfg);
    r.good(json!([{ "do": "home" }]));
    std::thread::sleep(Duration::from_secs(9));
    assert!(!r.sim.ui(|u| u.locked()));
    r.good(json!([{ "do": "done" }]));
    assert!(eventually(|| r.sim.ui(|u| u.locked())), "it may sleep once it is handed back");
}

#[test]
fn the_trust_question_is_announced_once_and_a_no_is_final() {
    let sim = Sim::new(testkit::Config::default());
    let pc = pc(vec![sim.clone()]);
    let r = Rig { obs: Arc::new(Observer::new(pc.clone(), waiting())), pc, sim, me: client(1, "tester"), user: User::default() };
    let set = |t| r.pc.change(0, |p| (p.trusted, p.trusting) = (false, t));
    let next = |confirm: bool| r.setup(json!({ "action": "next", "confirm": confirm })).unwrap();
    let asked = || r.pc.done.lock().unwrap().iter().filter(|d| *d == "ask trust again").count();
    for (t, says) in [(Trusting::Asked, "tap Trust once"), (Trusting::Apple, "Apple's software"), (Trusting::Locked, "Unlock the iPhone. Then tap Trust once")] {
        set(t);
        let s = r.setup(json!({ "action": "status" })).unwrap();
        assert!(s.watching && !s.needs_confirm && s.step.as_ref().unwrap().contains(says), "{s:?}");
        assert!(s.step.unwrap().contains("Trust once"));
    }
    set(Trusting::Asked);
    // agreeing to nothing asks nothing
    next(true);
    assert_eq!(asked(), 0);

    // Don't Trust is news: it ends the wait
    let pc = r.pc.clone();
    let j = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        pc.change(0, |p| p.trusting = Trusting::Denied);
    });
    let t = Instant::now();
    let s = next(false);
    j.join().unwrap();
    assert!(t.elapsed() < WAIT && s.needs_confirm && !s.watching && s.step.unwrap().contains("Don't Trust was tapped"));
    assert!(next(false).needs_confirm);
    assert_eq!(asked(), 0);
    let s = next(true);
    assert!(!s.needs_confirm && s.step.unwrap().contains("tap Trust once"));
    assert_eq!(asked(), 1);
}

fn trust_popup(sim: &Sim) {
    sim.ui(|u| u.popup = Some(testkit::Popup::new("Trust This Computer?", "Your settings and data will be accessible.", &["Trust", "Don't Trust"])));
}

fn renewals(r: &Rig) -> usize {
    r.pc.done.lock().unwrap().iter().filter(|d| *d == "renewed").count()
}

#[test]
fn a_leftover_trust_question_is_cleared_once_and_told() {
    let r = rig();
    trust_popup(&r.sim);
    let e = r.call(batch(json!([{ "do": "home" }]), "none")).unwrap_err();
    assert!(e.code == Code::PhoneNotReady && e.retryable && e.detail.contains("renewed once") && e.detail.contains("Nothing of this batch was done"), "{e:?}");
    assert_eq!((renewals(&r), r.sim.inputs()), (1, 0));
    r.good(json!([{ "do": "home" }]));
    assert_eq!(renewals(&r), 1);

    // the same for a look at the screen, which still gives the picture
    let r = rig();
    trust_popup(&r.sim);
    let (v, a) = r.screen(json!({})).unwrap();
    assert!(v.note.unwrap().contains("the question is gone") && a.images.len() == 1);
    assert!(r.screen(json!({ "force": true })).unwrap().0.note.is_none());
    assert_eq!((renewals(&r), r.sim.inputs()), (1, 0));
}

#[test]
fn a_trust_question_that_stays_stops_all_input() {
    let r = rig();
    r.pc.clears.store(false, Relaxed);
    trust_popup(&r.sim);
    for _ in 0..3 {
        let e = r.call(batch(json!([{ "do": "home" }]), "none")).unwrap_err();
        assert!(e.code == Code::PhoneNotReady && e.detail.contains("Trust This Computer?"), "{e:?}");
        // this PC is trusted already, so nobody is sent to tap Trust right away, and nothing is promised
        assert!(e.user_action.as_ref().is_some_and(|a| !a.starts_with("Answer") && (a.contains("Don't tap") || a.contains("only if it stays"))) && !e.detail.contains("Nothing is sent"), "{e:?}");
    }
    assert!(r.screen(json!({})).unwrap().0.note.unwrap().contains("Trust This Computer?"));
    assert_eq!((renewals(&r), r.sim.inputs()), (1, 0), "once, and nothing was sent");
    // the user answers
    r.sim.ui(|u| u.popup = None);
    r.good(json!([{ "do": "home" }]));
}

/// `open_app` leaves Spotlight open for a name that the list doesn't have. That is no question, not even with one of its
/// words typed, and a real one that comes up over it is still seen.
#[test]
fn spotlight_left_open_is_no_trust_question_and_hides_none() {
    let r = rig();
    for name in ["Einstellungen", "Trust This Computer"] {
        let (b, _) = r.batch(json!([{ "do": "open_app", "name": name }]));
        assert_eq!(b.failed.unwrap().error.code, Code::AmbiguousTarget, "{name}");
        assert_eq!((r.sim.ui(|u| u.place.clone()), renewals(&r)), (Place::Spotlight, 0), "{name}");
        // the next call goes through
        assert!(r.screen(json!({ "force": true })).unwrap().0.note.is_none_or(|n| !n.contains("Trust")), "{name}");
        r.good(json!([{ "do": "open_app", "name": "Settings" }]));
        assert_eq!((r.stack(), renewals(&r)), (vec!["Settings"], 0), "{name}");
    }
    r.batch(json!([{ "do": "open_app", "name": "Einstellungen" }]));
    r.pc.clears.store(false, Relaxed);
    trust_popup(&r.sim);
    std::thread::sleep(Duration::from_millis(500));
    let n = r.sim.inputs() - r.sim.nudges();
    let e = r.call(batch(json!([{ "do": "tap", "at": [200, 140] }]), "none")).map(|a| a.body).unwrap_or_else(|e| json!({ "failed": e }));
    assert!(e["failed"]["detail"].as_str().is_some_and(|d| d.contains("Trust This Computer?")), "{e}");
    assert_eq!((r.sim.inputs() - r.sim.nudges(), r.sim.ui(|u| u.popup.is_some())), (n, true), "nothing was sent");
    r.sim.ui(|u| u.popup = None);
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
}

/// Between two steps, and nobody has read the picture with it: no work is done ahead here, as on a PC that is too slow for
/// it or behind something that never rests.
#[test]
fn a_trust_question_that_nobody_has_read_yet_stops_the_next_step() {
    let (w, h) = (591.0, 1280.0);
    for a in [
        json!({ "do": "tap", "at": [w * 0.5, h * 0.2] }),
        json!({ "do": "swipe", "direction": "up" }),
        json!({ "do": "drag", "from": { "at": [w * 0.5, h * 0.8] }, "to": { "at": [w * 0.5, h * 0.3] } }),
        json!({ "do": "key", "keys": "a" }),
        json!({ "do": "home" }),
        json!({ "do": "spotlight" }),
        json!({ "do": "open_app", "name": "Notes" }),
        json!({ "do": "type", "text": "a" }),
        json!({ "do": "scroll", "direction": "down" }),
    ] {
        let r = rig_with(testkit::Config::default(), Config { early: false, ..quick() });
        r.pc.clears.store(false, Relaxed);
        r.good(json!([{ "do": "open_app", "name": "Settings" }]));
        r.screen(json!({ "force": true })).unwrap();
        r.sim.fault_after(1, Fault::Popup(testkit::Popup::new("Trust This Computer?", "", &["Trust", "Don't Trust"])));
        let n = r.sim.inputs() - r.sim.nudges();
        let (b, _) = r.batch(json!([{ "do": "key", "keys": "esc" }, { "do": "wait", "ms": 400 }, a]));
        let f = b.failed.unwrap_or_else(|| panic!("{a}: it went on"));
        assert!(f.index == 2 && f.error.detail.contains("Trust This Computer?"), "{a}: {f:?}");
        assert_eq!((r.sim.inputs() - r.sim.nudges() - n, r.sim.ui(|u| u.popup.is_some())), (1, true), "{a}");
    }
}

#[test]
fn a_trust_question_is_left_alone_when_it_may_be_a_real_one() {
    // in the middle of a batch
    let r = rig();
    r.sim.fault_after(1, Fault::Popup(testkit::Popup::new("Trust This Computer?", "", &["Trust", "Don't Trust"])));
    let (b, _) = r.batch(json!([{ "do": "key", "keys": "esc" }, { "do": "wait_for", "text": "Trust This Computer?" }, { "do": "tap", "text": "Trust" }]));
    let f = b.failed.unwrap();
    assert!(f.index == 2 && f.error.detail.contains("Trust This Computer?"), "{f:?}");
    assert!(r.sim.ui(|u| u.popup.is_some()), "nobody tapped it");
    assert_eq!(renewals(&r), 0);
    // from a phone that doesn't take our record
    let sim = Sim::new(testkit::Config::default());
    let pc = pc(vec![sim.clone()]);
    let r = Rig { obs: Arc::new(Observer::new(pc.clone(), Config { trust_guard: true, ..quick() })), pc, sim, me: client(1, "tester"), user: User::default() };
    trust_popup(&r.sim);
    let trusts = |yes| r.pc.change(0, |p| p.trusted = yes);
    trusts(false);
    let _ = r.call(batch(json!([{ "do": "home" }]), "none")).unwrap_err();
    assert_eq!((renewals(&r), r.sim.inputs()), (0, 0));
}

#[test]
fn both_answers_to_the_trust_question_can_be_switched_off() {
    let with = |guard, reconnect| {
        let sim = Sim::new(testkit::Config::default());
        let pc = pc(vec![sim.clone()]);
        let c = Config { trust_guard: guard, trust_reconnect: reconnect, ..quick() };
        trust_popup(&sim);
        Rig { obs: Arc::new(Observer::new(pc.clone(), c)), pc, sim, me: client(1, "tester"), user: User::default() }
    };
    let r = with(true, false);
    r.call(batch(json!([{ "do": "home" }]), "none")).unwrap_err();
    assert_eq!((renewals(&r), r.sim.inputs()), (0, 0));
    let r = with(false, false);
    let _ = r.batch(json!([{ "do": "home" }]));
    assert_eq!(renewals(&r), 0);
    assert!(r.sim.inputs() > 0, "as before");
}

#[test]
fn setup_goes_from_nothing_to_ready_step_by_step() {
    let sim = Sim::new(testkit::Config { model: Model::PRO, ..Default::default() });
    sim.ui(|u| u.assistive = false);
    let pc = pc(vec![sim.clone()]);
    pc.links.lock().unwrap().clear();
    let bonds = std::mem::take(&mut *pc.bonds.lock().unwrap());
    pc.change(0, |p| (p.on_usb, p.trusted, p.mode) = (false, false, UsbMode::Apple));
    let obs = Arc::new(Observer::new(pc.clone(), waiting()));
    let r = Rig { pc: pc.clone(), sim: sim.clone(), obs, me: client(1, "tester"), user: User::default() };
    let next = || r.setup(json!({ "action": "next" })).unwrap();

    let t = Instant::now();
    let s = next();
    assert!(s.step.unwrap().contains("data cable") && t.elapsed() < WAIT, "told first, waited for later");
    assert_eq!(r.call(batch(json!([{ "do": "home" }]), "none")).unwrap_err().code, Code::NoPhone);

    // the user plugs it in while `next` waits
    let later = |ms: u64, f: Box<dyn FnOnce() + Send>| std::thread::spawn(move || (std::thread::sleep(Duration::from_millis(ms)), f()));
    let p = pc.clone();
    let j = later(300, Box::new(move || p.change(0, |p| p.on_usb = true)));
    let t = Instant::now();
    let s = next();
    assert!(s.step.unwrap().contains("Trust") && t.elapsed() < WAIT);
    j.join().unwrap();
    assert_eq!(r.call(batch(json!([{ "do": "home" }]), "none")).unwrap_err().code, Code::NotTrusted);

    pc.change(0, |p| p.trusted = true);
    let s = next();
    let step = s.step.unwrap();
    assert!(s.needs_confirm && step.contains("administrator") && step.contains("certificate"), "{step}");
    assert_eq!(pc.switches.load(Relaxed), 0);
    assert_eq!(r.screen(json!({})).unwrap_err().code, Code::AdminRequired);
    // no yes, no prompt
    assert!(next().needs_confirm);
    assert_eq!(pc.switches.load(Relaxed), 0);
    let s = r.setup(json!({ "action": "next", "confirm": true })).unwrap();
    assert!(s.step.unwrap().contains("DESK"));
    assert_eq!(pc.switches.load(Relaxed), 1);
    // the screen works already
    assert_eq!(r.screen(json!({})).unwrap().1.images.len(), 1);

    *pc.bonds.lock().unwrap() = bonds;
    let s = r.next_until(|s| s.step.as_ref().is_some_and(|s| s.contains("AssistiveTouch")));
    assert_eq!(s.phone.unwrap().state, PhoneState::HidReady);
    assert_eq!(r.call(batch(json!([{ "do": "home" }]), "none")).unwrap_err().code, Code::AssistivetouchOff);
    // the hint follows the user through Settings
    sim.ui(|u| {
        u.open_app("Settings");
        u.stack = vec!["Settings"];
    });
    let hint = || r.setup(json!({ "action": "status" })).unwrap().step.unwrap();
    assert!(eventually(|| hint().starts_with("Tap Accessibility")), "{}", hint());

    let sm = sim.clone();
    let j = later(400, Box::new(move || sm.ui(|u| u.assistive = true)));
    let s = r.next_until(|s| s.ready);
    j.join().unwrap();
    assert!(s.step.is_none(), "{s:?}");
    assert_eq!(s.phone.unwrap().state, PhoneState::Ready);
    r.good(json!([{ "do": "home" }]));
}

/// Before a pairing all devices in range look alike. The phone on the cable is the one whose screen shows the code.
#[test]
fn a_new_pairing_has_to_show_its_code_on_the_phone_that_is_set_up() {
    let ids = Arc::default();
    let sims: Vec<_> = ["SIM-A", "SIM-B"].map(|u| Sim::sharing_ids(testkit::Config { udid: u.into(), name: u.into(), ..Default::default() }, Arc::clone(&ids))).into();
    let pc = pc(sims.clone());
    pc.links.lock().unwrap().clear();
    pc.bonds.lock().unwrap().clear();
    let r = Rig { pc: pc.clone(), sim: sims[0].clone(), obs: Arc::new(Observer::new(pc.clone(), quick())), me: client(1, "tester"), user: User::default() };
    assert!(pc.window.lock().unwrap().is_none(), "closed unless setup waits");
    let s = r.setup(json!({ "action": "next", "phone": "SIM-A" })).unwrap();
    assert!(s.step.unwrap().contains("Settings > Bluetooth"));
    let shows = pc.window.lock().unwrap().clone().expect("setup waits for the phone");
    let ask = |sim: &Sim, code: &str| sim.ui(|u| u.popup = Some(testkit::Popup::new("Bluetooth Pairing Request", &format!("Confirm that code {code} is shown on DESK."), &["Cancel", "Pair"])));
    assert!(!shows("482913"), "a stranger in range");
    ask(&sims[1], "482913");
    assert!(!shows("482913"), "another iPhone of the user, which isn't set up now");
    ask(&sims[0], "482913");
    assert!(eventually(|| shows("482913")) && !shows("771204"));
    // the user takes the phone back
    r.obs.paused(true);
    assert!(!shows("482913"));
    r.obs.paused(false);
    // paired: closed again
    *pc.bonds.lock().unwrap() = vec![("bond-0".into(), 0)];
    sims[0].ui(|u| u.popup = None);
    assert!(eventually(|| r.setup(json!({ "action": "next", "phone": "SIM-A" })).unwrap().ready));
    assert!(pc.window.lock().unwrap().is_none());
}

#[test]
fn the_pointer_test_tells_two_phones_apart() {
    let ids = Arc::default();
    let sims: Vec<_> = ["SIM-A", "SIM-B"].map(|u| Sim::sharing_ids(testkit::Config { udid: u.into(), name: u.into(), ..Default::default() }, Arc::clone(&ids))).into();
    let pc = pc(sims.clone());
    pc.links.lock().unwrap().clear();
    // the bonds are the other way round than anybody would guess
    *pc.bonds.lock().unwrap() = vec![("bond-x".into(), 1), ("bond-y".into(), 0)];
    let obs = Arc::new(Observer::new(pc.clone(), quick()));
    let r = Rig { pc: pc.clone(), sim: sims[0].clone(), obs, me: client(1, "tester"), user: User::default() };
    // no phone is ready and two are here
    let e = r.setup(json!({ "action": "next" })).unwrap_err();
    assert!(e.code == Code::BadRequest && e.closest.len() == 2);
    for (udid, bond) in [("SIM-A", "bond-y"), ("SIM-B", "bond-x")] {
        assert!(eventually(|| r.setup(json!({ "action": "next", "phone": udid })).unwrap().ready));
        assert_eq!(pc.links.lock().unwrap()[udid].bond, bond);
    }
    // only the selected one gets input
    r.setup(json!({ "action": "select", "phone": "SIM-B" })).unwrap();
    let acted = || sims[0].inputs() - sims[0].nudges();
    let n = acted();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    assert_eq!((acted(), sims[1].ui(|u| u.stack.clone())), (n, vec!["Settings"]));
}

#[test]
fn an_unverified_phone_gets_no_input() {
    let r = rig();
    r.pc.links.lock().unwrap().get_mut("SIM-0001").unwrap().verified = false;
    let e = r.call(batch(json!([{ "do": "home" }]), "none")).unwrap_err();
    assert_eq!((e.code, r.sim.inputs()), (Code::PhoneNotReady, 0));
}

#[test]
fn repair_goes_in_stages_and_asks_before_it_hurts() {
    let r = rig_with(testkit::Config::default(), quick());
    r.sim.fault(Fault::BluetoothLost);
    let repair = |confirm: bool| r.setup(json!({ "action": "repair", "confirm": confirm }));
    let done = || r.pc.done.lock().unwrap().iter().filter(|d| !["fast", "slow"].contains(&d.as_str())).cloned().collect::<Vec<_>>();
    let s = repair(false).unwrap();
    assert!(s.needs_confirm && s.step.unwrap().contains("other Bluetooth devices"));
    assert_eq!(done(), ["advertising"]);
    // no yes to the radio: the next stage, which needs one too
    let s = repair(false).unwrap();
    assert!(s.needs_confirm && s.step.unwrap().contains("forget"));
    assert_eq!(done(), ["advertising"]);
    let s = repair(true).unwrap();
    assert!(s.step.unwrap().contains("Forget This Device"));
    assert_eq!(done(), ["advertising", "forget"]);
    assert!(r.pc.links.lock().unwrap().is_empty());
}

#[test]
fn forgetting_needs_a_yes() {
    let r = rig();
    assert_eq!(r.setup(json!({ "action": "forget" })).unwrap_err().code, Code::NotPermitted);
    assert_eq!(r.pc.links.lock().unwrap().len(), 1);
    let s = r.setup(json!({ "action": "forget", "confirm": true })).unwrap();
    assert!(s.step.unwrap().contains("Forget This Device"));
    assert!(s.notes.iter().any(|n| n.contains("Old iPhone") && n.contains("not removed")), "{:?}", s.notes);
    assert!(r.pc.links.lock().unwrap().is_empty());
}

#[test]
fn usb_modes_hold_until_the_agent_switches_back() {
    let r = rig();
    r.pc.admin.store(true, Relaxed);
    let mode = |m: &str| r.call(Call::Device { phone: None, cmd: serde_json::from_value(json!({ "action": "usb_mode", "mode": m })).unwrap() });
    r.screen(json!({})).unwrap();
    mode("apple").unwrap();
    assert_eq!(r.screen(json!({})).unwrap_err().code, Code::WrongUsbMode);
    assert_eq!(r.call(batch(json!([{ "do": "home" }]), "none")).unwrap_err().code, Code::WrongUsbMode);
    // services still answer
    assert_eq!(body(r.call(Call::Device { phone: None, cmd: DeviceCmd::Battery }).unwrap())["percent"], 81);
    mode("control").unwrap();
    r.screen(json!({})).unwrap();
    r.pc.refuse_switch.store(true, Relaxed);
    let e = mode("apple").unwrap_err();
    assert!(e.code == Code::UsbSwitchFailed && e.detail.contains("`control`"), "{e:?}");
    r.pc.refuse_switch.store(false, Relaxed);
    // a recording is not cut off
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    r.call(Call::Record { phone: None, cmd: RecordCmd::Start { to: r"C:\never-written.mp4".into(), audio: false, seconds: None, frames: None } }).unwrap();
    assert!(r.obs.status().busy);
    assert_eq!(mode("apple").unwrap_err().code, Code::NotPermitted);
    // unless the agent insists
    r.call(Call::Device { phone: None, cmd: DeviceCmd::UsbMode { mode: UsbMode::Apple, force: true, confirm: false } }).unwrap();
    assert!(!r.obs.status().busy);
    // without the helper a switch back would show a prompt
    r.pc.admin.store(false, Relaxed);
    assert_eq!(mode("control").unwrap_err().code, Code::AdminRequired);
}

#[test]
fn a_recording_that_a_forced_mode_change_cut_short_is_kept() {
    let r = rig();
    r.pc.admin.store(true, Relaxed);
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    let record = |cmd| r.call(Call::Record { phone: None, cmd });
    record(RecordCmd::Start { to: r"C:\never-written.mp4".into(), audio: false, seconds: None, frames: None }).unwrap();
    r.call(Call::Device { phone: None, cmd: DeviceCmd::UsbMode { mode: UsbMode::Apple, force: true, confirm: false } }).unwrap();
    let kept = body(record(RecordCmd::Stop).unwrap());
    assert!(kept["file"].as_str().is_some_and(|f| f.ends_with("never-written.mp4")) && kept["note"].as_str().is_some_and(|n| n.contains("The USB mode was changed")), "{kept}");
}

#[test]
fn an_inbox_made_anew_is_told_the_names_of_the_apps() {
    let r = rig();
    r.screen(json!({})).unwrap();
    let list = |app: &str| r.call(Call::Notifications { phone: None, cmd: serde_json::from_value(json!({ "action": "list", "app": app })).unwrap() });
    list("Messages").unwrap();
    r.call(Call::Apps { phone: None, cmd: serde_json::from_value(json!({ "action": "list" })).unwrap() }).unwrap();
    let told = || r.pc.done.lock().unwrap().iter().filter(|d| d.starts_with("know_apps")).count();
    let before = told();
    assert!(before > 0);
    // paired anew: another inbox, while the list of apps is still held and so not read again
    r.pc.pairings.fetch_add(1, Relaxed);
    list("Messages").unwrap();
    assert!(told() > before);
}

#[test]
fn gated_actions_need_a_yes() {
    let r = rig();
    let dev = |cmd| r.call(Call::Device { phone: None, cmd });
    assert_eq!(dev(DeviceCmd::Reboot { confirm: false }).unwrap_err().code, Code::NotPermitted);
    assert_eq!(dev(DeviceCmd::ShutDown { confirm: false }).unwrap_err().code, Code::NotPermitted);
    let apps = |cmd| r.call(Call::Apps { phone: None, cmd });
    assert_eq!(apps(AppsCmd::Uninstall { bundle_id: "com.example.buddy".into(), confirm: false }).unwrap_err().code, Code::NotPermitted);
    let files = |cmd| r.call(Call::Files { phone: None, cmd });
    let photo = "DCIM/100APPLE/IMG_0001.JPG";
    assert_eq!(files(FilesCmd::Delete { app: None, path: photo.into(), confirm: false }).unwrap_err().code, Code::NotPermitted);
    assert!(r.sim.calls().is_empty());
    dev(DeviceCmd::Reboot { confirm: true }).unwrap();
    apps(AppsCmd::Uninstall { bundle_id: "com.example.buddy".into(), confirm: true }).unwrap();
    files(FilesCmd::Delete { app: None, path: photo.into(), confirm: true }).unwrap();
    assert_eq!(r.sim.calls(), ["reboot", "uninstall com.example.buddy"]);
}

#[test]
fn services_answer() {
    let r = rig();
    let list = body(r.call(Call::Apps { phone: None, cmd: AppsCmd::List { system: false, query: None, running: false, sizes: false, place: false, limit: None } }).unwrap());
    assert_eq!(list["apps"].as_array().unwrap().len(), 3);
    let list = body(r.call(Call::Apps { phone: None, cmd: AppsCmd::List { system: true, query: Some("safa".into()), running: false, sizes: false, place: false, limit: None } }).unwrap());
    assert_eq!(list["apps"][0]["bundle_id"], "com.apple.mobilesafari");
    let t = Instant::now();
    let log = body(r.call(Call::Logs { phone: None, cmd: LogsCmd::System { seconds: Some(30), process: Some("SpringBoard".into()), contains: None, max_lines: Some(10) } }).unwrap());
    assert!(log["lines"].as_array().unwrap().len() == 10 && log["cut_off"] == true && t.elapsed() < Duration::from_secs(30));
    let to = std::env::temp_dir().join(format!("iphone-mcp-observer-{}", std::process::id()));
    let pull = |to: &str| r.call(Call::Files { phone: None, cmd: FilesCmd::Pull { app: None, path: "Downloads/note.txt".into(), to: to.into(), newest: None, matching: None, confirm: false } });
    assert_eq!(pull("relative.txt").unwrap_err().code, Code::BadRequest);
    assert_eq!(body(pull(to.to_str().unwrap()).unwrap())["bytes"], 5);
    std::fs::remove_file(to).unwrap();
    assert_eq!(body(r.call(Call::Device { phone: None, cmd: DeviceCmd::Orientation }).unwrap())["name"], "portrait");
}

fn note(id: u32, app: &str, message: &str, category: &str, pre_existing: bool) -> Notification {
    Notification {
        id, app_id: format!("com.{app}"), app: app.into(), title: "Title".into(), subtitle: String::new(), message: message.into(), date: "2026-12-27T14:05:01".into(),
        category: category.into(), pre_existing, positive: Some("Answer".into()), negative: None,
    }
}

#[test]
fn notifications_and_codes() {
    let r = rig();
    let go = |cmd: serde_json::Value| r.call(Call::Notifications { phone: None, cmd: serde_json::from_value(cmd).unwrap() });
    r.sim.notify(note(1, "Shop", "Your code is 111222", "other", true));
    r.sim.notify(note(2, "Phone", "Ann is calling", "incoming_call", false));
    // without an app nothing is read, and the answer says so
    let a = go(json!({ "action": "list" })).unwrap();
    let b = body(a);
    assert_eq!(b["apps"], json!([{ "app": "Shop", "app_id": "com.Shop", "count": 1 }, { "app": "Phone", "app_id": "com.Phone", "count": 1 }]));
    assert!(!b.to_string().contains("111222") && !b.to_string().contains("Ann"), "{b}");
    for cmd in [json!({ "action": "list", "contains": "code" }), json!({ "action": "wait" }), json!({ "action": "code" }), json!({ "action": "code", "any_age": true })] {
        let e = go(cmd.clone()).unwrap_err();
        assert!(e.code == Code::BadRequest && e.detail.contains("`app`"), "{cmd}: {e:?}");
    }
    assert!(r.sim.read_out().is_empty());
    assert_eq!(body(go(json!({ "action": "list", "app": "shop" })).unwrap())["notifications"].as_array().unwrap().len(), 1);
    assert_eq!(r.sim.read_out(), ["shop"]);
    let none = body(go(json!({ "action": "list", "app": "Shoop" })).unwrap());
    assert!(none["apps_with_some"].as_array().unwrap().contains(&json!("Shop")), "{none}");
    let sim = r.sim.clone();
    let j = std::thread::spawn(move || (std::thread::sleep(Duration::from_millis(300)), sim.notify(note(3, "Shop", "Your code is 333444", "other", false))));
    // not the old one
    assert_eq!(body(go(json!({ "action": "code", "app": "Shop", "seconds": 60 })).unwrap())["app"], "Shop");
    j.join().unwrap();
    assert_eq!(go(json!({ "action": "wait", "app": "Shop", "seconds": 1 })).unwrap_err().code, Code::WaitTimeout);
    // always a yes, and the button by its exact name: nothing is pressed otherwise
    r.sim.notify(note(4, "Chat", "Coming?", "social", false));
    assert_eq!(go(json!({ "action": "perform", "id": 4, "label": "Answer", "confirm": true })).unwrap_err().code, Code::BadRequest, "never read");
    for app in ["Phone", "Chat"] {
        go(json!({ "action": "list", "app": app })).unwrap();
    }
    for id in [2, 4] {
        assert_eq!(go(json!({ "action": "perform", "id": id, "label": "Answer" })).unwrap_err().code, Code::NotPermitted);
    }
    for (id, label) in [(2, "answer"), (2, "Decline"), (2, ""), (77, "Answer")] {
        assert_eq!(go(json!({ "action": "perform", "id": id, "label": label, "confirm": true })).unwrap_err().code, Code::BadRequest, "{label}");
    }
    assert!(r.sim.calls().is_empty());
    let b = body(go(json!({ "action": "perform", "id": 2, "label": "Answer", "confirm": true })).unwrap());
    assert_eq!((r.sim.calls(), &b["gone"]), (vec!["press 2 true".to_string()], &json!(false)));
    // the age comes with it, and a code from long ago is not handed out as if it were new
    let b = body(go(json!({ "action": "code", "app": "Shop", "seconds": 60 })).unwrap());
    assert!(b.get("code").is_none() && b["age_seconds"].as_u64().is_some_and(|a| a < 100), "{b}");
    r.sim.notify_before(note(5, "Bank", "Your code is 555666", "other", false), Duration::from_secs(301));
    let e = go(json!({ "action": "code", "app": "Bank", "seconds": 1 })).unwrap_err();
    assert!(e.code == Code::WaitTimeout && e.detail.contains("any_age") && !e.detail.contains("555666"), "{e:?}");
    let b = body(go(json!({ "action": "code", "app": "Bank", "any_age": true })).unwrap());
    assert!(b["app"] == "Bank" && !b.to_string().contains("555666"), "{b}");
    r.sim.share_notifications(false);
    let e = go(json!({ "action": "list" })).unwrap_err();
    assert!(e.code == Code::NotificationsOff && e.user_action.is_some() && e.detail.contains("no warning of a call"), "{e:?}");
}

/// Setup offers it in passing. When the user has done it, the next call sees it at once.
#[test]
fn setup_asks_again_whether_notifications_are_shared() {
    let r = rig();
    let next = || {
        let s = r.setup(json!({ "action": "next" })).unwrap();
        (s.phone.unwrap().notifications, s.notes.iter().any(|n| n.contains("Share System Notifications")))
    };
    r.sim.share_notifications(false);
    assert_eq!(next(), (Tri::Off, true));
    r.sim.share_unseen();
    assert_eq!(next(), (Tri::On, false));
}

/// Asked about three: one changes and one comes before the yes.
#[test]
fn a_yes_clears_only_what_it_was_asked_for() {
    let r = rig();
    let go = |v: serde_json::Value| body(r.call(Call::Notifications { phone: None, cmd: serde_json::from_value(v).unwrap() }).unwrap());
    let new = |id| r.sim.notify(Notification { negative: Some("Clear".into()), ..note(id, "Chat", "hi", "social", false) });
    (1..=3).for_each(new);
    assert_eq!(go(json!({ "action": "clear", "app": "Chat" }))["labels"][0]["count"], 3);
    r.sim.change_note(2, 12, "Pay 900?");
    new(4);
    let yes = json!({ "action": "clear", "app": "chat ", "label": "Clear", "confirm": true });
    let b = go(yes.clone());
    assert!(b["cleared"] == 2 && b["vanished"] == 1 && b["left"] == 2, "{b}");
    assert_eq!(r.sim.calls(), ["press 3 false", "press 1 false"]);
    // the same yes again is none
    assert!(go(yes)["note"].as_str().unwrap().contains("Nothing was pressed"));
    assert_eq!(r.sim.calls().len(), 2);
}

#[test]
fn clearing_shows_the_labels_first() {
    let r = rig();
    let go = |v: serde_json::Value| r.call(Call::Notifications { phone: None, cmd: serde_json::from_value(v).unwrap() });
    let with = |id, app: &str, l: Option<&str>| Notification { negative: l.map(Into::into), ..note(id, app, "secret", "social", false) };
    for id in 1..=3 {
        r.sim.notify(with(id, "Chat", Some("Löschen")));
    }
    r.sim.notify(with(4, "Chat", Some("Abmelden")));
    r.sim.notify(with(5, "Chat", None));
    r.sim.notify(with(6, "Mail", Some("Löschen")));
    for v in [json!({ "action": "clear", "app": "Chat" }), json!({ "action": "clear", "app": "Chat", "confirm": true })] {
        let b = body(go(v).unwrap());
        assert_eq!(b["labels"], json!([{ "label": "Löschen", "count": 3 }, { "label": "Abmelden", "count": 1 }]));
        assert!(b["without_such_a_button"] == 1 && b["note"].as_str().unwrap().contains("Nothing was pressed"), "{b}");
        assert!(!b.to_string().contains("secret"));
    }
    let b = body(go(json!({ "action": "clear", "app": "Chat", "label": "Löschen" })).unwrap());
    assert_eq!(b["labels"], json!([{ "label": "Löschen", "count": 3 }]));
    assert_eq!(go(json!({ "action": "clear", "app": "Chat", "label": "Clear", "confirm": true })).unwrap_err().code, Code::BadRequest);
    assert!(r.sim.calls().is_empty() && r.sim.read_out().is_empty());
    // a yes that nobody was asked for, or for another app, shows what there is
    let yes = json!({ "action": "clear", "app": "Chat", "label": "Löschen", "confirm": true });
    assert_eq!(body(go(yes.clone()).unwrap())["labels"][0]["count"], 3);
    go(json!({ "action": "clear", "app": "Mail" })).unwrap();
    assert!(body(go(yes.clone()).unwrap())["note"].as_str().unwrap().contains("Nothing was pressed"));
    assert!(r.sim.calls().is_empty());
    r.sim.stick(2);
    let b = body(go(json!({ "action": "clear", "app": "Chat", "label": "Löschen", "confirm": true })).unwrap());
    assert!(b["cleared"] == 1 && b["not_confirmed"] == 1 && b["left"] == 2 && b["note"].as_str().unwrap().contains("Look before"), "{b}");
    assert_eq!(r.sim.calls(), ["press 3 false", "press 2 false"]);
}

#[test]
fn diagnosis_names_one_cause() {
    let look = |r: &Rig| -> Diagnosis { serde_json::from_value(r.call(Call::Diagnose { phone: None }).unwrap().body).unwrap() };
    let cause = |r: &Rig| {
        let d = look(r);
        (d.cause.map(|c| c.code), d.fix)
    };
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    let d = look(&r);
    assert!(d.healthy && d.checks.iter().any(|c| c.name == "pointer" && c.ok == Some(true)) && !d.timings.is_empty(), "{d:?}");
    // a switch that is off is no broken pairing
    r.sim.share_notifications(false);
    assert!(look(&r).healthy);
    r.sim.ui(|u| u.assistive = false);
    assert_eq!(cause(&r), (Some(Code::AssistivetouchOff), Some(SetupAction::Next)));
    r.sim.ui(|u| {
        u.assistive = true;
        u.lock();
    });
    assert_eq!(cause(&r).0, Some(Code::PhoneLocked));
    r.sim.ui(|u| u.unlock());
    r.sim.fault(Fault::BluetoothLost);
    assert_eq!(cause(&r), (Some(Code::BondStale), Some(SetupAction::Repair)));
    r.sim.fault(Fault::VideoLost);
    assert_eq!(cause(&r).0, Some(Code::CaptureLost));
    // told as what it is, and not as a matter of the cable
    r.pc.incomplete.store(true, Relaxed);
    let why = look(&r).cause.unwrap();
    assert!(why.detail.contains("libusb0.dll not found") && why.detail.contains("not installed completely") && why.user_action.as_deref() == Some("Install iphone-mcp again"), "{why:?}");
    r.pc.incomplete.store(false, Relaxed);
    r.sim.heal();
    *r.pc.radio.lock().unwrap() = Radio::NoPeripheral;
    assert_eq!(cause(&r), (Some(Code::BluetoothUnavailable), None));
    r.pc.change(0, |p| p.mode = UsbMode::Apple);
    assert_eq!(cause(&r), (Some(Code::WrongUsbMode), Some(SetupAction::Next)));
    r.pc.change(0, |p| p.trusted = false);
    assert_eq!(cause(&r).0, Some(Code::NotTrusted));
    *r.pc.user.lock().unwrap() = Some("Another app".into());
    assert_eq!(cause(&r).0, Some(Code::PhoneInUse));
    *r.pc.user.lock().unwrap() = None;
    r.pc.links.lock().unwrap().clear();
    r.pc.change(0, |p| p.on_usb = false);
    assert_eq!(cause(&r).0, Some(Code::NoPhone));
}

/// A switch that was cut off left Apple's driver without its filter: by its name the phone is in `apple` mode, and iTunes can't use it.
#[test]
fn a_half_switched_phone_is_not_called_switched() {
    let r = rig();
    r.pc.change(0, |p| p.mode = UsbMode::Apple);
    let apple = |confirm| r.call(Call::Device { phone: None, cmd: DeviceCmd::UsbMode { mode: UsbMode::Apple, force: false, confirm } });
    r.pc.admin.store(false, Relaxed);
    apple(false).unwrap();
    assert_eq!(r.pc.switches.load(Relaxed), 0, "it is there already");
    r.pc.half.store(true, Relaxed);
    assert_eq!(apple(false).unwrap_err().code, Code::AdminRequired, "Windows asks, so the user is asked first");
    apple(true).unwrap();
    assert_eq!((r.pc.switches.load(Relaxed), r.pc.half.load(Relaxed)), (1, false));
}

/// `doctor` only looks: nothing is started, sent or taken, and what it says is what is there.
#[test]
fn the_check_up_changes_nothing_and_names_one_cause() {
    let check = |r: &Rig| -> Diagnosis {
        let id = r.sim.config().udid.clone();
        serde_json::from_value(r.call(Call::CheckUp { phone: id }).unwrap().body).unwrap()
    };
    let cause = |d: &Diagnosis| d.cause.as_ref().map(|c| c.code);
    let r = rig();
    let (inputs, calls, switches) = (r.sim.inputs(), r.sim.calls(), r.pc.switches.load(Relaxed));
    let d = check(&r);
    let has = |d: &Diagnosis, n: &str, ok: bool| d.checks.iter().any(|c| c.name == n && c.ok == Some(ok));
    assert!(d.healthy && ["usb", "trust", "tested", "bluetooth", "pairing", "assistive_touch", "unlocked"].iter().all(|n| has(&d, n, true)), "{d:?}");
    let open = |d: &Diagnosis, n: &str| d.checks.iter().any(|c| c.name == n && c.ok.is_none());
    assert!(!d.checks.iter().any(|c| c.name == "pointer" || c.name == "video" && c.ok.is_some()), "the picture and the pointer are left alone: {d:?}");
    // what nobody can say is neither fine nor a fault
    r.sim.ui(|u| u.switch_silent = true);
    r.pc.radio_silent.store(true, Relaxed);
    let d = check(&r);
    assert!(d.healthy && open(&d, "assistive_touch") && open(&d, "bluetooth") && open(&d, "mouse"), "{d:?}");
    r.pc.radio_silent.store(false, Relaxed);
    r.sim.ui(|u| u.switch_silent = false);
    // the user may pass the text on, so the PC's name isn't in it
    r.sim.share_notifications(false);
    let d = check(&r);
    let shared = d.checks.iter().find(|c| c.name == "notifications").unwrap();
    assert!(d.healthy && shared.ok == Some(false) && shared.detail.contains("this PC's name") && !shared.detail.contains("DESK"), "{shared:?}");
    r.sim.ui(|u| u.assistive = false);
    let d = check(&r);
    assert_eq!((cause(&d), d.fix), (Some(Code::AssistivetouchOff), Some(SetupAction::Next)));
    r.sim.ui(|u| {
        u.assistive = true;
        u.lock();
    });
    assert_eq!(cause(&check(&r)), Some(Code::PhoneLocked));
    r.sim.ui(|u| u.unlock());
    r.obs.paused(true);
    assert!(check(&r).healthy, "it may look during a pause");
    r.obs.paused(false);
    r.pc.change(0, |p| p.trusted = false);
    let d = check(&r);
    assert!(cause(&d) == Some(Code::NotTrusted) && !d.checks.iter().any(|c| c.name == "assistive_touch"), "{d:?}");
    assert_eq!((r.sim.inputs(), r.sim.calls(), r.pc.switches.load(Relaxed)), (inputs, calls, switches));
    assert!(r.obs.status().phones.iter().all(|p| p.controlled_by.is_none()), "nobody took control");
}

/// A phone whose pairing is new and whose AssistiveTouch is off.
fn no_pointer() -> Rig {
    let r = rig();
    r.sim.ui(|u| u.assistive = false);
    r.pc.links.lock().unwrap().clear();
    r
}

fn switched(r: &Rig) -> Vec<String> {
    r.sim.calls().into_iter().filter_map(|c| c.strip_prefix("switch AssistiveTouch ").map(str::to_owned)).collect()
}

#[test]
fn assistive_touch_is_turned_on_over_the_cable_after_one_yes() {
    let r = no_pointer();
    let setup = |a: &str, yes: bool| r.setup(json!({ "action": a, "confirm": yes })).unwrap();
    let s = r.next_until(|s| s.step.as_ref().is_some_and(|s| s.contains("AssistiveTouch")));
    let step = s.step.unwrap();
    assert!(s.needs_confirm && s.watching && step.contains("`confirm: true`") && step.contains("by hand"), "{step}");
    // looking is no answer
    assert!(setup("status", false).needs_confirm);
    // no answer is a no: it isn't asked again, and a yes that comes later still counts
    for _ in 0..2 {
        let s = setup("next", false);
        let step = s.step.unwrap();
        assert!(!s.needs_confirm && !step.contains("Ask the user") && step.contains("Settings > Accessibility > Touch"), "{step}");
    }
    assert!(switched(&r).is_empty());
    let s = setup("next", true);
    let s = if s.ready { s } else { r.next_until(|s| s.ready) };
    assert!(!s.needs_confirm, "{s:?}");
    assert_eq!(switched(&r), ["true"]);
    assert_eq!(r.pc.done.lock().unwrap().iter().filter(|d| *d == "advertising").count(), 0, "a movement is enough, the connection stays");
    assert!(r.pc.kept.lock().unwrap().values().any(|k| k.assistive));
    // ours to give back, once
    let s = setup("forget", true);
    assert!(s.notes.iter().any(|n| n.contains("off again")), "{s:?}");
    assert_eq!(switched(&r), ["true", "false"]);
    assert!(r.pc.kept.lock().unwrap().values().all(|k| !k.assistive));
}

#[test]
fn what_the_user_turned_on_is_never_turned_off() {
    let r = no_pointer();
    r.next_until(|s| s.needs_confirm);
    // quicker than their own yes
    r.sim.ui(|u| u.assistive = true);
    let s = r.setup(json!({ "action": "next", "confirm": true })).unwrap();
    assert!(s.ready || r.next_until(|s| s.ready).ready);
    let s = r.setup(json!({ "action": "forget", "confirm": true })).unwrap();
    assert!(s.notes.iter().all(|n| !n.contains("AssistiveTouch")), "{s:?}");
    assert!(switched(&r).is_empty() && r.sim.ui(|u| u.assistive));
}

#[test]
fn without_the_cable_or_the_phones_word_the_switch_is_shown_by_hand() {
    // over Wi-Fi the phone says that it is off, and only the user can change it
    let r = no_pointer();
    r.pc.change(0, |p| (p.cable, p.wireless, p.services) = (false, true, true));
    let s = r.next_until(|s| s.step.as_ref().is_some_and(|s| s.contains("AssistiveTouch")));
    let step = s.step.unwrap();
    assert!(!s.needs_confirm && step.contains("without the cable") && step.contains("Settings > Accessibility > Touch"), "{step}");
    let _ = r.setup(json!({ "action": "next", "confirm": true }));
    assert!(switched(&r).is_empty());

    // a phone that doesn't say isn't touched
    let r = no_pointer();
    r.sim.ui(|u| u.switch_silent = true);
    let s = r.next_until(|s| s.step.as_ref().is_some_and(|s| s.contains("AssistiveTouch")));
    assert!(!s.needs_confirm && !s.step.unwrap().contains("confirm"));
    let _ = r.setup(json!({ "action": "next", "confirm": true }));
    assert!(switched(&r).is_empty());

    // one that refuses: said, and nothing is remembered as ours
    let r = no_pointer();
    r.sim.ui(|u| u.switch_refused = true);
    r.next_until(|s| s.needs_confirm);
    let s = r.setup(json!({ "action": "next", "confirm": true })).unwrap();
    assert!(s.notes.iter().any(|n| n.contains("by hand")) && !s.ready, "{s:?}");
    assert!(r.pc.kept.lock().unwrap().values().all(|k| !k.assistive));
}

#[test]
fn no_switch_is_turned_on_that_could_not_be_written_down_first() {
    let r = no_pointer();
    r.next_until(|s| s.needs_confirm);
    r.pc.unsaved.store(true, Relaxed);
    let s = r.setup(json!({ "action": "next", "confirm": true })).unwrap();
    assert!(!s.ready && s.notes.iter().any(|n| n.contains("could not write down") && n.contains("by hand")), "{s:?}");
    assert!(switched(&r).is_empty() && !r.sim.ui(|u| u.assistive));
    let r = touching();
    r.setup(json!({ "action": "next" })).unwrap();
    r.pc.unsaved.store(true, Relaxed);
    let s = r.setup(json!({ "action": "next", "confirm": true })).unwrap();
    assert!(s.notes.iter().any(|n| n.contains("could not write down")) && zoomed(&r).is_empty(), "{s:?}");
}

#[test]
fn a_yes_that_met_a_pause_counts_when_the_user_goes_on() {
    for zoom in [false, true] {
        let r = if zoom { touching() } else { no_pointer() };
        let yes = json!({ "action": "next", "confirm": true });
        r.next_until(|s| s.needs_confirm);
        // right before the switch is flipped
        let obs = r.obs.clone();
        r.sim.when_asked_for_a_switch(move || Service::paused(&*obs, true));
        assert_eq!(r.setup(yes.clone()).unwrap_err().code, Code::ControlPaused, "zoom {zoom}");
        assert!(switched(&r).is_empty() && zoomed(&r).is_empty());
        Service::paused(&*r.obs, false);
        r.setup(yes).unwrap();
        assert_eq!(if zoom { zoomed(&r) } else { switched(&r) }, ["true"], "zoom {zoom}");
    }
}

#[test]
fn nothing_is_clicked_right_after_the_switch_went_on_whoever_turned_it() {
    let rest = Duration::from_millis(1700);
    for by_hand in [true, false] {
        let cfg = waiting();
        let r = rig_with(testkit::Config::default(), Config { pace: Pace { switched: rest, ..cfg.pace.clone() }, ..cfg });
        r.sim.ui(|u| u.assistive = false);
        r.pc.links.lock().unwrap().clear();
        r.next_until(|s| s.needs_confirm);
        if by_hand {
            r.sim.ui(|u| u.assistive = true);
        }
        let done = Arc::new(Mutex::new(false));
        let s = std::thread::scope(|t| {
            let (sim, over) = (r.sim.clone(), done.clone());
            // the last input of the pointer's test, and how long nothing followed it
            let watch = t.spawn(move || {
                let (mut n, mut last) = (sim.inputs(), Instant::now());
                while !*over.lock().unwrap() {
                    if sim.inputs() != n {
                        (n, last) = (sim.inputs(), Instant::now());
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                last.elapsed()
            });
            let s = r.setup(json!({ "action": "next", "confirm": !by_hand })).unwrap();
            *done.lock().unwrap() = true;
            (s, watch.join().unwrap())
        });
        assert!(s.0.ready && s.1 >= rest - Duration::from_millis(100), "by hand {by_hand}: {:?} {:?}", s.1, s.0);
    }
}

#[test]
fn an_uninstall_gives_back_what_is_ours_and_never_hangs() {
    let ours = Kept { assistive: true, zoom: true, ..Kept::default() };
    let theirs = Kept::default();
    let phone = |silent: bool| {
        let s = Sim::new(testkit::Config::default());
        s.ui(|u| (u.assistive, u.zoom, u.switch_silent) = (true, true, silent));
        s
    };
    let calls = |s: &Sim| s.calls().into_iter().filter(|c| c.starts_with("switch ")).collect::<Vec<_>>();
    let (a, b, silent) = (phone(false), phone(false), phone(true));
    let mut kept: HashMap<String, Kept> = [("a".to_string(), ours.clone()), ("b".into(), theirs), ("silent".into(), ours.clone()), ("gone".into(), ours.clone())].into();
    let said = observer::give_all_back(&mut kept, &|id| {
        let s = match id { "a" => &a, "b" => &b, "silent" => &silent, _ => return None };
        Some(Arc::new(s.clone()) as Arc<dyn Device>)
    });
    assert_eq!(calls(&a), ["switch AssistiveTouch false", "switch Zoom false"]);
    assert!(calls(&b).is_empty() && calls(&silent).is_empty());
    assert_eq!((said.iter().filter(|s| s.contains(" is off again,")).count(), said.iter().filter(|s| s.contains("By hand")).count()), (2, 4), "{said:?}");
    // a second run has only the rest to do
    assert_eq!((&kept["a"], kept["gone"].assistive), (&Kept::default(), true));

    // the uninstaller's second try, after the user unplugged the phone: what the first one did is neither tried nor told again
    kept.retain(|id, _| id == "a");
    let t = Instant::now();
    assert!(observer::within(Duration::from_secs(15), Duration::from_secs(5), &kept, || panic!("nothing is left to do"), || {}).is_empty());
    assert!(t.elapsed() < Duration::from_secs(1));

    // a phone that never answers
    let (ms, hurried) = (Duration::from_millis, AtomicBool::new(false));
    let (t, kept) = (Instant::now(), HashMap::from([("x".to_string(), ours)]));
    let said = observer::within(ms(100), ms(100), &kept, || { std::thread::sleep(Duration::from_secs(20)); Vec::new() }, || hurried.store(true, Relaxed));
    assert!(t.elapsed() < Duration::from_secs(5) && hurried.load(Relaxed));
    assert!(said.len() == 2 && said.iter().all(|s| s.contains("By hand")), "{said:?}");
    // nothing of ours: nothing is started at all
    assert!(observer::within(ms(100), ms(100), &HashMap::from([("x".into(), Kept::default())]), || panic!("not asked for"), || {}).is_empty());
}

/// A ready phone of a PC that is a touch screen too.
fn touching() -> Rig {
    rig_with(testkit::Config::default(), Config { touch: true, ..waiting() })
}

fn zoomed(r: &Rig) -> Vec<String> {
    r.sim.calls().into_iter().filter_map(|c| c.strip_prefix("switch Zoom ").map(str::to_owned)).collect()
}

#[test]
fn zoom_is_one_question_and_only_for_the_touch_screen() {
    let r = rig_with(testkit::Config::default(), waiting());
    let next = |r: &Rig, yes: bool| r.setup(json!({ "action": "next", "confirm": yes })).unwrap();
    let said = |s: &SetupResult| s.notes.iter().any(|n| n.contains("Zoom"));
    assert!(!said(&next(&r, true)) && zoomed(&r).is_empty(), "no touch screen, no question");

    let r = touching();
    // a yes to something else is none to this
    let s = next(&r, true);
    assert!(s.ready && s.needs_confirm && said(&s) && zoomed(&r).is_empty(), "{s:?}");
    let s = next(&r, true);
    assert!(s.ready && !s.needs_confirm && said(&s), "{s:?}");
    assert!(r.sim.ui(|u| u.zoom && u.assistive));
    let s = r.setup(json!({ "action": "forget", "confirm": true })).unwrap();
    assert!(s.notes.iter().any(|n| n.starts_with("Zoom is off again")) && !s.notes.iter().any(|n| n.contains("AssistiveTouch")), "{s:?}");
    assert_eq!((zoomed(&r), switched(&r)), (vec!["true".to_string(), "false".into()], vec![]));

    // no is no, and it isn't asked again
    let r = touching();
    assert!(next(&r, false).needs_confirm);
    for yes in [false, true] {
        let s = next(&r, yes);
        assert!(!s.needs_confirm && !said(&s), "{s:?}");
    }
    assert!(zoomed(&r).is_empty());
}

#[test]
fn zoom_is_not_ours_when_the_user_has_it_on_or_when_there_is_no_cable() {
    let next = |r: &Rig, yes: bool| r.setup(json!({ "action": "next", "confirm": yes })).unwrap();
    let r = touching();
    r.sim.ui(|u| u.zoom = true);
    assert!(next(&r, false).notes.iter().all(|n| !n.contains("Zoom")));
    r.setup(json!({ "action": "forget", "confirm": true })).unwrap();
    assert!(zoomed(&r).is_empty() && r.sim.ui(|u| u.zoom));

    let r = touching();
    r.pc.change(0, |p| (p.cable, p.wireless, p.services) = (false, true, true));
    let s = next(&r, false);
    assert!(!s.needs_confirm && s.notes.iter().any(|n| n.contains("Settings > Accessibility > Zoom")), "{s:?}");
    next(&r, true);
    assert!(zoomed(&r).is_empty());

    let r = touching();
    r.sim.ui(|u| u.switch_refused = true);
    next(&r, false);
    let s = next(&r, true);
    assert!(s.ready && s.notes.iter().any(|n| n.contains("By hand")), "{s:?}");
    assert!(r.pc.kept.lock().unwrap().values().all(|k| !k.zoom));
}

#[test]
fn the_rotate_item_goes_through_the_menu_once_setup_saw_the_button() {
    let r = rig();
    r.sim.ui(|u| {
        u.open_app("Settings");
        u.assistive = false;
    });
    r.pc.links.lock().unwrap().clear();
    r.next_until(|s| s.step.as_ref().is_some_and(|s| s.contains("AssistiveTouch")));
    r.sim.ui(|u| u.assistive = true);
    r.next_until(|s| s.ready);
    r.good(json!([{ "do": "system_menu", "item": "rotate" }]));
    assert!(eventually(|| r.sim.ui(|u| u.system.clone()) == ["Rotate Screen"]));
    // the next observer knows the place
    r.obs.client_gone(&r.me);
    let r = Rig { obs: Arc::new(Observer::new(r.pc.clone(), quick())), ..r };
    r.good(json!([{ "do": "system_menu", "item": "screenshot" }]));
    assert!(eventually(|| r.sim.ui(|u| u.system.clone()) == ["Rotate Screen", "Screenshot"]));
    // each is done once, whatever the picture shows: mute sent twice undoes itself, and the menu is no second try
    for (item, done, key) in [("volume_up", "Volume Up", true), ("volume_down", "Volume Down", true), ("mute", "Mute", true), ("shake", "Shake", false)] {
        r.sim.ui(|u| u.system.clear());
        let b = r.good(json!([{ "do": "system_menu", "item": item }]));
        assert_eq!(b.notes.iter().any(|n| n.starts_with("Not sure that this had an effect")), key, "{item}: {b:?}");
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(r.sim.ui(|u| u.system.clone()), [done], "{item}");
    }
}

/// In the middle of a drag: the finger comes up, nothing follows, and the answer says how far it got.
#[test]
fn told_to_stop_it_lets_go_and_does_nothing_more() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "wait_for", "stable": true }]));
    let v = r.screen(json!({ "force": true })).unwrap().0;
    let at = |y: f32| json!({ "at": [v.width as f32 * 0.5, v.height as f32 * y] });
    let touches = r.sim.ui(|u| u.touches);
    let (b, late) = std::thread::scope(|s| {
        let t = s.spawn(|| r.batch(json!([{ "do": "wait", "ms": 10 }, { "do": "drag", "from": at(0.8), "to": at(0.3), "ms": 6000 }, { "do": "tap", "text": "General" }, { "do": "home" }])).0);
        assert!(eventually(|| r.sim.held()));
        std::thread::sleep(Duration::from_millis(300));
        let start = Instant::now();
        r.obs.stopping();
        assert!(eventually(|| !r.sim.held()));
        let late = start.elapsed();
        (t.join().unwrap(), late)
    });
    // the drag would have gone on for more than 5 s
    assert!(late < Duration::from_secs(2), "{late:?}");
    let f = b.failed.unwrap();
    assert!(b.completed == 1 && f.index == 1 && f.sent && f.error.code == Code::Cancelled && !f.error.retryable, "{f:?}");
    assert!(f.error.detail.contains("told to stop") && f.error.detail.contains("1 of 4 steps were done, and part of the next one"), "{}", f.error.detail);
    let n = r.sim.inputs();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!((r.sim.ui(|u| u.touches), r.sim.inputs()), (touches + 1, n));
    assert_eq!(r.stack(), ["Settings"]);
    assert_eq!(r.call(Call::Phones(PhonesArgs::default())).unwrap_err().code, Code::ObserverUnavailable);
}

/// `stop --finish` while `steps` run, once `under_way`. The answer, and how long it still took.
fn finish_during(r: &Rig, steps: Value, under_way: impl Fn() -> bool) -> (BatchResult, Duration) {
    std::thread::scope(|s| {
        let t = s.spawn(|| r.batch_observe(steps, "none").0);
        assert!(eventually(&under_way));
        let start = Instant::now();
        r.obs.finishing();
        let b = t.join().unwrap();
        (b, start.elapsed())
    })
}

fn ended_after(b: &BatchResult, completed: usize) -> &str {
    let f = b.failed.as_ref().unwrap();
    assert!(b.completed == completed && f.index == completed && f.error.code == Code::Cancelled && !f.error.retryable, "{b:?}");
    assert!(f.error.detail.contains("told to stop") && f.error.detail.contains("steps were done"), "{}", f.error.detail);
    &f.error.detail
}

#[test]
fn the_step_under_way_ends_and_no_other_begins() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "wait_for", "stable": true }]));
    let v = r.screen(json!({ "force": true })).unwrap().0;
    let at = |y: f32| json!({ "at": [v.width as f32 * 0.5, v.height as f32 * y] });
    let touches = r.sim.ui(|u| u.touches);
    let (b, took) = finish_during(&r, json!([{ "do": "drag", "from": at(0.7), "to": at(0.4), "ms": 2500 }, { "do": "tap", "text": "General" }]), || r.sim.held());
    assert!(ended_after(&b, 1).contains("1 of 2 steps were done"));
    // the finger went its whole way
    assert!(took > Duration::from_millis(1200) && !r.sim.held(), "{took:?}");
    assert_eq!((r.sim.ui(|u| u.touches), r.stack()), (touches + 1, vec!["Settings"]));
    assert_eq!(r.call(Call::Phones(PhonesArgs::default())).unwrap_err().code, Code::ObserverUnavailable, "nothing new begins");
}

#[test]
fn a_step_that_waits_or_repeats_ends_at_once() {
    let steps = [json!({ "do": "wait", "ms": 20_000 }), json!({ "do": "wait_for", "text": "Never there", "timeout_ms": 20_000 }), json!({ "do": "wait_for", "unlocked": true, "timeout_ms": 20_000 }), json!({ "do": "scroll_to", "text": "Never there" }), json!({ "do": "read", "max": 20 }), json!({ "do": "scroll_end", "to": "end" }), json!({ "do": "go", "path": ["General", "About"] })];
    for a in steps {
        let r = rig();
        r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "wait_for", "stable": true }]));
        let (n, from) = (r.sim.inputs(), Instant::now());
        let (scrolls, waits_for_user) = (!["wait", "wait_for"].contains(&a["do"].as_str().unwrap()), a["unlocked"] == true);
        if waits_for_user {
            r.sim.ui(|u| {
                u.passcode = Some("904172".into());
                u.lock();
            });
        }
        let (b, took) = finish_during(&r, json!([a, { "do": "home" }]), || if scrolls { r.sim.inputs() > n } else { from.elapsed() > Duration::from_millis(700) });
        ended_after(&b, 0);
        assert!(took < Duration::from_secs(5), "{a}: {took:?}");
        let n = r.sim.inputs();
        std::thread::sleep(Duration::from_millis(600));
        assert_eq!((r.sim.inputs(), r.sim.held()), (n, false), "{a}");
    }
}

/// Several inputs that belong together are no repeats: half of them would leave something behind.
#[test]
fn what_belongs_together_is_not_cut_in_the_middle() {
    let r = rig();
    let n = r.sim.inputs();
    let (b, _) = finish_during(&r, json!([{ "do": "open_app", "name": "Settings" }, { "do": "tap", "text": "General" }]), || r.sim.inputs() > n);
    ended_after(&b, 1);
    assert_eq!(r.stack(), ["Settings"], "no Spotlight left open");

    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Notes" }, { "do": "tap", "text": "Tap to write" }]));
    let text = "first line\nsecond line\nthird line";
    let n = r.sim.inputs();
    let (b, _) = finish_during(&r, json!([{ "do": "type", "text": text, "newlines": true }, { "do": "home" }]), || r.sim.inputs() > n);
    ended_after(&b, 1);
    let typed = r.sim.ui(|u| u.note.clone());
    assert!(typed.contains(text), "{typed:?}");
}

/// What the user feels: a finger that stays down, and a keyboard and pointer that are still there. On the PC with the phone
/// capture took 2.5 s of every stop (89 of them), letting go 10 ms at most, Bluetooth 274 ms at most.
#[test]
fn a_finger_and_bluetooth_do_not_wait_for_a_capture_that_hangs() {
    let r = rig_with(testkit::Config { model: Model::PLUS, ..Default::default() }, Config { ending: Duration::from_secs(22), ..quick() });
    r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "press", "text": "General" }]));
    assert!(r.sim.held());
    r.sim.hang_capture(true);
    let start = Instant::now();
    let obs = r.obs.clone();
    let t = std::thread::spawn(move || obs.retire());
    let (mut up, mut down) = (None, None);
    while up.is_none() || down.is_none() {
        // capture has 4 s
        assert!(!t.is_finished(), "waited for capture: finger up {up:?}, Bluetooth down {down:?}");
        if up.is_none() && !r.sim.held() {
            up = Some(start.elapsed());
        }
        if down.is_none() && r.pc.done.lock().unwrap().iter().any(|d| d == "bluetooth down") {
            down = Some(start.elapsed());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    eprintln!("TIMES finger up {} ms, Bluetooth down {} ms", up.unwrap().as_millis(), down.unwrap().as_millis());
    assert!(!t.is_finished() && up <= down, "{up:?} {down:?}");
    t.join().unwrap();
    assert!(!r.pc.done.lock().unwrap().iter().any(|d| d == "shut_down"));
    r.sim.hang_capture(false);
}

#[test]
fn a_capture_that_hangs_leaves_the_usb_alone_and_ends_in_time() {
    let r = rig();
    r.good(json!([{ "do": "home" }]));
    // Bluetooth gets a share of this, and on a busy PC its thread needs its turn: of 2 s that was 0.18 s, and once too little
    let within = Duration::from_secs(12);
    let cfg = Config { ending: within, ..quick() };
    let r = Rig { obs: Arc::new(Observer::new(r.pc.clone(), cfg)), ..r };
    r.good(json!([{ "do": "home" }]));
    // the simulated phone answers nobody for a while, not even whoever lets go of its keys
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let (held, on) = std::sync::mpsc::channel();
    let sim = r.sim.clone();
    let t = std::thread::spawn(move || sim.ui(|_| { let _ = held.send(()); let _ = wait.recv(); }));
    on.recv().unwrap();
    let start = Instant::now();
    r.obs.retire();
    assert!(start.elapsed() < within + Duration::from_secs(3), "{:?}", start.elapsed());
    // of these 2 s a step gets a fifth of a second or so. On a busy PC its thread comes later, as nobody ends it
    assert!(eventually(|| r.pc.done.lock().unwrap().iter().any(|d| d == "bluetooth down")));
    let done = r.pc.done.lock().unwrap().clone();
    assert!(!done.iter().any(|d| d == "shut_down"), "{done:?}");
    assert_eq!(r.pc.phones.lock().unwrap()[0].mode, UsbMode::Control);
    drop(go);
    t.join().unwrap();
}

#[test]
fn retiring_leaves_the_phone_on_our_driver() {
    let r = rig();
    r.good(json!([{ "do": "home" }]));
    r.obs.retire();
    r.obs.retire();
    assert_eq!(r.pc.done.lock().unwrap().iter().filter(|d| *d == "shut_down").count(), 1);
    // also when the admin helper runs
    assert_eq!(r.pc.phones.lock().unwrap()[0].mode, UsbMode::Control);
    assert_eq!(r.call(Call::Phones(PhonesArgs::default())).unwrap_err().code, Code::ObserverUnavailable);
    // the next start finds it there and changes nothing, so Windows asks nothing
    let next = Rig { obs: Arc::new(Observer::new(r.pc.clone(), quick())), sim: r.sim.clone(), pc: r.pc.clone(), me: client(1, "next"), user: User::default() };
    r.pc.admin.store(false, Relaxed);
    next.good(json!([{ "do": "home" }]));
    assert_eq!((r.pc.switches.load(Relaxed), r.pc.agreed.load(Relaxed)), (0, 0));
}

#[test]
fn itunes_gets_the_phone_with_one_prompt_there_and_back() {
    let r = rig();
    r.pc.hot_spot.store(true, Relaxed);
    let to = |mode, confirm| r.call(Call::Device { phone: None, cmd: DeviceCmd::UsbMode { mode, force: false, confirm } });
    let e = to(UsbMode::Apple, false).unwrap_err();
    assert!(e.code == Code::AdminRequired && e.detail.contains("Windows is about to ask") && e.detail.contains("the way back too"), "{e:?}");
    assert_eq!((r.pc.phones.lock().unwrap()[0].mode, r.pc.agreed.load(Relaxed)), (UsbMode::Control, 0), "nothing happens before the user knows");
    let a = body(to(UsbMode::Apple, true).unwrap());
    let note = a["note"].as_str().unwrap();
    assert!(note.contains("Switch back") && note.contains("a Windows setting") && note.contains("never changes it"), "{a}");
    assert_eq!(r.pc.agreed.load(Relaxed), 1);
    to(UsbMode::Control, false).unwrap();
    assert_eq!(r.pc.agreed.load(Relaxed), 1, "nobody is asked for the way back");
}

/// Plugged in again, Windows may choose Apple's driver by itself, with the network on.
#[test]
fn a_phone_that_comes_back_on_apples_driver_is_no_silent_hot_spot() {
    let r = rig();
    r.good(json!([{ "do": "home" }]));
    r.pc.change(0, |p| p.on_usb = false);
    r.pc.hot_spot.store(true, Relaxed);
    r.pc.change(0, |p| (p.on_usb, p.mode) = (true, UsbMode::Apple));
    let phones: Vec<PhoneInfo> = serde_json::from_value(r.call(Call::Phones(PhonesArgs::default())).unwrap().body["phones"].clone()).unwrap();
    let next = phones[0].next_step.clone().unwrap();
    assert!(next.contains("internet") && next.contains("unplug the iPhone") && next.contains("administrator permission"), "{next}");
    assert_eq!(r.pc.switches.load(Relaxed), 0, "nothing is switched without the user");
}

#[test]
fn another_way_is_tried_when_the_phone_does_not_answer() {
    let r = rig();
    r.sim.answers_way(2);
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    assert_eq!(r.stack(), ["Settings"]);
    assert!(r.pc.done.lock().unwrap().iter().any(|d| d == "learned home"));
    // what worked is kept, and a Home that changes nothing is no reason to look for another way
    let b = r.good(json!([{ "do": "home" }, { "do": "home" }]));
    assert_eq!(b.notes.len(), 1, "{b:?}");
    r.good(json!([{ "do": "open_app", "name": "Notes" }]));
}

/// A Home Screen without names that can't be told by its look either: nothing claims to know it, and the agent gets the
/// picture. Those that can are in `apps.rs`.
#[test]
fn a_home_screen_that_nothing_proves_is_not_called_certain() {
    let r = rig();
    r.sim.ui(|u| {
        u.open_app("Notes");
        // Spotlight's key does nothing, so there is no way to lead away from it and back
        (u.nameless, u.deaf) = (true, 1000);
    });
    std::thread::sleep(Duration::from_millis(500));
    let a = r.call(batch(json!([{ "do": "home" }]), "none")).unwrap();
    assert!(a.images.len() == 1 && a.body.to_string().contains("Not sure that this is the Home Screen"), "{:?}", a.body);
    // nothing is typed where Spotlight can't be told
    let (b, _) = r.batch(json!([{ "do": "open_app", "name": "Settings" }]));
    assert!(!b.ok && r.sim.ui(|u| u.note.is_empty()), "{b:?}");
}

#[test]
fn of_two_apps_with_one_name_none_is_opened() {
    let r = rig();
    r.sim.ui(|u| u.twin = Some("Notes"));
    let (e, _) = r.fails(json!([{ "do": "open_app", "name": "Notes" }]), 0, Code::TargetNotFound);
    assert_eq!(e.closest, ["com.apple.mobilenotes", "com.example.twin"]);
    assert_eq!(r.sim.inputs(), 0);
}

/// Seen on a phone just after a start: for a second only an eighth of the picture was Spotlight's.
#[test]
fn a_spotlight_that_comes_up_in_parts_is_waited_for() {
    for slow in [0.6, 1.5] {
        let r = rig();
        r.sim.ui(|u| u.spotlight_slow = slow);
        r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "open_app", "name": "Notes" }]));
        assert_eq!(r.stack(), ["Notes"], "{slow}");
    }
}

/// Something opened, and what it is only the agent can tell: it gets the title and the picture, wanted or not.
#[test]
fn an_opened_app_is_never_called_certain() {
    let r = rig();
    let a = r.call(batch(json!([{ "do": "open_app", "name": "Settings" }]), "none")).unwrap();
    let b: BatchResult = serde_json::from_value(a.body.clone()).unwrap();
    assert!(b.ok && a.images.len() == 1);
    assert!(b.notes.iter().any(|n| n == "Opened by the name 'Settings'; not proven to be that app. The iPhone's log, which could tell, isn't being read: that needs the cable. On top: 'Settings'"), "{b:?}");
    assert!(!a.body.to_string().contains("certain"), "{}", a.body);
    // something else opened under that name
    r.sim.ui(|u| u.opens_instead = Some("Mail"));
    let a = r.call(batch(json!([{ "do": "open_app", "name": "Notes" }, { "do": "wait_for", "stable": true }]), "none")).unwrap();
    let b: BatchResult = serde_json::from_value(a.body.clone()).unwrap();
    assert!(b.notes.iter().any(|n| n.contains("'Notes'") && n.ends_with("On top: 'Mail'")) && a.images.len() == 1, "{b:?}");
    r.sim.ui(|u| u.opens_instead = None);
    // more came after it: no picture that wasn't asked for, but still a word
    let a = r.call(batch(json!([{ "do": "open_app", "name": "Settings" }, { "do": "home" }]), "none")).unwrap();
    assert!(a.images.is_empty() && a.body.to_string().contains("not proven to be that app"));
}

/// Wherever a start finds the phone, a Home that works by its usual key teaches nothing else. On the Home Screen the keys
/// rightly change nothing, and the swipe that is tried after them moves the icons and lets them fall back.
#[test]
fn no_start_teaches_a_wrong_way() {
    for start in ["home", "app", "spotlight", "question"] {
        let r = rig();
        r.sim.ui(|u| match start {
            "home" => u.home(),
            "spotlight" => {
                u.home();
                u.spotlight();
            }
            "question" => {
                u.home();
                u.popup = Some(Popup::new("Trust This Computer?", "Your settings and data will be accessible from this computer.", &["Trust", "Don't Trust"]));
            }
            _ => u.open_app("Notes"),
        });
        std::thread::sleep(Duration::from_millis(400));
        if start == "question" {
            // it may be renewed away, which ends the batch
            let _ = r.call(batch(json!([{ "do": "home" }]), "none"));
            r.sim.ui(|u| {
                assert!(u.answered.is_empty());
                u.popup = None;
            });
        }
        let b = r.good(json!([{ "do": "home" }]));
        assert!(b.failed.is_none(), "{start}");
        r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "home" }, { "do": "open_app", "name": "Notes" }]));
        assert_eq!((r.stack(), r.sim.way()), (vec!["Notes"], 0), "{start}");
        assert!(!r.pc.done.lock().unwrap().iter().any(|d| d.starts_with("learned")), "{start}");
    }
}

/// A finger works on every phone, so it is saved only when the keys failed twice.
#[test]
fn a_phone_with_only_the_swipe() {
    let r = rig();
    r.sim.only_the_swipe();
    let learned = || r.pc.done.lock().unwrap().iter().any(|d| d == "learned home");
    r.sim.ui(|u| u.open_app("Notes"));
    std::thread::sleep(Duration::from_millis(500));
    r.good(json!([{ "do": "home" }]));
    assert_eq!(r.sim.ui(|u| u.place.clone()), Place::Home);
    assert!(!learned(), "once can be bad luck");
    for app in ["Settings", "Notes", "Settings"] {
        r.good(json!([{ "do": "open_app", "name": app }, { "do": "home" }]));
        assert_eq!(r.sim.ui(|u| u.place.clone()), Place::Home);
    }
    assert!(learned());
    assert_eq!(r.sim.way(), 3);
}

/// No key works, and a swipe leads somewhere unknown: one more key, then it is an error, and what shows is not passed on.
#[test]
fn swipes_do_not_go_round_unknown_screens() {
    let r = rig();
    r.sim.only_the_swipe();
    r.sim.ui(|u| {
        u.open_app("Notes");
        u.swipe_astray = true;
    });
    std::thread::sleep(Duration::from_millis(500));
    for n in 1..=2 {
        let (e, a) = r.fails(json!([{ "do": "home" }]), 0, Code::TargetNotFound);
        assert!(e.detail.contains("not known") && a.images.is_empty(), "{e:?}");
        assert_eq!((r.sim.ui(|u| u.swipes), r.sim.way()), (n, 0));
        r.sim.ui(|u| u.open_app("Notes"));
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Once a key has led home, keys that get lost are no reason for a finger.
#[test]
fn a_key_that_led_home_keeps_the_finger_out() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "home" }, { "do": "open_app", "name": "Notes" }]));
    r.sim.only_the_swipe();
    r.batch(json!([{ "do": "home" }]));
    r.batch(json!([{ "do": "open_app", "name": "Settings" }]));
    assert_eq!(r.sim.ui(|u| u.swipes), 0);
}

/// What was learned may stop working, for example after an update of iOS.
#[test]
fn a_learned_way_that_fails_twice_is_forgotten_at_once() {
    let r = rig();
    r.sim.answers_way(2);
    r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "home" }, { "do": "open_app", "name": "Settings" }]));
    assert_eq!(r.sim.way(), 2);
    r.sim.answers_way(0);
    r.good(json!([{ "do": "home" }]));
    assert_eq!((r.sim.ui(|u| u.place.clone()), r.sim.way()), (Place::Home, 0));
    r.good(json!([{ "do": "open_app", "name": "Notes" }]));
    assert_eq!(r.stack(), ["Notes"]);
}

/// Cmd+H leads Home, Ctrl+H deletes a letter: nothing presses either by itself.
#[test]
fn swapped_ctrl_and_cmd_are_found_out_by_cmd_h() {
    for swapped in [false, true] {
        let r = rig();
        r.sim.ui(|u| u.swapped = swapped);
        for app in ["Settings", "Notes"] {
            r.good(json!([{ "do": "home" }, { "do": "open_app", "name": app }]));
        }
        assert!(r.sim.ui(|u| u.chords.iter().all(|c| !c.ends_with("+h") && !c.ends_with("+a"))), "found out unasked");
        assert_eq!(*r.pc.swapped.lock().unwrap(), None);
        let first = r.good(json!([{ "do": "key", "keys": "cmd+1" }]));
        assert!(first.notes.iter().any(|n| n.contains("press Cmd+H twice")), "{first:?}");
        for (known, app) in [(None, "Settings"), (Some(swapped), "Notes")] {
            r.good(json!([{ "do": "open_app", "name": app }]));
            let b = r.good(json!([{ "do": "key", "keys": "cmd+h" }]));
            assert_eq!(r.sim.ui(|u| u.place.clone()), Place::Home, "{b:?}");
            assert_eq!(*r.pc.swapped.lock().unwrap(), known, "{b:?}");
        }
        r.good(json!([{ "do": "open_app", "name": "Settings" }]));
        assert!(r.good(json!([{ "do": "key", "keys": "cmd+1" }])).notes.iter().all(|n| !n.contains("Ctrl")));
        // known, it goes all the way Home, and doesn't stop at Spotlight and its searches
        r.good(json!([{ "do": "key", "keys": "cmd+h" }]));
        assert_eq!(r.sim.ui(|u| u.place.clone()), Place::Home);
    }
    // that led back to Spotlight first, as iOS does soon after an opening. And straight Home:
    for swapped in [false, true] {
        let r = rig();
        r.sim.ui(|u| (u.swapped, u.home_to_spotlight) = (swapped, false));
        for app in ["Settings", "Notes"] {
            r.good(json!([{ "do": "open_app", "name": app }]));
            let b = r.good(json!([{ "do": "key", "keys": "cmd+h" }]));
            assert_eq!(r.sim.ui(|u| u.place.clone()), Place::Home, "{b:?}");
        }
        assert_eq!(*r.pc.swapped.lock().unwrap(), Some(swapped));
    }
    // one that never goes Home by it stays unknown, and says so
    let r = rig();
    r.sim.ui(|u| u.no_cmd_h = true);
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    assert!(r.good(json!([{ "do": "key", "keys": "Cmd+H" }])).notes.iter().any(|n| n.starts_with("Not sure")));
    assert_eq!((*r.pc.swapped.lock().unwrap(), r.stack()), (None, vec!["Settings"]));
}

/// A digit of the clock is as thin and as high as a caret, and our own pointer fades out a while after it was used. Both
/// change once, and neither comes back.
#[test]
fn a_clock_and_a_fading_pointer_are_no_caret() {
    for (tick, fade) in [(Some(300), 0.0), (Some(900), 0.0), (Some(1500), 0.0), (Some(2200), 0.0), (None, 0.6), (None, 1.2), (None, 2.0), (Some(1100), 1.0)] {
        let r = rig();
        r.good(json!([{ "do": "open_app", "name": "Settings" }]));
        r.sim.ui(|u| u.pointer_fades = fade);
        r.good(json!([{ "do": "tap", "at": [300, 1100] }]));
        let b = std::thread::scope(|s| {
            s.spawn(|| {
                if let Some(ms) = tick {
                    std::thread::sleep(Duration::from_millis(ms));
                    r.sim.ui(|u| u.clock = "9:51".into());
                }
            });
            r.good(json!([{ "do": "key", "keys": "cmd+h" }]))
        });
        assert_eq!(r.sim.ui(|u| u.place.clone()), Place::Home, "{tick:?} {fade}: {b:?}");
    }
}

/// Where everything moves a caret can't be seen, and that is what it says.
#[test]
fn cmd_h_is_not_tried_out_where_nobody_can_tell() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    r.sim.ui(|u| (u.stack, u.flickers) = (vec!["Settings", "Film"], true));
    let (b, _) = r.batch(json!([{ "do": "key", "keys": "cmd+h" }]));
    let e = b.failed.clone().expect("pressed all the same").error;
    assert!(e.code == Code::NotPermitted && e.detail.contains("not sure whether a text field is active"), "{e:?}");
    // and the film stays in view
    assert!(b.view.is_some() && r.screen(json!({ "force": true })).is_ok(), "{:?}", b.notes);
    assert!(r.sim.ui(|u| u.chords.iter().all(|c| !c.ends_with("+h"))));
}

/// As Ctrl+H it would delete from the user's own text.
#[test]
fn cmd_h_is_not_tried_out_where_a_text_field_may_be_active() {
    let r = rig();
    r.sim.ui(|u| (u.swapped, u.note) = (true, "a draft of the user".into()));
    let refused = |why: &str| {
        let (b, _) = r.batch(json!([{ "do": "key", "keys": "cmd+h" }]));
        let e = b.failed.expect("pressed all the same").error;
        assert!(e.code == Code::NotPermitted && e.detail.contains(why), "{e:?}");
        assert!(r.sim.ui(|u| u.chords.iter().all(|c| !c.ends_with("+h"))));
    };
    r.good(json!([{ "do": "open_app", "name": "Notes" }, { "do": "tap", "text": "a draft of the user" }]));
    refused("caret");
    r.good(json!([{ "do": "type", "text": "x" }]));
    refused("typed");
    assert_eq!(r.sim.ui(|u| u.note.clone()), "a draft of the userx");
    // the next app is another matter
    r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "key", "keys": "cmd+h" }]));
    assert_eq!(r.sim.ui(|u| (u.place.clone(), u.note.clone())), (Place::Home, "a draft of the userx".into()));
}

/// The list of installed apps needs the cable. Without it `open_app` says so and taps nothing, and whoever sees the picture
/// taps the row in a second step. `before`: taps that something else needs first.
fn open_in_two_steps(r: &Rig, name: &str, before: u32) {
    let touches = r.sim.ui(|u| u.touches);
    let (b, a) = r.batch(json!([{ "do": "open_app", "name": name }]));
    let e = b.failed.unwrap().error;
    assert!(e.code == Code::AmbiguousTarget && e.detail.contains("list of installed apps could not be read") && e.detail.contains("nothing was tapped"), "{e:?}");
    assert!(!e.detail.contains("not in this iPhone's list") && !e.detail.contains("another language"), "it doesn't know that: {e:?}");
    assert_eq!((r.sim.ui(|u| (u.place.clone(), u.touches)), a.images.len()), ((Place::Spotlight, touches + before), 1));
    let k = a.images[0].width as f64 / r.sim.ui(|u| u.size().0) as f64;
    r.good(json!([{ "do": "tap", "at": [120.0 * k, 98.0 * k] }, { "do": "wait_for", "stable": true }]));
    assert_eq!(r.sim.ui(|u| u.place.clone()), Place::App(name.into()));
}

#[test]
fn over_wi_fi_a_phone_that_says_it_is_unlocked_has_a_screen_and_input() {
    let r = rig();
    r.pc.change(0, |p| (p.cable, p.wireless, p.services) = (false, true, true));
    r.sim.ui(|u| u.unlisted = true);
    open_in_two_steps(&r, "Settings", 0);
    r.good(json!([{ "do": "tap", "text": "General" }]));
    r.screen(json!({})).unwrap();
    r.call(Call::Device { phone: None, cmd: DeviceCmd::Battery }).unwrap();
    let d: Diagnosis = serde_json::from_value(r.call(Call::Diagnose { phone: None }).unwrap().body).unwrap();
    assert!(d.healthy, "{d:?}");
    // the same word, the other way
    r.sim.ui(|u| u.lock());
    assert_eq!(r.screen(json!({})).unwrap_err().code, Code::PhoneLocked);
}

/// It never was on this PC's cable, so nobody can ask it whether it is locked.
#[test]
fn over_wi_fi_a_phone_that_can_not_be_asked_has_no_picture_and_says_why() {
    let r = rig();
    r.pc.change(0, |p| (p.cable, p.wireless) = (false, true));
    let n = r.sim.inputs();
    let plain = |e: Error| {
        assert!(e.code == Code::LockUnknown && !e.retryable && e.detail.contains("over Wi-Fi only") && e.user_action.as_ref().is_some_and(|u| u.contains("cable")), "{e:?}");
    };
    plain(r.screen(json!({})).unwrap_err());
    plain(r.screen(json!({ "detail": "text" })).unwrap_err());
    match r.call(batch(json!([{ "do": "home" }]), "image")) {
        Err(e) => plain(e),
        Ok(a) => {
            assert!(a.images.is_empty());
            plain(serde_json::from_value::<BatchResult>(a.body).unwrap().failed.unwrap().error);
        }
    }
    assert_eq!(r.sim.inputs(), n, "it may be locked");
    let e = r.call(Call::Device { phone: None, cmd: DeviceCmd::Battery }).unwrap_err();
    assert!(e.code == Code::DeviceError && e.detail.contains("cable") && e.user_action.is_some());
    let d: Diagnosis = serde_json::from_value(r.call(Call::Diagnose { phone: None }).unwrap().body).unwrap();
    assert!(!d.healthy, "{d:?}");
}

#[test]
fn without_a_cable_the_user_can_choose_wi_fi() {
    let r = rig_with(testkit::Config::default(), waiting());
    *r.pc.air.lock().unwrap() = Some(observer::Wireless::default());
    // known from the cable before, and now only around over the air
    r.pc.change(0, |p| (p.on_usb, p.cable, p.services, p.air_id) = (false, false, true, Some("wifi-1".into())));
    r.sim.ui(|u| u.unlisted = true);
    let next = |_: bool| r.setup(json!({ "action": "next" })).unwrap();
    let choose = |confirm: bool| r.setup(json!({ "action": "wireless", "confirm": confirm })).unwrap();
    let s = next(false);
    let step = s.step.unwrap();
    assert!(step.contains("data cable") && step.contains("`wireless`") && !s.needs_confirm);
    let s = choose(false);
    assert!(s.needs_confirm && s.step.unwrap().contains("administrator"));
    assert!(r.pc.done.lock().unwrap().iter().all(|d| !d.starts_with("start_wireless")), "nobody agreed yet");
    let t = Instant::now();
    assert!(choose(true).step.unwrap().contains("Screen Mirroring") && t.elapsed() < WAIT);
    // the code the phone asks for is told at once, not after the wait
    let pc = r.pc.clone();
    let j = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        *pc.air.lock().unwrap() = Some(observer::Wireless { running: true, allowed: true, step: Some("Type 1234 on the iPhone".into()), name: "DESK".into(), locked: false });
    });
    let t = Instant::now();
    assert!(next(false).step.unwrap().contains("1234") && t.elapsed() < WAIT);
    j.join().unwrap();
    r.pc.change(0, |p| (p.on_usb, p.wireless) = (true, true));
    // the pointer shows that it is the phone of the known bond, so it keeps its id
    let s = r.next_until(|s| s.ready);
    assert_eq!(s.phone.unwrap().id, "SIM-0001");
    open_in_two_steps(&r, "Settings", 0);
    let lost = |locked: bool| {
        r.pc.change(0, |p| (p.on_usb, p.wireless) = (false, false));
        let mut a = r.pc.air.lock().unwrap();
        (a.as_mut().unwrap().locked, a.as_mut().unwrap().step) = (locked, Some("Choose DESK under Screen Mirroring".into()));
    };
    // a lock ended it. Another receiver may be in this PC's place of the list by now, and without a picture nobody
    // sees that: the phone's screen would go there. So the user chooses, and nothing is sent to the phone
    lost(true);
    r.sim.ui(|u| u.mirrors_to = "SOMEBODY'S TV".into());
    let n = r.sim.inputs();
    let e = r.call(batch(json!([{ "do": "home" }]), "none")).unwrap_err();
    assert!(e.code == Code::PhoneNotReady && e.user_action.as_ref().is_some_and(|u| u.contains("DESK")), "{e:?}");
    assert!(next(false).step.unwrap().contains("DESK"));
    assert_eq!((r.sim.inputs(), r.sim.ui(|u| u.mirrored)), (n, 0));
    // the user did
    r.pc.change(0, |p| (p.on_usb, p.wireless) = (true, true));
    r.pc.air.lock().unwrap().as_mut().unwrap().locked = false;
    open_in_two_steps(&r, "Notes", 0);
    // the user stopped it
    lost(false);
    let n = r.sim.inputs();
    assert_eq!(r.call(batch(json!([{ "do": "home" }]), "none")).unwrap_err().code, Code::NoPhone);
    assert_eq!(r.sim.inputs(), n);
    // plugged in, the cable still waits for the user's word
    r.pc.change(0, |p| (p.on_usb, p.cable) = (true, true));
    assert_eq!(r.screen(json!({})).unwrap_err().code, Code::PhoneNotReady);
    assert!(r.setup(json!({ "action": "cable" })).unwrap().ready);
    r.screen(json!({ "force": true })).unwrap();
}

#[test]
fn choosing_wi_fi_on_the_cable_says_what_it_changes_on_the_phone() {
    let r = rig();
    assert_eq!(r.setup(json!({ "action": "wireless" })).unwrap_err().code, Code::NotPermitted, "off unless this PC offers it");
    *r.pc.air.lock().unwrap() = Some(observer::Wireless::default());
    let s = r.setup(json!({ "action": "wireless" })).unwrap();
    assert!(s.needs_confirm && s.step.unwrap().contains("every computer it trusts"));
    r.setup(json!({ "action": "wireless", "confirm": true })).unwrap();
    assert!(r.pc.done.lock().unwrap().iter().any(|d| d == "start_wireless SIM-0001"));
    // running already: a yes lets another phone pair, a question doesn't
    let opened = || r.pc.done.lock().unwrap().iter().filter(|d| *d == "pair_wireless").count();
    r.setup(json!({ "action": "wireless" })).unwrap();
    assert_eq!(opened(), 0);
    r.setup(json!({ "action": "wireless", "confirm": true })).unwrap();
    assert_eq!(opened(), 1);
    // capture over the cable would keep the phone from mirroring
    assert_eq!(phone::Eyes::state(&r.sim), phone::VideoState::Stopped);
    assert!(r.screen(json!({})).is_err());
    assert_eq!(phone::Eyes::state(&r.sim), phone::VideoState::Stopped);
}

#[test]
fn mice_that_ios_did_not_take_are_noticed_renewed_and_made_up_for() {
    for renews in [true, false] {
        // a small screen has the most to scroll
        let r = rig_on(Model::SE);
        r.pc.renews.store(renews, Relaxed);
        // fine at first, and dropped in the middle of the session
        r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "scroll", "direction": "down", "amount": 0.2 }]));
        r.sim.take_mice(false);
        if !renews {
            // no finger steps in for the wheel: that could press something. What it says is no "end of the list"
            let touches = r.sim.ui(|u| u.touches);
            // the wheel worked a moment ago, so this could be the end just as well
            let (e, a) = r.fails(json!([{ "do": "scroll_to", "text": "Focus" }]), 0, Code::TargetNotFound);
            assert!(e.detail.contains("not certain that this is the end") && e.detail.contains("diagnose") && a.body.to_string().contains("dropped"), "{e:?}");
            let (e, _) = r.fails(json!([{ "do": "scroll", "direction": "down" }]), 0, Code::TargetNotFound);
            assert!(e.detail.contains("neither way"), "{e:?}");
            assert_eq!(r.sim.ui(|u| u.touches), touches);
            assert_eq!(r.pc.done.lock().unwrap().iter().filter(|d| *d == "advertising").count(), 1, "renewed once");
            let d: Diagnosis = serde_json::from_value(r.call(Call::Diagnose { phone: None }).unwrap().body).unwrap();
            assert_eq!(d.checks.iter().find(|c| c.name == "mouse").unwrap().ok, Some(false));
            continue;
        }
        let b = r.good(json!([{ "do": "scroll_to", "text": "Focus" }]));
        assert!(b.notes.iter().any(|n| n.contains("dropped")), "{b:?}");
        // the first tap on the new connection arrives
        r.good(json!([{ "do": "tap", "text": "Focus" }, { "do": "wait_for", "gone": "Notifications" }]));
        assert_eq!(r.stack(), ["Settings", "Focus"]);
        r.sim.ui(|u| u.stack.pop());
        r.good(json!([{ "do": "scroll_to", "text": "Airplane Mode", "direction": "up" }, { "do": "scroll", "direction": "down", "amount": 0.6 }, { "do": "scroll_to", "text": "Developer Notes" }]));
        assert_eq!(r.pc.done.lock().unwrap().iter().filter(|d| *d == "advertising").count(), 1, "renewed once");
        let d: Diagnosis = serde_json::from_value(r.call(Call::Diagnose { phone: None }).unwrap().body).unwrap();
        let mouse = d.checks.iter().find(|c| c.name == "mouse").unwrap();
        assert!(d.healthy && mouse.ok == Some(renews), "{renews} {mouse:?}");
        // the end is still the end
        let b = r.good(json!([{ "do": "scroll", "direction": "down" }, { "do": "scroll", "direction": "down" }]));
        assert!(b.notes.last().unwrap().contains("at its end"), "{b:?}");
    }
}

/// As on a phone at the top of a list: the page moved a second ago, and each step back from the edge is swallowed.
#[test]
fn an_end_that_cannot_be_proven_is_not_called_a_dead_mouse() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "scroll", "direction": "down", "amount": 0.4 }]));
    r.sim.ui(|u| u.edge_swallows = 60.0);
    let (e, _) = r.fails(json!([{ "do": "scroll_to", "text": "No such row", "direction": "up" }]), 0, Code::TargetNotFound);
    assert!(e.detail.contains("not certain that this is the end") && !e.detail.contains("does not take this PC's mouse"), "{e:?}");
}

/// As on a phone: a list past its edge takes no turn the other way until it has sprung back, and one step back in many falls
/// short. The end is still found for certain, nothing is said of the mouse, and Bluetooth is left alone.
#[test]
fn the_end_of_a_list_is_proven_from_a_list_at_rest() {
    for short in [false, true] {
        for (up, amount) in [("up", 0.4), ("down", 3.0)] {
            let r = rig();
            r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "scroll", "direction": "down", "amount": amount }]));
            let what = format!("{up}, one step falls short: {short}");
            r.sim.ui(|u| u.edge_shortens = short);
            let b = r.good(json!([{ "do": "scroll", "direction": up, "amount": 2.0 }, { "do": "scroll", "direction": up }]));
            assert!(b.notes.iter().any(|n| n.contains("at its end")), "{what}: {b:?}");
            r.sim.ui(|u| u.edge_shortens = short);
            let (e, a) = r.fails(json!([{ "do": "scroll_to", "text": "No such row", "direction": up }]), 0, Code::TargetNotFound);
            let all = format!("{:?} {e:?} {}", b.notes, a.body);
            assert!(!["neither way", "not certain", "dropped", "mouse"].iter().any(|w| all.contains(w)), "{what}: {all}");
            assert!(!r.pc.done.lock().unwrap().iter().any(|d| d == "advertising"), "{what}: Bluetooth was renewed");
        }
    }
}

#[test]
fn a_driver_left_by_an_earlier_run_works_and_waits_for_a_yes() {
    let r = rig();
    r.pc.left_over.store(true, Relaxed);
    r.good(json!([{ "do": "home" }]));
    let s = r.setup(json!({ "action": "next" })).unwrap();
    assert!(s.ready && s.notes.iter().any(|n| n.contains("Apple's driver")), "{s:?}");
    let d: Diagnosis = serde_json::from_value(r.call(Call::Diagnose { phone: None }).unwrap().body).unwrap();
    assert!(d.healthy && d.checks.iter().any(|c| c.name == "driver_return" && c.ok == Some(true) && c.detail.contains("earlier run")), "{d:?}");
    assert_eq!(r.pc.agreed.load(Relaxed), 0);
    // a switch to Apple's driver would show the prompt unannounced
    let apple = Call::Device { phone: None, cmd: DeviceCmd::UsbMode { mode: UsbMode::Apple, force: false, confirm: false } };
    assert_eq!(r.call(apple).unwrap_err().code, Code::AdminRequired);
    let s = r.setup(json!({ "action": "next", "confirm": true })).unwrap();
    assert!(s.ready && !s.notes.iter().any(|n| n.contains("Apple's driver")));
    assert_eq!((r.pc.agreed.load(Relaxed), r.pc.left_over.load(Relaxed)), (1, false));
}

#[test]
fn a_running_batch_keeps_the_observer_alive() {
    let r = rig();
    assert!(!r.obs.status().busy);
    std::thread::scope(|s| {
        s.spawn(|| r.good(json!([{ "do": "wait", "ms": 3000 }])));
        assert!(eventually(|| r.obs.status().busy));
    });
    assert!(!r.obs.status().busy);
}

#[test]
fn a_dialog_is_not_taken_for_assistive_touch_being_off() {
    let r = rig();
    r.pc.links.lock().unwrap().clear();
    // every place the pointer goes lights up a button of the dialog
    r.sim.ui(|u| {
        u.hover = true;
        u.popup = Some(testkit::Popup::new("Allow notifications?", "", &["Allow", "Don't Allow", "Later", "Close", "OK", "Cancel", "Not Now", "Dismiss"]));
    });
    let question = |s: &SetupResult| s.step.as_ref().is_some_and(|s| s.contains("question"));
    r.next_until(|s| s.ready || question(s));
    // with AssistiveTouch really off, the dialog is still the first thing to say
    r.pc.links.lock().unwrap().clear();
    r.sim.ui(|u| (u.assistive, u.hover) = (false, false));
    r.next_until(question);
    r.sim.ui(|u| u.popup = None);
    r.next_until(|s| s.step.as_ref().is_some_and(|s| s.contains("AssistiveTouch")));
}

#[test]
fn a_phone_that_leaves_usb_for_a_moment_is_waited_for() {
    let r = rig();
    r.good(json!([{ "do": "home" }]));
    r.pc.change(0, |p| p.on_usb = false);
    r.pc.gap.store(true, Relaxed);
    let pc = r.pc.clone();
    let j = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        pc.change(0, |p| p.on_usb = true);
        pc.gap.store(false, Relaxed);
    });
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    j.join().unwrap();
    // unplugged for good
    r.pc.change(0, |p| p.on_usb = false);
    assert_eq!(r.call(batch(json!([{ "do": "home" }]), "none")).unwrap_err().code, Code::NoPhone);
}

/// The phone's log of each step, by its number. Without a filter nothing is sent: the whole log is far too busy.
#[test]
fn a_batch_brings_the_log_of_its_steps() {
    let r = rig();
    let with = |log: Value, steps: Value| r.call(Call::Batch(serde_json::from_value(json!({ "actions": steps, "observe": "none", "log": log })).unwrap()));
    let a = with(json!({ "process": "Buddy" }), json!([{ "do": "open_app", "name": "Settings" }, { "do": "wait", "ms": 50 }, { "do": "tap", "text": "Nowhere", "timeout_ms": 200 }])).unwrap();
    let b: BatchResult = serde_json::from_value(a.body).unwrap();
    assert_eq!(b.failed.as_ref().map(|f| f.index), Some(2), "{b:?}");
    for i in 0..3 {
        assert!(b.log.iter().any(|l| l.starts_with(&format!("{i}|Buddy|")) && l.contains(&format!("step {i}"))), "{i}: {:?}", b.log);
    }
    assert!(r.good(json!([{ "do": "wait", "ms": 10 }])).log.is_empty(), "nobody asked");
    let n = r.sim.inputs();
    assert_eq!(with(json!({}), json!([{ "do": "home" }])).unwrap_err().code, Code::BadRequest);
    assert_eq!(r.sim.inputs(), n);
}

#[test]
fn the_status_bar_is_real_unless_the_agent_asks_for_the_demo_one() {
    let r = rig();
    let note = |v: &View| v.note.clone().unwrap_or_default();
    let (v, _) = r.screen(json!({ "force": true })).unwrap();
    assert!(!r.sim.demo() && !note(&v).contains("Demo"), "{v:?}");
    let (v, _) = r.screen(json!({ "demo": true, "force": true })).unwrap();
    assert!(r.sim.demo() && note(&v).contains("not real") && note(&v).contains("`info`"), "{v:?}");
    // once
    assert!(!note(&r.screen(json!({ "force": true })).unwrap().0).contains("Demo"));
    r.screen(json!({ "demo": false })).unwrap();
    assert!(!r.sim.demo());
}
