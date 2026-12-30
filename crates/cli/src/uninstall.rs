//! `iphone-mcp uninstall`: undoes what this program changed on the PC. Windows may finish it only at a restart.

use std::path::PathBuf;

use crate::release;

/// What it touches, so the order can be tested without touching anything.
trait Pc {
    /// Ends the background process, if there is one, after its last action.
    fn stop_observer(&self) -> Result<(), String>;
    /// Turns off what this PC turned on on its phones, and says what became of it. It needs the driver, so it goes first, and
    /// it never waits for long for a phone that isn't there.
    fn give_back(&self) -> Vec<String>;
    /// Something is left that only an administrator can undo.
    fn needs_admin(&self) -> bool;
    /// Driver, certificate and firewall rule. What to tell the user about it.
    fn restore(&self) -> Result<String, String>;
    fn remove_dll(&self) -> Result<(), String>;
    /// Per-user folders: pair records, phone links, logs.
    fn folders(&self) -> Vec<PathBuf>;
}

struct Real;

impl Pc for Real {
    fn stop_observer(&self) -> Result<(), String> {
        crate::remote::off()?;
        release::stop_observer("uninstall")?;
        // the keys first, whatever becomes of the rest
        crate::remote::forget();
        // what a version from before has kept says what to undo on the phone, and it may never have been brought over
        let _ = crate::takeover::settled();
        Ok(())
    }

    fn give_back(&self) -> Vec<String> {
        observer::give_switches_back()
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
    // also when the rest is declined: the next try has nothing more to say of it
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
        Err(e) => {
            eprintln!("Not finished: {e}\nRemote access, if you had it on, may be off by now and its key deleted: `iphone-mcp remote status` tells.\nRun `iphone-mcp uninstall` again to continue.");
            1
        }
    }
}

/// For whoever reads the terminal, and for the uninstaller, which shows the file at its end.
fn tell(lines: &[String], left: Option<&str>) {
    use std::io::Write;
    lines.iter().for_each(|l| println!("{l}"));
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

/// The driver first: if that is declined, nothing else is lost and a second run can finish. `said`: what became of the phone's
/// own settings, to be told also when the rest fails.
fn undo(pc: &dyn Pc, said: &mut Vec<String>) -> Result<String, String> {
    pc.stop_observer()?;
    said.extend(pc.give_back());
    let note = if pc.needs_admin() { pc.restore()? } else { String::new() };
    pc.remove_dll()?;
    for d in pc.folders() {
        match std::fs::remove_dir_all(&d) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("{}: {e}", d.display())),
            _ => {}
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
        fn needs_admin(&self) -> bool {
            self.changed
        }
        fn restore(&self) -> Result<String, String> {
            self.did.borrow_mut().push("driver");
            self.driver.clone().map(|()| "note".into())
        }
        fn remove_dll(&self) -> Result<(), String> {
            Ok(())
        }
        fn folders(&self) -> Vec<PathBuf> {
            vec![self.dir.clone(), self.dir.join("not there")]
        }
    }

    fn fake(name: &str, changed: bool, driver: Result<(), String>) -> Fake {
        let dir = std::env::temp_dir().join(format!("iphone-mcp-uninstall-{name}-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("pair")).unwrap();
        std::fs::write(dir.join("pair").join("x.bin"), b"x").unwrap();
        Fake { did: RefCell::default(), driver, changed, dir }
    }

    #[test]
    fn everything_goes_and_twice_is_fine() {
        let f = fake("all", true, Ok(()));
        assert_eq!(undo(&f, &mut Vec::new()).unwrap(), "note");
        assert!(!f.dir.exists());
        undo(&f, &mut Vec::new()).unwrap();
        assert_eq!(*f.did.borrow(), ["stop", "switches", "driver", "stop", "switches", "driver"]);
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
        tell(&["You had stopped it".into()], Some(name));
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
        assert!(f.dir.exists());
        std::fs::remove_dir_all(&f.dir).unwrap();
    }

    #[test]
    fn no_prompt_when_the_driver_was_never_touched() {
        let f = fake("clean", false, Err("asked".into()));
        undo(&f, &mut Vec::new()).unwrap();
        assert_eq!(*f.did.borrow(), ["stop", "switches"]);
    }
}
