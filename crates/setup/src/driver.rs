//! The libusb0 driver switch. Binds libusb-win32 (libusb0.sys 1.4.0.2) as the function driver of
//! one iPhone, through the Microsoft-signed package and a one-model INF of ours, whose catalog a
//! local certificate signs; its private key is deleted before the certificate is trusted.
//!
//! What is decided is in `switch`, what Windows is told in `machine`, and here is what both need,
//! read-only checks, and the elevated entries. Every one of those takes the lock that keeps two
//! helpers apart, and works on records in a folder only administrators can write.

use std::path::{Path, PathBuf};

use winbase::elevate::is_elevated;
use winbase::setup::pnp;
use winbase::setup::sys;
use winbase::setup::{Log, Opts, Outcome};
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::core::{BOOL, HSTRING};

use crate::folder::read_plain;
use crate::machine::Win;
use crate::switch;

pub const APPLE_VID: &str = "05AC";
pub const INF_NAME: &str = "iphone_mcp_libusb0.inf";
pub const CAT_NAME: &str = "iphone_mcp_libusb0.cat";
/// The CNG key container of the signing certificate (deleted after signing).
pub const KEY_CONTAINER: &str = "iphone-mcp local driver signing";
const LIBUSB_DIR: &str = r"third_party\libusb-win32-1.4.0.2\bin";

/// The folder of the undo record, below %ProgramData%.
pub const STATE: [&str; 4] = ["iphone-mcp", "setup", "screen-mirror", "driver"];

/// The undo record, when there is one. Only that: an elevated process checks it before use.
pub fn state_file() -> Option<PathBuf> {
    let dir = STATE.iter().fold(sys::program_data(), |d, p| d.join(p));
    Some(dir.join("state.json")).filter(|p| p.exists())
}

/// The bundled libusb-win32 1.4.0.2 `bin` folder, next to the exe. Development builds (debug,
/// tests, or the `dev` feature) also find it in the source tree; a release holds no path of the
/// PC that built it.
pub fn libusb_dir() -> Option<PathBuf> {
    let installed = sys::exe_dir().join(LIBUSB_DIR);
    #[cfg(any(debug_assertions, test, feature = "dev"))]
    let places = [installed, Path::new(env!("CARGO_MANIFEST_DIR")).join(LIBUSB_DIR)];
    #[cfg(not(any(debug_assertions, test, feature = "dev")))]
    let places = [installed];
    places.into_iter().find(|d| d.join("libusb0.inf").exists())
}

/// `USB\VID_05AC&PID_12XX\<serial>`: the phone's composite parent (not an interface). iOS devices
/// use product ids 12A0 to 12AF; Apple keyboards and trackpads share the vendor id, not these.
pub fn is_apple_parent(instance_id: &str) -> Option<String> {
    let up = instance_id.to_ascii_uppercase();
    let rest = up.strip_prefix(r"USB\VID_05AC&PID_")?;
    let pid = rest.get(..4)?;
    (pid.starts_with("12A") && pid.chars().all(|c| c.is_ascii_hexdigit()) && rest[4..].starts_with('\\')).then(|| pid.to_string())
}

type Phones = Vec<(pnp::Device, String)>;

/// Every iPhone on USB that Windows tells about, with its product id. There may be more: see [`phones_now`].
pub fn present_phones() -> Phones {
    seen().0
}

/// The same, for whoever must not take "can't be read" for "no iPhone".
pub fn phones_now() -> Result<Phones, String> {
    let (phones, whole) = seen();
    whole.map(|()| phones)
}

/// The iPhones that Windows tells about, and an error if there may be more of them.
fn seen() -> (Phones, Result<(), String>) {
    let (all, whole) = pnp::devices_seen(Some("USB"), true);
    phones_of(all, whole)
}

fn phones_of(all: Vec<pnp::Device>, whole: Result<(), String>) -> (Phones, Result<(), String>) {
    let nameless = all.iter().any(|d| d.instance_id.is_empty());
    let whole = whole.and(if nameless { Err("Windows doesn't say what one of the USB devices is".into()) } else { Ok(()) });
    (all.into_iter().filter_map(|d| is_apple_parent(&d.instance_id).map(|pid| (d, pid))).collect(), whole)
}

