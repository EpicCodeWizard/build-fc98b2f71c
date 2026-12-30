//! Pairing with a PIN the phone's user types in (`POST /pair-setup-pin`), Apple's variant of
//! SRP-6a: 2048-bit group, SHA-1, a 40-byte session key.
//!
//! 1. `{method: "pin", user}` gets `{pk: B, salt}`
//! 2. `{pk: A, proof: M1}` gets `{proof: M2}`; a wrong PIN shows here
//! 3. `{epk, authTag}`, the phone's Ed25519 key under AES-GCM, gets ours the same way
//!
//! After that the phone proves that key with pair-verify, now and on every later connection.
//! The steps follow UxPlay's `srp.c` (from csrp, MIT, (c) 2013 Tom Cocagne) and `pairing.c` (LGPL-2.1+).

use aes_gcm::aead::{AeadInPlace, KeyInit};
use aes_gcm::aead::consts::U16;
use num_bigint::BigUint;
use plist::{Dictionary, Value};
use sha1::{Digest, Sha1};

use super::keys::{random_bytes, sha512_16};
use super::plistv::{dict, get_data, get_str};

type Gcm = aes_gcm::AesGcm<aes::Aes128, U16>;

/// RFC 5054, 2048 bits. The generator is 2.
const N: &str = "AC6BDB41324A9A9BF166DE5E1389582FAF72B6651987EE07FC3192943DB56050A37329CBB4\
A099ED8193E0757767A13DD52312AB4B03310DCD7F48A9DA04FD50E8083969EDB767B0CF60\
95179A163AB3661A05FBD5FAAAE82918A9962F0B93B855F97993EC975EEAA80D740ADBF4FF\
747359D041D5C33EA71D281E446B14773BCA97B43A23FB801676BD207A436C6481F1D2B907\
8717461A5B9D32E688F87748544523B524B0D57D5EA77A2775D2ECFA032CFBDBF52FB37861\
60279004E57AE6AF874E7303CE53299CCC041C7BC308D82A5698F3A8D0C38271AE35F8E9DB\
FBB694B5C803D89F7AE435DE236D525F54759B65E372FCD68EF20FA7111F9E4AFF73";
const SIZE: usize = 256;

fn n() -> BigUint {
    BigUint::parse_bytes(N.as_bytes(), 16).expect("a constant")
}

fn sha(parts: &[&[u8]]) -> [u8; 20] {
    let mut h = Sha1::new();
    parts.iter().for_each(|p| h.update(p));
    h.finalize().into()
}

fn padded(x: &BigUint) -> [u8; SIZE] {
    let b = x.to_bytes_be();
    let mut out = [0; SIZE];
    out[SIZE - b.len()..].copy_from_slice(&b);
    out
}

fn k() -> BigUint {
    BigUint::from_bytes_be(&sha(&[&padded(&n()), &padded(&2u8.into())]))
}

fn x(salt: &[u8], user: &str, pin: &str) -> BigUint {
    BigUint::from_bytes_be(&sha(&[salt, &sha(&[user.as_bytes(), b":", pin.as_bytes()])]))
}

/// Both proofs and the session key, the same on both sides.
struct Keys {
    m1: [u8; 20],
    m2: [u8; 20],
    session: [u8; 40],
}

fn keys(user: &str, salt: &[u8], a: &BigUint, b: &BigUint, s: &BigUint) -> Keys {
    let (s, a, b) = (s.to_bytes_be(), a.to_bytes_be(), b.to_bytes_be());
    let mut session = [0; 40];
    session[..20].copy_from_slice(&sha(&[&s, &[0, 0, 0, 0]]));
    session[20..].copy_from_slice(&sha(&[&s, &[0, 0, 0, 1]]));
    let mut group = sha(&[&n().to_bytes_be()]);
    group.iter_mut().zip(sha(&[&[2]])).for_each(|(x, y)| *x ^= y);
    let m1 = sha(&[&group, &sha(&[user.as_bytes()]), salt, &a, &b, &session]);
    Keys { m1, m2: sha(&[&a, &m1, &session]), session }
}

fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

/// The key exchange of step 3. Each direction has its own IV, counted up from the derived one.
fn sealed(session: &[u8; 40], count: u8) -> (Gcm, [u8; 16]) {
    let key = sha512_16(&[b"Pair-Setup-AES-Key", session]);
    let mut iv = sha512_16(&[b"Pair-Setup-AES-IV", session]);
    iv[15] = iv[15].wrapping_add(count);
    (Gcm::new(&key.into()), iv)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    /// Not what this protocol sends.
    Malformed,
    WrongPin,
}

