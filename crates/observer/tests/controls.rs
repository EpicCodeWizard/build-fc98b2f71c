//! Wheels, sliders, menus and rows on a simulated phone. What counts is what the page itself has at the end: an action may fail,
//! but never say that it worked when it did not.

mod common;
mod pages;

use common::*;
use pages::*;
use proto::*;
use serde_json::{Value, json};
use testkit::{Fault, Model, Rng};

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

/// The same without a look at the end.
fn pick_blind(r: &Rig, column: usize, more: Value) -> BatchResult {
    let (x, y) = r.sim.ui(|u| {
        let p = u.page::<Wheels>();
        (p.x(column, 428.0), p.mid)
    });
    let mut a = json!({ "do": "pick", "at": px(x, y) });
    a.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    r.batch_observe(json!([a]), "none").0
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

/// The button over any row of the last wheel or beside it, known from before or not. What is told is so, and no other wheel turns.
#[test]
fn under_the_floating_button_a_wheel_goes_to_its_value_or_stays() {
    let wrong = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for known in [true, false] {
            for dark in [false, true] {
                for y in [310.0, 340.0, 356.0, 377.0, 393.0, 409.0, 440.0, 470.0] {
                    let wrong = &wrong;
                    s.spawn(move || {
                        for (column, want) in [(3, "44"), (3, "12"), (2, "31")] {
                            let two = || (0..60).map(|m| format!("{m:02}"));
                            let r = rig();
                            r.sim.ui(|u| {
                                u.dark = dark;
                                u.show(Wheels::new(vec![Column::new(1..=12, 8, true), Column::new(two(), 41, true), Column::new(two(), 27, true), Column::new(two(), 41, true)]));
                                (u.assistive, u.assist_y) = (true, y);
                            });
                            if known {
                                known_button(&r, Some(y));
                            }
                            r.screen(json!({ "force": true })).unwrap();
                            let b = pick(&r, column, json!({ "value": want }));
                            let is = said(&r);
                            let goal = if column == 3 { format!("9 41 27 {want}") } else { format!("9 41 {want} 41") };
                            let told = b.notes.iter().find_map(|n| n.split_once("Wheels: ").map(|t| t.1.to_owned()));
                            // a wheel that couldn't be read is '?'
                            let honest = told.as_ref().is_none_or(|t| t.split('.').next().unwrap().split(' ').zip(is.split(' ')).all(|(a, b)| a == "?" || a == b));
                            let fair = if b.ok { is == goal } else { !known && is == "9 41 27 41" };
                            if !honest || !fair || r.sim.ui(|u| u.page::<Wheels>().pads) != 0 {
                                wrong.lock().unwrap().push(format!("button at {y}, known {known}, dark {dark}, wheel {column} to {want}: at {is}, {b:?}"));
                            }
                        }
                    });
                }
            }
        }
    });
    let wrong = wrong.into_inner().unwrap();
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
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

const LIST: [&str; 16] = ["Beans", "Leek", "Garlic", "Sorrel", "Carrot", "Onion", "Radish", "Thyme", "Endive", "Basil", "Fennel", "Mint", "Turnip", "Chives", "Kale", "Dill"];

/// Rows that differ in a letter, a digit or only in their capitals.
#[test]
fn look_alike_words_are_told_apart() {
    let twins = ["Open", "open", "OPEN", "Shut", "Plum 1", "Plum 11", "Plum", "Plums", "mA", "MA", "Plume", "Ajar"];
    for from in [0, 5, 11] {
        for want in twins {
            let r = on(Wheels::new(vec![Column::new(twins, from, false)]));
            let b = pick(&r, 0, json!({ "value": want }));
            assert!(b.ok && said(&r) == want, "{want} from {from}: at {}, {b:?}", said(&r));
        }
        for want in ["oPEN", "Ma", "Plu", "Plum 2"] {
            let r = on(Wheels::new(vec![Column::new(twins, from, false)]));
            assert!(!pick(&r, 0, json!({ "value": want })).ok, "{want} from {from}: at {}", said(&r));
        }
    }
}

#[test]
fn a_wheel_is_read_in_the_dark_and_in_large_text() {
    for (dark, row) in [(true, 32.0), (false, 46.0), (true, 46.0), (false, 27.0)] {
        for (from, want) in [(2, "Kale"), (14, "Leek")] {
            let r = on(Wheels::new(vec![Column::new(LIST, from, false)]).looks(dark, row));
            let b = pick(&r, 0, json!({ "value": want }));
            assert!(b.ok && said(&r) == want, "dark {dark}, rows of {row}: at {}, {b:?}", said(&r));
        }
        let r = on(time(9, 41, 0).looks(dark, row));
        let b = pick(&r, 1, json!({ "value": "07" }));
        assert!(b.ok && said(&r) == "9 07 AM", "dark {dark}, rows of {row}: at {}, {b:?}", said(&r));
    }
}

/// Two lists beside each other: only the one that was meant turns, and its words are not mixed with the other's.
#[test]
fn of_two_lists_only_one_turns() {
    let mut back = LIST;
    back.reverse();
    for (i, want) in [(0, "Kale"), (1, "Leek"), (0, "Fennel"), (1, "Mint")] {
        let r = on(Wheels::new(vec![Column::new(LIST, 3, false), Column::new(back, 3, false)]));
        let other = |r: &Rig| r.sim.ui(|u| u.page::<Wheels>().columns[1 - i].at);
        let b = pick(&r, i, json!({ "value": want }));
        assert!(b.ok && r.sim.ui(|u| u.page::<Wheels>().columns[i].value().to_owned()) == want && other(&r) == 3.0, "{i} to {want}: {}, {b:?}", said(&r));
    }
}

