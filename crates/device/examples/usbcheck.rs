//! usbcheck FOLDER [--app ID] [--again STEP] [--port N]
//! usbcheck FOLDER --battery [--port N]: only `battery 82 charging no`, each time anew; nothing is kept or skipped.
//!
//! What the new USB calls say on a real phone. No input, no picture, no log. Of the apps only InputProbe is asked for, by
//! its bundle id, and only its own shared folder is used: two small files of ours go in, are found, copied back, compared
//! and deleted. No list of apps, no photos, no crash reports. Prints numbers and pass or FAIL; of an error only its code.
//! ID is the installed one of InputProbe, which signing can have put something in front of. It is never printed.
//! FOLDER is looked at for DROP and STOP before every step. What passed is kept in FOLDER\usbcheck\state.txt, and the
//! same command goes on after it, but only a run that did every step itself ends with PASSED. `--again STEP` does that one
//! step, whatever passed before. Files of ours that an interrupted run left are deleted first.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use device::About;
use phone::{Device, FileAsk, Inspect, PullHow};

pub const PROBE: &str = "com.iphonemcp.inputprobe";
const STEPS: [(&str, Step); 6] = [("app", app), ("files", files), ("battery", battery), ("power", power), ("storage", storage), ("clock", clock)];

/// Counted up when a step changes: what an older program passed doesn't count.
const VERSION: u32 = 5;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct End {
    pub passed: usize,
    pub failed: usize,
    pub skipped: usize,
}

/// The last line, and the exit code.
pub fn verdict(e: &End, again: Option<&str>) -> (String, i32) {
    match (e, again) {
        (End { failed: 1.., .. }, _) => (format!("NOT PASSED: {} failed, {} passed, {} skipped", e.failed, e.passed, e.skipped), 1),
        (End { passed: 1.., .. }, Some(s)) => (format!("ONLY {s}: it passed, nothing else was done"), 0),
        (End { skipped: 0, passed: 1.., .. }, None) => (format!("PASSED: all {} steps, in this run", e.passed), 0),
        _ => (format!("INCOMPLETE: {} passed now, {} skipped", e.passed, e.skipped), 4),
    }
}

/// What it found, as numbers. Err: what is wrong.
type Step = fn(&Run) -> Result<String, String>;

pub struct Run<'a> {
    pub phone: &'a device::Phone,
    pub app: &'a str,
    pub folder: &'a Path,
    /// Between two files, so that the phone gives them different times.
    pub apart: Duration,
}

fn code<T>(what: &str, r: proto::Result<T>) -> Result<T, String> {
    r.map_err(|e| format!("{what}: {:?}", e.code))
}

pub fn is_ours(id: &str) -> bool {
    id.strip_suffix(PROBE).is_some_and(|front| front.is_empty() || front.ends_with('.'))
}

fn ensure(ok: bool, what: impl Into<String>) -> Result<(), String> {
    if ok { Ok(()) } else { Err(what.into()) }
}

