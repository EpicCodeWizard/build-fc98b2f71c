//! The HID report map (0x2A4B) and report payload lengths. Report IDs: 1 keyboard, 2 pointer,
//! 3 consumer, 4 the relative mouse beside an absolute pointer, 5 characters. Notified payloads omit the Report ID byte (it is in the Report Reference).

use super::usage::{REPORT_ID_CONSUMER, REPORT_ID_KEYBOARD, REPORT_ID_MOUSE, REPORT_ID_RELATIVE, REPORT_ID_UNICODE};

/// Keyboard input report payload length (excludes the Report ID byte).
pub const KEYBOARD_REPORT_LEN: usize = 8;
/// Mouse input report payload length (buttons + i16 x + i16 y + i8 wheel + i8 pan).
pub const MOUSE_REPORT_LEN: usize = 7;
pub const CONSUMER_REPORT_LEN: usize = 2;
/// One UTF-16 unit.
pub const UNICODE_REPORT_LEN: usize = 2;
/// The absolute pointer's logical range on each axis.
pub const ABS_MAX: u16 = 32767;

pub const BOOT_KEYBOARD_REPORT_LEN: usize = 8;

#[rustfmt::skip]
const KEYBOARD_COLLECTION: &[u8] = &[
    0x05, 0x01,             // Usage Page (Generic Desktop)
    0x09, 0x06,             // Usage (Keyboard)
    0xA1, 0x01,             // Collection (Application)
    0x85, REPORT_ID_KEYBOARD, //   Report ID (1)
    0x75, 0x01,             //   Report Size (1)
    0x95, 0x08,             //   Report Count (8)
    0x05, 0x07,             //   Usage Page (Keyboard/Keypad)
    0x19, 0xE0,             //   Usage Minimum (0xE0 = Left Control)
    0x29, 0xE7,             //   Usage Maximum (0xE7 = Right GUI)
    0x15, 0x00,             //   Logical Minimum (0)
    0x25, 0x01,             //   Logical Maximum (1)
    0x81, 0x02,             //   Input (Data,Var,Abs): modifiers
    0x95, 0x01,             //   Report Count (1)
    0x75, 0x08,             //   Report Size (8)
    0x81, 0x01,             //   Input (Const): reserved
    // LED output report: keeps it a well-formed boot keyboard
    0x95, 0x05,             //   Report Count (5)
    0x75, 0x01,             //   Report Size (1)
    0x05, 0x08,             //   Usage Page (LEDs)
    0x19, 0x01,             //   Usage Minimum (1 = Num Lock)
    0x29, 0x05,             //   Usage Maximum (5 = Kana)
    0x91, 0x02,             //   Output (Data,Var,Abs): 5 LED bits
    0x95, 0x01,             //   Report Count (1)
    0x75, 0x03,             //   Report Size (3)
    0x91, 0x01,             //   Output (Const): LED padding
    // 6-key array over the full 0x00..=0xFF usage range
    0x95, 0x06,             //   Report Count (6)
    0x75, 0x08,             //   Report Size (8)
    0x15, 0x00,             //   Logical Minimum (0)
    0x26, 0xFF, 0x00,       //   Logical Maximum (255)
    0x05, 0x07,             //   Usage Page (Keyboard/Keypad)
    0x19, 0x00,             //   Usage Minimum (0)
    0x29, 0xFF,             //   Usage Maximum (255)
    0x81, 0x00,             //   Input (Data,Array): 6 key slots
    0xC0,                   // End Collection
];

