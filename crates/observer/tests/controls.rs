//! Wheels, sliders, menus and rows on a simulated phone. What counts is what the page itself has at the end: an action may fail,
//! but never say that it worked when it did not.

mod common;
mod pages;

use common::*;
use pages::*;
use proto::*;
use serde_json::{Value, json};
use testkit::{Model, Rng};

/// A phone with this page in front.
fn on(page: impl testkit::Page) -> Rig {
    let r = rig();
    r.sim.ui(|u| u.show(page));
    r.screen(json!({ "force": true })).unwrap();
    r
}

/// Points of the phone to pixels of the image that the agent has.
fn px(x: f32, y: f32) -> [f32; 2] {
    let k = 1280.0 / Model::PLUS.h;
    [x * k, y * k]
}

fn step(r: &Rig, a: Value) -> BatchResult {
    let (b, answer) = r.batch(json!([a]));
    // CONTROLS_DUMP=folder: what the simulated phone showed after a step that failed
    if let (Ok(d), false) = (std::env::var("CONTROLS_DUMP"), b.ok) {
        let n = std::thread::current().name().unwrap_or("x").to_owned();
        answer.images.iter().for_each(|i| std::fs::write(format!("{d}/{n}-{:x}.jpg", r.sim.inputs()), &i.data).unwrap());
    }
    b
}

fn code(b: &BatchResult) -> Option<(Code, bool)> {
    b.failed.as_ref().map(|f| (f.error.code, f.sent))
}

fn pick(r: &Rig, column: usize, more: Value) -> BatchResult {
    let (x, y) = r.sim.ui(|u| {
        let p = u.page::<Wheels>();
        (p.x(column, 428.0), p.mid)
    });
    let mut a = json!({ "do": "pick", "at": px(x, y) });
    a.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    step(r, a)
}

fn said(r: &Rig) -> String {
    r.sim.ui(|u| u.page::<Wheels>().said())
}

fn time(hour: usize, minute: usize, half: usize) -> Wheels {
    Wheels::new(vec![Column::new(1..=12, hour - 1, true), Column::new((0..60).map(|m| format!("{m:02}")), minute, true), Column::new(["AM", "PM"], half, false)])
}

#[test]
fn a_wheel_goes_to_its_value_from_any_start() {
    let mut rng = Rng::new(7);
    let r = on(time(9, 41, 0));
    for _ in 0..12 {
        let (h, m) = (1 + (rng.unit() * 12.0) as usize, (rng.unit() * 60.0) as usize);
        let b = pick(&r, 0, json!({ "value": h.to_string() }));
        assert!(b.ok, "hour {h}: {b:?}, {}", said(&r));
        let b = pick(&r, 1, json!({ "value": m.to_string() }));
        assert!(b.ok, "minute {m}: {b:?}, {}", said(&r));
        assert_eq!(said(&r), format!("{h} {m:02} AM"), "{b:?}");
    }
    assert!(pick(&r, 2, json!({ "value": "pm" })).ok);
    assert!(said(&r).ends_with("PM"));
    assert_eq!(r.sim.ui(|u| u.page::<Wheels>().pads), 0, "the middle was never tapped");
}

#[test]
fn the_same_again_does_nothing() {
    let r = on(time(9, 41, 0));
    let n = r.sim.inputs();
    let b = pick(&r, 1, json!({ "value": "41" }));
    assert!(b.ok && b.notes.iter().any(|n| n.contains("already")), "{b:?}");
    assert!(r.sim.ui(|u| u.page::<Wheels>().chosen.is_empty()));
    // only the pointer going out of the way
    assert!(r.sim.inputs() <= n + 1);
}

#[test]
fn a_lone_zero_is_known_by_its_neighbours() {
    let r = on(Wheels::new(vec![Column::new(0..24, 5, true), Column::new(0..60, 30, true)]));
    for want in ["0", "23", "1", "0"] {
        let b = pick(&r, 0, json!({ "value": want }));
        assert!(b.ok, "{want}: {b:?}, {}", said(&r));
        assert_eq!(said(&r), format!("{want} 30"));
    }
}

