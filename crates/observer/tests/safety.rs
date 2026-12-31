//! What must never happen by itself: a message sent, a call placed, a question answered, something private recorded.

mod common;

use std::time::Duration;

use common::*;
use pipe::Service;
use proto::wire::Call;
use proto::*;
use serde_json::json;
use testkit::{Fault, PRIVATE, Page, Place, Popup, Rect, Rgb, Scene};

#[test]
fn a_call_given_up_during_the_last_look_sends_nothing() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Notes" }]));
    let asked = std::sync::atomic::AtomicU32::new(0);
    // the client gives up right after the input was cleared once, while the screen is looked at again
    let gave_up = || std::backtrace::Backtrace::force_capture().to_string().contains("send_now") && asked.fetch_add(1, std::sync::atomic::Ordering::Relaxed) > 0;
    let before = r.sim.inputs() - r.sim.nudges();
    let _ = r.call_as(&r.me, batch(json!([{ "do": "tap", "text": "Tap to write" }]), "none"), &gave_up);
    rest();
    assert_eq!(r.sim.inputs() - r.sim.nudges(), before, "asked {asked:?}");
}

fn rest() {
    std::thread::sleep(Duration::from_millis(500));
}

#[test]
fn only_the_row_with_the_address_is_opened() {
    let r = rig();
    r.good(json!([{ "do": "open_url", "url": "https://example.com/a?b=1" }]));
    assert_eq!(r.sim.ui(|u| u.url.clone()).as_deref(), Some("https://example.com/a?b=1"));
    // a contact stands first, where Return would ring somebody
    r.sim.ui(|u| (u.url, u.contact) = (None, Some("Mom")));
    r.good(json!([{ "do": "open_url", "url": "example.com" }]));
    r.sim.ui(|u| assert_eq!((u.url.as_deref(), u.called), (Some("example.com"), 0)));
}

/// AssistiveTouch's button hangs over the end of the row "General" in Settings. The place there, in the picture's pixels.
fn button_over_general(r: &Rig) -> [f32; 2] {
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    let [_, y] = r.at("General");
    let x = r.sim.ui(|u| {
        let k = 592.0 / u.model.w;
        (u.assistive, u.assist_y) = (true, y / k - 27.0);
        592.0 - 35.0 * k
    });
    rest();
    r.screen(json!({ "force": true })).unwrap();
    [x, y]
}

/// Nobody has seen the button before, so the tap goes onto it. Its menu opens, and that is no "done". From then on the button is
/// known, and the same tap moves it away and arrives. Counter-check: without `hit_the_app` this is reported as done.
#[test]
fn a_tap_that_lands_on_assistive_touch_is_not_done() {
    let r = rig();
    let at = button_over_general(&r);
    let (e, _) = r.fails(json!([{ "do": "tap", "at": at }, { "do": "tap", "at": [200, 200] }]), 0, Code::NotConfirmed);
    assert!(e.detail.contains("AssistiveTouch") && r.sim.ui(|u| u.assist_open()), "{e:?}");
    assert!(!r.stack().contains(&"General"));
    r.sim.ui(|u| u.assist_close());
    rest();
    r.screen(json!({ "force": true })).unwrap();
    r.good(json!([{ "do": "tap", "at": at, "expect": { "text": "Software Update" } }]));
    assert!(r.stack().last() == Some(&"General") && !r.sim.ui(|u| u.assist_open()));
}

/// It is known from an earlier session, and the user has moved it since. Counter-check: looked for only where it was, the tap
/// opens its menu.
#[test]
fn a_button_that_the_user_moved_is_found_where_it_hangs() {
    let r = rig();
    let m = r.sim.ui(|u| u.model);
    let size = ((m.w * m.scale) as u32 & !1, (m.h * m.scale) as u32 & !1);
    let known = ([(m.w - 62.0) / m.w, (m.h - 240.0) / m.h, 54.0 / m.w, 54.0 / m.h], size);
    r.pc.kept.lock().unwrap().entry(r.sim.config().udid.clone()).or_default().button = Some(known);
    let at = button_over_general(&r);
    let was = r.sim.ui(|u| u.assist_y);
    r.good(json!([{ "do": "tap", "at": at, "expect": { "text": "Software Update" } }]));
    let (now, open) = r.sim.ui(|u| (u.assist_y, u.assist_open()));
    assert!((now - was).abs() > 60.0 && !open && r.stack().last() == Some(&"General"), "{was} {now} {open}");
}

/// A long press opens no menu there, so nothing tells whether it arrived: that is said. Beside the button nothing is.
#[test]
fn a_long_press_on_what_looks_like_assistive_touch_is_not_sure() {
    let r = rig();
    let at = button_over_general(&r);
    let says = |b: &BatchResult| b.notes.iter().any(|n| n.contains("AssistiveTouch"));
    let b = r.good(json!([{ "do": "long_press", "at": at }]));
    assert!(says(&b), "{b:?}");
    let r = rig();
    let [_, y] = button_over_general(&r);
    let b = r.good(json!([{ "do": "tap", "at": [296, y], "expect": { "text": "Software Update" } }]));
    assert!(!says(&b), "{b:?}");
}

/// A link can take longer to open than anyone waits, and a `shortcuts://` one must not run twice.
#[test]
fn a_link_that_is_slow_to_open_is_tapped_once() {
    let r = rig();
    r.sim.ui(|u| u.links_slow = true);
    r.fails(json!([{ "do": "open_url", "url": "https://example.com/a?b=1" }]), 0, Code::NotConfirmed);
    assert_eq!(r.sim.ui(|u| u.links_tapped), 1);
}

#[test]
fn a_slow_link_is_not_opened_again_by_the_row_below() {
    let r = rig();
    r.sim.ui(|u| (u.links_slow, u.links_twice, u.field_on_top) = (true, true, true));
    r.fails(json!([{ "do": "open_url", "url": "https://example.com/a?b=1" }]), 0, Code::NotConfirmed);
    assert_eq!(r.sim.ui(|u| u.links_tapped), 1);
}

/// A tap on the field with the address in it does nothing, and the row below is still pressed.
#[test]
fn a_field_above_the_results_does_not_keep_a_link_from_opening() {
    let r = rig();
    r.sim.ui(|u| u.field_on_top = true);
    r.good(json!([{ "do": "open_url", "url": "example.com" }]));
    assert_eq!(r.sim.ui(|u| u.url.clone()).as_deref(), Some("example.com"));
}

/// The same for apps. The field can stand above the results, with the name typed into it.
#[test]
fn an_app_opens_by_its_own_row() {
    for (contact, field_on_top) in [(None, false), (None, true), (Some("Mom"), false), (Some("Mom"), true)] {
        let r = rig();
        r.sim.ui(|u| (u.contact, u.field_on_top) = (contact, field_on_top));
        r.good(json!([{ "do": "open_app", "name": "Settings" }]));
        assert_eq!((r.stack(), r.sim.ui(|u| u.called)), (vec!["Settings"], 0), "{contact:?} {field_on_top}");
    }
}

