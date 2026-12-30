//! A batch in rounds. What counts is the page's own record: never an entry more than the rounds allow, never an input after a
//! doubt, nothing twice.

mod common;

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::{Duration, Instant};

use common::*;
use pipe::{Answer, Service};
use proto::wire::Call;
use proto::*;
use serde_json::{Value, json};
use testkit::{Fault, Page, Place, Popup, Rect, Rgb, Rng, Scene};

const PAPER: Rgb = Rgb(255, 255, 255);
const INK: Rgb = Rgb(0, 0, 0);
const BLUE: Rgb = Rgb(0, 122, 255);

/// What goes wrong from the entry with this number on.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Trouble {
    #[default]
    None,
    /// "Done" leads back to the list and has done nothing.
    Stays,
    /// "Next" opens nothing.
    Dead,
    /// Two entries take turns for ever.
    Circle,
    /// A box over the list.
    Box,
    /// The entry never says that it is there.
    Slow,
    /// The page goes blank.
    Blank,
}

/// "3 left" with a button "Next", which opens "Message k" with a button "Done", which leads back. At the end "All done".
#[derive(Default)]
struct Work {
    left: u32,
    /// An entry that is open.
    open: Option<u32>,
    /// Seconds until a page comes.
    slow: f64,
    due: Option<(f64, bool)>,
    trouble: Trouble,
    at: u32,
    /// All that was done, in order.
    log: Vec<(char, u32)>,
    /// Presses on anything after the trouble began.
    after: u32,
    /// The button of an entry.
    word: &'static str,
    asking: bool,
}

impl Work {
    fn new(left: u32) -> Work {
        Work { left, slow: 0.15, at: u32::MAX, word: "Done", ..Work::default() }
    }
    fn number(&self) -> u32 {
        self.log.iter().filter(|l| l.0 == 'd').count() as u32 + 1
    }
    fn bad(&self) -> bool {
        self.trouble != Trouble::None && self.number() >= self.at
    }
    fn done(&self) -> u32 {
        self.log.iter().filter(|l| l.0 == 'd').count() as u32
    }
}

fn button(s: &mut Scene, w: f32, y: f32, t: &str, id: u32) {
    let r = Rect::new(20.0, y, w - 40.0, 50.0);
    s.fill(r, 10.0, Rgb(235, 235, 240));
    s.centred(w / 2.0, y + 32.0, 17.0, BLUE, false, t);
    s.hit(r, id);
}

impl Page for Work {
    fn draw(&self, s: &mut Scene, (w, h): (f32, f32), _: f64) {
        s.fill(Rect::new(0.0, 0.0, w, h), 0.0, PAPER);
        if self.trouble == Trouble::Blank && self.bad() && self.open.is_none() {
            return;
        }
        match self.open {
            Some(k) => {
                s.centred(w / 2.0, 82.0, 17.0, INK, true, "Mail");
                if !(self.trouble == Trouble::Slow && self.bad()) {
                    s.text(24.0, 200.0, 22.0, INK, true, &format!("Message {k}"));
                }
                s.text(24.0, 260.0, 17.0, INK, false, ["Good morning", "The bill came", "See you soon", "Call me back"][k as usize % 4]);
                button(s, w, 500.0, self.word, 2);
            }
            None => {
                s.centred(w / 2.0, 82.0, 17.0, INK, true, "Inbox");
                if self.left == 0 {
                    s.centred(w / 2.0, 300.0, 22.0, INK, true, "All done");
                } else {
                    s.text(24.0, 200.0, 22.0, INK, true, &format!("{} left", self.left));
                }
                button(s, w, 500.0, "Next", 1);
            }
        }
        if self.asking {
            let r = Rect::new(w / 2.0 - 135.0, h / 2.0 - 90.0, 270.0, 160.0);
            s.fill(Rect::new(0.0, 0.0, w, h), 0.0, Rgb(150, 150, 150));
            s.cover(Rect::new(0.0, 0.0, w, h));
            s.fill(r, 14.0, Rgb(245, 245, 245));
            s.centred(w / 2.0, r.y + 40.0, 17.0, INK, true, "Delete all mail?");
            s.centred(w / 2.0, r.y + 100.0, 17.0, BLUE, false, "Next");
            s.centred(w / 2.0, r.y + 140.0, 17.0, BLUE, false, "Cancel");
            s.hit(r, 9);
        }
    }