#[test]
fn what_is_not_on_the_wheel_is_never_done() {
    let r = on(Wheels::new(vec![Column::new((0..60).step_by(5).map(|m| format!("{m:02}")), 3, true)]));
    let b = pick(&r, 0, json!({ "value": "7" }));
    assert_eq!(code(&b), Some((Code::TargetNotFound, false)), "{b:?}");
    assert_eq!((said(&r).as_str(), b.failed.unwrap().error.closest), ("15", vec!["5".to_string(), "10".into()]));
    let months = ["Januar", "Februar", "März", "April", "Mai", "Juni", "Juli", "August", "September", "Oktober", "November", "Dezember"];
    for endless in [true, false] {
        let r = on(Wheels::new(vec![Column::new(months, 2, endless), Column::new(2000..=2050, 27, false)]));
        let b = pick(&r, 0, json!({ "value": "June" }));
        assert_eq!(code(&b), Some((Code::TargetNotFound, true)), "{b:?}");
        assert!(b.failed.unwrap().error.closest.contains(&"Juni".into()));
        let b = pick(&r, 0, json!({ "value": "Juni" }));
        assert!(b.ok && said(&r) == "Juni 2027", "{b:?}");
    }
}

/// Two hundred in no order, most of them with a digit. A stroke that runs on hides rows from whoever only looks at rest.
#[test]
fn a_word_far_away_on_a_long_wheel_is_reached_in_one_call() {
    let fruit = ["Apple", "Fig", "Kiwi", "Lemon", "Mango", "Melon", "Olive", "Peach", "Pear", "Plum", "Quince", "Tangerine", "Cherry", "Date", "Grape", "Guava", "Lime", "Lychee", "Papaya", "Raspberry"];
    let mut all: Vec<String> = (0..200).map(|i| if i < 20 { fruit[i].into() } else { format!("{} {}", fruit[i % 20], i / 20) }).collect();
    let mut dice = Rng::new(5);
    for i in (1..all.len()).rev() {
        all.swap(i, (dice.between(0.0, i as f64 + 0.999) as usize).min(i));
    }
    std::thread::scope(|s| {
        for (from, to, runs_on) in [(20, 110, None), (60, 5, None), (30, 100, Some(3)), (150, 90, Some(4))] {
            let all = all.clone();
            s.spawn(move || {
                let want = all[to].clone();
                let r = on(Wheels::new(vec![Column::new(all, from, false)]).runs_on(runs_on));
                let t = std::time::Instant::now();
                let b = pick(&r, 0, json!({ "value": want }));
                let n = r.sim.ui(|u| u.page::<Wheels>().strokes);
                println!("{from} to {to}: {} strokes, {:.1} s, {:?}", n, t.elapsed().as_secs_f32(), b.notes);
                assert!(b.ok && said(&r) == want, "{from} to {to}, {runs_on:?}: at {}, {n} strokes, {b:?}", said(&r));
            });
        }
    });
}