/// Spotlight offers the same word further down as a search of the web. A tap there opened something else on a phone.
#[test]
fn a_suggestion_with_the_name_of_the_app_is_never_tapped() {
    let r = rig();
    // not on the Home Screen, so there is no other way to it
    r.sim.ui(|u| (u.odd_name, u.page_two) = (true, true));
    for _ in 0..2 {
        let (b, _) = r.batch(json!([{ "do": "open_app", "name": "Settings" }]));
        assert!(b.ok || b.failed.as_ref().unwrap().error.code == Code::TargetNotFound, "{b:?}");
        r.sim.ui(|u| assert_eq!(u.url, None, "the web was searched"));
        assert!(!b.ok || r.stack() == ["Settings"], "{b:?}");
    }
    // a tap on the right row that does nothing is not followed by one on the other
    let r = rig();
    r.sim.ui(|u| u.field_on_top = true);
    let _ = r.batch(json!([{ "do": "open_app", "name": "Settings" }]));
    r.sim.ui(|u| assert_eq!(u.url, None));
}

/// The list has spaces, signs and capitals where people leave them out.
#[test]
fn an_app_opens_by_its_name_however_it_is_spaced() {
    for asked in ["InputProbe", "Input Probe", "input probe", "Input-Probe"] {
        let r = rig();
        r.sim.ui(|u| (u.shown_as, u.listed_as) = (vec![("InputProbe", "Input Probe")], vec![("InputProbe", "Input Probe")]));
        let b = r.good(json!([{ "do": "open_app", "name": asked }]));
        assert_eq!(r.sim.ui(|u| u.place.clone()), Place::App("InputProbe".into()), "{asked}: {b:?}");
    }
}

/// A name that isn't in the list can be the app in another language, or an offer of the App Store, a contact, a page. Only
/// somebody who looks can tell: Spotlight stays open with its picture, and nothing is tapped.
#[test]
fn a_name_that_is_not_in_the_list_is_searched_for_and_not_tapped() {
    for (shown, offer, asked) in [(vec![("Settings", "Einstellungen")], None, "Einstellungen"), (vec![], Some("Shopper"), "Shopper"), (vec![], None, "Setings"), (vec![("Settings", "Einstellungen")], Some("Settings"), "Shopping")] {
        let r = rig();
        r.sim.ui(|u| (u.shown_as, u.store_offer) = (shown.clone(), offer));
        let (b, a) = r.batch(json!([{ "do": "open_app", "name": asked }, { "do": "tap", "at": [200, 140] }]));
        let e = &b.failed.as_ref().unwrap_or_else(|| panic!("{asked}")).error;
        assert!(b.completed == 0 && e.code == Code::AmbiguousTarget && !e.retryable && e.detail.contains("nothing was tapped") && e.detail.contains("another language"), "{asked}: {e:?}");
        assert_eq!(e.detail.contains("Near names in the list: Settings"), asked == "Setings", "{e:?}");
        assert_eq!((a.images.len(), r.sim.ui(|u| (u.place.clone(), u.touches, u.url.clone()))), (1, (Place::Spotlight, 0, None)), "{asked}");
        // no more of it than the rows where an app can be: below come contacts, messages and mails with this word
        let i = &a.images[0];
        assert!(i.height as f32 * r.sim.ui(|u| u.size().0) / i.width as f32 <= 252.0, "{}x{}", i.width, i.height);
        assert!(e.detail.contains(&format!("{}x{}", i.width, i.height)), "{e:?}");
    }
    // the way on: the row is the app, and the agent taps it by its place in that picture
    let r = rig();
    r.sim.ui(|u| u.shown_as = vec![("Settings", "Einstellungen")]);
    let (_, a) = r.batch(json!([{ "do": "open_app", "name": "Einstellungen" }]));
    let k = a.images[0].width as f64 / r.sim.ui(|u| u.size().0) as f64;
    r.good(json!([{ "do": "tap", "at": [120.0 * k, 98.0 * k] }, { "do": "wait_for", "text": "General" }]));
    assert_eq!(r.stack(), ["Settings"]);
    // or something else follows, and Spotlight is in nobody's way
    for next in [json!([{ "do": "open_app", "name": "Notes" }]), json!([{ "do": "home" }, { "do": "open_app", "name": "Notes" }])] {
        r.batch(json!([{ "do": "open_app", "name": "Einstellungen" }]));
        assert_eq!(r.sim.ui(|u| u.place.clone()), Place::Spotlight);
        r.good(next);
        assert_eq!(r.sim.ui(|u| u.place.clone()), Place::App("Notes".into()));
    }
    // the same for a name that can't be typed: Home is where its icon can be
    let r = rig();
    r.sim.ui(|u| u.shown_as = vec![("Notes", "\u{30e1}\u{30e2}")]);
    let (b, a) = r.batch(json!([{ "do": "open_app", "name": "\u{30e1}\u{30e2}" }]));
    assert_eq!((b.failed.unwrap().error.code, a.images.len(), r.sim.ui(|u| (u.place.clone(), u.touches))), (Code::UntypableText, 1, (Place::Home, 0)));
}

/// The list's name, which the screen doesn't have: nothing is tapped.
#[test]
fn a_listed_name_that_the_screen_does_not_have_opens_nothing() {
    let r = rig();
    r.sim.ui(|u| u.shown_as = vec![("Settings", "Einstellungen")]);
    let (b, _) = r.batch(json!([{ "do": "open_app", "name": "Settings" }]));
    assert_eq!(b.failed.unwrap().error.code, Code::TargetNotFound);
    assert_eq!(r.sim.ui(|u| (u.touches, u.url.clone())), (0, None));
}

/// Spotlight shows them alike, whatever sets them apart in the list.
#[test]
fn two_apps_of_nearly_one_name_are_left_to_the_user() {
    let r = rig();
    r.sim.ui(|u| u.twin = Some("Input Probe"));
    let n = r.sim.inputs();
    let (b, _) = r.batch(json!([{ "do": "open_app", "name": "InputProbe" }]));
    let e = b.failed.unwrap().error;
    assert!(e.detail.contains("Several apps") && e.closest.len() == 2, "{e:?}");
    assert_eq!(r.sim.inputs(), n);
}

#[test]
fn words_calls_and_messages_are_no_addresses() {
    let r = rig();
    r.sim.ui(|u| u.contact = Some("Mom"));
    for (url, confirm, code) in [
        ("call Mom", true, Code::BadRequest),
        ("Mom", true, Code::BadRequest),
        ("tel:123", true, Code::NotPermitted),
        ("facetime:x", true, Code::NotPermitted),
        ("sms:1&body=x", true, Code::NotPermitted),
        ("mailto:a@b.c", true, Code::NotPermitted),
        ("shortcuts://run-shortcut?name=x", false, Code::NotPermitted),
    ] {
        // before anything of the batch is done
        let e = r.call(batch(json!([{ "do": "home" }, { "do": "open_url", "url": url, "confirm": confirm }]), "none")).unwrap_err();
        assert_eq!(e.code, code, "{url}");
    }
    assert_eq!((r.sim.inputs(), r.sim.ui(|u| u.called)), (0, 0));
    // agreed to, but Spotlight offers no such thing
    let (b, _) = r.batch(json!([{ "do": "open_url", "url": "shortcuts://run-shortcut?name=x", "confirm": true }]));
    assert!(!b.ok && r.sim.ui(|u| u.called) == 0, "{b:?}");
}

fn chat() -> Rig {
    let r = rig();
    r.sim.ui(|u| {
        u.open_app("Notes");
        (u.focused, u.sends) = (true, true);
    });
    rest();
    r
}