    fn tap(&mut self, hit: Option<u32>, _: (f32, f32), now: f64) {
        let bad = self.bad();
        match hit {
            Some(9) => self.after += 1,
            Some(1) if self.open.is_none() && self.due.is_none() => {
                self.log.push(('n', self.left));
                if !(bad && self.trouble == Trouble::Dead) && self.left > 0 {
                    self.due = Some((now + self.slow, true));
                }
            }
            Some(2) if self.open.is_some() && self.due.is_none() => {
                self.log.push(('d', self.open.unwrap()));
                self.due = Some((now + self.slow, false));
            }
            _ => {}
        }
    }

    fn advance(&mut self, now: f64) {
        let Some((_, opens)) = self.due.take_if(|d| now >= d.0) else { return };
        if opens {
            self.open = Some(self.number());
            return;
        }
        self.open = None;
        match self.trouble {
            Trouble::Stays if self.bad() => {}
            Trouble::Circle if self.bad() => self.left = if self.left % 2 == 0 { self.left + 1 } else { self.left - 1 },
            _ => self.left = self.left.saturating_sub(1),
        }
        self.asking = self.trouble == Trouble::Box && self.bad();
    }

    fn busy(&self, _: f64) -> bool {
        self.due.is_some()
    }
}

const STEPS: usize = 2;

fn steps() -> Value {
    json!([{ "do": "tap", "text": "Next", "expect": { "text": "Message" }, "timeout_ms": 1500 }, { "do": "tap", "text": "Done", "expect": { "text": "Inbox" }, "timeout_ms": 1500 }])
}

fn shown(w: Work) -> Rig {
    shown_with(w, quick())
}

fn shown_with(w: Work, cfg: observer::Config) -> Rig {
    let r = rig_with(testkit::Config { model: testkit::Model::PLUS, ..Default::default() }, cfg);
    r.sim.ui(|u| u.show(w));
    std::thread::sleep(Duration::from_millis(400));
    r
}

fn asked(actions: Value, until: Value, max: u32) -> Call {
    let Call::Batch(b) = flat(actions) else { unreachable!() };
    Call::Batch(BatchArgs { repeat: Some(Repeat { until: serde_json::from_value(until).unwrap(), max }), ..b })
}

fn rounds(r: &Rig, max: u32) -> (BatchResult, Answer) {
    let a = r.call(asked(steps(), json!({ "text": "All done" }), max)).unwrap_or_else(|e| panic!("{e:?}"));
    (serde_json::from_value(a.body.clone()).unwrap(), a)
}

fn page<R>(r: &Rig, f: impl FnOnce(&mut Work) -> R) -> R {
    r.sim.ui(|u| f(u.page::<Work>()))
}

/// What the page wrote down fits what the answer says, whatever happened: "Next" and "Done" take turns, no entry is done twice.
fn honest(r: &Rig, b: &BatchResult, max: u32) {
    let log = page(r, |p| p.log.clone());
    for (i, l) in log.iter().enumerate() {
        assert_eq!(l.0, if i % 2 == 0 { 'n' } else { 'd' }, "{log:?}");
    }
    let done: Vec<u32> = log.iter().filter(|l| l.0 == 'd').map(|l| l.1).collect();
    assert!(done.windows(2).all(|w| w[0] < w[1]), "twice: {log:?}");
    let n = b.rounds.expect("it says how many");
    assert!(n.steps == STEPS && n.done <= max && done.len() as u32 <= max, "{n:?} {log:?}");
    // those that it calls done were, and at most the last input isn't known to it
    assert!(n.done as usize * STEPS <= log.len() && log.len() <= (n.done as usize + 1) * STEPS, "{n:?} {log:?}");
}

#[test]
fn as_many_rounds_as_it_takes_and_no_more() {
    std::thread::scope(|s| {
        for left in 0..=6 {
            s.spawn(move || {
                let r = shown(Work::new(left));
                let (b, a) = rounds(&r, 10);
                assert!(b.ok && b.rounds == Some(Rounds { done: left, steps: STEPS, between: true }), "{left}: {b:?}");
                assert_eq!(page(&r, |p| p.log.len()), left as usize * STEPS);
                assert_eq!(b.completed, left as usize * STEPS);
                assert!(a.images.len() == 1, "{left}: it ends with a picture");
                honest(&r, &b, 10);
            });
        }
    });
}