#[test]
fn a_list_without_an_end_is_gone_round_once() {
    for (from, want) in [(0, "Dill"), (0, "Thyme"), (13, "Garlic")] {
        let r = on(Wheels::new(vec![Column::new(LIST, from, true)]));
        let b = pick(&r, 0, json!({ "value": want }));
        assert!(b.ok && said(&r) == want, "{want} from {from}: at {}, {b:?}", said(&r));
    }
    let r = on(Wheels::new(vec![Column::new(LIST, 4, true)]));
    let b = pick(&r, 0, json!({ "value": "Parsley" }));
    assert!(!b.ok && b.failed.as_ref().unwrap().error.detail.contains("is not on this wheel"), "{b:?}");
    assert!(r.sim.ui(|u| u.page::<Wheels>().strokes) < 12);
}

/// A tap set it going, and it still turns when we come and passes the value that is wanted. That it turns is no news then. After a
/// picture of a wheel at rest it is: nothing is touched, and the answer says why.
#[test]
fn a_wheel_that_still_turns_is_waited_for() {
    for (to, want) in [(15.0, "Thyme"), (15.0, "Dill"), (7.0, "Thyme"), (12.0, "Beans")] {
        let mut p = Wheels::new(vec![Column::new(LIST, 0, false)]);
        p.sets = Some(to);
        let r = on(p);
        let b = r.batch(json!([{ "do": "tap", "at": px(214.0, 660.0) }, { "do": "pick", "at": px(214.0, 420.0), "value": want }])).0;
        std::thread::sleep(std::time::Duration::from_millis(900));
        assert!(b.ok && said(&r) == want, "{want}, on its way to {to}: at {}, {b:?}", said(&r));
        assert!(r.sim.ui(|u| u.page::<Wheels>().sets.is_none()), "the tap turned nothing, so this shows nothing");

        // whether the pick or the first picture of the turning wheel comes first is chance
        let r = on(Wheels::new(vec![Column::new(LIST, 0, false)]));
        r.sim.ui(|u| u.page::<Wheels>().send(0, to));
        let b = pick(&r, 0, json!({ "value": want }));
        std::thread::sleep(std::time::Duration::from_millis(900));
        let (strokes, pads) = r.sim.ui(|u| (u.page::<Wheels>().strokes, u.page::<Wheels>().pads));
        let old = code(&b) == Some((Code::StaleFrame, false)) && strokes + pads == 0;
        assert!(b.ok && said(&r) == want || old, "{want}, sent to {to}: at {}, {strokes} strokes, {b:?}", said(&r));
    }
}

/// The user turns the same wheel meanwhile, or right after it came to rest. A yes has to be true a while later, too.
#[test]
fn a_finger_of_the_user_makes_no_false_yes() {
    for wait in [300, 900, 1500, 2100, 2700, 3300] {
        let r = on(Wheels::new(vec![Column::new(LIST, 1, false)]));
        let (b, stood, done, sent) = std::thread::scope(|s| {
            let t = s.spawn(|| {
                let b = pick(&r, 0, json!({ "value": "Kale" }));
                (b, said(&r), std::time::Instant::now())
            });
            std::thread::sleep(std::time::Duration::from_millis(wait));
            r.sim.ui(|u| u.page::<Wheels>().send(0, 5.0));
            let sent = std::time::Instant::now();
            let (b, stood, done) = t.join().unwrap();
            (b, stood, done, sent)
        });
        // what comes in the very moment of the answer nobody can know
        let late = sent + std::time::Duration::from_millis(400) > done;
        assert!(!b.ok || stood == "Kale" || late, "after {wait} ms: at {stood}, {b:?}");
    }
}

