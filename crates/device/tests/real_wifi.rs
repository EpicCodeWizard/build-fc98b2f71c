//! Reads from a real iPhone over Wi-Fi, and looks for it on the network. Prints counts and
//! states only. After the user chose wireless and `Phone::allow_wifi(true)` was called over the cable: unlock the iPhone, pull the cable, and
//! have it on the same Wi-Fi as this PC. `cargo test -p device --test real_wifi -- --ignored --nocapture`

use std::time::{Duration, Instant};

use device::{Mux, Over, Wifi};
use phone::Device;

fn timed<T>(what: &str, f: impl FnOnce() -> proto::Result<T>) -> T {
    let t = Instant::now();
    let r = f().unwrap_or_else(|e| panic!("{what}: {:?}: {}", e.code, e.detail));
    println!("{what}: {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
    r
}

#[test]
#[ignore = "needs the phone on Wi-Fi with the cable out: see the top of this file"]
fn wifi() {
    let w = Wifi::default();
    w.turn(true);
    let m = Mux::default().wifi(w);
    let v = m.phones().unwrap();
    let a = v.iter().find(|a| a.over == Over::Wifi).expect("a phone over Wi-Fi");
    let p = m.phone(&a.udid);
    for _ in 0..3 {
        timed("battery", || p.battery());
    }
    println!("user apps: {}", timed("apps", || p.apps(false)).len());
    println!("folders and files in DCIM: {}", timed("ls", || p.ls(None, "/DCIM")).len());
    let (mut n, t) = (0, Instant::now());
    // long enough for a missing heartbeat to show
    p.syslog(None, None, &mut |_| n += 1, &|| t.elapsed() > Duration::from_secs(40)).unwrap_or_else(|e| panic!("{}", e.detail));
    println!("lines in 40 s: {n}");
    let e = p.packets(&std::env::temp_dir().join("iphone-mcp-never.pcap"), &|| false).unwrap_err();
    println!("packets: {}", e.detail);
}
