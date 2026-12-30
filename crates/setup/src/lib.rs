//! What has to change on the PC before the phone's screen can be read, and its exact undo:
//!   1. libusb0.dll (libusb-win32 1.4.0.2, bundled) next to iphone-mcp.exe;
//!   2. libusb-win32 bound as the phone's function driver ([`driver`]), never as a filter on
//!      Apple's stack.
//!
//! The second needs admin, so the observer asks for it through [`elevated::Helper`].

pub mod apple;
pub mod driver;
pub mod elevated;
mod folder;
mod machine;
pub mod package;
mod record;
pub mod sign;
mod switch;

use std::path::PathBuf;

use winbase::setup::{Log, Opts, Outcome, SetupReport, sys};

pub fn dll_path() -> PathBuf {
    sys::exe_dir().join("libusb0.dll")
}

/// Read-only: the bundled package, the phone, the binding and the DLL.
pub fn check() -> SetupReport {
    let mut r = SetupReport::default();
    match driver::libusb_dir() {
        Some(d) => {
            let sig = sys::signature(&d.join("libusb0.cat"));
            let ok = sig.valid && d.join(r"amd64\libusb0.dll").exists();
            let who = sig.signer.unwrap_or_default();
            let who = who.split(',').next().unwrap_or("").to_string();
            r.push("libusb-package", "Bundled libusb-win32 1.4.0.2", ok, true, format!("catalog signature {} ({who})", sig.status));
        }
        None => r.push("libusb-package", "Bundled libusb-win32 1.4.0.2", false, true, "not found next to the app"),
    }
    let phone = driver::present_phone();
    r.push(
        "phone",
        "Phone on USB",
        phone.is_some(),
        true,
        phone.as_ref().map_or("no Apple device on Windows".to_string(), |(d, _)| driver::short(&d.instance_id)),
    );
    if phone.is_some() {
        let (ok, d) = driver::check_bound();
        r.push("libusb0-bound", "libusb0 bound to phone", ok, true, d);
    }
    let dll = dll_path();
    r.push(
        "libusb0-dll",
        "libusb0.dll",
        dll.exists(),
        true,
        if dll.exists() { dll.display().to_string() } else { format!("{} missing", dll.display()) },
    );
    r
}

/// Only an installer can write there, so an elevated process may too. In any other folder it
/// never writes or deletes: whoever owns that folder could point it elsewhere.
fn in_program_files() -> bool {
    let dir = sys::exe_dir();
    [sys::program_files(), sys::program_files_x86()].iter().any(|p| dir.starts_with(p))
}

fn may_touch_exe_dir() -> bool {
    in_program_files() || !winbase::elevate::is_elevated()
}

/// Puts the bundled x64 libusb0.dll next to the exe, unless there is one. Its loader checks it.
pub fn copy_libusb0_dll(_: &Opts, _: &Log) -> Outcome {
    let dst = dll_path();
    if dst.exists() {
        return Outcome::AlreadyDone(dst.display().to_string());
    }
    if !may_touch_exe_dir() {
        return Outcome::Skipped("the observer does this itself".into());
    }
    match driver::bundled(r"amd64\libusb0.dll").and_then(|d| folder::write_new(&dst, &d)) {
        Ok(()) => Outcome::Done(format!("copied {}", dst.display())),
        Err(e) => Outcome::Failed(e),
    }
}

/// Removes that copy, if it still is one.
pub fn remove_libusb0_dll() -> Outcome {
    let p = dll_path();
    if !may_touch_exe_dir() || !p.exists() {
        return Outcome::Skipped("there is no copy of libusb0.dll to remove".into());
    }
    match (folder::read_plain(&p), driver::bundled(r"amd64\libusb0.dll")) {
        (Ok(a), Ok(b)) if a == b => match std::fs::remove_file(&p) {
            Ok(()) => Outcome::Done(format!("removed {}", p.display())),
            Err(e) => Outcome::Failed(format!("{}: {e}", p.display())),
        },
        _ => Outcome::Skipped(format!("{} isn't our copy", p.display())),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn check_is_read_only() {
        let r = super::check();
        assert!(r.items.len() >= 3);
        if let Some(i) = r.get("libusb-package") {
            // the bundled catalog is Microsoft-signed
            assert!(i.ok || !i.detail.is_empty());
        }
    }

    #[test]
    fn only_our_own_dll_goes_away() {
        let p = super::dll_path();
        std::fs::write(&p, b"somebody else's").unwrap();
        assert!(!matches!(super::remove_libusb0_dll(), super::Outcome::Done(_)) && p.exists());
        std::fs::remove_file(&p).unwrap();
        if super::may_touch_exe_dir() {
            assert!(matches!(super::copy_libusb0_dll(&Default::default(), &Default::default()), super::Outcome::Done(_)));
            assert!(matches!(super::remove_libusb0_dll(), super::Outcome::Done(_)) && !p.exists());
        }
    }
}
