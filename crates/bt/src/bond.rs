//! This PC's Bluetooth records of one phone: its LE bond, the classic record iOS made beside it,
//! and the LE record Windows derived from that one. Removing them never touches another device:
//! "any paired iPhone" is not a target. Needs no elevation.

use windows::core::HSTRING;
use windows::Devices::Enumeration::DeviceUnpairingResultStatus as Status;

pub use crate::hid::ble::Target as Bond;
use crate::{classic, devices};

/// A paired LE record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeRecord {
    pub id: String,
    pub name: String,
}

/// The phone to forget, and what is known of it.
#[derive(Clone, Debug, Default)]
pub struct Selected {
    /// Its LE bond.
    pub device_id: Option<String>,
    /// Its classic address, from lockdown. Without it no classic record is removed: the LE side has a
    /// random address, and two phones can share a name.
    pub classic: Option<u64>,
    /// Names it was seen with. Only to say what may be left over.
    pub names: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Forgotten {
    /// LE device ids unpaired, or already gone.
    pub le: Vec<String>,
    pub classic: Vec<u64>,
    /// Classic records (address, name) that may be this phone's, still there: they have its name, but
    /// its address isn't known. The user decides.
    pub left: Vec<(u64, String)>,
    /// What could not be removed, in plain words.
    pub errors: Vec<String>,
}

/// The phone's address in an LE device id (`BluetoothLE#BluetoothLE<pc>-<phone>`).
pub fn le_id_address(id: &str) -> Option<u64> {
    let hex: String = id.rsplit_once('-')?.1.chars().filter(|c| *c != ':').collect();
    if hex.len() != 12 {
        return None;
    }
    u64::from_str_radix(&hex, 16).ok().filter(|a| *a != 0)
}

/// The phone's address is the bond. The rest of the id is this PC's radio, which changes with the adapter.
pub fn same_bond(a: &str, b: &str) -> bool {
    match (le_id_address(a), le_id_address(b)) {
        (Some(a), Some(b)) => a == b,
        _ => a.eq_ignore_ascii_case(b),
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Targets {
    pub le: Vec<String>,
    pub classic: Vec<u64>,
    pub left: Vec<(u64, String)>,
}

/// Every record that is the selected phone's, by address only. Nothing in `keep` is ever one.
pub fn targets(records: &[LeRecord], classic: &[(u64, String)], phone: &Selected, keep: &[String]) -> Targets {
    let kept_addrs: Vec<u64> = keep.iter().filter_map(|k| le_id_address(k)).collect();
    let kept = |id: &str| keep.iter().any(|k| k.eq_ignore_ascii_case(id)) || le_id_address(id).is_some_and(|a| kept_addrs.contains(&a));
    let mut le: Vec<String> = phone.device_id.iter().filter(|id| !kept(id)).cloned().collect();
    let mine = |le: &[String], id: &str| le.iter().any(|m| m.eq_ignore_ascii_case(id));
    let addrs: Vec<u64> = le.iter().filter_map(|id| le_id_address(id)).chain(phone.classic).collect();
    let names: Vec<&str> = records.iter().filter(|r| mine(&le, &r.id)).map(|r| r.name.trim()).chain(phone.names.iter().map(|n| n.trim())).filter(|n| !n.is_empty()).collect();

    let mut out = Targets::default();
    for (addr, name) in classic.iter().filter(|(a, _)| !kept_addrs.contains(a)) {
        if addrs.contains(addr) {
            out.classic.push(*addr);
        } else if phone.classic.is_none() && names.contains(&name.trim()) {
            out.left.push((*addr, name.trim().into()));
        }
    }
    // the LE record Windows derived from the classic one
    for r in records {
        if le_id_address(&r.id).is_some_and(|a| addrs.contains(&a)) && !kept(&r.id) && !mine(&le, &r.id) {
            le.push(r.id.clone());
        }
    }
    out.le = le;
    out
}

/// Every LE bond on this PC.
pub fn list() -> Result<Vec<Bond>, String> {
    crate::hid::ble::on_winrt(crate::hid::ble::targets::list_targets).map_err(|e| e.to_string())
}

/// An LE record for this device exists. None: unreadable.
pub fn is_bonded(device_id: &str) -> Option<bool> {
    crate::com::ensure_mta();
    let all = devices::find_le_by_pairing(true).ok()?;
    Some(all.iter().filter_map(|d| d.Id().ok()).any(|id| same_bond(&id.to_string(), device_id)))
}

/// Removes this PC's records of one phone. The phone has to forget this PC too, or it keeps using
/// the dead key. `keep`: the bonds of every other known phone (`Links::others`). Blocks for
/// seconds.
pub fn forget(phone: &Selected, keep: &[String]) -> Forgotten {
    let failed = |e: &str| Forgotten { errors: vec![e.into()], ..Forgotten::default() };
    // removing a bond under a running pairing cancels that one
    let Some(_one) = crate::pair::exclusive() else { return failed("a pairing is running: try again when it ended") };
    let (phone, keep) = (phone.clone(), keep.to_vec());
    crate::com::on_mta_thread(move || forget_now(&phone, &keep)).unwrap_or_else(|| failed("Windows gave no answer: restart the PC, then try again"))
}

fn forget_now(phone: &Selected, keep: &[String]) -> Forgotten {
    let records: Vec<LeRecord> = devices::find_le_by_pairing(true)
        .unwrap_or_default()
        .iter()
        .filter_map(|d| Some(LeRecord { id: d.Id().ok()?.to_string(), name: d.Name().map(|n| n.to_string()).unwrap_or_default() }))
        .collect();
    let classic: Vec<(u64, String)> = classic::paired_list().unwrap_or_default().into_iter().map(|s| (s.addr, s.name)).collect();
    let t = targets(&records, &classic, phone, keep);
    let mut out = Forgotten { left: t.left, ..Forgotten::default() };
    let mut gone = |what: &str, r: windows::core::Result<Status>| {
        let why = match r {
            Ok(Status::Unpaired | Status::AlreadyUnpaired) => return true,
            Ok(s) => unpair_failure_text(s.0),
            Err(e) => e.message(),
        };
        out.errors.push(format!("{what}: {why}"));
        false
    };
    let le = t.le.into_iter().filter(|id| gone("Bluetooth LE pairing", devices::unpair(&HSTRING::from(id.as_str()), true))).collect();
    let addrs = t.classic.into_iter().filter(|a| gone("Bluetooth pairing", classic::unpair(*a))).collect();
    (out.le, out.classic) = (le, addrs);
    crate::btlog::log(serde_json::json!({ "forget": { "le": out.le.len(), "classic": out.classic.len(), "left": out.left.len(), "errors": out.errors } }));
    out
}

/// Plain words for a `DeviceUnpairingResultStatus` that is not unpaired.
pub fn unpair_failure_text(status: i32) -> String {
    match status {
        2 => "Windows is already removing it".into(),
        3 => "Windows refused access".into(),
        _ => format!("Windows could not remove it (status {status})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PC: &str = "BluetoothLE#BluetoothLE84:00:00:00:00:03";

    fn id(phone: &str) -> String {
        format!("{PC}-{phone}")
    }
    fn le(phone: &str, name: &str) -> LeRecord {
        LeRecord { id: id(phone), name: name.into() }
    }
    fn c(addr: u64, name: &str) -> (u64, String) {
        (addr, name.into())
    }
    fn phone(device: Option<&str>, classic: Option<u64>, names: &[&str]) -> Selected {
        Selected { device_id: device.map(id), classic, names: names.iter().map(|n| n.to_string()).collect() }
    }

    #[test]
    fn le_id_address_reads_the_phone_side() {
        assert_eq!(le_id_address(&id("63:00:00:00:00:05")), Some(0x630000000005));
        assert_eq!(le_id_address(PC), None);
        assert_eq!(le_id_address("x-00:00:00:00:00:00"), None);
        assert_eq!(le_id_address("x-zz:00:00:00:00:00"), None);
        assert_eq!(le_id_address(""), None);
    }

    #[test]
    fn a_bond_is_the_same_under_another_adapter() {
        let other = format!("BluetoothLE#BluetoothLE84:00:00:00:00:99-{LE}");
        assert!(same_bond(&id(LE), &other) && same_bond(&other, &id(&LE.to_uppercase())));
        assert!(!same_bond(&id(LE), &id(DERIVED)) && !same_bond(PC, &id(LE)));
        assert!(same_bond("x", "X"));
    }

    fn t(le: &[&str], classic: &[u64], left: &[(u64, &str)]) -> Targets {
        Targets { le: le.iter().map(|p| id(p)).collect(), classic: classic.into(), left: left.iter().map(|l| c(l.0, l.1)).collect() }
    }

    const LE: &str = "63:00:00:00:00:05";
    const DERIVED: &str = "f8:00:00:00:00:01";
    const CLASSIC: u64 = 0xf80000000001;

    #[test]
    fn the_phone_and_its_derived_records_go_and_nothing_else() {
        let recs = [
            le(LE, "Sam's iPhone"),
            le(DERIVED, ""),
            le("11:22:33:44:55:66", "Sam's Apple Watch"),
            le("aa:bb:cc:dd:ee:ff", "MX Master"),
            le("01:02:03:04:05:06", "Work iPhone"),
        ];
        let classic = [c(CLASSIC, "Sam's iPhone"), c(0x010203040506, "Work iPhone"), c(0x0a0b0c0d0e0f, "MX Keys")];
        assert_eq!(targets(&recs, &classic, &phone(Some(LE), Some(CLASSIC), &[]), &[]), t(&[LE, DERIVED], &[CLASSIC], &[]));
        // a name on the LE record says nothing, right or wrong
        let junk = [le(LE, "4"), le(DERIVED, "")];
        assert_eq!(targets(&junk, &classic, &phone(Some(LE), Some(CLASSIC), &[]), &[]), t(&[LE, DERIVED], &[CLASSIC], &[]));
    }

    #[test]
    fn without_the_address_a_classic_record_is_only_reported() {
        let recs = [le(LE, "Sam's iPhone"), le(DERIVED, "")];
        let classic = [c(CLASSIC, "Sam's iPhone "), c(2, "Work iPhone")];
        assert_eq!(targets(&recs, &classic, &phone(Some(LE), None, &[]), &[]), t(&[LE], &[], &[(CLASSIC, "Sam's iPhone")]));
        assert_eq!(targets(&[], &classic, &phone(Some(LE), None, &["Work iPhone"]), &[]), t(&[LE], &[], &[(2, "Work iPhone")]));
    }

    #[test]
    fn another_phone_with_the_same_name_stays() {
        // the selected phone has no classic record; the only one is the other iPhone's
        let recs = [le(LE, "iPhone")];
        assert_eq!(targets(&recs, &[c(0xb0b0b0b0b0b0, "iPhone")], &phone(Some(LE), Some(0xa0a0a0a0a0a0), &["iPhone"]), &[]), t(&[LE], &[], &[]));
        let recs = [le(LE, "iPhone"), le("64:00:00:00:00:06", "iPhone")];
        let twins = [c(1, "iPhone"), c(2, "iPhone")];
        assert_eq!(targets(&recs, &twins, &phone(Some(LE), Some(2), &[]), &[]), t(&[LE], &[2], &[]));
        assert_eq!(targets(&recs, &twins, &phone(Some(LE), None, &[]), &[]), t(&[LE], &[], &[(1, "iPhone"), (2, "iPhone")]));
    }

    #[test]
    fn nothing_known_removes_nothing() {
        let recs = [le(LE, "iPhone")];
        let classic = [c(1, "iPhone"), c(3, " ")];
        assert_eq!(targets(&recs, &classic, &Selected::default(), &[]), Targets::default());
        assert_eq!(targets(&recs, &classic, &phone(None, None, &[" "]), &[]), Targets::default());
        // already gone from the list: still tried, it reads AlreadyUnpaired
        assert_eq!(targets(&[], &[], &phone(Some(LE), None, &[]), &[]), t(&[LE], &[], &[]));
    }

    #[test]
    fn kept_phones_stay() {
        let other = "01:02:03:04:05:06";
        let recs = [le(LE, "Sam's iPhone"), le(other, "x")];
        let classic = [c(0x010203040506, "Sam's iPhone")];
        let keep = [id(other)];
        assert_eq!(targets(&recs, &classic, &phone(Some(LE), Some(0x010203040506), &[]), &keep), t(&[LE], &[], &[]));
        assert_eq!(targets(&recs, &classic, &phone(Some(LE), None, &[]), &keep), t(&[LE], &[], &[]));
        assert_eq!(targets(&recs, &classic, &phone(Some(other), None, &[]), &keep), Targets::default());
    }

    #[test]
    fn unpair_failures_read_plainly() {
        assert_eq!(unpair_failure_text(3), "Windows refused access");
        assert!(unpair_failure_text(4).contains("status 4"));
    }
}