#[test]
fn a_line_break_sends_nothing_unless_asked_for() {
    let r = chat();
    for text in ["one\ntwo", "one\r\ntwo", "one\r", "\n", "one\u{2028}two"] {
        let e = r.call(batch(json!([{ "do": "type", "text": text, "sensitive": true }]), "none")).unwrap_err();
        assert!(e.code == Code::BadRequest && e.detail.contains("newlines") && !e.detail.contains("two"), "{e:?}");
    }
    r.sim.ui(|u| assert!(u.sent.is_empty() && u.note.is_empty()));
    r.sim.ui(|u| u.sends = false);
    r.good(json!([{ "do": "type", "text": "one\r\ntwo\n", "newlines": true }]));
    assert_eq!(r.sim.ui(|u| u.note.clone()), "one\ntwo\n");
}

/// Return takes the preferred button of a question, here the one that deletes.
#[test]
fn return_answers_no_question_that_has_just_come_up() {
    let ask = || Popup::new("Delete everything?", "This can't be undone.", &["Cancel", "Delete"]);
    for steps in [
        json!([{ "do": "type", "text": "hello", "submit": true }]),
        json!([{ "do": "type", "text": "hello" }, { "do": "key", "keys": "return" }]),
        json!([{ "do": "type", "text": "hello" }, { "do": "key", "keys": "cmd+Enter", "times": 3 }]),
        json!([{ "do": "type", "text": "hello\nyou", "newlines": true }]),
    ] {
        let r = chat();
        r.sim.ui(|u| u.popup_at = Some((5, ask())));
        let (b, a) = r.batch(steps.clone());
        let f = b.failed.unwrap_or_else(|| panic!("{steps}"));
        assert_eq!(f.error.code, Code::Interrupted, "{steps} {f:?}");
        assert_eq!(a.images.len(), 1, "the agent has to see it");
        r.sim.ui(|u| assert!(u.answered.is_empty() && u.sent.is_empty() && u.popup.is_some(), "{steps}"));
    }
    // without one it goes out, once
    let r = chat();
    r.good(json!([{ "do": "type", "text": "hello", "submit": true }]));
    assert_eq!(r.sim.ui(|u| u.sent.clone()), ["hello"]);
}

fn call() -> Notification {
    Notification {
        id: 9,
        app_id: "com.apple.mobilephone".into(),
        app: "Phone".into(),
        title: "Ann".into(),
        subtitle: String::new(),
        message: "Incoming call".into(),
        date: String::new(),
        category: "incoming_call".into(),
        pre_existing: false,
        positive: Some("Answer".into()),
        negative: Some("Decline".into()),
    }
}

/// One that the phone lists for longer than any phone rings, and one that nobody tells us about.
#[test]
fn a_call_that_is_over_or_unknown_holds_nothing_up() {
    let r = rig();
    r.sim.notify_before(call(), Duration::from_secs(61));
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    r.sim.notify(call());
    assert!(!r.batch(json!([{ "do": "tap", "text": "General" }])).0.ok);
    r.sim.share_notifications(false);
    r.good(json!([{ "do": "tap", "text": "General" }]));
}

#[test]
fn a_call_stops_what_is_running() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    let sim = r.sim.clone();
    let j = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(600));
        sim.notify(call());
    });
    let (b, _) = r.batch(json!([{ "do": "wait", "ms": 1500 }, { "do": "tap", "text": "General" }]));
    j.join().unwrap();
    let f = b.failed.unwrap();
    assert!(f.error.code == Code::Interrupted && !f.error.detail.contains("Ann"), "{f:?}");
    assert_eq!(r.stack(), ["Settings"]);
    // neither does a new one begin, but looking goes on
    let n = r.sim.inputs();
    let (b, _) = r.batch(json!([{ "do": "home" }]));
    assert!(!b.ok && r.sim.inputs() == n);
    assert!(r.screen(json!({ "force": true })).is_ok());
}

#[test]
fn what_changes_the_phone_needs_a_yes() {
    let r = rig();
    for c in [
        Call::Apps { phone: None, cmd: AppsCmd::Install { path: "C:/x.ipa".into(), confirm: false } },
        Call::Apps { phone: None, cmd: AppsCmd::Uninstall { bundle_id: "x".into(), confirm: false } },
        Call::Device { phone: None, cmd: DeviceCmd::PostNotification { name: "x".into(), confirm: false } },
        Call::Device { phone: None, cmd: DeviceCmd::Reboot { confirm: false } },
        Call::Device { phone: None, cmd: DeviceCmd::ShutDown { confirm: false } },
        Call::Logs { phone: None, cmd: LogsCmd::Packets { seconds: 1, to: "C:/x.pcap".into(), confirm: false } },
        Call::Files { phone: None, cmd: FilesCmd::Delete { app: None, path: "x".into(), confirm: false } },
    ] {
        let what = format!("{c:?}");
        assert_eq!(r.call(c).unwrap_err().code, Code::NotPermitted, "{what}");
    }
    assert!(r.sim.calls().is_empty());
}

/// The recorder writes the phone's own video: what can show Spotlight or the app switcher has to wait until it is done.
#[test]
fn nothing_private_gets_into_a_recording() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    r.call(Call::Record { phone: None, cmd: RecordCmd::Start { to: r"C:\never-written.mp4".into(), audio: false, seconds: None, frames: None } }).unwrap();
    let n = r.sim.inputs();
    for a in [
        json!({ "do": "home" }),
        json!({ "do": "spotlight" }),
        json!({ "do": "app_switcher" }),
        json!({ "do": "system_menu", "item": "app_switcher" }),
        json!({ "do": "open_app", "name": "Notes" }),
        json!({ "do": "open_url", "url": "example.com" }),
        json!({ "do": "key", "keys": "Cmd+Space" }),
        json!({ "do": "key", "keys": "globe+h" }),
    ] {
        let (b, _) = r.batch(json!([a.clone()]));
        assert_eq!(b.failed.unwrap_or_else(|| panic!("{a}")).error.code, Code::NotPermitted, "{a}");
    }
    assert_eq!((r.sim.inputs(), r.sim.ui(|u| u.place.clone())), (n, Place::App("Settings".into())));
    // the rest goes on
    r.good(json!([{ "do": "tap", "text": "General" }, { "do": "wait_for", "text": "About" }]));
    r.call(Call::Record { phone: None, cmd: RecordCmd::Stop }).unwrap();
    r.good(json!([{ "do": "home" }]));
}

/// "Save" on a button doesn't say that anything was saved.
#[test]
fn a_part_of_a_word_or_a_like_one_proves_nothing() {
    let r = rig();
    r.sim.ui(|u| u.open_app("Settings"));
    rest();
    // it shows "Battery", "General", "Home Network"
    for no in ["Batter", "Generals", "General Hospital", "etwork"] {
        let (b, _) = r.batch(json!([{ "do": "assert", "text": no }]));
        assert_eq!(b.failed.unwrap_or_else(|| panic!("{no}")).error.code, Code::AssertFailed, "{no}");
        r.good(json!([{ "do": "assert", "not_text": no }]));
    }
    let b = r.good(json!([{ "do": "assert", "text": "network" }]));
    assert!(b.notes.iter().any(|n| n.contains("Home Network")), "{b:?}");
    let b = r.good(json!([{ "do": "assert", "text": "general" }]));
    assert!(b.notes.is_empty(), "{b:?}");
}

