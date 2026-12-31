//! All checks at once, one root cause, and whether the PC can fix it alone.

use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use phone::VideoState;
use proto::*;

use crate::host::Radio;
use crate::question::Question;
use crate::unit::{Mouse, Unit};
use crate::{Ask, Core, lock};

/// Names of the checks, in the order in which a failed one explains the later ones.
const ORDER: [&str; 12] = ["pc_free", "usb", "trust", "usb_mode", "video", "question", "unlocked", "bluetooth", "pairing", "input", "assistive_touch", "pointer"];

/// A re-enumeration takes less than this.
const BACK: Duration = Duration::from_secs(3);

struct Finding {
    check: Check,
    cause: Option<(Error, Option<SetupAction>)>,
}

fn good(name: &str, detail: impl Into<String>) -> Finding {
    Finding { check: Check { name: name.into(), ok: Some(true), detail: detail.into() }, cause: None }
}

/// Nobody could look, or not now.
fn open(name: &str, detail: impl Into<String>) -> Finding {
    Finding { check: Check { name: name.into(), ok: None, detail: detail.into() }, cause: None }
}

fn bad(name: &str, e: Error, fix: Option<SetupAction>) -> Finding {
    Finding { check: Check { name: name.into(), ok: Some(false), detail: e.detail.clone() }, cause: Some((e, fix)) }
}

impl Core {
    pub(crate) fn diagnose(self: &Arc<Self>, ask: &Ask, named: Option<&str>) -> Result<Diagnosis> {
        let u = match self.back_on_usb(ask, named) {
            Ok(u) => u,
            Err(e) if e.code == Code::NoPhone => {
                let e = Error::new(Code::NoPhone, "No iPhone is on USB: the cable may be charge-only, or the port or hub is at fault").user("Try another cable and another USB port, straight on the PC");
                return Ok(self.verdict(vec![self.pc_free(), bad("usb", e, None)]));
            }
            Err(e) => return Err(e),
        };
        // `cancelled` can't cross threads: these are short, and only the pointer test polls it
        let mut found: Vec<Finding> = std::thread::scope(|s| {
            let jobs = [s.spawn(|| vec![self.pc_free()]), s.spawn(|| self.usb(&u)), s.spawn(|| self.video(&u)), s.spawn(|| self.bluetooth(&u))];
            jobs.into_iter().flat_map(|j| j.join().unwrap_or_default()).collect()
        });
        let fine = |n: &str| found.iter().any(|f| f.check.name == n && f.check.ok == Some(true));
        if fine("video") && fine("unlocked") && (fine("input") || !found.iter().any(|f| f.check.name == "input")) && fine("pairing") {
            found.push(self.pointer(ask, &u));
        }
        Ok(self.verdict(found))
    }

    /// The same for somebody who only wants to know: nothing is started, the pointer stays where it is, and no control is taken.
    pub(crate) fn check_up(self: &Arc<Self>, client: u64, phone: &str) -> Result<Diagnosis> {
        // not `choose`, which remembers the phone
        let u = self.pick(client, Some(phone), &self.infos())?;
        let mut found = vec![self.pc_free()];
        found.extend(self.usb(&u));
        found.extend(self.bluetooth(&u));
        let trusted = !found.iter().any(|f| matches!(f.check.name.as_str(), "usb" | "trust") && f.check.ok != Some(true));
        if trusted {
            found.extend(self.lock_and_picture(&u));
            found.push(self.assistive_touch(&u));
        }
        // the user may pass this on, and nobody needs the name to find the entry
        let pc = format!("\"{}\"", self.host.pc_name());
        found.iter_mut().for_each(|f| f.check.detail = f.check.detail.replace(&pc, "this PC's name"));
        Ok(self.verdict(found))
    }

    fn lock_and_picture(&self, u: &Unit) -> Vec<Finding> {
        let one = match (u.says_locked(Duration::ZERO), u.eyes.state()) {
            (Some(true), _) => bad("unlocked", Error::new(Code::PhoneLocked, "The phone is locked, so an AI can't use it now").user("Unlock the iPhone"), None),
            (None, _) => bad("unlocked", u.no_word(), None),
            (Some(false), VideoState::Lost) => bad("video", Error::new(Code::CaptureLost, "The phone's picture stopped arriving").user("Unplug the cable and plug it in again"), None),
            (Some(false), VideoState::Live) => good("unlocked", "The phone is unlocked, and its picture arrives"),
            (Some(false), _) => {
                let picture = open("video", "Not looked at: it isn't in use now, or shows nothing. `diagnose`, asked for by an AI, tests it");
                return vec![good("unlocked", "The phone is unlocked"), picture];
            }
        };
        vec![one]
    }

