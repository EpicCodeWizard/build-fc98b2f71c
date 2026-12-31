//! Errors speak of places in a picture, so there has to be one.

mod common;

use common::*;
use proto::wire::Call;
use proto::*;
use serde_json::json;

#[test]
fn a_batch_in_trouble_always_comes_with_a_picture() {
    let r = rig();
    for default in [None, Some(Observe::Text), Some(Observe::Elements), Some(Observe::None)] {
        r.call(Call::Phones(PhonesArgs { default_view: default.or(Some(Observe::Image)) })).unwrap();
        for observe in ["image", "text", "elements", "none"] {
            let (b, a) = r.batch_observe(json!([{ "do": "tap", "text": "Nowhere", "timeout_ms": 100 }]), observe);
            assert!(b.failed.is_some() && a.images.len() == 1 && b.view.is_some(), "{default:?} {observe}: {b:?}");
        }
        let (b, a) = r.batch_observe(json!([{ "do": "wait", "ms": 20 }]), "none");
        assert!(b.failed.is_none() && a.images.is_empty() && b.view.is_none(), "{b:?}");
    }
    // not sure is trouble too: a Home Screen without names, and Spotlight, which could prove it, does not open
    r.sim.ui(|u| (u.nameless, u.deaf) = (true, 1000));
    let (b, a) = r.batch_observe(json!([{ "do": "home" }]), "text");
    assert!(b.notes.iter().any(|n| n.starts_with("Not sure")) && a.images.len() == 1, "{b:?}");
}

#[test]
fn the_error_that_says_by_its_position_in_the_image_has_one() {
    let r = rig();
    r.call(Call::Phones(PhonesArgs { default_view: Some(Observe::Text) })).unwrap();
    let (b, a) = r.batch_observe(json!([{ "do": "system_menu", "item": "shake" }]), "text");
    let f = b.failed.expect("the button isn't known yet");
    assert!(f.error.detail.contains("position in the image") && a.images.len() == 1, "{f:?}");
}
