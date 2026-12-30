//! Going on with a batch that stopped, and what is known when an answer got lost.

mod common;

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;

use common::*;
use pipe::Service;
use proto::wire::Call;
use proto::*;
use serde_json::{Value, json};
use testkit::{Page, Rect, Rgb, Scene};

const NAMES: [&str; 4] = ["Alpha", "Bravo", "Charlie", "Delta"];

/// Buttons that count, and one that is missing at first.
#[derive(Default)]
struct Buttons {
    pressed: [u32; 4],
    hidden: Option<usize>,
    typed: String,
}

impl Page for Buttons {
    fn draw(&self, s: &mut Scene, (w, _): (f32, f32), _: f64) {
        for (i, n) in NAMES.iter().enumerate().filter(|b| self.hidden != Some(b.0)) {
            let r = Rect::new(40.0, 200.0 + 80.0 * i as f32, w - 80.0, 50.0);
            s.fill(r, 10.0, Rgb(255, 255, 255));
            s.centred(w / 2.0, r.y + 32.0, 20.0, Rgb(0, 0, 0), false, &format!("{n} button"));
            s.text(24.0, 560.0 + 26.0 * i as f32, 20.0, Rgb(0, 0, 0), false, &format!("{n} was pressed {} times", self.pressed[i]));
            s.hit(r, i as u32);
        }
    }
    fn tap(&mut self, hit: Option<u32>, _: (f32, f32), _: f64) {
        if let Some(i) = hit {
            self.pressed[i as usize] += 1;
        }
    }
    fn typed(&mut self, c: char, _: f64) {
        self.typed.push(c);
    }
}

fn buttons(hidden: Option<usize>) -> Rig {
    let r = rig();
    r.sim.ui(|u| u.show(Buttons { hidden, ..Buttons::default() }));
    r.good(json!([{ "do": "wait_for", "stable": true }]));
    r
}

fn pressed(r: &Rig) -> [u32; 4] {
    r.sim.ui(|u| u.page::<Buttons>().pressed)
}

fn go_on(r: &Rig, id: &str, actions: Value) -> Result<BatchResult> {
    let a = r.call(Call::Batch(BatchArgs { resume: Some(id.into()), actions: serde_json::from_value(actions).unwrap(), ..BatchArgs::default() }))?;
    Ok(serde_json::from_value(a.body).unwrap())
}

fn tap(i: usize) -> Value {
    json!({ "do": "tap", "text": format!("{} button", NAMES[i]), "timeout_ms": 500 })
}

#[test]
fn it_goes_on_at_the_step_that_was_not_sent() {
    let r = buttons(Some(2));
    let (b, _) = r.batch(json!([tap(0), { "do": "tap", "text": "Not there", "optional": true, "timeout_ms": 200 }, tap(2), tap(3)]));
    let id = b.resume.clone().unwrap_or_else(|| panic!("{b:?}"));
    assert!(b.failed.as_ref().is_some_and(|f| f.index == 2 && !f.sent));
    // what was in the way is gone
    r.sim.ui(|u| u.page::<Buttons>().hidden = None);
    let b = go_on(&r, &id, json!([])).unwrap();
    assert!(b.ok && b.completed == 4 && b.skipped == [1], "{b:?}");
    assert_eq!(pressed(&r), [1, 0, 1, 1], "nothing twice");
    // used up
    assert!(go_on(&r, &id, json!([])).unwrap_err().detail.contains("already"));
    assert_eq!(pressed(&r), [1, 0, 1, 1]);
}

#[test]
fn a_step_that_was_sent_is_never_repeated_by_itself() {
    let stop = || {
        let r = buttons(None);
        let mut unproven = tap(1);
        (unproven["expect"], unproven["timeout_ms"]) = (json!({ "text": "Thank you" }), json!(600));
        let (b, _) = r.batch(json!([tap(0), unproven, tap(2)]));
        assert!(b.failed.as_ref().is_some_and(|f| f.sent && f.error.code == Code::NotConfirmed), "{b:?}");
        (r, b.resume.unwrap())
    };
    let (r, id) = stop();
    let e = go_on(&r, &id, json!([])).unwrap_err();
    assert!(e.code == Code::NotPermitted && e.detail.contains("Bravo button"), "{e:?}");
    assert_eq!(pressed(&r), [1, 1, 0, 0]);
    // refusing used nothing up
    assert!(go_on(&r, &id, json!([{ "do": "skip" }])).unwrap().ok);
    assert_eq!(pressed(&r), [1, 1, 1, 0]);
    let (r, id) = stop();
    assert!(go_on(&r, &id, json!([tap(3), tap(3)])).unwrap().ok);
    assert_eq!(pressed(&r), [1, 1, 1, 2]);
}