/// It rests at the value first, and goes back only then.
/// The reader drops the digit behind the word, as on a real iPhone. The value it gives is another one, or could be.
#[test]
fn a_value_that_was_not_read_whole_is_never_done() {
    let fruit = ["Fig 4", "Plum 3", "Orange 2", "Tangerine 5", "Quince 2", "Lemon 4", "Tangerine", "Cherry 3"];
    let short = |fruit: &[&str], from| {
        let r = rig();
        // before the first picture: what was read of one is kept
        r.sim.reads_short("Tangerine 5", "5");
        r.sim.ui(|u| u.show(Wheels::new(vec![Column::new(fruit, from, false)])));
        r.screen(json!({ "force": true })).unwrap();
        r
    };
    let row = |r: &Rig| r.sim.ui(|u| u.page::<Wheels>().columns[0].at);
    // with the other one on the wheel, too, it may be found: at its own row, and nowhere else
    for from in [0, 3, 7] {
        let r = short(&fruit, from);
        let b = pick(&r, 0, json!({ "value": "Tangerine" }));
        assert!(!b.ok || row(&r) == 6.0, "from {from}: it stands at row {}, {b:?}", row(&r));
    }
    // here only the one is there whose digit is dropped
    let without: Vec<&str> = fruit.iter().map(|f| if *f == "Tangerine" { "Mango" } else { *f }).collect();
    let wheel = |from| short(&fruit, from);
    for want in ["Tangerine", "Tangerine 5"] {
        for from in [0, 3, 7] {
            let r = short(&without, from);
            let b = pick(&r, 0, json!({ "value": want }));
            assert!(!b.ok, "{want} from {from}: it stands at {}, {b:?}", said(&r));
            let detail = b.failed.unwrap().error.detail;
            assert!(detail.contains("'Tangerine'") && detail.contains("more is written"), "{detail}");
        }
    }
    // read whole, the two are told apart
    for (want, from) in [("Tangerine", 3), ("Tangerine", 0), ("Tangerine 5", 0), ("Tangerine 5", 6)] {
        let r = on(Wheels::new(vec![Column::new(fruit, from, false)]));
        let b = pick(&r, 0, json!({ "value": want }));
        assert!(b.ok && said(&r) == want, "{want} from {from}: it stands at {}, {b:?}", said(&r));
    }
    // it is no obstacle on the way to another one, and what is read whole is done
    for (want, from) in [("Quince 2", 0), ("Fig 4", 5), ("Tangerine", 7), ("Orange 2", 0)] {
        let r = wheel(from);
        let b = pick(&r, 0, json!({ "value": want }));
        assert!(b.ok && said(&r) == want, "{want} from {from}: {b:?}");
    }
}

#[test]
fn a_wheel_that_springs_back_is_no_success() {
    let r = on(Wheels::new(vec![Column::new(1..=31, 10, false).allow(5..=20)]));
    let b = pick(&r, 0, json!({ "value": "28" }));
    assert!(!b.ok, "{b:?}");
    assert_eq!(said(&r), "21");
    let f = b.failed.unwrap();
    assert!(f.sent && !f.error.retryable && f.error.detail.contains("21"), "{f:?}");
}

#[test]
fn a_change_in_another_wheel_is_told() {
    let mut w = Wheels::new(vec![Column::new(["January", "February", "March", "April"], 0, false), Column::new(1..=31, 30, false), Column::new(2000..=2050, 27, false)]);
    w.months = true;
    let r = on(w);
    let b = pick(&r, 0, json!({ "value": "February" }));
    assert!(b.ok, "{b:?}");
    assert_eq!(said(&r), "February 28 2027");
    assert!(b.notes.iter().any(|n| n.contains("'31' to '28'")), "{:?}", b.notes);
}

#[test]
fn by_rows_where_they_can_be_seen_and_not_where_they_can_not() {
    let r = on(Wheels::new(vec![Column::new(1..=9, 4, false)]));
    for (by, want) in [(-1, "4"), (3, "7"), (-5, "2")] {
        let b = pick(&r, 0, json!({ "by": by }));
        assert!(b.ok && said(&r) == want, "{by}: {b:?}, {}", said(&r));
    }
    let b = pick(&r, 0, json!({ "by": -4 }));
    assert!(!b.ok && said(&r) == "1", "{b:?}");
    let mut w = Wheels::new(vec![Column::new(1..=9, 4, false)]);
    w.mute = true;
    let r = on(w);
    let b = pick(&r, 0, json!({ "by": 2 }));
    assert!(matches!(code(&b), Some((Code::NotConfirmed, true) | (Code::TargetNotFound, false))), "{b:?}");
    let b = pick(&r, 0, json!({ "value": "3" }));
    assert!(matches!(code(&b), Some((Code::TargetNotFound, false))), "{b:?}");
}

/// Then the first part of each stroke is swallowed, and a short one is a tap where it began.
#[test]
fn without_the_mice_nothing_false_is_said() {
    let r = on(time(9, 41, 0));
    r.sim.take_mice(false);
    let b = pick(&r, 1, json!({ "value": "44" }));
    assert_eq!(b.ok, said(&r) == "9 44 AM", "{b:?} {}", said(&r));
    assert_eq!(r.sim.ui(|u| u.page::<Wheels>().pads), 0);
    let r = on(SliderPage::new(Kind::Plain, 30.0));
    r.sim.take_mice(false);
    let b = slide(&r, json!({ "share": 45 }));
    assert_eq!(b.ok, (value(&r) - 45.0).abs() < 1.5, "{b:?} {}", value(&r));
}