#[test]
fn max_is_the_end() {
    let r = shown(Work::new(9));
    let (b, _) = rounds(&r, 3);
    let f = b.failed.clone().unwrap();
    assert!(f.error.code == Code::NotConfirmed && f.sent && !f.error.retryable && f.error.detail.contains("max"), "{f:?}");
    assert_eq!((b.rounds.unwrap().done, page(&r, |p| p.done())), (3, 3));
    // sent again it goes on where it was, as it looks first
    let (b, _) = rounds(&r, 10);
    assert!(b.ok && page(&r, |p| p.done()) == 9, "{b:?}");
}

/// Each of these ends it before another input goes out.
#[test]
fn it_ends_at_the_first_doubt() {
    std::thread::scope(|s| {
        for (t, at) in [Trouble::Stays, Trouble::Dead, Trouble::Circle, Trouble::Box, Trouble::Slow, Trouble::Blank].into_iter().flat_map(|t| [1, 2, 3].map(|n| (t, n))) {
            s.spawn(move || {
                let r = shown(Work { trouble: t, at, ..Work::new(9) });
                let (b, a) = rounds(&r, 10);
                let what = format!("{t:?} from entry {at}: {:?}, {:?}, {:?}", b.rounds, b.failed, page(&r, |p| p.log.clone()));
                println!("{what}");
                let f = b.failed.clone().unwrap_or_else(|| panic!("it went on: {what}"));
                // blank from the start: there was nothing to press
                assert!(f.sent && !f.error.retryable || t == Trouble::Blank && at == 1 && r.sim.inputs() == 0, "{what}");
                assert_eq!(page(&r, |p| p.after), 0, "a box was answered: {what}");
                // a circle is seen when it closes
                let most = at + matches!(t, Trouble::Circle) as u32;
                assert!(page(&r, |p| p.done()) <= most, "{what}");
                assert!(a.images.len() == 1 || t == Trouble::Blank, "{what}");
                honest(&r, &b, 10);
            });
        }
    });
}

/// Presses that came down where they weren't meant to.
fn astray(r: &Rig) -> u32 {
    r.sim.ui(|u| u.answered.len() as u32 + u.on_home.0 + u.on_home.1 + u.on_home.2)
}

/// Whatever comes between the pointer's way to a place and the press there gets that one press, in any batch. Never a second one,
/// and it is told as sent.
fn at_most_the_one_on_its_way(r: &Rig, b: &BatchResult, what: &str) {
    let n = astray(r);
    assert!(n == 0 || n == 1 && b.failed.as_ref().is_some_and(|f| f.sent), "{n} astray: {what}");
}

/// Whatever comes from outside while it runs, at any input. The same without rounds, to tell what is theirs.
#[test]
fn nothing_goes_out_after_something_came_between() {
    let what: [(&str, fn() -> Fault); 5] = [
        ("home", || Fault::ChangeAfter(|u| u.home())),
        ("another app", || Fault::ChangeAfter(|u| u.open_app("Settings"))),
        ("a question", || Fault::Popup(Popup::new("Allow tracking?", "The app asks.", &["Next", "Done"]))),
        ("a lock", || Fault::Lock),
        ("Spotlight", || Fault::ChangeAfter(|u| u.spotlight())),
    ];
    std::thread::scope(|s| {
        for (name, fault) in what {
            for n in [1, 2, 3, 4, 5, 7] {
                s.spawn(move || {
                    if n < 5 {
                        let r = shown(Work::new(9));
                        r.sim.fault_after(n, fault());
                        let a = r.call(flat(steps())).unwrap();
                        let b: BatchResult = serde_json::from_value(a.body.clone()).unwrap();
                        let private = testkit::PRIVATE.iter().any(|p| a.body.to_string().contains(p));
                        println!("PLAIN {name} after input {n}: ok {}, astray {}, private {private}, {} pictures", b.ok, astray(&r), a.images.len());
                    }
                    let r = shown(Work::new(9));
                    r.sim.fault_after(n, fault());
                    let (b, a) = rounds(&r, 10);
                    let what = format!("{name} after input {n}: {:?} {:?}", b.rounds, b.failed);
                    println!("{what}");
                    assert!(!b.ok, "{what}");
                    honest(&r, &b, 10);
                    at_most_the_one_on_its_way(&r, &b, &what);
                    assert!(!testkit::PRIVATE.iter().any(|p| a.body.to_string().contains(p)), "private: {what}");
                    assert!(name != "a lock" || a.images.is_empty(), "{what}");
                });
            }
        }
    });
}

