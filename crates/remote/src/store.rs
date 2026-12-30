//! Two files of this Windows user, and who writes them: the settings with the keys (the commands only), encrypted by Windows
//! for this user, and what the link did last (the link only), which holds nothing private.
//!
//! A third file says that remote access is on, and until when.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData};

use crate::keys::Hash;

/// It goes off by itself after this.
pub const HOURS: u64 = 8;

#[derive(Clone, Serialize, Deserialize)]
pub struct Settings {
    pub relay: String,
    pub name: String,
    pub pc_key: String,
    /// Of the key the client uses. The key itself is shown once and kept nowhere.
    pub client: Hash,
    /// The hash the relay got at the registration.
    pub registered: Option<Hash>,
    /// Only until the relay has answered the registration, so that a lost answer costs neither name nor invitation.
    pub waiting: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct On {
    /// Another one for each `remote on`.
    pub id: String,
    /// Seconds since 1970.
    pub until: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// The link's process.
    pub pid: u32,
    pub connected: bool,
    /// What it stopped for, or can't get past.
    pub trouble: Option<String>,
    /// The client key's hash that the relay uses, if this link changed it.
    pub confirmed: Option<Hash>,
    /// The last calls: when, and which tool. Nothing of their content.
    pub calls: Vec<(u64, String)>,
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn crypt(data: &[u8], protect: bool) -> Result<Vec<u8>, String> {
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: `input` outlives the call; `out` is allocated by it, wiped and freed once below.
    unsafe {
        let r = if protect {
            CryptProtectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        } else {
            CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        };
        r.map_err(|e| format!("Windows could not {} the keys: {e}", if protect { "encrypt" } else { "read" }))?;
        let b = std::slice::from_raw_parts_mut(out.pbData, out.cbData as usize);
        let v = b.to_vec();
        winbase::wipe(b);
        let _ = LocalFree(Some(HLOCAL(out.pbData as *mut _)));
        Ok(v)
    }
}

#[derive(Clone, Debug)]
pub struct Store {
    dir: PathBuf,
    copy: String,
}

impl Store {
    /// In `dir`, for this program or a side-by-side test copy of it.
    pub fn new(dir: &Path, copy: Option<&str>) -> Store {
        Store { dir: dir.into(), copy: copy.map(|c| format!("-{c}")).unwrap_or_default() }
    }

    fn file(&self, what: &str) -> PathBuf {
        self.dir.join(format!("remote-{what}{}.{}", self.copy, if what == "keys" { "bin" } else { "json" }))
    }

    pub fn keys_file(&self) -> PathBuf {
        self.file("keys")
    }

    fn write(&self, what: &str, b: &[u8]) -> Result<(), String> {
        let (p, tmp) = (self.file(what), self.dir.join(format!("remote-{what}{}.tmp", self.copy)));
        let e = |e: std::io::Error| format!("{}: {e}", p.display());
        std::fs::create_dir_all(&self.dir).map_err(e)?;
        // write, then rename: never half a file
        std::fs::write(&tmp, b).and_then(|_| std::fs::rename(&tmp, &p)).map_err(e)
    }

    fn json<T: DeserializeOwned>(&self, what: &str) -> Option<T> {
        serde_json::from_slice(&std::fs::read(self.file(what)).ok()?).ok()
    }

    /// Ok(None): never registered. Err: there are keys, and this user can't read them.
    pub fn settings(&self) -> Result<Option<Settings>, String> {
        let b = match std::fs::read(self.keys_file()) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("{}: {e}", self.keys_file().display())),
        };
        let mut b = crypt(&b, false)?;
        let s = serde_json::from_slice(&b).map_err(|_| "the file with the keys is damaged".to_string());
        winbase::wipe(&mut b);
        s.map(Some)
    }

    pub fn keep(&self, s: &Settings) -> Result<(), String> {
        let mut b = serde_json::to_vec(s).map_err(|e| e.to_string())?;
        let c = crypt(&b, true);
        winbase::wipe(&mut b);
        self.write("keys", &c?)
    }

    pub fn forget(&self) {
        for f in ["keys", "on", "state"] {
            let _ = std::fs::remove_file(self.file(f));
        }
    }

    /// For [`HOURS`] from now.
    pub fn turn_on(&self) -> Result<On, String> {
        let mut b = [0u8; 8];
        getrandom::fill(&mut b).map_err(|e| e.to_string())?;
        let on = On { id: format!("{:016x}", u64::from_be_bytes(b)), until: now() + HOURS * 3600 };
        self.write("on", &serde_json::to_vec(&on).map_err(|e| e.to_string())?)?;
        Ok(on)
    }

    pub fn turn_off(&self) -> Result<(), String> {
        match std::fs::remove_file(self.file("on")) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {e}", self.file("on").display())),
            _ => Ok(()),
        }
    }

    /// None: off, or its time is over. A clock that was set back doesn't make it longer.
    pub fn on(&self) -> Option<On> {
        self.json::<On>("on").filter(|o| (1..=HOURS * 3600).contains(&o.until.saturating_sub(now())))
    }

    pub fn state(&self) -> State {
        self.json("state").unwrap_or_default()
    }

    pub fn tell(&self, s: &State) {
        // only for `remote status`: worth no failure
        let _ = serde_json::to_vec(s).map(|b| self.write("state", &b));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys;

    fn store() -> Store {
        Store::new(&std::env::temp_dir().join(format!("iphone-mcp-remote-{}", keys::hex(&keys::hash(&keys::fresh("t").unwrap())))), Some("t"))
    }

    #[test]
    fn keys_are_unreadable_on_disk_and_go_with_forget() {
        let s = store();
        assert!(s.settings().unwrap().is_none());
        let k = keys::fresh(keys::PC).unwrap();
        s.keep(&Settings { relay: "https://relay.test".into(), name: "sam".into(), pc_key: k.clone(), client: [1; 32], registered: None, waiting: None }).unwrap();
        let raw = std::fs::read(s.keys_file()).unwrap();
        for t in [k.as_str(), "sam", "relay.test"] {
            assert!(!raw.windows(t.len()).any(|w| w == t.as_bytes()), "{t}");
        }
        assert_eq!(s.settings().unwrap().unwrap().pc_key, k);
        std::fs::write(s.keys_file(), b"junk").unwrap();
        assert!(s.settings().is_err(), "damaged is not the same as never registered");
        s.forget();
        assert!(s.settings().unwrap().is_none());
        std::fs::remove_dir_all(&s.dir).unwrap();
    }

    #[test]
    fn on_ends_by_itself_and_a_changed_clock_makes_it_no_longer() {
        let s = store();
        assert!(s.on().is_none());
        let a = s.turn_on().unwrap();
        assert_eq!(s.on(), Some(a.clone()));
        assert_ne!(s.turn_on().unwrap().id, a.id);
        for until in [now(), now() - 5, now() + HOURS * 3600 + 60] {
            s.write("on", &serde_json::to_vec(&On { until, ..a.clone() }).unwrap()).unwrap();
            assert!(s.on().is_none(), "{until}");
        }
        s.turn_on().unwrap();
        s.turn_off().unwrap();
        s.turn_off().unwrap();
        assert!(s.on().is_none());
        std::fs::remove_dir_all(&s.dir).unwrap();
    }
}
