//! Safe DLL loading for the whole process.
//!
//! [`harden_process`] runs first thing in `main`: DLLs then resolve only from System32, never from
//! the exe's folder (it may be Downloads), PATH or the current directory. The exe is linked with
//! `/DEPENDENTLOADFLAG:0x800`, which says the same for DLLs that load before `main`. The one
//! DLL that ships next to the exe, libusb0.dll, loads by full path through [`load_app_dll`], and
//! only with its publisher's signature. No folder is trusted.

use std::path::Path;

use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{
    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW, SetDefaultDllDirectories, SetDllDirectoryW,
};

/// No DLL from anywhere but System32, for this process and the libraries it loads.
/// Call before anything else loads a DLL.
pub fn harden_process() -> Result<(), String> {
    // SAFETY: process-wide loader settings with constant arguments.
    unsafe {
        // "" takes the current directory out of the legacy LoadLibrary search
        SetDllDirectoryW(windows::core::w!("")).map_err(|e| format!("SetDllDirectoryW: {e}"))?;
        SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32).map_err(|e| format!("SetDefaultDllDirectories: {e}"))
    }
}

/// libusb-win32's Authenticode signer (libusb0.dll).
pub const LIBUSB_SIGNER: &str = "DonTech ApS";

/// Ok when `path` carries a valid signature that names `org`; Err says why not.
pub fn check_app_dll(path: &Path, org: &str) -> Result<(), String> {
    crate::setup::sys::signed_by(path, org)
}

/// Loads a third party's DLL from a full path, if `org` signed it. Where it lies earns it no
/// trust. The file is held open, unshareable for writing, from the check until it is mapped; its
/// own dependencies resolve from its folder and System32.
pub fn load_app_dll(path: &Path, org: &str) -> Result<HMODULE, String> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    const FILE_SHARE_READ: u32 = 1;
    let pin = std::fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    crate::setup::sys::signed_by_handle(path, Some(windows::Win32::Foundation::HANDLE(pin.as_raw_handle())), org)?;
    let p = windows::core::HSTRING::from(path.as_os_str());
    // SAFETY: an absolute path whose signature was just checked; `pin` keeps it.
    unsafe { LoadLibraryExW(&p, None, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32) }
        .map_err(|e| format!("cannot load {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_named_signer_loads_wherever_the_file_is() {
        // kernel32 carries Microsoft's embedded signature
        let k = crate::setup::sys::system32().join("kernel32.dll");
        assert!(load_app_dll(&k, "Microsoft Corporation").is_ok());
        assert!(load_app_dll(&k, "Nobody In Particular").is_err());
        let plain = std::env::temp_dir().join(format!("iphone-mcp-unsigned-{}.dll", std::process::id()));
        std::fs::write(&plain, b"not signed").unwrap();
        let r = check_app_dll(&plain, LIBUSB_SIGNER);
        std::fs::remove_file(&plain).unwrap();
        assert!(r.is_err() && load_app_dll(&plain, LIBUSB_SIGNER).is_err());
    }
}