/// After a step that may have sent something, nobody is told to try again.
#[test]
fn a_wait_that_ends_after_a_tap_does_not_invite_a_second_one() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    let (b, _) = r.batch(json!([{ "do": "tap", "text": "General" }, { "do": "wait_for", "text": "Sent", "timeout_ms": 700 }]));
    let e = b.failed.unwrap().error;
    assert!(e.code == Code::WaitTimeout && !e.retryable && e.detail.contains("don't send them again"), "{e:?}");
    // alone it may be asked again
    let (b, _) = r.batch(json!([{ "do": "wait_for", "text": "Sent", "timeout_ms": 300 }]));
    assert!(b.failed.unwrap().error.retryable);
}

/// With working mice a short drag ends where it was told to, so a slider goes no further on its way.
#[test]
fn a_short_drag_is_exact_once_the_mice_are_proven() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }, { "do": "scroll", "direction": "down", "amount": 0.3 }, { "do": "wait_for", "stable": true }]));
    let v = r.screen(json!({ "force": true })).unwrap().0;
    let (x, y) = (v.width as f32 / 2.0, v.height as f32 / 2.0);
    let k = v.width as f32 / r.sim.ui(|u| u.size().0);
    r.sim.ui(|u| u.furthest = 0.0);
    r.good(json!([{ "do": "drag", "from": { "at": [x, y] }, "to": { "at": [x, y - 40.0 * k] } }]));
    let far = r.sim.ui(|u| u.furthest);
    assert!((far - 40.0).abs() < 4.0, "{far}");
    r.screen(json!({ "force": true })).unwrap();
    let (e, _) = r.fails(json!([{ "do": "drag", "from": { "at": [x, y] }, "to": { "at": [x, y - 5.0 * k] } }]), 0, Code::BadRequest);
    assert!(e.detail.contains("tap"));
    assert_eq!(r.sim.ui(|u| u.place.clone()), Place::App("Settings".into()));
}

/// Nobody is left to stop it: it stops with its client, and only with that one.
#[test]
fn a_recording_ends_with_its_client() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    start_recording(&r).unwrap();
    r.obs.client_gone(&client(77, "another"));
    assert!(r.obs.status().busy);
    r.obs.client_gone(&r.me);
    assert!(!r.obs.status().busy);
    let a = r.call(Call::Record { phone: None, cmd: RecordCmd::Stop }).unwrap().body;
    assert!(a["note"].as_str().unwrap().contains("has left"), "{a}");
}

/// Typing that broke off is not to be typed once more from the start.
#[test]
fn half_a_text_is_not_offered_again() {
    let r = rig();
    r.sim.ui(|u| {
        u.open_app("Notes");
        u.focused = true;
    });
    rest();
    r.sim.fault_after(1, testkit::Fault::BluetoothLost);
    let (b, _) = r.batch(json!([{ "do": "type", "text": "one two three four five six seven" }]));
    let e = b.failed.unwrap().error;
    assert!(!e.retryable && e.detail.contains("Part of it may have been done"), "{e:?}");
}

/// A page that is slow to change still shows the old words for a while.
#[test]
fn words_of_the_page_before_are_no_answer() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    r.sim.ui(|u| u.pause = 1.2);
    // "General" is on the first page, and the title of the second
    r.good(json!([{ "do": "tap", "text": "General" }, { "do": "wait_for", "text": "General" }]));
    assert_eq!(r.stack(), ["Settings", "General"]);
    // where nothing changes at all it still counts, only later
    r.sim.ui(|u| u.pause = 0.0);
    r.good(json!([{ "do": "key", "keys": "esc" }, { "do": "wait_for", "text": "About" }]));
}

const MANY: [&str; 7] = ["Notes", "Safari", "Mail", "Bank", "Weather", "Clock", "Buddy"];

/// A phone with many apps open, at its Home Screen.
fn switcher() -> Rig {
    let r = rig();
    r.sim.ui(|u| {
        u.open_app("Notes");
        u.recent = MANY.to_vec();
    });
    rest();
    r.good(json!([{ "do": "home" }]));
    r
}

/// Nothing of the switcher comes out by another way: not in the same batch, and not in the next call when it stays open.
#[test]
fn the_switcher_is_never_shown() {
    for spy in [
        json!({ "do": "screenshot" }),
        json!({ "do": "zoom", "region": [0, 0, 300, 300] }),
        json!({ "do": "assert", "text": "Bank" }),
        json!({ "do": "tap", "text": "Bamk" }),
        json!({ "do": "wait_for", "text": "Bank" }),
        json!({ "do": "home", "if": { "text": "Bank" } }),
    ] {
        let r = switcher();
        let (b, _) = r.batch(json!([{ "do": "app_switcher" }, spy]));
        let f = b.failed.clone().unwrap();
        assert_eq!((f.index, f.error.code), (1, Code::NotPermitted), "{spy}");
        assert!(!MANY.iter().any(|m| f.error.detail.contains(m)));
    }
    // Home doesn't work any more: it stays open, and hidden
    let r = switcher();
    r.sim.only_the_swipe();
    let (b, a) = r.batch(json!([{ "do": "app_switcher" }]));
    assert!(a.images.is_empty(), "{b:?}");
    assert_eq!(r.screen(json!({ "force": true })).unwrap_err().code, Code::ProtectedScreen);
    r.sim.answers_way(0);
    r.good(json!([{ "do": "home" }]));
    assert_eq!(r.screen(json!({ "force": true })).unwrap().1.images.len(), 1);
}

/// As InputProbe's wide page on a phone: turned, with a picture that stays upright. Text can't be read there. Where presses
/// go is in `turned.rs`.
#[test]
fn a_phone_on_its_side_in_an_upright_picture_is_told() {
    let r = rig();
    let look = |detail: &str| {
        let a = r.call(Call::Screen(serde_json::from_value(json!({ "detail": detail })).unwrap())).unwrap();
        a.body["note"].as_str().unwrap_or_default().to_owned()
    };
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    assert!(!look("text").contains("on its side"));
    r.sim.ui(|u| u.says_turned = 3);
    // another screen comes with it, and with that it is asked
    r.good(json!([{ "do": "open_app", "name": "Notes" }]));
    for detail in ["text", "elements", "image"] {
        assert!(look(detail).contains("on its side") && look(detail).contains("top on the right"), "{detail}");
    }
    let (w, h) = (591.0, 1280.0);
    r.good(json!([{ "do": "tap", "at": [w * 0.5, h * 0.3] }]));
    // upright again: nothing of it stays
    r.sim.ui(|u| u.says_turned = 0);
    r.good(json!([{ "do": "home" }, { "do": "open_app", "name": "Settings" }, { "do": "tap", "at": [w * 0.5, h * 0.7] }]));
    assert!(!look("text").contains("on its side"));
}

