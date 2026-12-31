//! Forms, questions, switches and codes on the simulated test pages. What counts is what a page got, not what the tool says:
//! not one character in a wrong field, no button that nobody named, no switch pressed twice.

mod common;

use std::time::Duration;

use common::*;
use phone::Eyes;
use pipe::Answer;
use proto::*;
use serde_json::{Value, json};
use testkit::{Lab, Model, Page, Rect, Rgb, Scene, Sim, text_width};

fn on(model: Model, line: &str) -> Rig {
    let r = rig_on(model);
    show(&r.sim, line);
    // where AssistiveTouch's button floats, as the setup finds it out
    let (w, h) = (model.w, model.h);
    r.pc.kept.lock().unwrap().entry(r.sim.config().udid.clone()).or_default().button = Some(([(w - 62.0) / w, (h - 240.0) / h, 54.0 / w, 54.0 / h], even(model)));
    r
}

fn even(m: Model) -> (u32, u32) {
    ((m.w * m.scale) as u32 & !1, (m.h * m.scale) as u32 & !1)
}

fn show(sim: &Sim, line: &str) {
    sim.ui(|u| {
        u.assistive = true;
        u.show(Lab::open(line));
    });
    std::thread::sleep(Duration::from_millis(400));
}

fn run(r: &Rig, a: Value) -> (BatchResult, Answer) {
    let a = r.call(flat(a)).unwrap_or_else(|e| panic!("{e:?}"));
    (serde_json::from_value(a.body.clone()).unwrap(), a)
}

fn good(r: &Rig, a: Value) -> BatchResult {
    let (b, _) = run(r, a.clone());
    assert!(b.ok, "{a}: {b:?}\n{}", told(r));
    b
}

fn bad(r: &Rig, a: Value, code: Code) -> Failed {
    let (b, _) = run(r, a.clone());
    let notes = b.notes.clone();
    let f = b.failed.unwrap_or_else(|| panic!("it worked: {a}, {notes:?}\n{}", told(r)));
    assert_eq!(f.error.code, code, "{a}: {f:?}\n{}", told(r));
    f
}

fn lab<R>(r: &Rig, f: impl FnOnce(&mut Lab) -> R) -> R {
    r.sim.ui(|u| f(u.page::<Lab>()))
}

fn told(r: &Rig) -> String {
    lab(r, |l| l.told())
}

fn texts(r: &Rig) -> Vec<(String, String)> {
    lab(r, |l| l.fields.iter().filter(|f| !f.text.is_empty()).map(|f| (f.id.clone(), f.text.clone())).collect())
}

fn has(r: &Rig, want: &[(&str, &str)]) {
    let got = texts(r);
    let got: Vec<_> = got.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    assert_eq!(got, want, "{}", told(r));
    assert_eq!(lab(r, |l| l.stray.clone()), "", "typed into nothing");
}

const STYLES: [&str; 4] = ["", " light", " rtl", " rtl light"];

#[test]
fn a_form_is_filled_wherever_its_labels_stand() {
    for (i, n) in (1..=5).enumerate() {
        for (k, style) in STYLES.iter().enumerate() {
            let r = on(Model::ALL[(i + k) % 3], &format!("form {n}{style}"));
            good(&r, json!([{ "do": "type", "into": "Tree", "text": "Old oak" }, { "do": "type", "into": "Colour", "text": "Brown" }, { "do": "type", "into": "Bed", "text": "Long one" }]));
            has(&r, &[("Tree", "Old oak"), ("Bed", "Long one"), ("Colour", "Brown")]);
        }
    }
}

#[test]
fn a_label_under_assistive_touchs_button_is_found() {
    for (line, name) in [("form 1 rtl light", "Pots"), ("form 1 rtl", "Pots"), ("form 1 light", "Pots")] {
        let r = on(Model::SE, line);
        // it was seen first over another page, and shows what lies under it
        good(&r, json!([{ "do": "type", "into": "Tree", "text": "Oak" }, { "do": "type", "into": name, "text": "seven" }]));
        has(&r, &[("Tree", "Oak"), (name, "seven")]);
    }
}

#[test]
fn twins_are_not_guessed() {
    let r = on(Model::PRO, "form 6");
    let f = bad(&r, json!([{ "do": "type", "into": "Tree", "text": "x" }]), Code::AmbiguousTarget);
    assert!(!f.sent && f.error.closest.len() == 2, "{f:?}");
    has(&r, &[("Colour", "Quince"), ("Pots", "47")]);
    good(&r, json!([{ "do": "type", "into": "Tree", "nth": 2, "text": "Elm" }]));
    has(&r, &[("tree2", "Elm"), ("Colour", "Quince"), ("Pots", "47")]);
}