#[test]
fn pause_stop_and_a_client_that_leaves_end_it() {
    for how in ["pause", "stop", "cancel"] {
        let r = shown(Work { slow: 0.4, ..Work::new(20) });
        let gone = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|s| {
            let t = s.spawn(|| r.call_as(&r.me, asked(steps(), json!({ "text": "All done" }), 20), &|| gone.load(Relaxed)));
            assert!(eventually(|| page(&r, |p| p.done()) >= 2));
            match how {
                "pause" => r.obs.paused(true),
                "stop" => r.obs.stopping(),
                _ => gone.store(true, Relaxed),
            }
            let a = t.join().unwrap();
            let n = page(&r, |p| p.log.len());
            std::thread::sleep(Duration::from_millis(1500));
            assert_eq!(page(&r, |p| p.log.len()), n, "{how}: it went on");
            if let Ok(a) = a {
                let b: BatchResult = serde_json::from_value(a.body).unwrap();
                assert!(!b.ok, "{how}: {b:?}");
                honest(&r, &b, 20);
            }
        });
        assert!(page(&r, |p| p.done()) < 8, "{how}");
    }
}

/// No round begins that would likely not fit into the call.
#[test]
fn it_ends_with_a_whole_round_when_the_time_is_short() {
    let r = shown_with(Work { slow: 0.5, ..Work::new(20) }, observer::Config { call: Some(Duration::from_secs(14)), ..quick() });
    let t = Instant::now();
    let (b, _) = rounds(&r, 20);
    assert!(t.elapsed() < Duration::from_secs(14), "{:?}", t.elapsed());
    let f = b.failed.clone().unwrap();
    assert!(f.error.detail.contains("time of this call"), "{f:?}");
    let n = b.rounds.unwrap().done;
    assert!(n >= 1 && page(&r, |p| p.log.len()) == n as usize * STEPS, "{b:?}");
    honest(&r, &b, 20);
}

/// The app has ended, and on the Home Screen everything of it is gone: that is no goal.
#[test]
fn gone_means_nothing_on_the_home_screen() {
    let steps = || json!([{ "do": "tap", "text": "Next", "expect": { "text": "Message" }, "timeout_ms": 1500 }, { "do": "tap", "text": "Done", "expect": { "gone": "Message" }, "timeout_ms": 1500 }]);
    for home in [false, true] {
        let r = shown(Work::new(3));
        if home {
            r.sim.fault_after(2, Fault::ChangeAfter(|u| u.home()));
        }
        let a = r.call(asked(steps(), json!({ "gone": "left" }), 8)).unwrap();
        let b: BatchResult = serde_json::from_value(a.body).unwrap();
        println!("home {home}: {:?} {:?}", b.rounds, b.failed);
        assert_eq!(b.ok, !home, "{b:?}");
        assert_eq!(b.rounds.unwrap().done, if home { 1 } else { 3 }, "{b:?}");
        assert_eq!(r.sim.ui(|u| u.on_home), (0, 0, 0));
        // nothing is left to go on with
        assert!(b.resume.is_none(), "{b:?}");
    }
}

/// The user answers late, in a round whose steps lie beyond what one batch may have.
#[test]
fn a_late_yes_counts_in_a_late_round() {
    let wait = json!({ "do": "assert", "text": "Message" });
    let round = json!([{ "do": "tap", "text": "Next", "expect": { "text": "Message" }, "timeout_ms": 1500 }, wait, wait, wait, wait, wait, wait, { "do": "tap", "text": "Send", "expect": { "text": "Inbox" }, "timeout_ms": 1500 }]);
    let r = rig_alone(quick());
    let said = AtomicU32::new(0);
    r.user.sits_at(&r.obs, move |_| (said.fetch_add(1, Relaxed) < 7).then_some(true));
    r.sim.ui(|u| u.show(Work { word: "Send", ..Work::new(9) }));
    std::thread::sleep(Duration::from_millis(400));
    let a = r.call(asked(round, json!({ "text": "All done" }), 9)).unwrap();
    let b: BatchResult = serde_json::from_value(a.body).unwrap();
    let f = b.failed.clone().unwrap();
    assert!(f.error.code == Code::NeedsApproval && f.index == 63 && page(&r, |p| p.done()) == 7, "{b:?}");
    r.obs.answer_here(r.user.asked().last().unwrap().id, true, proto::approve::Place::Terminal).unwrap();
    let a = r.call(Call::Batch(BatchArgs { resume: b.resume, ..Default::default() })).unwrap();
    let c: BatchResult = serde_json::from_value(a.body).unwrap();
    // this round only
    assert!(c.ok && page(&r, |p| p.done()) == 8, "{c:?}");
}

