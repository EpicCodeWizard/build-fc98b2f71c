//! Short drags: exact where the mice are proven, refused where they aren't, and nothing is moved to find out.

mod common;

use common::*;
use proto::*;
use serde_json::json;
use testkit::{Model, Page, Rgb, Scene};

const WORDS: [&str; 14] = ["Alpha", "Bravo", "Charlie", "Delta", "Echo", "Foxtrot", "Golf", "Hotel", "India", "Juliet", "Kilo", "Lima", "Mike", "November"];

/// Words, and what the pointer did to them.
#[derive(Default)]
struct Words {
    /// The part of the height that is a picker: a wheel turned over it changes its value. The rest is a list.
    picker: (f32, f32),
    value: f64,
    offset: f64,
    wheels: u32,
    from: (f32, f32),
    knob: f32,
    most: f32,
    downs: u32,
    taps: u32,
    h: f32,
}

impl Page for Words {
    fn draw(&self, s: &mut Scene, (w, h): (f32, f32), _: f64) {
        for (i, t) in WORDS.iter().enumerate() {
            let y = 120.0 + i as f32 * 60.0;
            let y = y - if (self.picker.0 * h..self.picker.1 * h).contains(&y) { self.value } else { self.offset } as f32;
            if (60.0..h - 40.0).contains(&y) {
                s.centred(w * 0.3, y, 18.0, Rgb(0, 0, 0), false, t);
            }
        }
    }
    fn tap(&mut self, _: Option<u32>, _: (f32, f32), _: f64) {
        self.taps += 1;
    }
    fn down(&mut self, p: (f32, f32), _: f64) {
        self.from = p;
        self.downs += 1;
    }
    fn drag(&mut self, p: (f32, f32), _: f64) {
        self.knob = p.0 - self.from.0;
        self.most = self.most.max(self.knob.abs());
    }
    fn wheel(&mut self, p: (f32, f32), down: f64, _: f64, _: f64) {
        self.wheels += 1;
        if (self.picker.0 * self.h..self.picker.1 * self.h).contains(&p.1) {
            self.value += down;
        } else {
            self.offset = (self.offset + down).clamp(0.0, 400.0);
        }
    }
}

fn rig_of(model: Model, picker: (f32, f32)) -> Rig {
    let r = rig_on(model);
    r.sim.ui(|u| {
        let h = u.size().1;
        u.show(Words { picker, h, ..Words::default() });
    });
    r
}

/// By `pt` to the right, from the same place each time, and never near the other side: rows carry out their action there.
fn drag(r: &Rig, pt: f32) -> BatchResult {
    let v = r.screen(json!({ "force": true })).unwrap().0;
    let k = v.width as f32 / r.sim.ui(|u| u.size().0);
    let (x, y) = (v.width as f32 * 0.15, v.height as f32 * 0.6);
    r.batch(json!([{ "do": "drag", "from": { "at": [x, y] }, "to": { "at": [x + pt * k, y] } }])).0
}

/// On a list, beside a picker in the middle, and on one that fills the screen.
#[test]
fn an_unproven_short_drag_is_refused_and_nothing_moves() {
    for (model, picker) in [(Model::SE, (0.0, 0.0)), (Model::PRO, (0.3, 0.7)), (Model::PLUS, (0.0, 1.0))] {
        for mice in [true, false] {
            let r = rig_of(model, picker);
            r.sim.take_mice(mice);
            for pt in [0.0, 14.0, 40.0, 140.0] {
                let f = drag(&r, pt).failed.unwrap_or_else(|| panic!("{pt} went through"));
                assert!(f.error.code == Code::BadRequest && !f.sent && !f.error.retryable, "{f:?}");
                assert!(f.error.detail.contains("scroll") && f.error.detail.contains("150"), "{f:?}");
            }
            r.sim.ui(|u| {
                let p = u.page::<Words>();
                assert_eq!((p.wheels, p.downs, p.taps, p.value, p.offset), (0, 0, 0, 0.0, 0.0), "{model:?} {picker:?}");
            });
        }
    }
}

#[test]
fn after_a_scroll_that_moved_something_short_drags_are_exact() {
    for model in Model::ALL {
        let r = rig_of(model, (0.0, 0.0));
        r.good(json!([{ "do": "scroll", "direction": "down", "amount": 0.2 }]));
        let wheels = r.sim.ui(|u| u.page::<Words>().wheels);
        for pt in [40.0, 14.0, 140.0] {
            r.sim.ui(|u| u.page::<Words>().most = 0.0);
            let b = drag(&r, pt);
            assert!(b.ok && b.notes.is_empty(), "{b:?}");
            r.sim.ui(|u| {
                let p = u.page::<Words>();
                assert!((p.knob - pt).abs() < 1.5 && p.most < pt + 1.5, "{model:?} {pt}: {} {}", p.knob, p.most);
                assert_eq!((p.wheels, p.taps), (wheels, 0));
            });
        }
    }
}

/// A long way needs no proof, and is none.
#[test]
fn a_long_drag_goes_and_proves_nothing() {
    let r = rig_of(Model::PLUS, (0.0, 1.0));
    assert!(drag(&r, 200.0).ok);
    r.sim.ui(|u| assert_eq!((u.page::<Words>().downs, u.page::<Words>().wheels), (1, 0)));
    assert_eq!(drag(&r, 40.0).failed.unwrap().error.code, Code::BadRequest);
}
