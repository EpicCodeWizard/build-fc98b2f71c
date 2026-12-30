//! turns FOLDER [--port N]: says when the phone is turned and how the app in front lies, for the landscape test.
//! Lines are `MS lies QUARTER` (asked, on every change) and `MS turned` (the phone's own notice, which has no direction).
//! Only listens and asks. Ends on DROP or STOP in FOLDER, and after 15 minutes.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use phone::Device;

/// Of the part of iOS that keeps the pointer's space, by reports of others.
const TURNED: &str = "com.apple.backboardd.orientation";

fn say(what: std::fmt::Arguments) {
    println!("{} {what}", SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis()));
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let port = match &a[..] {
        [_] => Some(usb::csmuxd::PORT),
        [_, k, n] if k == "--port" => n.parse().ok(),
        _ => None,
    };
    let folder = PathBuf::from(a.first().map_or("", |f| f));
    let Some(port) = port.filter(|_| folder.is_dir()) else {
        eprintln!("turns FOLDER [--port N]");
        std::process::exit(2);
    };
    let end = Instant::now() + Duration::from_secs(900);
    let over = move || Instant::now() > end || ["DROP", "STOP"].iter().any(|f| folder.join(f).exists());
    if over() {
        return say(format_args!("stopped before the phone was asked anything"));
    }
    let mux = device::Mux::new(std::net::SocketAddr::from(([127, 0, 0, 1], port)), Arc::new(device::OnThisPc));
    let phone = match mux.phones().as_deref() {
        Ok([one]) => mux.phone(&one.udid),
        r => return say(format_args!("not one phone: {:?}", r.map(<[_]>::len).map_err(|e| e.code))),
    };
    std::thread::scope(|s| {
        s.spawn(|| {
            let r = phone.observe(&[TURNED], &mut |_| say(format_args!("turned")), &over);
            say(format_args!("no longer listening: {:?}", r.map_err(|e| e.code)));
        });
        let mut last = None;
        while !over() {
            let now = phone.orientation().map_err(|e| e.code);
            if last.as_ref() != Some(&now) {
                say(format_args!("lies {}", now.as_ref().map_or_else(|c| format!("? {c:?}"), |q| q.to_string())));
                last = Some(now);
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    });
}