impl Run<'_> {
    fn stopped(&self) -> bool {
        ["DROP", "STOP"].iter().any(|f| self.folder.join(f).exists())
    }

    fn own(&self) -> PathBuf {
        self.folder.join("usbcheck")
    }

    fn state(&self) -> Vec<String> {
        std::fs::read_to_string(self.own().join("state.txt")).unwrap_or_default().lines().map(str::to_owned).collect()
    }

    fn note(&self, line: &str) -> Result<(), String> {
        let f = std::fs::OpenOptions::new().create(true).append(true).open(self.own().join("state.txt"));
        f.and_then(|mut f| writeln!(f, "{line}").and_then(|_| f.sync_all())).map_err(|e| format!("state file: {:?}", e.kind()))
    }

    /// Those that this program wrote down before it made them, and no others.
    fn clean(&self) -> Result<(), String> {
        for n in self.state().iter().filter_map(|l| l.strip_prefix("file ")).filter(|n| n.starts_with("usbcheck-") && !n.contains(['/', '\\'])) {
            let ask = FileAsk { app: Some(self.app.into()), matching: Some(n.into()), ..FileAsk::default() };
            if code("look for our file", self.phone.list(&ask))?.found > 0 {
                code("delete our file", self.phone.delete(Some(self.app), n))?;
            }
        }
        Ok(())
    }

    /// `again`: only this step, also if it passed before.
    pub fn all(&self, again: Option<&str>, out: &mut dyn Write) -> Result<End, String> {
        std::fs::create_dir_all(self.own()).map_err(|e| format!("folder: {:?}", e.kind()))?;
        let mut end = End::default();
        for (name, step) in STEPS.into_iter().filter(|s| again.is_none_or(|a| a == s.0)) {
            let passed = format!("passed v{VERSION} {name}");
            if self.stopped() {
                return Err("stopped: the phone is wanted. The same command goes on later".into());
            }
            if again.is_none() && self.state().contains(&passed) {
                end.skipped += 1;
                let _ = writeln!(out, "{name}: skipped, an earlier run passed it");
                continue;
            }
            let _ = match step(self) {
                Ok(s) => {
                    end.passed += 1;
                    self.note(&passed)?;
                    writeln!(out, "{name}: pass, {s}")
                }
                Err(e) => {
                    end.failed += 1;
                    writeln!(out, "{name}: FAIL, {e}")
                }
            };
        }
        Ok(end)
    }
}

/// The level and whether it charges, and nothing else. What the phone doesn't say is `?`.
pub fn level(p: &device::Phone, folder: &Path) -> Result<String, String> {
    ensure(!["DROP", "STOP"].iter().any(|f| folder.join(f).exists()), "stopped before the phone was asked anything")?;
    let v = code("ask for the battery", p.raw_numbers(About::Battery))?;
    let of = |k: &str| v.iter().find(|n| n.0 == k).map(|n| n.1);
    let percent = of("BatteryCurrentCapacity").filter(|n| (0..=100).contains(n)).map_or("?".into(), |n| n.to_string());
    let charging = of("BatteryIsCharging").map_or("?", |n| if n != 0 { "yes" } else { "no" });
    Ok(format!("battery {percent} charging {charging}"))
}

fn app(r: &Run) -> Result<String, String> {
    let a = code("ask for it", r.phone.one_app(r.app))?.ok_or("InputProbe is not installed under its bundle id")?;
    let bytes = a.app_bytes.filter(|b| *b > 0).ok_or("no size")?;
    ensure(a.info.file_sharing, "its folder is not shared")?;
    let none = code("ask for one that isn't there", r.phone.one_app("not.there.iphonemcp"))?;
    ensure(none.is_none(), "an app that isn't there was found")?;
    Ok(format!("{bytes} bytes, data {:?}", a.data_bytes))
}

