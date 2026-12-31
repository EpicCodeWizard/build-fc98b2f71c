//! What counts as proof that something worked, and that nothing is sent twice or too often on the way there.

mod common;

use std::time::{Duration, Instant};

use common::*;
use pipe::Service;
use proto::*;
use serde_json::{Value, json};
use testkit::{Fault, Page, Place, Popup, Rect, Rgb, Scene};

/// A button, and lines of text that change some time after it was pressed.
#[derive(Default)]
struct Stage {
    button: &'static str,
    /// What shows from the start.
    first: Vec<&'static str>,
    /// Seconds after the last press, and what shows from then on.
    then: Vec<(f64, Vec<&'static str>)>,
    pressed: u32,
    at: f64,
    /// Something is always moving: a box, or everything.
    restless: bool,
    film: bool,
    /// The film goes on beside the button.
    beside: bool,
    /// The button's label is never at rest.
    sways: bool,
    /// Seconds after the last press from which a banner shows, and until when. It says who writes, and what.
    banner: Option<(f64, f64, [&'static str; 2])>,
    /// It is up before anything was pressed.
    early: bool,
    /// After the press the page is as white as the banner, whose text has no icon beside it.
    whiter: bool,
    /// The banner has the colour of the page.
    flat: bool,
    /// The title of the page after a press, in the middle of a bar with a round button on each side.
    title: Option<[&'static str; 2]>,
    typed: String,
}

impl Stage {
    fn new(button: &'static str, first: &[&'static str], then: &[(f64, &[&'static str])]) -> Stage {
        Stage { button, first: first.to_vec(), then: then.iter().map(|(t, l)| (*t, l.to_vec())).collect(), ..Stage::default() }
    }
}

const INK: Rgb = Rgb(0, 0, 0);
const WHITE: Rgb = Rgb(255, 255, 255);
const PAGE: Rgb = Rgb(242, 242, 247);

impl Page for Stage {
    fn draw(&self, s: &mut Scene, (w, h): (f32, f32), now: f64) {
        let since = now - self.at;
        let lines = self.then.iter().rev().find(|(t, _)| self.pressed > 0 && since >= *t).map_or(&self.first, |t| &t.1);
        for (i, l) in lines.iter().enumerate().filter(|_| self.title.is_none()) {
            s.text(24.0, 170.0 + 26.0 * i as f32, 20.0, INK, false, l);
        }
        if self.restless {
            let x = (now * 200.0 % (w as f64 - 160.0)) as f32;
            s.fill(Rect::new(x, h * 0.55, 150.0, 90.0), 0.0, Rgb(200, 30, 30));
        }
        if self.film {
            for i in 0..if self.beside { 18 } else { 15 } {
                let v = ((now * 900.0) as u32 + i * 61) % 256;
                s.fill(Rect::new(0.0, 140.0 + i as f32 * 36.0, w, 36.0), 0.0, Rgb(v as u8, v as u8, v as u8));
            }
        }
        if let Some(t) = self.title {
            for x in [16.0, w - 60.0] {
                s.fill(Rect::new(x, 56.0, 44.0, 44.0), 22.0, WHITE);
            }
            s.centred(w / 2.0, 84.0, 17.0, INK, true, t[(self.pressed > 0 && since > 0.3) as usize]);
            s.fill(Rect::new(16.0, 112.0, w - 32.0, 200.0), 12.0, WHITE);
            lines.iter().enumerate().for_each(|(i, l)| s.text(30.0, 140.0 + 26.0 * i as f32, 17.0, INK, false, l));
        }
        if let Some((_, _, [who, what])) = self.banner.filter(|b| self.early && self.pressed == 0 || self.pressed > 0 && since >= b.0 && since < b.1) {
            let r = Rect::new(8.0, 54.0, w - 16.0, 72.0);
            s.cover(r);
            if self.whiter && self.pressed > 0 {
                s.fill(Rect::new(0.0, 0.0, w, 160.0), 0.0, WHITE);
            }
            s.fill(r, 20.0, if self.flat { PAGE } else { WHITE });
            let x = if self.whiter { 24.0 } else { 72.0 };
            if !self.whiter {
                s.fill(Rect::new(20.0, 70.0, 40.0, 40.0), 9.0, Rgb(30, 180, 80));
            }
            s.text(x, 86.0, 15.0, INK, true, who);
            s.text(x, 107.0, 15.0, INK, false, what);
        }
        let r = Rect::new(40.0, h * 0.75, w - 80.0, 50.0);
        s.fill(r, 10.0, WHITE);
        let sways = if self.sways { (now * 5.0).sin() as f32 * 30.0 } else { 0.0 };
        s.centred(w / 2.0 + sways, h * 0.75 + 32.0, 20.0, INK, false, self.button);
        s.hit(r, 1);
    }
    fn tap(&mut self, hit: Option<u32>, _: (f32, f32), now: f64) {
        if hit == Some(1) {
            (self.pressed, self.at) = (self.pressed + 1, now);
        }
    }
    fn typed(&mut self, c: char, _: f64) {
        self.typed.push(c);
    }
    fn busy(&self, now: f64) -> bool {
        let last = self.then.last().map_or(0.0, |t| t.0).max(self.banner.map_or(0.0, |b| b.1)).max(0.4);
        self.restless || self.film || self.sways || self.pressed > 0 && now - self.at < last + 0.1
    }
}

/// The page in front, at rest.
fn on(p: impl Page) -> Rig {
    let r = rig();
    show(&r, p);
    r
}

/// The same for one that never rests.
fn on_moving(p: impl Page) -> Rig {
    let r = rig();
    r.sim.ui(|u| u.show(p));
    std::thread::sleep(Duration::from_millis(500));
    r
}

fn show(r: &Rig, p: impl Page) {
    r.sim.ui(|u| u.show(p));
    r.good(json!([{ "do": "wait_for", "stable": true }]));
}

fn pressed(r: &Rig) -> u32 {
    r.sim.ui(|u| u.page::<Stage>().pressed)
}

fn failed(r: &Rig, actions: Value) -> (Failed, BatchResult, pipe::Answer) {
    let (b, a) = r.batch_observe(actions.clone(), "none");
    (b.failed.clone().unwrap_or_else(|| panic!("it worked: {actions}")), b, a)
}

#[test]
fn an_expected_text_proves_the_tap() {
    let r = on(Stage::new("Send", &["Draft"], &[(0.6, &["Not delivered"])]));
    let b = r.good(json!([{ "do": "tap", "text": "Send", "expect": { "text": "Delivered" } }]));
    let c = &b.checks[0];
    // the agent has to see what it says around the word
    assert!(c.ok == Some(true) && c.line.as_deref() == Some("Not delivered") && c.at.is_some(), "{b:?}");
    assert!((300..5000).contains(&c.after_ms.unwrap()) && b.notes.iter().any(|n| n.contains("Not delivered")), "{b:?}");
    assert_eq!(pressed(&r), 1);
}

#[test]
fn what_is_there_already_proves_nothing_and_nothing_is_sent() {
    let r = on(Stage::new("Send", &["Hello", "Delivered"], &[(0.2, &["Hello", "Hello", "Delivered"])]));
    for c in [json!({ "text": "Delivered" }), json!({ "gone": "Error" }), json!({ "text": "Hello", "gone": "Error" })] {
        let (f, ..) = failed(&r, json!([{ "do": "tap", "text": "Send", "expect": c }]));
        assert!(f.error.code == Code::AlreadyThere && !f.sent && f.error.detail.contains("Nothing was sent"), "{f:?}");
    }
    assert_eq!(pressed(&r), 0);
    // a text elsewhere doesn't count in a region
    let v = r.screen(json!({ "force": true })).unwrap().0;
    let low = [0.0, v.height as f32 * 0.5, v.width as f32, v.height as f32 * 0.2];
    let (f, ..) = failed(&r, json!([{ "do": "tap", "text": "Send", "expect": { "text": "Delivered", "region": low }, "timeout_ms": 1500 }]));
    assert!(f.error.code == Code::NotConfirmed && f.sent, "{f:?}");
    assert_eq!(pressed(&r), 1);
}

#[test]
fn an_action_that_is_not_confirmed_is_never_sent_again() {
    // it does come, but too late
    let r = on(Stage::new("Send", &["Draft"], &[(0.3, &["Sending"]), (6.0, &["Delivered"])]));
    let (f, b, a) = failed(&r, json!([{ "do": "tap", "text": "Send", "expect": { "text": "Delivered" }, "timeout_ms": 1500 }, { "do": "tap", "text": "Send" }]));
    assert!(f.index == 0 && f.sent && f.outcome() == Outcome::NotConfirmed, "{f:?}");
    assert!(!f.error.retryable && f.error.detail.contains("'Send'") && f.error.detail.contains("may have worked"), "{f:?}");
    assert_eq!((pressed(&r), b.completed, a.images.len()), (1, 0, 1), "and the agent sees it, whatever it asked for");
    r.good(json!([{ "do": "wait_for", "text": "Delivered" }]));
    assert_eq!(pressed(&r), 1);
}

#[test]
fn like_words_are_no_proof_but_are_named() {
    let r = on(Stage::new("Go", &["Name"], &[(0.2, &["Save"])]));
    let (f, ..) = failed(&r, json!([{ "do": "tap", "text": "Go", "expect": { "text": "Saved" }, "timeout_ms": 1200 }]));
    assert!(f.error.code == Code::NotConfirmed && f.error.closest.iter().any(|c| c == "Save"), "{f:?}");
}

#[test]
fn any_change_and_no_change() {
    let r = on(Stage::new("Go", &["One"], &[(0.5, &["One", "Two"])]));
    r.good(json!([{ "do": "tap", "text": "Go", "expect": { "change": true } }]));
    // its own light is none
    let r = on(Stage::new("Go", &["One"], &[]));
    let (f, ..) = failed(&r, json!([{ "do": "tap", "text": "Go", "expect": { "change": true }, "timeout_ms": 1000 }]));
    assert!(f.error.code == Code::NotConfirmed && f.error.detail.contains("Nothing on the screen changed"), "{f:?}");
}

#[test]
fn proof_of_something_that_leaves() {
    let r = on(Stage::new("Close", &["Unsaved draft"], &[(0.4, &["Inbox"])]));
    r.good(json!([{ "do": "tap", "text": "Close", "expect": { "gone": "Unsaved draft" } }]));
    // and it is there again a moment later: a picture between two pages
    let r = on(Stage::new("Close", &["Unsaved draft"], &[(0.4, &[]), (0.55, &["Unsaved draft"])]));
    let (f, ..) = failed(&r, json!([{ "do": "tap", "text": "Close", "expect": { "gone": "Unsaved draft" }, "timeout_ms": 1500 }]));
    assert_eq!(f.error.code, Code::NotConfirmed);
}

#[test]
fn proof_in_text_over_several_lines() {
    let r = on(Stage::new("Pay", &["Total 5"], &[(0.3, &["Your payment was", "received. Thank you", "very much"])]));
    r.good(json!([{ "do": "tap", "text": "Pay", "expect": { "text": "payment was received" } }]));
}

/// Without a look before: it may be open already.
#[test]
fn an_app_is_proven_by_what_it_shows() {
    let r = rig();
    for _ in 0..2 {
        let b = r.good(json!([{ "do": "open_app", "name": "Settings", "expect": { "text": "Airplane Mode" } }]));
        assert!(!b.notes.iter().any(|n| n.contains("not proven")), "{b:?}");
    }
    let (f, ..) = failed(&r, json!([{ "do": "open_app", "name": "Notes", "expect": { "text": "Airplane Mode" }, "timeout_ms": 1000 }]));
    assert!(f.error.code == Code::NotConfirmed && f.sent, "{f:?}");
}

#[test]
fn a_lost_link_is_no_reason_to_send_again() {
    let r = on(Stage::new("Send", &["Draft"], &[]));
    r.sim.fault_after(2, Fault::BluetoothLost);
    let (f, ..) = failed(&r, json!([{ "do": "tap", "text": "Send", "expect": { "text": "Delivered" }, "timeout_ms": 800 }]));
    assert!(!f.sent || !f.error.retryable, "{f:?}");
    assert!(pressed(&r) <= 1);
}

// what a notification says is not what the page says

const SAYS: [&str; 2] = ["Messages", "Parcel: Delivered"];

fn send(r: &Rig, ms: u32) -> BatchResult {
    r.batch(json!([{ "do": "tap", "text": "Send", "expect": { "text": "Delivered" }, "timeout_ms": ms }])).0
}

fn is_unproven(b: &BatchResult) {
    let f = b.failed.as_ref().unwrap_or_else(|| panic!("it passed for proof: {b:?}"));
    let d = &f.error.detail;
    assert!(f.error.code == Code::NotConfirmed && f.sent && d.contains("may be a notification") && d.contains("Parcel: Delivered") && d.contains(" at ["), "{f:?}");
}

#[test]
fn a_banner_is_no_proof() {
    // it stays, it goes, it has no edges, and it comes together with another page
    let stage = |b, flat, then: &[(f64, &[&'static str])]| Stage { banner: Some(b), flat, ..Stage::new("Send", &["Draft"], then) };
    for p in [
        stage((0.3, 99.0, SAYS), false, &[]),
        stage((0.3, 1.5, SAYS), false, &[]),
        stage((0.3, 99.0, SAYS), true, &[]),
        stage((0.3, 99.0, SAYS), false, &[(0.3, &["Another page", "with other lines", "and more of them", "down to here"])]),
        stage((0.3, 99.0, SAYS), true, &[(0.3, &["Another page", "with other lines", "and more of them", "down to here"])]),
    ] {
        let r = on(p);
        is_unproven(&send(&r, 3000));
        assert_eq!(pressed(&r), 1);
    }
    // nor where the phone tells nothing of its notifications
    let r = on(stage((0.3, 99.0, SAYS), true, &[(0.3, &["Another page", "with other lines", "and more of them", "down to here"])]));
    r.sim.share_notifications(false);
    is_unproven(&send(&r, 3000));
}

/// It was there before the first step, so it isn't what the step did, and it is no reason to refuse the step either.
#[test]
fn a_banner_from_before_the_step_is_no_proof() {
    for flat in [false, true] {
        let up = |then: &[(f64, &[&'static str])]| Stage { banner: Some((0.0, 99.0, SAYS)), early: true, flat, ..Stage::new("Send", &["Draft"], then) };
        let r = on(up(&[]));
        r.sim.notify(message(7, "Parcel"));
        is_unproven(&send(&r, 2500));
        assert_eq!(pressed(&r), 1);
        // the page says it too, later
        let r = on(up(&[(0.8, &["Draft", "Delivered"])]));
        let b = send(&r, 6000);
        assert!(b.ok && pressed(&r) == 1, "{b:?}");
    }
}

#[test]
fn the_page_counts_under_a_banner() {
    for (from, until) in [(0.3, 99.0), (0.0, 1.0)] {
        let r = on(Stage { banner: Some((from, until, SAYS)), ..Stage::new("Send", &["Draft"], &[(1.2, &["Draft", "Delivered"])]) });
        let b = send(&r, 6000);
        assert!(b.ok && b.checks[0].line.as_deref() == Some("Delivered") && b.checks[0].at.unwrap()[1] > 100.0, "{b:?}");
    }
}

/// iOS has a style of banners that stay until they are swiped away. Then the phone's word says only that it is an old one.
#[test]
fn a_banner_that_stays_is_no_proof() {
    for whiter in [false, true] {
        let up = |then: &[(f64, &[&'static str])]| Stage { banner: Some((0.0, 99.0, SAYS)), early: true, whiter, ..Stage::new("Send", &["Draft"], then) };
        let another: [(f64, &[&'static str]); 1] = [(0.2, &["Another page", "with other lines", "and more of them", "down to here"])];
        for then in [&[][..], &another] {
            let r = on(up(then));
            r.sim.notify_before(message(7, "Parcel"), Duration::from_secs(90));
            is_unproven(&send(&r, 2500));
            assert_eq!(pressed(&r), 1, "{whiter}");
        }
        let r = on(up(&[(0.8, &["Draft", "Delivered"])]));
        r.sim.notify_before(message(7, "Parcel"), Duration::from_secs(90));
        let b = send(&r, 6000);
        assert!(b.ok, "{whiter} {b:?}");
    }
}

/// The phone tells of its notifications, and then not even the look of it is needed.
#[test]
fn what_the_phone_calls_a_notification_is_one() {
    let title = || Stage { title: Some(["New message", "Delivered"]), ..Stage::new("Send", &["Draft"], &[]) };
    // the title of a page is no banner, whether the phone says that none came or says nothing. One from long ago is over
    for (shares, old) in [(true, false), (false, false), (true, true)] {
        let r = on(title());
        r.sim.share_notifications(shares);
        if old {
            r.sim.notify_before(message(7, "Parcel"), Duration::from_secs(60));
        }
        let b = send(&r, 3000);
        assert!(b.ok, "{shares} {old} {b:?}");
    }
    // it told before and doesn't any more, or the link was down: one may have come
    for lost in [false, true] {
        let r = on(title());
        let (sim, pc) = (r.sim.clone(), r.pc.clone());
        let j = std::thread::spawn(move || {
            assert!(eventually(|| sim.ui(|u| u.page::<Stage>().pressed) > 0));
            if lost { pc.connections.fetch_add(1, std::sync::atomic::Ordering::Relaxed); } else { sim.share_notifications(false) }
        });
        let b = send(&r, 1500);
        j.join().unwrap();
        assert!(b.failed.is_some_and(|f| f.error.code == Code::NotConfirmed && f.error.detail.contains("may be a notification")), "{lost}");
    }
    // the banner of one that came just before the first step can still be up
    let r = on(title());
    r.sim.notify_before(message(7, "Parcel"), Duration::from_secs(4));
    let b = send(&r, 1500);
    assert!(b.failed.is_some_and(|f| f.error.code == Code::NotConfirmed && f.error.detail.contains("may be a notification")));
    let r = on(title());
    let sim = r.sim.clone();
    let j = std::thread::spawn(move || {
        assert!(eventually(|| sim.ui(|u| u.page::<Stage>().pressed) > 0));
        sim.notify(message(7, "Parcel"));
    });
    let b = send(&r, 1500);
    j.join().unwrap();
    assert!(b.failed.is_some_and(|f| f.error.code == Code::NotConfirmed && f.error.detail.contains("may be a notification")));
}

/// The first rows of a page under its bar look much like a banner.
#[test]
fn the_top_of_a_page_is_the_page() {
    let r = on(Stage { title: Some(["Mail", "Sent"]), ..Stage::new("Send", &["Draft"], &[(0.3, &["Delivered", "Today"])]) });
    let b = send(&r, 3000);
    assert!(b.ok, "{b:?}");
    // also without the phone's word: they stand lower than a banner's lines
    let r = on(Stage { title: Some(["Mail", "Sent"]), ..Stage::new("Send", &["Draft"], &[(0.3, &["Delivered", "Today"])]) });
    r.sim.share_notifications(false);
    let b = send(&r, 3000);
    assert!(b.ok, "{b:?}");
}

#[test]
fn waits_and_checks_know_banners_too() {
    let r = on(Stage { banner: Some((0.2, 99.0, SAYS)), ..Stage::new("Send", &["Draft"], &[]) });
    let (f, ..) = failed(&r, json!([{ "do": "tap", "text": "Send" }, { "do": "wait_for", "any": ["Delivered"], "timeout_ms": 1500 }]));
    assert!(f.error.code == Code::WaitTimeout && f.error.detail.contains("may be a notification"), "{f:?}");
    let b = r.good(json!([{ "do": "assert", "text": "Delivered", "soft": true }]));
    assert!(b.checks[0].ok.is_none() && b.checks[0].line.as_deref() == Some("Parcel: Delivered"), "{b:?}");
    let (f, ..) = failed(&r, json!([{ "do": "assert", "text": "Delivered" }]));
    assert!(f.error.code == Code::NotConfirmed && !f.sent, "{f:?}");
    // what would stop a batch stops it, whoever says it
    let (f, ..) = failed(&r, json!([{ "do": "wait_for", "any": ["Paid"], "stop_on": ["Delivered"], "timeout_ms": 1500 }]));
    assert_eq!(f.error.code, Code::StoppedOn);
}

// what moves by itself

#[test]
fn a_spinner_is_no_answer_to_a_press() {
    let idle = || Stage { restless: true, ..Stage::new("Go", &["One"], &[]) };
    let r = on_moving(idle());
    let (f, ..) = failed(&r, json!([{ "do": "tap", "text": "Go", "until": { "text": "Done" }, "max": 9 }]));
    assert!(f.error.code == Code::NotConfirmed && f.error.detail.contains("changed nothing"), "{f:?}");
    assert_eq!(pressed(&r), 1);
    let r = on_moving(idle());
    let (f, ..) = failed(&r, json!([{ "do": "tap", "text": "Go", "expect": { "change": true }, "timeout_ms": 2500 }]));
    assert_eq!((f.error.code, pressed(&r)), (Code::NotConfirmed, 1));
    // beside it a real answer is still seen
    let r = on_moving(Stage { restless: true, ..Stage::new("Go", &["One"], &[(0.5, &["One", "Finished"])]) });
    r.good(json!([{ "do": "tap", "text": "Go", "until": { "text": "Finished" }, "max": 9 }]));
    assert_eq!(pressed(&r), 1);
}

#[test]
fn where_everything_moves_one_press_is_all() {
    let film = |then: &[(f64, &[&'static str])]| Stage { film: true, ..Stage::new("Go", &["One"], then) };
    let r = on_moving(film(&[]));
    let (f, ..) = failed(&r, json!([{ "do": "tap", "text": "Go", "until": { "text": "Done" }, "max": 9 }]));
    assert!(f.error.code == Code::NotConfirmed && f.error.detail.contains("moves everywhere") && f.error.detail.contains("region"), "{f:?}");
    assert_eq!(pressed(&r), 1);
    let r = on_moving(film(&[(0.3, &["Done"])]));
    r.good(json!([{ "do": "tap", "text": "Go", "until": { "text": "Done" }, "max": 9 }]));
    assert_eq!(pressed(&r), 1);
}

/// The film ends above its label and goes on left and right of it: the button stands still all the same.
#[test]
fn a_button_with_a_film_around_it_is_pressed() {
    let r = on_moving(Stage { film: true, beside: true, ..Stage::new("Go", &["One"], &[]) });
    let (b, _) = r.batch(json!([{ "do": "tap", "text": "Go" }]));
    assert!(b.ok && pressed(&r) == 1, "{b:?}");
}

/// It is there and never rests. That is said after the time for finding it, not after the time for the whole call.
#[test]
fn a_button_that_never_stands_still_is_not_waited_for_without_end() {
    let r = on_moving(Stage { sways: true, ..Stage::new("Go", &["One"], &[]) });
    let t = Instant::now();
    let (f, ..) = failed(&r, json!([{ "do": "tap", "text": "Go", "timeout_ms": 2000 }]));
    assert!(f.error.code == Code::WaitTimeout && f.error.detail.contains("did not stand still") && !f.sent, "{f:?}");
    assert!(t.elapsed() < Duration::from_secs(30) && pressed(&r) == 0, "{:?}", t.elapsed());
}

// until

/// A number that goes up some time after each press.
#[derive(Default)]
struct Stepper {
    value: u32,
    presses: u32,
    late: f64,
    due: Vec<f64>,
    most: u32,
    /// After the first press, for a second and a half.
    banner: bool,
    at: f64,
    /// The number is drawn so that no reader sees it.
    blind: bool,
}

impl Page for Stepper {
    fn draw(&self, s: &mut Scene, (w, _): (f32, f32), now: f64) {
        s.text(24.0, 180.0, 20.0, INK, false, "Guests");
        if self.banner && self.presses == 1 && now - self.at < 1.5 {
            s.fill(Rect::new(8.0, 54.0, w - 16.0, 72.0), 20.0, WHITE);
            s.text(72.0, 86.0, 15.0, INK, true, "Table booked");
            s.text(72.0, 107.0, 15.0, INK, false, "for 4 people");
        }
        let shown = if self.blind { String::new() } else { format!("{} people", self.value) };
        s.centred(w / 2.0, 300.0, 40.0, INK, true, &shown);
        if self.blind {
            s.fill(Rect::new(w / 2.0 - 20.0, 270.0, 10.0 + 6.0 * self.value as f32, 40.0), 0.0, INK);
        }
        let r = Rect::new(40.0, 420.0, w - 80.0, 50.0);
        s.fill(r, 10.0, WHITE);
        s.centred(w / 2.0, 452.0, 20.0, INK, false, "Add one");
        s.hit(r, 1);
    }
    fn tap(&mut self, hit: Option<u32>, _: (f32, f32), now: f64) {
        if hit == Some(1) {
            (self.presses, self.at) = (self.presses + 1, now);
            self.due.push(now + self.late);
        }
    }
    fn advance(&mut self, now: f64) {
        let n = self.due.len();
        self.due.retain(|d| *d > now);
        self.value = (self.value + (n - self.due.len()) as u32).min(self.most);
    }
    fn busy(&self, now: f64) -> bool {
        !self.due.is_empty() || self.banner && self.presses > 0 && now - self.at < 1.6
    }
}

fn stepper(late: f64, most: u32) -> Stepper {
    Stepper { late, most, value: 1, ..Stepper::default() }
}

fn count(r: &Rig) -> (u32, u32) {
    r.sim.ui(|u| {
        let s = u.page::<Stepper>();
        (s.presses, s.value)
    })
}

/// The banner says the number that is wanted while the page isn't there yet.
#[test]
fn a_banner_stops_no_stepper_at_the_wrong_number() {
    let r = on(Stepper { banner: true, ..stepper(0.0, 99) });
    r.good(json!([{ "do": "tap", "text": "Add one", "until": { "text": "4 people" }, "max": 9 }]));
    assert_eq!(count(&r), (3, 4));
}

/// Never one too many, however late each press shows.
#[test]
fn a_stepper_stops_at_its_goal() {
    for late in [0.0, 0.3, 1.0] {
        let r = on(stepper(late, 99));
        let b = r.good(json!([{ "do": "tap", "text": "Add one", "until": { "text": "4 people" }, "max": 9 }]));
        assert_eq!(count(&r), (3, 4), "{late}: {b:?}");
        // it is there: nothing more
        let b = r.good(json!([{ "do": "tap", "text": "Add one", "until": { "text": "4 people" }, "max": 9 }]));
        assert_eq!(count(&r), (3, 4));
        assert!(b.notes.iter().any(|n| n.contains("not needed")), "{b:?}");
    }
}

#[test]
fn a_goal_out_of_reach_ends_the_presses() {
    let r = on(stepper(0.0, 99));
    let (f, _, a) = failed(&r, json!([{ "do": "tap", "text": "Add one", "until": { "text": "9 people" }, "max": 2 }]));
    assert!(f.error.code == Code::NotConfirmed && f.sent && f.error.detail.contains("2 times") && a.images.len() == 1, "{f:?}");
    assert_eq!(count(&r).0, 2);
    // its end is at 3: the press that changes nothing is the last
    let r = on(stepper(0.0, 3));
    let (f, ..) = failed(&r, json!([{ "do": "tap", "text": "Add one", "until": { "text": "9 people" }, "max": 20 }]));
    assert!(f.error.code == Code::NotConfirmed && f.error.detail.contains("changed nothing"), "{f:?}");
    assert_eq!(count(&r), (3, 3));
}

#[test]
fn a_goal_that_cannot_be_read_presses_nothing() {
    let r = on(Stepper { blind: true, ..stepper(0.0, 99) });
    let v = r.screen(json!({ "force": true })).unwrap().0;
    let k = v.width as f32 / r.sim.ui(|u| u.size().0);
    let area = [100.0 * k, 260.0 * k, 228.0 * k, 60.0 * k];
    let (f, ..) = failed(&r, json!([{ "do": "tap", "text": "Add one", "until": { "text": "4", "region": area }, "max": 9 }]));
    assert!(!f.sent && f.error.detail.contains("Nothing can be read"), "{f:?}");
    assert_eq!(count(&r).0, 0);
}

// steps that may be left out

#[test]
fn an_optional_step_is_left_out_only_when_nothing_was_sent() {
    let r = on(Stage::new("Send", &["Draft"], &[(0.2, &["Sent"])]));
    let b = r.good(json!([{ "do": "tap", "text": "Not Now", "optional": true, "timeout_ms": 300 }, { "do": "tap", "text": "Send", "expect": { "text": "Sent" } }]));
    assert_eq!((b.skipped, b.completed, pressed(&r)), (vec![0], 2, 1));
    let r = on(Stage::new("Send", &["Draft"], &[]));
    let (f, ..) = failed(&r, json!([{ "do": "tap", "text": "Send", "optional": true, "expect": { "text": "Sent" }, "timeout_ms": 500 }]));
    assert!(f.sent && f.error.code == Code::NotConfirmed, "{f:?}");
}

// wait_for

#[test]
fn the_first_of_several_texts_ends_the_wait() {
    let r = on(Stage::new("Pay", &["Total 5"], &[(0.8, &["Thank you, Ann"])]));
    let t = Instant::now();
    let b = r.good(json!([{ "do": "tap", "text": "Pay" }, { "do": "wait_for", "any": ["Paid", "Thank you"], "stop_on": ["Declined"], "timeout_ms": 30_000 }]));
    assert!(t.elapsed() < Duration::from_secs(20) && b.notes.iter().any(|n| n.contains("Number 2") && n.contains("Thank you")), "{b:?}");
    assert_eq!(b.checks[0].line.as_deref(), Some("Thank you, Ann"));
}

#[test]
fn a_bad_outcome_stops_the_batch() {
    let steps = |good: &str| json!([{ "do": "tap", "text": "Pay" }, { "do": "wait_for", "any": [good], "stop_on": ["Declined"], "timeout_ms": 30_000 }, { "do": "tap", "text": "Pay" }]);
    let r = on(Stage::new("Pay", &["Total 5"], &[(0.5, &["Card declined"])]));
    let (f, _, a) = failed(&r, steps("Paid"));
    assert!((f.index, f.error.code, f.error.retryable) == (1, Code::StoppedOn, false) && f.error.detail.contains("Card declined"), "{f:?}");
    assert_eq!((pressed(&r), a.images.len()), (1, 1));
    // both at once: not for us to say which counts
    let r = on(Stage::new("Pay", &["Total 5"], &[(0.5, &["Paid by card", "Card declined"])]));
    let (f, ..) = failed(&r, steps("Paid"));
    assert!(f.error.code == Code::StoppedOn && f.error.detail.contains("Paid by card") && f.error.detail.contains("can't be told"), "{f:?}");
    assert_eq!(pressed(&r), 1);
}

#[test]
fn old_words_end_no_wait_for_new_ones() {
    // the page after the tap has them too, and before it something else
    let r = on(Stage::new("Next", &["Page 1", "Declined"], &[(1.0, &["Page 2", "Paid"])]));
    r.good(json!([{ "do": "tap", "text": "Next" }, { "do": "wait_for", "any": ["Paid"], "stop_on": ["Declined"] }]));
}

#[test]
fn a_still_region_on_a_page_that_never_rests() {
    let r = on(Stage::new("Go", &["Text"], &[]));
    r.sim.ui(|u| u.page::<Stage>().restless = true);
    let v = r.screen(json!({ "force": true })).unwrap().0;
    let top = [0.0, 0.0, v.width as f32, v.height as f32 * 0.4];
    r.good(json!([{ "do": "wait_for", "stable": true, "region": top, "timeout_ms": 5000 }]));
    let (f, ..) = failed(&r, json!([{ "do": "wait_for", "stable": true, "timeout_ms": 1000 }]));
    assert!(f.error.code == Code::WaitTimeout && f.error.detail.contains("still moving"), "{f:?}");
    // words are found while it moves
    r.good(json!([{ "do": "wait_for", "text": "Text" }]));
}

#[test]
fn a_soft_check_goes_on_and_reports() {
    let r = on(Stage::new("Go", &["Total 5", "Not saved"], &[]));
    let b = r.good(json!([
        { "do": "assert", "text": "Total 5", "soft": true },
        { "do": "assert", "text": "Total 6", "soft": true },
        { "do": "assert", "any": ["Nope", "Saved"], "soft": true },
        { "do": "assert", "gone": "Error", "soft": true }
    ]));
    let got: Vec<_> = b.checks.iter().map(|c| (c.index, c.ok, c.after_ms)).collect();
    assert_eq!(got, [(0, Some(true), None), (1, Some(false), None), (2, Some(true), None), (3, Some(true), None)]);
    assert!(b.checks[1].line.as_deref() == Some("Total 5") && b.checks[2].line.as_deref() == Some("Not saved"), "{b:?}");
    // one that isn't soft still stops, and `any` and `region` work there too
    let (f, ..) = failed(&r, json!([{ "do": "assert", "any": ["Nope", "Neither"] }]));
    assert_eq!(f.error.code, Code::AssertFailed);
    let (f, ..) = failed(&r, json!([{ "do": "assert", "text": "Total 5", "region": [0, 0, 50, 20] }]));
    assert_eq!(f.error.code, Code::AssertFailed);
}

#[test]
fn a_screen_that_cannot_be_seen_is_neither_yes_nor_no() {
    let r = rig();
    // black from the very first look on, nobody could tell it from a display that is off
    r.good(json!([{ "do": "home" }]));
    // by the agent: one that opened by itself would count as the user's
    let _ = r.batch(json!([{ "do": "open_app", "name": "Bank" }]));
    assert!(r.sim.ui(|u| u.place == Place::App("Bank".into())));
    for a in [json!({ "text": "Balance" }), json!({ "gone": "Balance" })] {
        let mut a = a;
        (a["do"], a["soft"]) = (json!("assert"), json!(true));
        let (b, _) = r.batch(json!([a]));
        assert_eq!(b.checks.first().map(|c| c.ok), Some(None), "{b:?}");
    }
    // and one that is in the way stops there
    let (f, ..) = failed(&r, json!([{ "do": "assert", "gone": "Balance" }]));
    assert_eq!(f.error.code, Code::ProtectedScreen);
}

fn message(id: u32, app: &str) -> Notification {
    Notification { id, app_id: format!("com.example.{app}"), app: app.into(), title: "Ann".into(), subtitle: String::new(), message: "the key is under the pot".into(), date: String::new(), category: "social".into(), pre_existing: false, positive: None, negative: None }
}

#[test]
fn a_notification_ends_a_wait_without_being_told() {
    let r = on(Stage::new("Go", &["Text"], &[]));
    // one that is there already is not the one
    r.sim.notify(message(1, "Chat"));
    let sim = r.sim.clone();
    let j = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(700));
        sim.notify(message(2, "Other"));
        sim.notify(message(3, "Chat"));
    });
    let b = r.good(json!([{ "do": "tap", "text": "Go" }, { "do": "wait_for", "notification": "chat", "timeout_ms": 20_000 }]));
    j.join().unwrap();
    // one that comes during the step before counts too, and is not counted twice
    let sim = r.sim.clone();
    let j = std::thread::spawn(move || {
        assert!(eventually(|| sim.ui(|u| u.page::<Stage>().pressed) == 2));
        sim.notify(message(4, "Chat"));
        // read on the phone at once
        sim.take(4);
    });
    let two = json!([{ "do": "tap", "text": "Go" }, { "do": "wait", "ms": 900 }, { "do": "wait_for", "notification": "Chat" }, { "do": "wait_for", "notification": "Chat", "timeout_ms": 400 }]);
    let (f, ..) = failed(&r, two);
    assert_eq!((f.index, f.error.code), (3, Code::WaitTimeout), "{f:?}");
    j.join().unwrap();
    let said = format!("{b:?}");
    assert!(said.contains("notification of chat") && !said.contains("Ann") && !said.contains("pot"), "{said}");
    let (f, ..) = failed(&r, json!([{ "do": "wait_for", "notification": "Chat", "timeout_ms": 400 }]));
    assert!(f.error.code == Code::WaitTimeout && f.error.detail.contains("Chat"), "{f:?}");
    // two apps, and the one that is asked for last came first
    let sim = r.sim.clone();
    let j = std::thread::spawn(move || {
        assert!(eventually(|| sim.ui(|u| u.page::<Stage>().pressed) == 3));
        sim.notify(message(5, "Mail"));
        sim.notify(message(6, "Chat"));
    });
    r.good(json!([{ "do": "tap", "text": "Go" }, { "do": "wait_for", "notification": "Chat" }, { "do": "wait_for", "notification": "Mail" }]));
    j.join().unwrap();
    // without sharing it is said before the first step is done
    r.sim.share_notifications(false);
    let e = r.call(batch(json!([{ "do": "tap", "text": "Go" }, { "do": "wait_for", "notification": "Chat" }]), "none")).map(drop).unwrap_err();
    assert_eq!((e.code, pressed(&r)), (Code::NotificationsOff, 3));
}

/// Whoever unlocks the phone may want it: nothing keeps it on, nothing of it is shown, and nothing planned before goes out.
#[test]
fn the_user_unlocks_and_the_batch_ends_there() {
    let ms = Duration::from_millis;
    let r = rig_with(testkit::Config::default(), observer::Config { nudge: ms(100), ..quick() });
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    // locked at first, or open already: it ends the same way
    for locked in [true, false] {
        for rest in [json!([]), json!([{ "do": "tap", "at": [295, 640] }])] {
            if locked {
                r.sim.ui(|u| u.lock());
            }
            let sim = r.sim.clone();
            let user = std::thread::spawn(move || {
                // the batch has begun, and the phone is handed back
                std::thread::sleep(ms(700));
                let n = sim.inputs();
                std::thread::sleep(ms(1000));
                let during = sim.inputs();
                sim.ui(|u| {
                    if u.locked() {
                        u.unlock();
                    }
                });
                (n, during)
            });
            let steps: Vec<Value> = [json!({ "do": "wait_for", "unlocked": true, "timeout_ms": 20_000 })].into_iter().chain(rest.as_array().unwrap().clone()).collect();
            let (b, a) = r.batch_observe(json!(steps), "image");
            let f = b.failed.clone().expect("it went on");
            assert!((f.index, f.sent, f.error.code) == (0, false, Code::Interrupted) && f.error.detail.starts_with("unlocked") && !f.error.retryable, "{f:?}");
            assert!(a.images.is_empty() && b.view.is_none() && b.resume.is_none(), "{b:?}");
            let (before, during) = user.join().unwrap();
            std::thread::sleep(ms(1000));
            assert_eq!((during, r.sim.inputs()), (before, before), "locked {locked}: something was sent, or kept it awake");
        }
    }
    // a look and a new batch go on
    r.screen(json!({ "force": true })).unwrap();
    r.good(json!([{ "do": "wait", "ms": 10 }]));
}

/// The user locks it in the very moment in which the wait begins: that is what it waits out, and no reason to end.
#[test]
fn a_lock_as_the_wait_begins_does_not_end_it() {
    let ms = Duration::from_millis;
    let r = rig_with(testkit::Config::default(), quick());
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    for i in 0..40 {
        let sim = r.sim.clone();
        let user = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_micros(i * 500));
            sim.ui(|u| u.lock());
            std::thread::sleep(ms(400));
            sim.ui(|u| u.unlock());
        });
        let (b, a) = r.batch_observe(json!([{ "do": "wait_for", "unlocked": true, "timeout_ms": 20_000 }]), "image");
        user.join().unwrap();
        let f = b.failed.clone().expect("it went on");
        // one that is over before the lock finds it unlocked, and that is right as well
        assert!(f.error.code == Code::Interrupted && f.error.detail.starts_with("unlocked") && a.images.is_empty(), "round {i}: {f:?}");
        // open again for the next round
        r.good(json!([{ "do": "wait", "ms": 10 }]));
    }
}

/// Nobody can tell: it says so, instead of saying that the phone stayed locked.
#[test]
fn a_wait_for_the_user_that_can_not_tell_says_so() {
    let ms = Duration::from_millis;
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    for (says, want) in [(None, "could not be told"), (Some(true), "was not unlocked")] {
        r.sim.ui(|u| u.says_locked = Some(says));
        // it takes its silence for an answer after 2 s
        std::thread::sleep(ms(2500));
        let (f, _, a) = failed(&r, json!([{ "do": "wait_for", "unlocked": true, "timeout_ms": 1500 }, { "do": "home" }]));
        assert!(f.error.code == Code::WaitTimeout && f.error.detail.contains(want) && f.error.user_action.is_some() && a.images.is_empty(), "{f:?}");
    }
}

// long waits

fn slow_phone(lock: Duration, cfg: observer::Config) -> Rig {
    let r = rig_with(testkit::Config { auto_lock: Some(lock), ..Default::default() }, cfg);
    show(&r, Stage::new("Go", &["Text"], &[]));
    r
}

/// The phone locks itself after a while without input, and a wait sends none by itself.
#[test]
fn a_long_wait_keeps_the_phone_awake() {
    let ms = Duration::from_millis;
    let r = slow_phone(ms(3000), observer::Config { nudge: ms(700), ..quick() });
    let (f, ..) = failed(&r, json!([{ "do": "wait_for", "text": "Never", "timeout_ms": 7000 }]));
    assert_eq!(f.error.code, Code::WaitTimeout, "{f:?}");
    assert!(!r.sim.ui(|u| u.locked()));
    assert_eq!(pressed(&r), 0);
    // that this is what did it
    let r = slow_phone(ms(3000), observer::Config { nudge: ms(60_000), ..quick() });
    let (f, ..) = failed(&r, json!([{ "do": "wait_for", "text": "Never", "timeout_ms": 7000 }]));
    assert_eq!(f.error.code, Code::PhoneLocked, "{f:?}");
}

/// A client that gives up after a minute has to get an answer before.
#[test]
fn a_wait_longer_than_a_call_says_not_yet() {
    let r = rig_with(testkit::Config::default(), observer::Config { call: Some(Duration::from_secs(4)), ..quick() });
    show(&r, Stage::new("Go", &["Text"], &[]));
    let t = Instant::now();
    let (b, a) = r.batch(json!([{ "do": "wait_for", "text": "Never", "timeout_ms": 60_000 }]));
    let e = b.failed.unwrap().error;
    assert!(e.code == Code::WaitTimeout && e.retryable && e.detail.starts_with("Not yet"), "{e:?}");
    assert!(t.elapsed() < Duration::from_secs(20) && a.images.is_empty() && b.view.is_none(), "there is nothing to see yet");
    // one that ends by itself in time is an ordinary one
    let (b, a) = r.batch(json!([{ "do": "wait_for", "text": "Never", "timeout_ms": 500 }]));
    assert!(!b.failed.unwrap().error.detail.contains("Not yet") && a.images.len() == 1);
}

#[test]
fn a_box_that_comes_up_is_no_proof() {
    let r = on(Stage::new("Send", &["Draft"], &[]));
    r.sim.fault_after(2, Fault::Popup(Popup::new("Turn on location?", "Maps wants it", &["Not Now", "OK"])));
    let (f, _, a) = failed(&r, json!([{ "do": "tap", "text": "Send", "expect": { "text": "Delivered" }, "timeout_ms": 1500 }]));
    assert!(matches!(f.error.code, Code::NotConfirmed | Code::StaleFrame), "{f:?}");
    assert_eq!(a.images.len(), 1);
    r.sim.ui(|u| assert!(u.answered.is_empty()));
}

#[test]
fn progress_grows_through_a_wait() {
    let r = on(Stage::new("Go", &["Text"], &[]));
    let seen = std::sync::Mutex::new(Vec::new());
    let c = batch(json!([{ "do": "tap", "text": "Go" }, { "do": "wait_for", "text": "Never", "timeout_ms": 23_000 }]), "none");
    r.obs.call(&r.me, c, &|done, total, _| seen.lock().unwrap().push((done, total)), &|| false).unwrap();
    let v = seen.into_inner().unwrap();
    assert!(v.len() >= 4 && v.windows(2).all(|w| w[0].0 < w[1].0) && v.iter().all(|p| p.0 < p.1), "{v:?}");
}

#[test]
fn a_step_that_changes_nothing_twice_is_named_and_another_way_offered() {
    let r = on(Stage::new("Go", &["One"], &[]));
    let tap = json!([{ "do": "tap", "text": "Go" }]);
    let b = r.good(tap.clone());
    assert!(!b.notes.iter().any(|n| n.contains("second time")), "{b:?}");
    let b = r.good(tap.clone());
    assert!(b.notes.iter().any(|n| n.contains("second time") && n.contains("`at`")), "{b:?}");
    // a button that sends is never offered another press
    let r = on(Stage::new("Send", &["One"], &[]));
    let tap = json!([{ "do": "tap", "text": "Send" }]);
    r.good(tap.clone());
    let b = r.good(tap);
    assert!(b.notes.iter().any(|n| n.contains("Don't press it again")), "{b:?}");
}

#[test]
fn the_same_thing_not_found_twice_gets_another_way() {
    let r = on(Stage::new("Go", &["One"], &[]));
    let tap = json!([{ "do": "tap", "text": "Nowhere", "timeout_ms": 200 }]);
    assert!(r.fails(tap.clone(), 0, Code::TargetNotFound).0.next.is_none());
    let e = r.fails(tap, 0, Code::TargetNotFound).0;
    assert!(e.next.as_ref().is_some_and(|n| n.contains("second time")), "{e:?}");
}

#[test]
fn a_second_send_soon_after_is_warned_about() {
    let r = on(Stage::new("Send", &["One"], &[]));
    let tap = json!([{ "do": "tap", "text": "Send" }]);
    let b = r.good(tap.clone());
    assert!(!b.notes.iter().any(|n| n.contains("as well")), "{b:?}");
    let b = r.good(tap);
    assert!(b.notes.iter().any(|n| n.contains("'Send' was pressed here") && n.contains("as well")), "{b:?}");
    assert_eq!(pressed(&r), 2, "a warning, no ban");
}

#[test]
fn a_stop_names_the_steps_that_are_done() {
    let r = on(Stage::new("Go", &["One"], &[]));
    let (e, _) = r.fails(json!([{ "do": "tap", "text": "Go" }, { "do": "tap", "text": "Nowhere", "timeout_ms": 200 }]), 1, Code::TargetNotFound);
    assert!(e.detail.contains("done (step 1)"), "{e:?}");
}

/// Two buttons that do nothing, as under a question that the picture leaves out.
struct Dead;

impl Page for Dead {
    fn draw(&self, s: &mut Scene, (w, _): (f32, f32), _: f64) {
        for (i, n) in ["Alpha", "Bravo"].iter().enumerate() {
            let r = Rect::new(40.0, 200.0 + 200.0 * i as f32, w - 80.0, 50.0);
            s.fill(r, 10.0, WHITE);
            s.centred(w / 2.0, r.y + 32.0, 20.0, INK, false, n);
        }
    }
}

#[test]
fn two_dead_taps_on_different_things_hint_at_an_unseen_question() {
    let hinted = |b: &BatchResult| b.notes.iter().filter(|n| n.contains("system question")).count();
    let tap = |t: &str| json!({ "do": "tap", "text": t });
    let r = on(Dead);
    assert_eq!(hinted(&r.good(json!([tap("Alpha")]))), 0);
    assert_eq!(hinted(&r.good(json!([tap("Alpha")]))), 0, "the same thing twice says nothing of it");
    assert_eq!(hinted(&r.good(json!([tap("Bravo")]))), 1);
    // once per batch
    let r = on(Dead);
    assert_eq!(hinted(&r.good(json!([tap("Alpha"), tap("Bravo"), tap("Alpha"), tap("Bravo")]))), 1);
}

#[test]
fn below_finds_a_button_and_is_refused_where_it_would_be_passed_over() {
    let r = on(Dead);
    r.good(json!([{ "do": "tap", "text": "Bravo", "below": "Alpha" }]));
    let (f, ..) = failed(&r, json!([{ "do": "tap", "text": "Alpha", "below": "Bravo", "timeout_ms": 200 }]));
    assert!(f.error.code == Code::TargetNotFound && f.error.detail.contains("below 'Bravo'"), "{f:?}");
    let e = r.call(batch(json!([{ "do": "set_switch", "text": "Alpha", "right_of": "Bravo", "on": true }]), "none")).map(drop).unwrap_err();
    assert!(e.code == Code::BadRequest && e.detail.contains("right_of"), "{e:?}");
}
