//! Any character, as UTF-16 units of the HID Unicode page. iOS puts them into the text field past the
//! hardware layout and past an input method. Apple's own HID driver reads the page, but nothing is
//! promised to anyone, so each phone has to prove it (`Tuning::unicode`).
//!
//! One unit per report. Half of a pair goes alone like any other: both in one report gave stray marks
//! on phones of others. A unit counts when it changes, so equal ones need a zero between them.

use bt::hid::usage::REPORT_ID_UNICODE;
use bt::hid::EncodedReport;

/// So much of a text fits between two looks at the screen.
pub const PIECE: usize = 100;

pub fn unit(u: u16) -> EncodedReport {
    EncodedReport::new(REPORT_ID_UNICODE, u.to_le_bytes().to_vec())
}

/// A text as units. Wiped when dropped, like keys.
pub struct Units {
    units: Vec<u16>,
    chars: usize,
}

impl Drop for Units {
    fn drop(&mut self) {
        winbase::wipe(&mut self.units);
    }
}

impl std::fmt::Debug for Units {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Units")
    }
}

impl Units {
    /// As given, not normalised: é stays one character or two. Err: what is no text, once each.
    pub fn of(s: &str) -> Result<Units, Vec<char>> {
        // room for all: growing would leave a copy behind
        let mut out = Units { units: Vec::with_capacity(s.len()), chars: 0 };
        let mut bad = Vec::new();
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            // CR and CR LF are one line break
            let c = match c {
                '\r' if chars.peek() == Some(&'\n') => continue,
                '\r' => '\n',
                c => c,
            };
            // zero means nothing, and the last two of each plane are no characters
            if (c.is_control() && !matches!(c, '\n' | '\t')) || c as u32 & 0xFFFE == 0xFFFE {
                if !bad.contains(&c) {
                    bad.push(c);
                }
                continue;
            }
            out.units.extend_from_slice(c.encode_utf16(&mut [0; 2]));
            out.chars += 1;
        }
        if bad.is_empty() { Ok(out) } else { Err(bad) }
    }

    /// Characters in it.
    pub fn chars(&self) -> usize {
        self.chars
    }

    /// The characters done after `n` units.
    pub fn whole(&self, n: usize) -> usize {
        self.units[..n.min(self.units.len())].iter().filter(|u| !(0xD800..0xDC00).contains(*u)).count()
    }

    /// What to send, and how many units are done once it arrived. A zero first, for whatever an earlier
    /// text left, and one at the end.
    pub fn reports(&self) -> impl Iterator<Item = (u16, usize)> + '_ {
        let mut last = 0;
        let units = self.units.iter().enumerate().flat_map(move |(n, &u)| {
            let again = (std::mem::replace(&mut last, u) == u).then_some((0, n));
            again.into_iter().chain([(u, n + 1)])
        });
        [(0, 0)].into_iter().chain(units).chain([(0, self.units.len())])
    }
}

/// A mark on the character before it.
fn mark(c: char) -> bool {
    matches!(c as u32,
        0x0300..=0x036F | 0x0483..=0x0489 | 0x0591..=0x05C7 | 0x0610..=0x061A | 0x064B..=0x065F | 0x0670 | 0x06D6..=0x06ED
        | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x200C | 0x200D | 0x20D0..=0x20FF | 0x3099 | 0x309A | 0xFE00..=0xFE0F | 0xFE20..=0xFE2F
        // skin tones and tags
        | 0x1F3FB..=0x1F3FF | 0xE0020..=0xE01EF)
}

/// May go together with the one before it: a flag is two letters, and syllables of Indic and South East
/// Asian scripts, Tibetan and old Hangul are several.
fn built(c: char) -> bool {
    matches!(c as u32, 0x0900..=0x109F | 0x1100..=0x11FF | 0x1780..=0x17FF | 0x1A20..=0x1AAF | 0xA960..=0xA97F | 0xD7B0..=0xD7FF | 0x1F1E6..=0x1F1FF)
}