fn files(r: &Run) -> Result<String, String> {
    r.clean()?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
    let here = r.own().join(format!("{now}"));
    let back = here.join("back");
    std::fs::create_dir_all(&here).map_err(|e| format!("folder: {:?}", e.kind()))?;
    let names = [format!("usbcheck-{now}-1.txt"), format!("usbcheck-{now}-2.txt")];
    let body = |i: usize| (0..2000 + i).map(|n| format!("{now} {i} {n}\n")).collect::<String>().into_bytes();
    let result: Result<usize, String> = (|| {
        for (i, n) in names.iter().enumerate() {
            ensure(!r.stopped(), "stopped")?;
            let from = here.join(n);
            std::fs::write(&from, body(i)).map_err(|e| format!("write here: {:?}", e.kind()))?;
            // written down first, so that it is found again whatever happens
            r.note(&format!("file {n}"))?;
            let sent = code("push", r.phone.push(Some(r.app), &from, n, &|| false))?;
            ensure(sent == body(i).len() as u64, "push: another size")?;
            if i == 0 {
                std::thread::sleep(r.apart);
            }
        }
        let twice = r.phone.push(Some(r.app), &here.join(&names[0]), &names[0], &|| false);
        ensure(twice.is_err(), "a file on the phone was replaced")?;
        let ask = |newest, limit| FileAsk { app: Some(r.app.into()), matching: Some(format!("usbcheck-{now}-*")), newest, limit, ..FileAsk::default() };
        let l = code("list, match", r.phone.list(&ask(None, None)))?;
        ensure(l.found == 2 && l.items.len() == 2, format!("match: {} found", l.found))?;
        let l = code("list, limit", r.phone.list(&ask(None, Some(1))))?;
        ensure(l.found == 2 && l.items.len() == 1, format!("limit: {} of {}", l.items.len(), l.found))?;
        let l = code("list, newest", r.phone.list(&ask(Some(1), None)))?;
        ensure(l.items.len() == 1 && l.items[0].name == names[1], "newest: not the last one")?;
        ensure(!r.stopped(), "stopped")?;
        let copy = |stop: &dyn Fn() -> bool| code("copy back", r.phone.pull_some(&ask(None, None), &back, &PullHow::default(), stop));
        let p = copy(&|| r.stopped())?;
        ensure(p.saved.len() == 2 && p.failed.is_empty() && p.not_done.is_empty(), format!("copied {}, failed {}, not done {}", p.saved.len(), p.failed.len(), p.not_done.len()))?;
        for (i, n) in names.iter().enumerate() {
            ensure(std::fs::read(back.join(n)).is_ok_and(|b| b == body(i)), "the copy differs")?;
        }
        let p = copy(&|| r.stopped())?;
        ensure(p.saved.is_empty() && p.same.len() == 2, "a second copy was made")?;
        Ok(p.same.len())
    })();
    if r.stopped() {
        return Err("stopped: our files are deleted by the next run".into());
    }
    let gone = r.clean();
    let _ = std::fs::remove_dir_all(&here);
    let n = result?;
    gone?;
    let l = code("list at the end", r.phone.list(&FileAsk { app: Some(r.app.into()), matching: Some(format!("usbcheck-{now}-*")), ..FileAsk::default() }))?;
    ensure(l.found == 0, "our files are still there")?;
    Ok(format!("{n} files there and back, equal, deleted"))
}

fn battery(r: &Run) -> Result<String, String> {
    let o = code("ask for the level", r.phone.overview())?;
    let level = o.percent.filter(|p| *p <= 100).ok_or("no level")?;
    let h = code("ask for the health", r.phone.battery_health())?;
    let s = format!("{level} %, charging {:?}, cycles {:?}, design {:?} mAh, full {:?} mAh, {:?} C, {:?} mV", o.charging, h.cycles, h.design_mah, h.full_mah, h.celsius, h.millivolts);
    let all = h.cycles.is_some() && h.design_mah.is_some() && h.full_mah.is_some() && h.celsius.is_some() && h.millivolts.is_some();
    if all { Ok(s) } else { Err(format!("a number is missing: {s}")) }
}

fn raw(r: &Run, about: About) -> String {
    match r.phone.raw_numbers(about) {
        Ok(v) => v.iter().map(|(k, n)| format!("{k}={n}")).collect::<Vec<_>>().join(" "),
        Err(e) => format!("{:?}", e.code),
    }
}

/// Why it charges or doesn't. Only read.
fn power(r: &Run) -> Result<String, String> {
    let (a, b) = (code("ask lockdown", r.phone.raw_numbers(About::Battery))?, code("ask the power source", r.phone.raw_numbers(About::Power))?);
    ensure(a.iter().chain(&b).any(|n| n.0 == "ExternalConnected"), "it doesn't say whether power is connected")?;
    let hold = code("ask why", r.phone.overview())?.no_charge;
    Ok(format!("held {hold:?}; lockdown {}; power source {}", raw(r, About::Battery), raw(r, About::Power)))
}

