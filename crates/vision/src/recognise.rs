use crate::{similarity, TextLine};

fn says(l: &TextLine, s: &str) -> bool {
    similarity(&l.text, s) >= 0.9
}

/// Swipe up to open, a passcode prompt, or the big clock. English only: false in other languages.
/// `height` is the picture's.
pub fn is_lock_screen(lines: &[TextLine], height: u32) -> bool {
    let h = height as f32;
    const SURE: [&str; 7] = ["Swipe up to open", "Swipe up to unlock", "Enter Passcode", "Swipe up for Face ID or Enter Passcode", "Press home to unlock", "Press home to open", "Face ID or Enter Passcode"];
    // "Enter Passcode" also heads a Settings page, over a keyboard and not in the top half's middle
    let keypad = ["Emergency", "Cancel", "Delete"].iter().any(|s| lines.iter().any(|l| says(l, s) && l.bounds.y > 0.75 * h));
    lines.iter().any(|l| SURE.iter().enumerate().any(|(i, s)| says(l, s) && (i != 2 || keypad)))
        || lines.iter().any(|l| {
            // the status bar's clock is about 0.02 of the height
            let b = &l.bounds;
            is_clock(&l.text) && b.h > 0.05 * h && b.y < 0.4 * h
        })
}

/// `9:41`, `09.41`, `21:07`.
pub(crate) fn is_clock(s: &str) -> bool {
    let d = |c: char| if matches!(c, 'l' | 'I' | '|') { '1' } else if c == 'O' { '0' } else { c };
    let s: Vec<char> = s.chars().filter(|c| !c.is_whitespace()).map(d).collect();
    let Some(i) = s.iter().position(|c| matches!(c, ':' | '.' | '∶')) else { return false };
    let (h, m) = (&s[..i], &s[i + 1..]);
    matches!(h.len(), 1 | 2) && m.len() == 2 && h.iter().chain(m).all(char::is_ascii_digit) && m[0] < '6'
}

/// How far the user has got towards the AssistiveTouch switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssistiveTouchPage {
    /// The page with the switch itself.
    AssistiveTouch,
    /// Accessibility > Touch.
    Touch,
    Accessibility,
    /// Settings, first page.
    Settings,
}

/// None for any other screen, and in languages other than English.
pub fn assistive_touch_page(lines: &[TextLine]) -> Option<AssistiveTouchPage> {
    use AssistiveTouchPage::*;
    // rows only their own page has, so a scrolled page without its title still counts
    let pages: [(AssistiveTouchPage, &str, &[&str]); 4] = [
        (AssistiveTouch, "AssistiveTouch", &["Customize Top Level Menu", "Single-Tap", "Double-Tap", "Long Press", "Idle Opacity", "Devices", "Create New Gesture", "Perform Touch Gestures", "Always Show Menu", "Tracking Sensitivity", "Pointer Style", "Confirm with AssistiveTouch", "Dwell Control"]),
        (Touch, "Touch", &["AssistiveTouch", "Haptic Touch", "Touch Accommodations", "Tap or Swipe to Wake", "Shake to Undo", "Call Audio Routing", "Back Tap", "Reachability", "Vibration", "Prevent Lock to End Call"]),
        (Accessibility, "Accessibility", &["VoiceOver", "Zoom", "Display & Text Size", "Motion", "Spoken Content", "Read & Speak", "Audio Descriptions", "Touch", "Face ID & Attention", "Switch Control", "Voice Control", "Keyboards", "Keyboards & Typing", "Vision", "Physical and Motor"]),
        (Settings, "Settings", &["Airplane Mode", "Wi-Fi", "Bluetooth", "Cellular", "Personal Hotspot", "Battery", "General", "Accessibility", "Action Button", "Camera", "Control Center", "Display & Brightness", "Notifications", "Sounds & Haptics", "Screen Time"]),
    ];
    let count = |rows: &[&str]| rows.iter().filter(|r| lines.iter().any(|l| says(l, r))).count();
    pages
        .iter()
        .map(|(p, title, rows)| (*p, count(rows) + lines.iter().any(|l| says(l, title)) as usize, count(rows)))
        // three witnesses, two of them rows
        .filter(|(_, all, rows)| *all >= 3 && *rows >= 2)
        .max_by_key(|(_, all, _)| *all)
        .map(|(p, ..)| p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::find::tests::line;
    use crate::Rect;

    fn page(rows: &[&str]) -> Vec<TextLine> {
        rows.iter().enumerate().map(|(i, r)| line(r, 60.0, 200.0 + 130.0 * i as f32)).collect()
    }

    #[test]
    fn settings_pages() {
        use AssistiveTouchPage::*;
        for (want, rows) in [
            (Some(AssistiveTouch), &["Touch", "AssistiveTouch", "AssistiveTouch", "Customize Top Level Menu", "Single-Tap", "Double-Tap", "Long Press"][..]),
            (Some(Touch), &["Accessibility", "Touch", "AssistiveTouch", "Haptic Touch", "Touch Accommodations", "Reachability"]),
            (Some(Accessibility), &["Settings", "Accessibility", "VoiceOver", "Zoom", "Motion", "Touch"]),
            (Some(Settings), &["Settings", "Airplane Mode", "Wi-Fi", "Bluetooth", "General", "Accessibility"]),
            (Some(Settings), &["General", "Accessibility", "Camera", "Control Center"]),
            (None, &["Bluetooth", "My Devices", "Other Devices"]),
            (None, &["Messages", "Settings", "Edit"]),
            (None, &[]),
        ] {
            assert_eq!(assistive_touch_page(&page(rows)), want, "{rows:?}");
        }
    }

    #[test]
    fn lock_screens() {
        let clock = |h| TextLine { text: "9:41".into(), bounds: Rect::new(300.0, 300.0, 680.0, h), confidence: 1.0, words: vec![] };
        assert!(is_lock_screen(&[clock(230.0)], 2778));
        assert!(!is_lock_screen(&[clock(45.0)], 2778));
        assert!(is_lock_screen(&page(&["Swipe up to open"]), 2778));
        assert!(is_lock_screen(&[line("Enter Passcode", 400.0, 600.0), line("Emergency", 100.0, 2500.0), line("Cancel", 1000.0, 2500.0)], 2778));
        assert!(!is_lock_screen(&page(&["Cancel", "Enter Passcode", "Enter your old passcode"]), 2778));
        assert!(!is_lock_screen(&[], 2778));
        assert!(is_clock("O9:4l") && !is_clock("9:4") && !is_clock("12:75") && !is_clock("1:234"));
    }
}