/// The yes is for one press each time.
#[test]
fn every_round_that_sends_asks_again() {
    let send = || json!([{ "do": "tap", "text": "Next", "expect": { "text": "Message" }, "timeout_ms": 1500 }, { "do": "tap", "text": "Send", "expect": { "text": "Inbox" }, "timeout_ms": 1500 }]);
    let opened = |yes: Option<u32>| {
        let r = rig_alone(quick());
        let said = AtomicU32::new(0);
        r.user.sits_at(&r.obs, move |_| yes.map(|n| said.fetch_add(1, Relaxed) < n));
        r.sim.ui(|u| u.show(Work { word: "Send", ..Work::new(6) }));
        std::thread::sleep(Duration::from_millis(400));
        let a = r.call(asked(send(), json!({ "text": "All done" }), 5)).unwrap();
        let b: BatchResult = serde_json::from_value(a.body).unwrap();
        (page(&r, |p| p.done()), r.user.asked().len() as u32, b)
    };
    // two yes, then a no
    let (sent, asked, b) = opened(Some(2));
    assert_eq!((sent, asked), (2, 3), "{b:?}");
    assert_eq!(b.failed.unwrap().error.code, Code::Declined);
    // every time
    let (sent, asked, b) = opened(Some(9));
    assert_eq!((sent, asked), (5, 5), "{b:?}");
}

#[test]
fn a_yes_for_three_is_used_up_after_three() {
    let r = rig_alone(quick());
    r.user.sits_at(&r.obs, |q| Some(q.what.contains("Within 10 minutes")));
    // a plain "Delete" never asks
    r.sim.ui(|u| u.show(Work { word: "Delete for everyone", ..Work::new(9) }));
    std::thread::sleep(Duration::from_millis(400));
    r.good(serde_json::to_value(match flat(json!([{ "do": "ask_user", "act": "delete", "app": "InputProbe", "text": "Delete for everyone", "times": 3 }])) { Call::Batch(b) => b.actions, _ => unreachable!() }).unwrap());
    let del = json!([{ "do": "tap", "text": "Next", "expect": { "text": "Message" }, "timeout_ms": 1500 }, { "do": "tap", "text": "Delete for everyone", "expect": { "text": "Inbox" }, "timeout_ms": 1500 }]);
    let a = r.call(asked(del, json!({ "text": "All done" }), 8)).unwrap();
    let b: BatchResult = serde_json::from_value(a.body).unwrap();
    let n = page(&r, |p| p.done());
    println!("{n} deleted, asked {:?}, {b:?}", r.user.asked().iter().map(|q| q.what.clone()).collect::<Vec<_>>());
    assert!(n == 3 && !b.ok && r.user.asked().len() == 2, "{n}: {b:?}");
}

#[test]
fn what_was_done_is_listed_and_going_on_does_one_round_at_most() {
    let r = shown(Work { trouble: Trouble::Slow, at: 3, ..Work::new(9) });
    let (b, _) = rounds(&r, 10);
    let f = b.failed.clone().unwrap();
    assert_eq!((b.rounds.unwrap().done, f.index), (2, 4), "{b:?}");
    let last = r.call(Call::Device { phone: None, cmd: DeviceCmd::LastBatch }).unwrap().body;
    let lines = last["steps"].as_array().unwrap();
    assert!(lines.len() == 6 && lines[..4].iter().all(|l| l.as_str().unwrap().ends_with("done and proven")) && lines[4].as_str().unwrap().ends_with("failed, SENT") && lines[5].as_str().unwrap().ends_with("not run"), "{lines:?}");
    // the agent has looked, and says that it worked
    page(&r, |p| p.trouble = Trouble::None);
    let a = r.call(Call::Batch(BatchArgs { resume: b.resume, actions: vec![Do::Skip.into()], ..Default::default() })).unwrap();
    let c: BatchResult = serde_json::from_value(a.body).unwrap();
    assert!(c.ok && c.rounds.is_none(), "{c:?}");
    assert_eq!(page(&r, |p| p.done()), 3);
    // the very same call, whose answer got lost, isn't simply done again: covered by resume.rs. Here it looks first and goes on
}