#[rustfmt::skip]
const MOUSE_COLLECTION: &[u8] = &[
    0x05, 0x01,             // Usage Page (Generic Desktop)
    0x09, 0x02,             // Usage (Mouse)
    0xA1, 0x01,             // Collection (Application)
    0x85, REPORT_ID_MOUSE,  //   Report ID (2)
    0x09, 0x01,             //   Usage (Pointer)
    0xA1, 0x00,             //   Collection (Physical)
    0x05, 0x09,             //     Usage Page (Button)
    0x19, 0x01,             //     Usage Minimum (1)
    0x29, 0x05,             //     Usage Maximum (5)
    0x15, 0x00,             //     Logical Minimum (0)
    0x25, 0x01,             //     Logical Maximum (1)
    0x95, 0x05,             //     Report Count (5)
    0x75, 0x01,             //     Report Size (1)
    0x81, 0x02,             //     Input (Data,Var,Abs): buttons
    0x95, 0x01,             //     Report Count (1)
    0x75, 0x03,             //     Report Size (3)
    0x81, 0x03,             //     Input (Const): 3-bit padding
    0x05, 0x01,             //     Usage Page (Generic Desktop)
    0x09, 0x30,             //     Usage (X)
    0x09, 0x31,             //     Usage (Y)
    0x16, 0x01, 0x80,       //     Logical Minimum (-32767)
    0x26, 0xFF, 0x7F,       //     Logical Maximum (32767)
    0x75, 0x10,             //     Report Size (16)
    0x95, 0x02,             //     Report Count (2)
    0x81, 0x06,             //     Input (Data,Var,Rel): X, Y
    0x09, 0x38,             //     Usage (Wheel)
    0x15, 0x81,             //     Logical Minimum (-127)
    0x25, 0x7F,             //     Logical Maximum (127)
    0x75, 0x08,             //     Report Size (8)
    0x95, 0x01,             //     Report Count (1)
    0x81, 0x06,             //     Input (Data,Var,Rel): Wheel
    0x05, 0x0C,             //     Usage Page (Consumer)
    0x0A, 0x38, 0x02,       //     Usage (AC Pan)
    0x15, 0x81,             //     Logical Minimum (-127)
    0x25, 0x7F,             //     Logical Maximum (127)
    0x75, 0x08,             //     Report Size (8)
    0x95, 0x01,             //     Report Count (1)
    0x81, 0x06,             //     Input (Data,Var,Rel): AC Pan
    0xC0,                   //   End Collection (Physical)
    0xC0,                   // End Collection (Application)
];

/// The same report layout with X and Y absolute: 0 to [`ABS_MAX`] across the whole screen.
#[rustfmt::skip]
const ABSOLUTE_COLLECTION: &[u8] = &[
    0x05, 0x01,             // Usage Page (Generic Desktop)
    0x09, 0x02,             // Usage (Mouse)
    0xA1, 0x01,             // Collection (Application)
    0x85, REPORT_ID_MOUSE,  //   Report ID (2)
    0x09, 0x01,             //   Usage (Pointer)
    0xA1, 0x00,             //   Collection (Physical)
    0x05, 0x09,             //     Usage Page (Button)
    0x19, 0x01,             //     Usage Minimum (1)
    0x29, 0x05,             //     Usage Maximum (5)
    0x15, 0x00,             //     Logical Minimum (0)
    0x25, 0x01,             //     Logical Maximum (1)
    0x95, 0x05,             //     Report Count (5)
    0x75, 0x01,             //     Report Size (1)
    0x81, 0x02,             //     Input (Data,Var,Abs): buttons
    0x95, 0x01,             //     Report Count (1)
    0x75, 0x03,             //     Report Size (3)
    0x81, 0x03,             //     Input (Const): 3-bit padding
    0x05, 0x01,             //     Usage Page (Generic Desktop)
    0x09, 0x30,             //     Usage (X)
    0x09, 0x31,             //     Usage (Y)
    0x16, 0x00, 0x00,       //     Logical Minimum (0)
    0x26, 0xFF, 0x7F,       //     Logical Maximum (32767)
    0x75, 0x10,             //     Report Size (16)
    0x95, 0x02,             //     Report Count (2)
    0x81, 0x02,             //     Input (Data,Var,Abs): X, Y
    0x09, 0x38,             //     Usage (Wheel)
    0x15, 0x81,             //     Logical Minimum (-127)
    0x25, 0x7F,             //     Logical Maximum (127)
    0x75, 0x08,             //     Report Size (8)
    0x95, 0x01,             //     Report Count (1)
    0x81, 0x06,             //     Input (Data,Var,Rel): Wheel
    0x05, 0x0C,             //     Usage Page (Consumer)
    0x0A, 0x38, 0x02,       //     Usage (AC Pan)
    0x15, 0x81,             //     Logical Minimum (-127)
    0x25, 0x7F,             //     Logical Maximum (127)
    0x75, 0x08,             //     Report Size (8)
    0x95, 0x01,             //     Report Count (1)
    0x81, 0x06,             //     Input (Data,Var,Rel): AC Pan
    0xC0,                   //   End Collection (Physical)
    0xC0,                   // End Collection (Application)
];