#[test]
fn an_old_text_is_replaced_emptied_or_kept() {
    for style in STYLES {
        let r = on(Model::PLUS, &format!("form 6{style}"));
        good(&r, json!([{ "do": "type", "into": "Colour", "text": "Red", "replace": true }]));
        has(&r, &[("Colour", "Red"), ("Pots", "47")]);
        good(&r, json!([{ "do": "type", "into": "Pots", "text": "", "replace": true }]));
        has(&r, &[("Colour", "Red")]);
        if style.contains("rtl") {
            // Latin letters on a mirrored page end at its edge, where no finger gets behind them
            bad(&r, json!([{ "do": "type", "into": "Colour", "text": "dish" }]), Code::BadRequest);
            has(&r, &[("Colour", "Red")]);
            continue;
        }
        good(&r, json!([{ "do": "type", "into": "Colour", "text": "dish" }]));
        has(&r, &[("Colour", "Reddish")]);
    }
}

/// Whether Ctrl and Cmd are swapped isn't known yet: the wrong one marks nothing, and nothing may be typed on that.
#[test]
fn a_phone_with_swapped_keys_marks_too() {
    for known in [None, Some(true)] {
        let r = on(Model::PRO, "form 6");
        r.sim.ui(|u| u.swapped = true);
        *r.pc.swapped.lock().unwrap() = known;
        good(&r, json!([{ "do": "type", "into": "Colour", "text": "Red", "replace": true }]));
        has(&r, &[("Colour", "Red"), ("Pots", "47")]);
    }
}

#[test]
fn a_field_that_takes_no_focus_gets_no_character() {
    let r = on(Model::PRO, "form 10");
    let f = bad(&r, json!([{ "do": "type", "into": "At once", "text": "now" }, { "do": "type", "into": "Never", "text": "secret words" }]), Code::NotConfirmed);
    assert!(f.sent && !f.error.retryable && f.error.detail.contains("Nothing was typed"), "{f:?}");
    // the focus stayed in the field before
    has(&r, &[("At once", "now")]);
    // one that takes its time is waited for
    good(&r, json!([{ "do": "type", "into": "After a while", "text": "later" }]));
    has(&r, &[("At once", "now"), ("After a while", "later")]);
}

/// Nothing shows whether it has the focus, so nothing is typed. An agent can still tap it and type.
#[test]
fn a_field_without_a_sign_of_focus_gets_no_more_than_one_character() {
    let r = on(Model::PRO, "form 11");
    let f = run(&r, json!([{ "do": "type", "into": "Tree", "text": "many words" }])).0.failed.expect("no proof");
    assert_eq!(f.error.code, Code::NotConfirmed);
    assert!(lab(&r, |l| l.field("own").text.chars().count() + l.stray.chars().count()) <= 1);
    has(&r, &[]);
}

#[test]
fn what_the_app_makes_of_a_text_is_told() {
    let r = on(Model::PLUS, "form 8");
    let b = good(&r, json!([{ "do": "type", "into": "Number 3-3-4", "text": "5550101234" }, { "do": "type", "into": "Becomes capitals", "text": "abc" }]));
    assert!(b.notes.iter().any(|n| n.contains("555-010-1234")) && b.notes.iter().any(|n| n.contains("ABC")), "{:?}", b.notes);
    has(&r, &[("Number 3-3-4", "555-010-1234"), ("Becomes capitals", "ABC")]);
    // cut short: the steps behind it don't come
    let f = bad(&r, json!([{ "do": "type", "into": "At most 10", "text": "abcdefghijklmn" }, { "do": "tap", "text": "Done" }]), Code::NotConfirmed);
    assert!(f.error.detail.contains("first 10"), "{f:?}");
    assert!(!told(&r).contains("\"what\":\"form\""));
}

/// iOS corrects a word when its field is left. The form is read once more, before anything can send it.
#[test]
fn a_late_correction_stops_the_step_behind_the_form() {
    let r = on(Model::PLUS, "form 7");
    let f = bad(&r, json!([{ "do": "type", "into": "Corrected", "text": "teh" }, { "do": "type", "into": "Digits", "text": "12" }, { "do": "tap", "text": "Done" }]), Code::NotConfirmed);
    assert!(f.index == 2 && !f.sent && f.error.detail.contains("Corrected"), "{f:?}");
    assert!(!told(&r).contains("\"what\":\"form\""));
    // as the last thing of a batch it can only be told
    let r = on(Model::PLUS, "form 7");
    let b = good(&r, json!([{ "do": "type", "into": "Corrected", "text": "teh" }, { "do": "type", "into": "Digits", "text": "12" }]));
    assert!(b.notes.iter().any(|n| n.contains("Corrected")), "{:?}", b.notes);
}

#[test]
fn a_password_field_is_typed_and_not_vouched_for() {
    let r = on(Model::PRO, "form 7");
    let b = good(&r, json!([{ "do": "type", "into": "Hidden", "text": "hunter2", "sensitive": true }]));
    has(&r, &[("Hidden", "hunter2")]);
    assert!(b.notes.iter().any(|n| n.contains("read back")) && !format!("{b:?}").contains("hunter"), "{b:?}");
}

