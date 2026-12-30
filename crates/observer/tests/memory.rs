//! What an observer keeps in memory. Measurements, run by hand and one at a time: numbers of the whole program.
//! `memory-…exe --ignored --nocapture observers`, and `MINUTES=10 RECORD=1 … one_for_long`.

mod common;
#[allow(dead_code)]
#[path = "common/filmed.rs"]
mod filmed;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::*;
use filmed::{Filmed, film};
use observer::Observer;
use proto::wire::Call;
use proto::*;
use serde_json::json;
use testkit::Sim;
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Threading::GetCurrentProcess;

/// Private memory of this program, in MB.
fn memory() -> f64 {
    let mut m = PROCESS_MEMORY_COUNTERS_EX::default();
    let size = std::mem::size_of_val(&m) as u32;
    unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut m as *mut _ as *mut PROCESS_MEMORY_COUNTERS, size) }.unwrap();
    m.PrivateUsage as f64 / 1048576.0
}

/// `film`: with the real recorder.
fn phone(film: bool) -> Rig {
    let sim = Sim::new(Default::default());
    let pc = pc(vec![sim.clone()]);
    if film {
        *pc.camera.lock().unwrap() = Some(Filmed::eyes(&sim, Duration::ZERO, Duration::ZERO));
    }
    let obs = Arc::new(Observer::new(pc.clone(), quick()));
    let user = User::default();
    user.sits_at(&obs, |_| Some(true));
    Rig { pc, sim, obs, me: client(1, "tester"), user }
}

fn start(r: &Rig, d: &film::TempDir, name: &str) {
    let cmd = serde_json::from_value(json!({ "action": "start", "to": d.0.join(name).display().to_string(), "seconds": 7200 })).unwrap();
    r.call(Call::Record { phone: None, cmd }).unwrap();
}

fn stop(r: &Rig) {
    r.call(Call::Record { phone: None, cmd: RecordCmd::Stop }).unwrap();
}

#[test]
#[ignore = "a measurement"]
fn observers() {
    let d = film::TempDir::new("memory");
    println!("nothing yet: {:.0} MB", memory());
    for record in [false, true] {
        for n in 1..=20 {
            let r = phone(record);
            r.good(json!([{ "do": "home" }, { "do": "open_app", "name": "Settings" }]));
            r.screen(json!({ "detail": "text", "force": true })).unwrap();
            if record {
                start(&r, &d, &format!("{n}.mp4"));
                std::thread::sleep(Duration::from_millis(1500));
                stop(&r);
            }
            let held = memory();
            let (pc, sim) = (Arc::downgrade(&r.pc), Arc::downgrade(&r.obs));
            drop(r);
            std::thread::sleep(Duration::from_millis(1500));
            println!("recording {record}, observer {n}: {held:.0} MB with it, {:.0} MB after it, still held: PC {}, observer {}", memory(), pc.strong_count(), sim.strong_count());
        }
    }
}

#[test]
#[ignore = "a measurement"]
fn one_for_long() {
    let number = |n: &str, or: u64| std::env::var(n).ok().and_then(|v| v.parse().ok()).unwrap_or(or);
    let (minutes, record) = (number("MINUTES", 10), number("RECORD", 0) == 1);
    let d = film::TempDir::new("memory-long");
    let r = phone(record);
    r.good(json!([{ "do": "home" }, { "do": "open_app", "name": "Settings" }]));
    if record {
        start(&r, &d, "long.mp4");
    }
    let (began, mut calls) = (Instant::now(), 0u64);
    println!("recording {record}, start: {:.0} MB", memory());
    for minute in 1..=minutes {
        while began.elapsed() < Duration::from_secs(60 * minute) {
            r.batch(json!([{ "do": "scroll", "direction": if calls % 2 == 0 { "down" } else { "up" } }]));
            r.screen(json!({ "detail": "text", "force": true })).unwrap();
            calls += 1;
            std::thread::sleep(Duration::from_millis(300));
        }
        println!("recording {record}, minute {minute}: {:.0} MB, {calls} rounds", memory());
    }
    if record {
        stop(&r);
        std::thread::sleep(Duration::from_secs(2));
        println!("after the recording: {:.0} MB", memory());
    }
}