#[rustfmt::skip]
const CONSUMER_COLLECTION: &[u8] = &[
    0x05, 0x0C,             // Usage Page (Consumer)
    0x09, 0x01,             // Usage (Consumer Control)
    0xA1, 0x01,             // Collection (Application)
    0x85, REPORT_ID_CONSUMER, //   Report ID (3)
    0x15, 0x00,             //   Logical Minimum (0)
    0x26, 0xFF, 0x03,       //   Logical Maximum (0x03FF)
    0x19, 0x00,             //   Usage Minimum (0)
    0x2A, 0xFF, 0x03,       //   Usage Maximum (0x03FF)
    0x75, 0x10,             //   Report Size (16)
    0x95, 0x01,             //   Report Count (1)
    0x81, 0x00,             //   Input (Data,Array): one 16-bit consumer usage
    0xC0,                   // End Collection
];

/// One UTF-16 unit of the Unicode page at a time, 0 for none.
#[rustfmt::skip]
const UNICODE_COLLECTION: &[u8] = &[
    0x05, 0x01,             // Usage Page (Generic Desktop)
    0x09, 0x06,             // Usage (Keyboard)
    0xA1, 0x01,             // Collection (Application)
    0x85, REPORT_ID_UNICODE, //  Report ID (5)
    0x05, 0x10,             //   Usage Page (Unicode)
    0x15, 0x00,             //   Logical Minimum (0)
    0x27, 0xFF, 0xFF, 0x00, 0x00, // Logical Maximum (65535): in two bytes it would read as -1
    0x19, 0x00,             //   Usage Minimum (0)
    0x2A, 0xFF, 0xFF,       //   Usage Maximum (0xFFFF)
    0x75, 0x10,             //   Report Size (16)
    0x95, 0x01,             //   Report Count (1)
    0x81, 0x00,             //   Input (Data,Array,Abs)
    0xC0,                   // End Collection
];

/// Where the report for characters is declared. iOS reads the page, by reports of others from iOS
/// 15.8, 16 and 27; not tried on ours yet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Unicode {
    #[default]
    Off,
    /// A HID service of its own. The keyboard's map stays as the phone knows it, and if iOS doesn't
    /// like the new one it loses only that. Nobody has reported this form yet.
    Apart,
    /// In the keyboard's map, as in every build it is reported from. Changes the map of a service the
    /// phone knows, which it may keep in its cache until it is paired again.
    WithKeyboard,
}

impl Unicode {
    pub fn parse(s: &str) -> Option<Unicode> {
        match s {
            "off" => Some(Unicode::Off),
            "apart" => Some(Unicode::Apart),
            "keyboard" => Some(Unicode::WithKeyboard),
            _ => None,
        }
    }
}

pub fn unicode() -> Vec<u8> {
    UNICODE_COLLECTION.to_vec()
}

/// The pointer half of the map. iOS caches a paired accessory's map, so switching between these
/// needs Forget This Device on the phone and a new pairing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerMap {
    /// Absolute X and Y with buttons in the same report (ID 2).
    Absolute,
    /// Absolute on ID 2 for position, a relative mouse on ID 4 for its buttons.
    AbsolutePlusRelative,
    /// iphone-mcp's relative mouse (ID 2).
    Relative,
}

impl PointerMap {
    pub fn parse(s: &str) -> Option<PointerMap> {
        match s {
            "abs" => Some(PointerMap::Absolute),
            "abs-rel" => Some(PointerMap::AbsolutePlusRelative),
            "rel" => Some(PointerMap::Relative),
            _ => None,
        }
    }
}

