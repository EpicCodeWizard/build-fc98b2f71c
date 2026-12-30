//! front FOLDER [--seconds N] [--keys FILE] [--port N]
//!
//! Which app is in front, as one word per change: `calendar`, `ours`, `none` or `other`. That is all the user permitted:
//! no name of another app and nothing else of the phone's log is printed or stored, not in errors either.
//! FOLDER is looked at for the files DROP and STOP, which end it. `--keys`: unix times in ms, one per line, read at the end.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use phone::{FrontApp, Inspect};

/// A change this long after a key has another cause.
const BELONGS: u64 = 5000;

fn unix_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

/// None: not known, which is counted and never shown as "none".
pub fn word(a: &FrontApp) -> Option<&'static str> {
    Some(match a {
        FrontApp::Unknown => return None,
        FrontApp::Nobody => "none",
        FrontApp::App(id) if id == "com.apple.mobilecal" => "calendar",
        FrontApp::App(id) if id == "com.iphonemcp.inputprobe" || id.ends_with(".com.iphonemcp.inputprobe") || id.starts_with("com.iphonemcp.inputprobe.") => "ours",
        FrontApp::App(_) => "other",
    })
}

pub fn told_to_stop(folder: &Path) -> bool {
    ["DROP", "STOP"].iter().any(|f| folder.join(f).exists())
}

/// Prints until `most` is over or somebody wants the phone.
pub fn watch(p: &device::Phone, folder: &Path, most: Duration, keys: Option<&Path>, out: &mut dyn Write) -> Result<(), String> {
    let stop = || told_to_stop(folder);
    if stop() {
        return Err("stopped before the phone was asked anything".into());
    }
    // the code alone: a sentence could one day quote something
    let f = p.front().map_err(|e| format!("the phone did not open its log: {:?}", e.code))?;
    let clock = p.clock_ahead().ok();
    let start = Instant::now();
    let _ = writeln!(out, "{} watching", unix_ms());
    // the third: ms on the way from the phone
    let mut seen: Vec<(u64, &str, Option<i64>)> = Vec::new();
    // each state has the next number
    let mut mark = f.mark();
    while !stop() {
        let left = most.saturating_sub(start.elapsed());
        if left.is_zero() {
            break;
        }
        let Some(a) = f.wait(mark, left, &|_| true, &stop) else { continue };
        let at = unix_ms();
        mark += 1;
        if let Some(w) = word(&a) {
            let took = p.front_counts().and_then(|c| c.took);
            seen.push((at, w, took.zip(clock).map(|(t, c)| t + c.0)));
            let _ = writeln!(out, "{at} {w}").and_then(|_| out.flush());
        }
    }
    let c = p.front_counts().unwrap_or_default();
    let filter = match (c.lines, c.foreign) {
        (0, 0) => "not known, no line came".to_owned(),
        (_, 0) => "by the phone".to_owned(),
        (_, n) => format!("HERE, in memory: the phone sent {n} lines of other processes"),
    };
    let _ = writeln!(out, "end after {} ms{}\nchanges {}\nbreaks {}\nrepeats, not printed {}\nunreadable {}\nSpringBoard's lines {}\nfiltered {filter}", start.elapsed().as_millis(), if stop() { ", stopped" } else { "" }, seen.len(), c.breaks, c.repeats, c.unreadable, c.lines);
    if let Some((_, off)) = clock {
        let _ = writeln!(out, "times on the way are good to {off} ms");
    }
    if let Some(k) = keys {
        let text = std::fs::read_to_string(k).unwrap_or_default();
        let times: Vec<u64> = text.lines().filter_map(|l| l.trim().parse().ok()).collect();
        let _ = writeln!(out, "keys {}", times.len());
        for (i, t) in times.iter().enumerate() {
            // one change belongs to the last key before it
            let until = times.iter().copied().filter(|n| n > t).min().unwrap_or(u64::MAX).min(t + BELONGS);
            let _ = match seen.iter().find(|s| s.0 >= *t && s.0 < until) {
                Some((at, w, way)) => {
                    let way = way.map(|w| format!(", of these {w} ms from the phone writing it to it being here")).unwrap_or_default();
                    writeln!(out, "key {} -> {w} after {} ms{way}", i + 1, at - t)
                }
                None => writeln!(out, "key {} -> no change", i + 1),
            };
        }
    }
    let _ = out.flush();
    Ok(())
}

#[allow(dead_code)]
fn main() {
    let mut a = std::env::args().skip(1);
    let folder = a.next().map(PathBuf::from).filter(|f| f.is_dir());
    let (mut seconds, mut keys, mut port, mut bad) = (60u64, None, usb::csmuxd::PORT, folder.is_none());
    while let Some(k) = a.next() {
        let v = a.next().unwrap_or_default();
        match &*k {
            "--seconds" => bad |= v.parse().map(|n| seconds = n).is_err(),
            "--keys" => keys = Some(PathBuf::from(v)),
            "--port" => bad |= v.parse().map(|n| port = n).is_err(),
            _ => bad = true,
        }
    }
    let Some(folder) = folder.filter(|_| !bad && (1..=900).contains(&seconds)) else {
        eprintln!("front FOLDER [--seconds 1..900] [--keys FILE] [--port N]");
        std::process::exit(2);
    };
    let done = Arc::new(AtomicBool::new(false));
    let (d, f) = (done.clone(), folder.clone());
    // whatever a call to the phone is waiting for, it ends
    std::thread::spawn(move || {
        let end = Instant::now() + Duration::from_secs(seconds + 20);
        while !told_to_stop(&f) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(50));
        }
        std::thread::sleep(Duration::from_millis(700));
        if !done.load(SeqCst) {
            println!("ended by force");
            std::process::exit(3);
        }
    });
    let r = (|| {
        if told_to_stop(&folder) {
            return Err("stopped before the phone was asked anything".to_owned());
        }
        let mux = device::Mux::new(std::net::SocketAddr::from(([127, 0, 0, 1], port)), Arc::new(device::OnThisPc));
        let all = mux.phones().map_err(|e| format!("no phone service on port {port}: {:?}", e.code))?;
        let [one] = &all[..] else { return Err(format!("{} phones are there, not one", all.len())) };
        watch(&mux.phone(&one.udid), &folder, Duration::from_secs(seconds), keys.as_deref(), &mut std::io::stdout())
    })();
    d.store(true, SeqCst);
    if let Err(e) = r {
        println!("{e}");
        std::process::exit(1);
    }
}
