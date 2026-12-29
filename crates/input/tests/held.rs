//! Held fingers against a phone that does what iOS does with a finger: slop, taps, flings, snapping, lifting.

use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use bt::hid::EncodedReport;
use input::{Hand, Sink, Tuning};
use phone::{Axis, Carried, Fingers, Grip, Hands, Hold, Seen};
use proto::{Code, Error, Result};

const SLOP: f64 = 10.0;

fn ms(v: u64) -> Duration {
    Duration::from_millis(v)
}

#[derive(Clone, Debug)]
enum Thing {
    /// Turned by `pos` rows; `start` while a finger is on it.
    Wheel { row: f64, last: f64, pos: f64, start: f64 },
    /// The knob in points from the left (or from the top).
    Slider { axis: usize, slop: f64, step: f64, scale: f64, knob: f64, start: f64, seen: Vec<f64> },
    Card { at: (f64, f64), thrown: bool },
    /// Rows of 50 points. One lifts after `lift`, if at all.
    List { lift: Option<Duration>, menu: Option<Duration>, from: i32, to: i32, scrolled: f64 },
    /// Zooms when the second touch starts soon after the first.
    Map { zoom: f64, pan: f64 },
}

struct Finger {
    since: Instant,
    start: (f64, f64),
    path: Vec<(Instant, f64, f64)>,
    far: f64,
    second: bool,
}

struct Glass {
    size: (f64, f64),
    turns: u8,
    thing: Thing,
    finger: Option<Finger>,
    before: Option<Instant>,
    /// Touches that ended as a tap, and their number in all.
    taps: u32,
    touches: u32,
    /// Speed at each release, in points per second.
    speeds: Vec<f64>,
    ends: Vec<(f64, f64)>,
    reports: Vec<Instant>,
    /// The mice aren't taken: only every so many-th move arrives.
    gaps: Option<usize>,
}

struct Phone {
    g: Mutex<Glass>,
    /// Report number and how long it takes.
    stall: Mutex<Option<(u64, Duration)>>,
    count: AtomicU64,
    fail_from: AtomicU64,
    fails: AtomicU64,
}

impl Sink for Phone {
    fn send(&self, r: EncodedReport) -> Result<()> {
        let n = self.count.fetch_add(1, SeqCst) + 1;
        if n >= self.fail_from.load(SeqCst) && self.fails.fetch_update(SeqCst, SeqCst, |v| v.checked_sub(1)).is_ok() {
            return Err(Error::new(Code::PhoneNotReady, "refused"));
        }
        if let Some((at, d)) = *self.stall.lock().unwrap() {
            if n == at {
                std::thread::sleep(d);
            }
        }
        if r.report_id == 2 {
            let v = |i| u16::from_le_bytes([r.payload[i], r.payload[i + 1]]) as f64 / 32767.0;
            self.glass().mouse(r.payload[0] == 1, v(1), v(3));
        }
        Ok(())
    }
    fn ready(&self) -> bool {
        true
    }
    fn interval(&self) -> Option<Duration> {
        Some(ms(10))
    }
    fn attach(&self, _: bool) -> Result<()> {
        Ok(())
    }
}

impl Phone {
    fn glass(&self) -> MutexGuard<'_, Glass> {
        self.g.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// The nth report from now.
    fn stall(&self, n: u64, d: Duration) {
        *self.stall.lock().unwrap() = Some((self.count.load(SeqCst) + n, d));
    }
    fn fail(&self, n: u64, times: u64) {
        self.fails.store(times, SeqCst);
        self.fail_from.store(self.count.load(SeqCst) + n, SeqCst);
    }
    /// Up, and never by a tap or in motion.
    fn ended_well(&self, what: &str) {
        let g = self.glass();
        assert!(g.finger.is_none(), "{what}: still down");
        assert_eq!(g.taps, 0, "{what}: a tap");
        assert!(g.speeds.iter().all(|v| *v < 40.0), "{what}: let go in motion, {:?}", g.speeds);
    }
}

