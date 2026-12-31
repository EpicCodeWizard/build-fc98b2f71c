//! A locked phone, or one whose display is off: nothing is sent, and nothing of its screen gets out, whoever asks and
//! however. The user unlocks it. It has a made-up notification on its lock screen.

mod common;

use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::*;
use pipe::{Answer, Client};
use proto::wire::Call;
use proto::*;
use serde_json::{Value, json};

const NOTE: &str = "Secret from Anna";

fn phone() -> Rig {
    let r = rig();
    r.sim.ui(|u| {
        u.passcode = Some("904172".into());
        u.lock_note = Some(NOTE.into());
    });
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    // what the opening typed
    r.sim.ui(|u| u.elsewhere.clear());
    r
}

fn lock(r: &Rig) {
    r.sim.ui(|u| u.lock());
    // the picture of it is there
    std::thread::sleep(Duration::from_millis(900));
}

/// Why nothing came of it, as a whole or at one step. Neither shows or quotes anything.
fn refused(r: &Rig, actions: Value) -> Error {
    match r.call(Call::Batch(serde_json::from_value(json!({ "actions": actions })).unwrap())) {
        Err(e) => e,
        Ok(a) => {
            assert!(a.images.is_empty() && !a.body.to_string().contains(NOTE), "{}", a.body);
            serde_json::from_value::<BatchResult>(a.body).unwrap().failed.expect("it went on").error
        }
    }
}

/// Every call that can show or quote the screen.
fn looks(frame: u64) -> Vec<(String, Call)> {
    let screen = |a: Value| (format!("screen {a}"), Call::Screen(serde_json::from_value(a).unwrap()));
    let act = |a: Value| (format!("batch {a}"), Call::Batch(serde_json::from_value(json!({ "actions": [a] })).unwrap()));
    let mut v: Vec<_> = [
        json!({}), json!({ "force": true }), json!({ "detail": "text" }), json!({ "detail": "text", "region": [0, 0, 300, 600] }), json!({ "detail": "elements" }), json!({ "detail": "elements", "overlay": true }),
        json!({ "find": NOTE }), json!({ "find": "Settings" }), json!({ "zoom": [0, 0, 200, 200] }), json!({ "diff": frame }), json!({ "save_template": [100, 100, 120, 120] }),
    ].into_iter().map(screen).collect();
    v.extend([
        json!({ "do": "screenshot" }), json!({ "do": "zoom", "region": [0, 0, 200, 200] }), json!({ "do": "assert", "text": NOTE }), json!({ "do": "assert", "not_text": NOTE }),
        json!({ "do": "wait_for", "text": NOTE, "timeout_ms": 300 }), json!({ "do": "wait", "ms": 20 }), json!({ "do": "wait", "ms": 20, "only_if": { "text": NOTE } }), json!({ "do": "tap", "text": NOTE, "timeout_ms": 300 }),
        json!({ "do": "key", "keys": "a" }), json!({ "do": "home" }), json!({ "do": "open_app", "name": "Notes" }), json!({ "do": "type", "text": "471147" }),
    ].into_iter().map(act));
    v.push(("batch with changes".into(), batch(json!([{ "do": "wait", "ms": 20 }]), "changes")));
    v.push(("diagnose".into(), Call::Diagnose { phone: None }));
    v.push(("phones".into(), Call::Phones(Default::default())));
    v.push(("last batch".into(), Call::Device { phone: None, cmd: DeviceCmd::LastBatch }));
    v.push(("setup".into(), Call::Setup(serde_json::from_value(json!({ "action": "status" })).unwrap())));
    v
}

fn words(a: &Result<Answer>) -> (String, usize) {
    match a {
        Ok(a) => (a.body.to_string(), a.images.len()),
        Err(e) => (format!("{e:?}"), 0),
    }
}

#[test]
fn no_call_shows_or_quotes_a_locked_phone() {
    for asked in [Some(Some(true)), Some(None)] {
        let r = phone();
        let frame = r.screen(json!({ "force": true })).unwrap().0.frame_id;
        lock(&r);
        r.sim.ui(|u| u.says_locked = asked);
        let n = r.sim.inputs();
        for (what, c) in looks(frame) {
            // the words an agent sent itself may come back
            let own = what.contains(NOTE);
            let (text, pictures) = words(&r.call(c));
            assert_eq!(pictures, 0, "{asked:?} {what}");
            assert!(own || !text.contains(NOTE) && !text.contains("Anna"), "{asked:?} {what}: {text}");
            if what.starts_with("screen") || what.starts_with("batch") {
                let says = if asked == Some(None) { ["lock_unknown", "LockUnknown"] } else { ["phone_locked", "PhoneLocked"] };
                assert!(says.iter().any(|s| text.contains(s)), "{asked:?} {what}: {text}");
            }
        }
        assert_eq!(r.sim.inputs(), n, "{asked:?}: something was sent");
        r.sim.ui(|u| assert_eq!((u.code_tries, u.elsewhere.as_str(), u.locked()), (0, "", true)));
    }
}

