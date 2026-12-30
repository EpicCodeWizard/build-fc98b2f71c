//! `iphone-mcp uninstall`: undoes what this program changed on the PC. Windows may finish it only at a restart.

use std::path::PathBuf;

use crate::release;

/// What it touches, so the order can be tested without touching anything.
trait Pc {
    /// Turns remote access off and ends the background process, if there is one, after its last action. Deletes nothing.
    fn stop_observer(&self) -> Result<(), String>;
    /// Turns off what this PC turned on on its phones, and says what became of it. It needs the driver, so it goes first, and
    /// it never waits for long for a phone that isn't there.
    fn give_back(&self) -> Vec<String>;
    /// An iPhone is plugged in and on our driver. Taking the driver away now would make it a network adapter. An error: nobody can
    /// tell, so the driver stays.
    fn plugged(&self) -> Result<bool, String>;
    /// Something is left that only an administrator can undo.
    fn needs_admin(&self) -> bool;
    /// Driver, certificate and firewall rule. What to tell the user about it.
    fn restore(&self) -> Result<String, String>;
    /// Deletes the keys of remote access. Without them its name at the relay is taken for good, and nobody can give it up.
    fn forget_remote(&self);
    fn remove_dll(&self) -> Result<(), String>;
    /// Per-user folders: pair records, phone links, logs.
    fn folders(&self) -> Vec<PathBuf>;
}

struct Real;

impl Pc for Real {
    fn stop_observer(&self) -> Result<(), String> {
        crate::remote::off()?;
        release::stop_observer("uninstall")?;
        // what a version from before has kept says what to undo on the phone, and it may never have been brought over
        let _ = crate::takeover::settled();
        Ok(())
    }

    fn give_back(&self) -> Vec<String> {
        observer::give_switches_back()
    }

    fn plugged(&self) -> Result<bool, String> {
        setup::driver::ours_plugged_in()
    }

    fn needs_admin(&self) -> bool {
        let certificate = setup::sign::ours_in_store(setup::sign::Scope::Machine, "Root").is_ok_and(|c| !c.is_empty());
        let rule = std::env::current_exe().is_ok_and(|e| airplay::firewall::exists(&e) || winbase::before::exe_before(&e).is_some_and(|b| airplay::firewall::exists(&b)));
        certificate || rule || winbase::setup::sys::program_data().join("iphone-mcp").exists()
    }

    fn restore(&self) -> Result<String, String> {
        println!("Windows asks for permission once, to put Apple's USB driver back and remove the signing certificate and firewall rule.");
        setup::elevated::Helper::new().restore().map_err(|e| e.detail)
    }

    fn forget_remote(&self) {
        crate::remote::forget();
    }

    fn remove_dll(&self) -> Result<(), String> {
        let r = setup::remove_libusb0_dll();
        if r.failed() { Err(r.message().into()) } else { Ok(()) }
    }

    fn folders(&self) -> Vec<PathBuf> {
        use winbase::setup::sys::{app_data, local_app_data};
        let names = || [Some(winbase::before::NAME), winbase::before::name()].into_iter().flatten();
        let ours = [local_app_data(), app_data()].into_iter().flatten().flat_map(|d| names().map(move |n| d.join(n)));
        ours.chain(strays()).collect()
    }
}

/// What earlier versions left in the storage of a packaged client, as Claude Desktop is one.
pub fn strays() -> Vec<PathBuf> {
    let Some(d) = winbase::setup::sys::local_app_data() else { return Vec::new() };
    [Some(winbase::before::NAME), winbase::before::name()].into_iter().flatten().flat_map(|n| winbase::package::strays(&d, n)).collect()
}

/// Exit code: the iPhone has to be unplugged first. The uninstaller waits for that.
const UNPLUG: i32 = 5;

/// Why the undo ended before the driver was touched, or while it was.
#[derive(Debug, PartialEq)]
enum Stop {
    Plugged,
    Failed(String),
}