/// A new step means the picture the agent has now, the old ones the picture from before the batch.
#[test]
fn coordinates_keep_their_meaning() {
    let r = buttons(Some(1));
    let v = r.screen(json!({ "force": true })).unwrap().0;
    let k = v.width as f32 / r.sim.ui(|u| u.size().0);
    let at = |i: usize| json!([214.0 * k, (225.0 + 80.0 * i as f32) * k]);
    let (b, _) = r.batch(json!([tap(0), tap(1), { "do": "tap", "at": at(3) }]));
    let id = b.resume.unwrap();
    r.sim.ui(|u| u.page::<Buttons>().hidden = None);
    // the last picture is a small cut now
    let z = r.screen(json!({ "zoom": [0, 180.0 * k, v.width, 70.0 * k] })).unwrap().0;
    let mid = json!([z.width as f32 / 2.0, z.height as f32 * 45.0 / 70.0]);
    let b = go_on(&r, &id, json!([{ "do": "tap", "at": mid }])).unwrap();
    assert!(b.ok, "{b:?}");
    assert_eq!(pressed(&r), [2, 0, 0, 1]);
}

#[test]
fn only_what_can_be_gone_on_with_has_an_id() {
    let r = buttons(Some(1));
    let (b, _) = r.batch(json!([tap(1)]));
    assert!(!b.ok && b.resume.is_none(), "one step alone is as easily sent again");
    assert!(r.good(json!([tap(0), tap(0)])).resume.is_none());
    assert_eq!(go_on(&r, "r77", json!([])).unwrap_err().code, Code::BadRequest);
    let e = r.call(batch(json!([tap(0), { "do": "skip" }]), "none")).map(drop).unwrap_err();
    assert!(e.code == Code::BadRequest && e.detail.contains("resume"), "{e:?}");
    // another program doesn't get at it
    let (b, _) = r.batch(json!([tap(1), tap(0)]));
    let c = Call::Batch(BatchArgs { resume: b.resume, ..BatchArgs::default() });
    r.obs.client_gone(&r.me);
    assert_eq!(r.call_as(&client(5, "another"), c, &|| false).map(drop).unwrap_err().code, Code::BadRequest);
}

fn last_batch(r: &Rig, who: &pipe::Client) -> Value {
    r.call_as(who, Call::Device { phone: None, cmd: DeviceCmd::LastBatch }, &|| false).unwrap().body
}

/// The client gives up while the second step runs.
#[test]
fn a_lost_answer_is_made_up_for() {
    let r = buttons(None);
    let gone = AtomicBool::new(false);
    let steps = json!([tap(0), { "do": "type", "text": "secret words" }, { "do": "wait_for", "text": "Never", "timeout_ms": 60_000 }, tap(1)]);
    std::thread::scope(|s| {
        s.spawn(|| {
            assert!(eventually(|| r.sim.ui(|u| u.page::<Buttons>().typed.len()) == 12));
            std::thread::sleep(Duration::from_millis(600));
            gone.store(true, Relaxed);
        });
        let _ = r.call_as(&r.me, batch(steps, "none"), &|| gone.load(Relaxed));
    });
    let v = last_batch(&r, &r.me);
    let v_steps = v["steps"].clone();
    let lines: Vec<&str> = v["steps"].as_array().unwrap().iter().map(|l| l.as_str().unwrap()).collect();
    assert!(lines[0].ends_with(": done") && lines[1] == "1 `type`: done" && lines[2].contains("failed, not sent") && lines[3].ends_with("not run"), "{lines:?}");
    assert!(!v.to_string().contains("secret") && last_batch(&r, &client(10, "another"))["batch"].is_null());
    // nor is another window of the same program told, as long as this one is there
    assert!(last_batch(&r, &client(9, "tester"))["batch"].is_null());
    // and this one is told, once
    let (v, _) = r.screen(json!({ "force": true })).unwrap();
    assert!(v.note.as_ref().is_some_and(|n| n.contains("step 2") && n.contains("nothing of it was sent")), "{:?}", v.note);
    assert!(r.screen(json!({ "force": true })).unwrap().0.note.is_none());
    assert_eq!(pressed(&r), [1, 0, 0, 0]);
    // a new connection of the same program can ask when the old one is gone
    r.obs.client_gone(&r.me);
    assert_eq!(last_batch(&r, &client(9, "tester"))["steps"], v_steps);
}

#[test]
fn an_answer_that_arrived_is_not_brought_up_again() {
    let r = buttons(None);
    r.good(json!([tap(0)]));
    let b = r.good(json!([tap(0)]));
    assert!(b.notes.is_empty(), "{b:?}");
    let v = last_batch(&r, &r.me);
    assert!(v["running"] == false && v["steps"] == json!(["0 `tap` on 'Alpha button': done"]), "{v}");
}

/// The answer to a press got lost, and the agent sends the same again.
#[test]
fn the_same_batch_after_a_lost_answer_is_not_pressed_again() {
    let r = buttons(None);
    let gone = AtomicBool::new(false);
    let steps = json!([tap(0), { "do": "wait_for", "text": "Never", "timeout_ms": 60_000 }]);
    std::thread::scope(|s| {
        s.spawn(|| {
            assert!(eventually(|| pressed(&r)[0] == 1));
            std::thread::sleep(Duration::from_millis(600));
            gone.store(true, Relaxed);
        });
        let _ = r.call_as(&r.me, batch(steps.clone(), "none"), &|| gone.load(Relaxed));
    });
    let e = r.call(batch(steps, "none")).map(drop).unwrap_err();
    assert!(e.code == Code::NotPermitted && e.detail.contains("word for word"), "{e:?}");
    assert_eq!(pressed(&r), [1, 0, 0, 0]);
}
