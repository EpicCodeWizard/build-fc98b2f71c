//! The name this program had before, for whatever a version from that time left on the PC. Only here and in the places that
//! Windows or a phone know by the old name may it still stand.

use std::path::{Path, PathBuf};

pub const NAME: &str = "iphone-mcp";
/// Never changes.
pub const BEFORE: &str = "iphone-mcp";
/// For test copies only: they take this for the name from before.
const TEST: &str = "IPHONE_MCP_TEST_BEFORE";

/// None: there is no version with another name.
pub fn name() -> Option<&'static str> {
    static N: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    N.get_or_init(|| {
        let test = std::env::var(TEST).ok().filter(|v| crate::instance::active() && !v.is_empty() && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
        test.or_else(|| (BEFORE != NAME).then(|| BEFORE.to_owned()))
    })
    .as_deref()
}

/// Where this program keeps its data, and where the one from before did. `local`: `%LOCALAPPDATA%`.
pub fn folders(local: &Path) -> (PathBuf, Option<PathBuf>) {
    (local.join(NAME), name().map(|n| local.join(n)))
}

/// Says in the old program folder that the new version is installed, so that whoever is interrupted while clearing it, or finds a file
/// in use, can go on later. Nothing else may ever delete a program folder.
const REPLACED: &str = "replaced.txt";

/// The program folder of the version from before, beside that of this exe. Only one that really is: for an exe that somebody
/// put elsewhere there is none.
pub fn install(exe: &Path) -> Option<PathBuf> {
    beside(exe, NAME, name()?)
}

fn beside(exe: &Path, ours: &str, before: &str) -> Option<PathBuf> {
    let dir = exe.parent()?;
    let named = |p: &Path, n: &str| p.file_name().is_some_and(|f| f.eq_ignore_ascii_case(n));
    (named(dir, ours) && !ours.eq_ignore_ascii_case(before)).then(|| dir.with_file_name(before)).filter(|d| std::fs::symlink_metadata(d).is_ok_and(|m| m.is_dir()))
}

/// The exe of the version from before: Windows Firewall knows its rule by the path. It may be gone already.
pub fn exe_before(exe: &Path) -> Option<PathBuf> {
    let (dir, n) = (exe.parent()?, name()?);
    Some(dir.with_file_name(n).join(format!("{n}.exe")))
}

/// Deletes it, once the new version is installed as a whole. First of all its exe gets another name, which works while it runs:
/// from then on no client can start it. Ok: what is still there, in use by a client that runs. `asked`: by the installer. Else
/// only what an earlier call has begun is finished.
pub fn clear(dir: &Path, asked: bool) -> Vec<PathBuf> {
    let (mark, n) = (dir.join(REPLACED), dir.file_name().unwrap_or_default().to_string_lossy().into_owned());
    let exe = dir.join(format!("{n}.exe"));
    if !asked && !mark.exists() || asked && !exe.exists() && !mark.exists() {
        return Vec::new();
    }
    // without the mark nobody could finish it, and then it is better not begun
    if std::fs::write(&mark, "A newer version with another name is installed. This folder can be deleted.").is_err() {
        return vec![dir.into()];
    }
    if exe.exists() && !(1..100).any(|i| std::fs::rename(&exe, dir.join(format!("{n}.old-{i}.exe"))).is_ok()) {
        return vec![exe];
    }
    let mut left = Vec::new();
    empty(dir, &mark, &mut left);
    if left.is_empty() {
        let _ = std::fs::remove_file(&mark);
        let _ = std::fs::remove_dir(dir);
    }
    left
}

fn empty(dir: &Path, but: &Path, left: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p == but {
            continue;
        }
        match std::fs::symlink_metadata(&p) {
            Ok(m) if m.is_dir() => {
                empty(&p, but, left);
                let _ = std::fs::remove_dir(&p);
            }
            // a link goes, and not what it leads to
            _ if std::fs::remove_file(&p).is_ok() || std::fs::remove_dir(&p).is_ok() => {}
            _ => left.push(p),
        }
    }
}

/// Without these the phone would have to be trusted or paired anew, a blocked app would be open to the AI, or nobody would know
/// what was changed on the phone. The new version doesn't start as long as one of them can't be moved.
const NEEDED: [&str; 7] = ["pair", "links.json", "wireless.json", "airplay.bin", "phones.json", "apps.json", "usb-driver.txt"];

