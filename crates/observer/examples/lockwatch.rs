//! lockwatch FOLDER NAME
//!
//! What tells first that the phone locked or its display went off or on, and how fast: the phone's own notices, its answer
//! when asked, and the picture. Listens, asks and captures. It sends nothing to the phone, changes no driver and keeps no
//! picture: of each one only the time, the size and whether it is black.
//! It tells the user when to press the side button: three times off, three times on again. `asked` is the zero, and a
//! person needs some tenths of a second after it, so only the order of the sources and the time between them are exact.
//! FOLDER is looked at for the files DROP and STOP, which end it, and gets NAME.lockwatch.txt: ms since the start, then
//! `asked off|on`, `listening`, `notice X`, `locked yes|no|untold`, `picture N WxH black|lit`, `state X`. Not while iphone-mcp runs.

use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use phone::{Device, Eyes, Frame};

/// Luma up to which a point counts as black. Video black is 16.
const DARK: u8 = 24;

/// For the whole run, whatever happens.
const MOST: Duration = Duration::from_secs(400);

fn black(f: &Frame) -> bool {
    let (p, w, h) = f.thumb();
    p.iter().filter(|v| **v > DARK).count() * 1000 < w * h
}

fn quit(why: &str) -> ! {
    println!("{why}");
    std::process::exit(1)
}

