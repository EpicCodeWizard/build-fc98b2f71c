//! What stands on the page only briefly between two looks comes with the next answer, once. What is somebody else's never does.

mod common;

use std::time::Duration;

use common::*;
use pipe::Service;
use proto::wire::Call;
use proto::*;
use serde_json::{Value, json};
use testkit::{Page, Rect, Rgb, Scene};

const INK: Rgb = Rgb(0, 0, 0);
const WHITE: Rgb = Rgb(255, 255, 255);
const SAID: &str = "Shown only briefly";

type Says = (f64, f64, f32, &'static str);

/// A page with a button, and what shows from when to when, at which height, in seconds after the button was pressed or the
/// page came up.
#[derive(Default)]
struct Garden {
    says: Vec<Says>,
    /// They start by themselves.
    alone: bool,
    came: Option<f64>,
    pressed: Option<f64>,
    lines: Vec<&'static str>,
}

impl Garden {
    fn new(says: &[Says]) -> Garden {
        Garden { says: says.to_vec(), lines: vec!["Garden", "Water the beans", "Pick the berries", "Sweep the path", "Feed the hens"], ..Garden::default() }
    }

    fn since(&self, now: f64) -> f64 {
        self.pressed.or(self.came.filter(|_| self.alone)).map_or(-1.0, |t| now - t)
    }
}

impl Page for Garden {
    fn draw(&self, s: &mut Scene, (w, h): (f32, f32), now: f64) {
        for (i, t) in self.lines.iter().enumerate() {
            s.text(24.0, 210.0 + 40.0 * i as f32, 18.0, INK, false, t);
        }
        let t = self.since(now);
        for (_, _, y, text) in self.says.iter().filter(|x| t >= x.0 && t < x.1) {
            let r = Rect::new(20.0, y - 26.0, w - 40.0, 44.0);
            s.cover(r);
            s.fill(r, 10.0, Rgb(60, 60, 70));
            s.text(36.0, *y, 18.0, WHITE, false, text);
        }
        let b = Rect::new(40.0, h * 0.8, w - 80.0, 50.0);
        s.fill(b, 10.0, WHITE);
        s.centred(w / 2.0, h * 0.8 + 32.0, 20.0, INK, false, "Send");
        s.hit(b, 1);
    }
    fn tap(&mut self, hit: Option<u32>, _: (f32, f32), now: f64) {
        if hit == Some(1) {
            self.pressed = Some(now);
        }
    }
    fn advance(&mut self, now: f64) {
        self.came.get_or_insert(now);
    }
    fn busy(&self, now: f64) -> bool {
        self.came.is_none() || (0.0..self.says.iter().map(|x| x.1).filter(|t| *t < 50.0).fold(0.5, f64::max) + 0.3).contains(&self.since(now))
    }
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// In front, looked at, and the phone held by this agent.
fn on(p: impl Page) -> Rig {
    let r = rig();
    r.sim.ui(|u| u.show(p));
    look(&r);
    r
}

fn look(r: &Rig) -> BatchResult {
    r.good(json!([{ "do": "wait_for", "stable": true }]))
}

fn press(r: &Rig, wait: u64) -> BatchResult {
    r.good(json!([{ "do": "tap", "text": "Send" }, { "do": "wait", "ms": wait }]))
}

fn told(b: &BatchResult) -> Option<&String> {
    b.notes.iter().find(|n| n.contains(SAID))
}

fn screen(v: Value) -> Call {
    Call::Screen(serde_json::from_value(v).unwrap())
}

/// Everything that this client can be told, now and later.
fn all(r: &Rig, first: &BatchResult) -> String {
    std::thread::sleep(ms(300));
    let mut s = format!("{first:?} {:?}", look(r));
    for a in [json!({ "detail": "text" }), json!({ "force": true })] {
        s += &r.call(screen(a)).unwrap().body.to_string();
    }
    s += r.call(screen(json!({ "flashed": true }))).map_or("", |_| "A PICTURE");
    s + &r.call(Call::Device { phone: None, cmd: DeviceCmd::LastBatch }).map_or(String::new(), |a| a.body.to_string())
}

const FAILED: Says = (0.4, 1.4, 560.0, "Couldn't send");

#[test]
fn a_message_that_went_during_a_call_is_told_once() {
    let r = on(Garden::new(&[FAILED]));
    let b = press(&r, 2200);
    let note = told(&b).unwrap_or_else(|| panic!("{b:?}"));
    assert!(note.contains("'Couldn't send'") && !note.contains("beans"), "{note}");
    let secs: f32 = note.split(" s)").next().unwrap().rsplit('(').next().unwrap().parse().unwrap();
    assert!((0.7..1.3).contains(&secs), "{note}");
    let a = r.call(screen(json!({ "flashed": true }))).unwrap();
    assert!(a.images.len() == 1 && a.images[0].height < a.images[0].width, "only its place");
    assert!(told(&look(&r)).is_none());
    assert!(!r.call(screen(json!({ "detail": "text" }))).unwrap().body.to_string().contains(SAID));
}

#[test]
fn between_two_calls_too_and_by_every_way_to_look() {
    for by_screen in [false, true] {
        // the page answers at once, so that the first call is over before the message comes
        let r = on(Garden::new(&[(0.0, 99.0, 480.0, "On its way"), (2.0, 3.2, 560.0, "Couldn't send")]));
        let first = r.call(batch(json!([{ "do": "tap", "text": "Send" }]), "text")).unwrap().body.to_string();
        assert!(first.contains("On its way") && !first.contains("Couldn't"), "the test's own times: {first}");
        std::thread::sleep(ms(3800));
        let note = if by_screen { r.screen(json!({ "detail": "text" })).unwrap().0.note } else { told(&look(&r)).cloned() };
        assert!(note.as_ref().is_some_and(|n| n.contains("'Couldn't send'")), "{by_screen}: {note:?}");
    }
}

/// The words of the page that it covered are back afterwards.
#[test]
fn a_message_over_other_words_is_told() {
    let r = on(Garden::new(&[(0.4, 1.4, 290.0, "Couldn't send")]));
    let b = press(&r, 2200);
    assert!(told(&b).is_some_and(|n| n.contains("Couldn't send") && !n.contains("berries") && !n.contains("beans")), "{b:?}");
}

#[test]
fn one_message_that_gives_way_to_another_is_told() {
    let r = on(Garden::new(&[(0.3, 1.2, 560.0, "All sent"), (1.2, 99.0, 560.0, "Refused by the shop")]));
    let b = press(&r, 2200);
    assert!(told(&b).is_some_and(|n| n.contains("'All sent'") && !n.contains("Refused")), "{b:?}");
}

#[test]
fn what_the_agent_saw_is_not_told() {
    let r = on(Garden::new(&[(0.3, 2.5, 560.0, "Couldn't send")]));
    r.good(json!([{ "do": "tap", "text": "Send" }, { "do": "wait_for", "text": "Couldn't send" }]));
    std::thread::sleep(ms(3000));
    assert!(told(&look(&r)).is_none());
}

/// Whether one digit is another or all of them.
#[test]
fn a_counter_is_no_message() {
    for texts in [["5 left", "4 left", "3 left", "2 left", "1 left"], ["147", "862", "935", "284", "619"]] {
        let mut says: Vec<Says> = texts.iter().enumerate().map(|(i, t)| (0.3 + 0.5 * i as f64, 0.8 + 0.5 * i as f64, 560.0, *t)).collect();
        says[4].1 = 99.0;
        let r = on(Garden::new(&says));
        let b = press(&r, 3200);
        assert!(told(&b).is_none(), "{b:?}");
    }
}

/// Only the last word is another one.
#[test]
fn two_messages_that_begin_alike_are_two() {
    let r = on(Garden::new(&[(0.3, 1.2, 560.0, "Couldn't save the note"), (1.2, 99.0, 560.0, "Couldn't save the list")]));
    let b = press(&r, 2200);
    assert!(told(&b).is_some_and(|n| n.contains("the note") && !n.contains("the list")), "{b:?}");
}

/// An ad that changes, for example. Only the first is told.
#[test]
fn a_place_that_goes_on_changing_is_told_once() {
    let words = ["Fresh bread", "Tea", "Warm socks and good cheese", "New shoes"];
    let r = on(Garden::new(&words.iter().enumerate().map(|(i, t)| (0.3 + 0.6 * i as f64, 0.9 + 0.6 * i as f64, 560.0, *t)).collect::<Vec<_>>()));
    let s = all(&r, &press(&r, 3400));
    assert_eq!(words.iter().filter(|w| s.contains(&format!("'{w}'"))).count(), 1, "{s}");
}

// whose it is

#[test]
fn what_drops_in_from_the_top_is_never_told() {
    for y in [70.0, 110.0, 150.0] {
        let r = on(Garden::new(&[(0.4, 1.4, y, "Mom: call me back")]));
        let s = all(&r, &press(&r, 2200));
        assert!(!s.contains("Mom") && !s.contains(SAID) && !s.contains("A PICTURE"), "{y}: {s}");
    }
}

#[test]
fn a_code_is_not_repeated() {
    for text in ["Your code is 481 293", "4812"] {
        let r = on(Garden::new(&[(0.4, 1.4, 560.0, text)]));
        let b = press(&r, 2200);
        assert!(told(&b).is_some_and(|n| n.contains("one with a number")), "{b:?}");
        let s = all(&r, &b);
        assert!(!s.contains("481") && !s.contains("A PICTURE"), "{s}");
    }
}

/// The user opens something of theirs between two calls, and is back before the next one.
#[test]
fn a_page_that_the_user_opened_is_theirs() {
    let r = on(Garden::new(&[]));
    std::thread::sleep(ms(4500));
    let theirs = Garden { alone: true, lines: vec!["Letters", "From Anna", "From the bank", "From the school", "Drafts"], ..Garden::new(&[(0.8, 1.8, 560.0, "Mom is typing")]) };
    r.sim.ui(|u| u.show(theirs));
    std::thread::sleep(ms(2600));
    r.sim.ui(|u| u.show(Garden::new(&[])));
    std::thread::sleep(ms(500));
    for _ in 0..2 {
        if let Ok(a) = r.call(batch(json!([{ "do": "wait", "ms": 50 }]), "text")) {
            assert!(!a.body.to_string().contains("Mom"), "{}", a.body);
        }
    }
}

#[test]
fn a_lock_makes_it_forget() {
    let r = on(Garden::new(&[(0.6, 1.4, 560.0, "Couldn't send")]));
    r.good(json!([{ "do": "tap", "text": "Send" }]));
    std::thread::sleep(ms(1900));
    r.sim.ui(|u| u.lock());
    std::thread::sleep(ms(900));
    r.sim.ui(|u| u.unlock());
    std::thread::sleep(ms(900));
    for _ in 0..3 {
        if let Ok(a) = r.call(batch(json!([{ "do": "wait", "ms": 50 }]), "text")) {
            assert!(!a.body.to_string().contains("Couldn't"), "{}", a.body);
        }
    }
}

#[test]
fn another_client_hears_nothing() {
    let r = on(Garden::new(&[(0.6, 1.4, 560.0, "Couldn't send")]));
    r.good(json!([{ "do": "tap", "text": "Send" }]));
    std::thread::sleep(ms(1900));
    for a in [json!({ "detail": "text" }), json!({ "flashed": true })] {
        if let Ok(a) = r.call_as(&client(2, "other"), screen(a), &|| false) {
            assert!(!a.body.to_string().contains(SAID) && !a.body.to_string().contains("Couldn't"), "{}", a.body);
        }
    }
}

/// Nothing is added to a tap.
#[test]
#[ignore = "a measurement: run it alone"]
fn a_tap_takes_as_long_as_before() {
    let mut v = [Vec::new(), Vec::new()];
    for round in 0..4 {
        for brief in [round % 2 == 0, round % 2 != 0] {
            let r = rig_with(testkit::Config::default(), observer::Config { brief, ..quick() });
            r.sim.ui(|u| u.show(Garden::new(&[])));
            look(&r);
            for _ in 0..25 {
                v[brief as usize].push(r.good(json!([{ "do": "tap", "at": [300, 640] }])).ms);
            }
        }
    }
    let m = v.map(|mut v| {
        v.sort_by(f32::total_cmp);
        (v[v.len() / 2], v[v.len() * 9 / 10])
    });
    println!("ms of a tap without {:?}, with {:?} (median, 90%)", m[0], m[1]);
    assert!(m[1].0 < m[0].0 + 15.0, "{m:?}");
}