#[derive(Default)]
enum Stage {
    #[default]
    Start,
    Challenged { user: String, salt: [u8; 16], v: BigUint, b: BigUint, public: BigUint },
    Proven([u8; 40]),
}

/// One connection's pairing.
#[derive(Default)]
pub struct Setup(Stage);

pub enum Answer {
    Go(Dictionary),
    /// The last step: the phone's Ed25519 key too.
    Paired(Dictionary, [u8; 32]),
}

impl Setup {
    /// `pin`: the one on display. It is good for one attempt: take it away after a `WrongPin`.
    pub fn handle(&mut self, d: &Dictionary, pin: Option<&str>, our_key: &[u8; 32]) -> Result<Answer, Refused> {
        if let (Some("pin"), Some(user)) = (get_str(d, "method"), get_str(d, "user")) {
            let pin = pin.ok_or(Refused::WrongPin)?;
            if user.is_empty() || user.len() > 64 {
                return Err(Refused::Malformed);
            }
            let (a, stage) = challenge(user, pin);
            self.0 = stage;
            return Ok(Answer::Go(a));
        }
        match (std::mem::take(&mut self.0), get_data(d, "pk"), get_data(d, "proof"), get_data(d, "epk"), get_data(d, "authTag")) {
            (Stage::Challenged { user, salt, v, b, public }, Some(a), Some(proof), ..) => {
                // the PIN may have been used up on another connection since
                pin.ok_or(Refused::WrongPin)?;
                let n = n();
                let a = BigUint::from_bytes_be(a.get(..SIZE.min(a.len())).unwrap_or_default());
                if &a % &n == BigUint::ZERO || a >= n {
                    return Err(Refused::Malformed);
                }
                let u = BigUint::from_bytes_be(&sha(&[&padded(&a), &padded(&public)]));
                let s = (&a * v.modpow(&u, &n)).modpow(&b, &n);
                let k = keys(&user, &salt, &a, &public, &s);
                if !same(proof, &k.m1) {
                    return Err(Refused::WrongPin);
                }
                self.0 = Stage::Proven(k.session);
                Ok(Answer::Go(dict(vec![("proof", Value::Data(k.m2.to_vec()))])))
            }
            (Stage::Proven(session), _, _, Some(epk), Some(tag)) => {
                let mut key: [u8; 32] = epk.try_into().map_err(|_| Refused::Malformed)?;
                let tag: [u8; 16] = tag.try_into().map_err(|_| Refused::Malformed)?;
                let (gcm, iv) = sealed(&session, 1);
                gcm.decrypt_in_place_detached(&iv.into(), b"", &mut key, &tag.into()).map_err(|_| Refused::Malformed)?;
                let mut ours = *our_key;
                let (gcm, iv) = sealed(&session, 2);
                let tag = gcm.encrypt_in_place_detached(&iv.into(), b"", &mut ours).map_err(|_| Refused::Malformed)?;
                Ok(Answer::Paired(dict(vec![("epk", Value::Data(ours.to_vec())), ("authTag", Value::Data(tag.to_vec()))]), key))
            }
            _ => Err(Refused::Malformed),
        }
    }
}

fn challenge(user: &str, pin: &str) -> (Dictionary, Stage) {
    let n = n();
    // numbers lose leading zero bytes on the way through the phone's arithmetic: have none
    let salt = loop {
        let s: [u8; 16] = random_bytes();
        if s[0] != 0 {
            break s;
        }
    };
    let v = BigUint::from(2u8).modpow(&x(&salt, user, pin), &n);
    let (b, public) = loop {
        let b = BigUint::from_bytes_be(&random_bytes::<32>());
        let public = (k() * &v + BigUint::from(2u8).modpow(&b, &n)) % &n;
        if public.bits() > (SIZE as u64 - 1) * 8 {
            break (b, public);
        }
    };
    let answer = dict(vec![("pk", Value::Data(public.to_bytes_be())), ("salt", Value::Data(salt.to_vec()))]);
    (answer, Stage::Challenged { user: user.into(), salt, v, b, public })
}

/// Four random digits.
pub fn new_pin() -> String {
    loop {
        let v = u16::from_be_bytes(random_bytes());
        if v < 60000 {
            return format!("{:04}", v % 10000);
        }
    }
}

/// The phone's side, for tests.
#[doc(hidden)]
pub mod client {
    use super::*;

    pub struct Client {
        pub user: String,
        a: BigUint,
        public: BigUint,
        keys: Option<Keys>,
    }

    impl Client {
        pub fn new(user: &str) -> Client {
            let a = BigUint::from_bytes_be(&random_bytes::<32>());
            Client { user: user.into(), public: BigUint::from(2u8).modpow(&a, &n()), a, keys: None }
        }

