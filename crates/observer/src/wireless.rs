//! Mirroring over Wi-Fi: only by the user's choice, and never beside capture over the cable.
//!
//! Only the user chooses this PC under Screen Mirroring, also after a lock ended it. Without a picture nobody sees what
//! that list holds by then, and a tap on the wrong row shows the phone's screen on somebody else's TV.

use std::sync::Arc;

use proto::*;

use crate::{Ask, Core, lock};

/// Never without a word, also when Windows had no reason to ask.
const RULE: &str = "A rule was added to Windows Firewall: iPhones on private networks can reach iphone-mcp on this PC. Tell the user. `iphone-mcp uninstall` removes it";

impl Core {
    pub(crate) fn go_wireless(self: &Arc<Self>, ask: &Ask, named: Option<&str>, confirm: bool) -> Result<SetupResult> {
        let Some(w) = self.host.wireless() else {
            return Err(Error::new(Code::NotPermitted, "Mirroring over Wi-Fi is switched off in this installation: use a cable"));
        };
        if w.running {
            if confirm {
                self.host.pair_wireless();
            }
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
            let step = format!("The iPhone can show its screen to this PC over the same Wi-Fi, with Control Center > Screen Mirroring. That is only for a network whose members the user trusts: the picture is encrypted, but somebody who gets in between the iPhone and this PC could hold it back.{firewall}{services} Ask the user if that is all right, then call `setup` with action `wireless` and `confirm: true`.");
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
}