    /// By the phone's own word, which only says how the switch stands.
    fn assistive_touch(&self, u: &Unit) -> Finding {
        match u.usb().and_then(|d| d.switch(phone::Switch::AssistiveTouch)) {
            Ok(Some(true)) => good("assistive_touch", "On"),
            Ok(Some(false)) => {
                let ios = self.stand_ios(u);
                if crate::setup::too_old(&ios) {
                    return bad("assistive_touch", Error::new(Code::PhoneNotReady, crate::setup::old_ios(&ios)), None);
                }
                let e = Error::new(Code::AssistivetouchOff, "AssistiveTouch is off, and iOS shows a PC's pointer only with it").user("On the iPhone, open Settings > Accessibility > Touch > AssistiveTouch and turn it on");
                bad("assistive_touch", e, Some(SetupAction::Next))
            }
            _ => open("assistive_touch", "The phone doesn't say whether it is on: `diagnose`, asked for by an AI, tests it"),
        }
    }

    fn stand_ios(&self, u: &Unit) -> String {
        u.known_facts().map(|f| f.ios).unwrap_or_default()
    }

    /// The phone, once it is in reach. It leaves USB for a moment when capture starts or stops, and that is no bad cable.
    fn back_on_usb(&self, ask: &Ask, named: Option<&str>) -> Result<Arc<Unit>> {
        let end = Instant::now() + BACK;
        loop {
            let u = self.choose(ask.client.id, named);
            let there = u.as_ref().is_ok_and(|u| self.host.scan().iter().any(|s| s.udid == u.udid));
            let waiting = !there && !matches!(&u, Err(e) if e.code != Code::NoPhone);
            if !waiting || Instant::now() >= end || (ask.cancelled)() {
                return u;
            }
            self.host.changed(Duration::from_millis(200));
        }
    }

    fn verdict(&self, mut found: Vec<Finding>) -> Diagnosis {
        let rank = |n: &str| ORDER.iter().position(|o| *o == n).unwrap_or(ORDER.len());
        found.sort_by_key(|f| rank(&f.check.name));
        let cause = found.iter().find(|f| rank(&f.check.name) < ORDER.len()).and(found.iter().filter(|f| rank(&f.check.name) < ORDER.len()).find_map(|f| f.cause.clone()));
        Diagnosis {
            healthy: cause.is_none(),
            fix: cause.as_ref().and_then(|c| c.1),
            cause: cause.map(|c| c.0),
            checks: found.into_iter().map(|f| f.check).collect(),
            timings: self.trace.slowest(),
        }
    }

    fn pc_free(&self) -> Finding {
        match self.host.in_use() {
            Some(p) => bad("pc_free", Error::new(Code::PhoneInUse, format!("{p} is using the phone")).user(format!("Close {p}")), None),
            None => good("pc_free", "No other program holds the phone"),
        }
    }

