//! open_app and open_url on phones that are slow, or show Spotlight another way: right every time, or an answer that says that it is
//! not open.

mod common;

use std::sync::Mutex;
use std::time::Duration;

use common::*;
use proto::Code;
use serde_json::{Value, json};
use testkit::{Model, Place, Ui};

const TRIES: usize = 20;
const ABREAST: usize = 6;
const ADDRESS: &str = "https://example.com/a?b=1";

fn app(name: &str) -> Value {
    json!([{ "do": "open_app", "name": name }])
}

fn phone(log: bool, set: fn(&mut Ui)) -> Rig {
    on_pc(log, set, false)
}

/// A slow PC gets each picture late, some of a fade not at all, and reads for longer.
fn on_pc(log: bool, set: fn(&mut Ui), slow: bool) -> Rig {
    let mut timing = testkit::Timing::default();
    if slow {
        (timing.lag, timing.ocr) = (Duration::from_millis(130), Duration::from_millis(250));
    }
    let r = rig_with(testkit::Config { model: Model::PLUS, timing, ..Default::default() }, observer::Config { front_log: log, ..quick() });
    r.sim.ui(set);
    r
}

/// Every try has a phone of its own. The first app is opened by a program that has never seen its Spotlight, the others by one that
/// has, and the last is where the phone was before.
fn each_time(name: &str, set: fn(&mut Ui), slow: bool) {
    let wrong = Mutex::new(Vec::new());
    for log in [true, false] {
        for some in (0..TRIES).collect::<Vec<_>>().chunks(ABREAST) {
            std::thread::scope(|t| {
                for n in some {
                    let wrong = &wrong;
                    t.spawn(move || {
                        let r = on_pc(log, set, slow);
                        for (i, want) in ["Notes", "Calendar", "Notes", "Notes"].into_iter().enumerate() {
                            let (b, _) = r.batch(app(want));
                            let (place, taps, query) = r.sim.ui(|u| (u.place.clone(), u.touches, u.query.clone()));
                            if !b.ok || place != Place::App(want.into()) {
                                wrong.lock().unwrap().push(format!("log {log}, try {n}, {i} {want}: {place:?} shows, {taps} taps, searched {query:?}, {:?} {:?}", b.failed, b.notes));
                            }
                        }
                        let (b, _) = r.batch(json!([{ "do": "open_url", "url": ADDRESS }]));
                        let url = r.sim.ui(|u| u.url.clone());
                        if !b.ok || url.as_deref() != Some(ADDRESS) {
                            wrong.lock().unwrap().push(format!("log {log}, try {n}, the address: {url:?} is open, {:?}", b.failed));
                        }
                    });
                }
            });
        }
    }
    let wrong = wrong.into_inner().unwrap();
    println!("OPENINGS\t{name}\t{} wrong of {}", wrong.len(), TRIES * 10);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

macro_rules! every_time {
    ($($name:ident: $set:expr;)*) => {
        $(#[test]
        fn $name() {
            each_time(stringify!($name), $set, false);
        })*

        mod slow_pc {
            use super::*;

            $(#[test]
            fn $name() {
                each_time(concat!("slow PC, ", stringify!($name)), $set, true);
            })*
        }
    };
}

every_time! {
    as_it_is: |_| ();
    dark: |u| u.dark = true;
    results_come_late: |u| u.stale_results = 0.6;
    the_row_goes_before_the_app_comes: |u| u.rows_go = 0.6;
    a_slow_start_over_spotlight: |u| (u.rows_go, u.words_stay) = (1.5, true);
    a_slow_start_over_the_home_screen: |u| u.starts_slow = 1.5;
    the_keyboard_shows: |u| (u.rows_go, u.keys_shown) = (0.4, true);
    a_slow_fade: |u| u.fades = 0.6;
    spotlight_in_parts: |u| u.spotlight_slow = 0.6;
    a_late_log: |u| u.front_late = Some(2.8);
    suggestions_and_an_offer_further_down: |u| (u.suggests, u.web_offer, u.field_on_top) = (true, true, true);
}

/// Without its field there is nothing to type into.
#[test]
fn nothing_is_typed_where_spotlight_does_not_come() {
    for log in [true, false] {
        for name in ["Notes", "Calendar"] {
            // its key does nothing, or only a part of it ever shows
            for set in [(|u: &mut Ui| u.deaf = 999) as fn(&mut Ui), |u| u.spotlight_slow = 999.0] {
                let r = phone(log, set);
                let (b, _) = r.batch(app(name));
                // the icon on the Home Screen is another way
                r.sim.ui(|u| assert!(u.query.is_empty() && u.on_home.2 == 0 && b.ok == (u.place == Place::App(name.into())), "{name}: {} letters, {:?}: {b:?}", u.on_home.2, u.place));
                let (b, _) = r.batch(json!([{ "do": "open_url", "url": ADDRESS }]));
                r.sim.ui(|u| assert!(!b.ok && u.url.is_none() && u.on_home.2 == 0, "{b:?}"));
            }
        }
    }
}

#[test]
fn what_did_not_open_is_not_called_open() {
    for log in [true, false] {
        let r = phone(log, |_| ());
        r.good(app("Settings"));
        r.good(app("Notes"));
        r.sim.ui(|u| u.quits = true);
        let (e, _) = r.fails(app("Calendar"), 0, Code::TargetNotFound);
        assert!(e.detail.contains("is not open"), "{log}: {e:?}");
    }
    // only the log can tell this from the right one
    let r = phone(true, |_| ());
    r.good(app("Settings"));
    r.good(app("Notes"));
    r.sim.ui(|u| u.opens_instead = Some("Mail"));
    let (e, out) = r.fails(app("Calendar"), 0, Code::TargetNotFound);
    assert!(e.detail.contains("is not open") && !out.body.to_string().to_lowercase().contains("mail"), "{}", out.body);
}