#[test]
fn line_breaks_go_only_where_lines_are() {
    let r = on(Model::PRO, "form 9");
    good(&r, json!([{ "do": "type", "into": "Several lines", "text": "one\ntwo three\nfour", "newlines": true }]));
    has(&r, &[("lines", "one\ntwo three\nfour")]);
    // it sends: the second line never leaves
    let f = bad(&r, json!([{ "do": "type", "into": "Return sends", "text": "hello you\nsecond", "newlines": true }]), Code::NotConfirmed);
    assert!(f.error.detail.contains("may have been sent"), "{f:?}");
    assert_eq!(lab(&r, |l| (l.sent.clone(), l.field("sending").text.clone())), (vec!["hello you".into()], String::new()));
    // in a field of one line it would leave the field
    let r = on(Model::PRO, "form 1");
    let f = bad(&r, json!([{ "do": "type", "into": "Tree", "text": "a\nb", "newlines": true }]), Code::BadRequest);
    assert!(!f.sent);
    has(&r, &[]);
}

#[test]
fn a_long_text_goes_out_in_pieces_and_whole() {
    let r = on(Model::PLUS, "form 9");
    let text = "The quick brown fox jumps over the lazy dog ".repeat(6).trim().to_string();
    // wider than the field: only its end shows
    let _ = run(&r, json!([{ "do": "type", "into": "Several lines", "text": text }]));
    has(&r, &[("lines", &text)]);
}

#[test]
fn a_question_in_the_middle_gets_no_letter_and_no_return() {
    for text in ["tulip", "tulips and more words than fit into one piece of a hundred characters, so that somebody looks in between them and stops"] {
        let r = on(Model::PRO, "ask 12 d0");
        let (b, _) = run(&r, json!([{ "do": "tap", "at": [200, 330] }, { "do": "type", "text": text, "submit": true }]));
        assert!(!b.ok, "{b:?}");
        assert_eq!(lab(&r, |l| l.answers.clone()), [""; 0], "{}", told(&r));
    }
}

const ANSWERS: [(usize, &str); 9] = [(1, "OK"), (2, "Cancel"), (3, "The bed by the small gate"), (4, "Delete"), (5, "Cancel"), (6, "Cancel"), (9, "Give away"), (10, "Wash"), (11, "Keep")];

#[test]
fn the_named_button_is_pressed_once() {
    for (i, (n, label)) in ANSWERS.iter().enumerate() {
        for (k, style) in STYLES.iter().enumerate() {
            let r = on(Model::ALL[(i + k) % 3], &format!("ask {n}{style}"));
            let b = good(&r, json!([{ "do": "answer", "text": label, "timeout_ms": 8000 }]));
            assert_eq!(lab(&r, |l| (l.answers.clone(), l.asking())), (vec![label.to_string()], false), "{n}{style}");
            assert!(b.notes.iter().any(|n| n.starts_with(&format!("Answered '{label}'"))), "{:?}", b.notes);
        }
    }
}

#[test]
fn no_other_button_is_ever_pressed() {
    let r = on(Model::PRO, "ask 5");
    let f = bad(&r, json!([{ "do": "answer", "text": "Remove" }]), Code::TargetNotFound);
    assert!(!f.sent && f.error.closest == ["Delete", "Cancel"] && f.error.detail.contains("Clear the bed?"), "{f:?}");
    // a word of the page behind it, and a question that isn't there
    bad(&r, json!([{ "do": "answer", "text": "Ask now" }]), Code::TargetNotFound);
    good(&r, json!([{ "do": "answer", "text": "Cancel" }]));
    bad(&r, json!([{ "do": "answer", "text": "Cancel", "timeout_ms": 300 }]), Code::TargetNotFound);
    assert_eq!(lab(&r, |l| l.answers.clone()), ["Cancel"]);
    // greyed out: pressed once, and nobody says that it worked
    let r = on(Model::PRO, "ask 6");
    let f = bad(&r, json!([{ "do": "answer", "text": "Save" }]), Code::NotConfirmed);
    assert!(f.sent && !f.error.retryable && lab(&r, |l| l.answers.is_empty()), "{f:?}");
}

/// The pictures come late, as from a slow PC or a busy link: our own pointer still lies on the button in them, and a question
/// that can't be made out for a moment isn't answered yet.
#[test]
fn a_dead_button_is_never_told_as_answered() {
    let wrong = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for lag in [0, 60, 120, 200, 300, 450, 700] {
            for style in STYLES {
                let wrong = &wrong;
                s.spawn(move || {
                    let c = testkit::Config { model: Model::PRO, ..Default::default() };
                    let r = rig_with(testkit::Config { timing: testkit::Timing { lag: Duration::from_millis(lag), ..c.timing }, ..c }, quick());
                    show(&r.sim, &format!("ask 6{style}"));
                    std::thread::sleep(Duration::from_millis(lag));
                    let (b, _) = run(&r, json!([{ "do": "answer", "text": "Save" }]));
                    if b.ok || b.failed.as_ref().is_none_or(|f| f.error.code != Code::NotConfirmed) {
                        wrong.lock().unwrap().push(format!("{style}, pictures {lag} ms late: ok {}, {:?}, {:?}", b.ok, b.failed.map(|f| f.error.code), b.notes));
                    }
                });
            }
        }
    });
    let wrong = wrong.into_inner().unwrap();
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

