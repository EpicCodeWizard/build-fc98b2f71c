//! Reads from the attached iPhone. Prints counts and states only. With csmuxd running and the PC
//! trusted: `cargo test -p device --test real -- --ignored --nocapture --test-threads 1`

use std::time::{Duration, Instant};

use device::{Mux, Phone};
use phone::Device;

fn attached() -> Phone {
    let m = Mux::default();
    let v = m.phones().expect("csmuxd runs");
    println!("phones: {}", v.len());
    m.phone(&v.first().expect("a phone").udid)
}

fn timed<T>(what: &str, f: impl FnOnce() -> proto::Result<T>) -> T {
    let t = Instant::now();
    let r = f().unwrap_or_else(|e| panic!("{what}: {:?}: {}", e.code, e.detail));
    println!("{what}: {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
    r
}

#[test]
#[ignore = "needs the phone, csmuxd and trust: see the top of this file"]
fn facts() {
    let p = attached();
    println!("trusted: {}", timed("trusted", || p.trusted()));
    for _ in 0..2 {
        let f = timed("facts", || p.facts());
        println!(
            "model known {}, iOS {}, name set {}, bluetooth address {}, language {}, locked {:?}, time {}",
            f.model.starts_with("iPhone "),
            f.ios,
            !f.name.is_empty(),
            f.bluetooth_address.is_some(),
            f.language.is_some(),
            f.locked,
            f.time.is_some()
        );
    }
}

#[test]
#[ignore = "needs the phone, csmuxd and trust: see the top of this file"]
fn battery_storage_orientation() {
    let p = attached();
    let b = timed("battery", || p.battery());
    println!("percent {}, charging {}", b.percent, b.charging);
    let s = timed("storage", || p.storage());
    assert!(s.free > 0 && s.free < s.total);
    println!("total {} GB, free {} GB", s.total / 1_000_000_000, s.free / 1_000_000_000);
    println!("quarter turns: {}", timed("orientation", || p.orientation()));
    // it is asked before every touch: the first opens the connection, the others use it
    (0..20).for_each(|_| drop(timed("orientation again", || p.orientation())));
}

#[test]
#[ignore = "needs the phone, csmuxd and trust: see the top of this file"]
fn app_count() {
    let p = attached();
    println!("user apps: {}", timed("apps", || p.apps(false)).len());
    println!("with system apps: {}", timed("apps", || p.apps(true)).len());
    let h = timed("home screen", || p.home_screen());
    println!("dock {}, pages {}, icons {}", h.dock.len(), h.pages.len(), h.pages.iter().map(Vec::len).sum::<usize>());
}

#[test]
#[ignore = "needs the phone, csmuxd and trust: see the top of this file"]
fn syslog_count() {
    let p = attached();
    for process in [None, Some("SpringBoard")] {
        let (mut n, t) = (0, Instant::now());
        p.syslog(process, None, &mut |_| n += 1, &|| t.elapsed() > Duration::from_secs(2)).unwrap_or_else(|e| panic!("{}", e.detail));
        println!("lines in 2 s, filter {}: {n}", process.is_some());
    }
}

#[test]
#[ignore = "needs the phone, csmuxd and trust: see the top of this file"]
fn crash_count() {
    println!("crash reports: {}", timed("crashes", || attached().crashes()).len());
}
