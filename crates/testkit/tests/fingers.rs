//! Held fingers on pages of our own: what the simulated screen gets from the code that moves a real phone's.

use std::time::Duration;

use phone::*;
use proto::Code;
use testkit::{Config, Model, Page, Scene, Sim};

/// A wheel (up and down) and a slider's knob (across), whichever way the finger goes first.
#[derive(Default)]
struct Controls {
    row: f32,
    turned: f32,
    knob: f32,
    seen: Vec<f32>,
    from: (f32, f32),
    before: (f32, f32),
    taps: u32,
    ups: u32,
    last: Vec<(f32, f64)>,
    /// Speed at the last release, points per second.
    speed: f64,
    chars: String,
}

impl Page for Controls {
    fn draw(&self, _: &mut Scene, _: (f32, f32), _: f64) {}
    fn tap(&mut self, _: Option<u32>, _: (f32, f32), _: f64) {
        self.taps += 1;
    }
    fn down(&mut self, p: (f32, f32), now: f64) {
        (self.from, self.before, self.last) = (p, (self.turned, self.knob), vec![(0.0, now)]);
    }
    fn drag(&mut self, p: (f32, f32), now: f64) {
        let d = (p.0 - self.from.0, p.1 - self.from.1);
        let slop = |v: f32| v.signum() * (v.abs() - 10.0).max(0.0);
        self.turned = self.before.0 - slop(d.1) / self.row;
        self.knob = self.before.1 + d.0;
        self.seen.push(self.knob);
        self.last.push((d.0.hypot(d.1), now));
    }
    fn up(&mut self, _: (f32, f32), _: f64) {
        self.ups += 1;
        let n = self.last.len();
        let (a, b) = (self.last[n.saturating_sub(4)], self.last[n - 1]);
        self.speed = ((b.0 - a.0).abs() as f64) / (b.1 - a.1).max(0.004);
        self.turned = self.turned.round();
    }
    fn typed(&mut self, c: char, _: f64) {
        self.chars.push(c);
    }
}

fn phone(model: Model) -> Sim {
    let s = Sim::new(Config { model, ..Config::default() });
    s.ui(|u| u.show(Controls { row: 32.0, ..Controls::default() }));
    s
}

/// The page, once everything sent has arrived there.
fn page<R>(s: &Sim, f: impl FnOnce(&mut Controls) -> R) -> R {
    s.all_arrived();
    s.ui(|u| f(u.page()))
}

#[test]
fn whole_rows_arrive_on_every_model() {
    for m in Model::ALL {
        let s = phone(m);
        let mut at = 0;
        for (rows, most) in [(3, 9), (-2, 9), (40, 5)] {
            at += s.rows((0.5, 0.6), 32.0, rows, most).unwrap();
            page(&s, |p| assert!(p.turned == at as f32 && p.taps == 0 && p.speed < 40.0, "{m:?} {rows}: {} {}", p.turned, p.speed));
        }
        assert_eq!(s.inputs(), 3);
    }
}

#[test]
fn a_finger_waits_for_the_look_and_nothing_else_is_sent_meanwhile() {
    let s = phone(Model::PRO);
    let mut h = s.hold((0.4, 0.5), Grip::slider(Axis::Across)).unwrap();
    assert!(s.held());
    let goal = 70.0;
    for _ in 0..6 {
        let now = page(&s, |p| p.knob) as f64;
        if (now - goal).abs() < 0.5 {
            break;
        }
        h.followed(now);
        h.approach(goal).unwrap();
    }
    for r in [s.tap((0.1, 0.1), 1), s.key("a"), s.point((0.2, 0.2)), s.rows((0.5, 0.5), 32.0, 1, 1).map(drop)] {
        assert_eq!(r.unwrap_err().code, Code::PhoneBusy);
    }
    s.nudge().unwrap();
    h.lift().unwrap();
    page(&s, |p| {
        assert!((p.knob - 70.0).abs() < 0.5 && p.seen.iter().all(|v| *v < 70.6), "{:?}", p.seen);
        assert_eq!((p.taps, p.ups), (0, 1));
    });
    assert!(!s.held());
    s.tap((0.5, 0.5), 1).unwrap();
    page(&s, |p| assert_eq!(p.taps, 1));
}