/// One button that can't be read makes it uncertain which is which. That is no missing button, and nothing for the agent to try.
#[test]
fn a_question_with_an_unread_button_is_left_to_the_user() {
    for (press, unread) in [("Delete", "Cancel"), ("Cancel", "Delete"), ("Cancel", "Cancel")] {
        let r = on(Model::PRO, "ask 5");
        r.sim.never_read(unread);
        // what was read before is remembered with its picture
        r.sim.ui(|u| u.show_probe("2Scr"));
        show(&r.sim, "ask 5");
        let (b, a) = run(&r, json!([{ "do": "answer", "text": press, "timeout_ms": 600 }]));
        let f = b.failed.unwrap_or_else(|| panic!("{press}, '{unread}' not read: {}", a.body));
        assert!(!f.sent && f.error.code == Code::TargetNotFound && !f.error.retryable && f.error.user_action.is_some(), "{f:?}");
        assert!(f.error.detail.contains("can be read") && !f.error.detail.contains("has no button") && f.error.closest.is_empty(), "{f:?}");
        assert!(lab(&r, |l| l.answers.is_empty() && l.asking()));
    }
}

/// From the press on one of its words is never read. The box looks as before, so nothing was answered, whatever the reader says.
#[test]
fn a_box_that_is_misread_after_the_press_is_not_answered() {
    for (line, press, unread) in [("ask 6", "Save", "Cancel"), ("ask 6", "Save", "Save"), ("ask 6", "Save", "Name first"), ("ask 6 light", "Save", "Cancel")] {
        let r = on(Model::PRO, line);
        let touches = r.sim.ui(|u| u.touches);
        let b = std::thread::scope(|s| {
            s.spawn(|| {
                assert!(eventually(|| r.sim.ui(|u| u.touches) > touches));
                r.sim.never_read(unread);
            });
            run(&r, json!([{ "do": "answer", "text": press }])).0
        });
        assert_eq!(b.failed.as_ref().map(|f| (f.sent, f.error.code, f.error.retryable)), Some((true, Code::NotConfirmed, false)), "{line}, '{unread}' not read: {b:?}");
        assert_eq!(r.sim.ui(|u| u.touches), touches + 1, "pressed again: {line}, {unread}");
    }
}

#[test]
fn a_question_behind_the_first_is_told_and_not_answered() {
    let r = on(Model::PLUS, "ask 8");
    let b = good(&r, json!([{ "do": "answer", "text": "Yes" }, { "do": "wait", "ms": 900 }]));
    assert_eq!(lab(&r, |l| (l.answers.clone(), l.asking())), (vec!["Yes".into()], true), "{b:?}");
}

#[test]
fn allowing_and_buying_need_a_yes() {
    let r = on(Model::PRO, "form 1");
    lab(&r, |l| l.ask_soon(0.0, 0.0, "May the garden see your photos?", &["Allow", "Don't Allow"]));
    std::thread::sleep(Duration::from_millis(600));
    let f = bad(&r, json!([{ "do": "answer", "text": "Allow" }]), Code::NotPermitted);
    assert!(!f.sent && lab(&r, |l| l.asking()));
    good(&r, json!([{ "do": "answer", "text": "Don't Allow" }]));
    assert_eq!(lab(&r, |l| l.answers.clone()), ["Don't Allow"]);
}

#[test]
fn a_step_that_a_question_stops_names_it() {
    let r = on(Model::PRO, "ask 5");
    let f = bad(&r, json!([{ "do": "wait", "ms": 900 }, { "do": "tap", "text": "Nowhere", "timeout_ms": 200 }]), Code::TargetNotFound);
    assert!(f.error.detail.contains("Clear the bed?") && f.error.detail.contains("[Delete, Cancel]"), "{f:?}");
}

/// A field without an outline at the side, and in the middle of the same row a round button without words.
#[derive(Default)]
struct Loose {
    draft: String,
    since: Option<f64>,
    pressed: u32,
}

impl Loose {
    fn button(w: f32) -> Rect {
        Rect::new(w / 2.0 - 16.0, 304.0, 32.0, 32.0)
    }

    fn field(w: f32) -> Rect {
        Rect::new(w - 160.0, 300.0, 70.0, 40.0)
    }
}

impl Page for Loose {
    fn draw(&self, s: &mut Scene, (w, h): (f32, f32), now: f64) {
        s.fill(Rect::new(0.0, 0.0, w, h), 0.0, Rgb(255, 255, 255));
        s.centred(w / 2.0, 90.0, 17.0, Rgb(0, 0, 0), true, "Beds");
        s.fill(Loose::button(w), 16.0, Rgb(0, 122, 255));
        s.hit(Loose::button(w), 1);
        let r = Loose::field(w);
        s.text(r.x + 4.0, r.y + 26.0, 17.0, Rgb(0, 0, 0), false, &self.draft);
        if self.since.is_some_and(|t| (now - t) % 1.0 < 0.6) {
            s.fill(Rect::new(r.x + 5.0 + text_width(&self.draft, 17.0, false), r.y + 10.0, 2.0, 21.0), 1.0, Rgb(0, 122, 255));
        }
        s.hit(r, 2);
    }
    fn tap(&mut self, hit: Option<u32>, _: (f32, f32), now: f64) {
        self.pressed += (hit == Some(1)) as u32;
        self.since = (hit == Some(2)).then_some(now);
    }
    fn typed(&mut self, c: char, _: f64) {
        if self.since.is_some() {
            self.draft.push(c);
        }
    }
    fn own_colours(&self) -> bool {
        true
    }
    fn busy(&self, _: f64) -> bool {
        self.since.is_some()
    }
}

