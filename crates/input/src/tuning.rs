//! What differs between phones, as data that can be calibrated and saved per phone. "Measured"
//! means on one iPhone 14 Plus with iOS 26.4; everything marked as a guess has not been tried.

use std::time::Duration;

use proto::SystemMenu;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::keys::{self, Stroke};

const fn ms(v: u64) -> Duration {
    Duration::from_millis(v)
}

/// The Globe key.
pub const GLOBE: u16 = 0x029D;
/// The consumer Menu key: iOS's Home.
pub const MENU: u16 = 0x0040;
pub const SEARCH: u16 = 0x0221;

const KEY_C: u8 = 0x06;
const KEY_H: u8 = 0x0B;
const KEY_N: u8 = 0x11;
const KEY_S: u8 = 0x16;

/// The format of a saved tuning. The first one had no number. Up to 1, Ctrl and Cmd were called swapped or not after a
/// single look, and wrongly so on a real phone.
const FORMAT: u32 = 2;
/// Built-in values, in milliseconds, that an earlier version had where there is another one now.
const OLD: [(&str, u64); 3] = [("settle", 120), ("settle", 30), ("chord_step", 30)];

/// One way to reach a system function.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Way {
    /// A consumer key, pressed this many times.
    Consumer { usage: u16, times: u8 },
    /// A key pressed while the Globe key is held.
    Globe(u8),
    Chord(Stroke),
    /// Places are fractions of the picture as it is turned now.
    Drag { path: Vec<(f64, f64)>, took: Duration, rest: Duration },
}

/// Taller than this is a screen without a Home button (iPhone SE: 1.78, all others: 2.16 up).
const TALL: f64 = 2.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tuning {
    /// Width and height of the upright screen in points. `for_screen` works them out from the
    /// pixels; Display Zoom makes them fewer.
    pub points: (f64, f64),

    /// Between a move and the press after it. Too short, and the tap lands where the pointer was:
    /// 30 ms missed 9 of 700 taps on the phone, 40 to 60 ms none of 700.
    pub settle: Duration,
    /// How long a tap holds the button. Measured.
    pub press: Duration,
    /// After a release, before the pointer may move away. iOS stretches a touch to 97 to 118 ms, and a
    /// finger that slides off a button in that time doesn't press it.
    pub linger: Duration,
    /// Up time between the taps of a double tap. A guess.
    pub tap_gap: Duration,
    /// The connection interval, when the link doesn't tell.
    pub event: Duration,
    /// Idle this long, the pointer may be hidden and its next report only wakes it. Measured: 2 s.
    pub wake_after: Duration,
    /// From the waking report until the pointer follows again. Measured.
    pub wake: Duration,
    /// Idle this long, the pointer is hidden for sure. A guess.
    pub hidden_after: Duration,
    /// The longest anything stays held.
    pub max_hold: Duration,
    /// Where `park` puts the pointer, in the pointer's own axes. Not a corner: AssistiveTouch can
    /// have actions there.
    pub park: (f64, f64),
    /// How far `nudge` moves, as a fraction of the width. A guess.
    pub nudge: f64,
    /// The pointer's axes turn with the picture. False: they stay those of the upright phone. A guess.
    pub axes_turn: bool,

    /// How far the finger goes before the content follows, in points. Measured.
    pub slop: f64,
    /// Before a release without a fling the finger trembles this long and this far (points). Measured.
    pub still: Duration,
    pub tremble: f64,
    /// Time of a scroll by its distance in points; in between and beyond on a line. Measured.
    pub scroll_time: [(f64, Duration); 3],
    /// A scroll never starts this close to an edge, in points: the edges have gestures. A guess.
    pub edge: f64,
    /// Finger up between the strokes of a long scroll. A guess.
    pub stroke_gap: Duration,
    /// A flung view runs on for its release speed times this. From UIKit's normal deceleration.
    /// Measured: about right at 500 points per second, up to 60% further at 1000 and more.
    pub fling_reach: Duration,
    /// Time the finger is down for a fling. A guess.
    pub fling_time: Duration,

    /// Signs of the wheel and pan values that reveal content further down and right. The first is measured.
    pub wheel: (i32, i32),
    /// Points for one of `down` and `right` of the wheel. A choice.
    pub notch: f64,
    /// Points per second of a wheel scroll at most. A choice.
    pub wheel_speed: f64,
    /// So many smallest turns, so far apart, and how many points they scroll; shortest way first. Measured on one phone
    /// (iPhone 14 Plus, iOS 26.4). Others may differ: whoever needs it exact looks where it came out.
    pub bursts: Vec<(u32, Duration, f64)>,
    /// Between two bursts, so that iOS doesn't take them for one that gets faster. Measured: it does below 140 ms, and
    /// 160 were too few for 3 of about 40 that Bluetooth delivered late.
    pub burst_gap: Duration,

    /// Name of the hardware keyboard layout set on the phone (`keys::LAYOUTS`).
    pub layout: String,
    /// The phone has Ctrl and Cmd swapped. None: not known yet, taken as not swapped. To find out,
    /// type `Hand::key_as("cmd+a", ..)` both ways in a text field: one selects all.
    pub swap_ctrl_cmd: Option<bool>,
    /// Whether characters sent as such appear on this phone (see [`crate::any`]). None: not tried yet.
    /// Only a look at the screen tells.
    pub unicode: Option<bool>,
    /// The iOS version that was found on. Another one has to be tried anew.
    pub unicode_ios: String,
    /// Between the four reports of a key with modifiers. Measured: 4 ms and up lost nothing in 3,500 characters, 0 ms
    /// did. One connection interval.
    pub chord_step: Duration,
    /// How long Caps Lock has to be held to count. Measured.
    pub caps_hold: Duration,
    /// How long a consumer key, or a key with Globe, stays down. Measured.
    pub consumer_press: Duration,
    /// From Globe down to the key pressed with it. Measured.
    pub globe_lead: Duration,
    /// Up time between two presses of a consumer key. A guess.
    pub consumer_gap: Duration,

    /// Ways to each system function, the one to use first. `Hands::next_way` moves on.
    pub home: Vec<Way>,
    pub app_switcher: Vec<Way>,
    pub spotlight: Vec<Way>,
    pub siri: Vec<Way>,
    /// Items not listed are only in the AssistiveTouch menu.
    pub menu: Vec<(SystemMenu, Vec<Way>)>,

    /// How long `keyboard attach` waits for the phone to listen again.
    pub attach_wait: Duration,
}