/// Somebody turns it, and it leaves the wanted value while we read that it stands there: that is no "stood already".
#[test]
fn a_value_that_only_passes_did_not_stand_there() {
    let away = |at: usize, p: Wheels, f: fn(&Rig)| {
        // nobody reads ahead, and the title is new since the last look: so `pick` itself has to read
        let r = rig_with(testkit::Config { model: Model::PLUS, ..Default::default() }, observer::Config { early: false, ..quick() });
        r.sim.ui(|u| u.show(p));
        r.screen(json!({ "force": true })).unwrap();
        r.sim.ui(|u| u.page::<Wheels>().tells = true);
        f(&r);
        // no picture at the end, so nothing is read after the answer is found
        let b = pick_blind(&r, 0, json!({ "value": LIST[at] }));
        let met = r.sim.read_meanwhile();
        std::thread::sleep(std::time::Duration::from_millis(900));
        // it may be turned back to the value, but none is told that isn't there
        assert!(!met || !b.notes.iter().any(|n| n.contains("already")) && (!b.ok || said(&r) == LIST[at]), "{}: at {}, {b:?}", LIST[at], said(&r));
        b.failed.map(|f| f.error.detail).unwrap_or_default()
    };
    // it stands there when `pick` looks first, and leaves a little later
    let mut noticed = 0;
    for at in [2, 7, 12] {
        for ms in [250, 400, 550] {
            let mut p = Wheels::new(vec![Column::new(LIST, at, false)]);
            p.leaves_in = ms as f64 / 1000.0;
            noticed += away(at, p, |r| r.sim.while_reading_later(0, |u| u.page::<Wheels>().leaves = true)).contains("The wheel is moving, and not by us") as u32;
        }
    }
    assert!(noticed > 0, "it never left between two looks, so this shows nothing");
    // it leaves while something is read. A clock makes each new picture one to read
    let mut noticed = 0;
    for at in [2, 7, 12] {
        let each: [fn(&Rig); 6] = [
            |r| r.sim.while_reading_later(0, |u| u.page::<Wheels>().send(0, 9.0)),
            |r| r.sim.while_reading_later(1, |u| u.page::<Wheels>().send(0, 9.0)),
            |r| r.sim.while_reading_later(2, |u| u.page::<Wheels>().send(0, 9.0)),
            |r| r.sim.while_reading_later(3, |u| u.page::<Wheels>().send(0, 9.0)),
            |r| r.sim.while_reading_later(4, |u| u.page::<Wheels>().send(0, 9.0)),
            |r| r.sim.while_reading_later(5, |u| u.page::<Wheels>().send(0, 9.0)),
        ];
        for f in each {
            let mut p = Wheels::new(vec![Column::new(LIST, at, false)]);
            p.ticks = true;
            noticed += away(at, p, f).contains("it went on while it was read") as u32;
        }
    }
    assert!(noticed > 0, "it never left while the last look was read, so this shows nothing");
    // row by row, and it rests at each for less than half a second
    for want in &LIST[1..5] {
        let mut p = Wheels::new(vec![Column::new(LIST, 0, false)]);
        p.creeps = true;
        let r = rig();
        r.sim.ui(|u| u.show(p));
        r.screen(json!({ "force": true })).unwrap();
        let b = pick(&r, 0, json!({ "value": want }));
        std::thread::sleep(std::time::Duration::from_millis(900));
        assert!(!b.notes.iter().any(|n| n.contains("already")) || said(&r) == *want, "{want}: at {}, {b:?}", said(&r));
    }
}

/// "1" is one minute and one hour. Which one is meant only the caller knows.
#[test]
fn a_number_that_fits_two_rows_of_a_wheel_turns_nothing() {
    let r = on(Wheels::new(vec![Column::new(["1 min", "5 min", "15 min", "1 hour"], 1, false)]));
    let b = pick(&r, 0, json!({ "value": "1" }));
    assert!(!b.ok && said(&r) == "5 min" && r.sim.ui(|u| u.page::<Wheels>().strokes) == 0, "{b:?} {}", said(&r));
    let f = b.failed.unwrap();
    assert!(!f.sent && f.error.closest.len() == 2, "{f:?}");
}

/// What `expect` needs read is read before the last look at the wheel: a notification that comes meanwhile gets no finger.
#[test]
fn an_expectation_opens_no_gap_before_the_stroke() {
    let mut met = 0;
    for skip in 0..=8 {
        // the finger comes down one row above the middle, where the notification hangs
        let mut p = Wheels::new(vec![Column::new(0..60, 5, false)]);
        (p.mid, p.banner, p.ticks) = (150.0, Some((2.5, "Leek")), true);
        let r = rig_with(testkit::Config { model: Model::PLUS, ..Default::default() }, observer::Config { early: false, ..quick() });
        r.sim.ui(|u| u.show(p));
        r.screen(json!({ "force": true })).unwrap();
        r.sim.ui(|u| u.page::<Wheels>().tells = true);
        // at each of its readings, whichever of them is for `expect`
        r.sim.while_reading_later(skip, |u| u.page::<Wheels>().drops_in = true);
        let b = pick(&r, 0, json!({ "by": -1, "expect": { "text": "Never there" } }));
        met += r.sim.read_meanwhile() as u32;
        let strays = r.sim.ui(|u| u.page::<Wheels>().strays);
        // what is expected never comes, so it is never ok. The wheel is turned once or not at all
        assert!(strays == 0 && ["5", "4"].contains(&said(&r).as_str()), "reading {skip}: {strays} fingers on it, at {}, {b:?}", said(&r));
    }
    assert!(met > 0, "nothing came while it read, so this shows nothing");
}

/// The picture lies on its side with the app, and the wheel is as wide as the phone is high.
#[test]
fn words_in_a_turned_app() {
    for want in ["Kale", "Beans", "Thyme"] {
        let r = on(Night);
        r.sim.ui(|u| {
            let mut p = Wheels::new(vec![Column::new(LIST, 2, false)]);
            p.mid = 214.0;
            u.show(p);
            u.rotation = 3;
        });
        r.good(json!([{ "do": "wait_for", "text": "Garlic", "timeout_ms": 20000 }]));
        let v = r.screen(json!({ "force": true })).unwrap().0;
        assert!(v.width > v.height);
        let k = 1280.0 / Model::PLUS.h;
        let (w, _) = r.sim.ui(|u| u.size());
        let b = step(&r, json!({ "do": "pick", "at": [w / 2.0 * k, 214.0 * k], "value": want }));
        assert!(b.ok && said(&r) == want, "{want}: at {}, {b:?}", said(&r));
        assert_eq!(r.sim.ui(|u| u.page::<Wheels>().pads), 0);
    }
}

/// The keyboard is up from the field before, right under the wheel. Its keys are no rows, and no finger comes down on them.
#[test]
fn the_keyboard_under_a_wheel_changes_nothing() {
    for (from, want) in [(1, "Kale"), (14, "Leek"), (7, "Endive")] {
        let mut p = Wheels::new(vec![Column::new(LIST, from, false)]);
        (p.mid, p.keyboard) = (560.0, true);
        let r = on(p);
        let b = pick(&r, 0, json!({ "value": want }));
        assert!(b.ok && said(&r) == want, "{want} from {from}: at {}, {b:?}", said(&r));
        assert_eq!(r.sim.ui(|u| u.page::<Wheels>().pads), 0);
    }
}

