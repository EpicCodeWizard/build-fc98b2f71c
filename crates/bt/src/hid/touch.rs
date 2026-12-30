//! The PC as a touch screen with three fingers: the third is for Zoom's own double tap. iOS takes it only while Settings >
//! Accessibility > Zoom is on, and with AssistiveTouch off. Written from the HID usage tables (page 0x0D).

use super::usage::REPORT_ID_TOUCH;
use super::EncodedReport;

/// Whether this PC is a touch screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Touch {
    #[default]
    Off,
    /// One service for keyboard and touch screen, and no mouse at all. The only form that an iPhone (iOS 26.4.2) took:
    /// beside the mouse, as a service of its own, it read the map, subscribed and showed no touch.
    NoMouse,
}

/// Of both axes. (0, 0) is the top left of the upright phone.
pub const TOUCH_MAX: u16 = 10_000;
pub const FINGERS: usize = 3;
const FINGER_LEN: usize = 6;
pub const TOUCH_REPORT_LEN: usize = FINGERS * FINGER_LEN + 1;

const TIP: u8 = 1;
/// "This is meant as a finger." Without it iOS is said to take the contact for a resting hand, and to leave swipes from
/// the edges out.
const CONFIDENCE: u8 = 2;

#[rustfmt::skip]
const FINGER: &[u8] = &[
    0x05, 0x0D,             //   Usage Page (Digitizer)
    0x09, 0x22,             //   Usage (Finger)
    0xA1, 0x02,             //   Collection (Logical)
    0x09, 0x42,             //     Usage (Tip Switch)
    0x09, 0x47,             //     Usage (Confidence)
    0x15, 0x00,             //     Logical Minimum (0)
    0x25, 0x01,             //     Logical Maximum (1)
    0x75, 0x01,             //     Report Size (1)
    0x95, 0x02,             //     Report Count (2)
    0x81, 0x02,             //     Input (Data,Var,Abs)
    0x95, 0x06,             //     Report Count (6)
    0x81, 0x03,             //     Input (Const): padding
    0x09, 0x51,             //     Usage (Contact Identifier)
    0x25, 0x7F,             //     Logical Maximum (127)
    0x75, 0x08,             //     Report Size (8)
    0x95, 0x01,             //     Report Count (1)
    0x81, 0x02,             //     Input (Data,Var,Abs)
    0x05, 0x01,             //     Usage Page (Generic Desktop)
    0x09, 0x30,             //     Usage (X)
    0x09, 0x31,             //     Usage (Y)
    0x26, TOUCH_MAX as u8, (TOUCH_MAX >> 8) as u8, // Logical Maximum (10000)
    0x75, 0x10,             //     Report Size (16)
    0x95, 0x02,             //     Report Count (2)
    0x81, 0x02,             //     Input (Data,Var,Abs)
    0xC0,                   //   End Collection
];

/// The touch service's report map.
pub fn map() -> Vec<u8> {
    #[rustfmt::skip]
    let head = [
        0x05, 0x0D,         // Usage Page (Digitizer)
        0x09, 0x04,         // Usage (Touch Screen)
        0xA1, 0x01,         // Collection (Application)
        0x85, REPORT_ID_TOUCH, // Report ID (6)
    ];
    #[rustfmt::skip]
    let tail = [
        0x05, 0x0D,         //   Usage Page (Digitizer)
        0x09, 0x54,         //   Usage (Contact Count)
        0x15, 0x00,         //   Logical Minimum (0)
        0x25, FINGERS as u8, //  Logical Maximum (3)
        0x75, 0x08,         //   Report Size (8)
        0x95, 0x01,         //   Report Count (1)
        0x81, 0x02,         //   Input (Data,Var,Abs)
        0xC0,               // End Collection
    ];
    [&head[..], &FINGER.repeat(FINGERS), &tail].concat()
}

/// The fingers on the glass, by number. A finger that lifts is told once more, at its last place.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Glass {
    down: [Option<(u16, u16)>; FINGERS],
}

impl Glass {
    pub fn touched(&self) -> bool {
        self.down.iter().any(Option::is_some)
    }

    /// The same for fingers that are numbered in order.
    pub fn at(&mut self, fingers: &[(f64, f64)]) -> EncodedReport {
        self.set(std::array::from_fn(|i| fingers.get(i).copied()))
    }

