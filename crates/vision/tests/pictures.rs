//! The readers on real pictures: pages of our own test app on an iPhone, black where the status bar and the app's header
//! were. What is on them is known from the app's log.
//! The pictures come from a phone and stay out of this branch. Put them into `tests/pictures`, then run with `--ignored`.

#[path = "../examples/picture/mod.rs"]
mod picture;

use picture::Picture;
use vision::*;

fn open(name: &str) -> Picture {
    Picture::open(&format!("{}/tests/pictures/{name}.png", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// None on a PC whose Windows can't read English.
fn read(p: &Picture) -> Option<Vec<TextLine>> {
    Some(WindowsOcr::new(&["en-US"]).ok()?.read(&p.planes(), None))
}

/// Which of the page's switches are on. Those between are drawn off.
const ON: [&str; 7] = ["Apple", "Apricot", "Banana", "Cherry", "Coconut", "Elderberry", "Guava"];

#[test]
#[ignore = "its pictures are only in branch pkg-vision"]
fn switches_in_both_directions() {
    for (name, right) in [("switch-1", false), ("switch-1-light-rtl", true)] {
        let p = open(name);
        let Some(lines) = read(&p) else { return };
        let v = switches(&p.planes(), &lines, Some(right));
        // white on a white track isn't seen
        assert!(v.len() >= 15, "{name}: {}", v.len());
        for s in v {
            let label = s.label.as_deref().unwrap();
            assert_eq!(s.on, Some(ON.contains(&label) || label == "Blackberry"), "{name} {label}: {}", s.why);
        }
    }
}

/// The app turned this page's rows and not its switches.
#[test]
#[ignore = "its pictures are only in branch pkg-vision"]
fn switches_that_contradict_their_page_are_unknown() {
    let p = open("switch-1-rtl");
    let Some(lines) = read(&p) else { return };
    let v = switches(&p.planes(), &lines, Some(true));
    assert!(v.len() >= 15 && v.iter().all(|s| s.on.is_none()), "{v:?}");
}

#[test]
#[ignore = "its pictures are only in branch pkg-vision"]
fn a_question_and_none() {
    let p = open("ask-2-light-ask");
    let Some(lines) = read(&p) else { return };
    let q = popup(&p.planes(), &lines, None).expect("the question");
    // the text reader takes OK for 0K
    assert!(q.buttons.len() == 2 && q.button("Cancel").is_some() && q.text.contains("Water the bed"), "{q:?}");
    let p = open("form-3");
    assert_eq!(popup(&p.planes(), &read(&p).unwrap(), None), None);
}

/// Arabic on a PC whose Windows reads only English: one button gives nothing, the other rubbish.
#[test]
#[ignore = "its pictures are only in branch pkg-vision"]
fn a_question_that_cant_be_read_offers_nothing() {
    let p = open("ask-2-ar-light-ask");
    let Some(lines) = read(&p) else { return };
    if lines.iter().any(|l| l.text.chars().any(|c| ('\u{600}'..='\u{6ff}').contains(&c))) {
        return;
    }
    let q = popup(&p.planes(), &lines, None).expect("the question");
    assert!(q.buttons.len() == 2 && q.buttons.iter().all(|b| b.label.is_empty()) && q.button("").is_none(), "{q:?}");
}

#[test]
#[ignore = "its pictures are only in branch pkg-vision"]
fn sliders_with_a_picture_and_of_an_apps_own() {
    for (name, x, y, share) in [("slide-9", 91.0, 233.7, 0.15), ("slide-9", 159.5, 404.2, 0.35), ("slide-16", 89.4, 235.3, 0.15), ("slide-16", 159.5, 371.2, 0.35)] {
        let s = slider(&open(name).planes(), (x * 3.0, y * 3.0)).unwrap();
        assert!((s.share - share).abs() < 0.02 && (s.share - share).abs() <= s.within + 0.002, "{name} {share}: {s:?}");
    }
}

#[test]
#[ignore = "its pictures are only in branch pkg-vision"]
fn a_wheel_with_date_and_time() {
    let p = open("wheel-12");
    let Some(lines) = read(&p) else { return };
    let w = picker(&p.planes(), &lines, (214.0 * 3.0, 321.0 * 3.0)).unwrap().wheels;
    assert_eq!(w.len(), 4);
    for (w, want) in w.iter().zip(["Wed Mar 1", "9", "35", "AM"]) {
        assert!(w.value.as_deref().is_none_or(|v| v == want), "{w:?}");
    }
}

/// In these the text reader leaves out 9, 10, 14 and 18 where they stand in the middle.
#[test]
#[ignore = "its pictures are only in branch pick-read"]
fn short_numbers_of_a_wheel_are_read_again() {
    let Ok(ocr) = WindowsOcr::new(&["en-US"]) else { return };
    let reader = Reader::with_engine(std::sync::Arc::new(ocr));
    let all: [(&str, &[&str]); 5] =
        [("wheel-8", &["9", "35", "AM"]), ("wheel-10-light", &["9", "35", "AM"]), ("wheel-9-s4", &["18", "20"]), ("wheel-3-s2", &["10"]), ("wheel-9-s7-light", &["14", "00"])];
    let mut unread = 0;
    for (name, want) in all {
        let p = open(name);
        let lines = read(&p).unwrap();
        let again = |v: &[Rect]| reader.read_each(&p.planes(), v).unwrap();
        let w = picker_again(&p.planes(), &lines, (642.0, 541.0), &again).unwrap().wheels;
        assert_eq!(w.len(), want.len(), "{name}");
        for (w, want) in w.iter().zip(want) {
            println!("{name} {want}: {:?} {}, {:?}", w.value, w.why, w.rows.iter().map(|r| (r.by, r.text.as_deref())).collect::<Vec<_>>());
            assert!(w.value.as_deref().is_none_or(|v| v == *want), "{name} {want}: {w:?}");
            unread += w.value.is_none() as u32;
        }
    }
    // Windows' reader is not the same on every PC
    assert!(unread <= 2, "{unread} of 11");
}

#[test]
#[ignore = "its pictures are only in branch pkg-vision"]
fn nothing_there_is_no_find() {
    for name in ["switch-1", "switch-1-light-rtl", "switch-1-rtl", "form-3", "slide-9", "slide-16", "wheel-12"] {
        let p = open(name);
        let Some(lines) = read(&p) else { return };
        assert_eq!(back_arrow(&p.planes(), &lines, None), Back::None, "{name}");
        assert_eq!(keyboard(&p.planes()), None, "{name}");
        assert!(floating(&p.planes()).is_none_or(|f| f.sure < 0.8), "{name}");
    }
}