/// A notification comes down over the upper rows, and says the very word. It is no row, and no finger comes down on it.
#[test]
fn a_notification_over_the_wheel_is_no_row_and_is_not_touched() {
    for (from, want) in [(1, "Kale"), (14, "Leek"), (14, "Kale")] {
        let mut p = Wheels::new(vec![Column::new(LIST, from, false)]);
        (p.mid, p.banner) = (170.0, Some((2.5, want)));
        let r = on(p);
        let b = pick(&r, 0, json!({ "value": want }));
        let (at, strays) = (said(&r), r.sim.ui(|u| u.page::<Wheels>().strays));
        assert_eq!(strays, 0, "{want} from {from}: a finger on the notification, {b:?}");
        assert!(!b.ok || at == want, "{want} from {from}: at {at}, {b:?}");
        assert!(eventually(|| !r.sim.held()));
        if !b.ok {
            // once it is gone the same call gets there
            r.sim.ui(|u| u.page::<Wheels>().banner = None);
            r.screen(json!({ "force": true })).unwrap();
            let b = pick(&r, 0, json!({ "value": want }));
            assert!(b.ok && said(&r) == want, "{want} from {from}, again: at {}, {b:?}", said(&r));
        }
    }
}

/// It comes after the last look, while the pointer is on its way to the row under it. Then it is waited for, and the stroke
/// goes to the wheel. One that stays is no reason to press on it.
#[test]
fn a_notification_that_comes_before_the_finger_is_waited_for() {
    for (secs, value) in [(2.5, json!({ "value": "Leek" })), (2.5, json!({ "by": -2 })), (60.0, json!({ "value": "Leek" }))] {
        let mut p = Wheels::new(vec![Column::new(LIST, 3, false)]);
        (p.mid, p.banner) = (170.0, Some((secs, "Leek")));
        let r = on(p);
        r.sim.fault_during(1, std::time::Duration::ZERO, Fault::Change(|u| u.page::<Wheels>().drops_in = true));
        let b = pick(&r, 0, value.clone());
        let (strays, strokes) = r.sim.ui(|u| (u.page::<Wheels>().strays, u.page::<Wheels>().strokes));
        assert_eq!(strays, 0, "{secs} s, {value}: a finger on the notification, {b:?}");
        if secs < 8.0 {
            assert!(b.ok && said(&r) == "Leek", "{secs} s, {value}: at {}, {b:?}", said(&r));
        } else {
            assert!(!b.ok && strokes == 0 && said(&r) == "Sorrel", "{secs} s, {value}: at {}, {strokes} strokes, {b:?}", said(&r));
        }
    }
}

/// The phone tells of a notification that no picture shows yet: no finger comes down up there until it would have gone. A phone
/// that doesn't tell, or a finger that comes down below it, costs no wait.
#[test]
fn a_wheel_at_the_top_waits_after_a_notification() {
    // the finger comes down one row above the middle, or one below
    for (mid, by, shares, waits) in [(170.0, -1, true, true), (170.0, -1, false, false), (170.0, 1, true, false), (420.0, -1, true, false)] {
        let mut p = Wheels::new(vec![Column::new(LIST, 3, false)]);
        p.mid = mid;
        let r = on(p);
        r.sim.share_notifications(shares);
        r.sim.notify(Notification { id: 5, app_id: "com.test.garden".into(), app: "Garden".into(), title: "Ann".into(), subtitle: String::new(), message: "Rain".into(), date: String::new(), category: "other".into(), pre_existing: false, positive: None, negative: None });
        let t = std::time::Instant::now();
        let b = pick(&r, 0, json!({ "by": by }));
        let took = t.elapsed().as_secs_f32();
        assert!(b.ok && said(&r) == if by < 0 { "Garlic" } else { "Carrot" }, "{mid}, {by}, {shares}: at {}, {b:?}", said(&r));
        // a wait ends 8 s after the notification came, however fast or slow the PC is
        assert_eq!(took > 7.9, waits, "{mid}, {by}, {shares}: {took} s");
    }
}

/// What the app itself changes above the wheel is no notification.
#[test]
fn a_title_that_tells_the_value_stops_no_stroke() {
    for columns in [vec![Column::new(LIST, 3, false)], vec![Column::new(LIST, 3, false), Column::new(1..=31, 9, true), Column::new(2000..=2050, 27, false)]] {
        for mid in [170.0, 420.0] {
            let mut p = Wheels::new(columns.clone());
            (p.mid, p.tells) = (mid, true);
            let r = on(p);
            let b = pick(&r, 0, json!({ "value": "Kale" }));
            assert!(b.ok && said(&r).starts_with("Kale"), "{} columns, {mid}: at {}, {b:?}", columns.len(), said(&r));
        }
    }
}

/// The app is slow: the wheel hangs between two rows for a while after the finger left.
#[test]
fn a_slow_page_is_waited_for() {
    for lazy in [0.3, 0.8, 1.5] {
        for (from, want) in [(1, "Kale"), (9, "Leek")] {
            let mut p = Wheels::new(vec![Column::new(LIST, from, false)]);
            p.lazy = lazy;
            let r = on(p);
            let b = pick(&r, 0, json!({ "value": want }));
            std::thread::sleep(std::time::Duration::from_secs_f64(lazy + 0.6));
            assert!(b.ok && said(&r) == want, "{lazy} s, {want} from {from}: at {}, {b:?}", said(&r));
        }
        let mut p = time(9, 41, 0);
        p.lazy = lazy;
        let r = on(p);
        let b = pick(&r, 1, json!({ "value": "07" }));
        std::thread::sleep(std::time::Duration::from_secs_f64(lazy + 0.6));
        assert!(b.ok && said(&r) == "9 07 AM", "{lazy} s: at {}, {b:?}", said(&r));
    }
}