impl Glass {
    fn mouse(&mut self, down: bool, x: f64, y: f64) {
        let now = Instant::now();
        self.reports.push(now);
        // the axes are the upright phone's; the picture is turned
        let (x, y) = match self.turns {
            0 => (x, y),
            1 => (1.0 - y, x),
            _ => (y, 1.0 - x),
        };
        let p = (x * self.size.0, y * self.size.1);
        match (&mut self.finger, down) {
            (None, true) => {
                let second = self.before.is_some_and(|t| now - t <= ms(450));
                self.before = Some(now);
                self.touches += 1;
                self.finger = Some(Finger { since: now, start: p, path: vec![(now, p.0, p.1)], far: 0.0, second });
                match &mut self.thing {
                    Thing::Wheel { pos, start, .. } => *start = *pos,
                    Thing::Slider { knob, start, .. } => *start = *knob,
                    _ => {}
                }
            }
            (Some(f), true) => {
                f.path.push((now, p.0, p.1));
                if self.gaps.is_some_and(|n| f.path.len() % n != 0) {
                    return;
                }
                let d = (p.0 - f.start.0, p.1 - f.start.1);
                f.far = f.far.max(d.0.hypot(d.1));
                self.thing.moved(f, d);
            }
            (Some(_), false) => {
                let f = self.finger.take().unwrap();
                // iOS takes the speed from the last moves, however long ago they were
                let tail = &f.path[f.path.len().saturating_sub(4)..];
                let (a, b) = (tail[0], tail[tail.len() - 1]);
                let t = (b.0 - a.0).as_secs_f64();
                let speed = if t > 0.0 { (b.1 - a.1).hypot(b.2 - a.2) / t } else { 0.0 };
                self.speeds.push(speed);
                self.ends.push(p);
                self.taps += (f.far < SLOP) as u32;
                self.thing.let_go(&f, speed);
            }
            (None, false) => {}
        }
    }
}

fn past(d: f64, slop: f64) -> f64 {
    d.signum() * (d.abs() - slop).max(0.0)
}

impl Thing {
    fn moved(&mut self, f: &Finger, d: (f64, f64)) {
        let now = f.since.elapsed();
        match self {
            Thing::Wheel { row, pos, start, .. } => {
                if f.far > SLOP {
                    *pos = *start - past(d.1, SLOP) / *row
                }
            }
            Thing::Slider { axis, slop, step, scale, knob, start, seen } => {
                let v = (*start + past([d.0, d.1][*axis], *slop) * *scale).clamp(0.0, 300.0);
                *knob = if *step > 0.0 { (v / *step).round() * *step } else { v };
                seen.push(*knob);
            }
            Thing::Card { at, .. } => {
                if f.far > SLOP {
                    *at = (past(d.0, SLOP), past(d.1, SLOP))
                }
            }
            Thing::List { lift, menu, to, from, scrolled } => {
                // the first move decides what it is
                let early = f.path.iter().find(|p| (p.1 - f.start.0).hypot(p.2 - f.start.1) > 2.0).map_or(now, |p| p.0 - f.since);
                if menu.is_some_and(|m| early >= m) {
                } else if lift.is_some_and(|l| early >= l) {
                    *to = *from + (d.1 / 50.0).round() as i32
                } else {
                    *scrolled = past(d.1, SLOP)
                }
            }
            Thing::Map { zoom, pan } => {
                if f.second {
                    *zoom = d.1
                } else {
                    *pan = past(d.1, SLOP)
                }
            }
        }
    }

    fn let_go(&mut self, f: &Finger, speed: f64) {
        match self {
            Thing::Wheel { row, last, pos, .. } => {
                // a tap on another row turns to it
                *pos += if f.far < SLOP { 1.0 } else if speed > 40.0 { speed * 0.3 / *row } else { 0.0 };
                *pos = pos.round().clamp(0.0, *last);
            }
            Thing::Card { thrown, at } => {
                *thrown |= speed > 100.0 && f.far > SLOP;
                if !*thrown && at.0.hypot(at.1) < 80.0 {
                    *at = (0.0, 0.0)
                }
            }
            _ => {}
        }
    }
}

const SCREENS: [(u32, u32); 3] = [(750, 1334), (1284, 2778), (1320, 2868)];

