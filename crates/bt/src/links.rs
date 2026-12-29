//! Which Bluetooth bond belongs to which phone. Names collide and an iPhone's LE identity is not
//! its classic address, so only a pointer seen moving on one phone's screen proves it.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};

use crate::bond::le_id_address;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Link {
    pub udid: String,
    /// Windows device id of the phone's LE bond.
    pub device_id: String,
    /// The pointer was seen moving on this phone's screen. Never tap while this is false.
    pub verified: bool,
}

pub struct Links {
    file: Option<PathBuf>,
    all: Mutex<Vec<Link>>,
}

/// The phone's address is the bond. The rest of the id is this PC's radio.
fn same_bond(a: &str, b: &str) -> bool {
    match (le_id_address(a), le_id_address(b)) {
        (Some(a), Some(b)) => a == b,
        _ => a.eq_ignore_ascii_case(b),
    }
}

impl Links {
    /// `%LOCALAPPDATA%\iphone-mcp\links.json`.
    pub fn open() -> Links {
        match winbase::setup::sys::local_app_data() {
            Some(d) => Links::open_at(&d.join("iphone-mcp").join("links.json")),
            None => Links { file: None, all: Mutex::default() },
        }
    }

    /// A missing or damaged file is an empty store: the pointer test fills it again.
    pub fn open_at(file: &Path) -> Links {
        let all = std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Links { file: Some(file.into()), all: Mutex::new(all) }
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Link>> {
        self.all.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn all(&self) -> Vec<Link> {
        self.lock().clone()
    }

    pub fn of_phone(&self, udid: &str) -> Option<Link> {
        self.lock().iter().find(|l| l.udid == udid).cloned()
    }

    pub fn of_device(&self, device_id: &str) -> Option<Link> {
        self.lock().iter().find(|l| same_bond(&l.device_id, device_id)).cloned()
    }

    /// Each phone has one bond and each bond one phone: older links of either are dropped.
    pub fn set(&self, udid: &str, device_id: &str, verified: bool) -> std::io::Result<()> {
        self.change(|all| {
            all.retain(|l| l.udid != udid && !same_bond(&l.device_id, device_id));
            all.push(Link { udid: udid.into(), device_id: device_id.into(), verified });
        })
    }

    /// The phone paired again: the pointer test has to run again.
    pub fn unverify(&self, device_id: &str) -> std::io::Result<()> {
        self.change(|all| all.iter_mut().filter(|l| same_bond(&l.device_id, device_id)).for_each(|l| l.verified = false))
    }

    pub fn remove(&self, udid: &str) -> std::io::Result<()> {
        self.change(|all| all.retain(|l| l.udid != udid))
    }

    /// The bonds of every other phone, to keep in `bond::forget`.
    pub fn others(&self, udid: &str) -> Vec<String> {
        self.lock().iter().filter(|l| l.udid != udid).map(|l| l.device_id.clone()).collect()
    }

    /// The change holds in memory even when the file can't be written.
    fn change(&self, f: impl FnOnce(&mut Vec<Link>)) -> std::io::Result<()> {
        let mut all = self.lock();
        let before = all.clone();
        f(&mut all);
        let Some(file) = self.file.as_ref().filter(|_| *all != before) else { return Ok(()) };
        if let Some(d) = file.parent() {
            std::fs::create_dir_all(d)?;
        }
        let tmp = file.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&*all)?)?;
        std::fs::rename(tmp, file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "BluetoothLE#BluetoothLE84:00:00:00:00:03-63:00:00:00:00:05";
    const B: &str = "BluetoothLE#BluetoothLE84:00:00:00:00:03-64:00:00:00:00:06";

    #[test]
    fn one_bond_per_phone_and_one_phone_per_bond() {
        let dir = std::env::temp_dir().join(format!("iphone-mcp-links-{}", std::process::id()));
        let file = dir.join("links.json");
        let l = Links::open_at(&file);
        l.set("one", A, true).unwrap();
        l.set("two", B, true).unwrap();
        assert_eq!(l.others("one"), [B]);
        // the pointer test says A is phone two's
        l.set("two", A, true).unwrap();
        assert_eq!(l.of_phone("one"), None);
        assert_eq!(l.of_device(B), None);
        // another radio in this PC, the same phone
        let moved = A.replace("84:00", "85:11");
        assert_eq!(l.of_device(&moved).unwrap().udid, "two");
        l.unverify(&moved).unwrap();
        assert_eq!(Links::open_at(&file).all(), [Link { udid: "two".into(), device_id: A.into(), verified: false }]);
        l.remove("two").unwrap();
        assert!(Links::open_at(&file).all().is_empty());
        std::fs::write(&file, b"{oops").unwrap();
        assert!(Links::open_at(&file).all().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
