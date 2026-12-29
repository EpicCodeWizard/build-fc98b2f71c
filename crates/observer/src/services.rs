//! The tools that need no screen: apps, device, logs, files, recording, notifications.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::{Duration, Instant};

use phone::FileEntry;
use pipe::Answer;
use proto::*;
use serde_json::json;

use crate::unit::Unit;
use crate::{Ask, Core, lock, paused};

mod apps;
mod files;
mod info;
mod logs;
mod notes;
mod record;

/// Counts a transfer, which a USB switch would break.
struct Busy<'a>(&'a AtomicU32);

impl<'a> Busy<'a> {
    fn new(u: &'a Unit) -> Busy<'a> {
        u.transfers.fetch_add(1, Relaxed);
        Busy(&u.transfers)
    }
}

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Relaxed);
    }
}

fn ask_first(confirm: bool, what: &str) -> Result<()> {
    if confirm {
        return Ok(());
    }
    Err(Error::new(Code::NotPermitted, format!("{what}: ask the user first, then call again with `confirm: true`")))
}

/// A place on this PC that a tool may write to or read from.
fn local(path: &str) -> Result<PathBuf> {
    let p = PathBuf::from(path);
    if p.is_absolute() { Ok(p) } else { Err(Error::new(Code::BadRequest, "Give the full path of the file on this PC")) }
}

fn entries(v: Vec<FileEntry>) -> serde_json::Value {
    v.into_iter().map(|e| json!({ "name": e.name, "dir": e.dir, "size": e.size, "modified": e.modified })).collect()
}

fn answer(v: serde_json::Value) -> Result<Answer> {
    Ok(Answer { body: v, images: Vec::new() })
}

pub(crate) const ON_PHONE_INTERNET: &str = "This PC uses the iPhone's internet connection now. That is a Windows setting, and iphone-mcp never changes it. If the user doesn't want it, they can unplug the iPhone or change it in Windows' network settings";

/// Of a date, from any fixed day on.
fn seconds([y, m, d, h, min, s]: [i64; 6]) -> i64 {
    // days of the civil calendar, the year beginning in March
    let (y, m) = if m > 2 { (y, m - 3) } else { (y - 1, m + 9) };
    let days = 365 * y + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) + (153 * m + 2) / 5 + d;
    ((days * 24 + h) * 60 + min) * 60 + s
}

impl Core {
    /// A phone that answers over USB: plugged in and trusted, in either mode.
    fn served(&self, ask: &Ask, named: Option<&str>) -> Result<Arc<Unit>> {
        let u = self.choose(ask.client.id, named)?;
        let seen = self.host.scan();
        if seen.iter().any(|s| s.udid == u.udid && !s.cable) {
            return u.usb().map(|_| u.clone());
        }
        let s = self.stand(&u, &seen);
        if s.info.state < PhoneState::Trusted && !matches!(s.step, Some(crate::setup::Step::Driver | crate::setup::Step::AppleMode)) {
            return Err(s.error());
        }
        Ok(u)
    }

    /// Changes the USB driver of this one phone, and goes back when that fails.
    pub(crate) fn switch_mode(&self, u: &Arc<Unit>, mode: UsbMode, force: bool) -> Result<()> {
        let Ok(_one) = u.switching.try_lock() else {
            return Err(Error::new(Code::UsbSwitchFailed, "Another USB switch of this phone is running"));
        };
        let now = || self.host.scan().into_iter().find(|s| s.udid == u.udid).and_then(|s| s.mode);
        if now() == Some(mode) {
            return Ok(());
        }
        if !force && (u.eyes.recording().is_some() || u.transfers.load(Relaxed) > 0) {
            return Err(Error::new(Code::NotPermitted, "A recording or file transfer is running: stop it, let it finish, or end it with `force: true`"));
        }
        if u.eyes.recording().is_some() {
            // what was recorded so far stays usable
            let _ = u.eyes.record_stop();
        }
        u.let_go();
        u.eyes.stop();
        let before = now();
        let Err(e) = self.host.set_mode(&u.udid, mode) else { return Ok(()) };
        if e.code == Code::AdminRequired {
            return Err(e);
        }
        if let Some(back) = before.filter(|b| now() != Some(*b)) {
            let _ = self.host.set_mode(&u.udid, back);
        }
        let at = match now() {
            Some(UsbMode::Control) => "in `control` mode",
            Some(UsbMode::Apple) => "in `apple` mode",
            None => "on neither driver: unplug it and plug it in again",
        };
        Err(Error::new(Code::UsbSwitchFailed, format!("The USB switch failed ({}). The phone is {at}", e.detail)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_paths_have_to_be_complete() {
        assert_eq!(local("a.txt").unwrap_err().code, Code::BadRequest);
        assert!(local(r"C:\temp\a.txt").is_ok());
    }
}