fn tuning(screen: (u32, u32)) -> Tuning {
    Tuning { wake: ms(6), settle: ms(4), event: ms(10), linger: ms(5), stroke_gap: ms(5), ..Tuning::for_screen(screen.0, screen.1) }
}

fn with(t: Tuning, thing: Thing) -> (Arc<Phone>, Hand) {
    let p = Arc::new(Phone {
        g: Mutex::new(Glass { size: t.points, turns: 0, thing, finger: None, before: None, taps: 0, touches: 0, speeds: vec![], ends: vec![], reports: vec![], gaps: None }),
        stall: Mutex::default(),
        count: AtomicU64::new(0),
        fail_from: AtomicU64::new(u64::MAX),
        fails: AtomicU64::new(0),
    });
    let h = Hand::new(p.clone(), t);
    h.point((0.5, 0.45)).unwrap();
    (p, h)
}

fn phone(thing: Thing) -> (Arc<Phone>, Hand) {
    with(tuning(SCREENS[1]), thing)
}

fn wheel(row: f64, last: f64, pos: f64) -> Thing {
    Thing::Wheel { row, last, pos, start: pos }
}

fn slider(slop: f64, step: f64) -> Thing {
    Thing::Slider { axis: 0, slop, step, scale: 1.0, knob: 100.0, start: 100.0, seen: vec![] }
}

fn card() -> Thing {
    Thing::Card { at: (0.0, 0.0), thrown: false }
}

fn list(lift: Option<u64>, menu: Option<u64>) -> Thing {
    Thing::List { lift: lift.map(ms), menu: menu.map(ms), from: 3, to: 3, scrolled: 0.0 }
}

fn turned(p: &Phone) -> f64 {
    let Thing::Wheel { pos, .. } = p.glass().thing else { panic!() };
    pos
}

fn knob(p: &Phone) -> (f64, Vec<f64>) {
    let Thing::Slider { knob, seen, .. } = &p.glass().thing else { panic!() };
    (*knob, seen.clone())
}

#[test]
fn a_wheel_follows_one_to_one_and_waits_for_the_look() {
    let (p, h) = phone(wheel(32.0, 40.0, 10.0));
    let mut f = h.hold((0.5, 0.5), Grip::wheel()).unwrap();
    f.content(-64.0).unwrap();
    assert!((turned(&p) - 12.0).abs() < 0.02, "{}", turned(&p));
    f.wait(ms(120)).unwrap();
    assert!((turned(&p) - 12.0).abs() < 0.02, "it stays there while somebody looks");
    assert!(f.followed(-64.0));
    // back a little, and on: the slop stays on its side
    f.content(-32.0).unwrap();
    assert!((turned(&p) - 11.0).abs() < 0.02);
    f.content(-96.0).unwrap();
    f.lift().unwrap();
    assert_eq!(turned(&p), 13.0);
    p.ended_well("wheel");
    assert_eq!(p.glass().touches, 1);
}

#[test]
fn whole_rows_on_every_screen_and_every_row_height() {
    for s in SCREENS {
        for row in [24.0, 32.0, 60.0] {
            let (p, h) = with(tuning(s), wheel(row, 200.0, 100.0));
            let mut want = 100;
            for (rows, most) in [(1, 10), (-1, 10), (3, 10), (-7, 4), (60, 60)] {
                let n = h.rows((0.5, 0.55), row, rows, most).unwrap();
                assert!(n.signum() == rows.signum() && n.unsigned_abs() <= most.min(rows.unsigned_abs()));
                want += n;
                assert_eq!(turned(&p), f64::from(want), "{s:?} {row} {rows}: {n}");
            }
            // one stroke ends at the screen, not beyond
            assert!(want - 100 + 4 < 60);
            p.ended_well("rows");
        }
    }
}

