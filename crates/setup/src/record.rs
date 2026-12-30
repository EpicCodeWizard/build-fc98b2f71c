//! The undo record: what was changed on this PC, written before or right after each change.
//!
//! It says where to look, never what to do: names in it are checked against what they name now
//! before anything is touched, so a stale or forged record can't harm another program.

use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::folder::{Folder, read_plain};

/// Key names are fixed, so older records still load.
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct State {
    pub created: String,
    pub hwid: String,
    pub device: Option<String>,
    pub original_driver: Option<String>,
    pub libusb0_service_existed: bool,
    pub ms_package: Option<String>,
    pub our_package: Option<String>,
    pub cert_thumbprint: Option<String>,
    pub amds_stopped: bool,
    pub filters_removed: Vec<String>,
    /// Every phone this record's package was put on.
    pub devices: Vec<String>,
    /// The libusb-win32 package was staged before us, so it stays. None: an older record.
    pub ms_package_existed: Option<bool>,
    /// The helper process that made the last bind: only it returns the phones when it ends.
    pub holder: Option<String>,
}

impl State {
    pub fn phones(&self) -> impl Iterator<Item = &String> {
        self.devices.iter().chain(self.device.iter().filter(|d| !self.devices.contains(d)))
    }
}

#[derive(Debug, PartialEq)]
#[allow(clippy::large_enum_variant)] // one at a time, never stored
pub enum Loaded {
    None,
    Found(State),
    /// There is a record, but it is torn or somebody else's.
    Unusable(String),
}

const NOW: &str = "state.json";
const BEFORE: &str = "state.prev.json";

fn parse(b: &[u8]) -> Result<State, String> {
    let b = b.strip_prefix(b"\xef\xbb\xbf").unwrap_or(b);
    let s: State = serde_json::from_slice(b).map_err(|e| format!("the undo record is damaged: {e}"))?;
    if s.created.is_empty() { Err("the undo record is empty".into()) } else { Ok(s) }
}

pub fn load(f: &Folder) -> Loaded {
    let mut why = None;
    for name in [NOW, BEFORE] {
        match f.read(name).and_then(|b| b.map(|b| parse(&b)).transpose()) {
            Ok(Some(s)) => return Loaded::Found(s),
            Ok(None) => {}
            Err(e) => why = why.or(Some(e)),
        }
    }
    why.map_or(Loaded::None, Loaded::Unusable)
}

/// For a command that isn't elevated, which may read the record and not open its folder. Only to see whether there is
/// something to do: the helper reads it again.
pub fn peek(dir: &std::path::Path) -> Option<State> {
    [NOW, BEFORE].iter().find_map(|name| parse(&read_plain(&dir.join(name)).ok()?).ok())
}

/// Whole or not at all, with the version before it kept.
pub fn save(f: &Folder, s: &State) -> Result<(), String> {
    if let Ok(Some(b)) = f.read(NOW)
        && parse(&b).is_ok()
    {
        f.replace(BEFORE, &b)?;
    }
    f.replace(NOW, &serde_json::to_vec_pretty(s).map_err(|e| e.to_string())?)
}

pub fn clear(f: &Folder) -> Result<(), String> {
    // the older one first: alone it would look like the record in force
    f.remove(BEFORE)?;
    f.remove(NOW)
}

/// `2026-12-27T00:36:46`, local: sorts by time.
pub fn local_time(t: SystemTime) -> String {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    // 100 ns units from 1601 to 1970
    let units = t.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_nanos() as u64 / 100 + 116_444_736_000_000_000;
    let ft = FILETIME { dwLowDateTime: units as u32, dwHighDateTime: (units >> 32) as u32 };
    let (mut utc, mut l) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    // SAFETY: plain conversions between local structs.
    unsafe {
        let _ = FileTimeToSystemTime(&ft, &mut utc);
        let _ = SystemTimeToTzSpecificLocalTime(None, &utc, &mut l);
    }
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}", l.wYear, l.wMonth, l.wDay, l.wHour, l.wMinute, l.wSecond)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::folder::{Trust, tests::{grant, tmp}};

    /// The older code's record, in shape and order.
    pub const OLD: &str = r#"{
  "created": "2026-12-27T00:36:44",
  "hwid": "USB\\VID_05AC&PID_12A8",
  "device": "USB\\VID_05AC&PID_12A8\\000081100000000000000002",
  "originalDriver": "oem648.inf",
  "libusb0ServiceExisted": false,
  "msPackage": "oem777.inf",
  "ourPackage": "oem843.inf",
  "certThumbprint": "00AA00AA00AA00AA00AA00AA00AA00AA00AA00AA",
  "amdsStopped": true,
  "filtersRemoved": [
    "AppleLowerFilter"
  ]
}"#;

    #[test]
    fn an_older_record_in_an_open_folder_is_repaired_and_read() {
        let base = tmp("old");
        std::fs::create_dir_all(base.join(r"iphone-mcp\driver")).unwrap();
        // what %ProgramData% hands down: users may add files and folders
        grant(&base.join("iphone-mcp"), "*S-1-5-32-545:(OI)(CI)RX");
        grant(&base.join("iphone-mcp"), "*S-1-5-32-545:(CI)(WD,AD,WEA,WA)");
        std::fs::write(base.join(r"iphone-mcp\driver\state.json"), OLD).unwrap();
        let f = Folder::open(&base, &["iphone-mcp", "driver"], Trust::me(), false).unwrap().unwrap();
        let Loaded::Found(s) = load(&f) else { panic!("{:?}", load(&f)) };
        assert_eq!((s.ms_package.as_deref(), s.ms_package_existed, s.holder.as_deref()), (Some("oem777.inf"), None, None));
        assert_eq!(s.phones().count(), 1);
        save(&f, &s).unwrap();
        assert_eq!(load(&f), Loaded::Found(s));
        drop(f);
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn torn_records_fall_back_to_the_one_before() {
        let base = tmp("torn");
        let f = Folder::open(&base, &["d"], Trust::me(), true).unwrap().unwrap();
        assert_eq!(load(&f), Loaded::None);
        let one = State { created: "1".into(), ..State::default() };
        let two = State { created: "2".into(), ..State::default() };
        save(&f, &one).unwrap();
        save(&f, &two).unwrap();
        for torn in [&b""[..], b"{\"created\": \"3", &[0; 300], b"{}"] {
            f.create("state.json", torn).unwrap();
            assert_eq!(load(&f), Loaded::Found(one.clone()));
        }
        // saving over a torn one keeps the good older one
        save(&f, &two).unwrap();
        assert_eq!(load(&f), Loaded::Found(two));
        f.create("state.json", b"").unwrap();
        f.create("state.prev.json", b"x").unwrap();
        assert!(matches!(load(&f), Loaded::Unusable(_)));
        clear(&f).unwrap();
        assert_eq!(load(&f), Loaded::None);
        drop(f);
        std::fs::remove_dir_all(&base).unwrap();
    }
}