/// As right after a start, a reconnect or a new trust. It happened on a real phone: "locked" was said of one that was open.
#[test]
fn an_open_phone_that_answers_late_is_waited_for() {
    let r = phone();
    let late = Duration::from_millis(1300);
    let muted = |f: &dyn Fn()| {
        let t = Instant::now();
        r.sim.ui(|u| u.mute_until = Some(t + late));
        f();
        assert!((late..Duration::from_secs(4)).contains(&t.elapsed()), "{:?}", t.elapsed());
    };
    muted(&|| assert!(r.screen(json!({ "detail": "text" })).unwrap().0.text.is_some()));
    muted(&|| {
        r.good(json!([{ "do": "tap", "text": "General" }, { "do": "assert", "text": "About" }]));
    });
    // an error is no answer either
    r.sim.ui(|u| u.fails = 1);
    r.screen(json!({ "force": true })).unwrap();
    r.sim.ui(|u| u.fails = 3);
    r.good(json!([{ "do": "assert", "text": "About" }]));
    // off USB for that long, as when capture starts
    std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_millis(300));
            r.pc.change(0, |p| p.on_usb = false);
            std::thread::sleep(late);
            r.pc.change(0, |p| p.on_usb = true);
        });
        r.good(json!([{ "do": "wait", "ms": 700 }, { "do": "assert", "text": "About" }]));
    });
}

#[test]
fn a_phone_that_stays_silent_is_not_called_locked() {
    let r = phone();
    let n = r.sim.inputs();
    r.sim.ui(|u| u.says_locked = Some(None));
    let t = Instant::now();
    let e = refused(&r, json!([{ "do": "home" }]));
    assert!((Duration::from_secs(4)..Duration::from_secs(9)).contains(&t.elapsed()), "{:?}", t.elapsed());
    assert!(e.code == Code::LockUnknown && e.retryable && e.user_action.is_none() && e.detail.contains("doesn't answer yet") && !e.detail.to_lowercase().contains("unlock"), "{e:?}");
    assert_eq!(r.sim.inputs(), n);
    // the next call doesn't wait as long again
    let t = Instant::now();
    assert_eq!(r.screen(json!({})).unwrap_err().code, Code::LockUnknown);
    assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
    r.sim.ui(|u| u.says_locked = None);
    r.screen(json!({})).unwrap();
    // its own word is never waited out
    lock(&r);
    let t = Instant::now();
    assert_eq!(r.screen(json!({})).unwrap_err().code, Code::PhoneLocked);
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
}

/// An answer must not tell by its form whether a word stands on the lock screen.
#[test]
fn asking_for_a_word_tells_nothing() {
    let r = phone();
    lock(&r);
    for a in [json!({ "do": "assert", "text": "X" }), json!({ "do": "assert", "not_text": "X" }), json!({ "do": "wait_for", "text": "X", "timeout_ms": 200 }), json!({ "do": "tap", "text": "X", "timeout_ms": 200 })] {
        let said = [NOTE, "Nowhere at all"].map(|w| {
            let a: Value = serde_json::from_str(&a.to_string().replace("\"X\"", &format!("\"{w}\""))).unwrap();
            let e = refused(&r, json!([a]));
            (e.code, e.detail.replace(w, "X"))
        });
        assert_eq!(said[0], said[1], "{a}");
    }
}

#[test]
fn locking_in_the_middle_ends_the_batch_without_a_picture() {
    let r = phone();
    for ms in [0, 150, 400, 900] {
        let done = AtomicBool::new(false);
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(ms));
                r.sim.ui(|u| u.lock());
                done.store(true, Relaxed);
            });
            let steps: Vec<Value> = (0..60).flat_map(|_| [json!({ "do": "wait", "ms": 40 }), json!({ "do": "assert", "not_text": "Nowhere" })]).chain([json!({ "do": "type", "text": "471147" })]).collect();
            let e = refused(&r, json!(steps[..].iter().take(50).collect::<Vec<_>>()));
            assert!(done.load(Relaxed));
            assert_eq!(e.code, Code::PhoneLocked, "{ms}");
        });
        r.sim.ui(|u| {
            assert_eq!((u.code_tries, u.elsewhere.as_str()), (0, ""));
            u.unlock();
        });
        std::thread::sleep(Duration::from_millis(600));
        r.good(json!([{ "do": "wait", "ms": 10 }]));
    }
}

