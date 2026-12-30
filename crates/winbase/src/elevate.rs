//! Runs this exe again elevated (one UAC prompt), hidden, and waits for it. No PowerShell.
//!
//! The session's elevated helper starts through [`start_elevated`].

use std::path::Path;

/// What [`run_self_elevated`] returns when the user declined the prompt (ERROR_CANCELLED).
pub const DECLINED: u32 = 1223;

/// Quotes one argument the way `CommandLineToArgvW` and the Rust runtime split it.
pub fn quote_arg(a: &str) -> String {
    if !a.is_empty() && !a.contains([' ', '\t', '\n', '"']) {
        return a.to_string();
    }
    let mut out = String::from("\"");
    let mut slashes = 0usize;
    for c in a.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', slashes * 2 + 1));
                out.push('"');
                slashes = 0;
            }
            _ => {
                out.extend(std::iter::repeat_n('\\', slashes));
                out.push(c);
                slashes = 0;
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', slashes * 2));
    out.push('"');
    out
}

/// Runs as administrator although this user's programs normally don't: after a yes to Windows' prompt. False with UAC off
/// and for the built-in Administrator, where nothing runs without those rights.
pub fn above_the_user() -> bool {
    seen_above_the_user().unwrap_or(false)
}

/// The same for somebody who only reports it. None: Windows doesn't say.
pub fn seen_above_the_user() -> Option<bool> {
    use windows::Win32::System::Threading::GetCurrentProcess;
    // SAFETY: the pseudo handle needs no closing.
    process_above_the_user(unsafe { GetCurrentProcess() })
}

/// The same of another process. None: Windows doesn't say.
pub fn process_above_the_user(process: windows::Win32::Foundation::HANDLE) -> Option<bool> {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION_TYPE, TOKEN_QUERY, TokenElevationType, TokenElevationTypeFull};
    use windows::Win32::System::Threading::OpenProcessToken;
    let mut tok = HANDLE::default();
    let mut kind = TOKEN_ELEVATION_TYPE::default();
    let mut len = 0;
    // SAFETY: a query into a value of the right size; the token is closed below.
    unsafe {
        OpenProcessToken(process, TOKEN_QUERY, &mut tok).ok()?;
        let r = GetTokenInformation(tok, TokenElevationType, Some((&raw mut kind).cast()), size_of::<TOKEN_ELEVATION_TYPE>() as u32, &mut len);
        let _ = CloseHandle(tok);
        r.ok()?;
    }
    Some(kind == TokenElevationTypeFull)
}

/// Turns on a right that an administrator's process has and doesn't use by itself, such as `SeRestorePrivilege`. False: this
/// process doesn't have it.
pub fn enable(privilege: &str) -> bool {
    use windows::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, LUID};
    use windows::Win32::Security::{AdjustTokenPrivileges, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    let mut tok = HANDLE::default();
    let mut luid = LUID::default();
    // SAFETY: our own token, closed below; every pointer lives across its call.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut tok).is_err() {
            return false;
        }
        let mut p = TOKEN_PRIVILEGES { PrivilegeCount: 1, ..Default::default() };
        let found = LookupPrivilegeValueW(None, &windows::core::HSTRING::from(privilege), &mut luid).is_ok();
        p.Privileges[0].Luid = luid;
        p.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
        // it succeeds without the right, too, and says so only here
        let on = found && AdjustTokenPrivileges(tok, false, Some(&p), 0, None, None).is_ok() && GetLastError().0 == 0;
        let _ = CloseHandle(tok);
        on
    }
}

/// True when this process runs with an elevated token.
#[cfg(windows)]
pub fn is_elevated() -> bool {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    // SAFETY: plain token query on our own process; the handle is closed below.
    unsafe {
        let mut tok = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok).is_err() {
            return false;
        }
        let mut e = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        let ok = GetTokenInformation(
            tok,
            TokenElevation,
            Some(&mut e as *mut _ as *mut _),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(tok);
        ok && e.TokenIsElevated != 0
    }
}

#[cfg(not(windows))]
pub fn is_elevated() -> bool {
    false
}

/// UAC is on (`EnableLUA` is not 0). With it off "runas" shows no prompt: an administrator's
/// processes already run elevated, and nobody else's can be.
#[cfg(windows)]
pub fn uac_enabled() -> bool {
    use crate::setup::sys::{View, reg_dword};
    use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
    reg_dword(
        HKEY_LOCAL_MACHINE,
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System",
        "EnableLUA",
        View::Default,
    ) != Some(0)
}

#[cfg(not(windows))]
pub fn uac_enabled() -> bool {
    true
}

/// Pure: an elevated step can run (after a prompt, or none when this process is elevated).
/// False only with UAC off in an unelevated process, where "runas" would run it unelevated.
pub fn can_elevate(uac_on: bool, elevated: bool) -> bool {
    uac_on || elevated
}