#[test]
fn rows_without_room_or_sense_turn_nothing() {
    let (p, h) = phone(wheel(100.0, 9.0, 5.0));
    assert_eq!(h.rows((0.5, 0.1), 100.0, 2, 9).unwrap_err().code, Code::BadRequest);
    assert_eq!(turned(&p), 5.0);
    p.ended_well("no room");
    let n = p.glass().touches;
    for (row, rows, most) in [(0.0, 1, 1), (f64::NAN, 1, 1), (32.0, 0, 1), (32.0, 1, 0), (900.0, 1, 1)] {
        assert!(h.rows((0.5, 0.5), row, rows, most).is_err());
    }
    assert_eq!(p.glass().touches, n);
    // an end of the wheel: it says what the finger did, the look finds the end
    h.rows((0.5, 0.6), 100.0, -4, 9).unwrap();
    h.rows((0.5, 0.4), 100.0, -4, 9).unwrap();
    assert_eq!(turned(&p), 0.0);
}

#[test]
fn sliders_go_where_they_are_told_and_never_beyond() {
    for (slop, scale) in [(0.0, 1.0), (10.0, 1.0), (10.0, 0.86), (0.0, 1.1), (10.0, 1.17)] {
        for goal in [170.0, 103.0, 40.0] {
            let (p, h) = phone(slider(slop, 0.0));
            if let Thing::Slider { scale: k, .. } = &mut p.glass().thing {
                *k = scale;
            }
            let mut f = h.hold((0.45, 0.5), Grip::slider(Axis::Across)).unwrap();
            let way: f64 = goal - 100.0;
            // a first look after 14 points, or as many as there are to go; more until something follows
            let mut first = way.signum() * way.abs().min(14.0);
            f.by(first, 0.0).unwrap();
            while !f.followed(knob(&p).0 - 100.0) && first.abs() < 14.0 {
                first += way.signum();
                f.by(way.signum(), 0.0).unwrap();
            }
            for _ in 0..4 {
                if (knob(&p).0 - goal).abs() > 0.5 {
                    f.approach(way).unwrap();
                    f.followed(knob(&p).0 - 100.0);
                }
            }
            let there = knob(&p).0;
            assert!((there - goal).abs() <= 1.0, "slop {slop} scale {scale} to {goal}: {there}");
            f.lift().unwrap();
            assert!((knob(&p).0 - there).abs() < 0.05, "the way up doesn't move it");
            let (lo, hi) = if way > 0.0 { (99.9, goal + 1.0) } else { (goal - 1.0, 100.1) };
            assert!(knob(&p).1.iter().all(|v| (lo..=hi).contains(v)), "{:?}", knob(&p).1);
            p.ended_well("slider");
        }
    }
}

#[test]
fn a_stepped_slider_and_one_that_does_not_follow() {
    let (p, h) = phone(slider(0.0, 25.0));
    let mut f = h.hold((0.4, 0.5), Grip::slider(Axis::Across)).unwrap();
    f.content(14.0).unwrap();
    assert!(f.followed(knob(&p).0 - 100.0), "it jumped a step");
    f.back().unwrap();
    assert_eq!(knob(&p).0, 100.0);
    p.ended_well("steps");
    // something else is there: nothing follows, and the mice may be lost
    let (p, h) = phone(slider(500.0, 0.0));
    p.glass().gaps = Some(9);
    let mut f = h.hold((0.4, 0.5), Grip::slider(Axis::Across)).unwrap();
    f.content(14.0).unwrap();
    assert!(!f.followed(knob(&p).0 - 100.0) && !f.followed(f64::NAN) && !f.followed(-30.0));
    f.lift_lost().unwrap();
    p.ended_well("lost mice");
}

#[test]
fn a_card_is_held_turned_back_or_taken_on() {
    let (p, h) = phone(card());
    let at = |p: &Phone| {
        let Thing::Card { at, thrown } = p.glass().thing else { panic!() };
        assert!(!thrown);
        at
    };
    let mut f = h.hold((0.5, 0.5), Grip::card(Axis::Across)).unwrap();
    f.content(90.0).unwrap();
    assert!((at(&p).0 - 90.0).abs() < 0.1);
    f.back().unwrap();
    assert_eq!(at(&p), (0.0, 0.0));
    let mut f = h.hold((0.5, 0.5), Grip::card(Axis::Across)).unwrap();
    f.content(-60.0).unwrap();
    f.content(-150.0).unwrap();
    f.lift().unwrap();
    assert!((at(&p).0 + 150.0).abs() < 0.1);
    p.ended_well("card");
}

