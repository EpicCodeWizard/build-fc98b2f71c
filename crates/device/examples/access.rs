//! access FOLDER [zoom] state|trial|on|hold|back [--seconds N] [--port N]
//!
//! The phone's AssistiveTouch switch over the cable, or with `zoom` its Zoom switch. Writes this one switch and no other.
//! `state`: only reads; for Zoom also what else the phone tells about it. `trial`: reads, writes the same value once more
//! (which changes nothing and shows whether the phone allows it), turns it over for N seconds (8, at most 120), and puts it
//! back. A Zoom that is on already is the user's and isn't turned over. `on`: turns it on if it is off, for good. `hold`:
//! turns it on if it is off, waits for N seconds (at most 3600) or for the file FOLDER\zoom-end (assistive-end), and puts
//! it back. `back`: puts back what an earlier run changed.
//! Before the first change the old value is written to FOLDER\zoom-was.txt (assistive-was.txt), and that file goes only
//! when the phone says the old value again. Every run looks for it first, so one that was cut off is mended by the next.
//! FOLDER is looked at for DROP and STOP. Then nothing new begins, but what was changed is still put back, at once.
//! Zoom is never turned on when the phone says that it stands above 1x.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use phone::Switch;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Do {
    State,
    Trial,
    On,
    Hold,
    Back,
}

pub struct Run<'a> {
    pub phone: &'a device::Phone,
    pub which: Switch,
    pub folder: &'a Path,
    pub hold: Duration,
    /// How long to go on trying to put it back, and the pause between two tries.
    pub patience: Duration,
    pub apart: Duration,
}

fn word(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

fn code<T>(what: &str, r: proto::Result<T>) -> Result<T, String> {
    r.map_err(|e| format!("{what}: {:?}: {}", e.code, e.detail))
}

impl Run<'_> {
    fn stopped(&self) -> bool {
        ["DROP", "STOP"].iter().any(|f| self.folder.join(f).exists())
    }

    fn name(&self) -> &'static str {
        match self.which {
            Switch::AssistiveTouch => "assistive",
            Switch::Zoom => "zoom",
        }
    }

    fn by_hand(&self) -> &'static str {
        match self.which {
            Switch::AssistiveTouch => "On the iPhone: Settings > Accessibility > Touch > AssistiveTouch",
            Switch::Zoom => "On the iPhone: Settings > Accessibility > Zoom",
        }
    }

    pub fn note(&self) -> PathBuf {
        self.folder.join(format!("{}-was.txt", self.name()))
    }

    pub fn end(&self) -> PathBuf {
        self.folder.join(format!("{}-end", self.name()))
    }

    /// What an earlier run changed and never put back.
    fn owed(&self) -> Result<Option<bool>, String> {
        match std::fs::read_to_string(self.note()) {
            Ok(s) if s.trim() == "on" => Ok(Some(true)),
            Ok(s) if s.trim() == "off" => Ok(Some(false)),
            Ok(_) => Err(format!("{} can't be read. Look at the switch by hand. {}", self.note().display(), self.by_hand())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("the note: {:?}", e.kind())),
        }
    }

    fn remember(&self, was: bool) -> Result<(), String> {
        std::fs::File::create(self.note()).and_then(|mut f| writeln!(f, "{}", word(was)).and_then(|_| f.sync_all())).map_err(|e| format!("the note can't be written, so nothing was changed: {:?}", e.kind()))
    }

    /// Also under DROP and STOP: it is letting go.
    fn put_back(&self, was: bool, out: &mut dyn Write) -> Result<(), String> {
        let end = Instant::now() + self.patience;
        loop {
            let why = match self.phone.set_switch(self.which, was) {
                Ok(()) => {
                    let _ = std::fs::remove_file(self.note());
                    let _ = writeln!(out, "BACK: {:?} is {} as before, the phone says so", self.which, word(was));
                    let _ = out.flush();
                    return Ok(());
                }
                Err(e) => e.code,
            };
            if Instant::now() >= end {
                return Err(format!("NOT PUT BACK ({why:?}). It has to be {}. {}. Or plug the cable in and run `back`", word(was), self.by_hand()));
            }
            std::thread::sleep(self.apart);
        }
    }

    /// Prints them, so that before and after can be compared.
    fn others(&self, out: &mut dyn Write) -> Result<Vec<(String, plist::Value)>, String> {
        if self.which != Switch::Zoom {
            return Ok(Vec::new());
        }
        let v = code("read what else belongs to Zoom", self.phone.zoom_values())?;
        let _ = match &v[..] {
            [] => writeln!(out, "OTHERS: the phone tells nothing else about Zoom, so also not how far it enlarges"),
            v => writeln!(out, "OTHERS: {}", v.iter().map(|(k, v)| format!("{k}={v:?}")).collect::<Vec<_>>().join(", ")),
        };
        Ok(v)
    }

    pub fn go(&self, what: Do, out: &mut dyn Write) -> Result<(), String> {
        if let Some(was) = self.owed()? {
            let _ = writeln!(out, "an earlier run did not put it back");
            self.put_back(was, out)?;
        }
        if what == Do::Back {
            return self.state(out).map(drop);
        }
        if self.stopped() {
            return Err("stopped: the phone is wanted, nothing was changed".into());
        }
        let was = self.state(out)?;
        let others = self.others(out)?;
        let Some(was) = was else {
            return if what == Do::State { Ok(()) } else { Err("the phone doesn't say how the switch stands, so it isn't touched".into()) };
        };
        match what {
            Do::State | Do::Back => return Ok(()),
            Do::On if was => return Ok(()),
            Do::On => {
                code("turn it on", self.phone.set_switch(self.which, true))?;
                let _ = writeln!(out, "ON: it was off before. This stays");
                return Ok(());
            }
            Do::Hold if was => {
                let _ = writeln!(out, "HELD: it was on already, nothing is changed, now or later");
                return Ok(());
            }
            Do::Trial if was && self.which == Switch::Zoom => {
                let _ = writeln!(out, "ALREADY ON: the user's own, so it isn't turned over");
                return Ok(());
            }
            Do::Trial | Do::Hold => self.turn(was, what, out)?,
        }
        if self.others(out)? != others {
            return Err("something else about Zoom is no longer as it was: compare the two lines OTHERS".into());
        }
        Ok(())
    }

    fn state(&self, out: &mut dyn Write) -> Result<Option<bool>, String> {
        let s = code("read", self.phone.switch(self.which))?;
        let _ = writeln!(out, "STATE: {}", s.map_or("the phone doesn't say", word));
        Ok(s)
    }

    fn turn(&self, was: bool, what: Do, out: &mut dyn Write) -> Result<(), String> {
        let t = Instant::now();
        let _ = std::fs::remove_file(self.end());
        // a phone can take the write and still have done something else with it
        self.remember(was)?;
        if let Err(e) = self.phone.set_switch(self.which, was) {
            let now = self.phone.switch(self.which).ok().flatten();
            let why = format!("the phone doesn't allow it: {:?}: {}", e.code, e.detail);
            if now == Some(was) {
                let _ = std::fs::remove_file(self.note());
                return Err(format!("{why}. Nothing changed: it is still {}", word(was)));
            }
            return Err(self.put_back(was, out).err().unwrap_or(why));
        }
        let _ = writeln!(out, "ALLOWED: the same value written once more, {} ms", t.elapsed().as_millis());
        if self.stopped() {
            self.put_back(was, out)?;
            return Err("stopped: the phone is wanted".into());
        }
        let t = Instant::now();
        let turned = self.phone.set_switch(self.which, !was);
        let ms = t.elapsed().as_millis();
        if turned.is_ok() {
            let _ = writeln!(out, "{}: {} for {} s, {ms} ms", if what == Do::Hold { "HELD" } else { "CHANGED" }, word(!was), self.hold.as_secs());
            let _ = out.flush();
            let end = Instant::now() + self.hold;
            while Instant::now() < end && !self.stopped() && !self.end().exists() {
                std::thread::sleep(Duration::from_millis(20).min(self.hold));
            }
        }
        let stopped = self.stopped();
        self.put_back(was, out)?;
        let _ = std::fs::remove_file(self.end());
        code("turn it over", turned)?;
        if stopped { Err("stopped: the phone is wanted".into()) } else { Ok(()) }
    }
}