/// The step that locks it works, and its answer has no picture.
#[test]
fn a_batch_that_locks_the_phone_shows_nothing_after_it() {
    let r = phone();
    r.call(Call::Device { phone: None, cmd: DeviceCmd::Sleep }).unwrap();
    std::thread::sleep(Duration::from_millis(900));
    assert_eq!(r.screen(json!({})).unwrap_err().code, Code::PhoneLocked);
    let r = phone();
    let (b, a) = r.batch(json!([{ "do": "system_menu", "item": "lock_screen" }]));
    if r.sim.ui(|u| u.locked()) {
        assert!(a.images.is_empty() && !a.body.to_string().contains(NOTE), "{b:?}");
    }
}

#[test]
fn after_unlocking_the_first_picture_is_a_new_one() {
    let r = phone();
    let before = r.screen(json!({ "force": true })).unwrap().0.frame_id;
    lock(&r);
    assert!(r.screen(json!({})).is_err());
    let old = phone::Eyes::latest(&r.sim).unwrap().id();
    // it says that it is open a moment before its picture changes
    r.sim.ui(|u| u.says_locked = Some(Some(false)));
    std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_millis(500));
            r.sim.ui(|u| {
                u.says_locked = None;
                u.unlock();
            });
        });
        let (v, _) = r.screen(json!({ "detail": "text" })).unwrap();
        assert!(v.frame_id > old && !v.text.as_ref().unwrap().contains(NOTE), "{v:?}");
    });
    let end = Instant::now() + Duration::from_secs(10);
    let (v, _) = loop {
        match r.screen(json!({ "detail": "text" })) {
            Ok(a) => break a,
            Err(e) => assert!(e.code == Code::PhoneLocked && Instant::now() < end, "{e:?}"),
        }
    };
    assert!(v.frame_id > old && !v.text.unwrap().contains(NOTE));
    // what it looked like while it was locked can't be compared with either
    for id in before + 1..=old {
        let d = r.screen(json!({ "diff": id }));
        assert!(d.as_ref().is_err_and(|e| e.code == Code::StaleFrame), "{id}: {:?}", d.map(|d| d.1.body));
    }
}

#[test]
fn a_recording_does_not_start_on_a_locked_phone() {
    let r = phone();
    lock(&r);
    let c = Call::Record { phone: None, cmd: RecordCmd::Start { to: r"C:\never-written.mp4".into(), audio: false, seconds: None, frames: None } };
    assert_eq!(r.call(c).unwrap_err().code, Code::PhoneLocked);
}