/// WSL has this iPhone. Its driver must not be touched then, so an error is no "no".
pub fn held_by_wsl(id: &str) -> Result<bool, String> {
    let (phones, whole) = seen();
    Ok(one(id, phones, whole)?.is_some_and(|d| shared_with_wsl(&d)))
}

/// One iPhone as it is now. None: it isn't plugged in.
fn one(id: &str, phones: Phones, whole: Result<(), String>) -> Result<Option<pnp::Device>, String> {
    match phones.into_iter().find(|(d, _)| d.instance_id.eq_ignore_ascii_case(id)) {
        Some((d, _)) if d.service_unread => Err("Windows doesn't say which driver this iPhone is on".into()),
        Some((d, _)) => Ok(Some(d)),
        None => whole.map(|()| None),
    }
}

/// Instance ids of the iPhones on our driver, plugged in or not.
pub fn phones_on_ours() -> Vec<String> {
    Win::phones_known().into_iter().filter(|n| n.service.eq_ignore_ascii_case("libusb0")).map(|n| n.id).collect()
}

/// One of them is plugged in now. An error is no "no": our driver stays then, as the phone may be plugged in.
pub fn ours_plugged_in() -> Result<bool, String> {
    phones_now().and_then(|now| any_ours(&now)).map_err(|e| format!("Windows' device list can't be read, so nobody can tell whether an iPhone is plugged in ({e}). Restart the PC, then try again"))
}

fn any_ours(now: &[(pnp::Device, String)]) -> Result<bool, String> {
    if now.iter().any(|(d, _)| d.service.eq_ignore_ascii_case("libusb0")) {
        return Ok(true);
    }
    if now.iter().any(|(d, _)| d.service_unread) { Err("Windows doesn't say which driver an iPhone is on".into()) } else { Ok(false) }
}

/// Instance ids of iPhones that a switch left half way, so that there is something to give back to them too.
pub fn phones_half_switched() -> Vec<String> {
    let dir = STATE.iter().fold(sys::program_data(), |d, p| d.join(p));
    let Some(s) = crate::record::peek(&dir) else { return Vec::new() };
    Win::phones_known().into_iter().filter(|n| switch::lost_filter(crate::package::read(&n.inf), &s, n)).map(|n| n.id).collect()
}

pub fn half_switched(instance_id: &str) -> bool {
    phones_half_switched().iter().any(|p| p.eq_ignore_ascii_case(instance_id))
}

/// The first iPhone on USB, with its product id.
pub fn present_phone() -> Option<(pnp::Device, String)> {
    present_phones().into_iter().next()
}

/// The phone the options name, when it is plugged in; without a name, the first one.
fn target(o: &Opts) -> Option<(pnp::Device, String)> {
    let mut all = present_phones().into_iter();
    match &o.device {
        Some(id) => all.find(|(d, _)| d.instance_id.eq_ignore_ascii_case(id)),
        None => all.next(),
    }
}

/// SHA-256 of the bundled driver files. The catalog made here vouches for them, so nothing else
/// may be in their place.
pub const PACKAGE: [(&str, &str); 7] = [
    ("libusb0.inf", "62abab852a7fe61cfc9490a57908ed2793f3681575fabfb52987feb44fd51aa3"),
    (r"amd64\libusb0.dll", "0cd18719d5701e9cc642fc93a83f13830931d6f29f664fedbdf212bcb7c349bd"),
    (r"amd64\libusb0.sys", "cda0070fe4f7c5de5d3bb06fa6d7e29e6f6740c0f2fa319fb5c1af235d78d616"),
    (r"arm64\libusb0.dll", "8b85274c64261d7affbc897a15ccfe78ee35b682a4595f870980e17667aac7d1"),
    (r"arm64\libusb0.sys", "d9d279b943aa71bd4933b9791afa53c4d5751829d4e78c12b3a4632839a9e60c"),
    (r"x86\libusb0.sys", "96627d2d9d3a4683e58d5bc3d4c40337e6410d6279a301f49a4586985a10833e"),
    (r"x86\libusb0_x86.dll", "f56c6f28bfb864761cebc05494b56af8bed97493f3b6e7b19afcb8f1abcd2cbe"),
];