    fn usb(&self, u: &Arc<Unit>) -> Vec<Finding> {
        let Some(s) = self.host.scan().into_iter().find(|s| s.udid == u.udid) else {
            let e = Error::new(Code::NoPhone, "This iPhone is not on USB: the cable may be charge-only, or the port or hub is at fault").user("Connect it with a data cable, straight to a USB port of the PC");
            return vec![bad("usb", e, None)];
        };
        if !s.cable {
            return vec![good("usb", "Not on the cable: the picture comes over Wi-Fi, and tools that need USB don't work")];
        }
        let mut v = vec![good("usb", "Connected")];
        if s.trusted == Some(false) {
            v.push(bad("trust", Error::new(Code::NotTrusted, "The phone does not trust this PC, or its trust was reset").user("Unlock the iPhone, tap Trust and enter the passcode"), Some(SetupAction::Next)));
            return v;
        }
        match u.facts(Duration::ZERO) {
            Ok(f) => {
                v.push(good("trust", "The phone answers this PC"));
                v.extend(proto::tested::same(&f.model, &f.ios).map(|t| good("tested", format!("{t}. `help` with `tested` has the list"))));
            }
            Err(e) if e.code == Code::NotTrusted => v.push(bad("trust", e, Some(SetupAction::Next))),
            // services that don't answer are not a matter of trust
            Err(e) => v.push(Finding { check: Check { name: "services".into(), ok: Some(false), detail: e.detail }, cause: None }),
        }
        if self.host.on_phone_internet(Duration::ZERO) {
            v.push(good("internet", crate::services::ON_PHONE_INTERNET));
        }
        if let Some(d) = self.host.adapter_off() {
            v.push(good("network_adapter", d));
        }
        if self.host.left_over(&u.udid) {
            v.push(good("driver_return", crate::setup::LEFT_OVER));
        }
        v.push(match s.mode {
            Some(UsbMode::Control) => good("usb_mode", "control"),
            _ if s.wireless => good("usb_mode", "Apple's driver, with the picture over Wi-Fi"),
            _ if u.keep_apple.load(Relaxed) => bad("usb_mode", Error::new(Code::WrongUsbMode, "The phone is in `apple` USB mode, as an agent asked. `device` with `usb_mode` `control` brings the screen back"), None),
            _ => bad("usb_mode", Error::new(Code::WrongUsbMode, "The phone is on Apple's USB driver, so its screen can't be captured"), Some(SetupAction::Next)),
        });
        v
    }

    fn video(&self, u: &Arc<Unit>) -> Vec<Finding> {
        let has_video = self.host.scan().iter().any(|s| s.udid == u.udid && (s.wireless || s.mode == Some(UsbMode::Control)));
        if !has_video {
            return Vec::new();
        }
        let lost = |why: &str| bad("video", Error::new(Code::CaptureLost, why).user("Unlock the iPhone. If the picture stays away, unplug the cable and plug it in again"), None);
        let f = match u.picture(&|| false) {
            Ok(f) => f,
            // it says itself what is missing and what helps
            Err(e) if self.host.missing_file().is_some() => return vec![bad("video", e, None)],
            Err(e) => return vec![lost(if u.eyes.state() == VideoState::NoSignal { "The capture session is up but the phone sends no picture: it may be locked" } else { &e.detail })],
        };
        let mut v = vec![good("video", format!("{} x {}", f.planes().width, f.planes().height))];
        let says_locked = u.says_locked(Duration::ZERO);
        let black = u.eyes.state() == VideoState::Black;
        let looks_locked = !black && u.read(&f).is_ok_and(|l| vision::is_lock_screen(&l, f.planes().height));
        match lock(&u.asks).now() {
            Some(Question::Trust) => {
                let e = Error::new(Code::PhoneNotReady, "The iPhone shows the question \"Trust This Computer?\", so nothing is sent to it");
                v.push(bad("question", e.user("Answer the question on the iPhone: tap Trust, and enter the passcode if it asks"), None));
            }
            Some(Question::Other) => v.push(Finding { check: Check { name: "question".into(), ok: Some(false), detail: "A question seems to cover the iPhone's screen".into() }, cause: None }),
            None => {}
        }
        // the phone's own word beats what a screen looks like
        let locked = says_locked.unwrap_or(looks_locked);
        if let Some(l) = u.known_facts().and_then(|f| f.language).filter(|l| !self.host.reads(l)) {
            let detail = format!("The phone is set to '{l}', and Windows has no text recognition for it: labels may not be found. Add that language in the PC's Settings > Time & language");
            v.push(Finding { check: Check { name: "text_recognition".into(), ok: Some(false), detail }, cause: None });
        }
        v.push(if locked {
            bad("unlocked", Error::new(Code::PhoneLocked, "The phone is locked").user("Unlock the iPhone"), None)
        } else if black {
            bad("unlocked", crate::unit::protected(), None)
        } else if says_locked.is_none() {
            bad("unlocked", u.no_word(), None)
        } else {
            good("unlocked", "The phone is unlocked")
        });
        v
    }