/// `left`: a file for what the user still has to know, as Windows Settings runs this without a window.
pub fn run(yes: bool, left: Option<&str>) -> i32 {
    if winbase::instance::active() {
        eprintln!("a test copy has nothing of its own to uninstall");
        return 2;
    }
    if winbase::package::redirected().is_some() {
        eprintln!("This runs in an app package, where it can't see all of its files. Uninstall from an ordinary terminal, or in Windows Settings > Apps.");
        return 2;
    }
    if !yes && !agreed(&strays()) {
        println!("Nothing was changed.");
        return 2;
    }
    println!("{}", release::NETWORK);
    // the folder with the note of a pause goes
    let held = pipe::hold::Hold::ours().map_or((false, false), |h| (h.is_off(), h.is_paused()));
    println!("Ending the background process. If the iPhone doesn't answer, this can take half a minute.");
    let mut said = Vec::new();
    let done = undo(&Real, &mut said);
    // also when the rest is declined: the next try has nothing more to say of it. Of folders only where they stay
    tell(&said, left);
    match done {
        Ok(note) => {
            if !note.is_empty() {
                println!("{note}");
            }
            let mut say = Vec::new();
            say.extend(pipe::hold::Hold::ours().and_then(|h| lift(&h, held)));
            if let Err(f) = crate::takeover::clear_the_program(true) {
                say.push(format!("A file of an earlier version is still in use: delete {} after a restart", f[0].parent().unwrap_or(&f[0]).display()));
            }
            tell(&say, left);
            println!(
                "Done. Removed: iphone-mcp's USB driver, signing certificate and firewall rule, and its data on this PC (pair\n\
                 records, links, logs). If Windows still holds the USB driver, it goes with the next restart.\n\
                 Two things are left to you:\n\
                 - The Bluetooth pairing: Windows Settings > Bluetooth & devices > your iPhone > Remove device,\n\
                 \x20 and on the iPhone Settings > Bluetooth > (i) next to this PC > Forget This Device.\n\
                 - The entry in your MCP client's configuration, and this exe:\n\
                 \x20 claude mcp remove iphone"
            );
            0
        }
        Err(Stop::Plugged) => {
            eprintln!("Unplug the iPhone, then run `iphone-mcp uninstall` again. It is still on iphone-mcp's USB driver: back on Apple's while it is plugged in, Windows could use its internet connection. The program, its data and its keys are still there. Remote access, if you had it on, is off now.");
            UNPLUG
        }
        Err(Stop::Failed(e)) => {
            eprintln!("Not finished: {e}\nRemote access, if you had it on, may be off by now: `iphone-mcp remote status` tells.\nRun `iphone-mcp uninstall` again to continue.");
            1
        }
    }
}

/// Tried for 3 s: a virus scanner holds a file for a moment, and with the program gone nobody tries it again.
fn gone(d: &std::path::Path) -> std::io::Result<()> {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        match std::fs::remove_dir_all(d) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                if std::time::Instant::now() >= end {
                    return Err(e);
                }
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            _ => return Ok(()),
        }
    }
}

/// For whoever reads the terminal, and for the uninstaller, which shows the file at its end.
fn tell(lines: &[String], left: Option<&str>) {
    use std::io::Write;
    lines.iter().for_each(|l| println!("{l}"));
    // a second try, once the phone is unplugged, can find the same again
    let known = left.and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
    let lines: Vec<_> = lines.iter().filter(|l| !known.contains(l.as_str())).collect();
    let file = left.filter(|_| !lines.is_empty()).and_then(|f| std::fs::OpenOptions::new().create(true).append(true).open(f).ok());
    if let Some(mut f) = file {
        // nothing else depends on it
        let _ = lines.iter().try_for_each(|l| write!(f, "{l}.\r\n\r\n"));
    }
}

/// An uninstall must not be a way around the user's stop or pause. It isn't refused, as Windows Settings runs it without a
/// terminal: they just stay in force, should this program ever run again.
fn lift(h: &pipe::hold::Hold, (off, paused): (bool, bool)) -> Option<String> {
    if !off && !paused {
        return None;
    }
    if crate::person::agrees("also forget that you stopped or paused it", "uninstall").is_ok() {
        h.turn_on();
        let _ = h.pause(false);
        return None;
    }
    if paused {
        let _ = h.pause(true);
    }
    Some(format!("You had {} iphone-mcp. That stays in force, should it be installed again: `iphone-mcp {}` ends it", if off { "stopped" } else { "paused" }, if off { "start" } else { "resume" }))
}

fn question(strays: &[PathBuf]) -> String {
    let mut q = "This stops iphone-mcp, puts Apple's USB driver back, and deletes its certificate, pair records and settings.".to_string();
    if !strays.is_empty() {
        q += "\nIt also deletes what an earlier version kept in the private storage of another app:";
        strays.iter().for_each(|d| q += &format!("\n  {}", d.display()));
    }
    q + "\nContinue? [y/N] "
}

