//! libusb0.dll on a PC without Microsoft's C++ runtime in System32. In a process of its own, where nothing has loaded one yet.

use std::path::Path;

use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW};
use windows::core::w;

fn runtime() -> Option<HMODULE> {
    // SAFETY: a constant name.
    unsafe { GetModuleHandleW(w!("vcruntime140.dll")) }.ok()
}

#[test]
fn a_runtime_that_came_with_the_program_is_the_one_it_uses() {
    let system = winbase::setup::sys::system32().join("vcruntime140.dll");
    let dll = Path::new(env!("CARGO_MANIFEST_DIR")).join("../setup/third_party/libusb-win32-1.4.0.2/bin/amd64/libusb0.dll");
    if !system.exists() || !dll.exists() || runtime().is_some() {
        eprintln!("not tested here");
        return;
    }
    let dir = std::env::temp_dir().join(format!("iphone-mcp-runtime-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let ours = dir.join("vcruntime140.dll");
    std::fs::copy(&system, &ours).unwrap();
    winbase::dll::load_app_dll(&ours, "Microsoft Corporation").unwrap();
    winbase::dll::load_app_dll(&dll.canonicalize().unwrap(), winbase::dll::LIBUSB_SIGNER).unwrap();
    let mut b = [0u16; 1024];
    // SAFETY: a loaded module and a buffer of that size.
    let n = unsafe { GetModuleFileNameW(runtime(), &mut b) } as usize;
    let got = String::from_utf16_lossy(&b[..n]).to_lowercase();
    assert!(got.contains("iphone-mcp-runtime-"), "{got}");
}