/// The sheet with the wheel closes after the first stroke, and the list under it has the same words. Nothing there is touched.
#[test]
fn a_sheet_that_closes_ends_it() {
    for (from, want) in [(1, "Kale"), (14, "Beans")] {
        let mut p = Wheels::new(vec![Column::new(LIST, from, false)]);
        p.closes_after = Some(1);
        let r = on(p);
        let b = pick(&r, 0, json!({ "value": want }));
        assert!(b.failed.as_ref().is_some_and(|f| f.sent), "{want}: {b:?}");
        std::thread::sleep(std::time::Duration::from_millis(600));
        assert_eq!(r.sim.ui(|u| u.page::<Wheels>().strays), 0, "{want}: the page under it was touched, {b:?}");
    }
}

/// Something comes in between after the first stroke or in the middle of it. No yes, no finger left behind, nothing more is sent.
#[test]
fn what_comes_in_between_ends_it() {
    let ask = || Fault::Popup(testkit::Popup::new("Save the list?", "It was changed.", &["Save", "Don't Save"]));
    for during in [false, true] {
        for what in ["question", "lock", "Bluetooth", "video", "pause"] {
            let r = on(Wheels::new(vec![Column::new((0..90).map(|i| format!("{} {}", LIST[i * 7 % 16], ["red", "blue", "green", "white", "black", "brown"][i / 16])), 2, false)]));
            let fault = match what {
                "question" => Some(ask()),
                "lock" => Some(Fault::Lock),
                "Bluetooth" => Some(Fault::BluetoothLost),
                "video" => Some(Fault::VideoLost),
                _ => None,
            };
            let value = json!({ "value": "Dill nowhere" });
            let b = match fault {
                Some(f) => {
                    // the first input only brings the pointer there
                    if during { r.sim.fault_during(2, std::time::Duration::from_millis(250), f) } else { r.sim.fault_after(2, f) }
                    pick(&r, 0, value)
                }
                None => std::thread::scope(|s| {
                    let t = s.spawn(|| pick(&r, 0, value));
                    assert!(eventually(|| r.sim.held()));
                    if !during {
                        assert!(eventually(|| !r.sim.held()));
                    }
                    pipe::Service::paused(&*r.obs, true);
                    t.join().unwrap()
                }),
            };
            let detail = b.failed.as_ref().map(|f| f.error.detail.clone()).unwrap_or_default();
            // after a new connection it may go on, and then this is true
            let again = matches!(what, "Bluetooth" | "video");
            assert!(!b.ok && (again || !detail.contains("is not on this wheel")), "{what}, during {during}: {b:?}");
            assert!(eventually(|| !r.sim.held()), "{what}, during {during}: the finger is still down");
            let n = r.sim.ui(|u| u.touches);
            std::thread::sleep(std::time::Duration::from_millis(600));
            assert_eq!(r.sim.ui(|u| u.touches), n, "{what}, during {during}");
        }
    }
}

/// Nothing is written on some rows, and one is far longer than the others.
#[test]
fn empty_and_very_long_rows_are_passed() {
    let mut v: Vec<String> = LIST.iter().map(|s| s.to_string()).collect();
    (v[4], v[9]) = (String::new(), "Basil from the pot on the balcony".into());
    for want in ["Dill", "Basil from the pot on the balcony", "Basil"] {
        let r = on(Wheels::new(vec![Column::new(v.clone(), 1, false)]));
        let b = pick(&r, 0, json!({ "value": want }));
        assert_eq!(b.ok, want != "Basil", "{want}: at {}, {b:?}", said(&r));
        assert!(!b.ok || said(&r) == want, "{want}: at {}", said(&r));
    }
}

#[test]
fn words_in_other_scripts_and_with_accents() {
    let v = ["Éclair", "Eclair", "Müsli", "Musli", "Борщ", "Щи", "リンゴ", "りんご", "사과", "Smørbrød"];
    for want in v {
        let r = on(Wheels::new(vec![Column::new(v, 4, false)]));
        let b = pick(&r, 0, json!({ "value": want }));
        assert!(b.ok && said(&r) == want, "{want}: at {}, {b:?}", said(&r));
    }
}

