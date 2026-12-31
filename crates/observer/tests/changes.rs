//! `observe: "changes"`: only what differs from the last whole view, and never "as before" when it isn't.

mod common;

use common::*;
use pipe::Service;
use proto::wire::Call;
use proto::*;
use serde_json::json;
use testkit::PRIVATE;

fn look(r: &Rig) -> (View, bool) {
    let (b, a) = r.batch_observe(json!([{ "do": "wait_for", "stable": true }]), "changes");
    assert!(b.ok, "{b:?}");
    (b.view.unwrap(), !a.images.is_empty())
}

#[test]
fn only_what_differs_is_told_after_a_whole_view() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    // it holds the picture of `open_app`: the first answer can be the ordinary "unchanged", and counts as the whole view
    let (first, image) = look(&r);
    assert!(!image && first.unchanged && first.text.is_none(), "{first:?}");
    // nothing happened: the ordinary "unchanged", which is shorter than any words about it
    let (same, image) = look(&r);
    assert!(!image && same.unchanged && same.note.is_none() && same.text.is_none(), "{same:?}");
    // the clock turns over: two words, and no picture
    r.sim.ui(|u| u.clock = "10:58".into());
    let (told, image) = look(&r);
    let text = told.text.clone().unwrap_or_default();
    assert!(!image && text.contains("10:58") && text.lines().any(|l| l.starts_with("- ")), "{told:?}");
    assert!(told.note.as_deref().unwrap().contains(&format!("since frame {}", first.frame_id)), "{told:?}");
    // told against the same frame and not against the answer before, and after three of them the whole again
    let (third, image) = look(&r);
    assert!(!image && third.text.unwrap().contains("10:58"));
    assert!(!look(&r).1);
    let (whole, image) = look(&r);
    assert!(image && whole.text.is_none(), "{whole:?}");
}

#[test]
fn a_change_without_words_brings_the_picture() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    look(&r);
    // only the switch moves
    r.sim.ui(|u| u.on.insert("Airplane Mode".into()));
    let (v, image) = look(&r);
    assert!(image && v.text.is_none(), "{v:?}");
}

#[test]
fn another_client_has_no_earlier_view_and_gets_the_whole() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    look(&r);
    let other = client(2, "other");
    r.obs.client_gone(&r.me);
    let a = r.call_as(&other, batch(json!([{ "do": "wait_for", "stable": true }]), "changes"), &|| false).unwrap();
    assert_eq!(a.images.len(), 1);
}

/// Lines of Spotlight's lower part are nobody's, in words as little as in a picture.
#[test]
fn spotlight_is_not_told_in_lines() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    look(&r);
    r.good(json!([{ "do": "home" }]));
    let (_, a) = r.batch_observe(json!([{ "do": "spotlight" }]), "changes");
    let said = a.body.to_string();
    assert!(!PRIVATE.iter().any(|p| said.contains(p)), "{said}");
}

/// A text client gets the whole as text, and the next time only what differs.
#[test]
fn text_views_are_whole_views_too() {
    let r = rig();
    r.call(Call::Phones(PhonesArgs { default_view: Some(Observe::Text) })).unwrap();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    r.batch_observe(json!([{ "do": "wait_for", "stable": true }]), "text");
    r.sim.ui(|u| u.clock = "10:58".into());
    let (v, image) = look(&r);
    assert!(!image && v.text.unwrap().contains("10:58"));
}

/// Words don't show a switch. A text view in between is nothing that a client with pictures can be told against.
#[test]
fn a_text_view_hides_no_change_from_a_client_with_pictures() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    look(&r);
    r.sim.ui(|u| u.on.insert("Airplane Mode".into()));
    r.batch_observe(json!([{ "do": "wait_for", "stable": true }]), "text");
    let (v, image) = look(&r);
    assert!(image && v.text.is_none(), "{v:?}");
}

/// The whole comes in the client's own form: elements stay elements.
#[test]
fn an_elements_client_gets_elements() {
    let r = rig();
    r.call(Call::Phones(PhonesArgs { default_view: Some(Observe::Elements) })).unwrap();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    let (v, image) = look(&r);
    assert!(!image && !v.elements.is_empty(), "{v:?}");
}

/// "Unchanged" after words about a change that was taken back would read as if the words still held.
#[test]
fn what_was_told_and_taken_back_is_told_as_undone() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    look(&r);
    let mut was = String::new();
    r.sim.ui(|u| was = std::mem::replace(&mut u.clock, "10:58".into()));
    assert!(look(&r).0.text.is_some());
    r.sim.ui(|u| u.clock = was.clone());
    let (v, image) = look(&r);
    assert!(!image && v.unchanged && v.note.as_deref().is_some_and(|n| n.contains("undone")), "{v:?}");
    assert!(look(&r).0.note.is_none(), "said once");
}

/// Image tokens as models count them (pixels / 750), text by four letters each. Printed, not judged.
#[test]
fn tokens_of_usual_tasks() {
    let tasks: [(&str, Vec<serde_json::Value>); 5] = [
        ("read a settings page", vec![json!({ "do": "open_app", "name": "Settings" }), json!({ "do": "tap", "text": "General" }), json!({ "do": "tap", "text": "About" })]),
        ("write a note", vec![json!({ "do": "open_app", "name": "Notes" }), json!({ "do": "wait_for", "stable": true }), json!({ "do": "wait_for", "stable": true })]),
        ("wait and look", vec![json!({ "do": "open_app", "name": "Settings" }), json!({ "do": "wait_for", "stable": true }), json!({ "do": "wait_for", "stable": true }), json!({ "do": "wait_for", "stable": true })]),
        ("press a counter", vec![json!({ "do": "open_app", "name": "Settings" }), json!({ "do": "scroll_to", "text": "Developer Notes" }), json!({ "do": "tap", "text": "Developer Notes" }), json!({ "do": "tap", "text": "Count" }), json!({ "do": "tap", "text": "Count" }), json!({ "do": "tap", "text": "Count" })]),
        ("write in pieces", vec![json!({ "do": "open_app", "name": "Notes" }), json!({ "do": "tap", "text": "Tap to write" }), json!({ "do": "type", "text": "Buy milk" }), json!({ "do": "type", "text": " and bread" }), json!({ "do": "type", "text": " today" })]),
    ];
    for (name, steps) in tasks {
        let mut sums = Vec::new();
        for observe in ["image", "changes"] {
            let r = rig();
            let mut tokens = 0;
            for s in &steps {
                let (b, a) = r.batch_observe(json!([s]), observe);
                if !b.ok {
                    println!("TOKENS {name} {observe}: step {s} failed: {:?}", b.failed);
                }
                let v = b.view.unwrap_or_default();
                tokens += a.images.iter().map(|i| i.width * i.height / 750).sum::<u32>();
                tokens += (v.text.map_or(0, |t| t.len()) + v.note.map_or(0, |n| n.len())) as u32 / 4 + 12;
            }
            sums.push(tokens);
        }
        println!("TOKENS {name}: image {} changes {} ({} steps)", sums[0], sums[1], steps.len());
        assert!(sums[1] <= sums[0], "never worse than the ordinary answer. {name}: {sums:?}");
    }
}