#[test]
fn no_wheel_no_touch() {
    let r = on(Rows::new(0, 1));
    let n = r.sim.ui(|u| u.touches);
    let b = step(&r, json!({ "do": "pick", "at": px(100.0, 300.0), "value": "Eggs" }));
    assert_eq!(code(&b), Some((Code::TargetNotFound, false)), "{b:?}");
    assert_eq!(r.sim.ui(|u| u.touches), n);
}

fn slide(r: &Rig, more: Value) -> BatchResult {
    let k = r.sim.ui(|u| u.page::<SliderPage>().knob());
    let mut a = json!({ "do": "set_slider", "at": px(k.0, k.1) });
    a.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    step(r, a)
}

fn value(r: &Rig) -> f32 {
    r.sim.ui(|u| u.page::<SliderPage>().value)
}

#[test]
fn a_slider_stops_at_its_share_and_never_goes_past_it() {
    for (kind, upright) in [(Kind::Plain, false), (Kind::Plain, true), (Kind::Pan, false)] {
        let mut p = SliderPage::new(kind, 30.0);
        p.upright = upright;
        let r = on(p);
        // small ways too, that a slider built on a pan keeps to itself at first
        for want in [70.0, 72.0, 71.0, 20.0, 100.0, 0.0, 50.0] {
            let was = value(&r);
            r.sim.ui(|u| u.page::<SliderPage>().reached = (was, was));
            let b = slide(&r, json!({ "share": want }));
            let (v, (low, high)) = (value(&r), r.sim.ui(|u| u.page::<SliderPage>().reached));
            assert!(b.ok, "{kind:?} {upright} {was} to {want}: {b:?}, {v}");
            assert!((v - want).abs() < 1.2, "{kind:?} {want}: {v}");
            assert!(low >= want.min(was) - 1.2 && high <= want.max(was) + 1.2, "{was} to {want} by {low} to {high}");
        }
        assert_eq!((value(&r), r.sim.ui(|u| u.page::<SliderPage>().taps)).1, 0);
    }
}

#[test]
fn sliders_with_a_will_of_their_own() {
    let r = on(SliderPage::new(Kind::Steps(25.0), 25.0));
    let b = slide(&r, json!({ "share": 70 }));
    assert!(b.ok && value(&r) == 75.0 && b.notes.iter().any(|n| n.contains("75")), "{b:?} {}", value(&r));
    // no step is so near, and nothing moved: that is no "nearest place"
    let b = slide(&r, json!({ "share": 78 }));
    assert!(!b.ok && value(&r) == 75.0, "{b:?} {}", value(&r));
    let r = on(SliderPage::new(Kind::Jumps(9.0), 20.0));
    let b = slide(&r, json!({ "share": 60 }));
    assert_eq!(code(&b), Some((Code::NotConfirmed, true)), "{b:?} {}", value(&r));
    let r = on(SliderPage::new(Kind::Plays, 20.0));
    let b = slide(&r, json!({ "share": 60 }));
    assert_eq!(code(&b).map(|c| c.1), Some(false), "{b:?}");
    for kind in [Kind::Off, Kind::Slides] {
        let r = on(SliderPage::new(kind, 20.0));
        let b = slide(&r, json!({ "share": 60 }));
        assert!(!b.ok && value(&r) == 20.0, "{kind:?} {b:?}");
        assert_eq!(r.sim.ui(|u| u.page::<SliderPage>().taps), 0, "{kind:?}");
    }
}

