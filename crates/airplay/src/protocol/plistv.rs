//! Checked binary plists. Every body from the phone goes through [`parse`]: binary only, and nothing
//! is built before [`bounded`] has seen how large it gets. No panic reaches the caller.

use plist::{Dictionary, Value};

/// The largest real body is about 2 KB.
pub const MAX_BODY: usize = 32 << 10;
/// A real SETUP is four deep.
const MAX_DEPTH: usize = 12;
const MAX_ITEMS: usize = 4096;
/// Of strings and data, once unfolded.
const MAX_BYTES: usize = 64 << 10;

pub fn parse(body: &[u8]) -> Result<Value, String> {
    if body.len() > MAX_BODY {
        return Err(format!("plist of {} bytes is too large", body.len()));
    }
    if !bounded(body) {
        return Err("not a binary plist, or one that is damaged, too deep or too large".into());
    }
    match std::panic::catch_unwind(|| Value::from_reader(std::io::Cursor::new(body))) {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(e)) => Err(format!("bad plist: {e}")),
        Err(_) => Err("bad plist".into()),
    }
}

/// See [`winbase::bplist`].
pub fn bounded(b: &[u8]) -> bool {
    winbase::bplist::bounded(b, &winbase::bplist::Limits { depth: MAX_DEPTH * 40, items: MAX_ITEMS, bytes: MAX_BYTES })
}

/// A dictionary body; anything else is an error.
pub fn parse_dict(body: &[u8]) -> Result<Dictionary, String> {
    match parse(body)? {
        Value::Dictionary(d) => Ok(d),
        _ => Err("plist is not a dictionary".into()),
    }
}

pub fn to_binary(v: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    // writing into a Vec only fails for values we never build (dates out of range)
    let _ = v.to_writer_binary(&mut out);
    out
}

pub fn dict_binary(d: Dictionary) -> Vec<u8> {
    to_binary(&Value::Dictionary(d))
}

/// An integer of either sign as i128.
pub fn int(v: &Value) -> Option<i128> {
    v.as_signed_integer().map(i128::from).or_else(|| v.as_unsigned_integer().map(i128::from))
}

pub fn get_int(d: &Dictionary, key: &str) -> Option<i128> {
    d.get(key).and_then(int)
}

/// A u64 as the sender meant it: plist stores large IDs as negative signed integers.
pub fn get_u64_bits(d: &Dictionary, key: &str) -> Option<u64> {
    let v = d.get(key)?;
    v.as_unsigned_integer().or_else(|| v.as_signed_integer().map(|x| x as u64))
}

pub fn get_data<'a>(d: &'a Dictionary, key: &str) -> Option<&'a [u8]> {
    d.get(key).and_then(Value::as_data)
}

pub fn get_str<'a>(d: &'a Dictionary, key: &str) -> Option<&'a str> {
    d.get(key).and_then(Value::as_string)
}

pub fn uint(v: u64) -> Value {
    Value::Integer(v.into())
}

pub fn dict(pairs: Vec<(&str, Value)>) -> Dictionary {
    pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

/// The `type` of every entry of `streams`, ignoring malformed entries.
pub fn stream_types(d: &Dictionary) -> Vec<i128> {
    d.get("streams")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|s| s.as_dictionary().and_then(|x| get_int(x, "type"))).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As many arrays inside each other as fit in a body, on the smallest stack we use.
    #[test]
    fn nesting_does_not_overflow_the_stack() {
        let n = (MAX_BODY - 64) / 5;
        let mut b = b"bplist00".to_vec();
        let mut at = Vec::new();
        for i in 0..n {
            at.push(b.len() as u16);
            b.push(0xa1);
            b.extend_from_slice(&(i as u16 + 1).to_be_bytes());
        }
        at.push(b.len() as u16);
        b.push(0x09);
        let table = b.len() as u64;
        at.iter().for_each(|a| b.extend_from_slice(&a.to_be_bytes()));
        b.extend_from_slice(&[0, 0, 0, 0, 0, 0, 2, 2]);
        b.extend_from_slice(&(at.len() as u64).to_be_bytes());
        b.extend_from_slice(&0u64.to_be_bytes());
        b.extend_from_slice(&table.to_be_bytes());
        assert!(b.len() <= MAX_BODY);
        std::thread::spawn(move || assert!(parse(&b).is_err())).join().unwrap();
    }

    #[test]
    fn limits_and_garbage() {
        assert!(parse(b"").is_err());
        assert!(parse(b"bplist00").is_err());
        assert!(parse(b"<?xml version=\"1.0\"?><plist/>").is_err());
        let mut v = Value::Integer(1.into());
        for _ in 0..20 {
            v = Value::Array(vec![v]);
        }
        assert!(parse(&to_binary(&v)).unwrap_err().contains("deep"));
        let d = dict(vec![("streamConnectionID", Value::Integer((-5i64).into()))]);
        let back = parse_dict(&dict_binary(d)).unwrap();
        assert_eq!(get_u64_bits(&back, "streamConnectionID"), Some((-5i64) as u64));
    }
}