    /// Puts down or moves these fingers, each with its own number, and lifts all others. Fractions of the upright screen.
    pub fn set(&mut self, fingers: [Option<(f64, f64)>; FINGERS]) -> EncodedReport {
        let unit = |v: f64| (v.clamp(0.0, 1.0) * TOUCH_MAX as f64).round() as u16;
        let mut told = Vec::new();
        for (id, slot) in self.down.iter_mut().enumerate() {
            let now = fingers[id].map(|p| (unit(p.0), unit(p.1)));
            // what lifts stays where it was
            if let Some(p) = now.or(*slot) {
                told.push((id as u8, now.is_some(), p));
            }
            *slot = now;
        }
        report(&told)
    }

    pub fn lift(&mut self) -> EncodedReport {
        self.at(&[])
    }
}

/// No finger at all: goes after the lift, and before a first touch.
pub fn empty() -> EncodedReport {
    report(&[])
}

fn report(told: &[(u8, bool, (u16, u16))]) -> EncodedReport {
    let mut b = Vec::with_capacity(TOUCH_REPORT_LEN);
    for (id, down, (x, y)) in told {
        b.extend([CONFIDENCE | if *down { TIP } else { 0 }, *id]);
        b.extend(x.to_le_bytes());
        b.extend(y.to_le_bytes());
    }
    b.resize(TOUCH_REPORT_LEN - 1, 0);
    b.push(told.len() as u8);
    EncodedReport::new(REPORT_ID_TOUCH, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One field of a report, as a host reads it out of the map.
    #[derive(Debug, Clone, PartialEq)]
    struct Field {
        /// Page and usage; None for padding.
        usage: Option<(u32, u32)>,
        /// Which finger it belongs to: the count of Finger collections opened before it.
        finger: Option<usize>,
        at: usize,
        bits: usize,
        min: i32,
        max: i32,
    }

    /// A small HID parser, independent of the tables above: short items, globals, locals, collections.
    fn parse(map: &[u8]) -> (Vec<u32>, Vec<Field>) {
        let (mut page, mut min, mut max, mut size, mut count) = (0u32, 0i32, 0i32, 0usize, 0usize);
        let (mut usages, mut open, mut apps, mut out) = (Vec::new(), Vec::new(), Vec::new(), Vec::<Field>::new());
        let (mut fingers, mut bit, mut i) = (0, 0, 0);
        while i < map.len() {
            let n = [0, 1, 2, 4][(map[i] & 3) as usize];
            let raw = &map[i + 1..i + 1 + n];
            let v = raw.iter().rev().fold(0u32, |a, b| a << 8 | *b as u32);
            // logical bounds are signed
            let s = if n == 0 { 0 } else { ((v << (32 - 8 * n)) as i32) >> (32 - 8 * n) };
            match map[i] & 0xFC {
                0x04 => page = v,
                0x14 => min = s,
                0x24 => max = s,
                0x74 => size = v as usize,
                0x94 => count = v as usize,
                0x84 => assert_eq!(v, REPORT_ID_TOUCH as u32),
                0x08 => usages.push((page, v)),
                0xA0 => {
                    let u = usages.pop().expect("a collection has a usage");
                    assert!(usages.is_empty());
                    if v == 1 { apps.push(u.0 << 16 | u.1) }
                    if u == (0x0D, 0x22) { fingers += 1 }
                    open.push(u);
                }
                0xC0 => drop(open.pop().expect("one too many")),
                0x80 => {
                    let data = v & 1 == 0;
                    assert!(!data || usages.len() == count, "every value has its own usage");
                    assert!(!data || v == 2, "variable and absolute");
                    for k in 0..if data { count } else { 1 } {
                        let bits = if data { size } else { size * count };
                        let finger = open.contains(&(0x0D, 0x22)).then_some(fingers - 1);
                        out.push(Field { usage: data.then(|| usages[k]), finger, at: bit, bits, min, max });
                        bit += bits;
                    }
                    usages.clear();
                }
                b => panic!("an item that this map doesn't need: {b:#x}"),
            }
            i += 1 + n;
        }
        assert!(open.is_empty() && usages.is_empty());
        assert_eq!(bit, TOUCH_REPORT_LEN * 8);
        (apps, out)
    }

    fn read(r: &EncodedReport, page: u32, usage: u32, finger: Option<usize>) -> i32 {
        let (_, f) = parse(&map());
        let f: Vec<_> = f.into_iter().filter(|f| f.usage == Some((page, usage)) && f.finger == finger).collect();
        let [f] = &f[..] else { panic!("{f:?}") };
        let v = (0..f.bits).fold(0, |a, i| a | ((r.payload[(f.at + i) / 8] >> ((f.at + i) % 8) & 1) as i32) << i);
        assert!((f.min..=f.max).contains(&v), "{v} is outside of {f:?}");
        v
    }

    /// Tip, confidence, number, x, y of the slot, and the count of contacts.
    fn slot(r: &EncodedReport, i: usize) -> [i32; 5] {
        [(0x0D, 0x42), (0x0D, 0x47), (0x0D, 0x51), (1, 0x30), (1, 0x31)].map(|(p, u)| read(r, p, u, Some(i)))
    }
    fn count(r: &EncodedReport) -> i32 {
        read(r, 0x0D, 0x54, None)
    }

    #[test]
    fn it_is_one_touch_screen_with_equal_fingers() {
        let (apps, f) = parse(&map());
        assert_eq!(apps, [0x000D_0004]);
        let of = |i| f.iter().filter(|x| x.finger == Some(i)).map(|x| (x.usage, x.bits, x.min, x.max)).collect::<Vec<_>>();
        assert!((1..FINGERS).all(|i| of(i) == of(0) && of(i).len() == 6));
        assert_eq!(f.iter().filter(|x| x.usage.is_some()).count(), 5 * FINGERS + 1);
        // each starts on a byte, and the whole fits the value of one characteristic
        assert!(f.iter().filter(|x| x.bits >= 8).all(|x| x.at % 8 == 0));
        assert!(map().len() <= 512);
    }

    #[test]
    fn a_finger_goes_down_moves_and_lifts_at_its_last_place() {
        let mut g = Glass::default();
        assert_eq!(slot(&g.at(&[(0.5, 0.25)]), 0), [1, 1, 0, 5000, 2500]);
        let r = g.at(&[(1.2, -0.1)]);
        assert_eq!((slot(&r, 0), count(&r)), ([1, 1, 0, 10_000, 0], 1), "never outside");
        let r = g.lift();
        assert_eq!((slot(&r, 0), count(&r)), ([0, 1, 0, 10_000, 0], 1));
        assert!(!g.touched());
        assert_eq!(g.lift(), empty(), "nothing is lifted twice");
        assert_eq!(empty().payload, [0; TOUCH_REPORT_LEN]);
    }

    #[test]
    fn two_fingers_keep_their_numbers_while_one_lifts() {
        let mut g = Glass::default();
        let r = g.at(&[(0.1, 0.2), (0.9, 0.8)]);
        assert_eq!((slot(&r, 0), slot(&r, 1), count(&r)), ([1, 1, 0, 1000, 2000], [1, 1, 1, 9000, 8000], 2));
        let r = g.at(&[(0.2, 0.2)]);
        assert_eq!((slot(&r, 0), slot(&r, 1), count(&r)), ([1, 1, 0, 2000, 2000], [0, 1, 1, 9000, 8000], 2));
        assert_eq!(count(&g.at(&[(0.3, 0.2)])), 1);
        let _ = g.at(&[(0.3, 0.2), (0.5, 0.5)]);
        // the first of them lifts, and the other stays the second
        let r = g.set([None, Some((0.6, 0.5)), None]);
        assert_eq!((slot(&r, 0), slot(&r, 1)), ([0, 1, 0, 3000, 2000], [1, 1, 1, 6000, 5000]));
        let r = g.set([None, Some((0.7, 0.5)), None]);
        assert_eq!((slot(&r, 0), count(&r)), ([1, 1, 1, 7000, 5000], 1));
        let _ = g.at(&[(0.3, 0.2), (0.5, 0.5)]);
        let r = g.lift();
        assert_eq!((slot(&r, 0)[0], slot(&r, 1)[0], count(&r)), (0, 0, 2), "both in one report");
    }
}
