//! The one inbound rule wireless needs: this exe, neighbours only, and private networks unless the
//! user agreed to more. Any port, because the receiver takes free ones: a fixed port may be in use
//! as another program's outgoing port. Nothing listens unless wireless is on.
//!
//! [`allow`] and [`remove`] need an elevated process; [`allowed`] doesn't.

use std::path::Path;

use windows::Win32::Foundation::VARIANT_TRUE;
use windows::Win32::NetworkManagement::WindowsFirewall::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, IDispatch, CoCreateInstance, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Ole::IEnumVARIANT;
use windows::Win32::System::Variant::VARIANT;
use windows::core::{BSTR, Interface};

pub const RULE: &str = "iphone-mcp wireless";
/// Follows the name of a rule on its way out.
const REMOVING: &str = " (removing ";

fn with_rules<T>(f: impl FnOnce(&INetFwRules) -> windows::core::Result<T>) -> Result<T, String> {
    // SAFETY: COM is initialised here and, when this call did it, released after the objects
    unsafe {
        let ours = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let r = CoCreateInstance::<_, INetFwPolicy2>(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER).and_then(|p| f(&p.Rules()?));
        if ours {
            CoUninitialize();
        }
        r.map_err(|e| format!("Windows Firewall: {e}"))
    }
}

fn profiles(public_too: bool) -> i32 {
    NET_FW_PROFILE2_PRIVATE.0 | if public_too { NET_FW_PROFILE2_PUBLIC.0 } else { 0 }
}

/// Every rule of the PC.
///
/// # Safety
/// COM is initialised on this thread.
unsafe fn all(rules: &INetFwRules) -> windows::core::Result<Vec<INetFwRule>> {
    let mut found = Vec::new();
    // SAFETY: calls on live COM objects; each variant holds its own reference
    unsafe {
        let next: IEnumVARIANT = rules._NewEnum()?.cast()?;
        loop {
            let mut v = [VARIANT::default()];
            let mut n = 0;
            if next.Next(&mut v, &mut n).is_err() || n == 0 {
                return Ok(found);
            }
            if let Ok(r) = IDispatch::try_from(&v[0]).and_then(|d| d.cast()) {
                found.push(r);
            }
        }
    }
}

/// `RULE`, or what a removal that was killed half way left.
fn is_ours(name: &str, path: &str, exe: &str) -> bool {
    path.eq_ignore_ascii_case(exe) && (name == RULE || name.strip_prefix(RULE).is_some_and(|r| r.starts_with(REMOVING)))
}

/// Our rules for this exe. A rule with our name but another program's path is not ours.
///
/// # Safety
/// COM is initialised on this thread.
unsafe fn ours(rules: &INetFwRules, exe: &Path) -> windows::core::Result<Vec<INetFwRule>> {
    let exe = exe.display().to_string();
    // SAFETY: as the caller promises
    let all = unsafe { all(rules) }?;
    // SAFETY: calls on live COM objects
    let text = |r: &INetFwRule| unsafe { Some((r.Name().ok()?.to_string(), r.ApplicationName().ok()?.to_string())) };
    Ok(all.into_iter().filter(|r| text(r).is_some_and(|(n, p)| is_ours(&n, &p, &exe))).collect())
}

/// The rule is there for this exe, switched on, and covers those networks.
pub fn allowed(exe: &Path, public_too: bool) -> bool {
    // SAFETY: calls on live COM objects
    with_rules(|r| unsafe {
        let want = profiles(public_too);
        Ok(ours(r, exe)?.iter().any(|r| r.Enabled().is_ok_and(|e| e == VARIANT_TRUE) && r.Profiles().is_ok_and(|p| p & want == want)))
    })
    .unwrap_or(false)
}

/// Replaces whatever rule of ours there is.
pub fn allow(exe: &Path, public_too: bool) -> Result<(), String> {
    remove(exe)?;
    // SAFETY: calls on live COM objects
    with_rules(|rules| unsafe {
        let r: INetFwRule = CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER)?;
        r.SetName(&BSTR::from(RULE))?;
        r.SetDescription(&BSTR::from("Lets an iPhone on the same network show its screen to iphone-mcp."))?;
        r.SetApplicationName(&BSTR::from(exe.display().to_string()))?;
        r.SetDirection(NET_FW_RULE_DIR_IN)?;
        r.SetProtocol(NET_FW_IP_PROTOCOL_ANY.0)?;
        r.SetRemoteAddresses(&BSTR::from("LocalSubnet"))?;
        r.SetProfiles(profiles(public_too))?;
        r.SetAction(NET_FW_ACTION_ALLOW)?;
        r.SetEnabled(VARIANT_TRUE)?;
        rules.Add(&r)
    })
}

/// There is a rule of ours for this exe, whatever it covers.
pub fn exists(exe: &Path) -> bool {
    // SAFETY: calls on live COM objects
    with_rules(|r| unsafe { Ok(!ours(r, exe)?.is_empty()) }).unwrap_or(false)
}

/// Removes our rules for this exe. How many there were.
pub fn remove(exe: &Path) -> Result<usize, String> {
    // SAFETY: calls on live COM objects
    with_rules(|rules| unsafe {
        let mine = ours(rules, exe)?;
        for (i, r) in mine.iter().enumerate() {
            // removal is by name, and another program's rule may have the same one
            let name = BSTR::from(format!("{RULE}{REMOVING}{}-{i})", std::process::id()));
            r.SetName(&name)?;
            rules.Remove(&name)?;
        }
        Ok(mine.len())
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn whose_rule_it_is() {
        let exe = r"C:\a\iphone-mcp.exe";
        let ours = |n: &str, p: &str| super::is_ours(n, p, exe);
        assert!(ours("iphone-mcp wireless", r"c:\A\iphone-mcp.exe") && ours("iphone-mcp wireless (removing 12-0)", exe));
        assert!(!ours("iphone-mcp wireless", r"C:\other.exe") && !ours("iphone-mcp wireless helper", exe) && !ours("", exe));
    }

    #[test]
    fn asking_changes_nothing_and_needs_no_admin() {
        let exe = std::path::Path::new(r"C:\no\such.exe");
        assert!(!super::allowed(exe, false) && !super::exists(exe));
        // the list is really read: every PC has rules
        // SAFETY: calls on live COM objects
        let names = super::with_rules(|r| unsafe { super::all(r)?.iter().map(|r| r.Name()).collect::<windows::core::Result<Vec<_>>>() });
        assert!(names.unwrap().len() > 10);
        // nothing to remove: succeeds without admin, and leaves every other rule
        assert_eq!(super::remove(exe), Ok(0));
    }
}
