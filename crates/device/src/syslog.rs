//! Lines of the phone's system log: `Dec 27 10:00:00 iPhone SpringBoard(FrontBoard)[58] <Notice>: text`.

/// Undoes vis(3), which the relay applies to everything outside ASCII: `\M-b\M^@` and `\134`.
pub(crate) fn readable(s: &str) -> String {
    if !s.contains('\\') {
        return s.to_owned();
    }
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        let ctrl = |c: u8| if c == b'?' { 0x7f } else { c & 0x1f };
        let octal = |c: u8| (b'0'..=b'7').contains(&c);
        let (c, n) = match &b[i..] {
            [b'\\', b'M', b'-', c, ..] => (c | 0x80, 4),
            [b'\\', b'M', b'^', c, ..] => (ctrl(*c) | 0x80, 4),
            [b'\\', b'^', c, ..] => (ctrl(*c), 3),
            [b'\\', x @ b'0'..=b'3', y, z, ..] if octal(*y) && octal(*z) => ((x - b'0') << 6 | (y - b'0') << 3 | (z - b'0'), 4),
            [b'\\', b'\\', ..] => (b'\\', 2),
            [c, ..] => (*c, 1),
            [] => break,
        };
        out.push(c);
        i += n;
    }
    String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// `SpringBoard` in the example above.
pub(crate) fn process(line: &str) -> Option<&str> {
    if !matches!(line.as_bytes(), [_, _, _, b' ', _, _, b' ', _, _, b':', _, _, b':', _, _, b' ', ..]) {
        return None;
    }
    let (_host, rest) = line.get(16..)?.split_once(' ')?;
    let (name, pid) = rest.split_once('[')?;
    pid.split_once(']')?.0.parse::<u32>().ok()?;
    Some(name.split('(').next().unwrap_or(name).trim())
}

/// The line as text if it passes. Both filters ignore case.
pub(crate) fn pass(raw: &str, of: Option<&str>, contains: Option<&str>) -> Option<String> {
    let raw = raw.trim_matches(['\0', '\n', '\r']);
    if raw.is_empty() || of.is_some_and(|p| !process(raw).is_some_and(|q| q.eq_ignore_ascii_case(p.trim()))) {
        return None;
    }
    let s = readable(raw);
    contains.is_none_or(|c| s.to_lowercase().contains(&c.to_lowercase())).then_some(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fuzz::{bytes, Rng};

    const LINE: &str = "Dec 27 10:00:00 iPhone SpringBoard(FrontBoard)[58] <Notice>: caf\\M-C\\M-) \\M-b\\M^@\\M^S a\\134b";

    #[test]
    fn filters_and_decodes() {
        assert_eq!(process(LINE), Some("SpringBoard"));
        assert_eq!(process("Dec 27 10:00:00 iPhone kernel[0] <Debug>: x[1]"), Some("kernel"));
        assert_eq!(process("Dec 27 10:00:00 iPhone My App[7] <Debug>: x"), Some("My App"));
        assert_eq!(process("rest of a longer message [1]"), None);
        let s = pass(LINE, Some("springboard"), Some("CAFÉ \u{2013}")).unwrap();
        assert!(s.ends_with("café \u{2013} a\\b"), "{s}");
        assert!(pass(LINE, Some("Spring"), None).is_none());
        assert!(pass(LINE, None, Some("tea")).is_none());
        assert!(pass("\0\n", None, None).is_none());
    }

    #[test]
    fn random_text() {
        let mut r = Rng(3);
        for _ in 0..20_000 {
            let mut b = bytes(&mut r, 120);
            for x in &mut b {
                if r.next().is_multiple_of(4) {
                    *x = b"\\M-^[]( 0137"[(r.next() % 12) as usize];
                }
            }
            let s = String::from_utf8_lossy(&b);
            pass(&s, Some("x"), Some("y"));
            pass(&s, None, None);
        }
        for i in 0..LINE.len() {
            pass(&LINE[..i], None, Some("a"));
        }
    }
}