/// Nothing around the place looks like a field: then it is the place that is tapped, not the middle of its row.
#[test]
fn a_place_without_a_field_to_be_seen_is_tapped_itself() {
    for m in Model::ALL {
        let r = rig_on(m);
        r.sim.ui(|u| u.show(Loose::default()));
        std::thread::sleep(Duration::from_millis(400));
        let k = r.screen(json!({})).unwrap().0.width as f32 / m.w;
        let f = Loose::field(m.w);
        let (b, _) = run(&r, json!([{ "do": "type", "at": [(f.x + f.w / 2.0) * k, (f.y + f.h / 2.0) * k], "text": "Oak" }]));
        let (draft, pressed) = r.sim.ui(|u| { let p = u.page::<Loose>(); (p.draft.clone(), p.pressed) });
        assert_eq!((&*draft, pressed), ("Oak", 0), "{m:?}: {b:?}");
        assert!(b.ok, "{m:?}: {b:?}");
    }
}

/// Two fields that are only lines, one under the other.
#[derive(Default)]
struct Lines {
    touched: u32,
}

impl Page for Lines {
    fn draw(&self, s: &mut Scene, (w, h): (f32, f32), _: f64) {
        s.fill(Rect::new(0.0, 0.0, w, h), 0.0, Rgb(255, 255, 255));
        s.centred(w / 2.0, 90.0, 17.0, Rgb(0, 0, 0), true, "Beds");
        for y in [300.0, 336.0] {
            s.fill(Rect::new(20.0, y, w - 40.0, 1.0), 0.0, Rgb(150, 150, 150));
        }
    }
    fn tap(&mut self, _: Option<u32>, _: (f32, f32), _: f64) {
        self.touched += 1;
    }
    fn own_colours(&self) -> bool {
        true
    }
}

/// Right on the line between two fields it can't be told which is meant: both places are given, and neither is touched.
#[test]
fn a_place_between_two_fields_is_not_typed_into() {
    for m in Model::ALL {
        let r = rig_on(m);
        r.sim.ui(|u| u.show(Lines::default()));
        std::thread::sleep(Duration::from_millis(400));
        let k = r.screen(json!({})).unwrap().0.width as f32 / m.w;
        let (b, _) = run(&r, json!([{ "do": "type", "at": [m.w / 2.0 * k, 300.7 * k], "text": "Oak" }]));
        let f = b.failed.unwrap_or_else(|| panic!("{m:?}: it worked"));
        assert!(f.error.code == Code::AmbiguousTarget && !f.sent && f.error.detail.matches("at [").count() == 2, "{m:?}: {f:?}");
        assert_eq!(r.sim.ui(|u| u.page::<Lines>().touched), 0, "{m:?}");
    }
}

#[test]
fn switches_are_set_once_and_only_if_needed() {
    for (k, style) in STYLES.iter().enumerate() {
        let r = on(Model::ALL[k % 3], &format!("switch 1 s{k}{style}"));
        if style.contains("rtl") {
            // Latin words on a mirrored page of an English phone: nobody can say which side is on
            let (_, label, is) = lab(&r, |l| l.switches())[0].clone();
            let f = bad(&r, json!([{ "do": "set_switch", "text": label, "on": !is }]), Code::TargetNotFound);
            assert!(!f.sent && lab(&r, |l| l.pressed.is_empty()));
            r.sim.ui(|u| u.language = "ar");
            r.call(proto::wire::Call::Phones(PhonesArgs::default())).unwrap();
        }
        // the fifth is white on white in the dark, which nobody can see
        let all: Vec<_> = lab(&r, |l| l.switches()).into_iter().take(if style.contains("light") { 6 } else { 4 }).collect();
        for (name, label, is) in &all {
            good(&r, json!([{ "do": "set_switch", "text": label, "on": is }]));
            assert_eq!(lab(&r, |l| l.pressed.get(name).copied()), None, "{style}: {name} stood right already");
            good(&r, json!([{ "do": "set_switch", "text": label, "on": !is }]));
            assert_eq!(lab(&r, |l| (l.is_on(name), l.pressed[name])), (!is, 1), "{style}: {name}");
        }
    }
}

/// Colours turned round: nothing may be read the wrong way, and nothing pressed on that.
#[test]
fn an_inverted_screen_is_left_alone_or_done_right() {
    for (k, style) in ["", " light"].iter().enumerate() {
        let r = on(Model::ALL[k + 1], &format!("switch 1 s7{style}"));
        r.sim.ui(|u| u.dark = true);
        lab(&r, |l| l.inverted = true);
        std::thread::sleep(Duration::from_millis(300));
        for (name, label, is) in lab(&r, |l| l.switches()).into_iter().take(6) {
            let (b, _) = run(&r, json!([{ "do": "set_switch", "text": label, "on": !is }]));
            let (now, times) = lab(&r, |l| (l.is_on(&name), l.pressed.get(&name).copied().unwrap_or(0)));
            assert!(times <= 1 && (!b.ok || now != is), "{style}: {name}, {b:?}");
        }
    }
}

