//! Needs an iPhone on USB, on our driver and trusted, unlocked with something moving on screen:
//! `cargo test --release -p eyes --test phone -- --ignored --nocapture`

mod common;

use std::time::{Duration, Instant};

use eyes::{Camera, Config, Heat};
use phone::{Eyes, Order, Recorder, VideoState};

const SEC: Duration = Duration::from_secs(1);

#[test]
#[ignore = "needs a phone: see the top of this file"]
fn live_start_heat_record_restart_and_stop() {
    let dir = common::TempDir::new("phone");
    let c = Camera::new(Config::default());
    let t = Instant::now();
    c.wake().unwrap();
    let first = c.newer(0, 60 * SEC).unwrap_or_else(|| panic!("{:?} {:?}", c.state(), c.trouble()));
    eprintln!("first picture {}x{} after {:?}", first.planes().width, first.planes().height, t.elapsed());
    for heat in [Heat::Cold, Heat::Hot, Heat::Warm] {
        c.set_heat(heat);
        c.take_stats();
        std::thread::sleep(5 * SEC);
        let mut s = c.take_stats();
        s.publish_ms.sort_by(f32::total_cmp);
        let at = |p: usize| s.publish_ms.get(s.publish_ms.len() * p / 100).copied().unwrap_or(0.0);
        eprintln!("{heat:?}: {} shown, {} passed over, last byte to readable p50 {:.1} p95 {:.1} ms", s.published, s.skipped, at(50), at(95));
    }
    // sound needs a restart here, so this covers that too
    let r = c.record(&dir.0.join("a.mp4"), Order { audio: true, ..Order::default() }).and_then(|()| {
        std::thread::sleep(5 * SEC);
        c.record_end()
    })
    .unwrap();
    eprintln!("recorded {:.1} s, {} bytes", r.seconds, r.bytes);
    let before = c.latest().map_or(0, |f| f.id());
    c.set_max_edge(Some(1280));
    let small = c.newer(before, 60 * SEC).expect("a smaller picture");
    eprintln!("asked for 1280: got {}x{}", small.planes().width, small.planes().height);
    c.stop();
    assert_eq!(c.state(), VideoState::Stopped);
}
