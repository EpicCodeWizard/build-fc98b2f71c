//! The shim is started by every MCP client and lists its tools before it needs any of these:
//! loading them on first use makes that faster.

fn main() {
    // tests/readme.rs compares README with the list of what was tested. On a build machine that got the crates only it is shown as
    // ignored, with the reason, and never as passed. A README that goes away later makes it fail
    println!("cargo:rustc-check-cfg=cfg(no_readme)");
    if !std::path::Path::new("../../README.md").is_file() {
        println!("cargo:rerun-if-changed=../../README.md");
        println!("cargo:rustc-cfg=no_readme");
    }
    println!("cargo:rerun-if-changed=build.rs");
    // tests/installer.rs reads the installer's script. Where it isn't there, as on a build machine that got the crates only, they are
    // shown as ignored, with the reason, and never as passed
    println!("cargo:rustc-check-cfg=cfg(no_installer)");
    println!("cargo:rerun-if-changed=../../installer");
    if !std::path::Path::new("../../installer").is_dir() {
        println!("cargo:rustc-cfg=no_installer");
    }
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    const LATER: [&str; 17] = [
        "avrt", "bluetoothapis", "cfgmgr32", "combase", "crypt32", "gdi32", "iphlpapi", "mfplat", "mssign32", "ncrypt", "newdev", "ole32", "oleaut32", "secur32", "setupapi", "shell32", "wintrust",
    ];
    for d in LATER {
        println!("cargo:rustc-link-arg-bins=/DELAYLOAD:{d}.dll");
    }
    println!("cargo:rustc-link-arg-bins=/DELAYLOAD:user32.dll");
    println!("cargo:rustc-link-arg-bins=/DELAYLOAD:api-ms-win-core-winrt-l1-1-0.dll");
    println!("cargo:rustc-link-arg-bins=delayimp.lib");
    // System32 only, also for DLLs that load before `main`: the exe may run elevated from Downloads
    println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    // inside the exe: without one there, an `iphone-mcp.exe.local` folder or a manifest beside it can send the loader
    // elsewhere for DLLs, also for the elevated process
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    // one that ends up unused is no problem
    println!("cargo:rustc-link-arg-bins=/IGNORE:4199");
}
