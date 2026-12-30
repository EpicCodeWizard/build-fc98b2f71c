//! Whether this PC uses an iPhone as its internet connection. On Apple's driver a phone also shows up as a network
//! adapter ("Apple Mobile Device Ethernet"), and Windows can prefer it to Wi-Fi. Only looks, never changes anything.

use windows::Win32::Foundation::NO_ERROR;
use windows::Win32::NetworkManagement::IpHelper::{ConvertInterfaceLuidToGuid, FreeMibTable, GetIpForwardTable2, MIB_IPFORWARD_TABLE2};
use windows::Win32::Networking::WinSock::AF_UNSPEC;
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
use windows::core::GUID;

use super::{pnp, sys};

/// Windows' list of network connections: a key per adapter, by GUID, that names its device.
const NET: &str = r"SYSTEM\CurrentControlSet\Control\Network\{4D36E972-E325-11CE-BFC1-08002BE10318}";

/// The network function of an iPhone, by USB vendor and product. Names differ by language and version.
pub fn is_phone_adapter(instance_id: &str) -> bool {
    let up = instance_id.to_ascii_uppercase();
    let Some(rest) = up.strip_prefix(r"USB\VID_05AC&PID_12A") else { return false };
    rest.starts_with(|c: char| c.is_ascii_hexdigit()) && rest[1..].starts_with("&MI_")
}

fn device_of(adapter: &str) -> Option<String> {
    sys::reg_string(HKEY_LOCAL_MACHINE, &format!(r"{NET}\{adapter}\Connection"), "PnPInstanceID", sys::View::Default)
}

/// An iPhone is plugged in whose network adapter is turned off in Device Manager. Builds before 28 December 2026 could do
/// that when they gave a phone back; ours neither turns it off nor on.
pub fn turned_off() -> bool {
    let all = sys::reg_subkeys(HKEY_LOCAL_MACHINE, NET, sys::View::Default);
    let phones = all.iter().filter_map(|a| device_of(a)).filter(|d| is_phone_adapter(d));
    phones.into_iter().any(|d| pnp::status(&d).present && pnp::device(&d).is_some_and(|d| d.disabled))
}

/// Where the user turns it on again.
pub const TURNED_OFF: &str = "The iPhone's network adapter is turned off in Windows, perhaps by an older version of iphone-mcp. This version changes nothing about it. To turn it on: Device Manager > Network adapters > Apple Mobile Device Ethernet > Enable device";

fn text(g: &GUID) -> String {
    let d = g.data4;
    format!("{{{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}", g.data1, g.data2, g.data3, d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7])
}

/// The adapters that default routes go through, IPv4 and IPv6.
fn default_routes() -> Result<Vec<String>, String> {
    let mut table: *mut MIB_IPFORWARD_TABLE2 = std::ptr::null_mut();
    // SAFETY: Windows allocates the table, which is read within its count and freed once.
    unsafe {
        let r = GetIpForwardTable2(AF_UNSPEC, &mut table);
        if r != NO_ERROR || table.is_null() {
            return Err(format!("the routes could not be read: {}", r.0));
        }
        let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize);
        let mut v: Vec<String> = rows
            .iter()
            .filter(|r| r.DestinationPrefix.PrefixLength == 0)
            .filter_map(|r| {
                let mut g = GUID::zeroed();
                (ConvertInterfaceLuidToGuid(&r.InterfaceLuid, &mut g) == NO_ERROR).then(|| text(&g))
            })
            .collect();
        FreeMibTable(table.cast());
        v.sort();
        v.dedup();
        Ok(v)
    }
}

fn first_phone(routes: &[String], device: impl Fn(&str) -> Option<String>) -> Option<String> {
    routes.iter().filter_map(|r| device(r)).find(|d| is_phone_adapter(d))
}

/// The iPhone adapter that a default route of this PC goes through. None: the internet does not come from a phone.
pub fn through_phone() -> Result<Option<String>, String> {
    Ok(first_phone(&default_routes()?, device_of))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phone_is_told_by_its_ids_and_not_by_a_name() {
        assert!(is_phone_adapter(r"USB\VID_05AC&PID_12A8&MI_02\7&1a2b&0&0002"));
        assert!(is_phone_adapter(r"usb\vid_05ac&pid_12ab&mi_04\x"));
        for other in [r"USB\VID_05AC&PID_12A8\0000811000000000", r"USB\VID_05AC&PID_1402&MI_00\x", r"USB\VID_0BDA&PID_8153\x", r"PCI\VEN_8086&DEV_51F1\x", r"USB\VID_05AC&PID_12A", ""] {
            assert!(!is_phone_adapter(other), "{other}");
        }
    }

    #[test]
    fn either_address_family_counts() {
        let device = |r: &str| match r {
            "wifi" => Some(r"PCI\VEN_8086&DEV_51F1\x".to_string()),
            "phone" => Some(r"USB\VID_05AC&PID_12A8&MI_02\x".to_string()),
            _ => None,
        };
        let v = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(first_phone(&v(&["wifi", "vpn"]), device), None);
        // an IPv6 route beside Wi-Fi's IPv4 one is enough
        assert!(first_phone(&v(&["wifi", "phone"]), device).is_some());
        assert_eq!(first_phone(&[], device), None);
    }

    #[test]
    fn this_pc_can_be_asked_without_changing_anything() {
        let routes = default_routes().unwrap();
        assert!(routes.iter().all(|r| r.len() == 38 && r.starts_with('{')), "{routes:?}");
        through_phone().unwrap();
        turned_off();
        assert_eq!(text(&GUID::from_u128(0x4d36e972_e325_11ce_bfc1_08002be10318)), "{4D36E972-E325-11CE-BFC1-08002BE10318}");
    }
}