fn main() {
    let mut a = std::env::args().skip(1);
    let (folder, name) = (a.next().map(PathBuf::from).filter(|f| f.is_dir()), a.next().unwrap_or_default());
    let (Some(folder), false) = (folder, name.is_empty() || name.contains(['/', '\\', '.']) || a.next().is_some()) else {
        quit("lockwatch FOLDER NAME")
    };
    let (done, start) = (Arc::new(AtomicBool::new(false)), Instant::now());
    let stop = {
        let (done, folder) = (done.clone(), folder.clone());
        move || done.load(SeqCst) || start.elapsed() > MOST || ["DROP", "STOP"].iter().any(|f| folder.join(f).exists())
    };
    if stop() {
        quit("stopped before the phone was asked anything");
    }
    if std::net::TcpListener::bind(("127.0.0.1", usb::csmuxd::PORT)).is_err() {
        quit("iphone-mcp or another program has the phone: stop it first");
    }
    let file = folder.join(format!("{name}.lockwatch.txt"));
    let out = Arc::new(Mutex::new(std::fs::File::create_new(&file).unwrap_or_else(|e| quit(&format!("{}: {e}", file.display())))));
    let at = move |t: Instant, what: &str| {
        let _ = writeln!(out.lock().unwrap(), "{:.1} {what}", t.saturating_duration_since(start).as_secs_f64() * 1000.0);
    };
    let say = at.clone();
    // the signed libusb0.dll that matches the driver has to lie next to this program
    if setup::copy_libusb0_dll(&Default::default(), &winbase::setup::Log::new()).failed() {
        quit("libusb0.dll could not be put next to this program");
    }
    let muxd = std::thread::spawn(|| usb::csmuxd::run_muxd(Default::default()));
    let mux = device::Mux::new(std::net::SocketAddr::from(([127, 0, 0, 1], usb::csmuxd::PORT)), Arc::new(device::OnThisPc));
    let udid = loop {
        match mux.phones() {
            Ok(v) if v.len() == 1 => break Some(v[0].udid.clone()),
            _ if stop() || start.elapsed() > Duration::from_secs(20) => break None,
            _ => std::thread::sleep(Duration::from_millis(200)),
        }
    };
    let ended = udid.is_some();
    if let Some(udid) = udid {
        let camera = eyes::Camera::new(eyes::Config { source: eyes::Source::Usb(udid.clone()), ..Default::default() });
        let (hears, asks) = (mux.phone(&udid), mux.phone(&udid));
        let took = Mutex::new(Vec::new());
        // what lockdown said last
        let locked = Mutex::new(None);
        std::thread::scope(|t| {
            t.spawn(|| {
                let r = hears.lock_names(&mut |n| say(Instant::now(), &n.map_or("listening".into(), |n| format!("notice {n}"))), &stop);
                if let Err(e) = r {
                    say(Instant::now(), &format!("no notices: {:?}", e.code));
                }
            });
            t.spawn(|| {
                let (mut state, mut id, mut wake) = (None, 0, None::<Instant>);
                while !stop() {
                    // capture stops by itself when nobody uses it
                    if wake.is_none_or(|w| w.elapsed() > Duration::from_secs(5)) {
                        if let Err(e) = camera.wake() {
                            say(Instant::now(), &format!("no capture: {:?}", e.code));
                        }
                        wake = Some(Instant::now());
                    }
                    if let Some(f) = camera.newer(id, Duration::from_millis(10)) {
                        id = f.id();
                        let p = f.planes();
                        say(f.at(), &format!("picture {id} {}x{} {}", p.width, p.height, if black(&f) { "black" } else { "lit" }));
                    } else if state == Some(camera.state()) {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    let now = camera.state();
                    if state != Some(now) {
                        say(Instant::now(), &format!("state {now:?}"));
                        state = Some(now);
                    }
                }
            });
            t.spawn(|| {
                // false: told to stop
                let wait = |most: Duration, until: &dyn Fn() -> bool| {
                    let end = Instant::now() + most;
                    while Instant::now() < end && !until() && !stop() {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    !stop()
                };
                let ask = |what: &str, words: &str| {
                    say(Instant::now(), &format!("asked {what}"));
                    println!("{words}");
                };
                println!("Keep the iPhone unlocked in front of you. There are 6 presses, the first comes in 10 seconds.");
                let mut n = 0;
                let mut go = wait(Duration::from_secs(10), &|| false);
                while go && n < 6 {
                    println!("get ready");
                    go = wait(Duration::from_millis(1500), &|| false);
                    if !go {
                        break;
                    }
                    ask("off", &format!("{} of 6: PRESS THE SIDE BUTTON NOW, so that the screen goes dark. Then leave it", n + 1));
                    go = wait(Duration::from_secs(8), &|| false);
                    if !go {
                        break;
                    }
                    ask("on", &format!("{} of 6: PRESS IT AGAIN NOW AND UNLOCK the iPhone", n + 2));
                    n += 2;
                    // a phone without a passcode never says that it is locked
                    go = wait(Duration::from_secs(3), &|| false) && wait(Duration::from_secs(40), &|| *locked.lock().unwrap() == Some(false)) && wait(Duration::from_secs(6), &|| false);
                }
                println!("{}", if n == 6 { "Done, thank you. Leave the iPhone unlocked." } else { "Stopped." });
                done.store(true, SeqCst);
            });
            let mut last = None;
            while !stop() {
                let t = Instant::now();
                // counted from when it was asked: the answer is no older than that
                let now = asks.locked().map_err(|e| e.code);
                took.lock().unwrap().push(t.elapsed().as_secs_f64() * 1000.0);
                *locked.lock().unwrap() = now.as_ref().ok().copied().flatten();
                if last.as_ref() != Some(&now) {
                    let word = match &now {
                        Ok(Some(true)) => "yes".to_owned(),
                        Ok(Some(false)) => "no".to_owned(),
                        Ok(None) => "untold".to_owned(),
                        Err(c) => format!("not answered: {c:?}"),
                    };
                    say(t, &format!("locked {word}, answered after {:.1} ms", t.elapsed().as_secs_f64() * 1000.0));
                    last = Some(now);
                }
                std::thread::sleep(Duration::from_millis(30));
            }
            done.store(true, SeqCst);
        });
        let mut v = took.into_inner().unwrap();
        v.sort_by(f64::total_cmp);
        if let Some(most) = v.last() {
            let n = v.len();
            say(Instant::now(), &format!("answers {n}: middle {:.1} ms, 95% within {:.1} ms, longest {most:.1} ms", v[n / 2], v[n * 95 / 100]));
        }
    }
    logging::console::MUXD.request_quit();
    let _ = muxd.join();
    if !ended {
        quit("no phone, or more than one, or told to stop");
    }
    println!("written to {}", file.display());
}