fn storage(r: &Run) -> Result<String, String> {
    // how this iPhone answers, for the case that it's another way again
    // more than once: the same iPhone answered at one time and not at another
    let rounds: Vec<String> = (1..=5).map(|i| format!("{i}: {}", raw(r, About::Storage))).collect();
    let s = format!("lockdown {}; file service {}", rounds.join(", "), raw(r, About::Volume));
    let o = code("ask", r.phone.overview())?;
    let one = code("ask alone", r.phone.storage())?;
    match (o.total_bytes, o.free_bytes) {
        (Some(t), Some(f)) if t > 0 && f <= t && one.total == t => Ok(format!("{f} of {t} bytes free; {s}")),
        v => Err(format!("{v:?}, alone {} of {}; {s}", one.free, one.total)),
    }
}

fn clock(r: &Run) -> Result<String, String> {
    let o = code("ask", r.phone.overview())?;
    let (ahead, off) = code("compare the clocks", r.phone.clock_ahead())?;
    let s = format!("clock {ahead} ms ahead of this PC, good to {off} ms, language {:?}, 24 hours {:?}, time {}, time zone {}", o.language, o.hours_24, o.time.is_some(), o.time_zone.is_some());
    if o.language.is_some() && o.time.is_some() && o.time_zone.is_some() && ahead.abs() < 120_000 { Ok(s) } else { Err(s) }
}

#[allow(dead_code)]
fn main() {
    let mut a: Vec<String> = std::env::args().skip(1).collect();
    let only_battery = a.iter().any(|x| x == "--battery");
    a.retain(|x| x != "--battery");
    let (mut port, mut app, mut again) = (Some(usb::csmuxd::PORT), PROBE.to_owned(), None);
    for o in a.get(1..).unwrap_or_default().chunks(2) {
        match o {
            [k, n] if k == "--port" => port = n.parse().ok(),
            // no other app, whatever is asked for
            [k, id] if k == "--app" && is_ours(id) => app = id.clone(),
            [k, s] if k == "--again" && STEPS.iter().any(|x| x.0 == s) => again = Some(s.clone()),
            _ => port = None,
        }
    }
    let folder = PathBuf::from(a.first().map_or("", |f| f));
    let Some(port) = port.filter(|_| folder.is_dir()) else {
        eprintln!("usbcheck FOLDER [--app ID] [--again app|files|battery|power|storage|clock] [--port N]\nusbcheck FOLDER --battery [--port N]\nID has to be the one of InputProbe: it ends in com.iphonemcp.inputprobe");
        std::process::exit(2);
    };
    let f = folder.clone();
    // whatever a call is waiting for, it ends
    std::thread::spawn(move || {
        let end = std::time::Instant::now() + Duration::from_secs(180);
        while !["DROP", "STOP"].iter().any(|n| f.join(n).exists()) && std::time::Instant::now() < end {
            std::thread::sleep(Duration::from_millis(50));
        }
        std::thread::sleep(Duration::from_millis(700));
        println!("ended by force: DROP, STOP or 3 minutes. The same command goes on later");
        std::process::exit(3);
    });
    let r = (|| {
        if ["DROP", "STOP"].iter().any(|n| folder.join(n).exists()) {
            return Err("stopped before the phone was asked anything".to_owned());
        }
        let mux = device::Mux::new(std::net::SocketAddr::from(([127, 0, 0, 1], port)), Arc::new(device::OnThisPc));
        let all = code("no phone service", mux.phones())?;
        let [one] = &all[..] else { return Err(format!("{} phones are there, not one", all.len())) };
        if only_battery {
            println!("{}", level(&mux.phone(&one.udid), &folder)?);
            return Ok(None);
        }
        Run { phone: &mux.phone(&one.udid), app: &app, folder: &folder, apart: Duration::from_millis(2100) }.all(again.as_deref(), &mut std::io::stdout()).map(Some)
    })();
    match r {
        Ok(None) => {}
        Ok(Some(e)) => {
            let (line, exit) = verdict(&e, again.as_deref());
            println!("{line}");
            std::process::exit(exit)
        }
        Err(e) => {
            println!("{e}");
            std::process::exit(1)
        }
    }
}