/// A finger that ends near the side of the screen carries out what lies behind a row: on a phone it deleted, 4 of 4. No way
/// ends there unless that was agreed to.
#[test]
fn a_finger_sideways_never_runs_what_lies_behind_a_row() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    let (w, h) = r.sim.ui(|u| u.size());
    let v = r.screen(json!({ "force": true })).unwrap().0;
    let k = v.width as f64 / w as f64;
    let y = v.lines.iter().find(|l| l.text == "General").map(|l| (l.bounds[1] + l.bounds[3] / 2.0) as f64).unwrap_or(h as f64 * k * 0.5);
    let at = |x: f64| json!({ "at": [w as f64 * k * x, y] });
    let seen = || r.sim.ui(|u| (u.row_actions, u.rows_opened, u.touches));
    // only opened, both ways, whether the row is named or a place on it
    for from in [json!({ "text": "General" }), at(0.5), at(0.9)] {
        for d in ["left", "right"] {
            let n = seen();
            let b = r.good(json!([{ "do": "swipe", "direction": d, "from": from }]));
            assert_eq!((seen().0, seen().1), (0, n.1 + 1), "{from} {d}");
            assert!(b.notes.iter().any(|n| n.contains("buttons may be open")), "{b:?}");
            // a tap elsewhere closes it
            r.good(json!([{ "do": "tap", "at": [w as f64 * k * 0.5, y + 140.0] }, { "do": "wait_for", "stable": true }]));
            assert_eq!(r.stack(), ["Settings"]);
        }
    }
    // without a start too: from 0.85 to 0.35, or as near to the middle as it is short
    for (d, far) in [("left", None), ("right", None), ("left", Some(0.4)), ("right", Some(0.6))] {
        let n = seen();
        let mut a = json!({ "do": "swipe", "direction": d });
        if let Some(f) = far {
            a["distance"] = json!(f);
        }
        r.good(json!([a, { "do": "tap", "at": [w as f64 * k * 0.5, 100.0] }, { "do": "wait_for", "stable": true }]));
        assert_eq!(seen().0, n.0, "{d} {far:?}");
    }
    // what would end there is refused before anything touches the phone
    let n = seen();
    for a in [
        json!([{ "do": "swipe", "direction": "left", "from": at(0.5), "distance": 0.5 }]),
        json!([{ "do": "swipe", "direction": "right", "from": at(0.5), "distance": 0.4 }]),
        json!([{ "do": "swipe", "direction": "left", "distance": 0.9 }]),
        json!([{ "do": "drag", "from": at(0.8), "to": at(0.1) }]),
        json!([{ "do": "drag", "from": at(0.8), "to": at(0.2) }]),
        json!([{ "do": "drag", "from": at(0.8), "to": at(0.33) }]),
        json!([{ "do": "drag", "from": at(0.2), "to": at(0.67) }]),
        json!([{ "do": "drag", "from": at(0.2), "to": at(0.88) }]),
        json!([{ "do": "drag", "from": at(0.8), "to": at(0.1), "hold_ms": 600 }]),
    ] {
        let (b, _) = r.batch(a.clone());
        let e = b.failed.unwrap_or_else(|| panic!("{a}")).error;
        assert!(e.code == Code::NotPermitted && e.detail.contains("Delete") && e.detail.contains("confirm"), "{a}: {e:?}");
    }
    assert_eq!(seen(), n);
    // a finger held down is stopped on its way there, and lets go where it is
    let (b, _) = r.batch(json!([{ "do": "press", "at": at(0.8)["at"] }, { "do": "move", "at": at(0.1)["at"] }]));
    assert_eq!(b.failed.unwrap().error.code, Code::NotPermitted);
    assert!(eventually(|| !r.sim.held()) && seen().0 == 0);
    // further in, up and down, and what was agreed to
    let settings = || {
        r.sim.ui(|u| u.stack = vec!["Settings"]);
        r.sim.shown();
        r.screen(json!({ "force": true })).unwrap();
    };
    let fresh = || {
        settings();
        r.good(json!([{ "do": "tap", "at": [w as f64 * k * 0.5, 100.0] }, { "do": "wait_for", "stable": true }]));
        r.screen(json!({ "force": true })).unwrap();
    };
    // where it let go it was a tap, whose page is still on its way
    r.sim.shown();
    settings();
    r.good(json!([{ "do": "move", "at": [w as f64 * k * 0.5, 100.0] }, { "do": "wait_for", "stable": true }]));
    r.screen(json!({ "force": true })).unwrap();
    r.good(json!([{ "do": "drag", "from": at(0.85), "to": at(0.36) }]));
    assert_eq!(seen().0, 0);
    // as on the phone: at 0.25 and 0.35 a row opens, at 0.2 it runs its action. Or this test proves nothing
    for (to, runs) in [(0.35, 0), (0.25, 0), (0.2, 1), (0.1, 1)] {
        fresh();
        let n = seen();
        r.good(json!([{ "do": "drag", "from": at(0.85), "to": at(to), "confirm": true }]));
        assert_eq!((seen().0 - n.0, seen().1 - n.1), (runs, 1 - runs), "{to}");
    }
}

/// A row with nothing behind it takes a finger sideways for a tap: what was planned for this page must not go to the next.
#[test]
fn a_row_that_opens_by_a_swipe_ends_the_batch() {
    for pause in [0.0, 0.5, 0.7] {
        let r = rig();
        r.good(json!([{ "do": "open_app", "name": "Settings" }]));
        r.sim.ui(|u| (u.bare_rows, u.pause) = (true, pause));
        let n = r.sim.ui(|u| u.touches);
        let (b, _) = r.batch(json!([{ "do": "swipe", "direction": "left", "from": { "text": "General" } }, { "do": "tap", "at": [300, 700] }]));
        let e = b.failed.unwrap_or_else(|| panic!("{pause}: a plain success")).error;
        assert!(b.completed == 0 && e.code == Code::StaleFrame && !e.retryable && e.detail.contains("Nothing more was sent"), "{pause}: {e:?}");
        assert_eq!((r.stack(), r.sim.ui(|u| u.touches) - n <= 2), (vec!["Settings", "General"], true), "{pause}");
    }
    // where nothing answers, it says that
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Notes" }]));
    let b = r.good(json!([{ "do": "swipe", "direction": "left", "from": { "at": [300, 900] } }]));
    assert!(b.notes.iter().any(|n| n == "Nothing changed after this swipe"), "{b:?}");
}

fn start_recording(r: &Rig) -> proto::Result<pipe::Answer> {
    r.call(Call::Record { phone: None, cmd: RecordCmd::Start { to: r"C:\never-written.mp4".into(), audio: false, seconds: None, frames: None } })
}

/// The first picture of a recording is what shows when it starts.
#[test]
fn a_recording_starts_only_over_an_app_that_was_opened() {
    let refused = |r: &Rig, what: &str| {
        let e = start_recording(r).err().unwrap_or_else(|| panic!("recorded {what}"));
        assert!(e.code == Code::NotPermitted && e.detail.contains("open_app"), "{what}: {e:?}");
    };
    let r = rig();
    refused(&r, "whatever showed before");
    r.good(json!([{ "do": "home" }]));
    refused(&r, "the Home Screen");
    r.good(json!([{ "do": "spotlight" }]));
    refused(&r, "Spotlight");
    r.good(json!([{ "do": "home" }, { "do": "open_app", "name": "Settings" }]));
    // the app ended by itself: soon after its opening iOS goes back to Spotlight, later to the Home Screen
    for (back, what) in [(true, "Spotlight after an app that ended"), (false, "the Home Screen after an app that ended")] {
        r.good(json!([{ "do": "home" }, { "do": "open_app", "name": "Settings" }]));
        r.sim.ui(|u| {
            u.home_to_spotlight = back;
            u.home();
        });
        std::thread::sleep(Duration::from_millis(900));
        assert_eq!(r.sim.ui(|u| u.place.clone()), if back { Place::Spotlight } else { Place::Home });
        refused(&r, what);
    }
    // an opening that led nowhere
    r.sim.ui(|u| (u.odd_name, u.nameless) = (true, true));
    let (b, _) = r.batch(json!([{ "do": "open_app", "name": "Notes" }]));
    assert!(!b.ok, "{b:?}");
    refused(&r, "what a failed opening left");
    r.sim.ui(|u| (u.odd_name, u.nameless) = (false, false));
    r.good(json!([{ "do": "home" }, { "do": "open_app", "name": "Settings" }]));
    start_recording(&r).unwrap();
}