const CATALOG: &str = "8556e3387cede278353d0f6bbd74197f0ed43186e4891b1114491855bb9c66ab";

/// One bundled file's bytes, when they are the ones we know. The folder may be anybody's.
pub fn bundled(rel: &str) -> Result<Vec<u8>, String> {
    let sha = match rel {
        "libusb0.cat" => CATALOG,
        _ => PACKAGE.iter().find(|f| f.0 == rel).map(|f| f.1).ok_or("not a bundled file")?,
    };
    let dir = libusb_dir().ok_or("libusb-win32 1.4.0.2 is not next to iphone-mcp: reinstall it")?;
    let data = read_plain(&dir.join(rel))?;
    if sys::sha256_of(&data) != sha {
        return Err(format!("the bundled {rel} was changed: reinstall iphone-mcp"));
    }
    Ok(data)
}

/// libusb0 is the phone's function driver and no filter sits in its stack.
pub fn bound(d: &pnp::Device) -> bool {
    d.service.eq_ignore_ascii_case("libusb0") && d.filters().is_empty()
}

/// usbipd-win holds the phone for WSL: its VBoxUSB stub is the function driver (a forced
/// share), one of its usbip filters sits in the stack, or `usbipd bind` recorded the device
/// ([`usbipd_bound`]; before the attach the stack may still show libusb0). Its driver must not be
/// touched then: a switch resets the device under the WSL session. csmuxd lets go of it too, or
/// its open handle makes `usbipd attach` fail.
pub fn shared_with_wsl(d: &pnp::Device) -> bool {
    stack_shared(&d.service, &d.filters()) || usbipd_bound(&d.instance_id)
}

/// Pure: VBoxUSB (usbipd's stub) is the function driver or a usbip filter is in the stack.
pub fn stack_shared(service: &str, filters: &[String]) -> bool {
    let usbip = |s: &str| {
        let s = s.to_ascii_lowercase();
        s == "vboxusb" || s.contains("usbip")
    };
    usbip(service) || filters.iter().any(|f| usbip(f))
}

/// usbipd-win's bound devices (`usbipd bind`, forced or not): one subkey each, with the device's
/// `InstanceId`. Changes to it are watched under [`USBIPD_KEY`].
pub const USBIPD_KEY: &str = r"SOFTWARE\usbipd-win";
const USBIPD_DEVICES: &str = r"SOFTWARE\usbipd-win\Devices";

/// Instance ids usbipd-win has bound (empty when usbipd-win is not installed).
pub fn usbipd_bound_ids() -> Vec<String> {
    use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
    sys::reg_subkeys(HKEY_LOCAL_MACHINE, USBIPD_DEVICES, sys::View::Default)
        .into_iter()
        .filter_map(|g| {
            sys::reg_string(HKEY_LOCAL_MACHINE, &format!(r"{USBIPD_DEVICES}\{g}"), "InstanceId", sys::View::Default)
        })
        .collect()
}

/// `usbipd bind` recorded this device.
pub fn usbipd_bound(instance_id: &str) -> bool {
    in_bound_list(&usbipd_bound_ids(), instance_id)
}

/// Pure: `instance_id` is in usbipd's bound list (instance ids compare case-insensitively).
pub fn in_bound_list(bound: &[String], instance_id: &str) -> bool {
    !instance_id.is_empty() && bound.iter().any(|b| b.trim().eq_ignore_ascii_case(instance_id))
}

/// Read-only: (ok, detail) for "libusb0 bound to phone".
pub fn check_bound() -> (bool, String) {
    check_bound_on(&Opts::default())
}

fn check_bound_on(o: &Opts) -> (bool, String) {
    match target(o) {
        None => (false, "no Apple device on Windows".into()),
        Some((d, _)) => {
            let f = d.filters();
            if f.is_empty() {
                (bound(&d), format!("driver '{}'", d.service))
            } else {
                (false, format!("driver '{}', filters '{}' (must be none)", d.service, f.join(",")))
            }
        }
    }
}