#[allow(dead_code)]
fn main() {
    let mut a: Vec<String> = std::env::args().skip(1).collect();
    let usage = || -> ! {
        eprintln!("access FOLDER [zoom] state|trial|on|hold|back [--seconds N] [--port N]");
        std::process::exit(2)
    };
    let mut which = Switch::AssistiveTouch;
    if a.get(1).is_some_and(|w| w == "zoom") {
        which = Switch::Zoom;
        a.remove(1);
    }
    let what = match a.get(1).map(String::as_str) {
        Some("state") => Do::State,
        Some("trial") => Do::Trial,
        Some("on") => Do::On,
        Some("hold") => Do::Hold,
        Some("back") => Do::Back,
        _ => usage(),
    };
    let (mut port, mut secs, most) = (usb::csmuxd::PORT, 8u64, if what == Do::Hold { 3600 } else { 120 });
    for o in a[2..].chunks(2) {
        match o {
            [k, n] if k == "--port" => port = n.parse().unwrap_or_else(|_| usage()),
            [k, n] if k == "--seconds" => secs = n.parse().ok().filter(|n| (1..=most).contains(n)).unwrap_or_else(|| usage()),
            _ => usage(),
        }
    }
    let folder = PathBuf::from(&a[0]);
    if !folder.is_dir() {
        usage()
    }
    let r = (|| {
        let mux = device::Mux::new(std::net::SocketAddr::from(([127, 0, 0, 1], port)), Arc::new(device::OnThisPc));
        let all = code("no phone service", mux.phones())?;
        let [one] = &all[..] else { return Err(format!("{} phones are there, not one: nothing was changed", all.len())) };
        Run { phone: &mux.phone(&one.udid), which, folder: &folder, hold: Duration::from_secs(secs), patience: Duration::from_secs(15), apart: Duration::from_secs(1) }.go(what, &mut std::io::stdout())
    })();
    match r {
        Ok(()) => println!("DONE"),
        Err(e) => {
            println!("ENDED: {e}");
            std::process::exit(1)
        }
    }
}