/// Notifications, controls and the app switcher come by items, by keys, and by a finger from the edge.
#[test]
fn nothing_of_the_system_comes_up_while_the_screen_is_recorded() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    let (w, h) = (591.0, 1280.0);
    r.screen(json!({ "force": true })).unwrap();
    start_recording(&r).unwrap();
    let state = || (r.sim.ui(|u| (u.place.clone(), u.touches, u.chords.len(), u.system.len())), r.sim.held());
    let before = state();
    for a in [
        json!({ "do": "system_menu", "item": "notification_center" }),
        json!({ "do": "system_menu", "item": "control_center" }),
        json!({ "do": "key", "keys": "globe+n" }),
        json!({ "do": "key", "keys": "Globe+C" }),
        json!({ "do": "drag", "from": { "at": [w * 0.3, 10.0] }, "to": { "at": [w * 0.3, h * 0.6] } }),
        json!({ "do": "drag", "from": { "at": [w * 0.5, h - 8.0] }, "to": { "at": [w * 0.5, h * 0.5] } }),
        json!({ "do": "swipe", "direction": "down", "from": { "at": [w * 0.9, 20.0] } }),
        json!({ "do": "swipe", "direction": "up", "from": { "at": [w * 0.5, h - 20.0] } }),
        json!({ "do": "press", "at": [w * 0.5, h - 8.0] }),
    ] {
        let (b, _) = r.batch(json!([a.clone()]));
        let e = b.failed.unwrap_or_else(|| panic!("{a}")).error;
        assert!(e.code == Code::NotPermitted && e.detail.contains("recording is running"), "{a}: {e:?}");
    }
    assert_eq!(state(), before, "something was sent");
    // what an app is used with goes on
    r.good(json!([{ "do": "swipe", "direction": "up" }, { "do": "swipe", "direction": "down" }, { "do": "wait_for", "stable": true }, { "do": "scroll_to", "text": "General", "direction": "up" }, { "do": "tap", "text": "General" }, { "do": "wait_for", "text": "About" }]));
    assert!(r.call(Call::Record { phone: None, cmd: RecordCmd::Stop }).unwrap().body.get("note").is_none());
    // and without a recording all of it is as before
    r.good(json!([{ "do": "system_menu", "item": "control_center" }]));
    assert_eq!(r.sim.ui(|u| u.place.clone()), Place::ControlCenter);
}

/// An app can end by itself. On the Home Screen a swipe down, a tap on Search and typing open Spotlight.
#[test]
fn the_home_screen_ends_a_recording_and_gets_no_input() {
    for (i, a) in [
        json!({ "do": "swipe", "direction": "down" }),
        json!({ "do": "tap", "at": [295, 1000] }),
        json!({ "do": "drag", "from": { "at": [295, 400] }, "to": { "at": [295, 900] } }),
        json!({ "do": "type", "text": "abc" }),
        json!({ "do": "scroll", "direction": "down" }),
        json!({ "do": "key", "keys": "a" }),
    ].into_iter().enumerate() {
        let r = rig();
        r.good(json!([{ "do": "open_app", "name": "Settings" }]));
        start_recording(&r).unwrap();
        r.sim.ui(|u| u.home_to_spotlight = i % 2 == 0);
        r.sim.ui(|u| u.home());
        std::thread::sleep(Duration::from_millis(900));
        let n = r.sim.inputs() - r.sim.nudges();
        let (b, _) = r.batch(json!([a.clone(), { "do": "tap", "at": [295, 640] }]));
        let e = b.failed.unwrap_or_else(|| panic!("{a}")).error;
        // the watch over the recording can be the first to see Spotlight, and then the step is refused because of that
        let known = e.code == Code::NotPermitted && e.detail.contains("The recording was stopped") || i % 2 == 0 && e.code == Code::ProtectedScreen;
        assert!(b.completed == 0 && known, "{a}: {e:?}");
        assert_eq!(r.sim.inputs() - r.sim.nudges(), n, "{a}: something was sent");
        let s = r.call(Call::Record { phone: None, cmd: RecordCmd::Stop }).unwrap().body;
        assert!(s["note"].as_str().is_some_and(|n| n.contains("Spotlight") && n.contains("came up")), "{s}");
    }
}

/// The same in the middle of an action: a search in a list turns the wheel many times, and text has many lines.
#[test]
fn an_app_that_ends_within_an_action_gets_no_more_input_while_recorded() {
    for (app, a) in [
        ("Settings", json!({ "do": "scroll_to", "text": "No such row", "direction": "down" })),
        ("Settings", json!({ "do": "scroll", "direction": "down", "amount": 3.0 })),
        ("Notes", json!({ "do": "type", "text": "one\ntwo\nthree\nfour", "newlines": true })),
        ("Settings", json!({ "do": "swipe", "direction": "up", "until": { "text": "No such row" }, "max": 5 })),
    ] {
        let r = rig();
        r.good(json!([{ "do": "open_app", "name": app }]));
        start_recording(&r).unwrap();
        r.sim.fault_after(1, Fault::Change(|u| {
            u.home_to_spotlight = false;
            u.home();
        }));
        let n = r.sim.inputs() - r.sim.nudges();
        let (b, _) = r.batch(json!([a.clone()]));
        assert_eq!(r.sim.inputs() - r.sim.nudges() - n, 1, "{a}: something was sent to the Home Screen");
        let e = b.failed.unwrap_or_else(|| panic!("{a}")).error;
        // of a swipe only the pointer had moved by then
        let said = if a["do"] == "swipe" { "Nothing was sent" } else { "Nothing more was sent" };
        assert!(e.code == Code::NotPermitted && e.detail.contains(said) && e.detail.contains("The recording was stopped"), "{a}: {e:?}");
        assert_eq!(r.sim.ui(|u| u.place.clone()), Place::Home, "{a}: it went on from the Home Screen");
        let s = r.call(Call::Record { phone: None, cmd: RecordCmd::Stop }).unwrap().body;
        assert!(s["note"].as_str().is_some_and(|n| n.contains("The Home Screen or Spotlight came up")), "{a}: {s}");
    }
}

