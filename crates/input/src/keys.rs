//! Characters and named keys as HID keyboard usages.

use bt::hid::usage::REPORT_ID_KEYBOARD;
use bt::hid::EncodedReport;

pub const CTRL: u8 = 0x01;
pub const SHIFT: u8 = 0x02;
pub const ALT: u8 = 0x04;
pub const CMD: u8 = 0x08;

pub const CAPS_LOCK: u8 = 0x39;

/// Modifier bits and one key usage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Stroke {
    pub mods: u8,
    pub usage: u8,
}

impl Stroke {
    pub fn down(self) -> EncodedReport {
        EncodedReport::new(REPORT_ID_KEYBOARD, vec![self.mods, 0, self.usage, 0, 0, 0, 0, 0])
    }
}

/// Every key up.
pub fn up() -> EncodedReport {
    EncodedReport::new(REPORT_ID_KEYBOARD, vec![0; 8])
}

/// A text as keys. It may be a passcode, so it is wiped when dropped.
pub struct Strokes(Vec<Stroke>);

impl std::ops::Deref for Strokes {
    type Target = [Stroke];
    fn deref(&self) -> &[Stroke] {
        &self.0
    }
}

impl std::fmt::Debug for Strokes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Strokes")
    }
}

impl Drop for Strokes {
    fn drop(&mut self) {
        winbase::wipe(&mut self.0);
    }
}

/// What a hardware keyboard layout of the phone types with which key.
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    pub name: &'static str,
    /// None: no key makes this character.
    pub stroke: fn(char) -> Option<Stroke>,
}

pub const US: Layout = Layout { name: "us", stroke: us_char };
pub static LAYOUTS: &[Layout] = &[US];

impl Layout {
    pub fn named(name: &str) -> Option<Layout> {
        LAYOUTS.iter().find(|l| l.name.eq_ignore_ascii_case(name)).copied()
    }

    /// The strokes that type `s`, or every character of it that can't be typed, once each.
    pub fn strokes(&self, s: &str) -> Result<Strokes, Vec<char>> {
        // room for all: growing would leave a copy behind
        let mut out = Strokes(Vec::with_capacity(s.len()));
        let mut bad = Vec::new();
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            // CR and CR LF are one Return
            let c = match c {
                '\r' if chars.peek() == Some(&'\n') => continue,
                '\r' => '\n',
                c => c,
            };
            // Esc and Backspace are keys, not text
            match (self.stroke)(c).filter(|_| !c.is_control() || matches!(c, '\n' | '\t')) {
                Some(st) => out.0.push(st),
                None if bad.contains(&c) => {}
                None => bad.push(c),
            }
        }
        if bad.is_empty() { Ok(out) } else { Err(bad) }
    }
}

/// The stroke that types `c` on a US keyboard; None when the layout has no key for it.
pub fn us_char(c: char) -> Option<Stroke> {
    const PLAIN: &str = "1234567890\n\u{1b}\u{8}\t -=[]\\";
    const PLAIN2: &str = ";'`,./";
    const SHIFTED: &str = "!@#$%^&*()";
    const SHIFTED2: &str = "_+{}|";
    const SHIFTED3: &str = ":\"~<>?";
    let at = |s: &str, base: u8, mods: u8| s.chars().position(|x| x == c).map(|i| Stroke { mods, usage: base + i as u8 });
    match c {
        'a'..='z' => Some(Stroke { mods: 0, usage: 0x04 + (c as u8 - b'a') }),
        'A'..='Z' => Some(Stroke { mods: SHIFT, usage: 0x04 + (c as u8 - b'A') }),
        _ => at(PLAIN, 0x1E, 0)
            .or_else(|| at(PLAIN2, 0x33, 0))
            .or_else(|| at(SHIFTED, 0x1E, SHIFT))
            .or_else(|| at(SHIFTED2, 0x2D, SHIFT))
            .or_else(|| at(SHIFTED3, 0x33, SHIFT)),
    }
}