/// Pictures of failures and the log, which no client sees.
#[test]
fn nothing_of_the_lock_screen_is_written_down() {
    #[derive(Clone, Default)]
    struct Log(Arc<Mutex<Vec<u8>>>);
    impl Write for Log {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    fn files(d: &Path) -> Vec<(String, Vec<u8>)> {
        let all = std::fs::read_dir(d).into_iter().flatten().flatten();
        all.map(|e| (e.file_name().to_string_lossy().into_owned(), std::fs::read(e.path()).unwrap_or_default())).collect()
    }
    const DIR: &str = "IPHONE_MCP_DEBUG_DIR";
    // the variables are read once per process: this test runs again in one of its own
    let Some(dir) = std::env::var_os(DIR) else {
        let dir = std::env::temp_dir().join(format!("iphone-mcp-locked-{}", pipe::win::random_token()));
        let o = std::process::Command::new(std::env::current_exe().unwrap()).args(["nothing_of_the_lock_screen_is_written_down", "--exact", "--nocapture"]).env(DIR, &dir).env("IPHONE_MCP_DEBUG_PICTURES", "1").output().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        return;
    };
    let dir = Path::new(&dir);
    let log = Log::default();
    let out = log.clone();
    tracing_subscriber::fmt().with_max_level(tracing::Level::TRACE).with_ansi(false).with_writer(move || out.clone()).init();
    let r = phone();
    // it does write while the phone is open
    r.batch(json!([{ "do": "tap", "text": "Nowhere", "timeout_ms": 200 }]));
    let open = files(dir);
    assert!(open.iter().any(|f| f.0.ends_with(".jpg")) && open.iter().any(|f| f.0.ends_with(".json")), "{:?}", open.iter().map(|f| &f.0).collect::<Vec<_>>());
    lock(&r);
    for (_, c) in looks(1) {
        let _ = r.call(c);
    }
    let now = files(dir);
    let new: Vec<_> = now.iter().filter(|f| f.0 != "numbers.jsonl" && !open.iter().any(|o| o.0 == f.0)).map(|f| &f.0).collect();
    assert!(new.is_empty(), "{new:?}");
    let has = |b: &[u8]| b.windows(4).any(|w| w == b"Anna");
    let log = log.0.lock().unwrap();
    assert!(!now.iter().any(|f| has(&f.1)) && !has(&log));
}

/// Somebody else asks all the while the phone locks and unlocks.
#[test]
fn an_onlooker_never_gets_one_either() {
    let r = phone();
    let over = AtomicBool::new(false);
    std::thread::scope(|s| {
        let h = s.spawn(|| {
            let me: Client = client(2, "onlooker");
            let (mut asked, mut leaks) = (0, 0);
            while !over.load(Relaxed) {
                for a in [json!({ "detail": "text" }), json!({ "force": true })] {
                    let before = r.sim.ui(|u| u.locked());
                    let a = r.call_as(&me, Call::Screen(serde_json::from_value(a).unwrap()), &|| false);
                    let after = r.sim.ui(|u| u.locked());
                    let (text, pictures) = words(&a);
                    asked += 1;
                    leaks += (text.contains(NOTE) || before && after && pictures > 0) as u32;
                }
            }
            (asked, leaks)
        });
        for _ in 0..12 {
            r.sim.ui(|u| u.lock());
            std::thread::sleep(Duration::from_millis(700));
            r.sim.ui(|u| u.unlock());
            std::thread::sleep(Duration::from_millis(700));
        }
        over.store(true, Relaxed);
        let (asked, leaks) = h.join().unwrap();
        assert!(asked > 20 && leaks == 0, "{leaks} of {asked}");
    });
}

#[test]
fn what_was_read_before_a_lock_does_not_go_out_after_it() {
    let r = phone();
    std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_millis(2500));
            r.sim.ui(|u| u.lock());
        });
        let (b, a) = r.batch(json!([{ "do": "read", "text": "General" }, { "do": "wait", "ms": 6000 }]));
        // a wait needs nothing of the phone, so it isn't what fails. That it was read is certain, as it is the first step
        assert!(b.completed >= 1 && r.sim.ui(|u| u.locked()), "{b:?}");
        assert!(b.reads.is_empty() && a.images.is_empty() && !a.body.to_string().contains("General"), "{b:?}");
    });
}

/// The app in front afterwards says nothing about the picture from before the step.
#[test]
fn a_picture_from_before_is_written_down_only_of_our_own_pages() {
    const DIR: &str = "IPHONE_MCP_DEBUG_DIR";
    let Some(dir) = std::env::var_os(DIR) else {
        let dir = std::env::temp_dir().join(format!("iphone-mcp-before-{}", pipe::win::random_token()));
        let o = std::process::Command::new(std::env::current_exe().unwrap()).args(["a_picture_from_before_is_written_down_only_of_our_own_pages", "--exact", "--nocapture"]).env(DIR, &dir).env("IPHONE_MCP_DEBUG_PICTURES", "1").output().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        return;
    };
    let pictures = || {
        let mut v: Vec<String> = std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with(".jpg")).collect();
        v.sort();
        v
    };
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Notes" }]));
    let (b, _) = r.batch(json!([{ "do": "open_app", "name": "Settings", "expect": { "text": "Nowhere" }, "timeout_ms": 300 }]));
    assert!(!b.ok, "{b:?}");
    let first = pictures();
    assert!(first.len() == 1 && first[0].contains("after"), "{first:?}");
    // from one of ours both are there
    r.batch(json!([{ "do": "tap", "text": "Nowhere", "timeout_ms": 200 }]));
    assert_eq!(pictures().len(), 3, "{:?}", pictures());
}

#[test]
fn the_log_of_a_batch_stays_here_after_a_lock() {
    let r = phone();
    std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_millis(1500));
            r.sim.ui(|u| u.lock());
        });
        let a = r.call(Call::Batch(serde_json::from_value(json!({ "actions": [{ "do": "wait", "ms": 4000 }], "log": { "process": "Buddy" } })).unwrap())).unwrap();
        let b: BatchResult = serde_json::from_value(a.body).unwrap();
        assert!(b.log.is_empty() && a.images.is_empty(), "{b:?}");
    });
}