/// It rests at the value first, and goes back only then.
#[test]
fn a_wheel_that_springs_back_is_no_success() {
    let r = on(Wheels::new(vec![Column::new(1..=31, 10, false).allow(5..=20)]));
    let b = pick(&r, 0, json!({ "value": "28" }));
    assert!(!b.ok, "{b:?}");
    assert_eq!(said(&r), "21");
    let f = b.failed.unwrap();
    assert!(f.sent && !f.error.retryable && f.error.detail.contains("21"), "{f:?}");
    assert!(f.error.detail.contains("went back"), "{f:?}");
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

/// The other sizes too: on a small phone a point has two pixels, and not three. What it says is what the page has.
#[test]
fn a_slider_stops_at_its_share_on_every_size_of_phone() {
    let mut wrong = Vec::new();
    for model in Model::ALL {
        for (from, want) in [(30.0, 70.0), (70.0, 72.0), (72.0, 20.0), (20.0, 100.0), (100.0, 50.0)] {
            let r = rig_on(model);
            r.sim.ui(|u| u.show(SliderPage::new(Kind::Plain, from)));
            // on the small one it hangs right under the end of the track, as setup has seen
            known_button(&r, None);
            // the wheel tells whether iOS took the mice, as at any agent's work
            let k = r.screen(json!({ "force": true })).unwrap().0.width as f32 / model.w;
            let at = r.sim.ui(|u| u.page::<SliderPage>().knob());
            let b = step(&r, json!({ "do": "set_slider", "at": [at.0 * k, at.1 * k], "share": want }));
            println!("SLIDER {model:?} {from} to {want}: {} {:?}", value(&r), b.notes);
            if !b.ok || (value(&r) - want).abs() >= 1.2 {
                wrong.push(format!("{model:?} {from} to {want}: at {}, {b:?}", value(&r)));
            }
        }
    }
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
}

/// The button hangs over the end of the track, right above it or right below, where it hid from the reader how far that goes: 66 was
/// told as 70. A known one is moved away and the knob arrives. Under one that nobody has seen yet the answer is right, or says why
/// there is none, and then no finger came down.
#[test]
fn under_the_floating_button_no_false_share_is_told() {
    let wrong = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for model in Model::ALL {
            for (known, dark) in [(true, false), (true, true), (false, false), (false, true)] {
                let wrong = &wrong;
                s.spawn(move || {
                    for y in [393.0, 427.0, 360.0] {
                        for (from, want) in [(30.0, 70.0), (72.0, 20.0), (20.0, 100.0), (100.0, 50.0)] {
                            let r = rig_on(model);
                            r.sim.ui(|u| {
                                u.dark = dark;
                                u.show(SliderPage::new(Kind::Plain, from));
                                (u.assistive, u.assist_y) = (true, y);
                            });
                            if known {
                                known_button(&r, Some(y));
                            }
                            let k = r.screen(json!({ "force": true })).unwrap().0.width as f32 / model.w;
                            let at = r.sim.ui(|u| u.page::<SliderPage>().knob());
                            let b = step(&r, json!({ "do": "set_slider", "at": [at.0 * k, at.1 * k], "share": want }));
                            let is = value(&r);
                            let share = |after: &str| b.notes.iter().find_map(|n| n.split_once(after)?.1.split(|c: char| !c.is_ascii_digit()).next()?.parse::<f32>().ok());
                            let (now, old) = (share("The knob is at "), share("It was at "));
                            let told = now.is_none_or(|n| (n - is).abs() <= 1.5) && old.is_none_or(|n| (n - from).abs() <= 1.5);
                            let fair = if b.ok { now.is_some() && (is - want).abs() < 1.2 } else { !known && is == from && b.failed.as_ref().is_some_and(|f| !f.sent && ["lies over", "no slider here"].iter().any(|t| f.error.detail.contains(t))) };
                            if !told || !fair {
                                wrong.lock().unwrap().push(format!("{model:?} dark {dark}, button at {y}, known {known}, {from} to {want}: at {is}, {b:?}"));
                            }
                        }
                    }
                });
            }
        }
    });
    let wrong = wrong.into_inner().unwrap();
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
}

