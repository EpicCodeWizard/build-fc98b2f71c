//! Which driver packages in Windows' store are ours. `oemN.inf` numbers are reused, and
//! libusb-win32 is public, so nothing is ever removed or installed by its number alone.

use std::path::PathBuf;

use winbase::setup::sys;
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::core::HSTRING;

use crate::sign;

/// What a staged package says it is, and who signed it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Package {
    /// `oem843.inf`
    pub oem: String,
    /// Its name before Windows numbered it.
    pub original: String,
    pub provider: String,
    pub version: String,
    /// Subject of the certificate that signed its catalog.
    pub signer: String,
    pub thumbprint: String,
    /// When it was staged, local time, as `2026-12-27T00:36:46`.
    pub staged: String,
    /// The INF's text, upper case.
    pub text: String,
}

pub const PROVIDER: &str = "libusb-win32";
pub const VERSION: &str = "1.4.0.2";
const MICROSOFT_HARDWARE: &str = "CN=Microsoft Windows Hardware Compatibility Publisher";

impl Package {
    /// The one-phone package this program makes and signs.
    pub fn is_ours(&self) -> bool {
        self.libusb(crate::driver::INF_NAME) && self.signer == sign::SUBJECT
    }

    /// The public package ours builds on. Another program may have staged the same one.
    pub fn is_base(&self) -> bool {
        self.libusb("libusb0.inf") && self.by_microsoft()
    }

    fn by_microsoft(&self) -> bool {
        self.signer.split(", ").any(|p| p == MICROSOFT_HARDWARE)
    }

    fn libusb(&self, name: &str) -> bool {
        self.original.eq_ignore_ascii_case(name) && self.provider == PROVIDER && self.version.ends_with(VERSION)
    }

    /// Apple's own driver for this hardware id.
    pub fn is_apple(&self, hwid: &str) -> bool {
        self.provider.starts_with("Apple") && self.by_microsoft() && self.covers(hwid)
    }

    /// Whether Windows prefers this package to `other` for a device whose hardware id both name:
    /// the lower FeatureScore, then the later date. Both signatures count the same to it.
    pub fn outranks(&self, other: &Package) -> bool {
        (self.feature_score(), std::cmp::Reverse(self.date())) < (other.feature_score(), std::cmp::Reverse(other.date()))
    }

    /// The worst one its INF gives; 0xFF is what a section without one gets.
    fn feature_score(&self) -> u32 {
        let all = self.text.lines().filter_map(|l| l.trim().strip_prefix("FEATURESCORE")?.trim().strip_prefix('=')?.trim().strip_prefix("0X").map(|h| h.to_string()));
        all.map(|h| u32::from_str_radix(h.split(|c: char| !c.is_ascii_hexdigit()).next().unwrap_or(""), 16).unwrap_or(0xff)).max().unwrap_or(0xff)
    }

    /// `(2025, 4, 25)` from `04/25/2025,552.0.0.0`.
    fn date(&self) -> (u32, u32, u32) {
        let mut p = self.version.split(',').next().unwrap_or("").trim().split('/').map(|n| n.parse().unwrap_or(0));
        let (m, d, y) = (p.next().unwrap_or(0), p.next().unwrap_or(0), p.next().unwrap_or(0));
        (y, m, d)
    }

    pub fn covers(&self, hwid: &str) -> bool {
        let hwid = hwid.to_ascii_uppercase();
        // our INF writes the id through a quoted string
        self.text.contains(&hwid) || hwid.rsplit('\\').next().is_some_and(|id| self.text.contains(&format!("\"{id}\"")))
    }
}

/// Exactly `oemN.inf`: the name becomes a path in an elevated process.
pub fn is_oem(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.strip_prefix("oem").and_then(|r| r.strip_suffix(".inf")).is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
}

pub fn path(oem: &str) -> PathBuf {
    sys::system_root().join("INF").join(oem)
}

fn text_of(b: &[u8]) -> String {
    match b {
        [0xff, 0xfe, r @ ..] => String::from_utf16_lossy(&r.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()),
        _ => String::from_utf8_lossy(b).into_owned(),
    }
    .to_ascii_uppercase()
}

/// Reads one staged package. None when there is no such package.
pub fn read(oem: &str) -> Option<Package> {
    if !is_oem(oem) {
        return None;
    }
    let p = path(oem);
    let text = text_of(&std::fs::read(&p).ok()?);
    let staged = std::fs::metadata(&p).and_then(|m| m.created()).map(crate::record::local_time).unwrap_or_default();
    let (original, provider, version) = facts(&HSTRING::from(p.as_os_str()))?;
    // Windows keeps each package's catalog here under the package's number
    let cat = sys::system32().join(r"CatRoot\{F750E6C3-38EE-11D1-85E5-00C04FC295EE}").join(oem.to_ascii_lowercase().replace(".inf", ".cat"));
    let (signer, thumbprint) = sign::signer_of(&cat).unwrap_or_default();
    Some(Package { oem: oem.to_ascii_lowercase(), original, provider, version, signer, thumbprint, staged, text })
}