#[test]
fn a_slider_goes_on_until_the_app_shows_the_value() {
    let mut p = SliderPage::new(Kind::Plain, 20.0);
    p.shown = Some(|v| format!("{:.0} min", v * v / 100.0));
    let r = on(p);
    let b = slide(&r, json!({ "share": 50, "until": { "text": "64 min" } }));
    assert!(b.ok, "{b:?} {}", value(&r));
    assert_eq!((value(&r) * value(&r) / 100.0).round(), 64.0);
    let was = value(&r);
    let b = slide(&r, json!({ "share": 50, "until": { "text": "never" } }));
    assert!(!b.ok && (value(&r) - was).abs() < 1.0, "back to where it was: {b:?} {was} {}", value(&r));
}

fn choose(r: &Rig, more: Value) -> BatchResult {
    let mut a = json!({ "do": "choose", "text": "Sort" });
    a.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    step(r, a)
}

#[test]
fn an_entry_is_the_one_in_the_menu() {
    for hold in [false, true] {
        let mut m = Menu::new(&["Size", "Date", "Kind"]);
        (m.hold, m.late) = (hold, 0.8);
        let r = on(m);
        let b = choose(&r, json!({ "path": ["Date"], "hold": hold }));
        assert!(b.ok, "{hold} {b:?}");
        r.sim.ui(|u| {
            let p = u.page::<Menu>();
            assert_eq!((p.chosen.clone(), p.page_taps, p.is_open()), (vec!["Date".to_string()], 0, false));
        });
    }
}

#[test]
fn a_menu_without_the_entry_is_shut_again() {
    let r = on(Menu::new(&["Size", "Kind", "Newest"]));
    // on the page behind it, not in the menu
    let b = choose(&r, json!({ "path": ["Date"] }));
    assert_eq!(code(&b).map(|c| c.0), Some(Code::TargetNotFound), "{b:?}");
    assert!(b.failed.unwrap().error.closest.contains(&"Kind".into()));
    r.sim.ui(|u| {
        let p = u.page::<Menu>();
        assert!(p.chosen.is_empty() && p.page_taps == 0 && !p.is_open());
    });
}

#[test]
fn menus_that_lead_on_or_do_not_answer() {
    let mut m = Menu::new(&["Size", "More", "Kind"]);
    m.sub = Some((1, vec!["Weight", "Colour"]));
    let r = on(m);
    let b = choose(&r, json!({ "path": ["More", "Colour"] }));
    assert!(b.ok && r.sim.ui(|u| u.page::<Menu>().chosen.clone()) == ["Colour"], "{b:?}");
    let mut m = Menu::new(&["Size", "Date"]);
    m.stiff = true;
    let r = on(m);
    let b = choose(&r, json!({ "path": ["Date"] }));
    assert_eq!(code(&b), Some((Code::NotConfirmed, true)), "{b:?}");
}

#[test]
fn a_row_opens_and_nothing_behind_it_runs() {
    let r = on(Rows::new(1, 1));
    r.sim.take_mice(false);
    let b = step(&r, json!({ "do": "reveal", "text": "Eggs", "side": "right" }));
    assert!(!b.ok && b.failed.as_ref().unwrap().error.detail.contains("mouse"), "a dead wheel says nothing about the row: {b:?}");
    for (side, left, right) in [("right", 0, 1), ("right", 2, 4), ("left", 1, 0), ("left", 3, 0)] {
        for row in ["Milk", "Eggs", "Beans"] {
            let r = on(Rows::new(left, right));
            let b = step(&r, json!({ "do": "reveal", "text": row, "side": side }));
            assert!(b.ok, "{side} {row} {b:?}");
            let (open, ran, taps) = r.sim.ui(|u| {
                let p = u.page::<Rows>();
                (p.open(), p.ran.clone(), p.taps.clone())
            });
            assert!(open.is_some_and(|o| o.0 == row && (o.1 < 0.0) == (side == "right")), "{open:?}");
            assert!(ran.is_empty() && taps.is_empty());
        }
    }
    let r = on(Rows::new(1, 0));
    let b = step(&r, json!({ "do": "reveal", "text": "Eggs", "side": "right" }));
    let (open, taps) = r.sim.ui(|u| (u.page::<Rows>().open(), u.page::<Rows>().taps.clone()));
    assert!(!b.ok && open.is_none() && taps.is_empty(), "the row was opened: {b:?}");
}

