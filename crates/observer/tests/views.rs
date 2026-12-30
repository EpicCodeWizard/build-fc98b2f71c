//! What an agent is shown: small, in part, only what is new; and pictures that are saved and compared with.

mod common;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::*;
use observer::Observer;
use phone::{Eyes, Frame, Order, Recorded, Recorder, VideoState};
use pipe::Service;
use proto::*;
use proto::wire::Call;
use serde_json::{Value, json};
use testkit::{Place, Sim};

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let p = std::env::temp_dir().join(format!("iphone-mcp-views-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&p).unwrap();
        Dir(p)
    }
    fn at(&self, n: &str) -> String {
        self.0.join(n).display().to_string()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn settings() -> Rig {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    r
}

/// Width and height that the image itself has.
fn size(a: &pipe::Answer) -> (u32, u32) {
    let i = &a.images[0];
    let real = if &*i.mime == "image/jpeg" { capture::jpeg::dimensions(&i.data).unwrap() } else { (i.width, i.height) };
    assert_eq!(real, (i.width, i.height));
    real
}

#[test]
fn small_is_half_and_its_places_can_be_tapped() {
    let r = settings();
    let (b, a) = r.batch_observe(json!([{ "do": "wait_for", "stable": true }]), "small");
    // it has the whole picture already
    assert!(b.view.unwrap().unchanged && a.images.is_empty());
    let [x, y] = r.at("General");
    let (v, a) = r.screen(json!({ "detail": "small", "force": true })).unwrap();
    assert_eq!((size(&a), (v.width, v.height)), ((296, 640), (296, 640)));
    // places are those of the small one from now on
    r.good(json!([{ "do": "tap", "at": [x / 2.0, y / 2.0] }]));
    assert_eq!(r.stack(), ["Settings", "General"]);
    // a small one doesn't stand for a full one
    let other = client(5, "new");
    let look = |v: Value| r.call_as(&other, Call::Screen(serde_json::from_value(v).unwrap()), &|| false).unwrap();
    assert_eq!(look(json!({ "detail": "small" })).images.len(), 1);
    let a = look(json!({ "detail": "small" }));
    assert_eq!((a.images.len(), a.body["unchanged"].as_bool(), a.body["width"].as_u64()), (0, Some(true), Some(296)), "places are those of the picture it has");
    assert_eq!(size(&look(json!({}))), (592, 1280));
}

#[test]
fn a_region_is_cut_at_the_same_scale() {
    let r = settings();
    let (_, a) = r.screen(json!({ "region": [0, 200, 592, 300], "force": true })).unwrap();
    let (w, h) = size(&a);
    assert!(w.abs_diff(592) <= 1 && h.abs_diff(300) <= 2, "{w}x{h}");
    r.screen(json!({ "force": true })).unwrap();
    let (_, a) = r.screen(json!({ "region": [0, 0, 400, 100], "detail": "small", "force": true })).unwrap();
    assert!(size(&a).0.abs_diff(200) <= 2);
    // at the end of a batch as well, in pixels of the last picture
    r.screen(json!({ "force": true })).unwrap();
    let mut v = json!({ "actions": [{ "do": "wait", "ms": 10 }], "region": [100, 100, 200, 100] });
    let run = |v: &Value| r.call(Call::Batch(serde_json::from_value(v.clone()).unwrap()));
    let a = run(&v).unwrap();
    assert!(size(&a).0.abs_diff(200) <= 2 && a.images.len() == 1);
    for (region, observe) in [(json!([0, 0, 0, 5]), "image"), (json!([0, 0, 50, 50]), "changes"), (json!([0, 0, 50, 50]), "elements")] {
        (v["region"], v["observe"]) = (region, json!(observe));
        assert_eq!(run(&v).unwrap_err().code, Code::BadRequest, "{observe}");
    }
    assert_eq!(r.screen(json!({ "region": [5000, 5000, 50, 50] })).unwrap_err().code, Code::BadRequest);
}

#[test]
fn changes_are_a_part_or_the_whole_with_the_reason() {
    let r = settings();
    // nothing new
    let (b, a) = r.batch_observe(json!([{ "do": "wait", "ms": 10 }]), "changes");
    assert!(b.view.unwrap().unchanged && a.images.is_empty());
    let (b, a) = r.batch_observe(json!([{ "do": "home" }]), "changes");
    let v = b.view.unwrap();
    assert!(v.note.as_ref().is_some_and(|n| n.contains("most of it changed")) && size(&a) == (592, 1280), "{v:?}");
    // one button that turns up
    r.sim.ui(|u| u.home_searches = true);
    std::thread::sleep(Duration::from_millis(400));
    let (b, a) = r.batch_observe(json!([{ "do": "wait", "ms": 10 }]), "changes");
    let new = b.view.unwrap();
    let (w, h) = size(&a);
    assert!(w * h < 592 * 1280 / 8, "{w}x{h}");
    let note = new.note.unwrap();
    assert!(note.contains(&format!("since frame {},", v.frame_id)), "{note}");
    assert!(note.contains("there at [") && !note.contains("[-"), "{note}");
    // with that it knows the whole screen again
    let (b, a) = r.batch_observe(json!([{ "do": "wait", "ms": 10 }]), "image");
    assert!(b.view.unwrap().unchanged && a.images.is_empty());
    r.sim.ui(|u| u.home_searches = false);
    std::thread::sleep(Duration::from_millis(400));
    r.batch_observe(json!([{ "do": "wait", "ms": 10 }]), "changes");
    r.sim.ui(|u| u.home_searches = true);
    std::thread::sleep(Duration::from_millis(400));
    let (_, a) = r.batch_observe(json!([{ "do": "wait", "ms": 10 }]), "changes");
    // places in it count from its own corner, and lead to the right thing
    let (w, h) = size(&a);
    r.good(json!([{ "do": "tap", "at": [w as f32 / 2.0, h as f32 / 2.0] }]));
    assert_eq!(r.sim.ui(|u| u.place.clone()), Place::Spotlight);
}

#[test]
fn who_has_seen_nothing_gets_everything() {
    let r = rig();
    let (b, a) = r.batch_observe(json!([{ "do": "wait", "ms": 10 }]), "changes");
    assert!(size(&a) == (592, 1280) && b.view.unwrap().note.unwrap().contains("no earlier picture"));
}

#[test]
fn a_failure_shows_everything() {
    let r = settings();
    for observe in ["small", "changes"] {
        let (b, a) = r.batch_observe(json!([{ "do": "assert", "text": "Nowhere" }]), observe);
        assert!(!b.ok && size(&a) == (592, 1280), "{observe}");
    }
}

#[test]
fn a_saved_picture_is_only_named_and_can_be_compared_with() {
    let (r, d) = (settings(), Dir::new("save"));
    let (b, a) = r.batch_observe(json!([{ "do": "tap", "text": "General" }, { "do": "screenshot", "save_to": d.at("a.png") }]), "none");
    assert!(b.ok && a.images.is_empty() && b.notes.iter().any(|n| n.starts_with("Saved ") && n.contains("1284x2778")), "{b:?}");
    let (v, a) = r.screen(json!({ "save_to": d.at("b.jpg") })).unwrap();
    assert!(a.images.is_empty() && v.note.unwrap().contains("b.jpg"));
    assert_eq!(capture::jpeg::dimensions(&std::fs::read(d.at("b.jpg")).unwrap()).unwrap(), (1284, 2778));
    let same = || json!([{ "do": "assert", "same_as": d.at("a.png") }]);
    let b = r.good(same());
    assert!(b.notes.iter().any(|n| n.contains("saved picture: same")), "{b:?}");
    r.good(json!([{ "do": "home" }]));
    let (e, _) = r.fails(same(), 0, Code::AssertFailed);
    assert!(e.detail.contains("differs:"), "{e:?}");
    r.fails(json!([{ "do": "assert", "same_as": d.at("none.png") }]), 0, Code::BadRequest);
    r.fails(json!([{ "do": "assert", "same_as": d.at("b.jpg") }]), 0, Code::BadRequest);
    // refused before the first step is done
    let n = r.sim.inputs();
    for bad in [
        json!({ "do": "screenshot", "save_to": d.at("a.png") }),
        json!({ "do": "screenshot", "save_to": d.at("a.bat") }),
        json!({ "do": "assert", "text": "x", "most": 1 }),
        json!({ "do": "assert", "same_as": d.at("a.png"), "most": 101 }),
    ] {
        let e = r.call(batch(json!([{ "do": "tap", "text": "Notes" }, bad.clone()]), "none")).unwrap_err();
        assert_eq!(e.code, Code::BadRequest, "{bad}");
    }
    // another computer: no mistake in the name, but not allowed
    let e = r.call(batch(json!([{ "do": "tap", "text": "Notes" }, { "do": "screenshot", "save_to": r"\\server\share\a.png" }]), "none")).unwrap_err();
    assert_eq!(e.code, Code::NotPermitted);
    assert_eq!(r.sim.inputs(), n);
}

#[test]
fn a_black_or_private_screen_is_not_saved() {
    let (r, d) = (settings(), Dir::new("private"));
    r.good(json!([{ "do": "home" }]));
    let (b, _) = r.batch(json!([{ "do": "app_switcher" }, { "do": "screenshot", "save_to": d.at("b.png") }]));
    assert_eq!(b.failed.unwrap().error.code, Code::NotPermitted);
    r.sim.ui(|u| u.open_app("Bank"));
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(r.screen(json!({ "save_to": d.at("a.png") })).unwrap_err().code, Code::ProtectedScreen);
    assert_eq!(std::fs::read_dir(&d.0).unwrap().count(), 0);
}

/// From the end of a tap's input to the answer, for each view, on a quiet PC:
/// `cargo test --profile spike -p observer --test views -- --ignored --nocapture how_long`
#[test]
#[ignore]
fn how_long_after_a_tap() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "InputProbe" }]));
    let at = ["4Txt", "2Scr"].map(|t| r.at(t));
    for view in ["image", "small", "changes", "text", "none"] {
        let (mut ms, mut encode, mut bytes) = (Vec::new(), Vec::new(), 0);
        let mut waited = Vec::new();
        for i in 0..30 {
            // two pages in turn
            // places are those of the last picture, and nothing has to be looked for before the tap
            r.screen(json!({ "force": true })).unwrap();
            let t = Instant::now();
            let (b, a) = r.batch_observe(json!([{ "do": "tap", "at": at[i % 2] }]), view);
            assert!(b.ok, "{b:?}");
            ms.push(t.elapsed().as_secs_f32() * 1000.0 - b.timing_ms.input);
            encode.push(b.timing_ms.encode);
            waited.push(b.timing_ms.waiting_on_phone);
            bytes += a.images.iter().map(|i| i.data.len()).sum::<usize>();
        }
        ms.sort_by(f32::total_cmp);
        encode.sort_by(f32::total_cmp);
        waited.sort_by(f32::total_cmp);
        eprintln!("{view}: {:.0} / {:.0} ms without the input itself, of that {:.0} / {:.0} waiting for the phone, {:.1} / {:.1} to make the picture (p50 / p95), {} KB", ms[15], ms[28], waited[15], waited[28], encode[15], encode[28], bytes / 30_000);
    }
}

