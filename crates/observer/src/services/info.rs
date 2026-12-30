//! The phone itself: what it is, its USB mode, and its power.

use super::*;

/// How long after the phone went back to Apple's driver Windows may take to use its network. A guess.
const ADAPTER: Duration = Duration::from_secs(10);

/// By quarter turns.
const TURNS: [&str; 4] = ["portrait", "landscape", "upside_down", "landscape"];

const PROMPT: &str = "The switch needs Windows' administrator permission, once: it covers the way back too, for as long as iphone-mcp runs. Tell the user that Windows is about to ask, then call this again with `confirm: true`";

/// For the phone to say that it is locked, after it was told to sleep. A guess: not measured.
const ASLEEP: Duration = Duration::from_secs(5);

impl Core {
    pub(crate) fn device(&self, ask: &Ask, named: Option<&str>, cmd: DeviceCmd) -> Result<Answer> {
        let u = self.served(ask, named)?;
        let hold = || -> Result<_> {
            if u.is_paused() {
                return Err(u.pause_said());
            }
            let l = u.take(ask.client, false, &self.trace)?;
            self.poke();
            self.may_change(&u)?;
            Ok(l)
        };
        match cmd {
            DeviceCmd::Info { battery, ids, orientation } => {
                let usb = u.usb()?;
                let o = usb.overview()?;
                let mut missing = o.missing.clone();
                // whoever didn't ask for it needn't hear that it isn't there
                missing.retain(|m| orientation || *m != "orientation");
                let mut v = json!({
                    "name": o.name, "model": o.model, "ios": o.ios, "locked": o.locked, "percent": o.percent, "charging": o.charging, "plugged_in": o.plugged_in,
                    "free_bytes": o.free_bytes, "total_bytes": o.total_bytes, "language": o.language, "locale": o.locale, "hours_24": o.hours_24, "time_zone": o.time_zone, "time": o.time
                });
                if let Some(a) = o.available_bytes {
                    v["available_bytes"] = json!(a);
                    v["storage_note"] = json!("free_bytes is free right now. available_bytes is what iOS itself calls available, perhaps with what it can clear: not documented. The two can be far apart");
                }
                if let Some(h) = o.no_charge {
                    let at = o.percent.map(|p| format!(" at {p} %")).unwrap_or_default();
                    v["not_charging"] = json!(match h {
                        phone::NoCharge::Held => format!("plugged in, and held{at} by the phone itself for now (a charge limit or optimised charging). It isn't a fault of the cable or of this program"),
                        phone::NoCharge::Other(n) => format!("plugged in, but the phone doesn't charge. Its reason has the code {n}, whose meaning isn't known"),
                    });
                }
                if orientation {
                    v["orientation"] = json!(o.orientation.map(|q| TURNS[q as usize % 4]));
                }
                if ids {
                    (v["udid"], v["bluetooth_address"]) = (json!(o.udid), json!(o.bluetooth_address));
                }
                if battery {
                    match usb.battery_health() {
                        Ok(h) => v["battery"] = json!({ "cycles": h.cycles, "design_mah": h.design_mah, "full_mah": h.full_mah, "celsius": h.celsius, "millivolts": h.millivolts, "note": "Settings works out its percentage of health in another way" }),
                        Err(e) => {
                            missing.push("battery");
                            v["note"] = json!(e.detail);
                        }
                    }
                }
                if !missing.is_empty() {
                    v["missing"] = json!(missing);
                }
                answer(v)
            }
            DeviceCmd::Jobs | DeviceCmd::LastBatch => Err(Error::not_built("This")),
            DeviceCmd::Battery => {
                let b = u.usb()?.battery()?;
                answer(json!({ "percent": b.percent, "charging": b.charging }))
            }
            DeviceCmd::Storage => {
                let s = u.usb()?.storage()?;
                answer(json!({ "total_bytes": s.total, "free_bytes": s.free }))
            }
            DeviceCmd::Orientation => {
                let q = u.usb()?.orientation()? % 4;
                let name = TURNS[q as usize];
                answer(json!({ "quarter_turns": q, "name": name }))
            }
            DeviceCmd::UsbMode { mode, force, confirm } => {
                let _lease = hold()?;
                let _turn = u.my_turn(ask.cancelled)?;
                // the wait for it can be long, and the user may have said something meanwhile
                self.may_change(&u)?;
                if !self.host.admin_ready() && self.stand(&u, &self.host.scan()).info.usb_mode != Some(mode) {
                    if !confirm {
                        return Err(Error::new(Code::AdminRequired, PROMPT).user("Agree to the Windows administrator prompt"));
                    }
                    self.host.agree();
                }
                (ask.progress)(0.0, 1.0, "Switching the USB driver".into());
                self.switch_mode(&u, mode, force)?;
                // the agent's own choice of `apple` holds until it switches back
                u.keep_apple.store(mode == UsbMode::Apple, Relaxed);
                let mut a = json!({ "usb_mode": mode });
                if mode == UsbMode::Apple {
                    let net = if self.host.on_phone_internet(ADAPTER) { ON_PHONE_INTERNET } else { "Windows may use the iPhone's internet connection meanwhile: that is a Windows setting" };
                    a["note"] = json!(format!("iTunes and Apple Devices see the iPhone now, and nothing else here can control it. Switch back to `control` when the user is done. {net}"));
                }
                answer(a)
            }
            DeviceCmd::Reboot { confirm } => {
                self.agreed(ask, &u, confirm, "Rebooting closes everything on the phone", Deed::new(Act::Other, "Restart the iPhone"))?;
                let _lease = hold()?;
                u.usb()?.reboot()?;
                answer(json!({ "rebooting": true }))
            }
            DeviceCmd::ShutDown { confirm } => {
                self.agreed(ask, &u, confirm, "A phone that is shut down can only be turned on by hand", Deed::new(Act::Other, "Turn the iPhone off. It can only be turned on by hand"))?;
                let _lease = hold()?;
                u.usb()?.shut_down()?;
                answer(json!({ "shutting_down": true }))
            }
            DeviceCmd::Sleep => {
                let _lease = hold()?;
                u.usb()?.sleep()?;
                // the phone takes the order whether or not it follows it
                let end = Instant::now() + ASLEEP;
                let says = loop {
                    let s = u.says_locked(Duration::ZERO);
                    if s == Some(true) || Instant::now() >= end || (ask.cancelled)() {
                        break s;
                    }
                    std::thread::sleep(Duration::from_millis(200));
                };
                answer(match says {
                    Some(true) => json!({ "asleep": true, "note": "The phone says that it is locked. The user may have to unlock it" }),
                    Some(false) => json!({ "asleep": null, "note": "Not proven: the phone was told to sleep, and says that it isn't locked. Either it stays awake, or it has no passcode, as such a phone always says so" }),
                    None => json!({ "asleep": null, "note": "Not proven: the phone was told to sleep, and doesn't answer whether it is locked" }),
                })
            }
            DeviceCmd::PostNotification { name, confirm } => {
                self.agreed(ask, &u, confirm, "Apps and iOS can act on such a notification", Deed::new(Act::Other, format!("Post the system notification {name}")))?;
                self.may_change(&u)?;
                u.usb()?.post(&name)?;
                answer(json!({ "posted": name }))
            }
        }
    }
}