/// Moves the data of the version from before into our folder. Nothing is ever copied: of two records of the same trust one is
/// wrong. Everything goes in single renames, each of which is done or not done, so whatever cuts this off, the next call goes
/// on with the rest. What is in both places stays where it is, as ours is the newer one. No version may run meanwhile.
/// Ok: what is left of the old folder.
pub fn bring(ours: &Path, before: &Path) -> Result<Vec<PathBuf>, String> {
    // not through a link to somewhere else
    if !std::fs::symlink_metadata(before).is_ok_and(|m| m.is_dir()) {
        return Ok(Vec::new());
    }
    // test versions could store a passcode, and nothing may use it any more
    let _ = std::fs::remove_dir_all(before.join("passcode")).or_else(|_| std::fs::remove_file(before.join("passcode")));
    // an installer or a command can have made it, with nothing in it
    let _ = std::fs::remove_dir(ours);
    if !ours.exists() && moved(before, ours) {
        return Ok(Vec::new());
    }
    std::fs::create_dir_all(ours).map_err(|e| format!("{}: {e}", ours.display()))?;
    let mut left = Vec::new();
    merge(before, ours, &mut left);
    let stuck = |n: &str| left.iter().any(|l| l.strip_prefix(before).is_ok_and(|r| r.starts_with(n) && !ours.join(r).exists()));
    match NEEDED.iter().find(|n| stuck(n)) {
        Some(n) => Err(format!("{} can't be moved to {}: another program may have it open. Close it, or restart the PC, and try again", before.join(n).display(), ours.display())),
        None => Ok(left),
    }
}