/// Pixels per point of a screen this many pixels wide. The two that are scaled to fit are not whole:
/// the minis (375 points on 1080) and the 8 Plus (414 on 1080).
fn scale(width: f64, bar: bool) -> f64 {
    match width as u32 {
        ..=828 => 2.0,
        1080 if bar => 1080.0 / 375.0,
        1080 => 1080.0 / 414.0,
        _ => 3.0,
    }
}

impl Default for Tuning {
    fn default() -> Tuning {
        Tuning::for_screen(1170, 2532)
    }
}

impl Tuning {
    /// The defaults for a phone whose picture has this size, either way up.
    pub fn for_screen(width: u32, height: u32) -> Tuning {
        use bt::hid::usage::consumer::{MUTE, VOLUME_DOWN, VOLUME_UP};
        let (short, long) = (width.min(height).max(1) as f64, width.max(height).max(1) as f64);
        let bar = long / short > TALL;
        let points = short / scale(short, bar);
        let consumer = |usage, times| Way::Consumer { usage, times };
        let cmd = |usage| Way::Chord(Stroke { mods: keys::CMD, usage });
        let drag = |path: [(f64, f64); 2], took, rest| Way::Drag { path: path.into(), took: ms(took), rest: ms(rest) };

        let mut home = vec![consumer(MENU, 1), Way::Globe(KEY_H), cmd(KEY_H)];
        let mut app_switcher = vec![consumer(MENU, 2)];
        // the drags from here on: measured from the bottom edge, places and times elsewhere are guesses
        let control_center = if bar {
            home.push(drag([(0.5, 1.0), (0.5, 0.55)], 150, 0));
            app_switcher.push(drag([(0.5, 1.0), (0.5, 0.6)], 400, 700));
            drag([(0.93, 0.0), (0.93, 0.5)], 300, 0)
        } else {
            // with a Home button the bottom edge is Control Center's
            drag([(0.5, 1.0), (0.5, 0.4)], 300, 0)
        };
        let menu = vec![
            (SystemMenu::ControlCenter, vec![Way::Globe(KEY_C), control_center]),
            (SystemMenu::NotificationCenter, vec![Way::Globe(KEY_N), drag([(0.3, 0.0), (0.3, 0.6)], 300, 0)]),
            // guesses
            (SystemMenu::VolumeUp, vec![consumer(VOLUME_UP, 1)]),
            (SystemMenu::VolumeDown, vec![consumer(VOLUME_DOWN, 1)]),
            (SystemMenu::Mute, vec![consumer(MUTE, 1)]),
        ];
        Tuning {
            points: (points, points * long / short),
            settle: ms(45),
            press: ms(50),
            linger: ms(100),
            tap_gap: ms(60),
            event: ms(15),
            wake_after: ms(1500),
            wake: ms(300),
            hidden_after: ms(3000),
            max_hold: ms(10_000),
            park: (1.0, 0.5),
            nudge: 0.0005,
            axes_turn: false,
            slop: smooth::finger::SLOP_PT,
            still: ms(90),
            tremble: 0.3,
            scroll_time: [(10.0, ms(100)), (100.0, ms(150)), (400.0, ms(250))],
            edge: 40.0,
            stroke_gap: ms(50),
            fling_reach: ms(499),
            fling_time: ms(150),
            wheel: (-1, 1),
            notch: 60.0,
            wheel_speed: 1500.0,
            bursts: [
                (1, 15, 3.0),
                (2, 100, 6.0),
                (2, 60, 9.0),
                (2, 30, 11.6),
                (3, 80, 18.0),
                (3, 60, 26.0),
                (3, 45, 35.4),
                (3, 15, 52.7),
                (4, 45, 75.0),
                (4, 30, 92.7),
                (4, 15, 109.0),
                (5, 15, 170.0),
                (6, 15, 244.8),
                (7, 15, 322.5),
                (8, 15, 406.5),
                (9, 15, 497.3),
                (10, 15, 589.0),
            ]
            .map(|(n, gap, pt)| (n, ms(gap), pt))
            .into(),
            burst_gap: ms(200),
            layout: keys::US.name.into(),
            swap_ctrl_cmd: None,
            unicode: None,
            unicode_ios: String::new(),
            chord_step: ms(15),
            caps_hold: ms(400),
            consumer_press: ms(60),
            globe_lead: ms(40),
            consumer_gap: ms(60),
            home,
            app_switcher,
            spotlight: vec![consumer(SEARCH, 1), cmd(0x2C)],
            siri: vec![Way::Globe(KEY_S)],
            menu,
            attach_wait: ms(10_000),
        }
    }

