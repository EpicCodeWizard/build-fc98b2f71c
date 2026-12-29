//! Which way a screen is read.

use crate::TextLine;

/// Letters of scripts written from the right, and other letters.
fn letters(s: &str) -> (u32, u32) {
    s.chars().filter(|c| c.is_alphabetic()).fold((0, 0), |(r, l), c| {
        let right = matches!(c, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{feff}');
        (r + right as u32, l + !right as u32)
    })
}

/// Whether the text is written from the right. None when it has no letters, or a good part of each kind.
pub fn right_to_left<'a>(texts: impl IntoIterator<Item = &'a str>) -> Option<bool> {
    let (r, l) = texts.into_iter().map(letters).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
    match r as f32 / (r + l) as f32 {
        s if s >= 0.7 => Some(true),
        s if s <= 0.3 => Some(false),
        _ => None,
    }
}

/// For the order of a page's rows, where names in Latin letters may take up a good part.
pub(crate) fn mostly_right<'a>(texts: impl IntoIterator<Item = &'a str>) -> bool {
    let (r, l) = texts.into_iter().map(letters).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
    r > l
}

pub(crate) fn page(lines: &[TextLine]) -> Option<bool> {
    right_to_left(lines.iter().map(|l| l.text.as_str()))
}

/// For one row of a page. Names such as "Wi-Fi" stay Latin on an Arabic page, whose rows still start on the right.
pub(crate) fn row<'a>(texts: impl IntoIterator<Item = &'a str>, page: bool) -> bool {
    match texts.into_iter().map(letters).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1)) {
        (0, _) => page,
        (r, l) => r >= l || page,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn by_letters() {
        for (t, want) in [
            (&["Settings", "Wi-Fi"][..], Some(false)),
            (&["الإعدادات", "شبكة", "Wi-Fi"], Some(true)),
            (&["הגדרות", "כללי"], Some(true)),
            (&["עברית", "Latin"], None),
            (&["9:41", "100 %"], None),
            (&[], None),
            (&["設定", "一般"], Some(false)),
        ] {
            assert_eq!(right_to_left(t.iter().copied()), want, "{t:?}");
        }
    }
}
