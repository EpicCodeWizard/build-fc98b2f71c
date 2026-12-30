//! What the user decided on this PC outlives the process, and no agent's call undoes it.
//!
//! - `iphone-mcp stop` means off: until `iphone-mcp start`, or until the user signs out or Windows starts anew.
//! - `iphone-mcp pause` stays on until `iphone-mcp resume`.
//!
//! Written from outside of any app package; an MCP client inside of one can read all of it there.

use std::path::PathBuf;

use proto::{Code, Error};
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_OPTION_VOLATILE, RegCloseKey, RegCreateKeyExW, RegDeleteKeyW, RegOpenKeyExW};
use windows::core::PCWSTR;

use crate::win::wide;

const FOR_USER: &str = "the user has the phone";

/// Of this program, or of a side-by-side test copy.
pub struct Hold {
    paused: PathBuf,
    /// A volatile key: Windows keeps it in memory only, so it is gone when the PC restarts or the user signs out. No clock and
    /// no counter could tell that as surely.
    off: String,
}

impl Hold {
    pub fn of(copy: Option<&str>) -> Option<Hold> {
        let d = winbase::setup::sys::local_app_data()?.join("iphone-mcp");
        let c = copy.map(|c| format!("-{c}")).unwrap_or_default();
        Some(Hold { paused: d.join(format!("paused{c}.txt")), off: format!(r"Software\iphone-mcp-off{c}") })
    }

    pub fn ours() -> Option<Hold> {
        Hold::of(winbase::instance::id())
    }

    /// Only for the user's own `stop`: never for an update, or a newer build that takes over.
    pub fn turn_off(&self) -> windows::core::Result<()> {
        let mut k = HKEY::default();
        let name = wide(&self.off);
        // SAFETY: a terminated name and valid out pointers; the key is closed once.
        unsafe {
            RegCreateKeyExW(HKEY_CURRENT_USER, PCWSTR(name.as_ptr()), None, PCWSTR::null(), REG_OPTION_VOLATILE, KEY_WRITE, None, &mut k, None).ok()?;
            RegCloseKey(k).ok()
        }
    }

    pub fn is_off(&self) -> bool {
        let mut k = HKEY::default();
        let name = wide(&self.off);
        // SAFETY: as above.
        unsafe {
            let r = RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(name.as_ptr()), None, KEY_READ, &mut k);
            if r.is_ok() {
                let _ = RegCloseKey(k);
            }
            // there, but not for us to read: better off than against the user's word
            r != ERROR_FILE_NOT_FOUND
        }
    }

    /// The user's `start`, or an uninstall.
    pub fn turn_on(&self) {
        let name = wide(&self.off);
        // SAFETY: a terminated name.
        unsafe {
            let _ = RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(name.as_ptr()));
        }
    }

    pub fn pause(&self, on: bool) -> std::io::Result<()> {
        if on {
            if let Some(d) = self.paused.parent() {
                std::fs::create_dir_all(d)?;
            }
            return std::fs::write(&self.paused, "");
        }
        match std::fs::remove_file(&self.paused) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// Because the user took the phone in their own hands. A pause that is there already keeps its reason.
    pub fn pause_for_user(&self) -> std::io::Result<()> {
        if self.is_paused() {
            return Ok(());
        }
        self.pause(true)?;
        std::fs::write(&self.paused, FOR_USER)
    }

    pub fn is_for_user(&self) -> bool {
        std::fs::read_to_string(&self.paused).is_ok_and(|t| t == FOR_USER)
    }

    pub fn is_paused(&self) -> bool {
        self.paused.exists()
    }

    /// What to tell an agent whose call would start the process again.
    pub fn refusal(&self) -> Option<Error> {
        self.is_off().then(|| {
            let mut e = Error::new(Code::NotPermitted, "The user turned iphone-mcp off on this PC, and only they can turn it on again, with `iphone-mcp start`: don't go on");
            e.retryable = false;
            e.user("To use it again, run `iphone-mcp start` in a terminal")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Gone(Hold);

    impl Drop for Gone {
        fn drop(&mut self) {
            self.0.turn_on();
            let _ = self.0.pause(false);
        }
    }

    #[test]
    fn off_lasts_until_the_user_starts_it_or_windows_starts_anew() {
        let h = Gone(Hold::of(Some(&crate::win::random_token())).unwrap());
        assert!(!h.0.is_off() && h.0.refusal().is_none());
        h.0.turn_off().unwrap();
        h.0.turn_off().unwrap();
        let e = h.0.refusal().unwrap();
        assert!(h.0.is_off() && !e.retryable && e.detail.contains("turned iphone-mcp off") && e.detail.contains("iphone-mcp start"));
        // in memory only: Windows takes no lasting key below it
        let mut k = HKEY::default();
        let below = wide(&format!(r"{}\x", h.0.off));
        // SAFETY: a terminated name and a valid out pointer; nothing is opened, as this fails.
        let r = unsafe { RegCreateKeyExW(HKEY_CURRENT_USER, PCWSTR(below.as_ptr()), None, PCWSTR::null(), windows::Win32::System::Registry::REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut k, None) };
        assert_eq!(r, windows::Win32::Foundation::ERROR_CHILD_MUST_BE_VOLATILE);
        h.0.turn_on();
        assert!(!h.0.is_off() && h.0.refusal().is_none());
    }

    #[test]
    fn a_pause_is_not_off_and_a_start_does_not_end_it() {
        let h = Gone(Hold::of(Some(&crate::win::random_token())).unwrap());
        assert!(!h.0.is_paused());
        h.0.pause(true).unwrap();
        h.0.turn_on();
        assert!(h.0.is_paused() && h.0.refusal().is_none());
        h.0.pause_for_user().unwrap();
        assert!(h.0.is_paused() && !h.0.is_for_user(), "it was the user's own word before");
        h.0.pause(false).unwrap();
        h.0.pause_for_user().unwrap();
        assert!(h.0.is_paused() && h.0.is_for_user());
        h.0.pause(true).unwrap();
        assert!(!h.0.is_for_user(), "and now it is again");
        h.0.pause(false).unwrap();
        h.0.pause(false).unwrap();
        assert!(!h.0.is_paused());
    }
}
