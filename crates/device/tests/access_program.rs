//! The program `access`: one switch at a time, and it always ends as it began.

mod mock;
#[path = "../examples/access.rs"]
#[allow(dead_code)]
mod program;

use std::sync::atomic::Ordering::SeqCst;
use std::sync::Arc;
use std::time::Duration;

use mock::{dict, UDID};
use phone::Switch;
use plist::{Dictionary, Value};
use program::{Do, Run};

struct Dir(std::path::PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const KEYS: [(Switch, &str); 2] = [(Switch::AssistiveTouch, "AssistiveTouchEnabledByiTunes"), (Switch::Zoom, "ZoomTouchEnabledByiTunes")];

fn rig(v: Option<Value>) -> (Arc<mock::Phone>, Dir) {
    let m = mock::phone();
    if let Some(v) = v {
        m.access.lock().unwrap().insert(KEYS[0].1.into(), v);
    }
    let d = std::env::temp_dir().join(format!("iphone-mcp-access-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&d).unwrap();
    (m, Dir(d))
}

/// A phone whose Zoom is off.
fn zoom(more: Dictionary) -> (Arc<mock::Phone>, Dir) {
    let (m, d) = rig(Some(Value::Integer(1.into())));
    let mut a = m.access.lock().unwrap();
    a.insert(KEYS[1].1.into(), Value::Integer(0.into()));
    a.extend(more);
    drop(a);
    (m, d)
}

fn go_on(m: &Arc<mock::Phone>, d: &Dir, which: Switch, what: Do, hold: u64) -> (Result<(), String>, String) {
    let mut out = Vec::new();
    let r = Run { phone: &m.mux().phone(UDID), which, folder: &d.0, hold: Duration::from_millis(hold), patience: Duration::ZERO, apart: Duration::ZERO }.go(what, &mut out);
    (r, String::from_utf8(out).unwrap())
}

fn go(m: &Arc<mock::Phone>, d: &Dir, what: Do, hold: u64) -> (Result<(), String>, String) {
    go_on(m, d, Switch::AssistiveTouch, what, hold)
}

fn written_to(m: &mock::Phone, which: Switch) -> Vec<String> {
    let key = format!("switch {} ", KEYS.iter().find(|k| k.0 == which).unwrap().1);
    m.asked.lock().unwrap().iter().filter_map(|a| a.strip_prefix(&key).map(str::to_owned)).collect()
}

fn written(m: &mock::Phone) -> Vec<String> {
    written_to(m, Switch::AssistiveTouch)
}

fn stands(m: &mock::Phone, i: usize) -> Option<bool> {
    m.access.lock().unwrap().get(KEYS[i].1).map(|v| v.as_boolean().unwrap_or_else(|| v.as_signed_integer() == Some(1)))
}

fn now(m: &mock::Phone) -> Option<bool> {
    stands(m, 0)
}

fn note(d: &Dir) -> bool {
    d.0.join("assistive-was.txt").exists()
}

#[test]
fn the_trial_ends_as_it_began() {
    for (v, on) in [(Value::Integer(1.into()), true), (Value::Boolean(true), true), (Value::Integer(0.into()), false), (Value::Boolean(false), false)] {
        let (m, d) = rig(Some(v));
        let (r, out) = go(&m, &d, Do::Trial, 1);
        r.unwrap();
        // the same first, which changes nothing
        assert_eq!(written(&m), [on, !on, on].map(|b| b.to_string()), "{out}");
        assert_eq!(now(&m), Some(on));
        assert!(!note(&d) && out.contains("BACK"), "{out}");
    }
}

#[test]
fn reading_writes_nothing_and_a_silent_phone_is_left_alone() {
    let (m, d) = rig(Some(Value::Boolean(false)));
    assert!(go(&m, &d, Do::State, 0).1.contains("STATE: off"));
    assert!(written(&m).is_empty());
    for v in [None, Some(Value::Integer(7.into())), Some("yes".into())] {
        let (m, d) = rig(v);
        assert!(go(&m, &d, Do::State, 0).1.contains("doesn't say"));
        for what in [Do::Trial, Do::On] {
            assert!(go(&m, &d, what, 0).0.is_err());
        }
        assert!(written(&m).is_empty() && !note(&d));
    }
}

#[test]
fn a_phone_that_refuses_or_ignores_it_keeps_what_it_had() {
    let (m, d) = rig(Some(Value::Integer(1.into())));
    *m.forbids.lock().unwrap() = Some("SetProhibited");
    let (r, _) = go(&m, &d, Do::Trial, 0);
    assert!(r.unwrap_err().contains("Nothing changed"));
    assert_eq!((written(&m), now(&m), note(&d)), (vec!["true".to_string()], Some(true), false));

    // says yes, does nothing
    let (m, d) = rig(Some(Value::Integer(1.into())));
    m.deaf.store(true, SeqCst);
    assert!(go(&m, &d, Do::Trial, 0).0.is_err());
    assert_eq!((now(&m), note(&d)), (Some(true), false));
}

#[test]
fn a_cable_that_goes_half_way_is_made_good_by_the_next_run() {
    let (m, d) = rig(Some(Value::Integer(1.into())));
    let (r, _) = std::thread::scope(|s| {
        let h = s.spawn(|| go(&m, &d, Do::Trial, 300));
        while written(&m).len() < 2 {
            std::thread::sleep(Duration::from_millis(2));
        }
        m.unplug();
        h.join().unwrap()
    });
    let e = r.unwrap_err();
    assert!(e.contains("NOT PUT BACK") && e.contains("has to be on") && e.contains("Settings"), "{e}");
    assert!(note(&d) && now(&m) == Some(false));
    m.attached.store(true, SeqCst);
    // whatever it is asked, and also when the phone is wanted
    std::fs::write(d.0.join("DROP"), "").unwrap();
    let (_, out) = go(&m, &d, Do::State, 0);
    assert!(out.contains("BACK") && now(&m) == Some(true) && !note(&d), "{out}");
}

#[test]
fn drop_in_the_middle_puts_it_back_at_once() {
    let (m, d) = rig(Some(Value::Integer(1.into())));
    let t = std::time::Instant::now();
    std::thread::scope(|s| {
        let h = s.spawn(|| go(&m, &d, Do::Trial, 20_000));
        while written(&m).len() < 2 {
            std::thread::sleep(Duration::from_millis(2));
        }
        std::fs::write(d.0.join("DROP"), "").unwrap();
        assert!(h.join().unwrap().0.unwrap_err().contains("stopped"));
    });
    assert!(t.elapsed() < Duration::from_secs(10));
    assert_eq!((now(&m), note(&d)), (Some(true), false));
    // and before anything: not a single write
    let n = written(&m).len();
    assert!(go(&m, &d, Do::Trial, 0).0.is_err());
    assert_eq!(written(&m).len(), n);
}

#[test]
fn on_only_when_it_is_off() {
    let (m, d) = rig(Some(Value::Integer(1.into())));
    go(&m, &d, Do::On, 0).0.unwrap();
    assert!(written(&m).is_empty());
    let (m, d) = rig(Some(Value::Integer(0.into())));
    go(&m, &d, Do::On, 0).0.unwrap();
    assert_eq!((written(&m), now(&m), note(&d)), (vec!["true".to_string()], Some(true), false));
}

#[test]
fn zoom_is_held_until_told_and_nothing_else_is_written() {
    let (m, d) = zoom(dict! { "ZoomPreferredScale": 1.0, "VoiceOverTouchEnabledByiTunes": 0 });
    let before = m.access.lock().unwrap().clone();
    let out = std::thread::scope(|s| {
        let h = s.spawn(|| go_on(&m, &d, Switch::Zoom, Do::Hold, 30_000));
        while stands(&m, 1) != Some(true) {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(d.0.join("zoom-was.txt").exists() && !note(&d));
        std::fs::write(d.0.join("zoom-end"), "").unwrap();
        let (r, out) = h.join().unwrap();
        r.unwrap();
        out
    });
    assert_eq!(*m.access.lock().unwrap(), before);
    assert_eq!(written_to(&m, Switch::Zoom), ["false", "true", "false"]);
    assert!(written(&m).is_empty(), "the other switch");
    assert!(!d.0.join("zoom-end").exists() && !d.0.join("zoom-was.txt").exists());
    assert!(out.contains("ZoomPreferredScale") && !out.contains("VoiceOver"), "only what belongs to Zoom: {out}");
}

#[test]
fn a_zoom_that_would_enlarge_is_never_turned_on() {
    for v in [Value::Real(2.0), Value::Integer(3.into())] {
        let (m, d) = zoom([("ZoomLevel".to_string(), v)].into_iter().collect());
        for what in [Do::Trial, Do::Hold, Do::On] {
            let (r, _) = go_on(&m, &d, Switch::Zoom, what, 0);
            assert!(r.unwrap_err().contains("enlarge"));
        }
        assert!(!written_to(&m, Switch::Zoom).contains(&"true".into()));
        assert_eq!((stands(&m, 1), d.0.join("zoom-was.txt").exists()), (Some(false), false));
    }
    // unknown is no obstacle, and is said
    let (m, d) = zoom(Dictionary::new());
    let (r, out) = go_on(&m, &d, Switch::Zoom, Do::Trial, 1);
    r.unwrap();
    assert!(out.contains("nothing else about Zoom") && stands(&m, 1) == Some(false));
}

#[test]
fn a_zoom_that_the_user_has_on_is_left_alone() {
    let (m, d) = zoom(dict! { "ZoomLevel": 2.0 });
    m.access.lock().unwrap().insert(KEYS[1].1.into(), true.into());
    for what in [Do::State, Do::Trial, Do::Hold, Do::On, Do::Back] {
        go_on(&m, &d, Switch::Zoom, what, 0).0.unwrap();
    }
    assert!(written_to(&m, Switch::Zoom).is_empty() && stands(&m, 1) == Some(true));
}

#[test]
fn zoom_goes_back_on_drop_and_after_a_cable_that_came_out() {
    let (m, d) = zoom(Dictionary::new());
    let on = || while stands(&m, 1) != Some(true) { std::thread::sleep(Duration::from_millis(2)) };
    std::thread::scope(|s| {
        let h = s.spawn(|| go_on(&m, &d, Switch::Zoom, Do::Hold, 30_000));
        on();
        std::fs::write(d.0.join("DROP"), "").unwrap();
        assert!(h.join().unwrap().0.is_err());
    });
    assert_eq!((stands(&m, 1), d.0.join("zoom-was.txt").exists()), (Some(false), false));
    std::fs::remove_file(d.0.join("DROP")).unwrap();
    std::thread::scope(|s| {
        let h = s.spawn(|| go_on(&m, &d, Switch::Zoom, Do::Hold, 300));
        on();
        m.unplug();
        let e = h.join().unwrap().0.unwrap_err();
        assert!(e.contains("NOT PUT BACK") && e.contains("Accessibility > Zoom") && !e.contains("AssistiveTouch"), "{e}");
    });
    m.attached.store(true, SeqCst);
    let (r, out) = go_on(&m, &d, Switch::Zoom, Do::Back, 0);
    r.unwrap();
    assert!(out.contains("BACK: Zoom is off") && out.contains("STATE: off") && stands(&m, 1) == Some(false), "{out}");
}