    /// The defaults for this phone.
    pub(crate) fn built_in(&self) -> Tuning {
        // only the shape matters for the ways
        Tuning::for_screen(self.points.0 as u32, self.points.1 as u32)
    }

    pub fn with_built_in_ways(&self) -> Tuning {
        let t = self.built_in();
        Tuning { home: t.home, app_switcher: t.app_switcher, spotlight: t.spotlight, siri: t.siri, menu: t.menu, ..self.clone() }
    }

    /// What belongs to this phone: its screen, its layout, and whatever differs from the built-in values. Those stay out,
    /// so that a better one in a later version reaches phones that are known already.
    pub fn to_saved(&self) -> Value {
        let (Ok(Value::Object(mut v)), Ok(b)) = (serde_json::to_value(self), serde_json::to_value(self.built_in())) else { return Value::Null };
        v.retain(|k, x| matches!(k.as_str(), "points" | "layout") || b[k] != *x);
        v.insert("version".into(), FORMAT.into());
        v.into()
    }

    /// And back. The names: what was dropped from an older format, None if it is this one.
    pub fn from_saved(v: &Value) -> (Tuning, Option<Vec<String>>) {
        let version = v.get("version").and_then(Value::as_u64);
        let (first, old) = (version.is_none(), version.is_none_or(|n| n < FORMAT as u64));
        let points = v.get("points").and_then(|p| <(f64, f64)>::deserialize(p).ok());
        let base = points.map(|points| Tuning { points, ..Tuning { points, ..Tuning::default() }.built_in() }).unwrap_or_default();
        let (Ok(Value::Object(mut all)), Some(v)) = (serde_json::to_value(&base), v.as_object()) else { return (base, old.then(Vec::new)) };
        let mut dropped = Vec::new();
        for (k, x) in v {
            if all.get(k).is_none_or(|now| now == x) {
                continue;
            }
            // the first format kept an order of ways without proof, and copies of the constants of its day
            let way = matches!(k.as_str(), "home" | "app_switcher" | "spotlight" | "siri" | "menu");
            let shipped = OLD.iter().any(|(n, ms)| n == k && serde_json::to_value(Duration::from_millis(*ms)).is_ok_and(|o| o == *x));
            if first && (way || shipped) || old && k == "swap_ctrl_cmd" {
                dropped.push(k.clone());
                continue;
            }
            // one broken value doesn't cost the others
            let mut one = all.clone();
            one.insert(k.clone(), x.clone());
            if Tuning::deserialize(Value::Object(one.clone())).is_ok() {
                all = one;
            }
        }
        (Tuning::deserialize(Value::Object(all)).unwrap_or(base), old.then_some(dropped))
    }

