//! What the user decided on this PC outlives the process, and no agent's call undoes it.
//!
//! - `iphone-mcp stop` means off: until `iphone-mcp start`, or until the user signs out or Windows starts anew.
//! - `iphone-mcp pause` stays on until `iphone-mcp resume`.
//!
//! A version from before the program's new name left the same two marks under the old one. They are read as if they were ours,
//! always, and never copied: an update that is cut off in the middle can't lose what the user said.
//!
//! Written from outside of any app package; an MCP client inside of one can read all of it there.

use std::path::{Path, PathBuf};

use proto::{Code, Error};
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, KEY_NOTIFY, KEY_READ, KEY_WRITE, REG_OPTION_VOLATILE, RegCloseKey, RegCreateKeyExW, RegDeleteKeyW, RegNotifyChangeKeyValue, RegOpenKeyExW, REG_NOTIFY_CHANGE_NAME};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
use windows::core::PCWSTR;

use crate::win::{Owned, wide};

const FOR_USER: &str = "the user has the phone";

/// Of this program, or of a side-by-side test copy.
pub struct Hold {
    paused: PathBuf,
    paused_before: Option<PathBuf>,
    /// Phones that are paused alone: a line for each, its id and its name.
    paused_ones: PathBuf,
    /// A volatile key: Windows keeps it in memory only, so it is gone when the PC restarts or the user signs out. No clock and
    /// no counter could tell that as surely.
    off: String,
    off_before: Option<String>,
}

impl Hold {
    pub fn of(copy: Option<&str>) -> Option<Hold> {
        let (ours, before) = winbase::before::folders(&winbase::setup::sys::local_app_data()?);
        Some(Hold::at(&ours, before.as_deref(), copy))
    }

    /// The folders of our data and of that from before. The marks in the registry are named after them.
    fn at(ours: &Path, before: Option<&Path>, copy: Option<&str>) -> Hold {
        let c = copy.map(|c| format!("-{c}")).unwrap_or_default();
        let paused = |d: &Path| d.join(format!("paused{c}.txt"));
        let off = |d: &Path| format!(r"Software\{}-off{c}", d.file_name().unwrap_or_default().to_string_lossy());
        Hold { paused_ones: ours.join(format!("paused-phones{c}.txt")), paused: paused(ours), paused_before: before.map(paused), off: off(ours), off_before: before.map(off) }
    }