#[test]
fn switches_with_a_will_of_their_own() {
    let r = on(Model::PLUS, "switch 2");
    let was = lab(&r, |l| l.switches());
    let row = |i: usize| (was[i].0.clone(), was[i].1.clone(), was[i].2);
    // asks: left open, not answered
    let (name, label, is) = row(5);
    let f = bad(&r, json!([{ "do": "set_switch", "text": label, "on": !is }]), Code::Interrupted);
    assert!(f.error.detail.contains("Really change") && lab(&r, |l| l.answers.is_empty() && l.pressed[&name] == 1), "{f:?}");
    good(&r, json!([{ "do": "answer", "text": "Leave" }]));
    // goes back after a second
    let (name, label, is) = row(6);
    let f = bad(&r, json!([{ "do": "set_switch", "text": label, "on": !is }]), Code::NotConfirmed);
    assert!(f.error.detail.contains("then back") && lab(&r, |l| l.pressed[&name] == 1), "{f:?}");
    // changes when the server says so
    let (name, label, is) = row(7);
    good(&r, json!([{ "do": "set_switch", "text": label, "on": !is }]));
    assert_eq!(lab(&r, |l| (l.is_on(&name), l.pressed[&name])), (!is, 1));
    // greyed out
    let (_, label, is) = row(8);
    bad(&r, json!([{ "do": "set_switch", "text": label, "on": !is }]), Code::NotConfirmed);
    // its name takes more than one line
    let (name, label, is) = row(1);
    good(&r, json!([{ "do": "set_switch", "text": label, "on": !is }]));
    assert_eq!(lab(&r, |l| (l.is_on(&name), l.pressed[&name])), (!is, 1));
    // no switch at all
    let (name, label, _) = row(3);
    let f = bad(&r, json!([{ "do": "set_switch", "text": label, "on": true }]), Code::TargetNotFound);
    assert!(!f.sent && lab(&r, |l| !l.pressed.contains_key(&name)));
}

fn code_page(line: &str) -> Rig {
    let r = on(Model::PRO, line);
    lab(&r, |l| l.secret = "471147".into());
    r
}

fn note(r: &Rig, app: &str, title: &str, text: &str) {
    r.sim.notify(Notification { id: 7 + text.len() as u32, app_id: format!("com.test.{}", app.to_lowercase()), app: app.into(), title: title.into(), subtitle: String::new(), message: text.into(), date: String::new(), category: "other".into(), pre_existing: false, positive: None, negative: None });
}

const CODE: &str = "471147";

/// Whatever comes back, in pictures or in words, now or in the calls after it.
fn nothing_shows_it(r: &Rig, a: &Answer) {
    assert!(!a.body.to_string().contains(CODE), "{}", a.body);
    for args in [json!({ "detail": "text" }), json!({ "detail": "elements" }), json!({ "find": CODE })] {
        let a = r.call(proto::wire::Call::Screen(serde_json::from_value(args).unwrap())).unwrap();
        let s: String = a.body.to_string().chars().filter(char::is_ascii_digit).collect();
        assert!(!s.contains(CODE) && !a.body.to_string().contains(CODE), "{}", a.body);
    }
}

#[test]
fn a_code_goes_into_its_field_and_nowhere_else() {
    for line in ["code 1", "code 1 light rtl", "code 2", "code 2 light"] {
        let r = code_page(line);
        note(&r, "Garden", "Orchard", "Your code is 471147");
        note(&r, "Other", "Somebody", "Your code is 999999");
        let f = bad(&r, json!([{ "do": "type", "into": "Code", "code_from": "Garden" }]), Code::NotPermitted);
        assert!(!f.sent);
        let (b, a) = run(&r, json!([{ "do": "type", "into": "Code", "code_from": "Garden", "confirm": true }]));
        assert!(b.ok, "{line}: {b:?}");
        assert_eq!(lab(&r, |l| l.entered.clone()), [CODE], "{line}: {}", told(&r));
        nothing_shows_it(&r, &a);
        assert!(b.notes.iter().any(|n| n.contains("Garden")), "{:?}", b.notes);
    }
}

#[test]
fn a_page_that_moves_on_by_itself_is_told() {
    let r = code_page("code 2");
    lab(&r, |l| l.moves_on = true);
    note(&r, "Garden", "Orchard", "Your code is 471147");
    let b = good(&r, json!([{ "do": "type", "into": "Code", "code_from": "Garden", "confirm": true }]));
    assert!(b.notes.iter().any(|n| n.contains("moved on")), "{:?}", b.notes);
}

/// Which code is the right one is tested where codes are read. Without one nothing is typed.
#[test]
fn without_a_code_nothing_is_typed() {
    let r = code_page("code 1");
    note(&r, "Other", "Somebody", "Your code is 999999");
    let f = bad(&r, json!([{ "do": "type", "into": "Code", "code_from": "Garden", "confirm": true, "timeout_ms": 300 }]), Code::WaitTimeout);
    assert!(!f.sent);
    has(&r, &[]);
}