/// Delete lies behind each row, and a finger that ends at the side of the screen would do it.
#[test]
fn a_swipe_on_a_row_runs_nothing_behind_it() {
    for way in ["left", "right"] {
        let r = on(Rows::new(1, 1));
        let b = step(&r, json!({ "do": "swipe", "direction": way, "from": { "text": "Eggs" } }));
        assert!(b.ok, "{b:?}");
        let (open, ran) = r.sim.ui(|u| (u.page::<Rows>().open(), u.page::<Rows>().ran.clone()));
        assert!(ran.is_empty() && open.is_some_and(|o| o.0 == "Eggs"), "{way}: {open:?} {ran:?}");
    }
}

/// The list takes a finger that only goes sideways for a tap there.
#[test]
fn a_swipe_on_a_row_with_nothing_behind_it_is_no_tap() {
    for way in ["left", "right"] {
        for row in ["Milk", "Beans"] {
            let r = on(Rows::new(0, 0));
            let b = step(&r, json!({ "do": "swipe", "direction": way, "from": { "text": row } }));
            assert!(b.ok, "{b:?}");
            assert!(r.sim.ui(|u| u.page::<Rows>().taps.is_empty()), "{way} {row}");
        }
    }
}

/// The dip can push the list along. A bit is nothing, much is told, and nothing more is sent.
#[test]
fn a_list_that_moves_with_the_swipe_is_reported() {
    for (push, ok) in [(10.0, true), (138.0, false)] {
        let mut p = Rows::new(0, 0);
        p.push = push;
        let r = on(p);
        let (b, _) = r.batch(json!([{ "do": "swipe", "direction": "left", "from": { "text": "Oats" } }, { "do": "tap", "text": "Rice" }]));
        assert_eq!(b.ok, ok, "{push}: {b:?}");
        if !ok {
            let f = b.failed.unwrap();
            assert!(f.index == 0 && f.error.detail.contains("moved by about 1"), "{f:?}");
            assert!(r.sim.ui(|u| u.page::<Rows>().taps.is_empty()));
        }
    }
}

#[test]
fn a_row_is_lifted_carried_and_looked_for() {
    let list = || {
        let mut p = Rows::new(0, 0);
        p.lifts = true;
        p
    };
    let carry = |r: &Rig, a: &str, b: &str| step(r, json!({ "do": "drag", "from": { "text": a }, "to": { "text": b }, "lift": true }));
    let rows = |r: &Rig| r.sim.ui(|u| u.page::<Rows>().rows.clone());
    let r = on(list());
    let b = carry(&r, "Eggs", "Rice");
    assert!(b.ok, "{b:?}");
    assert_eq!(rows(&r)[..5], ["Milk", "Bread", "Salt", "Rice", "Eggs"]);
    let was = rows(&r);
    let mut p = list();
    p.refuses = true;
    let r = on(p);
    let b = carry(&r, "Eggs", "Rice");
    assert!(!b.ok, "it was put back: {b:?}");
    let mut p = list();
    p.menu = true;
    let r = on(p);
    let b = carry(&r, "Eggs", "Rice");
    assert!(!b.ok && b.failed.as_ref().unwrap().error.detail.contains("menu"), "{b:?}");
    let r = on(Rows::new(0, 0));
    let b = carry(&r, "Eggs", "Rice");
    assert!(!b.ok && rows(&r) != was, "nothing lifts here: {b:?}");
    assert_eq!(rows(&r)[2], "Eggs");
}

