//! Several entries in one batch: the steps written out for as many as there may be, each only `if` its text is there. `help` advises
//! it, so it has to do the job: every entry once, no input too many, and an end at the first step that doesn't prove itself.

mod common;

use std::time::{Duration, Instant};

use common::*;
use proto::Code;
use serde_json::{Value, json};
use testkit::{Page, Place, Rect, Rgb, Scene};

const INK: Rgb = Rgb(0, 0, 0);

/// "3 left" with "Next", which opens "Message k" with "Done", which leads back. At the end "All done".
#[derive(Default)]
struct Inbox {
    left: u32,
    open: Option<u32>,
    due: Option<(f64, bool)>,
    /// This entry never shows its name.
    silent: u32,
    log: Vec<(char, u32)>,
}

fn button(s: &mut Scene, w: f32, t: &str, id: u32) {
    let r = Rect::new(20.0, 500.0, w - 40.0, 50.0);
    s.fill(r, 10.0, Rgb(235, 235, 240));
    s.centred(w / 2.0, 532.0, 17.0, Rgb(0, 122, 255), false, t);
    s.hit(r, id);
}

impl Page for Inbox {
    fn draw(&self, s: &mut Scene, (w, h): (f32, f32), _: f64) {
        s.fill(Rect::new(0.0, 0.0, w, h), 0.0, Rgb(255, 255, 255));
        if let Some(k) = self.open {
            s.centred(w / 2.0, 82.0, 17.0, INK, true, "Mail");
            if k != self.silent {
                s.text(24.0, 200.0, 22.0, INK, true, &format!("Message {k}"));
            }
            return button(s, w, "Done", 2);
        }
        s.centred(w / 2.0, 82.0, 17.0, INK, true, "Inbox");
        let t = if self.left == 0 { "All done".into() } else { format!("{} left", self.left) };
        s.text(24.0, 200.0, 22.0, INK, true, &t);
        button(s, w, "Next", 1);
    }

    fn tap(&mut self, hit: Option<u32>, _: (f32, f32), now: f64) {
        match (hit, self.open) {
            _ if self.due.is_some() => {}
            (Some(1), None) => {
                self.log.push(('n', self.left));
                self.due = (self.left > 0).then_some((now + 0.15, true));
            }
            (Some(2), Some(k)) => {
                self.log.push(('d', k));
                self.due = Some((now + 0.15, false));
            }
            _ => {}
        }
    }

    fn advance(&mut self, now: f64) {
        let Some((_, opens)) = self.due.take_if(|d| now >= d.0) else { return };
        let done = self.log.iter().filter(|l| l.0 == 'd').count() as u32;
        self.open = opens.then_some(done + 1);
        if !opens {
            self.left -= 1;
        }
    }

    fn busy(&self, _: f64) -> bool {
        self.due.is_some()
    }
}

fn opened(left: u32, silent: u32) -> Rig {
    let r = rig_with(testkit::Config { model: testkit::Model::PLUS, ..Default::default() }, quick());
    r.sim.ui(|u| {
        u.show(Inbox { left, silent, ..Inbox::default() });
        u.go(Place::Home);
    });
    r.good(json!([{ "do": "open_app", "name": "InputProbe" }]));
    r
}

fn written_out(times: usize) -> Value {
    let one = [json!({ "do": "tap", "text": "Next", "if": { "text": "left" }, "expect": { "text": "Message" }, "timeout_ms": 1500 }), json!({ "do": "tap", "text": "Done", "if": { "text": "Message" }, "expect": { "text": "Inbox" }, "timeout_ms": 1500 })];
    (0..times).flat_map(|_| one.clone()).collect()
}

/// "Next" and "Done" in turn, each entry once.
fn pressed(n: u32, left: u32) -> Vec<(char, u32)> {
    (0..n).flat_map(|i| [('n', left - i), ('d', i + 1)]).collect()
}

#[test]
fn every_entry_once_and_nothing_after_the_last() {
    for left in [0, 1, 3, 5, 8, 12] {
        let r = opened(left, 0);
        let t = Instant::now();
        let (b, a) = r.batch(written_out(10));
        let log = r.sim.ui(|u| u.page::<Inbox>().log.clone());
        println!("WRITTEN OUT {left} entries, for ten: {} ms, {} skipped, {} pictures", t.elapsed().as_millis(), b.skipped.len(), a.images.len());
        let n = left.min(10);
        assert!(b.ok, "{left}: {b:?}");
        assert_eq!(log, pressed(n, left), "{left}");
        assert_eq!(b.skipped.len() as u32, 20 - 2 * n, "{left}");
        assert!(t.elapsed() < Duration::from_secs(50), "{left}: longer than one call may take with some clients");
    }
}

#[test]
fn it_ends_at_the_entry_that_does_not_come() {
    let r = opened(5, 3);
    let (b, _) = r.batch(written_out(10));
    let f = b.failed.clone().unwrap();
    assert!(f.error.code == Code::NotConfirmed && f.sent && f.index == 4, "{b:?}");
    let mut want = pressed(2, 5);
    want.push(('n', 3));
    assert_eq!(r.sim.ui(|u| u.page::<Inbox>().log.clone()), want);
}