/// Each way to end, before any move, after a small one and after a large one.
#[test]
fn every_end_is_neither_a_tap_nor_a_fling() {
    type End = fn(&Phone, &Hand, Box<dyn Hold>);
    let ends: [(&str, End); 7] = [
        ("lift", |_, _, f| f.lift().unwrap()),
        ("back", |_, _, f| f.back().unwrap()),
        ("lost", |_, _, f| f.lift_lost().unwrap()),
        ("dropped", |_, _, f| drop(f)),
        ("released", |_, h, mut f| {
            let t = Instant::now();
            h.release_all();
            assert!(t.elapsed() < ms(900), "{:?}", t.elapsed());
            assert_eq!(f.by(5.0, 0.0).unwrap_err().code, Code::Cancelled);
        }),
        ("refused once", |p, _, mut f| {
            p.fail(4, 1);
            assert!(f.by(0.0, 30.0).is_err());
            assert_eq!(f.lift().unwrap_err().code, Code::Cancelled);
        }),
        ("panic", |_, _, f| {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                let _f = f;
                panic!("the reader breaks");
            }));
            assert!(r.is_err());
        }),
    ];
    for (name, end) in ends {
        for thing in [wheel(32.0, 40.0, 10.0), slider(0.0, 0.0), card(), list(None, None)] {
            for way in [0.0, 5.0, -60.0] {
                let grip = if matches!(thing, Thing::Slider { .. }) { Grip::slider(Axis::Across) } else { Grip::wheel() };
                let (p, h) = phone(thing.clone());
                let mut f = h.hold((0.4, 0.5), grip).unwrap();
                if way != 0.0 {
                    if grip.axis == Axis::Across { f.by(way, 0.0).unwrap() } else { f.by(0.0, way).unwrap() }
                }
                end(&p, &h, f);
                p.ended_well(&format!("{name}, {way}, {thing:?}"));
                if name == "back" || name == "dropped" || name == "panic" {
                    match &p.glass().thing {
                        Thing::Wheel { pos, .. } => assert_eq!(*pos, 10.0, "{name} {way}"),
                        Thing::Slider { knob, .. } => assert!((knob - 100.0).abs() < 0.4, "{name} {way}: {knob}"),
                        Thing::Card { at, .. } => assert_eq!(*at, (0.0, 0.0), "{name} {way}"),
                        _ => {}
                    }
                }
                // free again for others
                h.tap((0.5, 0.5), 1).unwrap();
            }
        }
    }
}

#[test]
fn stopped_in_the_middle_of_a_move() {
    for grip in [Grip::wheel(), Grip::slider(Axis::Down)] {
        for after in [15, 60, 150, 260] {
            let (p, h) = phone(card());
            let mut f = h.hold((0.5, 0.7), grip).unwrap();
            std::thread::scope(|s| {
                let t = s.spawn(move || f.by(0.0, -300.0).map_err(|e| e.code));
                std::thread::sleep(ms(after));
                let t0 = Instant::now();
                h.release_all();
                assert!(p.glass().finger.is_none() && t0.elapsed() < ms(900), "{:?}", t0.elapsed());
                assert_eq!(t.join().unwrap(), Err(Code::Cancelled));
            });
            p.ended_well(&format!("after {after}"));
            let n = p.glass().touches;
            std::thread::sleep(ms(60));
            assert_eq!(p.glass().touches, n, "nothing is pressed after it");
        }
    }
}

#[test]
fn a_stalled_link_makes_no_jump_and_no_speed() {
    for at in [3, 12, 20, 28] {
        let (p, h) = phone(wheel(32.0, 40.0, 10.0));
        let mut f = h.hold((0.5, 0.6), Grip::wheel()).unwrap();
        p.stall(at, ms(250));
        f.content(-96.0).unwrap();
        f.lift().unwrap();
        assert_eq!(turned(&p), 13.0, "{at}");
        p.ended_well("stall");
    }
}