#[test]
fn a_path_is_drawn_and_a_zoom_begins_with_a_tap() {
    let r = on(Paper::default());
    let via = [px(60.0, 500.0), px(200.0, 300.0)];
    let b = step(&r, json!({ "do": "drag", "from": { "text": "Start" }, "to": { "text": "Finish" }, "via": via, "confirm": true }));
    assert!(b.ok, "{b:?}");
    r.sim.ui(|u| {
        let p = u.page::<Paper>();
        assert_eq!((p.taps, p.strokes.len()), (0, 1));
        for (x, y) in [(60.0, 500.0), (200.0, 300.0)] {
            assert!(p.strokes[0].iter().any(|q| (q.0 - x).hypot(q.1 - y) < 8.0), "{x},{y}");
        }
    });
    let b = step(&r, json!({ "do": "drag", "from": { "at": px(200.0, 400.0) }, "to": { "at": px(200.0, 470.0) }, "after_tap": true }));
    assert!(b.ok, "{b:?}");
    r.sim.ui(|u| {
        let p = u.page::<Paper>();
        assert_eq!((p.taps, p.zooms, p.strokes.len()), (1, 1, 2));
    });
    let b = step(&r, json!({ "do": "drag", "from": { "text": "Start" }, "to": { "text": "Finish" }, "via": [px(900.0, 1.0)] }));
    assert_eq!(code(&b).map(|c| c.1), Some(false), "{b:?}");
}

/// Something else before it: how the phone is turned is asked only when most of the picture has changed, as it does by turning.
struct Night;

impl testkit::Page for Night {
    fn draw(&self, s: &mut testkit::Scene, (w, h): (f32, f32), _: f64) {
        s.fill(testkit::Rect::new(0.0, 0.0, w, h), 0.0, testkit::Rgb(20, 20, 30));
    }
}

/// iOS cuts off the far part of an app that turned since Bluetooth connected, and with a finger down nobody can connect again.
#[test]
fn a_finger_that_goes_to_the_far_part_of_a_turned_app_connects_before_it_goes_down() {
    // the picture stays upright, and what it shows lies on its side
    let turned = |show: &dyn Fn(&Rig)| {
        let r = on(Night);
        r.sim.ui(|u| u.says_turned = 3);
        show(&r);
        // the pictures are a moment behind: a place chosen on the one from before is refused, and rightly
        assert!(eventually(|| r.screen(json!({ "force": true })).unwrap().0.note.is_some_and(|n| n.contains("on its side"))));
        assert_eq!(r.pc.renewed(), 0);
        r
    };
    // from the near part to the far one
    let mut p = SliderPage::new(Kind::Plain, 95.0);
    p.upright = true;
    let p = std::cell::Cell::new(Some(p));
    let r = turned(&|r| r.sim.ui(|u| u.show(p.take().unwrap())));
    let b = slide(&r, json!({ "share": 10 }));
    assert!(b.ok && (value(&r) - 10.0).abs() < 1.2, "{b:?}, {}", value(&r));
    assert_eq!(r.pc.renewed(), 1);

    let r = turned(&|r| r.sim.ui(|u| u.show(Paper::default())));
    let b = step(&r, json!({ "do": "drag", "from": { "at": px(60.0, 210.0) }, "to": { "at": px(300.0, 610.0) }, "via": [px(200.0, 350.0)], "confirm": true }));
    let end = r.sim.ui(|u| u.page::<Paper>().strokes.last().and_then(|s| s.last().copied()));
    assert!(b.ok && end.is_some_and(|p| (p.0 - 300.0).abs() < 3.0 && (p.1 - 610.0).abs() < 3.0), "{b:?}, {end:?}");
    assert_eq!(r.pc.renewed(), 1);

    // text on its side is not read, so a wheel needs a picture that turned, too
    let r = on(Night);
    r.sim.ui(|u| {
        let mut p = time(9, 41, 0);
        p.mid = 214.0;
        u.show(p);
        u.rotation = 3;
    });
    r.good(json!([{ "do": "wait_for", "text": "AM", "timeout_ms": 20000 }]));
    let v = r.screen(json!({ "force": true })).unwrap().0;
    assert!(v.width > v.height);
    let k = 1280.0 / Model::PLUS.h;
    let (w, _) = r.sim.ui(|u| u.size());
    let b = step(&r, json!({ "do": "pick", "at": [w * 5.0 / 6.0 * k, 214.0 * k], "value": "PM" }));
    assert!(b.ok && said(&r) == "9 41 PM", "{b:?}, {}", said(&r));
    assert_eq!((r.pc.renewed(), r.sim.ui(|u| u.page::<Wheels>().pads)), (1, 0));
}