/// The button hangs close under the end of the track, or close above it: that end can be told, and the knob would be hidden there.
/// `set_slider` says so before any finger. Only on the small phone does the button reach so far in.
#[test]
fn no_knob_goes_under_a_button_that_hides_it_there() {
    let mut wrong = Vec::new();
    for dark in [false, true] {
        for (side, places) in [("below", [431.0, 432.0, 433.0, 434.0]), ("above", [353.0, 354.0, 355.0, 356.0])] {
            let mut said = 0;
            for y in places {
                let r = rig_on(Model::SE);
                r.sim.ui(|u| {
                    u.dark = dark;
                    u.show(SliderPage::new(Kind::Plain, 30.0));
                    // nobody has told the PC of it, so it isn't moved away
                    (u.assistive, u.assist_y) = (true, y);
                });
                let k = r.screen(json!({ "force": true })).unwrap().0.width as f32 / Model::SE.w;
                let (at, touches) = r.sim.ui(|u| (u.page::<SliderPage>().knob(), u.touches));
                let b = step(&r, json!({ "do": "set_slider", "at": [at.0 * k, at.1 * k], "share": 100 }));
                let why = b.failed.as_ref().filter(|f| !f.sent).map(|f| f.error.detail.clone()).unwrap_or_default();
                said += why.contains("over the place where the knob would go") as u32;
                // one that hides the end as well is refused for that
                let fair = why.contains("lies over") && value(&r) == 30.0 && r.sim.ui(|u| u.touches) == touches;
                if !fair {
                    wrong.push(format!("dark {dark}, button {side} at {y}: at {}, {b:?}", value(&r)));
                }
            }
            println!("ROOM dark {dark}, button {side}: refused for the place itself {said} times of {}", places.len());
            if said == 0 {
                wrong.push(format!("dark {dark}, button {side}: never refused for the place itself, so this says nothing about it"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
}

/// What an answer says about where the knob is, and the lowest and highest that it leaves open.
fn said_at(b: &BatchResult) -> Option<(f32, f32, f32)> {
    let all = b.notes.iter().cloned().chain(b.failed.as_ref().map(|f| f.error.detail.clone())).find(|t| t.contains("nob is at "))?;
    let rest = all.split_once("nob is at ")?.1;
    let number = |s: &str| s.split(|c: char| !c.is_ascii_digit()).next()?.parse::<f32>().ok();
    let is = number(rest)?;
    let after = rest.strip_prefix(&format!("{is:.0} of 100"))?;
    // "40 of 100, give or take 2 (37 to 42 if the app draws ...": the range right after it, and not that of the old place
    let more = after.strip_prefix(", give or take ");
    let give = more.and_then(number).unwrap_or(1.0);
    let range = more.map_or(after, |m| m.trim_start_matches(|c: char| c.is_ascii_digit()));
    if let Some(r) = range.strip_prefix(" (") {
        let (low, high) = r.split_once(" if the app draws")?.0.split_once(" to ")?;
        return Some((is, number(low)?, number(high)?));
    }
    Some((is, is - give, is + give))
}

/// Knobs whose middle goes to the very ends of the track: coloured, and white but not of iOS's size. Moved to a place near an end, and
/// asked for one near to where it stands there. What is told is right within what the answer states, and ok means that it's there.
#[test]
fn a_knob_that_hangs_over_the_ends_gets_no_untrue_share() {
    let (wrong, count) = (std::sync::Mutex::new(Vec::new()), std::sync::Mutex::new([0; 3]));
    // no more phones at a time than this: with 32 of them other tests of this file ran out of time and of memory
    std::thread::scope(|s| {
        for (blue, wide) in [(true, 28.0), (false, 22.0)] {
            for dark in [false, true] {
                let (wrong, count) = (&wrong, &count);
                s.spawn(move || {
                    for p in (0..=12).chain(88..=100).map(|p| p as f32) {
                        // to the middle too: there it means the same whichever way it goes
                        let ways = [(50.0, p), (p, p), (p, (p - 2.0f32).max(0.0)), (p, (p + 2.0f32).min(100.0)), (p, 50.0)];
                        for (from, want) in ways {
                            let mut page = SliderPage::new(Kind::Plain, from);
                            (page.hangs, page.blue, page.wide, page.tall) = (true, blue, wide, wide);
                            let r = on(page);
                            r.sim.ui(|u| u.dark = dark);
                            let b = slide(&r, json!({ "share": want }));
                            let is = value(&r);
                            let told = said_at(&b);
                            let true_ = told.is_none_or(|(_, low, high)| (low - 0.6..=high + 0.6).contains(&is));
                            // a place that is close, and called no more than that
                            let close = b.notes.iter().any(|n| n.contains("as near as the finger got"));
                            let there = !b.ok || told.is_some() && (is - want).abs() <= if close { 2.0 } else { 1.5 };
                            let mut c = count.lock().unwrap();
                            c[if b.ok { 0 } else if told.is_some() { 1 } else { 2 }] += 1;
                            drop(c);
                            if !true_ || !there {
                                wrong.lock().unwrap().push(format!("blue {blue}, {wide} wide, dark {dark}, {from} to {want}: at {is}, {b:?}"));
                            }
                        }
                    }
                });
            }
        }
    });
    let (wrong, c) = (wrong.into_inner().unwrap(), count.into_inner().unwrap());
    println!("HANGS done {}, told with a doubt {}, not told {}", c[0], c[1], c[2]);
    assert!(wrong.is_empty() && c[0] > 0, "{}, done {}:\n{}", wrong.len(), c[0], wrong.join("\n"));
}

/// The finger goes past the end, and the knob comes to rest a little before it: the last of its steps lies there, or it goes back as the
/// finger leaves. That is never called the end. From the middle, where both ends show, and from close by, where that one never did.
#[test]
fn a_knob_that_stays_short_of_the_end_is_not_told_as_there() {
    let (wrong, done) = (std::sync::Mutex::new(Vec::new()), std::sync::Mutex::new(0));
    let points = |n: f32| n / 260.0 * 100.0;
    std::thread::scope(|s| {
        // coloured, white but not of iOS's size, and two that look like iOS's own
        for (blue, wide, tall) in [(true, 28.0, 28.0), (false, 22.0, 22.0), (false, 27.0, 27.0), (false, 38.0, 24.0)] {
            let (wrong, done) = (&wrong, &done);
            s.spawn(move || {
                // the last step at 98, 96 and 95: with that one the knob's edge is right at the end of the track
                let steps = [14.0, 12.0, 19.0].map(|n| (Kind::Steps(n), 100.0));
                let back = [6.0, 12.0, 14.0].into_iter().flat_map(|n| [(Kind::Jumps(-points(n)), 100.0), (Kind::Jumps(points(n)), 0.0)]);
                for (kind, want) in steps.into_iter().chain(back) {
                    for (from, hangs) in [(50.0, true), (50.0, false), (if want > 50.0 { 96.0 } else { 4.0 }, true)] {
                        let mut page = SliderPage::new(kind, from);
                        (page.hangs, page.blue, page.wide, page.tall) = (hangs, blue, wide, tall);
                        let r = on(page);
                        let b = slide(&r, json!({ "share": want }));
                        let (is, told) = (value(&r), said_at(&b));
                        let inside = told.is_none_or(|(_, low, high)| (low - 0.6..=high + 0.6).contains(&is));
                        let open = b.notes.iter().any(|n| n.contains("if the app draws"));
                        // what went back is never done
                        let fair = !b.ok || told.is_some() && !matches!(kind, Kind::Jumps(_)) && (open || (is - want).abs() <= 1.5);
                        *done.lock().unwrap() += b.ok as u32;
                        if !inside || !fair {
                            wrong.lock().unwrap().push(format!("{kind:?}, blue {blue}, {wide} by {tall}, hangs {hangs}, {from} to {want}: at {is}, {b:?}"));
                        }
                    }
                }
            });
        }
    });
    println!("SHORT done {} of 108", done.into_inner().unwrap());
    let wrong = wrong.into_inner().unwrap();
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
}

/// The knob may already be at the end, or hang over it and stand short of its own: it is taken along instead of being called done.
#[test]
fn a_knob_close_to_an_end_goes_there() {
    for (from, want) in [(98.0, 100.0), (2.0, 0.0), (100.0, 100.0), (0.0, 0.0)] {
        for hangs in [false, true] {
            let mut page = SliderPage::new(Kind::Plain, from);
            (page.hangs, page.wide, page.tall) = (hangs, 27.0, 27.0);
            let r = on(page);
            let b = slide(&r, json!({ "share": want }));
            assert!(b.ok && value(&r) == want, "hangs {hangs}, {from} to {want}: at {}, {b:?}", value(&r));
        }
    }
}

/// At an end a slider that takes no finger looks like one that can't go further. So the answer says what the knob did.
#[test]
fn it_is_said_whether_the_knob_moved_to_the_end() {
    for (kind, from, want, moved) in [(Kind::Off, 2.0, 0.0, false), (Kind::Off, 98.0, 100.0, false), (Kind::Plain, 100.0, 100.0, false), (Kind::Plain, 50.0, 100.0, true), (Kind::Plain, 50.0, 0.0, true)] {
        let mut page = SliderPage::new(kind, from);
        (page.hangs, page.wide, page.tall) = (true, 27.0, 27.0);
        let r = on(page);
        let b = slide(&r, json!({ "share": want }));
        let is = value(&r);
        let told = said_at(&b);
        assert!(told.is_some_and(|(_, low, high)| (low - 0.6..=high + 0.6).contains(&is)), "{kind:?}, {from} to {want}: at {is}, {b:?}");
        let said = |t: &str| b.notes.iter().any(|n| n.contains(t));
        assert_eq!((said("stood before"), said("went past the end")), (b.ok && !moved, b.ok && moved), "{kind:?}, {from} to {want}: at {is}, {b:?}");
        assert!(b.ok || !moved, "{kind:?}, {from} to {want}: at {is}, {b:?}");
    }
}

/// iOS's own knob, in both its drawings, and an app's that looks the same and hangs over the ends: at every percent the true value is in
/// what is told. iOS's own gets there, as well where its knob is larger under the finger.
#[test]
fn the_true_value_is_always_in_the_range_that_is_told() {
    let (wrong, count) = (std::sync::Mutex::new(Vec::new()), std::sync::Mutex::new(std::collections::BTreeMap::new()));
    std::thread::scope(|s| {
        for part in 0..4 {
            let (wrong, count) = (&wrong, &count);
            s.spawn(move || {
                for (wide, tall, grows) in [(27.0, 27.0, false), (38.0, 24.0, false), (38.0, 24.0, true)] {
                    for hangs in [false, true] {
                        for want in (part..=100).step_by(4).map(|p| p as f32) {
                            let mut page = SliderPage::new(Kind::Plain, 40.0);
                            (page.hangs, page.wide, page.tall, page.grows) = (hangs, wide, tall, grows);
                            let r = on(page);
                            let b = slide(&r, json!({ "share": want }));
                            let (is, told) = (value(&r), said_at(&b));
                            let inside = told.is_some_and(|(_, low, high)| (low - 0.6..=high + 0.6).contains(&is));
                            let name = format!("{wide} by {tall}, grows {grows}, hangs {hangs}");
                            let mut c = count.lock().unwrap();
                            let c: &mut [u32; 3] = c.entry(name.clone()).or_default();
                            *c = [c[0] + b.ok as u32, c[1] + !b.ok as u32, c[2] + (b.ok && (is - want).abs() > 1.5) as u32];
                            // an app's own may be elsewhere by the range that was told, iOS's may not
                            if told.is_some() && !inside || b.ok && told.is_none() || !hangs && !(b.ok && (is - want).abs() <= 1.5) {
                                wrong.lock().unwrap().push(format!("{name}, 40 to {want}: at {is}, {b:?}"));
                            }
                        }
                    }
                }
            });
        }
    });
    for (name, [done, not, off]) in count.into_inner().unwrap() {
        println!("RANGE {name}: done {done}, not confirmed {not}, done and more than 1.5 off {off}");
    }
    let wrong = wrong.into_inner().unwrap();
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
}

/// The screen ends before a knob that goes half the finger's way is there. That is not the nearest place it takes.
#[test]
fn a_finger_without_room_is_no_nearest_place() {
    let r = on(SliderPage::new(Kind::Slow(0.5), 30.0));
    let b = slide(&r, json!({ "share": 95 }));
    let why = b.failed.as_ref().map(|f| f.error.detail.clone()).unwrap_or_default();
    assert!(!b.ok && value(&r) < 93.0 && why.contains("no more room"), "{b:?} {}", value(&r));
    let told = said_at(&b);
    assert!(told.is_some_and(|t| (t.0 - value(&r)).abs() < 1.5), "{b:?} {}", value(&r));
}

/// After the finger is up another slider stands a little lower. Its share isn't told as this one's, even if it is the wanted one.
#[test]
fn another_slider_that_comes_after_the_finger_proves_nothing() {
    let r = on(SliderPage::new(Kind::Swaps(70.0), 30.0));
    let b = slide(&r, json!({ "share": 70 }));
    assert_eq!(code(&b), Some((Code::NotConfirmed, true)), "{b:?} {}", value(&r));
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
