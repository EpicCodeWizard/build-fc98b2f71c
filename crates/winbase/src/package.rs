//! Whether this process runs as part of an app package (MSIX), as when a packaged MCP client
//! starts it. Windows then puts new files under AppData into the package's own storage, where
//! nobody else sees them: same path, another file.
//!
//! No other spelling of the path helps, as the file system itself redirects it. Whoever writes
//! there has to run outside the package.

use std::path::{Path, PathBuf};

use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, HANDLE, WIN32_ERROR};
use windows::Win32::Storage::Packaging::Appx::{GetCurrentPackageFullName, GetPackageFullName};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, KF_FLAG_NO_PACKAGE_REDIRECTION, KF_FLAG_RETURN_FILTER_REDIRECTION_TARGET};

use crate::setup::sys::folder;

fn name(ask: impl Fn(&mut u32, Option<PWSTR>) -> WIN32_ERROR) -> Option<String> {
    let mut n = 0;
    if ask(&mut n, None) != ERROR_INSUFFICIENT_BUFFER {
        return None;
    }
    let mut b = vec![0u16; n as usize];
    (ask(&mut n, Some(PWSTR(b.as_mut_ptr()))) == ERROR_SUCCESS).then(|| crate::setup::sys::from_wide(&b))
}

/// The full name of the package this process belongs to.
pub fn identity() -> Option<String> {
    // SAFETY: the buffer has the length that goes with it.
    name(|n, b| unsafe { GetCurrentPackageFullName(n, b) })
}

/// The same for another process. `h` needs PROCESS_QUERY_LIMITED_INFORMATION.
pub fn identity_of(h: HANDLE) -> Option<String> {
    // SAFETY: as above; the caller keeps the handle open.
    name(|n, b| unsafe { GetPackageFullName(h, n, b) })
}

pub fn identity_of_pid(pid: u32) -> Option<String> {
    // SAFETY: the handle is closed below, once.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let r = identity_of(h);
        let _ = CloseHandle(h);
        r
    }
}

/// Where new files under `%LOCALAPPDATA%` really go, when that is somewhere else. A package may
/// also have this turned off.
pub fn redirected() -> Option<PathBuf> {
    identity()?;
    let ask = |flag| folder(&FOLDERID_LocalAppData, flag);
    differs(ask(KF_FLAG_NO_PACKAGE_REDIRECTION), ask(KF_FLAG_RETURN_FILTER_REDIRECTION_TARGET))
}

fn differs(shown: Option<PathBuf>, real: Option<PathBuf>) -> Option<PathBuf> {
    let real = real?;
    let same = shown.is_some_and(|s| s.as_os_str().eq_ignore_ascii_case(real.as_os_str()));
    (!same).then_some(real)
}

/// Folders called `ours` that earlier versions left in the storage of any package, seen from
/// outside. `local` is the real `%LOCALAPPDATA%`.
pub fn strays(local: &Path, ours: &str) -> Vec<PathBuf> {
    let Ok(all) = std::fs::read_dir(local.join("Packages")) else { return Vec::new() };
    let mut v: Vec<PathBuf> = all
        .flatten()
        .flat_map(|p| ["Local", "Roaming"].map(|d| p.path().join("LocalCache").join(d).join(ours)))
        // not through a link to somewhere else
        .filter(|d| std::fs::symlink_metadata(d).is_ok_and(|m| m.is_dir()))
        .collect();
    v.sort();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_takes_two_calls() {
        let full = "Client_1.2.3.0_x64__abc";
        let ask = |n: &mut u32, b: Option<PWSTR>| {
            let w = crate::setup::sys::wide(full);
            let Some(b) = b else {
                *n = w.len() as u32;
                return ERROR_INSUFFICIENT_BUFFER;
            };
            assert_eq!(*n as usize, w.len());
            // SAFETY: `name` made it as long as was asked for.
            unsafe { std::ptr::copy_nonoverlapping(w.as_ptr(), b.0, w.len()) };
            ERROR_SUCCESS
        };
        assert_eq!(name(ask).as_deref(), Some(full));
        assert_eq!(name(|_, _| windows::Win32::Foundation::APPMODEL_ERROR_NO_PACKAGE), None);
    }

    #[test]
    fn only_another_place_is_a_redirection() {
        let p = |s: &str| Some(PathBuf::from(s));
        assert_eq!(differs(p(r"C:\U\AppData\Local"), p(r"c:\u\appdata\local")), None);
        assert_eq!(differs(p(r"C:\U\AppData\Local"), None), None, "it can't be told");
        let private = p(r"C:\U\AppData\Local\Packages\X\LocalCache\Local");
        assert_eq!(differs(p(r"C:\U\AppData\Local"), private.clone()), private);
        assert_eq!(differs(None, private.clone()), private);
    }

    /// Also when `cargo test` itself runs in a package: the two have to agree.
    #[test]
    fn this_process_and_its_id_say_the_same() {
        assert_eq!(identity(), identity_of_pid(std::process::id()));
        assert!(identity().is_some() || redirected().is_none());
    }

    #[test]
    fn strays_are_found_in_every_package() {
        let t = std::env::temp_dir().join(format!("iphone-mcp-strays-{}", std::process::id()));
        let at = |s: &str| t.join("Packages").join(s);
        for d in [r"B\LocalCache\Local\iphone-mcp\pair", r"A\LocalCache\Roaming\iphone-mcp", r"C\LocalCache\Local\other", r"D\LocalState\iphone-mcp"] {
            std::fs::create_dir_all(at(d)).unwrap();
        }
        std::fs::create_dir_all(at(r"E\LocalCache\Local")).unwrap();
        std::fs::write(at(r"E\LocalCache\Local\iphone-mcp"), b"a file").unwrap();
        assert_eq!(strays(&t, "iphone-mcp"), [at(r"A\LocalCache\Roaming\iphone-mcp"), at(r"B\LocalCache\Local\iphone-mcp")]);
        assert!(strays(&t.join("none"), "iphone-mcp").is_empty());
        std::fs::remove_dir_all(&t).unwrap();
    }
}