/// (original name, provider, version) as Windows reads them.
fn facts(file: &HSTRING) -> Option<(String, String, String)> {
    // SAFETY: buffers are sized by the calls before them; the INF handle is closed on every path.
    unsafe {
        let mut need = 0u32;
        let _ = SetupGetInfInformationW(file.as_ptr().cast(), INFINFO_INF_NAME_IS_ABSOLUTE, None, 0, Some(&mut need));
        // u64 storage keeps the struct aligned
        let mut buf = vec![0u64; (need as usize).div_ceil(8).max(1)];
        let info = buf.as_mut_ptr() as *mut SP_INF_INFORMATION;
        SetupGetInfInformationW(file.as_ptr().cast(), INFINFO_INF_NAME_IS_ABSOLUTE, Some(info), need, None).ok()?;
        let mut o = SP_ORIGINAL_FILE_INFO_W { cbSize: size_of::<SP_ORIGINAL_FILE_INFO_W>() as u32, ..Default::default() };
        SetupQueryInfOriginalFileInformationW(info, 0, None, &mut o).ok()?;
        let inf = SetupOpenInfFileW(file, None, INF_STYLE_WIN4, None);
        if inf.is_null() {
            return None;
        }
        let line = |key: &str| {
            let mut b = [0u16; 512];
            SetupGetLineTextW(None, Some(inf), &HSTRING::from("Version"), &HSTRING::from(key), Some(&mut b), None).ok().map(|()| sys::from_wide(&b))
        };
        let r = (sys::from_wide(&o.OriginalInfName), line("Provider").unwrap_or_default(), line("DriverVer").unwrap_or_default());
        SetupCloseInfFile(inf);
        Some(r)
    }
}

/// Every staged package whose INF mentions `needle` (upper case).
pub fn staged(needle: &str) -> Vec<Package> {
    let Ok(dir) = std::fs::read_dir(sys::system_root().join("INF")) else { return Vec::new() };
    let names = dir.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| is_oem(n));
    names.filter(|n| std::fs::read(path(n)).is_ok_and(|b| text_of(&b).contains(needle))).filter_map(|n| read(&n)).collect()
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn ours(oem: &str) -> Package {
        Package {
            oem: oem.into(),
            original: crate::driver::INF_NAME.into(),
            provider: PROVIDER.into(),
            version: format!("01/09/2026, {VERSION}"),
            signer: sign::SUBJECT.into(),
            thumbprint: "AB".into(),
            staged: "2026-12-27T00:36:49".into(),
            text: "DEVICEID   = \"VID_05AC&PID_12A8\"".into(),
        }
    }

    pub fn base(oem: &str) -> Package {
        Package {
            original: "libusb0.inf".into(),
            signer: format!("C=US, O=Microsoft Corporation, {MICROSOFT_HARDWARE}"),
            staged: "2026-12-27T00:36:46".into(),
            text: String::new(),
            ..ours(oem)
        }
    }

    pub fn apple(oem: &str) -> Package {
        Package {
            original: "appleusb.inf".into(),
            provider: "Apple, Inc.".into(),
            version: "04/25/2025,552.0.0.0".into(),
            text: "%X%=Y, USB\\VID_05AC&PID_12A8\nFEATURESCORE=0X7F\n".into(),
            ..base(oem)
        }
    }

    #[test]
    fn a_number_is_not_an_identity() {
        let hw = r"USB\VID_05ac&PID_12a8";
        assert!(ours("oem1.inf").is_ours() && !ours("oem1.inf").is_base() && ours("oem1.inf").covers(hw));
        assert!(base("oem1.inf").is_base() && !base("oem1.inf").is_ours());
        assert!(apple("oem1.inf").is_apple(hw) && !apple("oem1.inf").is_apple(r"USB\VID_05AC&PID_12AB"));
        let sonar = Package { original: "sonar.apo.inf".into(), provider: "SteelSeries".into(), ..ours("oem777.inf") };
        assert!(!sonar.is_ours() && !sonar.is_base());
        assert!(!Package { signer: "CN=somebody".into(), ..ours("oem1.inf") }.is_ours());
        assert!(!Package { version: "1.2.6.0".into(), ..base("oem1.inf") }.is_base());
    }

    #[test]
    fn windows_ranking() {
        let (a, old) = (apple("oem1.inf"), ours("oem2.inf"));
        let new = Package { version: format!("{},{VERSION}", crate::driver::DRIVER_DATE), ..old.clone() };
        assert!(a.outranks(&old) && a.outranks(&new) && !old.outranks(&a));
        // without a score only the date decides, and the older package of ours is newer than Apple's
        let plain = Package { text: r"USB\VID_05AC&PID_12A8".into(), ..a };
        assert!(!plain.outranks(&old) && plain.outranks(&new));
        assert!(!Package { version: "junk".into(), ..plain }.outranks(&new));
    }

    #[test]
    fn names() {
        for ok in ["oem1.inf", "OEM843.INF"] {
            assert!(is_oem(ok));
        }
        for bad in ["", "usb.inf", "oem.inf", r"oem1\..\..\x.inf", "oem1.inf.x", "oemx.inf"] {
            assert!(!is_oem(bad), "{bad}");
        }
        assert!(read(r"oem1\..\x.inf").is_none());
    }

    /// Reads this PC's store; changes nothing.
    #[test]
    fn any_apple_or_libusb_package_here_reads_sensibly() {
        for p in staged("LIBUSB0.SYS").iter().chain(&staged("VID_05AC&PID_12A8")) {
            assert!(is_oem(&p.oem) && !p.original.is_empty() && !p.provider.is_empty() && !p.signer.is_empty(), "{} {} {}", p.oem, p.original, p.signer);
        }
    }
}