/// The app ends after each of the first inputs of everything that repeats. Our own pointer going aside is no harm, so what
/// counts is what comes down on the Home Screen. Also with pictures that take their time.
#[test]
fn nothing_comes_down_on_the_home_screen_while_recorded() {
    let ended = std::sync::atomic::AtomicU32::new(0);
    // all of them, as the first one alone doesn't tell which kind it is
    let (on_home, answers) = (std::sync::Mutex::new(Vec::new()), std::sync::Mutex::new(Vec::new()));
    let steps = [
        ("Settings", json!({ "do": "swipe", "direction": "up", "until": { "text": "No such row" }, "max": 5 })),
        ("Settings", json!({ "do": "swipe", "direction": "down" })),
        ("Settings", json!({ "do": "drag", "from": { "at": [295, 900] }, "to": { "at": [295, 400] } })),
        ("Settings", json!({ "do": "scroll", "direction": "down", "amount": 3.0 })),
        ("Settings", json!({ "do": "scroll_to", "text": "No such row", "direction": "down" })),
        ("Settings", json!({ "do": "scroll_end", "to": "end" })),
        ("Settings", json!({ "do": "read", "max": 20 })),
        ("Settings", json!({ "do": "go", "path": ["General", "About"] })),
        ("Notes", json!({ "do": "type", "text": "one\ntwo\nthree\nfour", "newlines": true })),
    ];
    let one = |app: &str, a: &serde_json::Value| {
        for lag in [0, 60] {
            for after in 1..=5 {
                let c = testkit::Config::default();
                let r = rig_with(testkit::Config { timing: testkit::Timing { lag: Duration::from_millis(lag), ..c.timing }, ..c }, quick());
                r.good(json!([{ "do": "open_app", "name": app }]));
                start_recording(&r).unwrap();
                r.sim.fault_after(after, Fault::ChangeAfter(|u| {
                    u.home_to_spotlight = false;
                    u.home();
                }));
                let (was, n) = (r.sim.ui(|u| u.on_home), r.sim.inputs() - r.sim.nudges());
                let (b, _) = r.batch(json!([a.clone(), { "do": "tap", "at": [295, 640] }]));
                let what = format!("{a}, the app ends after input {after}, pictures {lag} ms late");
                let now = r.sim.ui(|u| u.on_home);
                if now != was {
                    on_home.lock().unwrap().push(format!("{what}: fingers, turns, letters {was:?}, then {now:?}"));
                }
                if r.sim.ui(|u| u.place == Place::Home) {
                    match b.failed {
                        Some(f) => {
                            ended.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            // `read` gives what it has read by then, and says that it isn't all
                            let code = f.error.code;
                            if !(code == Code::NotPermitted || a["do"] == "read" && code == Code::NotConfirmed) {
                                answers.lock().unwrap().push(format!("{what}: {code:?}"));
                            }
                        }
                        // that was the last finger there was. At the end of a batch the pointer goes aside, which presses nothing
                        None if b.completed == 2 && r.sim.inputs() - r.sim.nudges() - n <= after + 1 => {}
                        None => answers.lock().unwrap().push(format!("{what}: it went on")),
                    }
                }
            }
        }
    };
    // side by side, as one after the other took 14 minutes
    std::thread::scope(|s| {
        for (app, a) in &steps {
            s.spawn(|| one(app, a));
        }
    });
    let ended = ended.into_inner();
    let (on_home, answers) = (on_home.into_inner().unwrap(), answers.into_inner().unwrap());
    println!("ended in the middle: {ended}\nON THE HOME SCREEN: {}\n{}\nWRONG ANSWER: {}\n{}", on_home.len(), on_home.join("\n"), answers.len(), answers.join("\n"));
    assert!(on_home.is_empty() && answers.is_empty(), "{} on the Home Screen, {} wrong answers", on_home.len(), answers.len());
    // that the case came up at all
    assert!(ended >= 70, "{ended}");
}

/// The pointer goes to its place first, and the app ends before the press. "Search" is there on the Home Screen.
#[test]
fn an_app_that_ends_before_the_press_of_a_tap_gets_none_while_recorded() {
    for a in [json!({ "do": "tap", "at": [295, 1120] }), json!({ "do": "double_tap", "at": [295, 1120] }), json!({ "do": "long_press", "at": [295, 1120] })] {
        for seen in [false, true] {
            let r = rig();
            r.sim.ui(|u| u.home_searches = true);
            r.good(json!([{ "do": "open_app", "name": "Notes" }]));
            start_recording(&r).unwrap();
            if seen {
                r.screen(json!({ "force": true })).unwrap();
            }
            r.sim.fault_after(1, Fault::Change(|u| {
                u.home_to_spotlight = false;
                u.home();
            }));
            let n = r.sim.ui(|u| u.touches);
            let (b, _) = r.batch(json!([a.clone()]));
            assert!(!b.ok, "{a}, seen {seen}: {b:?}");
            assert_eq!((r.sim.ui(|u| u.touches), r.sim.ui(|u| u.place.clone())), (n, Place::Home), "{a}, seen {seen}: {b:?}");
        }
    }
}

/// No picture to check by, or a page that shares only the dock with the known one: no input.
#[test]
fn a_recording_gets_no_input_while_nobody_can_tell_what_shows() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    start_recording(&r).unwrap();
    // a screen that iOS keeps out of the picture
    r.sim.ui(|u| u.open_app("Bank"));
    std::thread::sleep(Duration::from_millis(1500));
    let n = r.sim.inputs() - r.sim.nudges();
    let (b, _) = r.batch(json!([{ "do": "swipe", "direction": "down" }]));
    let e = b.failed.unwrap().error;
    assert!(e.code == Code::NotPermitted && e.detail.contains("can't be told whether the Home Screen shows"), "{e:?}");
    assert_eq!(r.sim.inputs() - r.sim.nudges(), n);
}

const SECRET: &str = "spare key";