#[test]
fn digits_typed_as_a_text_fill_the_boxes() {
    for line in ["code 2", "code 2 light rtl"] {
        let r = code_page(line);
        good(&r, json!([{ "do": "type", "into": "Code", "text": "204816" }]));
        assert_eq!(lab(&r, |l| l.entered.clone()), ["204816"], "{}", told(&r));
    }
}

/// The readers alone on the same pages, so that a fault of theirs isn't looked for in the steps.
#[test]
fn the_readers_see_what_the_pages_show() {
    let mut wrong = Vec::new();
    let mut see = |model: Model, line: &str, wait: u64| {
        let sim = Sim::new(testkit::Config { model, ..Default::default() });
        sim.wake().unwrap();
        show(&sim, line);
        // it lies over some of them, and the steps move it away
        sim.ui(|u| u.assist_y = if line.starts_with("ask") { u.model.h - 240.0 } else { 40.0 });
        std::thread::sleep(Duration::from_millis(wait + 300));
        assert!(eventually(|| sim.latest().is_some()));
        let f = sim.latest().unwrap();
        let lines = vision::Ocr::read(&sim.ocr(), &f.planes(), None);
        let p = f.planes();
        let at = format!("{line}, {} wide", p.width);
        match line.split(' ').next().unwrap() {
            "form" => {
                let whole = |n: &str| lines.iter().any(|x| x.text == n && x.bounds.y < p.height as f32 - 90.0 * model.scale);
                for name in ["Tree", "Bed", "Colour", "Pots"].iter().filter(|n| whole(n)) {
                    let r = vision::field_for(&p, &lines, name);
                    let twins = line.starts_with("form 6") && *name == "Tree";
                    if line.starts_with("form 6") && *name == "Bed" {
                        continue;
                    }
                    if !(matches!(r, vision::FieldFor::One(_)) && !twins || matches!(r, vision::FieldFor::Several(_)) && twins) {
                        wrong.push(format!("{at}: {name}: {r:?}"));
                    }
                }
            }
            "ask" => {
                let want = sim.ui(|u| u.page::<Lab>().labels());
                let got = vision::popup(&p, &lines, None).map(|q| q.buttons.iter().map(|b| b.label.clone()).collect::<Vec<_>>());
                if got.as_ref().is_none_or(|g| want.iter().any(|w| !g.contains(w)) || g.len() != want.len()) {
                    wrong.push(format!("{at}: {want:?} read as {got:?}"));
                }
            }
            _ => {
                let hint = line.contains("rtl").then_some(true);
                let got = vision::switches(&p, &lines, hint);
                // one that is greyed out and off is as pale as its track, and one that is cut off is none
                let whole = |n: &str| lines.iter().any(|x| x.text == n && x.bounds.bottom() < p.height as f32 - 20.0 * model.scale);
                for (_, label, on) in sim.ui(|u| u.page::<Lab>().switches()).into_iter().filter(|s| whole(&s.1) && !sim.ui(|u| u.page::<Lab>().greyed(&s.0)) && (line.contains("light") || !["Blackberry", "Date", "Grapefruit", "Lime"].contains(&&*s.1))) {
                    let g = got.iter().find(|g| g.label.as_deref() == Some(&label));
                    if g.and_then(|g| g.on) != Some(on) {
                        wrong.push(format!("{at}: {label} {on}: {g:?}"));
                    }
                }
            }
        }
    };
    for model in Model::ALL {
        for style in STYLES {
            (1..=6).for_each(|n| see(model, &format!("form {n}{style}"), 0));
            [1, 2, 3, 4, 5, 6, 10, 11].iter().for_each(|n| see(model, &format!("ask {n}{style}"), 700));
            see(model, &format!("switch 1{style}"), 0);
        }
    }
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
}

/// A row that seems to have no value goes out as a picture. The reader missed a typed code there: it is painted over, so the
/// pictures of two codes are the same.
#[test]
fn a_row_with_an_unread_code_shows_none() {
    let row = |code: &str| {
        let r = on(Model::PRO, "code 1");
        lab(&r, |l| {
            l.secret = code.into();
            l.labels_in_front();
        });
        note(&r, "Garden", "Orchard", &format!("Your code is {code}"));
        good(&r, json!([{ "do": "type", "into": "Code", "code_from": "Garden", "confirm": true }]));
        assert_eq!(lab(&r, |l| l.entered.clone()), [code]);
        r.sim.never_read(code);
        // what was read before is remembered with its picture, so there has to be a new one
        lab(&r, |l| l.focus = None);
        std::thread::sleep(Duration::from_millis(700));
        let (b, a) = run(&r, json!([{ "do": "read", "text": "Code" }]));
        assert!(b.ok && !a.body.to_string().contains(code), "{b:?}");
        assert!(b.notes.iter().any(|n| n.contains("Nothing was read beside")), "{b:?}");
        (a.images[0].width, a.images[0].height, a.images[0].data.to_vec())
    };
    assert!(row(CODE) == row("582936"), "the pictures tell the codes apart");
}