/// Steps with `if` may be left out, but a round that does nothing is the last.
#[test]
fn a_round_that_leaves_out_everything_is_the_last() {
    let r = shown(Work::new(5));
    let a = r.call(asked(json!([{ "do": "tap", "text": "Nowhere", "if": "Nowhere", "expect": { "text": "x" } }, { "do": "assert", "text": "Inbox" }]), json!({ "text": "All done" }), 5)).unwrap();
    let b: BatchResult = serde_json::from_value(a.body).unwrap();
    assert!(!b.ok && b.rounds.unwrap().done == 1 && page(&r, |p| p.log.is_empty()), "{b:?}");
    assert!(b.failed.unwrap().error.detail.contains("left out"));
}

/// Nothing at all goes out for a call that isn't allowed.
#[test]
fn a_refused_call_sends_nothing() {
    let r = shown(Work::new(5));
    let e = r.call(asked(json!([{ "do": "tap", "text": "Next" }]), json!({ "text": "All done" }), 5)).unwrap_err();
    assert!(e.code == Code::BadRequest && e.detail.contains("prove itself"), "{e:?}");
    assert_eq!(r.sim.inputs(), 0);
}

/// Hundreds of loops with everything at random: how many entries, how slow, what goes wrong, and when. `ROUNDS_TRIES` for more.
#[test]
fn whatever_happens_it_stays_honest() {
    let tries: u64 = std::env::var("ROUNDS_TRIES").ok().and_then(|v| v.parse().ok()).unwrap_or(64);
    let next = AtomicU32::new(0);
    let (reached, ended, wrong) = (AtomicU32::new(0), AtomicU32::new(0), Mutex::new(Vec::new()));
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                loop {
                    let seed = next.fetch_add(1, Relaxed) as u64;
                    if seed >= tries {
                        return;
                    }
                    let mut g = Rng::new(seed * 7919 + 13);
                    let (left, max) = ((g.bits() % 8) as u32, (g.bits() % 10) as u32 + 1);
                    let trouble = if g.chance(0.4) { [Trouble::Stays, Trouble::Dead, Trouble::Circle, Trouble::Box, Trouble::Slow, Trouble::Blank][(g.bits() % 6) as usize] } else { Trouble::None };
                    let at = (g.bits() % 5) as u32 + 1;
                    let r = shown(Work { slow: g.between(0.0, 0.9), trouble, at, ..Work::new(left) });
                    let fault = g.chance(0.4).then(|| ((g.bits() % 16) as u32 + 1, (g.bits() % 7) as u8));
                    if let Some((n, k)) = fault {
                        r.sim.fault_after(n, match k {
                            0 => Fault::ChangeAfter(|u| u.home()),
                            1 => Fault::ChangeAfter(|u| u.open_app("Settings")),
                            2 => Fault::Popup(Popup::new("Allow tracking?", "The app asks.", &["Next", "Done"])),
                            3 => Fault::Lock,
                            4 => Fault::InputIgnored,
                            5 => Fault::Stalls,
                            _ => Fault::ChangeAfter(|u| u.spotlight()),
                        });
                    }
                    let what = format!("seed {seed}: {left} left, at most {max}, {trouble:?} from {at}, {fault:?}");
                    let (b, a) = rounds(&r, max);
                    let done = page(&r, |p| p.done());
                    let mut say = |w: &str| wrong.lock().unwrap().push(format!("{what}: {w}. {:?} {:?} {:?}", b.rounds, b.failed, page(&r, |p| p.log.clone())));
                    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| honest(&r, &b, max))).is_err() {
                        say("not honest");
                    }
                    if b.ok && !page(&r, |p| p.left == 0) {
                        say("it says that it is through and isn't");
                    }
                    if page(&r, |p| p.after) > 0 {
                        say("the page's box was answered");
                    }
                    let n = astray(&r);
                    if n > 1 || n == 1 && !b.failed.as_ref().is_some_and(|f| f.sent) {
                        say("more came down astray than the press that was on its way");
                    }
                    if testkit::PRIVATE.iter().any(|p| a.body.to_string().contains(p)) {
                        say("something private came out");
                    }
                    if trouble == Trouble::None && fault.is_none() && left <= max && !b.ok {
                        say("ended without a reason");
                    }
                    if done > max {
                        say("more than max");
                    }
                    if b.ok { &reached } else { &ended }.fetch_add(1, Relaxed);
                }
            });
        }
    });
    let wrong = wrong.into_inner().unwrap();
    println!("{tries} loops: {} reached their goal, {} ended before", reached.load(Relaxed), ended.load(Relaxed));
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
    let _ = Place::Home;
}