    fn bluetooth(&self, u: &Arc<Unit>) -> Vec<Finding> {
        let no = |why: &str, what: &str| bad("bluetooth", Error::new(Code::BluetoothUnavailable, why).user(what), None);
        let mut v = vec![match self.host.radio_seen() {
            None => open("bluetooth", "Windows doesn't say whether it is on"),
            Some(Radio::On) => good("bluetooth", "On"),
            Some(Radio::Off) => no("Bluetooth is off on this PC", "Turn on Bluetooth in the PC's Settings"),
            Some(Radio::Missing) => no("This PC has no Bluetooth adapter", "Plug in a USB Bluetooth adapter"),
            Some(Radio::NoPeripheral) => no("This PC's Bluetooth adapter can't act as a keyboard: it lacks the LE peripheral role", "Plug in another USB Bluetooth adapter"),
        }];
        if v[0].cause.is_some() {
            return v;
        }
        let bonds = self.host.bonds();
        let Some(b) = self.host.link(&u.udid).filter(|l| l.verified).and_then(|l| bonds.into_iter().find(|b| b.id == l.bond)) else {
            v.push(bad("pairing", Error::new(Code::PhoneNotReady, "The phone is not paired with this PC over Bluetooth, or not matched to its pairing yet"), Some(SetupAction::Next)));
            return v;
        };
        v.push(good("pairing", "Paired"));
        v.push(match (b.listening, self.host.stale(&b.id)) {
            (_, Some(why)) => bad("input", Error::new(Code::BondStale, format!("The pairing is broken: {why}")), Some(SetupAction::Repair)),
            (true, _) => good("input", "The phone listens to the keyboard and pointer"),
            (false, _) => bad("input", Error::new(Code::BondStale, "The phone is paired but does not listen: its Bluetooth is off, or it forgot this PC"), Some(SetupAction::Repair)),
        });
        let m = u.mouse();
        let text = match m {
            Mouse::Taken => "iOS uses it: scrolls are exact",
            Mouse::Suspect => "iOS dropped it, and renewing the connection did not help. Taps work; scrolls are corrected by looking, which takes longer. `setup` with `repair` may help",
            Mouse::Unknown => "Not known until something was scrolled",
        };
        v.push(Finding { check: Check { name: "mouse".into(), ok: (m != Mouse::Unknown).then_some(m == Mouse::Taken), detail: text.into() }, cause: None });
        // sharing being off says nothing about the pairing, so it's never the cause
        let n = u.inbox().map_or(Tri::Unknown, |i| i.state());
        let text = match n {
            Tri::On => "On".into(),
            Tri::Off => format!("Off. Optional: Settings > Bluetooth > (i) next to \"{}\" > Share System Notifications", self.host.pc_name()),
            Tri::Unknown => "Not known yet".into(),
        };
        v.push(Finding { check: Check { name: "notifications".into(), ok: (n != Tri::Unknown).then_some(n == Tri::On), detail: text }, cause: None });
        v
    }

    /// Accepted reports with nothing on the screen: only moving the pointer tells.
    fn pointer(self: &Arc<Self>, ask: &Ask, u: &Arc<Unit>) -> Finding {
        if u.is_paused() {
            return bad("pointer", u.pause_said(), None);
        }
        let _lease = match u.take(ask.client, false, &self.trace) {
            Ok(l) => l,
            Err(e) => return open("pointer", format!("Not tested: {}", e.detail)),
        };
        for _ in 0..2 {
            match self.pointer_test(u, ask.cancelled) {
                Ok(Some(_)) => return good("pointer", "It moves on this phone's screen"),
                // a moving screen can hide it once
                Ok(None) => std::thread::sleep(Duration::from_millis(200)),
                // the user has it, or nobody knows: that says nothing about the pointer
                Err(e) if e.code == Code::Interrupted => return good("pointer", format!("Not tested: {}", e.detail)),
                Err(e) => return bad("pointer", e, None),
            }
        }
        if !lock(&u.setup).off() {
            let why = "The pointer could not be made out: a question covers the screen, or the screen moves too much";
            return bad("pointer", Error::new(Code::PhoneNotReady, why).user("Close any question on the iPhone and leave it on the Home Screen"), Some(SetupAction::Next));
        }
        let ios = self.stand(u, &self.host.scan()).info.ios;
        if crate::setup::too_old(&ios) {
            return bad("pointer", Error::new(Code::PhoneNotReady, crate::setup::old_ios(&ios)), None);
        }
        let e = Error::new(Code::AssistivetouchOff, "The phone takes our input but shows no pointer: AssistiveTouch is off").user("On the iPhone, open Settings > Accessibility > Touch > AssistiveTouch and turn it on");
        bad("pointer", e, Some(SetupAction::Next))
    }
}