#[test]
fn a_forgotten_finger_comes_up_quietly_and_stays_awake_until_then() {
    let t = Tuning { max_hold: ms(900), wake_after: ms(300), ..tuning(SCREENS[1]) };
    let (p, h) = with(t, wheel(32.0, 40.0, 10.0));
    let f = h.hold((0.5, 0.5), Grip::wheel()).unwrap();
    let pressed = p.glass().reports.len() - 1;
    // from the press itself: this PC may be slow to come back from the call
    let since = p.glass().reports[pressed];
    while p.glass().finger.is_some() && since.elapsed() < ms(8000) {
        std::thread::sleep(ms(5));
    }
    assert!(since.elapsed() >= ms(850));
    p.ended_well("watchdog");
    assert_eq!(turned(&p), 10.0);
    {
        let g = p.glass();
        let early = g.reports[pressed..].iter().filter(|t| **t - g.reports[pressed] < ms(850)).count();
        assert!(early >= 5, "the pointer would fall asleep: {early} reports");
    }
    assert_eq!(f.lift().unwrap_err().code, Code::Cancelled);
}

#[test]
fn nobody_else_touches_a_phone_with_a_held_finger() {
    let (p, h) = phone(card());
    let mut f = h.hold((0.5, 0.5), Grip::card(Axis::Down)).unwrap();
    f.by(0.0, 40.0).unwrap();
    let n = p.count.load(SeqCst);
    for r in [h.tap((0.2, 0.2), 1), h.key("a"), h.park(), h.release(), h.hold((0.3, 0.3), Grip::wheel()).map(drop)] {
        assert_eq!(r.unwrap_err().code, Code::PhoneBusy);
    }
    h.nudge().unwrap();
    assert_eq!(p.count.load(SeqCst), n, "nothing was sent");
    f.lift().unwrap();
    h.tap((0.2, 0.2), 1).unwrap();
}

#[test]
fn no_room_and_no_time_leave_the_finger_where_it_is() {
    let (p, h) = phone(card());
    for at in [(0.01, 0.5), (0.5, 0.995), (0.5, 0.0), (f64::NAN, 0.5)] {
        assert_eq!(h.hold(at, Grip::wheel()).map(drop).unwrap_err().code, Code::BadRequest);
        assert!(h.tap_then_drag(at, &[(0.5, 0.5)], ms(0), ms(100)).is_err());
    }
    assert_eq!(p.glass().touches, 0);
    let mut f = h.hold((0.5, 0.5), Grip::card(Axis::Down)).unwrap();
    f.by(0.0, 50.0).unwrap();
    assert_eq!(f.by(0.0, 5000.0).unwrap_err().code, Code::BadRequest);
    assert!(f.by(f64::INFINITY, 0.0).is_err());
    assert_eq!(f.wait(ms(60_000)).unwrap_err().code, Code::WaitTimeout);
    assert_eq!(f.finger(), (0.0, 50.0));
    f.by(0.0, 20.0).unwrap();
    f.lift().unwrap();
    p.ended_well("refused moves");
}

#[test]
fn the_picture_may_be_turned() {
    for turns in [1, 3] {
        let t = tuning(SCREENS[1]);
        let (w, hgt) = t.points;
        let (p, h) = with(t, wheel(32.0, 40.0, 10.0));
        (p.glass().size, p.glass().turns) = ((hgt, w), turns);
        h.set_rotation(turns);
        assert_eq!(h.rows((0.3, 0.5), 32.0, 3, 9).unwrap(), 3);
        assert_eq!(turned(&p), 13.0, "{turns}");
        p.ended_well("turned");
    }
}

