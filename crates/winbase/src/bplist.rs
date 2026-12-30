//! How large a property list gets, before anybody builds it. Items of a binary one may be shared, so some hundred bytes can
//! stand for gigabytes, which the `plist` library builds. Too many levels it refuses itself, since 1.11.

pub struct Limits {
    pub depth: usize,
    pub items: usize,
    /// Of strings and data, once unfolded.
    pub bytes: usize,
}

/// For what lockdown and usbmux say: nothing of it is more than some levels deep.
pub const MESSAGE: Limits = Limits { depth: 32, items: 200_000, bytes: 16 << 20 };

/// A binary list within these limits, or an XML one that is no deeper.
pub fn fits(b: &[u8], most: &Limits) -> bool {
    if b.starts_with(b"bplist") { bounded(b, most) } else { shallow(b, most.depth) }
}

/// Counts what is open. What could hide the end of a list from it is refused: no phone sends it.
fn shallow(b: &[u8], most: usize) -> bool {
    let mut open = 0usize;
    let mut at = 0;
    while let Some(i) = b[at..].iter().position(|c| *c == b'<') {
        let rest = &b[at + i..];
        if rest.starts_with(b"<!--") || rest.starts_with(b"<![") {
            return false;
        }
        if rest.starts_with(b"<dict") || rest.starts_with(b"<array") {
            let end = rest.iter().position(|c| *c == b'>').unwrap_or(rest.len());
            if rest[..end].last() != Some(&b'/') {
                open += 1;
            }
        } else if rest.starts_with(b"</dict") || rest.starts_with(b"</array") {
            open = open.saturating_sub(1);
        }
        if open > most {
            return false;
        }
        at += i + 1;
    }
    true
}

/// Lists of a binary plist may share their items, so a few hundred bytes can stand for gigabytes.
/// This walks it the way a reader would, counting everything as often as it would be built.
pub fn bounded(b: &[u8], most: &Limits) -> bool {
    let Some((b, end)) = b.strip_prefix(b"bplist00").and(b.split_last_chunk::<32>()) else { return false };
    let (size, refs) = (end[6] as usize, end[7] as usize);
    let n = |i: usize| number(&end[i..i + 8]);
    let (Some(count), Some(root), Some(table)) = (n(8), n(16), n(24)) else { return false };
    if !(1..=8).contains(&size) || !(1..=8).contains(&refs) {
        return false;
    }
    let Some(offsets) = count.checked_mul(size).and_then(|n| b.get(table..)?.get(..n)) else { return false };
    Walk { b, offsets, size, refs, items: most.items, bytes: most.bytes }.visit(root, most.depth).is_some()
}

fn number(b: &[u8]) -> Option<usize> {
    b.iter().try_fold(0u64, |a, x| a.checked_mul(256)?.checked_add(*x as u64)).and_then(|n| n.try_into().ok())
}

struct Walk<'a> {
    b: &'a [u8],
    offsets: &'a [u8],
    size: usize,
    refs: usize,
    /// What may still come.
    items: usize,
    bytes: usize,
}

impl Walk<'_> {
    fn visit(&mut self, object: usize, depth: usize) -> Option<()> {
        self.items = self.items.checked_sub(1)?;
        let depth = depth.checked_sub(1)?; // cycles end here too
        let at = object.checked_mul(self.size)?;
        let rest = self.b.get(number(self.offsets.get(at..)?.get(..self.size)?)?..)?;
        let (&kind, mut rest) = rest.split_first()?;
        let mut len = (kind & 15) as usize;
        if matches!(kind >> 4, 4 | 5 | 6 | 0xa | 0xd) && len == 15 {
            let (&n, r) = rest.split_first()?;
            let (n, r) = r.split_at_checked(1 << (n & 3))?;
            (len, rest) = (number(n)?, r);
        }
        let len = match kind >> 4 {
            0..=3 | 8 => return Some(()),
            // UTF-16 can grow by half
            4..=6 => {
                self.bytes = self.bytes.checked_sub(len.checked_mul(if kind >> 4 == 6 { 3 } else { 1 })?)?;
                return Some(());
            }
            0xa => len,
            0xd => len.checked_mul(2)?,
            _ => return None,
        };
        if len > self.items {
            return None;
        }
        let refs = self.refs;
        rest.get(..len.checked_mul(refs)?)?.chunks(refs).try_for_each(|r| self.visit(number(r)?, depth))
    }
}

/// A binary list of so many lists in each other, for tests of those who read one.
pub fn nested(levels: usize) -> Vec<u8> {
    chain(levels, 1)
}

/// The same with each list twice in the one above it: `2^levels - 1` lists in a few bytes.
pub fn shared(levels: usize) -> Vec<u8> {
    chain(levels, 2)
}

fn chain(levels: usize, times: u8) -> Vec<u8> {
    let mut b = b"bplist00".to_vec();
    let mut offsets = Vec::new();
    for i in 0..levels {
        offsets.extend_from_slice(&(b.len() as u32).to_be_bytes()[1..]);
        if i + 1 < levels {
            b.push(0xa0 + times);
            (0..times).for_each(|_| b.extend_from_slice(&(i as u16 + 1).to_be_bytes()));
        } else {
            b.push(0xa0);
        }
    }
    let table = b.len() as u64;
    b.extend(offsets);
    b.extend_from_slice(&[0, 0, 0, 0, 0, 0, 3, 2]);
    for n in [levels as u64, 0, table] {
        b.extend_from_slice(&n.to_be_bytes());
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deep_ones_are_seen() {
        assert!(fits(&nested(32), &MESSAGE) && !fits(&nested(33), &MESSAGE) && !fits(&nested(21_000), &MESSAGE));
        let xml = |n: usize| ["<plist version=\"1.0\">", &"<array>".repeat(n), &"</array>".repeat(n), "</plist>"].concat();
        assert!(fits(xml(32).as_bytes(), &MESSAGE) && !fits(xml(33).as_bytes(), &MESSAGE));
        assert!(fits(&shared(15), &MESSAGE) && !fits(&shared(31), &MESSAGE) && shared(31).len() < 400);
        // many beside each other are no depth
        let flat = format!("<plist><array>{}{}</array></plist>", "<dict><key>a</key></dict>".repeat(500), "<array/>".repeat(500));
        assert!(fits(flat.as_bytes(), &MESSAGE));
        let hidden = format!("<plist>{}</plist>", "<array><![CDATA[</array>]]>".repeat(100));
        assert!(!fits(hidden.as_bytes(), &MESSAGE));
        for junk in [&b""[..], b"<", b"bplist00", b"<dict", b"</array>"] {
            fits(junk, &MESSAGE);
        }
    }
}