/// The text in pieces of at most `most` units, for a look at the screen between them. Never cuts a
/// pair, an emoji sequence, an accent from its letter or a syllable: such a piece is longer instead.
pub fn pieces(s: &str, most: usize) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut from, mut units, mut before) = (0, 0, '\0');
    // the last places to cut: after a space, and anywhere allowed
    let (mut space, mut any) = (None, None);
    for (i, c) in s.char_indices() {
        if i > from && !mark(c) && (!built(c) || before.is_whitespace()) && before != '\u{200D}' && !(before == '\r' && c == '\n') {
            any = Some((i, units));
            if before.is_whitespace() {
                space = any;
            }
        }
        units += c.len_utf16();
        if units > most.max(1) {
            // a space close to the end does better than the middle of a word
            if let Some((at, n)) = space.filter(|p| p.1 * 2 > most).or(any) {
                out.push(&s[from..at]);
                (from, units) = (at, units - n);
                (space, any) = (None, None);
            }
        }
        before = c;
    }
    if from < s.len() {
        out.push(&s[from..]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent(s: &str) -> Vec<u16> {
        Units::of(s).unwrap().reports().map(|r| r.0).collect()
    }

    /// The text as a phone reads the reports: a unit counts when it differs from the one before.
    fn read(reports: &[u16]) -> String {
        let mut last = 0;
        let got: Vec<u16> = reports.iter().filter_map(|&u| (std::mem::replace(&mut last, u) != u && u != 0).then_some(u)).collect();
        String::from_utf16(&got).unwrap()
    }

    const FAMILY: &str = "👨‍👩‍👧‍👦";

    #[test]
    fn units_pairs_and_zeros() {
        assert_eq!(sent("ß"), [0, 0xDF, 0]);
        assert_eq!(sent("aab"), [0, 0x61, 0, 0x61, 0x62, 0]);
        assert_eq!(sent("🥹"), [0, 0xD83E, 0xDD79, 0]);
        assert_eq!(sent("a\r\nb\rc\t"), [0, 0x61, 0x0A, 0x62, 0x0A, 0x63, 0x09, 0]);
        assert_eq!(sent(""), [0, 0]);
        assert_eq!(Units::of("a\0b\u{1b}\0\u{ffff}\u{1fffe}").unwrap_err(), ['\0', '\u{1b}', '\u{ffff}', '\u{1fffe}']);
    }

    #[test]
    fn every_character_and_sequences_arrive_as_written() {
        let all: String = (1..=0x10FFFFu32).filter_map(char::from_u32).filter(|c| *c != '\r' && Units::of(c.encode_utf8(&mut [0; 4])).is_ok()).collect();
        assert!(all.chars().count() > 1_111_000);
        assert_eq!(read(&sent(&all)), all);
        for s in ["ÄÖÜß ẞ", "İıĞğ", "e\u{301}é", "नमस्ते", "שָׁלוֹם", "مرحبا بك", "👍🏽👍🏽", FAMILY, "🇩🇪🇩🇪", "漢字かな한글", "ssss  \n\n"] {
            assert_eq!(read(&sent(s)), s);
        }
    }

    #[test]
    fn counts_whole_characters() {
        let u = Units::of("a👍b").unwrap();
        assert_eq!((u.chars(), [0, 1, 2, 3, 4, 9].map(|n| u.whole(n))), (3, [0, 1, 1, 2, 3, 3]));
        assert_eq!(u.reports().map(|r| r.1).collect::<Vec<_>>(), [0, 1, 2, 3, 4, 4]);
    }

    #[test]
    fn pieces_keep_what_belongs_together() {
        let family = FAMILY.repeat(3);
        assert_eq!(pieces(&family, 10), [FAMILY; 3], "11 units each, and none is cut");
        assert_eq!(pieces("one two three", 8), ["one two ", "three"]);
        assert_eq!(pieces("abcdefgh", 3), ["abc", "def", "gh"]);
        assert_eq!(pieces("ae\u{301}ae\u{301}", 2), ["a", "e\u{301}", "a", "e\u{301}"]);
        assert_eq!(pieces("👍🏽👍🏽", 4), ["👍🏽", "👍🏽"]);
        assert!(pieces("", 5).is_empty());
        assert_eq!(pieces("नमस्ते दुनिया", 8), ["नमस्ते ", "दुनिया"]);
        assert_eq!(pieces("🇩🇪 🇫🇷", 5), ["🇩🇪 ", "🇫🇷"]);
        let mut x = 7u32;
        let bits = ["a", " ", "\n", "\r\n", "é", "e\u{301}", "👍🏽", FAMILY, "🇫🇷", "नमस्ते", "漢", "ab cd"];
        for most in [1, 5, 40, 100] {
            for _ in 0..500 {
                let s: String = (0..60).map(|_| { x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); bits[(x >> 16) as usize % bits.len()] }).collect();
                let p = pieces(&s, most);
                assert_eq!(p.concat(), s);
                assert!(p.iter().all(|p| !p.is_empty() && !p.starts_with(mark)));
                // longer only when nothing in it may be cut
                assert!(p.iter().all(|p| p.encode_utf16().count() <= most.max(110)), "{most}");
            }
        }
    }
}