fn kv_replace(text: &str, key: &str, old_value: &str, new_line: &str) -> String {
    // `key\s*=\s*old_value`, case-insensitive
    let lower = text.to_ascii_lowercase();
    let (k, v) = (key.to_ascii_lowercase(), old_value.to_ascii_lowercase());
    let mut out = String::new();
    let mut i = 0;
    while let Some(off) = lower[i..].find(&k) {
        let at = i + off;
        let mut j = at + k.len();
        let b = lower.as_bytes();
        while j < b.len() && (b[j] == b' ' || b[j] == b'\t') {
            j += 1;
        }
        if j < b.len() && b[j] == b'=' {
            j += 1;
            while j < b.len() && (b[j] == b' ' || b[j] == b'\t') {
                j += 1;
            }
            if lower[j..].starts_with(&v) {
                out.push_str(&text[i..at]);
                out.push_str(new_line);
                i = j + v.len();
                continue;
            }
        }
        out.push_str(&text[i..at + k.len()]);
        i = at + k.len();
    }
    out.push_str(&text[i..]);
    out
}

/// Old on purpose: when Windows ranks our package and Apple's the same, the later date wins, and
/// that must be Apple's.
pub const DRIVER_DATE: &str = "01/02/2010";

/// The one-device INF rewritten from libusb0.inf: the phone's hardware
/// id, its name, our catalog, x64 sections only. Refuses anything that would add a filter.
pub fn make_inf(src: &str, pid: &str) -> Result<String, String> {
    let mut s = kv_replace(src, "DeviceID", "\"VID_0B05&PID_190E\"", &format!("DeviceID   = \"VID_05AC&PID_{pid}\""));
    s = kv_replace(&s, "DeviceName", "\"libusb-win32\"", "DeviceName = \"iPhone (iphone-mcp)\"");
    s = kv_replace(&s, "CatalogFile", "libusb0.cat", &format!("CatalogFile = {CAT_NAME}"));
    s = kv_replace(&s, "DriverVer", "01/09/2026", &format!("DriverVer   = {DRIVER_DATE}"));
    s = s.replace(
        "NTX86, NTAMD64, NTARM64, NTX86.10.0...16299, NTAMD64.10.0...16299, NTARM64.10.0...16299",
        "NTAMD64, NTAMD64.10.0...16299",
    );
    for (what, needle) in [
        ("hardware id", format!("VID_05AC&PID_{pid}")),
        ("catalog", CAT_NAME.to_string()),
        ("date", DRIVER_DATE.to_string()),
        ("x64 section list", "NTAMD64, NTAMD64.10.0...16299".to_string()),
    ] {
        if !s.contains(&needle) {
            return Err(format!("libusb0.inf has changed: the {what} could not be set"));
        }
    }
    let l = s.to_ascii_lowercase();
    if l.contains("upperfilters") || l.contains("lowerfilters") {
        return Err("refusing an INF that installs a filter driver".into());
    }
    Ok(s)
}

/// The published `oemN.inf` name after adding `inf` to the driver store (`pnputil /add-driver`).
pub fn add_to_store(inf: &Path) -> Result<String, String> {
    let mut buf = [0u16; 260];
    let mut comp = windows::core::PWSTR::null();
    // SAFETY: the buffer is MAX_PATH; `comp` points into it.
    unsafe {
        SetupCopyOEMInfW(
            &HSTRING::from(inf.as_os_str()),
            None,
            SPOST_PATH,
            SP_COPY_STYLE(0),
            Some(&mut buf),
            None,
            Some(&mut comp),
        )
        .map_err(|e| format!("adding {} to the driver store failed: {e}", inf.display()))?;
    }
    let full = sys::from_wide(&buf);
    Ok(Path::new(&full).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or(full))
}