#[test]
fn let_go_from_outside_or_dropped_it_is_no_tap() {
    for how in 0..3 {
        let s = phone(Model::PLUS);
        let mut h = s.hold((0.5, 0.5), Grip::wheel()).unwrap();
        match how {
            0 => s.release_all(),
            1 => drop(h),
            _ => {
                h.by(0.0, -90.0).unwrap();
                s.release_all();
                assert_eq!(h.by(0.0, 1.0).unwrap_err().code, Code::Cancelled);
            }
        }
        page(&s, |p| assert!(p.taps == 0 && p.ups == 1 && p.speed < 40.0, "{how}: {} {} {}", p.taps, p.ups, p.speed));
        assert!(!s.held());
    }
}

/// iOS swallows the start of a move then: nothing follows, and the way up is far off.
#[test]
fn without_the_mice_nothing_follows() {
    let s = phone(Model::PLUS);
    s.take_mice(false);
    let mut h = s.hold((0.5, 0.5), Grip::wheel()).unwrap();
    h.content(-64.0).unwrap();
    assert!(page(&s, |p| p.turned) == 0.0 && !h.followed(0.0));
    h.lift_lost().unwrap();
    page(&s, |p| assert_eq!((p.taps, p.ups), (0, 1)));
}

#[test]
fn a_lost_link_is_told_and_leaves_nothing_down() {
    let s = phone(Model::PLUS);
    let mut h = s.hold((0.5, 0.5), Grip::wheel()).unwrap();
    s.fault(testkit::Fault::BluetoothLost);
    assert!(h.by(0.0, 40.0).is_err());
    drop(h);
    assert!(!s.held());
    assert_eq!(s.hold((0.5, 0.5), Grip::wheel()).map(drop).unwrap_err().code, Code::PhoneNotReady);
}

#[test]
fn a_tap_and_a_drag_and_something_carried() {
    let s = phone(Model::PLUS);
    s.tap_then_drag((0.5, 0.5), &[(0.5, 0.6)], Duration::ZERO, Duration::from_millis(150)).unwrap();
    page(&s, |p| assert!(p.taps == 1 && p.ups == 1 && (p.last.last().unwrap().0 - 92.6).abs() < 0.5, "{:?}", p.last));
    let mut looks = 0;
    let r = s.carry((0.5, 0.4), (0.5, 0.5), Duration::from_secs(3), Duration::from_millis(50), &mut || {
        looks += 1;
        Ok(if looks > 5 { Seen::Lifted } else { Seen::NotYet })
    });
    assert_eq!(r.unwrap(), Carried::Dropped);
    page(&s, |p| assert!(p.ups == 2 && (p.last.last().unwrap().0 - 92.6).abs() < 0.5));
}

#[test]
fn characters_only_where_the_phone_takes_them() {
    let s = phone(Model::PLUS);
    assert_eq!(s.characters(), Characters::Off);
    assert!(s.try_unicode("é").is_err() && s.text("é").is_err());
    s.take_characters(Characters::Taken);
    assert!(s.text("é").is_err(), "not proven yet");
    s.try_unicode("é中").unwrap();
    s.unicode_works("26.4.2", true);
    s.text("ü").unwrap();
    page(&s, |p| assert_eq!(p.chars, "é中ü"));
    s.on_ios("26.4.2");
    assert_eq!(s.told_unicode(), Some(("26.4.2".into(), true)));
    s.on_ios("27");
    assert!(s.told_unicode().is_none() && s.text("ü").is_err());
}

/// The program takes what changes on this way for its own pointer, so it has to be the same as on a phone. The edge is the last
/// point of the screen.
#[test]
fn the_pointer_is_parked_where_the_real_hand_parks_it() {
    let sim = Sim::new(Config::default());
    sim.tap((0.5, 0.6), 1).unwrap();
    sim.park().unwrap();
    let ((w, h), to) = (sim.ui(|u| u.size()), input::Tuning::default().park);
    let there = || sim.ui(|u| u.pointer).is_some_and(|p| (p.0 - (w * to.0 as f32).min(w - 1.0)).abs() < 0.5 && (p.1 - h * to.1 as f32).abs() < 0.5);
    for _ in 0..400 {
        if there() {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("{:?}", sim.ui(|u| u.pointer));
}
