//! A simulated iPhone behind the pipe of a test copy, to try the prompt without a phone:
//!
//! `cargo run -p shell --example simdesk -- try1`, and in another window `$env:IPHONE_MCP_INSTANCE = "try1"; iphone-mcp shell`

#[path = "../../observer/tests/common/mod.rs"]
mod common;

use pipe::Service;

fn main() {
    let copy = std::env::args().nth(1).unwrap_or_else(|| "try1".into());
    let rig = common::rig_with(testkit::Config::default(), observer::Config::default());
    // never older than the exe, which would replace it
    let server = pipe::Server::open(&format!("{}.{copy}", pipe::observer_pipe().unwrap()), u64::MAX, || ()).unwrap();
    server.set_service(rig.obs.clone());
    println!("ready: {copy}");
    let mut last = String::new();
    let begin = std::time::Instant::now();
    loop {
        std::thread::sleep(std::time::Duration::from_millis(2));
        let now = format!("finger {} {:?} {:?} note {:?} used by {:?}", if rig.sim.held() { "DOWN" } else { "up" }, rig.sim.ui(|u| u.place.clone()), rig.stack(), rig.sim.ui(|u| u.note.clone()), rig.obs.status().phones.iter().find_map(|p| p.controlled_by.clone()));
        if now != last {
            println!("{:>9.3} s {now}", begin.elapsed().as_secs_f64());
            last = now;
        }
    }
}