    /// A distance as bursts of the wheel: the longest that fits, then the next, so that it never turns back.
    pub fn split(&self, pt: f64) -> Vec<(u32, Duration, f64)> {
        let (mut left, mut v) = (pt.abs(), Vec::new());
        while let Some(b) = self.bursts.iter().rev().find(|b| b.2 <= left + 1.5 && b.2 > 0.0) {
            left -= b.2;
            v.push(*b);
        }
        v
    }

    /// Height over width of the upright screen.
    pub fn aspect(&self) -> f64 {
        self.points.1 / self.points.0.max(1.0)
    }

    /// How long the finger takes to scroll `pt`.
    pub fn time_of(&self, pt: f64) -> Duration {
        let [a, b, c] = self.scroll_time.map(|(d, t)| (d, t.as_secs_f64()));
        let (p, q) = if pt < b.0 { (a, b) } else { (b, c) };
        let t = p.1 + (q.1 - p.1) * (pt - p.0) / (q.0 - p.0).max(1.0);
        Duration::from_secs_f64(t.clamp(a.1, 2.0))
    }

    /// Modifiers of a [`Stroke`] as this phone wants them.
    pub(crate) fn bits(&self, mods: u8) -> u8 {
        if self.swap_ctrl_cmd != Some(true) {
            return mods;
        }
        let other = |from, to| if mods & from != 0 { to } else { 0 };
        mods & !(keys::CTRL | keys::CMD) | other(keys::CTRL, keys::CMD) | other(keys::CMD, keys::CTRL)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drags(ways: &[Way]) -> usize {
        ways.iter().filter(|w| matches!(w, Way::Drag { .. })).count()
    }

    #[test]
    fn phones_with_a_home_button_have_no_edge_gestures() {
        // SE 3, 15, 16 Pro Max, 14 Plus on its side
        for (w, h, bar) in [(750, 1334, false), (1179, 2556, true), (1320, 2868, true), (2778, 1284, true)] {
            let t = Tuning::for_screen(w, h);
            assert_eq!((drags(&t.home), drags(&t.app_switcher)), (bar as usize, bar as usize), "{w}x{h}");
            assert!(t.home.len() >= 3 && t.aspect() > 1.7);
            let (_, cc) = t.menu.iter().find(|(m, _)| *m == SystemMenu::ControlCenter).unwrap();
            assert!(matches!(&cc[1], Way::Drag { path, .. } if (path[0].1 == 0.0) == bar));
        }
        assert!(Tuning::for_screen(0, 0).aspect().is_finite());
    }

    #[test]
    fn points_of_every_screen() {
        for (w, h, pt) in [
            (750, 1334, (375, 667)), (828, 1792, (414, 896)), (1080, 2340, (375, 813)), (1125, 2436, (375, 812)), (1170, 2532, (390, 844)), (1179, 2556, (393, 852)),
            (1206, 2622, (402, 874)), (1242, 2688, (414, 896)), (2778, 1284, (428, 926)), (1290, 2796, (430, 932)), (1320, 2868, (440, 956)),
        ] {
            let p = Tuning::for_screen(w, h).points;
            assert_eq!((p.0.round() as i32, p.1.round() as i32), pt, "{w}x{h}");
        }
    }

    #[test]
    fn scroll_times() {
        let t = Tuning::default();
        assert_eq!([1.0, 10.0, 100.0, 400.0, 700.0].map(|pt| t.time_of(pt).as_millis()), [100, 100, 150, 250, 350]);
    }

    /// A real phone's, as saved by the version that learned from any movement (the swipe is first) and kept every constant.
    #[test]
    fn a_file_of_the_first_format_keeps_only_what_is_the_users() {
        let old: serde_json::Value = serde_json::from_str(include_str!("saved-without-proof.json")).unwrap();
        let v = old.as_object().unwrap().values().next().unwrap();
        assert!(v["home"][0]["drag"].is_object());
        let (t, dropped) = Tuning::from_saved(v);
        assert_eq!(t, Tuning::for_screen(1284, 2778));
        assert_eq!((t.chord_step, t.layout.as_str()), (ms(15), "us"));
        assert_eq!(dropped.unwrap(), ["chord_step", "home", "swap_ctrl_cmd"]);
        // the next format already had good ways, but still that
        let next = serde_json::json!({ "version": 1, "points": [428.0, 926.0], "layout": "us", "swap_ctrl_cmd": false, "home": serde_json::to_value(vec![Way::Globe(KEY_H)]).unwrap() });
        let (t, dropped) = Tuning::from_saved(&next);
        assert_eq!((t.swap_ctrl_cmd, t.home, dropped.unwrap()), (None, vec![Way::Globe(KEY_H)], vec!["swap_ctrl_cmd".to_owned()]));

        // set by hand, as no version ever had it
        let mut v = v.clone();
        v["settle"] = serde_json::to_value(ms(77)).unwrap();
        v["layout"] = "german".into();
        let (t, _) = Tuning::from_saved(&v);
        assert_eq!((t.settle, t.layout.as_str(), t.chord_step), (ms(77), "german", ms(15)));
        let (again, dropped) = Tuning::from_saved(&t.to_saved());
        assert_eq!((again, dropped), (t, None));
    }

    #[test]
    fn only_what_differs_is_saved() {
        let mut t = Tuning::for_screen(750, 1334);
        let names = |t: &Tuning| t.to_saved().as_object().unwrap().keys().cloned().collect::<Vec<_>>();
        assert_eq!(names(&t), ["layout", "points", "version"]);
        t.swap_ctrl_cmd = Some(true);
        t.home.rotate_left(1);
        assert_eq!(names(&t), ["home", "layout", "points", "swap_ctrl_cmd", "version"]);
        assert_eq!(Tuning::from_saved(&t.to_saved()), (t, None));
        for broken in ["{}", "3", r#"{"version":2,"points":"x","home":7}"#] {
            assert_eq!(Tuning::from_saved(&serde_json::from_str(broken).unwrap()).0, Tuning::default());
        }
    }

    #[test]
    fn swapped_modifiers() {
        let mut t = Tuning::default();
        assert_eq!(t.bits(keys::CMD | keys::SHIFT), keys::CMD | keys::SHIFT);
        t.swap_ctrl_cmd = Some(true);
        assert_eq!(t.bits(keys::CMD | keys::SHIFT), keys::CTRL | keys::SHIFT);
        assert_eq!(t.bits(keys::CTRL), keys::CMD);
        assert_eq!(t.bits(keys::CTRL | keys::CMD | keys::ALT), keys::CTRL | keys::CMD | keys::ALT);
    }
}