    fn marks(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.off).chain(&self.off_before)
    }

    pub fn ours() -> Option<Hold> {
        Hold::of(winbase::instance::id())
    }

    /// Only for the user's own `stop`: never for an update, or a newer build that takes over. For both names, as a client can
    /// still start the version from before.
    pub fn turn_off(&self) -> windows::core::Result<()> {
        unmark(&self.after_step());
        self.marks().try_for_each(|m| mark(m))
    }

    /// The same for a `stop` that lets the running step finish: [`watch`](Hold::watch) doesn't cut that off. The command that says
    /// this tells the process itself, and calls [`step_is_over`](Hold::step_is_over) at its end.
    pub fn turn_off_after_step(&self) -> windows::core::Result<()> {
        mark(&self.after_step())?;
        self.marks().try_for_each(|m| mark(m))
    }

    pub fn step_is_over(&self) {
        unmark(&self.after_step());
    }

    fn after_step(&self) -> String {
        format!("{}-after-step", self.off)
    }

    /// Calls `f` once, as soon as the user's stop is written down, whoever wrote it. On a busy PC it takes seconds until the command
    /// that wrote it has also told the process. Ends with the process.
    pub fn watch(self, f: impl FnOnce() + Send + 'static) -> std::io::Result<()> {
        std::thread::Builder::new().name("stop mark".into()).spawn(move || {
            if self.wait_for_off().is_ok() {
                f();
            }
        })?;
        Ok(())
    }

    fn wait_for_off(&self) -> windows::core::Result<()> {
        let mut k = HKEY::default();
        // SAFETY: terminated names and valid out pointers. The key stays open as long as the thread waits, and is closed once.
        unsafe {
            let changed = Owned(CreateEventW(None, false, false, PCWSTR::null())?);
            RegOpenKeyExW(HKEY_CURRENT_USER, windows::core::w!("Software"), None, KEY_NOTIFY, &mut k).ok()?;
            let r = loop {
                // asked for first, and then looked: nothing that comes in between is missed
                if let Err(e) = RegNotifyChangeKeyValue(k, false, REG_NOTIFY_CHANGE_NAME, Some(changed.0), true).ok() {
                    break Err(e);
                }
                if self.is_off() && !marked(&self.after_step()) {
                    break Ok(());
                }
                WaitForSingleObject(changed.0, INFINITE);
            };
            let _ = RegCloseKey(k);
            r
        }
    }

    pub fn is_off(&self) -> bool {
        self.marks().any(|m| marked(m))
    }

    /// The user's `start`, or an uninstall.
    pub fn turn_on(&self) {
        unmark(&self.after_step());
        self.marks().for_each(|m| unmark(m));
    }

    pub fn pause(&self, on: bool) -> std::io::Result<()> {
        if on {
            // as long as its folder is there, a client can start the version from before
            if let Some(p) = self.paused_before.as_ref().filter(|p| p.parent().is_some_and(|d| d.is_dir())) {
                std::fs::write(p, "")?;
            }
            if let Some(d) = self.paused.parent() {
                std::fs::create_dir_all(d)?;
            }
            return std::fs::write(&self.paused, "");
        }
        self.paused_before.iter().chain([&self.paused]).try_for_each(|p| match std::fs::remove_file(p) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        })
    }

    /// The phones that are paused alone: id and name. One that wasn't found when it was written down has only a name.
    pub fn paused_phones(&self) -> Vec<(String, String)> {
        let t = std::fs::read_to_string(&self.paused_ones).unwrap_or_default();
        t.lines().filter_map(|l| l.split_once('\t')).map(|(id, name)| (id.into(), name.into())).collect()
    }

    /// As the background process wants them: the id, or the name of one that has none here.
    pub fn paused_names(&self) -> Vec<String> {
        self.paused_phones().into_iter().map(|(id, name)| if id.is_empty() { name } else { id }).collect()
    }

    pub fn pause_phone(&self, id: &str, name: &str, on: bool) -> std::io::Result<()> {
        let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ").trim().to_string();
        let (id, name) = (clean(id), clean(name));
        let mut all = self.paused_phones();
        all.retain(|p| !(!id.is_empty() && p.0.eq_ignore_ascii_case(&id) || p.1.eq_ignore_ascii_case(&name) && (p.0.is_empty() || id.is_empty())));
        if on {
            all.push((id, name));
        }
        if all.is_empty() {
            return match std::fs::remove_file(&self.paused_ones) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        if let Some(d) = self.paused_ones.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(&self.paused_ones, all.iter().map(|(id, name)| format!("{id}\t{name}\n")).collect::<String>())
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

    /// The old place first: the whole folder moves from there to ours, and looked for the other way round the mark could be missed
    /// at both.
    pub fn is_paused(&self) -> bool {
        self.paused_before.iter().chain([&self.paused]).any(|p| p.exists())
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

/// One mark in the registry, by its name.
pub fn mark(name: &str) -> windows::core::Result<()> {
    let mut k = HKEY::default();
    let name = wide(name);
    // SAFETY: a terminated name and valid out pointers; the key is closed once.
    unsafe {
        RegCreateKeyExW(HKEY_CURRENT_USER, PCWSTR(name.as_ptr()), None, PCWSTR::null(), REG_OPTION_VOLATILE, KEY_WRITE, None, &mut k, None).ok()?;
        RegCloseKey(k).ok()
    }
}

pub fn marked(name: &str) -> bool {
    let mut k = HKEY::default();
    let name = wide(name);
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

pub fn unmark(name: &str) {
    let name = wide(name);
    // SAFETY: a terminated name.
    unsafe {
        let _ = RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(name.as_ptr()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Gone(Hold);

    impl Drop for Gone {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0.paused_ones);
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
    fn a_stop_is_heard_as_soon_as_it_is_written_down() {
        let copy = crate::win::random_token();
        let of = || Hold::of(Some(&copy)).unwrap();
        let h = Gone(of());
        let heard = |h: Hold| {
            let (tx, rx) = std::sync::mpsc::channel();
            h.watch(move || tx.send(()).unwrap()).unwrap();
            rx
        };
        let (soon, long) = (std::time::Duration::from_millis(400), std::time::Duration::from_secs(20));
        let rx = heard(of());
        assert!(rx.recv_timeout(soon).is_err(), "nobody has said stop");
        // the step may finish: whoever said so tells the process
        h.0.turn_off_after_step().unwrap();
        assert!(h.0.is_off() && rx.recv_timeout(soon).is_err());
        // and then the user can't wait
        h.0.turn_off().unwrap();
        rx.recv_timeout(long).unwrap();
        // one that was there before
        heard(of()).recv_timeout(long).unwrap();
    }

    /// Two made-up names in a folder of the test: the version from before, and the one of now that knows of it.
    fn renamed() -> (PathBuf, Gone, Gone) {
        let t = crate::win::random_token();
        let d = std::env::temp_dir().join(format!("iphone-mcp-hold-{t}"));
        let (old, new) = (d.join(format!("old{t}")), d.join(format!("new{t}")));
        std::fs::create_dir_all(&old).unwrap();
        (d, Gone(Hold::at(&old, None, None)), Gone(Hold::at(&new, Some(&old), None)))
    }

    #[test]
    fn what_the_user_said_to_the_version_from_before_still_holds() {
        let (d, old, new) = renamed();
        assert!(!new.0.is_off() && !new.0.is_paused());
        old.0.turn_off().unwrap();
        old.0.pause(true).unwrap();
        assert!(new.0.is_off() && new.0.refusal().is_some() && new.0.is_paused());
        // and after its folder was moved, without anybody copying anything
        std::fs::rename(old.0.paused.parent().unwrap(), new.0.paused.parent().unwrap()).unwrap();
        assert!(new.0.is_paused());
        std::fs::create_dir_all(old.0.paused.parent().unwrap()).unwrap();
        old.0.pause(true).unwrap();
        // the user's own start and resume end it at both, or it would come back
        new.0.turn_on();
        new.0.pause(false).unwrap();
        assert!(!new.0.is_off() && !new.0.is_paused() && !old.0.is_off() && !old.0.is_paused());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_stop_or_pause_of_now_holds_for_the_version_from_before() {
        let (d, old, new) = renamed();
        new.0.turn_off().unwrap();
        new.0.pause(true).unwrap();
        assert!(old.0.is_off() && old.0.is_paused());
        new.0.pause(false).unwrap();
        // once its folder is gone nothing makes it again
        std::fs::remove_dir_all(old.0.paused.parent().unwrap()).unwrap();
        new.0.pause(true).unwrap();
        assert!(new.0.is_paused() && !old.0.paused.parent().unwrap().exists());
        std::fs::remove_dir_all(d).unwrap();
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
