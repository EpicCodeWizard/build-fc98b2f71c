//! Keys are 32 random bytes made on this PC. The relay only ever stores their hashes.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

/// For the MCP client.
pub const CLIENT: &str = "imk_";
/// For this PC's link.
pub const PC: &str = "imp_";
/// Given out by who runs the relay; good for one name.
pub const INVITATION: &str = "imi_";

pub type Hash = [u8; 32];

pub fn fresh(kind: &str) -> Result<String, String> {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).map_err(|e| format!("Windows gave no random bytes: {e}"))?;
    let k = format!("{kind}{}", URL_SAFE_NO_PAD.encode(b));
    winbase::wipe(&mut b);
    Ok(k)
}

pub fn is(kind: &str, key: &str) -> bool {
    key.strip_prefix(kind).is_some_and(|k| k.len() == 43 && URL_SAFE_NO_PAD.decode(k).is_ok_and(|b| b.len() == 32))
}

/// Over the whole key, with its prefix.
pub fn hash(key: &str) -> Hash {
    Sha256::digest(key.as_bytes()).into()
}

pub fn hex(h: &Hash) -> String {
    h.iter().map(|b| format!("{b:02x}")).collect()
}

/// `authorization` is the header's value. In the same time whatever is wrong with the key.
pub fn opens(authorization: &str, client: &Hash) -> bool {
    let key = authorization.strip_prefix("Bearer ").unwrap_or_default();
    hash(key).ct_eq(client).into()
}

/// The form the relay takes. Whether a name is free or reserved only the relay knows.
pub fn name_fits(n: &str) -> bool {
    (3..=32).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') && !n.starts_with('-') && !n.ends_with('-') && !n.contains("--")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_have_the_protocols_form() {
        let (a, b) = (fresh(CLIENT).unwrap(), fresh(CLIENT).unwrap());
        assert!(a != b && a.len() == 47 && is(CLIENT, &a) && !is(PC, &a));
        assert!(!is(CLIENT, &a[..46]) && !is(CLIENT, &format!("{a}A")) && !is(CLIENT, &a.replace("imk_", "")));
        assert!(!is(CLIENT, &format!("imk_{}", "/".repeat(43))));
        assert_eq!(hex(&hash("abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn only_the_whole_key_opens() {
        let k = fresh(CLIENT).unwrap();
        let h = hash(&k);
        assert!(opens(&format!("Bearer {k}"), &h));
        for bad in [k.clone(), format!("bearer {k}"), format!("Bearer  {k}"), format!("Bearer {k} "), format!("Bearer {}", &k[..46]), String::new(), "Bearer ".into()] {
            assert!(!opens(&bad, &h));
        }
    }

    #[test]
    fn names() {
        for ok in ["sam", "a-1", "0ab", &"x".repeat(32)] {
            assert!(name_fits(ok), "{ok}");
        }
        for bad in ["", "ab", "Sam", "-sam", "sam-", "s--m", "s_m", "s m", "säm", "a/b", &"x".repeat(33)] {
            assert!(!name_fits(bad), "{bad}");
        }
    }
}
