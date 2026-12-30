//! Our own pair records, encrypted with DPAPI for the current user in
//! `%LOCALAPPDATA%\\iphone-mcp\\pair`.

use std::path::PathBuf;
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};

fn dir() -> Option<PathBuf> {
    Some(winbase::setup::sys::local_app_data()?.join("iphone-mcp").join("pair"))
}

fn path(udid: &str) -> Option<PathBuf> {
    // a udid is hex and dashes: nothing else may reach a file name
    let ok = !udid.is_empty() && udid.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-');
    ok.then(dir).flatten().map(|d| d.join(format!("{udid}.bin")))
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
        let plain = std::slice::from_raw_parts_mut(out.pbData, out.cbData as usize);
        let v = plain.to_vec();
        super::wipe(plain);
        let _ = LocalFree(Some(HLOCAL(out.pbData as *mut _)));
        Ok(v)
    }
}

/// Saves a pair record plist for this phone.
pub fn save(udid: &str, record: &[u8]) -> Result<(), String> {
    let p = path(udid).ok_or("not a phone id")?;
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    std::fs::write(&p, crypt(record, true)?).map_err(|e| format!("{}: {e}", p.display()))
}

/// The plist saved for this phone, if there is one this user can read.
pub fn load(udid: &str) -> Option<Vec<u8>> {
    crypt(&std::fs::read(path(udid)?).ok()?, false).ok()
}

pub fn forget(udid: &str) -> bool {
    path(udid).is_some_and(|p| std::fs::remove_file(p).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dpapi_round_trip_hides_the_plaintext() {
        let secret = b"<plist>-----BEGIN RSA PRIVATE KEY-----</plist>";
        let c = crypt(secret, true).unwrap();
        assert!(!c.windows(5).any(|w| w == b"BEGIN"));
        assert_eq!(crypt(&c, false).unwrap(), secret);
        assert!(crypt(b"junk", false).is_err());
    }

    #[test]
    fn only_a_udid_becomes_a_path() {
        assert!(path("00008110-000000000000001E").is_some());
        assert!(path("..\\x").is_none() && path("").is_none());
    }
}