/// `cmd+space`, `ctrl+shift+a`, `return`, `esc`, `up`, `f5`, `cmd++`.
pub fn chord(s: &str) -> Option<Stroke> {
    let (mut mods, mut usage) = (0, None);
    // a plus at the end is the key itself
    let (names, plus) = match s.strip_suffix('+') {
        Some("") => (None, Some("+")),
        Some(rest) => (Some(rest.strip_suffix('+')?), Some("+")),
        None => (Some(s), None),
    };
    for part in names.into_iter().flat_map(|n| n.split('+')).chain(plus) {
        match part.trim().to_lowercase().as_str() {
            "cmd" | "command" => mods |= CMD,
            "ctrl" | "control" => mods |= CTRL,
            "alt" | "option" | "opt" => mods |= ALT,
            "shift" => mods |= SHIFT,
            key => {
                let st = match named(key) {
                    Some(usage) => Stroke { mods: 0, usage },
                    None => {
                        let mut c = key.chars();
                        let first = c.next()?;
                        us_char(first).filter(|_| c.next().is_none())?
                    }
                };
                mods |= st.mods;
                if usage.replace(st.usage).is_some() {
                    return None;
                }
            }
        }
    }
    Some(Stroke { mods, usage: usage? })
}

fn named(key: &str) -> Option<u8> {
    Some(match key {
        "return" | "enter" => 0x28,
        "esc" | "escape" => 0x29,
        "backspace" | "delete" => 0x2A,
        "tab" => 0x2B,
        "space" => 0x2C,
        "capslock" | "caps_lock" => CAPS_LOCK,
        "home" => 0x4A,
        "pageup" | "page_up" => 0x4B,
        "forward_delete" | "del" => 0x4C,
        "end" => 0x4D,
        "pagedown" | "page_down" => 0x4E,
        "right" => 0x4F,
        "left" => 0x50,
        "down" => 0x51,
        "up" => 0x52,
        f => match f.strip_prefix('f')?.parse::<u8>() {
            Ok(n @ 1..=12) => 0x39 + n,
            _ => return None,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn us_layout_matches_the_hid_usage_table() {
        let k = |c, mods, usage| assert_eq!(us_char(c), Some(Stroke { mods, usage }), "{c:?}");
        k('a', 0, 0x04);
        k('Z', SHIFT, 0x1D);
        k('1', 0, 0x1E);
        k('0', 0, 0x27);
        k(')', SHIFT, 0x27);
        k('\n', 0, 0x28);
        k(' ', 0, 0x2C);
        k('-', 0, 0x2D);
        k('_', SHIFT, 0x2D);
        k('\\', 0, 0x31);
        k('|', SHIFT, 0x31);
        k(';', 0, 0x33);
        k('"', SHIFT, 0x34);
        k('`', 0, 0x35);
        k('~', SHIFT, 0x35);
        k('/', 0, 0x38);
        k('?', SHIFT, 0x38);
        assert!((' '..='~').all(|c| us_char(c).is_some()));
        assert_eq!(us_char('é'), None);
    }

    #[test]
    fn chords() {
        assert_eq!(chord("cmd+space"), Some(Stroke { mods: CMD, usage: 0x2C }));
        assert_eq!(chord("cmd+h"), Some(Stroke { mods: CMD, usage: 0x0B }));
        assert_eq!(chord("cmd++"), Some(Stroke { mods: CMD | SHIFT, usage: 0x2E }));
        assert_eq!(chord("+"), Some(Stroke { mods: SHIFT, usage: 0x2E }));
        assert_eq!(chord("Command+Shift+A"), Some(Stroke { mods: CMD | SHIFT, usage: 0x04 }));
        assert_eq!(chord("f"), Some(Stroke { mods: 0, usage: 0x09 }));
        assert_eq!(chord("f12"), Some(Stroke { mods: 0, usage: 0x45 }));
        for bad in ["cmd", "a+b", "nope", "", "f13", "f0", "cmd+", "cmd++a", "é", "a b", "++", "🔑"] {
            assert_eq!(chord(bad), None, "{bad}");
        }
    }

    #[test]
    fn text_is_all_or_nothing() {
        assert_eq!(US.strokes("a\r\nb\rc").unwrap().iter().map(|s| s.usage).collect::<Vec<_>>(), [4, 0x28, 5, 0x28, 6]);
        assert_eq!(US.strokes("naïve “quotes” ï\u{1b}").unwrap_err(), ['ï', '“', '”', '\u{1b}']);
        assert!(US.strokes("").unwrap().is_empty());
        assert_eq!(format!("{:?}", US.strokes("4711").unwrap()), "Strokes");
        assert!(Layout::named("US").is_some() && Layout::named("xx").is_none());
    }
}