/// Starts `exe args..` with the "runas" verb, hidden, waits and returns its exit code.
/// `Ok(DECLINED)` when the user said no to the prompt.
#[cfg(windows)]
pub fn run_elevated(exe: &Path, args: &[String]) -> Result<u32, String> {
    // an elevated child gets the user's environment, not ours, so a side-by-side test copy
    // (IPHONE_MCP_INSTANCE) could not pass its id on; it never elevates
    if crate::instance::active() {
        return Err(format!("not elevating {}: IPHONE_MCP_INSTANCE is set (test copy)", exe.display()));
    }
    use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
    use windows::Win32::UI::Shell::{
        SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
    use windows::core::PCWSTR;

    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let file = wide(&exe.to_string_lossy());
    let params = wide(
        &args
            .iter()
            .map(|a| quote_arg(a))
            .collect::<Vec<_>>()
            .join(" "),
    );
    let verb = wide("runas");
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: every pointer in `info` points into a buffer that lives until the call returns.
    if let Err(e) = unsafe { ShellExecuteExW(&mut info) } {
        if e.code() == ERROR_CANCELLED.to_hresult() {
            return Ok(DECLINED);
        }
        return Err(format!("cannot start {} elevated: {e}", exe.display()));
    }
    // a copy: SHELLEXECUTEINFOW is packed on x86, so no reference to its fields
    let process = info.hProcess;
    if process.is_invalid() {
        return Err("the elevated process handle is missing".into());
    }
    // SAFETY: hProcess is ours (SEE_MASK_NOCLOSEPROCESS) and closed once below.
    unsafe {
        let waited = WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 1u32;
        let got = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        if waited != WAIT_OBJECT_0 || got.is_err() {
            return Err("waiting for the elevated process failed".into());
        }
        Ok(code)
    }
}

#[cfg(not(windows))]
pub fn run_elevated(exe: &Path, _args: &[String]) -> Result<u32, String> {
    Err(format!("cannot elevate {} on this OS", exe.display()))
}

/// Starts `exe args..` with the "runas" verb, hidden, and returns at once with its process handle
/// (the caller closes it). `Ok(None)` when the user said no to the prompt.
#[cfg(windows)]
pub fn start_elevated(exe: &Path, args: &[String]) -> Result<Option<windows::Win32::Foundation::HANDLE>, String> {
    // an elevated child gets the user's environment, not ours, so a side-by-side test copy
    // (IPHONE_MCP_INSTANCE) could not pass its id on; it never elevates
    if crate::instance::active() {
        return Err(format!("not elevating {}: IPHONE_MCP_INSTANCE is set (test copy)", exe.display()));
    }
    use windows::Win32::Foundation::ERROR_CANCELLED;
    use windows::Win32::UI::Shell::{
        SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
    use windows::core::PCWSTR;

    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let file = wide(&exe.to_string_lossy());
    let params = wide(&args.iter().map(|a| quote_arg(a)).collect::<Vec<_>>().join(" "));
    let verb = wide("runas");
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: every pointer in `info` points into a buffer that lives until the call returns.
    if let Err(e) = unsafe { ShellExecuteExW(&mut info) } {
        if e.code() == ERROR_CANCELLED.to_hresult() {
            return Ok(None);
        }
        return Err(format!("cannot start {} elevated: {e}", exe.display()));
    }
    // a copy: SHELLEXECUTEINFOW is packed on x86, so no reference to its fields
    let process = info.hProcess;
    if process.is_invalid() {
        return Err("the elevated process handle is missing".into());
    }
    Ok(Some(info.hProcess))
}

/// [`run_elevated`] on the running exe: `iphone-mcp.exe <args>` elevated.
pub fn run_self_elevated(args: &[String]) -> Result<u32, String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot find this exe: {e}"))?;
    run_elevated(&exe, args)
}

#[cfg(test)]
mod tests {
    use super::{can_elevate, quote_arg};

    #[test]
    fn uac_off_elevates_only_an_elevated_process() {
        assert!(can_elevate(true, false));
        assert!(can_elevate(true, true));
        assert!(can_elevate(false, true));
        assert!(!can_elevate(false, false));
    }

    #[test]
    fn quotes_like_argv() {
        assert_eq!(quote_arg("setup"), "setup");
        assert_eq!(quote_arg(""), "\"\"");
        assert_eq!(quote_arg(r"C:\a b\log.txt"), r#""C:\a b\log.txt""#);
        assert_eq!(quote_arg(r"C:\a b\"), r#""C:\a b\\""#);
        assert_eq!(quote_arg(r#"say "hi""#), r#""say \"hi\"""#);
    }
}