fn agreed(strays: &[PathBuf]) -> bool {
    use std::io::Write;
    print!("{}", question(strays));
    let _ = std::io::stdout().flush();
    let mut l = String::new();
    let _ = std::io::stdin().read_line(&mut l);
    matches!(l.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// The driver before the data and the keys: if that is declined, or the phone stays plugged in, nothing is deleted and a second run
/// can finish. The phone's settings need the cable, and the driver goes only once it is unplugged: on Apple's it is
/// a network adapter, and Windows may go online through it.
/// Once the driver is gone nothing ends this any more: what can't be deleted is told, and the rest still goes.
/// `said`: what the user has to know, also when this fails.
fn undo(pc: &dyn Pc, said: &mut Vec<String>) -> Result<String, Stop> {
    pc.stop_observer().map_err(Stop::Failed)?;
    said.extend(pc.give_back());
    let mut note = String::new();
    if pc.needs_admin() {
        if pc.plugged().map_err(Stop::Failed)? {
            return Err(Stop::Plugged);
        }
        // plugged in while Windows asked: the helper leaves the driver alone then
        note = pc.restore().map_err(|e| if pc.plugged() == Ok(true) { Stop::Plugged } else { Stop::Failed(e) })?;
    }
    pc.forget_remote();
    // this very process may have it loaded, for the phone's settings. The installer removes it with its folder
    if let Err(e) = pc.remove_dll() {
        println!("libusb0.dll stays beside the program: {e}");
    }
    for d in pc.folders() {
        if let Err(e) = gone(&d) {
            said.push(format!("Not all of iphone-mcp's data could be deleted, perhaps because a program has it open ({e}). It holds what makes your iPhone trust this PC. Delete this folder yourself: {}", d.display()));
        }
    }
    Ok(note)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct Fake {
        did: RefCell<Vec<&'static str>>,
        driver: Result<(), String>,
        dll: Result<(), String>,
        /// Whether the phone is plugged in, asked before and after the driver.
        cable: RefCell<Vec<Result<bool, String>>>,
        changed: bool,
        dir: PathBuf,
    }

    impl Pc for Fake {
        fn stop_observer(&self) -> Result<(), String> {
            self.did.borrow_mut().push("stop");
            Ok(())
        }
        fn give_back(&self) -> Vec<String> {
            assert!(self.dir.exists() || self.did.borrow().contains(&"driver"), "the note of whose switch it is goes with the folder");
            self.did.borrow_mut().push("switches");
            vec!["AssistiveTouch is off again".into()]
        }
        fn plugged(&self) -> Result<bool, String> {
            self.cable.borrow_mut().pop().unwrap_or(Ok(false))
        }
        fn needs_admin(&self) -> bool {
            self.changed
        }
        fn restore(&self) -> Result<String, String> {
            self.did.borrow_mut().push("driver");
            self.driver.clone().map(|()| "note".into())
        }
        fn forget_remote(&self) {
            self.did.borrow_mut().push("keys");
        }
        fn remove_dll(&self) -> Result<(), String> {
            self.dll.clone()
        }
        fn folders(&self) -> Vec<PathBuf> {
            vec![self.dir.clone(), self.dir.join("not there")]
        }
    }

    fn fake(name: &str, changed: bool, driver: Result<(), String>) -> Fake {
        let dir = std::env::temp_dir().join(format!("iphone-mcp-uninstall-{name}-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("pair")).unwrap();
        std::fs::write(dir.join("pair").join("x.bin"), b"x").unwrap();
        Fake { did: RefCell::default(), driver, dll: Ok(()), cable: RefCell::default(), changed, dir }
    }

    #[test]
    fn everything_goes_and_twice_is_fine() {
        let f = fake("all", true, Ok(()));
        assert_eq!(undo(&f, &mut Vec::new()).unwrap(), "note");
        assert!(!f.dir.exists());
        undo(&f, &mut Vec::new()).unwrap();
        assert_eq!(*f.did.borrow(), ["stop", "switches", "driver", "keys", "stop", "switches", "driver", "keys"]);
    }

    #[test]
    fn a_stop_or_a_pause_outlives_an_uninstall_by_an_agent() {
        // no terminal here, as in an agent's shell
        let copy = pipe::win::random_token();
        let h = pipe::hold::Hold::of(Some(&copy)).unwrap();
        h.turn_off().unwrap();
        assert!(lift(&h, (true, true)).unwrap().contains("stays in force"));
        assert!(h.is_off() && h.is_paused(), "written anew after its folder went");
        h.turn_on();
        h.pause(false).unwrap();
        assert!(lift(&h, (false, false)).is_none());
        assert!(!h.is_off() && !h.is_paused());
    }

    #[test]
    fn what_is_left_to_do_reaches_the_uninstaller_over_two_tries() {
        let f = std::env::temp_dir().join(format!("iphone-mcp-left-{}.txt", pipe::win::random_token()));
        let name = f.to_str().unwrap();
        tell(&[], Some(name));
        assert!(!f.exists(), "an empty message would be shown");
        tell(&["AssistiveTouch is off again".into()], Some(name));
        tell(&["AssistiveTouch is off again".into(), "You had stopped it".into()], Some(name));
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "AssistiveTouch is off again.\r\n\r\nYou had stopped it.\r\n\r\n");
        std::fs::remove_file(f).unwrap();
    }

    #[test]
    fn it_says_what_else_it_deletes() {
        assert!(!question(&[]).contains("private storage"));
        let q = question(&[r"C:\P\Client\LocalCache\Local\iphone-mcp".into()]);
        assert!(q.contains("private storage") && q.contains(r"C:\P\Client\LocalCache\Local\iphone-mcp") && q.ends_with("[y/N] "));
    }

    #[test]
    fn a_declined_prompt_keeps_the_records() {
        let f = fake("declined", true, Err("declined".into()));
        let mut said = Vec::new();
        assert!(undo(&f, &mut said).is_err());
        assert_eq!(said, ["AssistiveTouch is off again"], "told although the rest failed");
        assert!(!f.did.borrow().contains(&"keys"));
        assert!(f.dir.exists());
        std::fs::remove_dir_all(&f.dir).unwrap();
    }

    /// On Apple's driver a plugged-in iPhone is a network adapter: the PC must never go online through it because of us.
    #[test]
    fn the_driver_never_goes_while_the_phone_is_plugged_in() {
        let f = fake("plugged", true, Ok(()));
        f.cable.borrow_mut().push(Ok(true));
        let mut said = Vec::new();
        assert_eq!(undo(&f, &mut said), Err(Stop::Plugged));
        assert_eq!((f.did.borrow().clone(), f.dir.exists()), (vec!["stop", "switches"], true), "its settings first, as they need the cable");
        assert_eq!(said, ["AssistiveTouch is off again"]);
        // unplugged by now
        undo(&f, &mut Vec::new()).unwrap();
        assert!(f.did.borrow().contains(&"driver") && !f.dir.exists());
        // plugged in again while Windows asked for permission, so the helper refused
        let f = fake("again", true, Err("an iPhone is plugged in".into()));
        f.cable.borrow_mut().extend([Ok(true), Ok(false)]);
        assert_eq!(undo(&f, &mut Vec::new()), Err(Stop::Plugged));
        assert!(!f.did.borrow().contains(&"keys"));
        std::fs::remove_dir_all(&f.dir).unwrap();
    }

    #[test]
    fn the_driver_stays_when_nobody_can_tell_whether_a_phone_is_plugged_in() {
        let f = fake("blind", true, Ok(()));
        f.cable.borrow_mut().push(Err("no list".into()));
        assert_eq!(undo(&f, &mut Vec::new()), Err(Stop::Failed("no list".into())));
        assert_eq!((f.did.borrow().clone(), f.dir.exists()), (vec!["stop", "switches"], true));
        std::fs::remove_dir_all(&f.dir).unwrap();
    }

    #[test]
    fn once_the_driver_is_gone_nothing_ends_it() {
        // this process holds the DLL itself, after it turned the phone's settings back
        let f = Fake { dll: Err("in use".into()), ..fake("dll", true, Ok(())) };
        assert_eq!(undo(&f, &mut Vec::new()).unwrap(), "note");
        assert!(!f.dir.exists());
        // a program has a file of ours open
        let f = fake("open", true, Ok(()));
        let file = f.dir.join("pair").join("x.bin");
        let held = std::os::windows::fs::OpenOptionsExt::share_mode(std::fs::OpenOptions::new().read(true), 1).open(&file).unwrap();
        let mut said = Vec::new();
        assert_eq!(undo(&f, &mut said).unwrap(), "note");
        assert!(said.iter().any(|s| s.contains("Delete this folder yourself") && s.contains(&f.dir.display().to_string())), "{said:?}");
        drop(held);
        std::fs::remove_dir_all(&f.dir).unwrap();
        // one that lets go in time
        let f = fake("soon", true, Ok(()));
        let held = std::os::windows::fs::OpenOptionsExt::share_mode(std::fs::OpenOptions::new().read(true), 1).open(f.dir.join("pair").join("x.bin")).unwrap();
        let t = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(500));
            drop(held);
        });
        let mut said = Vec::new();
        undo(&f, &mut said).unwrap();
        assert!(!f.dir.exists() && said == ["AssistiveTouch is off again"], "{said:?}");
        t.join().unwrap();
    }

    #[test]
    fn no_prompt_when_the_driver_was_never_touched() {
        let f = fake("clean", false, Err("asked".into()));
        undo(&f, &mut Vec::new()).unwrap();
        assert_eq!(*f.did.borrow(), ["stop", "switches", "keys"]);
    }
}