type Hook = Arc<Mutex<Option<Box<dyn FnOnce() + Send>>>>;

/// Runs `hook` once, just before it gives the newest picture to the thread of the test. The thread that asks the phone about its
/// lock takes pictures as well, and a call from in there would wait for that very thread.
struct Between(Sim, Hook, std::thread::ThreadId);

impl Recorder for Between {
    fn record(&self, to: &Path, order: Order) -> Result<()> {
        self.0.record(to, order)
    }
    fn record_end(&self) -> Result<Recorded> {
        self.0.record_end()
    }
    fn record_end_before(&self, at: u64) -> Result<Recorded> {
        self.0.record_end_before(at)
    }
}

impl Eyes for Between {
    fn wake(&self) -> Result<()> {
        self.0.wake()
    }
    fn state(&self) -> VideoState {
        Eyes::state(&self.0)
    }
    fn latest(&self) -> Option<Frame> {
        let h = if std::thread::current().id() == self.2 { self.1.lock().unwrap().take() } else { None };
        if let Some(h) = h {
            h();
        }
        self.0.latest()
    }
    fn newer(&self, id: u64, wait: Duration) -> Option<Frame> {
        self.0.newer(id, wait)
    }
    fn recent(&self, id: u64) -> Option<Frame> {
        self.0.recent(id)
    }
    fn demo_bar(&self, on: bool) -> Result<()> {
        self.0.demo_bar(on)
    }
    fn recording(&self) -> Option<f64> {
        self.0.recording()
    }
    fn stop(&self) {
        Eyes::stop(&self.0)
    }
}

