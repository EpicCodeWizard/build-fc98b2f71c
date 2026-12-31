//! What a phone needs to connect again without a PIN: who this PC is, and the one phone's key.
//! Encrypted with DPAPI for this Windows user in `%LOCALAPPDATA%\iphone-mcp\airplay.bin`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData};

use crate::Phone;
use crate::protocol::keys::random_bytes;

#[derive(Clone, Serialize, Deserialize)]
pub struct Saved {
    /// iOS knows a receiver by this and by the public half of `seed`.
    pub mac: [u8; 6],
    pub seed: [u8; 32],
    pub phone: Option<Known>,
}

/// The phone that may connect.
#[derive(Clone, Serialize, Deserialize)]
pub struct Known {
    /// Its Ed25519 key, when it paired with a PIN.
    pub key: Option<[u8; 32]>,
    pub phone: Phone,
}

impl Saved {
    pub fn fresh() -> Saved {
        let mut mac: [u8; 6] = random_bytes();
        // locally administered, unicast
        mac[0] = (mac[0] & 0xfc) | 2;
        Saved { mac, seed: random_bytes(), phone: None }
    }
}

pub fn default_path() -> Option<PathBuf> {
    Some(winbase::setup::sys::local_app_data()?.join("iphone-mcp").join("airplay.bin"))
}

fn crypt(data: &[u8], protect: bool) -> Result<Vec<u8>, String> {
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: `input` outlives the call; `out` is LocalAlloc'd by it and freed once below.
    unsafe {
        let r = if protect {
            CryptProtectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        } else {
            CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        };
        r.map_err(|e| format!("DPAPI: {e}"))?;
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData as *mut _)));
        Ok(v)
    }
}

/// A new identity when there is none that this user can read.
pub fn load(p: &Path) -> Saved {
    let b = std::fs::read(p).ok().and_then(|b| crypt(&b, false).ok());
    b.and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_else(Saved::fresh)
}

pub fn save(p: &Path, s: &Saved) -> Result<(), String> {
    let b = crypt(&serde_json::to_vec(s).map_err(|e| e.to_string())?, true)?;
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    // write, then rename: a crash never leaves half a file
    let tmp = p.with_extension("tmp");
    std::fs::write(&tmp, b).and_then(|_| std::fs::rename(&tmp, p)).map_err(|e| format!("{}: {e}", p.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_is_unreadable_on_disk() {
        let p = std::env::temp_dir().join(format!("iphone-mcp-airplay-{}.bin", std::process::id()));
        let mut s = Saved::fresh();
        assert_eq!(s.mac[0] & 3, 2);
        s.phone = Some(Known { key: Some([9; 32]), phone: Phone { name: "PHONENAME".into(), ..Phone::default() } });
        save(&p, &s).unwrap();
        assert!(!std::fs::read(&p).unwrap().windows(9).any(|w| w == b"PHONENAME"));
        let back = load(&p);
        assert_eq!((back.mac, back.seed, back.phone.unwrap().phone.name), (s.mac, s.seed, "PHONENAME".into()));
        std::fs::write(&p, b"junk").unwrap();
        assert!(load(&p).phone.is_none());
        std::fs::remove_file(&p).unwrap();
    }
}
