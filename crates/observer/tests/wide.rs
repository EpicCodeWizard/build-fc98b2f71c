//! Ordinary pages that a tap opens and that have edges where the cards of the app switcher end: one across near the top, and a wide button
//! near the bottom. The step that opened them goes on.

mod common;

use common::*;
use serde_json::json;
use testkit::{Model, Page, Rect, Rgb, Scene};

const PAGE: Rgb = Rgb(242, 242, 247);
const WHITE: Rgb = Rgb(255, 255, 255);
const INK: Rgb = Rgb(0, 0, 0);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Top {
    Film,
    Picture,
    Header,
}

struct Opens {
    top: Top,
    /// The width of the button at the bottom, of all of it.
    wide: f32,
    open: bool,
}

impl Page for Opens {
    fn draw(&self, s: &mut Scene, (w, h): (f32, f32), now: f64) {
        // dark before the tap: only where most of the screen changes is the app switcher looked for
        s.fill(Rect::new(0.0, 0.0, w, h), 0.0, if self.open { PAGE } else { Rgb(40, 40, 60) });
        if !self.open {
            let r = Rect::new(40.0, h * 0.4, 120.0, 50.0);
            s.fill(r, 10.0, WHITE);
            s.centred(100.0, h * 0.4 + 32.0, 20.0, INK, false, "Open");
            return s.hit(r, 1);
        }
        match self.top {
            Top::Header => s.fill(Rect::new(0.0, 0.0, w, h * 0.151), 0.0, Rgb(30, 90, 200)),
            top => {
                for i in 0..15 {
                    let t = if top == Top::Film { now * (700.0 + 37.0 * i as f64) } else { 0.0 };
                    let v = ((t as u32 + i * 61) % 200) as u8;
                    s.fill(Rect::new(0.0, h * (0.151 + i as f32 * 0.0389), w, h * 0.0389), 0.0, Rgb(v, v, v));
                }
            }
        }
        let r = Rect::new(w * (1.0 - self.wide) / 2.0, h * 0.75, w * self.wide, h * 0.054);
        s.fill(r, 10.0, WHITE);
        s.centred(w / 2.0, h * 0.75 + 32.0, 20.0, INK, false, "Continue");
        s.hit(r, 2);
    }
    fn tap(&mut self, hit: Option<u32>, _: (f32, f32), _: f64) {
        self.open |= hit == Some(1);
    }
    fn busy(&self, _: f64) -> bool {
        self.open && self.top == Top::Film
    }
}

#[test]
fn a_page_with_a_wide_button_is_no_app_switcher() {
    let mut stopped = Vec::new();
    for model in [Model::PLUS, Model::SE] {
        for top in [Top::Film, Top::Picture, Top::Header] {
            for wide in [0.5, 0.813, 0.92] {
                let r = rig_on(model);
                r.sim.ui(|u| u.show(Opens { top, wide, open: false }));
                r.good(json!([{ "do": "wait_for", "stable": true }]));
                let a = r.call(batch(json!([{ "do": "tap", "text": "Open" }, { "do": "wait_for", "text": "Continue" }]), "image"));
                assert!(r.sim.ui(|u| u.page::<Opens>().open), "{top:?} {wide}: never opened");
                let said = a.map_or_else(|e| format!("{e:?}"), |a| if a.body["ok"] == true { String::new() } else { a.body.to_string() });
                let what = format!("{} points high, {top:?}, button {wide}", model.h);
                println!("WIDE {what}: {}", if said.is_empty() { "goes on" } else { &said });
                if !said.is_empty() {
                    stopped.push(what);
                }
            }
        }
    }
    assert!(stopped.is_empty(), "stopped: {stopped:#?}");
}
