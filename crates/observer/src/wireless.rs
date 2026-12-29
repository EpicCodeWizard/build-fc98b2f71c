//! Mirroring over Wi-Fi: only by the user's choice, and never beside capture over the cable.

use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use phone::Point;
use proto::*;
use vision::{Found, TextQuery};

use crate::host::Kept;
use crate::unit::{Unit, locked};
use crate::{Ask, Core, lock};

/// Control Center and its menus come in animated. Without a picture there is nothing to wait on. A guess.
const OPENS: Duration = Duration::from_millis(1200);
/// A picture has to come in this time after the PC was chosen on the phone.
const COMES: Duration = Duration::from_secs(15);

/// Never without a word, also when Windows had no reason to ask.
const RULE: &str = "A rule was added to Windows Firewall: iPhones on private networks can reach iphone-mcp on this PC. Tell the user. `iphone-mcp uninstall` removes it";

impl Core {
    pub(crate) fn go_wireless(self: &Arc<Self>, ask: &Ask, named: Option<&str>, confirm: bool) -> Result<SetupResult> {
        let Some(w) = self.host.wireless() else {
            return Err(Error::new(Code::NotPermitted, "Mirroring over Wi-Fi is switched off in this installation: use a cable"));
        };
        if w.running {
            return self.next(ask, named, false);
        }
        let cabled: Vec<_> = self.host.scan().into_iter().filter(|s| s.cable && s.trusted == Some(true)).map(|s| s.udid).collect();
        if !confirm {
            let firewall = if w.allowed { "" } else { " Windows asks for administrator permission once, for a firewall rule that lets iPhones on private networks reach this program." };
            let services = if cabled.is_empty() {
                " Apps, files, logs and battery stay unavailable until the phone was plugged in once and trusted this PC."
            } else {
                " So that apps, files and logs go on working without the cable, this also turns on a setting of the iPhone that lets every computer it trusts reach it over Wi-Fi."
            };
            let step = format!("The iPhone can show its screen to this PC over the same Wi-Fi, with Control Center > Screen Mirroring.{firewall}{services} Ask the user if that is all right, then call `setup` with action `wireless` and `confirm: true`.");
            return Ok(SetupResult { phone: None, ready: false, step: Some(step), watching: false, needs_confirm: true, notes: Vec::new() });
        }
        if lock(&self.units).values().any(|u| u.eyes.recording().is_some()) {
            return Err(Error::new(Code::NotPermitted, "A recording is running: stop it first"));
        }
        // the phone mirrors to one place at a time, and capture over the cable is one
        let units: Vec<_> = lock(&self.units).values().cloned().collect();
        units.iter().for_each(|u| u.eyes.stop());
        self.host.agree();
        self.host.start_wireless(&cabled)?;
        let mut r = self.next(ask, named, false)?;
        if !w.allowed {
            // the helper may have done it without a prompt
            r.notes.insert(0, RULE.into());
        }
        r.notes.insert(0, "This PC can now be chosen on the iPhone".into());
        Ok(r)
    }

    pub(crate) fn go_cable(self: &Arc<Self>, ask: &Ask, named: Option<&str>) -> Result<SetupResult> {
        if self.host.wireless().is_some_and(|w| w.running) {
            self.host.stop_wireless();
        }
        self.next(ask, named, false)
    }

    /// Where Screen Mirroring and this PC are in Control Center, read once while there is a picture. Best effort.
    pub(crate) fn learn_mirroring(self: &Arc<Self>, ask: &Ask, u: &Arc<Unit>) {
        let mirrors = self.host.scan().iter().any(|s| s.udid == u.udid && s.wireless);
        let Some(w) = self.host.wireless().filter(|w| w.running && mirrors) else { return };
        // it is live, so the next lock may be answered again
        u.remirrored.store(false, Relaxed);
        let kept = self.host.kept(&u.udid);
        if kept.mirroring.is_some() || self.paused.load(Relaxed) {
            return;
        }
        let (Ok(_lease), Ok(_turn), Ok(h)) = (u.take(ask.client, false, &self.trace), u.my_turn(ask.cancelled), u.hands()) else { return };
        let read = || -> Result<Option<[Point; 2]>> {
            h.system(SystemMenu::ControlCenter)?;
            let Some(tile) = appears(u, "Screen Mirroring") else { return Ok(None) };
            h.tap(tile, 1)?;
            Ok(appears(u, &w.name).map(|pc| [tile, pc]))
        };
        let found = read();
        // out of the menu, then out of Control Center
        let _ = h.home().and_then(|()| h.home());
        if let Ok(Some(p)) = found {
            self.host.keep(&u.udid, Kept { mirroring: Some(p), ..self.host.kept(&u.udid) });
        }
    }

    /// Mirroring ended because the phone locked: starts it again over Bluetooth, once per lock, and only at places
    /// that were seen before, as there is no picture now. True when the picture is back.
    pub(crate) fn remirror(&self, u: &Arc<Unit>) -> Result<bool> {
        let ended = self.host.wireless().is_some_and(|w| w.running && w.locked);
        let Some([tile, pc]) = self.host.kept(&u.udid).mirroring.filter(|_| ended && !self.paused.load(Relaxed)) else { return Ok(false) };
        match u.says_locked(Duration::ZERO) {
            Some(true) => return Err(locked()),
            // nothing is sent to a phone that may be locked; the user can choose this PC on it
            None => return Ok(false),
            Some(false) => {}
        }
        let Ok(h) = u.hands() else { return Ok(false) };
        if u.remirrored.swap(true, Relaxed) {
            return Ok(false);
        }
        h.set_rotation(0);
        h.system(SystemMenu::ControlCenter)?;
        std::thread::sleep(OPENS);
        h.tap(tile, 1)?;
        std::thread::sleep(OPENS);
        h.tap(pc, 1)?;
        let back = || self.host.scan().iter().any(|s| s.udid == u.udid && s.wireless);
        let end = Instant::now() + COMES;
        while !back() && Instant::now() < end && !self.paused.load(Relaxed) {
            self.host.changed(Duration::from_millis(200));
        }
        // whatever is open now closes
        h.home().and_then(|()| h.home())?;
        if back() {
            u.remirrored.store(false, Relaxed);
            return Ok(true);
        }
        Ok(false)
    }
}

/// Where this text shows up, as fractions of the picture.
fn appears(u: &Unit, text: &str) -> Option<Point> {
    let q = TextQuery::from(text);
    let end = Instant::now() + Duration::from_secs(3);
    let mut last = 0;
    while Instant::now() < end {
        // a picture that nothing followed for a moment: the menu has arrived
        let Some(f) = u.eyes.newer(last, Duration::from_millis(100)).or_else(|| u.eyes.latest()) else { continue };
        let moving = f.id() != last && f.at().elapsed() < Duration::from_millis(100);
        last = f.id();
        if moving {
            continue;
        }
        if let Found::One(m) = vision::find(&u.read(&f).ok()?, &q) {
            let ((x, y), p) = (m.bounds.center(), f.planes());
            return Some((x as f64 / p.width as f64, y as f64 / p.height as f64));
        }
    }
    None
}