/// `pnputil /delete-driver <oem> /uninstall /force`. The caller made sure whose it is.
pub fn delete_from_store(oem: &str) -> Result<(), String> {
    let path = crate::package::path(oem);
    let mut reboot = BOOL(0);
    // DiUninstallDriverW is Windows 10 1703+: looked up so the exe loads on older builds,
    // where the forced SetupUninstallOEMInfW path below does the job
    type DiUninstall = unsafe extern "system" fn(
        windows::Win32::Foundation::HWND,
        windows::core::PCWSTR,
        u32,
        *mut BOOL,
    ) -> BOOL;
    let di: Option<DiUninstall> = unsafe {
        use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
        LoadLibraryExW(windows::core::w!("newdev.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
            .ok()
            .and_then(|m| GetProcAddress(m, windows::core::s!("DiUninstallDriverW")))
            .map(|f| std::mem::transmute::<unsafe extern "system" fn() -> isize, DiUninstall>(f))
    };
    let inf = HSTRING::from(path.as_os_str());
    // SAFETY: plain driver-store calls with strings that outlive them.
    unsafe {
        let r = match di {
            Some(f) if f(Default::default(), windows::core::PCWSTR(inf.as_ptr()), 0, &mut reboot).as_bool() => Ok(()),
            Some(_) => Err(windows::core::Error::from_thread().to_string()),
            None => Err("DiUninstallDriverW needs Windows 10 1703".to_string()),
        };
        if let Err(e) = r
            && !SetupUninstallOEMInfW(&HSTRING::from(oem), SUOI_FORCEDELETE, None).as_bool()
        {
            return Err(format!("could not remove {oem}: {e}"));
        }
    }
    if path.exists() { Err(format!("{oem} is still installed")) } else { Ok(()) }
}

/// "iPhone ...401E": an instance id ends in the phone's serial number.
pub fn short(id: &str) -> String {
    let serial = id.rsplit('\\').next().unwrap_or("");
    let n = serial.chars().count();
    format!("iPhone ...{}", serial.chars().skip(n.saturating_sub(4)).collect::<String>())
}

/// `text` without the serial numbers of `ids`: Windows' own messages quote them.
pub fn mask(text: &str, ids: &[String]) -> String {
    let mut out = text.to_string();
    for id in ids {
        let serial = id.rsplit('\\').next().unwrap_or("");
        for s in [id.as_str(), serial].into_iter().filter(|s| s.len() > 4) {
            // ASCII case only, so offsets in both strings agree
            while let Some(at) = out.to_ascii_lowercase().find(&s.to_ascii_lowercase()) {
                out.replace_range(at..at + s.len(), &short(id));
            }
        }
    }
    out
}

/// Puts `inf` on one phone even though the store ranks another package higher. Ok(true): Windows
/// wants a restart.
pub fn force(instance: &str, hwid: &str, inf: &Path) -> Result<bool, String> {
    let hw = hwid.to_ascii_uppercase();
    let (phones, whole) = seen();
    if !alone(&hw, &phones, &whole) {
        return force_one(instance, inf);
    }
    let mut reboot = BOOL(0);
    // SAFETY: plain call with strings that outlive it
    unsafe { UpdateDriverForPlugAndPlayDevicesW(None, &HSTRING::from(hwid), &HSTRING::from(inf.as_os_str()), INSTALLFLAG_FORCE, Some(&mut reboot)) }
        .map_err(|e| e.to_string())?;
    Ok(reboot.as_bool())
}

/// No second iPhone of this model is plugged in, for certain. `hw`: the hardware id in capital letters.
fn alone(hw: &str, phones: &[(pnp::Device, String)], whole: &Result<(), String>) -> bool {
    whole.is_ok() && phones.iter().filter(|(_, pid)| hw.ends_with(&pid.to_ascii_uppercase())).count() < 2
}

/// The call in `force` takes a hardware id, which every iPhone of a model shares. This installs on
/// one device only, as Device Manager's "Have disk" does.
fn force_one(instance: &str, inf: &Path) -> Result<bool, String> {
    let text = |e: windows::core::Error| e.to_string();
    // SAFETY: every struct has its size set and outlives the calls; the set is destroyed on every
    // path, which frees the driver list too.
    unsafe {
        let set = SetupDiCreateDeviceInfoList(None, None).map_err(text)?;
        let r = (|| {
            let mut dev = SP_DEVINFO_DATA { cbSize: size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
            SetupDiOpenDeviceInfoW(set, &HSTRING::from(instance), None, 0, Some(&mut dev)).map_err(text)?;
            let mut p = SP_DEVINSTALL_PARAMS_W { cbSize: size_of::<SP_DEVINSTALL_PARAMS_W>() as u32, ..Default::default() };
            SetupDiGetDeviceInstallParamsW(set, Some(&dev), &mut p).map_err(text)?;
            p.Flags |= DI_ENUMSINGLEINF;
            p.FlagsEx |= DI_FLAGSEX_ALLOWEXCLUDEDDRVS;
            let path: Vec<u16> = HSTRING::from(inf.as_os_str()).to_vec();
            let mut to = p.DriverPath;
            if path.len() >= to.len() {
                return Err("the driver's path is too long".into());
            }
            to[..path.len()].copy_from_slice(&path);
            p.DriverPath = to;
            SetupDiSetDeviceInstallParamsW(set, Some(&dev), &p).map_err(text)?;
            SetupDiBuildDriverInfoList(set, Some(&mut dev), SPDIT_COMPATDRIVER).map_err(text)?;
            let mut drv = SP_DRVINFO_DATA_V2_W { cbSize: size_of::<SP_DRVINFO_DATA_V2_W>() as u32, ..Default::default() };
            SetupDiEnumDriverInfoW(set, Some(&dev), SPDIT_COMPATDRIVER, 0, &mut drv).map_err(text)?;
            let mut reboot = BOOL(0);
            DiInstallDevice(None, set, &dev, Some(&drv), DIINSTALLDEVICE_FLAGS(0), Some(&mut reboot)).map_err(text)?;
            Ok(reboot.as_bool())
        })();
        let _ = SetupDiDestroyDeviceInfoList(set);
        r
    }
}

/// Waits (bounded) until the device runs with no problem on libusb0 (`libusb0`) or on any other
/// driver (`!libusb0`). True when it does.
pub fn wait_driver(id: &str, libusb0: bool, ms: u64) -> bool {
    let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
    loop {
        let on = pnp::device(id).is_some_and(|d| d.service.eq_ignore_ascii_case("libusb0"));
        if pnp::status(id).ok() && on == libusb0 {
            return true;
        }
        if std::time::Instant::now() >= end {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Held around every change, by one process on the PC: two users' helpers must not meet either.
const LOCK: &str = "iphone-mcp.driver";
/// An ended helper may still be putting Apple's driver back.
const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

fn fail(e: String) -> proto::Error {
    proto::Error::new(proto::Code::UsbSwitchFailed, e)
}

fn lock() -> proto::Result<pipe::win::AdminLock> {
    use pipe::win::{ADMINISTRATORS, AdminLock, SYSTEM};
    if !is_elevated() {
        return Err(proto::Error::new(proto::Code::AdminRequired, "this needs administrator rights"));
    }
    AdminLock::take(LOCK, ADMINISTRATORS, &[ADMINISTRATORS, SYSTEM], "O:BAD:P(A;;GA;;;SY)(A;;GA;;;BA)", LOCK_WAIT).map_err(fail)
}

fn locked<T>(f: impl FnOnce(&Win) -> proto::Result<T>) -> proto::Result<T> {
    let _lock = lock()?;
    f(&Win::open().map_err(fail)?)
}

/// Puts one iPhone, by instance id, on our driver. `holder` names this process. Admin.
pub fn bind(id: &str, holder: &str, log: &Log) -> proto::Result<()> {
    locked(|m| switch::bind(m, id, holder, log))
}

/// Gives one iPhone back to Apple's driver; says how it went. With `holder`, only when no newer
/// helper took it over. Admin.
pub fn release(id: &str, holder: Option<&str>, log: &Log) -> proto::Result<String> {
    locked(|m| switch::release(m, id, holder, log))
}

/// Undoes every driver change and removes the records. Admin.
pub fn restore(log: &Log) -> proto::Result<String> {
    let _lock = lock()?;
    // its handles keep the folders in place, so it goes before they do
    let r = {
        let m = Win::open().map_err(fail)?;
        switch::undo(&m, log)?
    };
    Win::remove_records().map_err(fail)?;
    Ok(r)
}

fn outcome<T: Into<String>>(r: proto::Result<T>) -> Outcome {
    r.map_or_else(|e| Outcome::Failed(e.detail), |m| Outcome::Done(m.into()))
}

fn chosen(o: &Opts) -> Option<String> {
    o.device.clone().or_else(|| present_phone().map(|(d, _)| d.instance_id))
}

/// [`bind`] on the phone the options name, or on the one plugged in.
pub fn switch_to_libusb0(o: &Opts, log: &Log) -> Outcome {
    match chosen(o) {
        Some(id) => outcome(bind(&id, &holder(), log).map(|()| "on our driver")),
        None => Outcome::Failed("no iPhone is plugged in".into()),
    }
}

/// [`release`], likewise; a phone that was unplugged counts too.
pub fn release_to_apple(o: &Opts, log: &Log) -> Outcome {
    let known = || Win::phones_known().into_iter().find(|n| n.service.eq_ignore_ascii_case("libusb0")).map(|n| n.id);
    match chosen(o).or_else(known) {
        Some(id) => outcome(release(&id, None, log)),
        None => Outcome::AlreadyDone("no iPhone is on our driver".into()),
    }
}

pub fn restore_apple_driver(_: &Opts, log: &Log) -> Outcome {
    outcome(restore(log))
}

/// Names this process in the record.
pub fn holder() -> String {
    static ME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ME.get_or_init(|| format!("{}-{}", std::process::id(), pipe::win::random_token())).clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phone_nobody_can_read_is_not_called_absent() {
        let phone = |service: &str, unread| pnp::Device { instance_id: r"USB\VID_05AC&PID_12A8\ABCDEF010123456789ABCDEF".into(), service: service.into(), service_unread: unread, ..Default::default() };
        let ours = |all: Vec<pnp::Device>| {
            let (now, whole) = phones_of(all, Ok(()));
            whole.and_then(|()| any_ours(&now))
        };
        assert_eq!(ours(vec![]), Ok(false));
        assert_eq!(ours(vec![phone("AppleUsbMux", false)]), Ok(false));
        assert_eq!(ours(vec![phone("", false)]), Ok(false), "one without a driver is on no driver of ours");
        assert_eq!(ours(vec![phone("", true), phone("libusb0", false)]), Ok(true));
        assert!(ours(vec![phone("AppleUsbMux", false), phone("", true)]).is_err());
        assert!(ours(vec![pnp::Device::default()]).is_err(), "it could be an iPhone");
    }

    #[test]
    fn a_list_with_a_gap_still_shows_its_phones_and_allows_nothing_on_a_guess() {
        let id = r"USB\VID_05AC&PID_12A8\ABCDEF010123456789ABCDEF";
        let phone = || pnp::Device { instance_id: id.into(), service: "AppleUsbMux".into(), ..Default::default() };
        let broken = || Err("the list broke off".to_string());
        // an odd device beside it, or an end that came too early
        for (all, whole) in [(vec![pnp::Device::default(), phone()], Ok(())), (vec![phone()], broken())] {
            let (phones, whole) = phones_of(all, whole);
            assert_eq!(phones.len(), 1, "the everyday look still finds it");
            assert!(whole.is_err());
            assert!(!alone(r"USB\VID_05AC&PID_12A8", &phones, &whole), "a second one could be there");
            assert!(one(&id.to_lowercase(), phones.clone(), whole.clone()).unwrap().is_some(), "this one can be read");
            assert!(one(r"USB\VID_05AC&PID_12A8\ABCDEF020123456789ABCDEF", phones, whole).is_err(), "that one could be anywhere");
        }
        let (phones, whole) = phones_of(vec![phone()], Ok(()));
        assert!(alone(r"USB\VID_05AC&PID_12A8", &phones, &whole));
        assert_eq!(one("another", phones, whole), Ok(None));
        let (two, whole) = phones_of(vec![phone(), phone()], Ok(()));
        assert!(!alone(r"USB\VID_05AC&PID_12A8", &two, &whole));
        let (unread, whole) = phones_of(vec![pnp::Device { service_unread: true, ..phone() }], Ok(()));
        assert!(one(id, unread, whole).is_err(), "WSL could have it");
    }

    #[test]
    fn a_usbipd_share_is_seen_in_the_stack_or_the_bound_list() {
        assert!(!stack_shared("libusb0", &[]));
        assert!(stack_shared("VBoxUSB", &[]));
        assert!(stack_shared("libusb0", &["usbip_stub".into()]));
        let id = r"USB\VID_05AC&PID_12A8\000081100000000000000002";
        let bound = vec![r"usb\vid_05ac&pid_12a8\000081100000000000000002".to_string()];
        assert!(in_bound_list(&bound, id));
        assert!(!in_bound_list(&[], id));
        assert!(!in_bound_list(&bound, r"USB\VID_05AC&PID_12A8\OTHER"));
        assert!(!in_bound_list(&[String::new()], ""));
    }

    const SRC: &str = "[Strings]\r\nDeviceName = \"libusb-win32\"\r\nDeviceID   = \"VID_0B05&PID_190E\"\r\n[Version]\r\nDriverVer   = 01/09/2026, 1.4.0.2\r\nCatalogFile = libusb0.cat\r\n[Manufacturer]\r\n%VendorName% = Devices, NTX86, NTAMD64, NTARM64, NTX86.10.0...16299, NTAMD64.10.0...16299, NTARM64.10.0...16299\r\n";

    #[test]
    fn inf_rewrite_matches_the_script() {
        let s = make_inf(SRC, "12A8").unwrap();
        assert!(s.contains("DeviceName = \"iPhone (iphone-mcp)\"\r\n"));
        assert!(s.contains("DeviceID   = \"VID_05AC&PID_12A8\"\r\n"));
        assert!(s.contains("CatalogFile = iphone_mcp_libusb0.cat\r\n"));
        assert!(s.contains("%VendorName% = Devices, NTAMD64, NTAMD64.10.0...16299\r\n"));
        assert!(!s.contains("0B05"));
        assert!(s.contains("DriverVer   = 01/02/2010, 1.4.0.2\r\n"));
    }

    #[test]
    fn inf_rewrite_is_case_insensitive_and_refuses_filters() {
        let s = make_inf(&SRC.replace("DeviceID   =", "deviceid="), "12AB").unwrap();
        assert!(s.contains("VID_05AC&PID_12AB"));
        let bad = format!("{SRC}HKR,,UpperFilters,0x00010000,libusb0\r\n");
        assert!(make_inf(&bad, "12A8").unwrap_err().contains("filter"));
        assert!(make_inf("[Version]\r\n", "12A8").is_err());
    }

    #[test]
    fn serials_do_not_reach_logs() {
        let id = r"USB\VID_05AC&PID_12A8\00008110000E4C49AAAA401E".to_string();
        let ids = [id.clone(), r"USB\VID_05AC&PID_12A8\B".into()];
        assert_eq!(short(&id), "iPhone ...401E");
        let t = mask(&format!("{}: driver x; serial 00008110000e4c49aaaa401e again", id.to_lowercase()), &ids);
        assert_eq!(t, "iPhone ...401E: driver x; serial iPhone ...401E again");
        assert_eq!(mask("B is a letter", &ids), "B is a letter");
    }

    #[test]
    fn bundled_files_are_the_known_ones() {
        assert!(bundled("libusb0.cat").is_ok() && bundled(r"amd64\libusb0.sys").is_ok());
        assert!(bundled(r"amd64\install-filter.exe").is_err() && bundled(r"..\x").is_err());
    }

    #[test]
    fn apple_parent_ids() {
        assert_eq!(is_apple_parent(r"USB\VID_05AC&PID_12A8\00008110000A"), Some("12A8".into()));
        assert_eq!(is_apple_parent(r"usb\vid_05ac&pid_12a8\x"), Some("12A8".into()));
        assert_eq!(is_apple_parent(r"USB\VID_05AC&PID_12A8&MI_00\x"), None);
        assert_eq!(is_apple_parent(r"USB\VID_0B05&PID_190E\x"), None);
        assert_eq!(is_apple_parent(r"USB\VID_05AC&PID_024F\x"), None, "an Apple keyboard");
    }

    #[test]
    fn checks_are_read_only() {
        let _ = check_bound();
        let _ = state_file();
    }
}