/// A virus scanner can hold a file for a moment.
fn moved(from: &Path, to: &Path) -> bool {
    (0..10).any(|i| {
        if i > 0 {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        std::fs::rename(from, to).is_ok()
    })
}

fn merge(from: &Path, to: &Path, left: &mut Vec<PathBuf>) {
    let Ok(all) = std::fs::read_dir(from) else { return left.push(from.into()) };
    for e in all.flatten() {
        let (a, b) = (e.path(), to.join(e.file_name()));
        let folder = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
        if folder(&a) && folder(&b) {
            merge(&a, &b, left);
        } else if b.exists() {
            // the mark of a pause has nothing in it: there it is, and here it would come back after a `resume`
            let mark = e.file_name().to_string_lossy().starts_with("paused");
            if !mark || std::fs::remove_file(&a).is_err() {
                left.push(a);
            }
        } else if !moved(&a, &b) {
            left.push(a);
        }
    }
    let _ = std::fs::remove_dir(from);
}

#[cfg(test)]
mod tests {
    use super::{bring, merge};
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::{Path, PathBuf};

    /// Made-up folders with what a version from before leaves.
    struct Pc(PathBuf, PathBuf, PathBuf);

    impl Drop for Pc {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const FILES: [&str; 8] = [r"pair\a.bin", r"pair\b.bin", "links.json", "phones.json", "apps.json", r"logs\observer.log", "paused.txt", "notes.json"];

    fn pc(name: &str) -> Pc {
        let d = std::env::temp_dir().join(format!("iphone-mcp-before-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (new, old) = (d.join("new"), d.join("old"));
        for f in FILES {
            write(&old.join(f), &format!("old {f}"));
        }
        write(&old.join(r"passcode\x.bin"), "904172");
        Pc(d, new, old)
    }

    fn write(p: &Path, s: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, s).unwrap();
    }

    fn all_there(p: &Pc) {
        for f in FILES {
            assert_eq!(std::fs::read_to_string(p.1.join(f)).unwrap(), format!("old {f}"), "{f}");
        }
        assert!(!p.2.exists() && !p.1.join("passcode").exists());
    }

    #[test]
    fn everything_moves_also_into_an_empty_folder_and_the_passcode_goes() {
        for made in [false, true] {
            let p = pc(&format!("all-{made}"));
            if made {
                std::fs::create_dir_all(&p.1).unwrap();
            }
            assert!(bring(&p.1, &p.2).unwrap().is_empty());
            all_there(&p);
            assert!(bring(&p.1, &p.2).unwrap().is_empty(), "twice is fine");
            all_there(&p);
        }
    }

    /// As after a power cut: some of it has moved, in every order that there is.
    #[test]
    fn a_move_that_was_cut_off_goes_on() {
        for n in 0..FILES.len() {
            let p = pc(&format!("cut-{n}"));
            for f in &FILES[..n] {
                std::fs::create_dir_all(p.1.join(f).parent().unwrap()).unwrap();
                std::fs::rename(p.2.join(f), p.1.join(f)).unwrap();
            }
            assert!(bring(&p.1, &p.2).unwrap().is_empty(), "{n}");
            all_there(&p);
        }
    }

    #[test]
    fn a_file_that_is_held_stops_the_start_only_if_it_is_needed_and_the_next_try_ends_it() {
        for (f, needed) in [(r"pair\b.bin", true), ("apps.json", true), (r"logs\observer.log", false)] {
            let p = pc(&format!("held-{}", needed as u8 + f.len() as u8));
            // nobody else may move it
            let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(p.2.join(f)).unwrap();
            let r = bring(&p.1, &p.2);
            assert_eq!(r.is_err(), needed, "{f}: {r:?}");
            assert!(p.2.join(f).exists() && !p.1.join(f).exists(), "{f}: in one place, and only there");
            drop(held);
            assert!(bring(&p.1, &p.2).unwrap().is_empty());
            all_there(&p);
        }
    }

    #[test]
    fn what_is_newer_stays_and_the_old_one_is_named() {
        let p = pc("both");
        write(&p.1.join("notes.json"), "new");
        write(&p.1.join("paused.txt"), "");
        let left = bring(&p.1, &p.2).unwrap();
        assert_eq!(left, [p.2.join("notes.json")]);
        assert_eq!(std::fs::read_to_string(p.1.join("notes.json")).unwrap(), "new");
        assert!(!p.2.join("paused.txt").exists() && p.1.join("paused.txt").exists(), "or a pause would come back after its end");
    }

    fn installed(name: &str) -> (Pc, PathBuf, PathBuf) {
        let p = pc(name);
        let (old, new) = (p.0.join("Programs").join("was"), p.0.join("Programs").join("is"));
        for f in ["was.exe", "was.old-1.exe", "libusb0.dll", r"licenses\a.txt", "unins000.exe"] {
            write(&old.join(f), f);
        }
        write(&new.join("is.exe"), "x");
        (p, old, new)
    }

    #[test]
    fn the_old_program_folder_goes_and_nothing_else() {
        let (p, old, new) = installed("clear");
        assert_eq!(super::beside(&new.join("is.exe"), "is", "was"), Some(old.clone()));
        // an exe that somebody put elsewhere, one name for both, or no old folder
        write(&p.0.join("Programs").join("mine").join("is.exe"), "x");
        assert_eq!(super::beside(&p.0.join("Programs").join("mine").join("is.exe"), "is", "was"), None);
        assert_eq!(super::beside(&new.join("is.exe"), "is", "is"), None);
        assert!(super::clear(&old, false).is_empty() && old.join("was.exe").exists(), "nobody has asked for it");
        assert!(super::clear(&old, true).is_empty());
        assert!(!old.exists() && new.join("is.exe").exists() && p.2.join("links.json").exists());
        assert_eq!(super::beside(&new.join("is.exe"), "is", "was"), None);
        assert!(super::clear(&old, true).is_empty() && !old.exists(), "it isn't made again");
    }

    #[test]
    fn a_file_in_use_is_named_and_goes_with_the_next_start_but_the_old_exe_starts_no_more() {
        let (_p, old, _new) = installed("inuse");
        // a program that really runs: Windows lets nobody delete its exe, but everybody rename it
        std::fs::copy(crate::setup::sys::system_root().join("System32").join("ping.exe"), old.join("was.exe")).unwrap();
        let mut runs = std::process::Command::new(old.join("was.exe")).args(["-n", "60", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        let dll = std::fs::OpenOptions::new().read(true).share_mode(1).open(old.join("libusb0.dll")).unwrap();
        let left = super::clear(&old, true);
        let (starts, still) = (old.join("was.exe").exists(), runs.try_wait().unwrap().is_none());
        // unasked it finds the same in the way
        let again = super::clear(&old, false);
        let _ = (runs.kill(), runs.wait());
        drop(dll);
        assert!(still && !starts, "it runs on, and no client can start it: {left:?}");
        assert!(left.contains(&old.join("libusb0.dll")) && left.iter().any(|f| f.to_string_lossy().contains("was.old-")) && again.len() == left.len(), "{left:?} {again:?}");
        assert!(!old.join("unins000.exe").exists());
        // Windows can hold the exe for a moment after the process has ended
        let gone = (0..50).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(100));
            super::clear(&old, false).is_empty()
        });
        assert!(gone && !old.exists(), "the program finishes it, unasked");
    }

    /// Whatever cuts it off: the new version is whole, and what is left of the old one is finished later.
    #[test]
    fn a_clearing_that_was_cut_off_is_finished() {
        for n in 0..5 {
            let (_p, old, new) = installed(&format!("cutclear-{n}"));
            std::fs::write(old.join(super::REPLACED), "").unwrap();
            for f in ["was.exe", "was.old-1.exe", "libusb0.dll", r"licenses\a.txt", "unins000.exe"].iter().take(n) {
                std::fs::remove_file(old.join(f)).unwrap();
            }
            assert!(super::clear(&old, false).is_empty() && !old.exists() && new.join("is.exe").exists(), "{n}");
        }
    }

    #[test]
    fn a_folder_that_is_a_link_is_left_alone() {
        let p = pc("link");
        let mut left = Vec::new();
        merge(&p.0.join("nothing here"), &p.1, &mut left);
        assert_eq!(left.len(), 1);
        assert!(bring(&p.1, &p.0.join("nothing here")).unwrap().is_empty());
    }

    #[test]
    fn without_another_name_there_is_nothing_from_before() {
        if super::NAME == super::BEFORE && std::env::var(super::TEST).is_err() {
            assert_eq!(super::name(), None);
        }
    }
}