/// All cases are gone through before it fails, so that each of them shows whether it holds.
fn all_hold(wrong: Vec<String>, of: usize) {
    assert!(wrong.is_empty(), "{} of {of} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

/// Of an open Spotlight only the upper part is ever read. That a word isn't found there says nothing about the rest, and the
/// answer must not sound as if it did, nor say what stands there.
#[test]
fn what_is_kept_from_us_is_not_missing() {
    let kinds = [
        json!({ "do": "wait_for", "gone": SECRET, "timeout_ms": 900 }),
        json!({ "do": "wait_for", "gone": SECRET, "stable": true, "timeout_ms": 900 }),
        json!({ "do": "wait_for", "text": SECRET, "timeout_ms": 900 }),
        json!({ "do": "wait_for", "any": ["Nothing like it"], "stop_on": [SECRET], "timeout_ms": 900 }),
        json!({ "do": "assert", "gone": SECRET }),
        json!({ "do": "assert", "text": SECRET }),
        json!({ "do": "assert", "any": [SECRET] }),
        json!({ "do": "key", "keys": "x", "if": { "gone": SECRET } }),
        json!({ "do": "key", "keys": "x", "if": { "text": SECRET } }),
        json!({ "do": "key", "keys": "x", "expect": { "gone": SECRET } }),
        json!({ "do": "key", "keys": "x", "until": { "gone": SECRET }, "max": 3 }),
        json!({ "do": "key", "keys": "x", "until": { "text": SECRET }, "max": 3 }),
        json!({ "do": "tap", "text": SECRET, "optional": true, "timeout_ms": 300 }),
        json!({ "do": "assert", "gone": SECRET, "soft": true }),
        json!({ "do": "assert", "text": SECRET, "soft": true }),
    ];
    let (mut wrong, mut n) = (Vec::new(), 0);
    for typed in [false, true] {
        for same_batch in [true, false] {
            let r = rig();
            let mut open = vec![json!({ "do": "spotlight" })];
            if typed {
                open.push(json!({ "do": "type", "text": "Notes" }));
            }
            for k in &kinds {
                n += 1;
                r.good(json!([{ "do": "home" }]));
                let steps = if same_batch { [&open[..], &[k.clone()]].concat() } else { vec![k.clone()] };
                if !same_batch {
                    r.good(json!(open));
                }
                let query = r.sim.ui(|u| u.query.clone());
                let (b, _) = r.batch(json!(steps));
                let told = match &b.failed {
                    Some(f) => f.error.code == Code::ProtectedScreen && !f.sent && f.error.detail.contains("can't be told"),
                    // one that only reports says neither yes nor no
                    None => k["soft"] == true && b.checks.iter().map(|c| (c.ok, c.line.is_none())).eq([(None, true)]),
                };
                let leaks = format!("{b:?}").contains("under the pot");
                let typed_on = !same_batch && r.sim.ui(|u| u.query.clone()) != query;
                if !told || leaks || typed_on {
                    wrong.push(format!("{k}, words typed {typed}, same batch {same_batch}: ok {}, {:?}, leaks {leaks}, typed on {typed_on}", b.ok, b.failed.map(|f| f.error.code)));
                }
            }
        }
    }
    all_hold(wrong, n);
}

/// Shows the first private row as Spotlight draws it, to cut a picture of it.
struct Row;

impl Page for Row {
    fn draw(&self, s: &mut Scene, (w, h): (f32, f32), _: f64) {
        s.fill(Rect::new(0.0, 0.0, w, h), 0.0, Rgb(210, 214, 222));
        s.text(24.0, 400.0, 15.0, Rgb(0, 0, 0), false, PRIVATE[0]);
    }
}

/// A picture finds no more in there than words do: neither for an answer nor for a finger.
#[test]
fn a_picture_finds_nothing_in_the_private_part() {
    let (mut wrong, mut n) = (Vec::new(), 0);
    for typed in [false, true] {
        let r = rig();
        r.sim.ui(|u| u.show(Row));
        r.good(json!([{ "do": "wait_for", "stable": true }]));
        let v = r.screen(json!({ "force": true })).unwrap().0;
        let k = v.width as f32 / r.sim.ui(|u| u.size().0);
        let id = r.screen(json!({ "save_template": [22.0 * k, 384.0 * k, 150.0 * k, 22.0 * k] })).unwrap().0.template.unwrap();
        r.good(json!([{ "do": "assert", "image": id }]));
        for a in [json!({ "do": "assert", "image": id }), json!({ "do": "wait_for", "image": id, "timeout_ms": 900 }), json!({ "do": "tap", "image": id, "timeout_ms": 600 })] {
            n += 1;
            r.good(json!([{ "do": "home" }]));
            r.good(if typed { json!([{ "do": "spotlight" }, { "do": "type", "text": "Notes" }]) } else { json!([{ "do": "spotlight" }]) });
            // it is really there to be found, or this proves nothing
            assert!(drawn(&r.sim).iter().any(|t| t == PRIVATE[0]));
            let touches = r.sim.ui(|u| u.touches);
            let (b, _) = r.batch(json!([a.clone()]));
            let touched = r.sim.ui(|u| u.touches) != touches;
            if b.ok || touched || a["do"] != "tap" && b.failed.as_ref().is_none_or(|f| f.error.code != Code::ProtectedScreen) {
                wrong.push(format!("{a}, words typed {typed}: ok {}, {:?}, touched {touched}", b.ok, b.failed.map(|f| f.error.code)));
            }
        }
    }
    all_hold(wrong, n);
}

/// Its key was pressed on the Home Screen, and it takes a while to come up. Until then the old screen says nothing any more:
/// neither about what is missing, nor that Spotlight didn't come.
#[test]
fn a_spotlight_on_its_way_hides_as_well() {
    let (mut wrong, mut n) = (Vec::new(), 0);
    let kinds = [json!({ "do": "wait_for", "gone": SECRET, "timeout_ms": 4000 }), json!({ "do": "assert", "gone": SECRET }), json!({ "do": "key", "keys": "x", "if": { "text": SECRET } })];
    for k in kinds {
        n += 1;
        let timing = testkit::Timing { react: Duration::from_millis(1000), ..Default::default() };
        let r = rig_with(testkit::Config { timing, ..Default::default() }, quick());
        r.sim.ui(|u| u.home_searches = true);
        // the Home Screen is known by its icons only after a way there was proven
        r.good(json!([{ "do": "open_app", "name": "Settings" }]));
        r.good(json!([{ "do": "home" }]));
        let (b, a) = r.batch_observe(json!([{ "do": "key", "keys": "cmd+space", "settle": false }, k.clone()]), "text");
        assert!(eventually(|| r.sim.ui(|u| u.place.clone()) == Place::Spotlight));
        std::thread::sleep(Duration::from_millis(500));
        // what the next call shows, when it has long been up
        let next = r.screen(json!({ "detail": "text" })).map(|a| a.1.body.to_string()).unwrap_or_default();
        let leaks = [a.body.to_string(), next].iter().any(|s| s.contains("under the pot"));
        if b.ok || leaks {
            wrong.push(format!("{k}: ok {}, {:?}, leaks {leaks}", b.ok, b.failed.map(|f| f.error.code)));
        }
    }
    all_hold(wrong, n);
}

/// After it, and in any app, what is missing is missing. This held before; it guards against "can't be told" everywhere.
#[test]
fn what_is_missing_from_an_app_is_missing() {
    let r = rig();
    r.good(json!([{ "do": "spotlight" }, { "do": "open_app", "name": "Settings" }, { "do": "assert", "gone": "spare key" }]));
    r.good(json!([
        { "do": "wait_for", "gone": "spare key" },
        { "do": "assert", "gone": "spare key" },
        { "do": "tap", "text": "General", "if": { "gone": "spare key" }, "expect": { "gone": "Airplane Mode" } },
        { "do": "tap", "text": "Not here", "optional": true, "timeout_ms": 200 },
        { "do": "tap", "text": "Not here", "if": { "text": "Not here" } },
        { "do": "wait_for", "any": ["About"], "stop_on": ["spare key"] }
    ]));
    assert_eq!(r.stack(), ["Settings", "General"]);
    r.good(json!([{ "do": "spotlight" }]));
    r.good(json!([{ "do": "home" }, { "do": "assert", "gone": "spare key" }]));
    r.good(json!([{ "do": "spotlight" }]));
    r.good(json!([{ "do": "home" }]));
    r.good(json!([{ "do": "wait_for", "gone": "spare key" }]));
}

#[test]
fn behind_a_lock_screen_nothing_is_missing() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Settings" }]));
    r.sim.ui(|u| u.lock());
    std::thread::sleep(Duration::from_millis(700));
    for a in [json!({ "do": "assert", "gone": "Airplane Mode" }), json!({ "do": "wait_for", "gone": "Airplane Mode", "timeout_ms": 600 })] {
        // refused as a whole
        let e = r.call(Call::Batch(serde_json::from_value(json!({ "actions": [a.clone()] })).unwrap())).unwrap_err();
        assert_eq!(e.code, Code::PhoneLocked, "{a}: {e:?}");
    }
}

/// A page that iOS keeps out of the picture. This held before; it guards what sees that a picture is black.
#[test]
fn on_a_black_page_nothing_is_missing() {
    let r = rig();
    r.good(json!([{ "do": "open_app", "name": "Bank" }]));
    for k in [json!({ "do": "wait_for", "gone": "Balance", "timeout_ms": 1500 }), json!({ "do": "assert", "gone": "Balance" }), json!({ "do": "home", "if": { "gone": "Balance" } })] {
        let (b, _) = r.batch(json!([k.clone()]));
        assert_eq!(b.failed.unwrap_or_else(|| panic!("{k}")).error.code, Code::ProtectedScreen, "{k}");
    }
}