/// The keyboard service's map: keyboard, then consumer control.
///
/// Keyboard and pointer are two HID services on purpose. As one, iOS lets AssistiveTouch adopt the
/// whole device as a pointer: Shift, Option and Command are then ignored.
pub fn keyboard() -> Vec<u8> {
    [KEYBOARD_COLLECTION, CONSUMER_COLLECTION].concat()
}

/// The pointer service's map.
pub fn pointer(pointer: PointerMap) -> Vec<u8> {
    match pointer {
        PointerMap::Absolute => ABSOLUTE_COLLECTION.to_vec(),
        PointerMap::Relative => MOUSE_COLLECTION.to_vec(),
        PointerMap::AbsolutePlusRelative => {
            let mut map = ABSOLUTE_COLLECTION.to_vec();
            let at = map.len();
            map.extend_from_slice(MOUSE_COLLECTION);
            debug_assert_eq!(map[at + 6], 0x85);
            map[at + 7] = REPORT_ID_RELATIVE;
            map
        }
    }
}

/// The wheel service's map: a relative mouse of its own on ID 4. Native apps ignore a wheel on the
/// absolute pointer.
pub fn relative() -> Vec<u8> {
    let mut map = MOUSE_COLLECTION.to_vec();
    map[7] = REPORT_ID_RELATIVE;
    map
}

/// Both in one, as a single service would declare them.
pub fn build(p: PointerMap) -> Vec<u8> {
    [KEYBOARD_COLLECTION, &pointer(p), CONSUMER_COLLECTION].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Input bits per report id, and that every collection closes.
    fn input_bits(map: &[u8]) -> std::collections::BTreeMap<u8, u32> {
        let (mut id, mut size, mut count, mut depth) = (0u8, 0u32, 0u32, 0i32);
        let mut out = std::collections::BTreeMap::new();
        let mut i = 0;
        while i < map.len() {
            let b = map[i];
            let n = [0, 1, 2, 4][(b & 3) as usize];
            let v = map[i + 1..i + 1 + n].iter().rev().fold(0u32, |a, x| a << 8 | *x as u32);
            match b & 0xFC {
                0x84 => id = v as u8,
                0x74 => size = v,
                0x94 => count = v,
                0x80 => *out.entry(id).or_default() += size * count,
                0xA0 => depth += 1,
                0xC0 => depth -= 1,
                _ => {}
            }
            i += 1 + n;
        }
        assert_eq!(depth, 0);
        out
    }

    #[test]
    fn the_wheel_service_is_the_relative_mouse_on_its_own_id() {
        assert_eq!(input_bits(&relative()), [(REPORT_ID_RELATIVE, MOUSE_REPORT_LEN as u32 * 8)].into());
    }

    #[test]
    fn characters_have_a_report_of_their_own() {
        let bits = UNICODE_REPORT_LEN as u32 * 8;
        assert_eq!(input_bits(&unicode()), [(REPORT_ID_UNICODE, bits)].into());
        let with = input_bits(&[keyboard(), unicode()].concat());
        let mut without = input_bits(&keyboard());
        assert!(!without.contains_key(&REPORT_ID_UNICODE));
        without.insert(REPORT_ID_UNICODE, bits);
        assert_eq!(with, without);
        // a four byte maximum: 0xFFFF in two is -1
        assert!(unicode().windows(5).any(|w| w == [0x27, 0xFF, 0xFF, 0, 0]));
    }

    #[test]
    fn report_sizes_match_the_payloads() {
        let bits = |l: usize| l as u32 * 8;
        for p in [PointerMap::Absolute, PointerMap::Relative, PointerMap::AbsolutePlusRelative] {
            let b = input_bits(&build(p));
            assert_eq!(b[&REPORT_ID_KEYBOARD], bits(KEYBOARD_REPORT_LEN), "{p:?}");
            assert_eq!(b[&REPORT_ID_MOUSE], bits(MOUSE_REPORT_LEN), "{p:?}");
            assert_eq!(b[&REPORT_ID_CONSUMER], bits(CONSUMER_REPORT_LEN), "{p:?}");
            assert_eq!(b.get(&REPORT_ID_RELATIVE).copied(), (p == PointerMap::AbsolutePlusRelative).then_some(bits(MOUSE_REPORT_LEN)));
        }
    }
}