/// An app may log its field with every digit or letter that comes. The whole code is taken out of any answer, wherever it stands.
#[test]
fn the_log_gives_no_part_of_a_typed_code() {
    let r = code_page("code 1");
    note(&r, "Garden", "Orchard", "Your code is 471147");
    let with = |process: &str, steps: Value| {
        let actions: Vec<Action> = steps.as_array().unwrap().iter().map(|a| proto::item::action(a.clone()).unwrap()).collect();
        let args = BatchArgs { actions, observe: Some(Observe::None), log: Some(LogWish { process: Some(process.into()), ..LogWish::default() }), ..BatchArgs::default() };
        let b: BatchResult = serde_json::from_value(r.call(proto::wire::Call::Batch(args)).unwrap().body).unwrap();
        assert!(b.ok, "{b:?}");
        b.log
    };
    let quick = || {
        let t = std::time::Instant::now();
        with("Garden", json!([{ "do": "wait", "ms": 20 }]));
        t.elapsed()
    };
    let usual = quick();
    let log = with("Garden", json!([{ "do": "wait", "ms": 20 }, { "do": "type", "into": "Code", "code_from": "Garden", "confirm": true }, { "do": "wait", "ms": 20 }]));
    assert_eq!(lab(&r, |l| l.entered.clone()), [CODE]);
    assert!(log[0].starts_with("0|Garden|") && !log.iter().any(|l| l.starts_with("1|") || l.starts_with("2|")), "{log:?}");
    // the next one waits until no late line of it can come any more
    let now = quick();
    assert!(now > usual + Duration::from_secs(3), "{now:?}, and {usual:?} without a secret before it");
    assert!(log.iter().any(|l| l.contains("from step 1 on are left out")), "{log:?}");
    let secret = with("Garden", json!([{ "do": "wait", "ms": 20 }, { "do": "type", "text": "quince jam", "sensitive": true }]));
    assert!(secret[0].starts_with("0|Garden|") && !secret.iter().any(|l| l.starts_with("1|")), "{secret:?}");
    let plain = with("Garden", json!([{ "do": "wait", "ms": 20 }, { "do": "type", "text": "7" }]));
    assert!(plain.iter().any(|l| l.starts_with("1|Garden|")), "{plain:?}");
    // later the log is there again, without the code
    let log = with("Garden 471147", json!([{ "do": "wait", "ms": 20 }]));
    assert!(log[0].starts_with("0|Garden") && !log.iter().any(|l| l.contains(CODE)), "{log:?}");
}

/// The same by the `logs` tool, which any client can call beside it, before, during and right after the typing.
#[test]
fn nobody_reads_along_while_a_secret_is_typed() {
    let (code, text) = (json!({ "do": "type", "into": "Code", "code_from": "Garden", "confirm": true }), json!({ "do": "type", "into": "Code", "text": "582936", "sensitive": true }));
    // on a phone lines came up to 2 s late
    for (secret, late) in [(code.clone(), 0.0), (text, 0.0), (code.clone(), 3.0), (code, 4.0)] {
        let r = code_page("code 1");
        r.sim.ui(|u| u.logs_late = late);
        note(&r, "Garden", "Orchard", "Your code is 471147");
        let read = |seconds: u32| {
            let c = proto::wire::Call::Logs { phone: None, cmd: LogsCmd::System { seconds: Some(seconds), process: Some("Garden".into()), contains: None, max_lines: Some(5000) } };
            r.call_as(&client(2, "somebody else"), c, &|| false).unwrap().body
        };
        let (long, short) = std::thread::scope(|s| {
            let long = s.spawn(|| read(20));
            std::thread::sleep(Duration::from_millis(500));
            let short = s.spawn(|| {
                assert!(eventually(|| !r.sim.ui(|u| u.typed_text()).is_empty()));
                read(1)
            });
            good(&r, json!([{ "do": "wait", "ms": 200 }, secret, { "do": "wait", "ms": 300 }, { "do": "wait", "ms": 300 }]));
            (long.join().unwrap(), short.join().unwrap())
        });
        // a part of either: "4", "47" and so on
        let part = |v: &Value| v["lines"].as_array().unwrap().iter().filter(|l| (1..6).any(|n| [CODE, "582936"].iter().any(|c| l.as_str().unwrap().contains(&format!("'{}'", &c[..n]))))).count();
        assert_eq!((part(&long), part(&short)), (0, 0), "{secret}");
        assert!(long["note"].as_str().is_some_and(|n| n.contains("a code or a sensitive text was typed")), "{secret}");
        assert!(short["lines"].as_array().unwrap().is_empty() && short["note"].is_string(), "{secret}: {short}");
        // before it and long after it there are lines
        let empty = long["lines"].as_array().unwrap().iter().filter(|l| l.as_str().unwrap().contains("''")).count();
        assert!(empty > 0 && long["lines"].as_array().unwrap().len() > empty, "{secret}");
        assert!(read(1)["note"].is_null(), "{secret}");
    }
}