        pub fn hello(&self) -> Dictionary {
            dict(vec![("method", "pin".into()), ("user", self.user.clone().into())])
        }

        pub fn proof(&mut self, r: &Dictionary, pin: &str) -> Dictionary {
            let n = n();
            let (salt, b) = (get_data(r, "salt").unwrap(), BigUint::from_bytes_be(get_data(r, "pk").unwrap()));
            let x = x(salt, &self.user, pin);
            let u = BigUint::from_bytes_be(&sha(&[&padded(&self.public), &padded(&b)]));
            let kgx = (k() * BigUint::from(2u8).modpow(&x, &n)) % &n;
            let s = ((&b + &n - kgx) % &n).modpow(&(&self.a + u * x), &n);
            let k = keys(&self.user, salt, &self.public, &b, &s);
            let d = dict(vec![("pk", Value::Data(self.public.to_bytes_be())), ("proof", Value::Data(k.m1.to_vec()))]);
            self.keys = Some(k);
            d
        }

        pub fn key(&self, r: &Dictionary, mut key: [u8; 32]) -> Dictionary {
            let k = self.keys.as_ref().unwrap();
            assert_eq!(get_data(r, "proof"), Some(&k.m2[..]), "the receiver knows the PIN too");
            let (gcm, iv) = sealed(&k.session, 1);
            let tag = gcm.encrypt_in_place_detached(&iv.into(), b"", &mut key).unwrap();
            dict(vec![("epk", Value::Data(key.to_vec())), ("authTag", Value::Data(tag.to_vec()))])
        }

        pub fn done(&self, r: &Dictionary) -> [u8; 32] {
            let mut key: [u8; 32] = get_data(r, "epk").unwrap().try_into().unwrap();
            let tag: [u8; 16] = get_data(r, "authTag").unwrap().try_into().unwrap();
            let (gcm, iv) = sealed(&self.keys.as_ref().unwrap().session, 2);
            gcm.decrypt_in_place_detached(&iv.into(), b"", &mut key, &tag.into()).unwrap();
            key
        }
    }
}

#[cfg(test)]
mod tests {
    use super::client::Client;
    use super::*;

    fn go(a: Result<Answer, Refused>) -> Dictionary {
        match a {
            Ok(Answer::Go(d)) => d,
            Ok(_) => panic!("too early"),
            Err(e) => panic!("{e:?}"),
        }
    }

    #[test]
    fn the_right_pin_exchanges_keys() {
        for _ in 0..3 {
            let (mut s, mut c, pin) = (Setup::default(), Client::new("AA:BB:CC:DD:EE:FF"), new_pin());
            let r = go(s.handle(&c.hello(), Some(&pin), &[5; 32]));
            let r = go(s.handle(&c.proof(&r, &pin), Some(&pin), &[5; 32]));
            let Ok(Answer::Paired(r, key)) = s.handle(&c.key(&r, [9; 32]), Some(&pin), &[5; 32]) else { panic!() };
            assert_eq!(key, [9; 32]);
            assert_eq!(c.done(&r), [5; 32]);
        }
    }

    #[test]
    fn a_wrong_pin_or_order_does_not() {
        let (mut s, mut c) = (Setup::default(), Client::new("x"));
        let r = go(s.handle(&c.hello(), Some("1234"), &[5; 32]));
        assert!(matches!(s.handle(&c.proof(&r, "1235"), Some("1234"), &[5; 32]), Err(Refused::WrongPin)));
        // one attempt per challenge
        assert!(matches!(s.handle(&c.proof(&r, "1234"), Some("1234"), &[5; 32]), Err(Refused::Malformed)));
        assert!(matches!(s.handle(&c.hello(), None, &[5; 32]), Err(Refused::WrongPin)), "no PIN is on display");
        let skip = dict(vec![("epk", Value::Data(vec![0; 32])), ("authTag", Value::Data(vec![0; 16]))]);
        assert!(matches!(Setup::default().handle(&skip, Some("1"), &[5; 32]), Err(Refused::Malformed)));
        // A = 0 and A = N would make the key known without the PIN
        for a in [vec![0u8; 256], n().to_bytes_be()] {
            let mut s = Setup::default();
            go(s.handle(&c.hello(), Some("1234"), &[5; 32]));
            let d = dict(vec![("pk", Value::Data(a)), ("proof", Value::Data(vec![0; 20]))]);
            assert!(matches!(s.handle(&d, Some("1234"), &[5; 32]), Err(Refused::Malformed)));
        }
    }

    #[test]
    fn pins_are_four_digits() {
        assert!((0..200).map(|_| new_pin()).all(|p| p.len() == 4 && p.bytes().all(|b| b.is_ascii_digit())));
    }
}