/// Both checks of a save find the screen public, though another call went through Spotlight between them.
#[test]
fn nothing_is_saved_when_a_private_time_came_and_went_meanwhile() {
    let (d, sim, hook) = (Dir::new("between"), Sim::new(Default::default()), Hook::default());
    let pc = pc(vec![sim.clone()]);
    *pc.camera.lock().unwrap() = Some(Arc::new(Between(sim.clone(), hook.clone(), std::thread::current().id())));
    let obs = Arc::new(Observer::new(pc.clone(), quick()));
    let user = User::default();
    user.sits_at(&obs, |_| Some(true));
    let r = Rig { pc, sim, obs: obs.clone(), me: client(1, "tester"), user };
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    let through = move |first: &'static str| -> Box<dyn FnOnce() + Send> {
        let obs = obs.clone();
        Box::new(move || {
            let run = move || obs.call(&client(1, "tester"), batch(json!([{ "do": first }, { "do": "home" }]), "none"), &|_, _, _| {}, &|| false).unwrap();
            let a = std::thread::spawn(run).join().unwrap();
            assert!(a.body["ok"] == true, "{}", a.body);
        })
    };
    *hook.lock().unwrap() = Some(through("app_switcher"));
    let e = r.screen(json!({ "save_to": d.at("a.png") })).unwrap_err();
    assert!(hook.lock().unwrap().is_none(), "nothing came between");
    assert!(e.code == Code::ProtectedScreen && e.detail.contains("save it again"), "{e:?}");
    assert_eq!(std::fs::read_dir(&d.0).unwrap().count(), 0, "not even a part of it");
    r.screen(json!({ "save_to": d.at("a.png") })).unwrap();
    assert!(d.0.join("a.png").exists());
}
