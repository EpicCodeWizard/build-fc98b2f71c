//! `phone::Inspect` against the simulated phone.

mod mock;

use std::path::PathBuf;
use std::sync::atomic::Ordering::SeqCst;
use std::sync::Arc;
use std::time::{Duration, Instant};

use mock::{dict, UDID};
use phone::*;
use plist::{Dictionary, Value};
use proto::Code;

struct Dir(PathBuf);
impl Dir {
    fn new() -> Dir {
        let d = std::env::temp_dir().join(format!("iphone-mcp-inspect-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&d).unwrap();
        Dir(d)
    }
    fn names(&self) -> Vec<String> {
        let mut v: Vec<_> = std::fs::read_dir(&self.0).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        v.sort();
        v
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn never() -> bool {
    false
}

fn until(what: &str, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !f() {
        assert!(Instant::now() < end, "{what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn app(s: &str) -> FrontApp {
    FrontApp::App(s.into())
}

fn asked(m: &Arc<mock::Phone>, what: &str) -> Vec<String> {
    m.asked.lock().unwrap().iter().filter(|a| a.starts_with(what)).cloned().collect()
}

const FAR: Duration = Duration::from_secs(10);

#[test]
fn the_front_app_is_known_from_the_next_change_on() {
    let m = mock::phone();
    let p = m.mux().phone(UDID);
    let f = p.front().unwrap();
    // it is not known what was in front before, and that is no "nobody"
    assert_eq!((f.now(), f.sure()), (FrontApp::Unknown, FrontApp::Unknown));
    let mark = f.mark();
    m.front("<SBApplication: 0x1; com.apple.mobilecal>");
    assert_eq!(f.wait(mark, FAR, &|a| *a == app("com.apple.mobilecal"), &never), Some(app("com.apple.mobilecal")));
    assert_eq!(f.sure(), app("com.apple.mobilecal"));
    // one that was over before anybody asked still counts
    m.front("(null)");
    m.front("<SBApplication: 0x2; com.x.probe>");
    assert_eq!(f.wait(mark, FAR, &|a| *a == app("com.x.probe"), &never), Some(app("com.x.probe")));
    assert_eq!(f.wait(mark, FAR, &|a| *a == FrontApp::Nobody, &never), Some(FrontApp::Nobody));
    assert_eq!(f.wait(f.mark(), Duration::from_millis(200), &|_| true, &never), None);
    assert_eq!(f.wait(f.mark(), FAR, &|_| true, &|| true), None);
    // a line that can't be read
    let mark = f.mark();
    m.front("<private>");
    assert_eq!(f.wait(mark, FAR, &|_| true, &never), Some(FrontApp::Unknown));
    // only SpringBoard's lines were asked for, and nothing that makes the phone write more
    assert_eq!(asked(&m, "StartActivity"), ["StartActivity 58 4 28"]);
}

#[test]
fn a_repeated_line_proves_nothing_new() {
    let m = mock::phone();
    let p = m.mux().phone(UDID);
    let f = p.front().unwrap();
    let first = f.mark();
    m.front("(null)");
    assert!(f.wait(first, FAR, &|a| *a == FrontApp::Nobody, &never).is_some());
    // seen on iOS 26.4.2: the same line again, 26 ms later
    let mark = f.mark();
    m.front("(null)");
    until("the second line", || p.front_counts().unwrap().repeats == 1);
    assert_eq!((f.mark(), f.wait(mark, Duration::ZERO, &|_| true, &never)), (mark, None));
    // back in the same state after another one is a change
    m.front("<SBApplication: 0x1; com.x.probe>");
    m.front("(null)");
    until("both", || f.mark() == mark + 2);
    assert_eq!(f.now(), FrontApp::Nobody);
}

#[test]
fn the_clocks_are_compared() {
    let m = mock::phone();
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64();
    let (ahead, off) = m.mux().phone(UDID).clock_ahead().unwrap();
    let want = ((1_700_000_000.5 - t) * 1000.0) as i64;
    assert!((ahead - want).abs() < 20_000 && (0..20_000).contains(&off), "{ahead} {want} {off}");
}

#[test]
fn all_share_one_stream_that_ends_with_the_last() {
    let m = mock::phone();
    let p = m.mux().phone(UDID);
    let v: Vec<_> = std::thread::scope(|s| (0..4).map(|_| s.spawn(|| p.front().unwrap())).collect::<Vec<_>>().into_iter().map(|t| t.join().unwrap()).collect());
    assert_eq!(asked(&m, "StartActivity").len(), 1);
    drop(v);
    until("the stream ends", || m.streams() == 0);
    p.front().unwrap();
    assert_eq!(asked(&m, "StartActivity").len(), 2);
}

#[test]
fn a_break_makes_the_front_app_unknown() {
    let m = mock::phone();
    let p = m.mux().phone(UDID);
    let f = p.front().unwrap();
    for (i, how) in ["dropped", "garbage", "too long"].into_iter().enumerate() {
        let mark = f.mark();
        m.front("<SBApplication: 0x1; com.x.probe>");
        assert_eq!(f.wait(mark, FAR, &|a| *a != FrontApp::Unknown, &never), Some(app("com.x.probe")), "{how}");
        let mark = f.mark();
        match how {
            "dropped" => m.drop_all(),
            "garbage" => m.log_bytes(b"\x07nonsense"),
            _ => m.log_bytes(b"\x02\xff\xff\xff\xff"),
        }
        assert_eq!(f.wait(mark, FAR, &|_| true, &never), Some(FrontApp::Unknown), "{how}");
        assert_eq!(f.now(), FrontApp::Unknown);
        // and it finds back by itself
        until("a new stream", || m.streams() == 1 && asked(&m, "StartActivity").len() == i + 2);
        std::thread::sleep(Duration::from_millis(300));
    }
    // a record that is cut inside is only that record
    let mark = f.mark();
    m.log_bytes(b"\x02\x05\0\0\0abcde");
    m.front("<SBApplication: 0x1; com.x.probe>");
    assert_eq!(f.wait(mark, FAR, &|_| true, &never), Some(app("com.x.probe")));
}

#[test]
fn a_springboard_that_started_again_proves_nothing() {
    let m = mock::phone();
    let p = m.mux().phone(UDID);
    let f = p.front().unwrap();
    let mark = f.mark();
    m.front("<SBApplication: 0x1; com.x.probe>");
    assert!(f.wait(mark, FAR, &|_| true, &never).is_some());
    m.processes.lock().unwrap()[1].0 = 90;
    // the old stream says nothing about it
    assert_eq!((f.now(), f.sure()), (app("com.x.probe"), FrontApp::Unknown));
    // and is given up for a new one
    until("a stream of the new one", || asked(&m, "StartActivity").iter().any(|a| a.starts_with("StartActivity 90 ")));
    assert_eq!(f.now(), FrontApp::Unknown);
}

#[test]
fn a_phone_without_these_services_says_so() {
    let m = mock::phone();
    let p = m.mux().phone(UDID);
    let filter = || LogFilter { process: Some("a".into()), ..LogFilter::default() };
    let all: [(&str, &dyn Fn() -> Option<proto::Error>); 8] = [
        ("com.apple.os_trace_relay", &|| p.front().err()),
        ("com.apple.os_trace_relay", &|| p.running("com.x.a").err()),
        ("com.apple.os_trace_relay", &|| p.log_steps(filter()).err()),
        ("com.apple.mobile.diagnostics_relay", &|| p.battery_health().err()),
        ("com.apple.mobile.installation_proxy", &|| p.app_sizes(FAR).err()),
        ("com.apple.mobile.installation_proxy", &|| p.running_apps().err()),
        ("com.apple.afc", &|| p.list(&FileAsk { path: "/DCIM".into(), ..FileAsk::default() }).err()),
        ("com.apple.crashreportcopymobile", &|| p.crash_short(&CrashAsk { app: "a".into(), ..CrashAsk::default() }, &never).err()),
    ];
    for (service, call) in all {
        *m.absent.lock().unwrap() = vec![service];
        let e = call().unwrap_or_else(|| panic!("{service} answered"));
        assert!(e.code == Code::DeviceError && !e.retryable && e.detail.starts_with("This iPhone does not offer "), "{service}: {e:?}");
        m.absent.lock().unwrap().clear();
        // offered, but it hangs up at once
        *m.rude.lock().unwrap() = vec![service];
        let e = call().unwrap_or_else(|| panic!("{service} answered"));
        assert!(e.code == Code::DeviceError && !e.detail.is_empty(), "{service}: {e:?}");
        m.rude.lock().unwrap().clear();
    }
    // orientation is missing, and the rest is there
    *m.absent.lock().unwrap() = vec!["com.apple.springboardservices"];
    let o = p.overview().unwrap();
    assert!(o.missing == ["orientation"] && o.percent == Some(81));
}

#[test]
fn the_log_of_some_steps() {
    let m = mock::phone();
    let p = m.mux().phone(UDID);
    let of = |process: &str| LogFilter { process: Some(process.into()), hide: vec!["hunter22".into()], ..LogFilter::default() };
    assert_eq!(p.log_steps(LogFilter::default()).err().unwrap().code, Code::BadRequest);
    assert_eq!(p.log_steps(LogFilter { process: Some(" ".into()), ..LogFilter::default() }).err().unwrap().code, Code::BadRequest);

    let l = p.log_steps(of("A")).unwrap();
    // it runs, so the phone does the filtering
    assert_eq!(asked(&m, "StartActivity"), ["StartActivity 77 4 28"]);
    m.log(77, 0, "/x/a", "before");
    std::thread::sleep(Duration::from_millis(200));
    l.step(1);
    m.log(77, 0x10, "/x/a", "typed hunter22 for jo@example.com");
    m.log(58, 0, "/x/SpringBoard", "somebody else's");
    m.log(77, 2, "/x/a", "too small");
    m.log(77, 0, "/x/a", "late");
    let r = l.finish();
    let v: Vec<_> = r.lines.iter().map(|l| (l.step, &*l.process, l.level, &*l.text)).collect();
    assert_eq!(v, [(0, "a", Level::Notice, "before"), (1, "a", Level::Error, "typed [hidden] for [mail]"), (1, "a", Level::Notice, "late")]);
    assert!(r.gaps.is_empty() && r.unreadable == 0 && r.passed == 3);
}

#[test]
fn a_burst_is_counted_and_a_gap_is_told() {
    let m = mock::phone();
    let p = m.mux().phone(UDID);
    let l = p.log_steps(LogFilter { contains: Some("Marker".into()), ..LogFilter::default() }).unwrap();
    assert_eq!(asked(&m, "StartActivity"), ["StartActivity -1 4 28"]);
    l.step(1);
    for i in 0..500 {
        m.log(77, 0, "/x/a", &format!("marker {i}"));
        m.log(58, 0, "/x/b", "private words of another app");
    }
    std::thread::sleep(Duration::from_millis(500));
    l.step(4);
    m.log_bytes(b"\x02\x02\0\0\0ab");
    m.drop_all();
    until("a new stream", || asked(&m, "StartActivity").len() == 2 && m.streams() == 1);
    std::thread::sleep(Duration::from_millis(300));
    l.step(5);
    m.log(77, 0, "/x/a", "marker last");
    let r = l.finish();
    assert!(r.lines.len() == 40 && r.passed == 501, "{} {}", r.lines.len(), r.passed);
    assert_eq!(r.gaps, [4]);
    assert!(r.lines.iter().all(|l| l.text.starts_with("marker")) && r.unreadable <= 1);
}

#[test]
fn an_app_that_starts_again_is_followed() {
    let m = mock::phone();
    let p = m.mux().phone(UDID);
    let l = p.log_steps(LogFilter { process: Some("a".into()), ..LogFilter::default() }).unwrap();
    m.processes.lock().unwrap()[2].0 = 99;
    until("its new process", || asked(&m, "StartActivity").contains(&"StartActivity 99 4 28".to_string()) && m.streams() == 1);
    m.log(99, 0, "/x/a", "hello again");
    let r = l.finish();
    assert_eq!((r.lines.len(), r.gaps), (1, vec![0]));
    // one that doesn't run yet: its first lines count too, so the PC filters
    m.processes.lock().unwrap().pop();
    let l = p.log_steps(LogFilter { process: Some("a".into()), ..LogFilter::default() }).unwrap();
    m.log(100, 0, "/x/a", "first words");
    m.log(58, 0, "/x/b", "others");
    assert_eq!(l.finish().lines.len(), 1);
}

#[test]
fn running_apps_and_sizes() {
    let m = mock::phone();
    let p = m.mux().phone(UDID);
    assert_eq!(p.running("com.x.a").unwrap(), Running::Yes(vec![77]));
    assert_eq!(p.running("com.x.b").unwrap(), Running::No);
    assert_eq!(p.running("com.x.none").unwrap_err().code, Code::BadRequest);
    assert_eq!(p.running_apps().unwrap().iter().map(|r| &*r.bundle_id).collect::<Vec<_>>(), ["com.x.a"]);

    let s = p.app_sizes(FAR).unwrap();
    assert_eq!(s.not_asked, 0);
    assert_eq!(s.apps.iter().map(|a| (&*a.bundle_id, a.app_bytes)).collect::<Vec<_>>(), [("com.apple.s", 115_000), ("com.x.b", 98_000), ("com.x.a", 97_000)]);
    // a full phone is slow
    m.slow.store(5000, SeqCst);
    let t = Instant::now();
    let s = p.app_sizes(Duration::from_secs(1)).unwrap();
    assert!(s.apps.is_empty() && s.not_asked == 3 && t.elapsed() < Duration::from_secs(4));
}

#[test]
fn everything_about_the_phone_and_what_is_missing() {
    let m = mock::phone();
    let p = m.mux().phone(UDID);
    let o = p.overview().unwrap();
    assert!(o.missing.is_empty(), "{:?}", o.missing);
    assert_eq!((o.model.as_deref(), o.percent, o.charging, o.plugged_in, o.full), (Some("iPhone 14 Plus"), Some(81), Some(true), Some(true), Some(false)));
    assert_eq!((o.locale.as_deref(), o.time_zone.as_deref(), o.hours_24, o.orientation), (Some("de_DE"), Some("Europe/Berlin"), Some(true), Some(3)));

    *m.without.lock().unwrap() = vec!["DeviceName", "com.apple.disk_usage", "FSTotalBytes"];
    let o = p.overview().unwrap();
    assert_eq!(o.missing, ["name", "total_bytes", "free_bytes"]);
    // one that never answers costs its share of the time, not the others
    *m.mute.lock().unwrap() = Some("com.apple.mobile.battery");
    let t = Instant::now();
    let o = p.overview().unwrap();
    assert!(o.missing.contains(&"percent") && o.ios.is_some() && o.language.is_some() && t.elapsed() < Duration::from_secs(10), "{:?} {:?}", o.missing, t.elapsed());

    *m.mute.lock().unwrap() = None;
    m.trusts.lock().unwrap().clear();
    m.drop_all();
    // a question that was on its way may still be answered in full
    until("no trust", || p.overview().is_err_and(|e| e.code == Code::NotTrusted));
}

#[test]
fn a_phone_that_leaves_in_the_middle_gives_no_half_answer() {
    for (then, code) in [(mock::Then::Distrusts, Code::NotTrusted), (mock::Then::Leaves, Code::NoPhone)] {
        let m = mock::phone();
        let p = m.mux().phone(UDID);
        *m.then.lock().unwrap() = Some(then);
        let r = p.overview();
        assert!(m.then.lock().unwrap().is_none());
        assert_eq!(r.map(|o| o.missing).unwrap_err().code, code, "{then:?}");
    }
}

#[test]
fn battery_numbers() {
    let m = mock::phone();
    let p = m.mux().phone(UDID);
    // the service answers, and has nothing
    let e = p.battery_health().unwrap_err();
    assert!(e.code == Code::DeviceError && !e.retryable);
    let data = dict! { "DesignCapacity": 3329, "AppleRawMaxCapacity": 3150 };
    *m.battery.lock().unwrap() = Some(dict! { "CycleCount": 312, "Voltage": 4100, "Temperature": 2700, "FullChargeCapacity": 100, "Serial": "SECRET", "BatteryData": Value::Dictionary(data) });
    let h = p.battery_health().unwrap();
    assert_eq!(h, BatteryHealth { cycles: Some(312), design_mah: Some(3329), full_mah: Some(3150), celsius: Some(27.0), millivolts: Some(4100) });
}

/// `n` pictures over two folders, made one second apart.
fn pictures(m: &mock::Phone, n: i64) {
    m.files.lock().unwrap().retain(|k, _| !k.starts_with("/DCIM"));
    for d in ["/DCIM", "/DCIM/100APPLE", "/DCIM/101APPLE", "/DCIM/.MISC"] {
        m.files.lock().unwrap().insert(d.into(), None);
    }
    for i in 0..n {
        let dir = if i < n / 2 { "100APPLE" } else { "101APPLE" };
        m.file(&format!("/DCIM/{dir}/IMG_{i:04}.HEIC"), 1_700_000_000 + i, &[i as u8; 10]);
    }
    m.file("/DCIM/101APPLE/IMG_0001.MOV", 1_700_000_001, b"film");
}

#[test]
fn photos_are_counted_first_and_copied_only_with_a_yes() {
    let m = mock::phone();
    pictures(&m, 60);
    let p = m.mux().phone(UDID);
    let d = Dir::new();
    let ask = |newest| FileAsk { path: "/DCIM".into(), newest, ..FileAsk::default() };
    let l = p.list(&ask(None)).unwrap();
    assert!(l.counts_only && l.items.is_empty() && l.files == 61, "{l:?}");
    assert_eq!((&*l.kinds[0].ext, l.kinds[0].count, l.kinds[0].bytes), ("HEIC", 60, 600));
    let l = p.list(&ask(Some(2))).unwrap();
    assert_eq!(l.items.iter().map(|i| &*i.name).collect::<Vec<_>>(), ["101APPLE/IMG_0059.HEIC", "101APPLE/IMG_0058.HEIC"]);

    let e = p.pull_some(&ask(Some(3)), &d.0, &PullHow::default(), &never).unwrap_err();
    assert!(e.code == Code::NotPermitted && e.detail.contains("3 files") && e.detail.contains("2023-11-14"), "{e:?}");
    assert!(d.names().is_empty());
    let yes = PullHow { confirm: true, ..PullHow::default() };
    // all of them has to be said in some way
    assert_eq!(p.pull_some(&ask(None), &d.0, &yes, &never).unwrap_err().code, Code::BadRequest);
    let to = d.0.join("new folder");
    let r = p.pull_some(&ask(Some(3)), &to, &yes, &never).unwrap();
    assert_eq!((r.saved.len(), r.bytes, r.failed.len(), r.ended.is_none()), (3, 30, 0, true));
    assert_eq!(std::fs::read(to.join("IMG_0059.HEIC")).unwrap(), [59; 10]);
    // again: nothing is copied twice, and a file that is another one is left alone
    std::fs::write(to.join("IMG_0056.HEIC"), "mine").unwrap();
    let r = p.pull_some(&ask(Some(4)), &to, &yes, &never).unwrap();
    assert_eq!((r.saved.len(), r.same.len(), r.failed.len()), (0, 3, 1));
    assert_eq!(std::fs::read(to.join("IMG_0056.HEIC")).unwrap(), b"mine");
    assert_eq!(p.pull_some(&ask(Some(3)), &to, &PullHow { max_bytes: Some(5), ..yes }, &never).unwrap_err().code, Code::BadRequest);
}

#[test]
fn a_cut_copy_is_an_error_everywhere() {
    let m = mock::phone();
    let p = m.mux().phone(UDID);
    let d = Dir::new();
    *m.short.lock().unwrap() = Some(("/DCIM/a.jpg", 5));
    let e = p.pull(None, "/DCIM/a.jpg", &d.0).unwrap_err();
    assert!(e.code == Code::DeviceError && e.detail.contains("3145728 of the file's 3145733 bytes"), "{e:?}");
    *m.short.lock().unwrap() = Some(("/x.ips", 1));
    assert_eq!(p.crash_pull("x.ips", &d.0).unwrap_err().code, Code::DeviceError);
    *m.short.lock().unwrap() = None;
    *m.grows.lock().unwrap() = Some("/DCIM/a.jpg");
    assert!(p.pull(None, "/DCIM/a.jpg", &d.0).unwrap_err().detail.contains("changed on the iPhone"));
    *m.grows.lock().unwrap() = None;
    assert!(d.names().is_empty(), "{:?}", d.names());
    assert_eq!(p.crash_pull("x.ips", &d.0).unwrap(), 5);
    assert_eq!(d.names(), ["x.ips"]);
}

#[test]
fn one_bad_file_does_not_stop_the_others() {
    let m = mock::phone();
    for i in 0..5 {
        m.file(&format!("/Books/{i}.txt"), 1_700_000_000, &[i; 100]);
    }
    m.files.lock().unwrap().insert("/Books".into(), None);
    *m.short.lock().unwrap() = Some(("/Books/1.txt", 1));
    let p = m.mux().phone(UDID);
    let d = Dir::new();
    let ask = FileAsk { path: "/Books".into(), matching: Some("*.TXT".into()), ..FileAsk::default() };
    // and everything drops once in the middle
    m.blocks.store(7, SeqCst);
    let r = p.pull_some(&ask, &d.0, &PullHow::default(), &never).unwrap();
    assert_eq!(r.failed.iter().map(|f| &*f.0).collect::<Vec<_>>(), ["1.txt"]);
    assert_eq!((r.saved.len(), r.not_done.len()), (4, 0));
    assert_eq!(d.names(), ["0.txt", "2.txt", "3.txt", "4.txt"]);
    assert!(m.blocks.load(SeqCst) < 0);
    // stopped half way
    let to = d.0.join("two");
    let r = p.pull_some(&ask, &to, &PullHow::default(), &|| std::fs::read_dir(&to).is_ok_and(|d| d.count() >= 1)).unwrap();
    assert!(r.saved.len() == 1 && r.not_done.len() == 4 && r.ended.unwrap().code == Code::Cancelled);
    let ask = FileAsk { path: "/Books".into(), names: vec!["9.txt".into()], ..FileAsk::default() };
    assert_eq!(p.pull_some(&ask, &d.0, &PullHow::default(), &never).unwrap_err().code, Code::BadRequest);
}

#[test]
fn a_big_folder() {
    let m = mock::phone();
    pictures(&m, 10_000);
    let l = m.mux().phone(UDID).list(&FileAsk { path: "/DCIM".into(), newest: Some(1000), limit: Some(1000), ..FileAsk::default() }).unwrap();
    assert_eq!((l.files, l.found, l.items.len()), (10_001, 1000, 200));
}

fn report(app: &str, bug: &str, at: &str) -> Vec<u8> {
    let head = format!(r#"{{"app_name":"{app}","timestamp":"{at}","app_version":"1.4","build_version":"52","bug_type":"{bug}","bundleID":"com.x.{app}"}}"#);
    let body = r#"{"procName":"a","exception":{"type":"EXC_BREAKPOINT","signal":"SIGTRAP"},"faultingThread":0,"threads":[{"frames":[{"imageIndex":0,"imageOffset":16}]}],"usedImages":[{"name":"a","path":"/X/a.app/a","uuid":"u"}]}"#;
    format!("{head}\n{body}").into_bytes()
}

#[test]
fn a_crash_in_short_is_of_the_right_app_and_time() {
    let m = mock::phone();
    let p = m.mux().phone(UDID);
    let ask = |app: &str| CrashAsk { app: app.into(), ..CrashAsk::default() };
    assert_eq!(p.crash_short(&ask(""), &never).unwrap_err().code, Code::BadRequest);
    // files whose names say nothing useful
    m.file("/one.ips", 1_798_400_500, &report("other", "309", "2026-12-27 19:41:00.00 +0100"));
    m.file("/two.ips", 1_798_400_400, &report("a", "309", "2026-12-27 19:40:00.00 +0100"));
    m.file("/Retired/a-old.ips", 1_798_300_000, &report("a", "309", "2026-12-26 10:00:00.00 +0100"));
    m.file("/a-junk.ips", 1_798_400_600, b"no json");
    let v = p.crash_short(&ask("com.x.a"), &never).unwrap();
    assert_eq!(v.len(), 1);
    assert_eq!((&*v[0].file, &*v[0].exception, &v[0].frames[..]), ("two.ips", "EXC_BREAKPOINT SIGTRAP", &["a+0x10".to_string()][..]));
    let v = p.crash_short(&CrashAsk { newest: Some(5), ..ask("A") }, &never).unwrap();
    assert_eq!(v.iter().map(|c| &*c.file).collect::<Vec<_>>(), ["two.ips", "Retired/a-old.ips"]);
    // only since then, waiting for one that is still being written
    let since = 1_798_397_000;
    let t = Instant::now();
    assert!(p.crash_short(&CrashAsk { since: Some(since), ..ask("a") }, &never).unwrap().is_empty() && t.elapsed() < Duration::from_secs(1));
    std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_millis(700));
            m.file("/a-new.ips", 1_798_401_000, &report("a", "309", "2026-12-27 19:50:00.00 +0100"));
        });
        let v = p.crash_short(&CrashAsk { since: Some(since), wait: FAR, ..ask("a") }, &never).unwrap();
        assert_eq!(&*v[0].file, "a-new.ips");
    });
}

#[test]
fn one_app_is_asked_for_alone() {
    let m = mock::phone();
    let p = m.mux().phone(UDID);
    let a = p.one_app("com.x.a").unwrap().unwrap();
    assert_eq!((&*a.info.bundle_id, &*a.info.version, a.app_bytes, a.data_bytes), ("com.x.a", "1.2", Some(97_000), Some(7)));
    // not there, and hidden by iOS
    assert!(p.one_app("com.x.none").unwrap().is_none() && p.one_app("com.apple.h").unwrap().is_none());
    assert_eq!(p.one_app("a name").unwrap_err().code, Code::BadRequest);
    p.uninstall("com.x.a").unwrap();
    assert_eq!(p.uninstall("com.x.none").unwrap_err().code, Code::BadRequest);
    assert!(asked(&m, "Browse").is_empty());
    assert_eq!(asked(&m, "Lookup com.x.").len(), 4);
}

/// Seen on iOS 26.4.2: nothing about storage from lockdown.
#[test]
fn storage_has_a_second_source() {
    let m = mock::phone();
    let p = m.mux().phone(UDID);
    let both = |p: &device::Phone| {
        let (o, s) = (p.overview().unwrap(), p.storage().ok());
        assert_eq!(o.total_bytes.zip(o.free_bytes), s.map(|s| (s.total, s.free)));
        s.map(|s| (s.total, s.free))
    };
    assert_eq!(both(&p), Some((128_000_000_000, 5_000_000_000)));
    // iOS 26.4.2 calls far more available than is free at the moment: neither is taken for the other
    assert_eq!(p.overview().unwrap().available_bytes, Some(100_030_000_000));
    *m.without.lock().unwrap() = vec!["com.apple.disk_usage"];
    assert_eq!(both(&p), Some((127_000_000_000, 4_000_000_000)));
    assert_eq!(p.overview().unwrap().available_bytes, None);
    assert!(p.overview().unwrap().missing.is_empty());
    *m.without.lock().unwrap() = vec!["com.apple.disk_usage", "FSTotalBytes"];
    assert_eq!(both(&p), None);
}

#[test]
fn raw_numbers_are_only_numbers_about_the_matter() {
    let m = mock::phone();
    let p = m.mux().phone(UDID);
    let adapter = dict! { "Watts": 2, "SerialString": "SECRET", "FamilyCode": 7, "AdapterID": 99 };
    *m.battery.lock().unwrap() = Some(dict! { "IsCharging": false, "ExternalConnected": true, "InstantAmperage": u64::MAX - 119, "Serial": "SECRET", "AdapterDetails": Value::Dictionary(adapter), "ChargerData": Value::Dictionary(dict! { "NotChargingReason": 128 }) });
    let v = p.raw_numbers(device::About::Power).unwrap();
    let of = |k: &str| v.iter().find(|n| n.0 == k).map(|n| n.1);
    assert_eq!((of("IsCharging"), of("ExternalConnected"), of("InstantAmperage"), of("Watts"), of("NotChargingReason")), (Some(0), Some(1), Some(-120), Some(2), Some(128)));
    assert_eq!((of("other"), v.len()), (Some(4), 7), "{v:?}");
    let v = p.raw_numbers(device::About::Storage).unwrap();
    assert!(v.contains(&("TotalDiskCapacity".into(), 128_000_000_000)));
}

#[test]
fn a_wrong_id_is_answered_with_how_to_find_the_right_one() {
    let m = mock::phone();
    let p = m.mux().phone(UDID);
    for e in [p.ls(Some("com.x.none"), "").map(drop).unwrap_err(), p.uninstall("com.x.none").unwrap_err(), p.running("com.x.none").unwrap_err()] {
        assert!(e.code == Code::BadRequest && e.detail.contains("exactly this bundle ID") && e.detail.contains("`query`"), "{e:?}");
    }
}

/// An iPhone 14 Plus took 11 s to work it out, and answered at once afterwards.
#[test]
fn a_phone_that_thinks_long_about_its_storage() {
    let m = mock::phone();
    let p = m.mux().phone(UDID);
    m.slow_disk.store(11_000, SeqCst);
    let t = Instant::now();
    let o = p.overview().unwrap();
    assert_eq!((o.total_bytes, o.free_bytes, o.percent), (Some(127_000_000_000), Some(4_000_000_000), Some(81)));
    assert!(o.missing.is_empty() && t.elapsed() < Duration::from_secs(9), "{:?} {:?}", o.missing, t.elapsed());
    // the session that was left in the middle of an answer isn't used for the next question
    m.slow_disk.store(0, SeqCst);
    assert_eq!(p.overview().unwrap().total_bytes, Some(128_000_000_000));
}