#[test]
fn a_tap_and_a_drag_count_as_one_or_nothing_is_dragged() {
    let (p, h) = phone(Thing::Map { zoom: 0.0, pan: 0.0 });
    h.tap_then_drag((0.5, 0.5), &[(0.5, 0.62)], ms(50), ms(200)).unwrap();
    {
        let g = p.glass();
        let Thing::Map { zoom, pan } = g.thing else { panic!() };
        assert!((zoom - 0.12 * g.size.1).abs() < 0.1 && pan == 0.0, "{zoom} {pan}");
        assert_eq!((g.touches, g.taps), (2, 1));
        assert!(g.speeds[1] < 40.0);
    }
    // the link stalls: at the first press, its release, and the second press
    for at in [2, 3, 4] {
        let (p, h) = phone(Thing::Map { zoom: 0.0, pan: 0.0 });
        p.stall(at, ms(500));
        let e = h.tap_then_drag((0.5, 0.5), &[(0.5, 0.62)], ms(0), ms(200)).unwrap_err();
        assert!(e.code == Code::PhoneBusy && !e.retryable);
        let g = p.glass();
        let Thing::Map { zoom, pan } = g.thing else { panic!() };
        assert!(zoom == 0.0 && pan.abs() < 7.0 && g.finger.is_none(), "{at}: {zoom} {pan}");
        assert_eq!(g.taps, 1, "{at}: the second is no tap");
    }
    let n = p.glass().touches;
    assert!(h.tap_then_drag((0.5, 0.5), &[(0.5, 0.505)], ms(0), ms(200)).is_err(), "too short");
    assert!(h.tap_then_drag((0.5, 0.5), &[(0.5, 1.0)], ms(0), ms(200)).is_err(), "off the screen");
    assert!(h.tap_then_drag((0.5, 0.5), &[], ms(0), ms(200)).is_err());
    assert!(h.tap_then_drag((0.5, 0.5), &[(0.5, 0.7)], ms(9000), ms(2000)).is_err());
    assert_eq!(p.glass().touches, n);
}

#[test]
fn a_row_is_carried_once_it_lifted() {
    let run = |thing: Thing, tells: Option<(u64, Seen)>, most: u64| {
        let (p, h) = phone(thing);
        let start = Instant::now();
        // the finger is down a few ms after this
        let mut seen = || Ok(tells.filter(|t| start.elapsed() > ms(t.0)).map_or(Seen::NotYet, |t| t.1));
        let r = h.carry((0.5, 0.4), (0.5, 0.4 + 100.0 / 926.0), ms(most), ms(60), &mut seen).unwrap();
        let g = p.glass();
        assert!(g.finger.is_none() && g.speeds[0] < 40.0);
        let Thing::List { from, to, scrolled, .. } = g.thing else { panic!() };
        (r, to - from, scrolled, g.taps)
    };
    assert_eq!(run(list(Some(200), None), Some((320, Seen::Lifted)), 1500), (Carried::Dropped, 2, 0.0, 0));
    // a menu: up in place
    assert_eq!(run(list(None, Some(200)), Some((320, Seen::Menu)), 1500), (Carried::Menu, 0, 0.0, 1));
    // never: no tap, no order changed, the list back in its place
    assert_eq!(run(list(None, None), None, 250), (Carried::NotLifted, 0, 0.0, 0));
    // lifted, but nobody saw it
    assert_eq!(run(list(Some(200), None), None, 350), (Carried::NotLifted, 0, 0.0, 0));
    // the look fails while it is held
    let (p, h) = phone(list(Some(100), None));
    let r = h.carry((0.5, 0.4), (0.5, 0.6), ms(1000), ms(0), &mut || Err(Error::new(Code::CaptureLost, "no picture")));
    assert_eq!(r.unwrap_err().code, Code::CaptureLost);
    p.ended_well("no picture");
}

#[test]
fn a_short_drag_ends_exactly_where_it_was_told() {
    for s in SCREENS {
        let t = tuning(s);
        for pt in [13.0, 27.0, 40.0, 90.0, 149.0, -40.0] {
            for event in [10, 15, 20] {
                let (p, h) = with(Tuning { event: ms(event), ..t.clone() }, slider(0.0, 0.0));
                h.drag(&[(0.4, 0.5), (0.4 + pt / t.points.0, 0.5)], ms(0), ms(200), ms(150)).unwrap();
                let (at, seen) = knob(&p);
                assert!((at - 100.0 - pt).abs() < 0.02, "{s:?} {pt}: {at}");
                let most = seen.iter().map(|v| (v - 100.0) * pt.signum()).fold(0.0, f64::max);
                assert!(most <= pt.abs() + 0.35, "{pt}: went to {most}");
                p.ended_well("short drag");
            }
        }
    }
}
