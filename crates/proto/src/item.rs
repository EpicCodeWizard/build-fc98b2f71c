//! Actions as an agent writes them: one flat object with one set of field names for all of them. [`action`] checks it
//! and makes the typed [`Action`] of it. The nested form of earlier versions is still taken.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::approve::Act;
use crate::{Action, Code, Condition, Direction, End, Error, Region, Result, Side};

/// Every field an action can have. Only its schema is used.
#[allow(dead_code)]
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Item {
    #[serde(rename = "do")]
    pub what: String,
    pub text: Option<String>,
    pub at: Option<[f32; 2]>,
    pub frame_id: Option<u64>,
    pub nth: Option<u32>,
    pub near: Option<String>,
    pub below: Option<String>,
    pub right_of: Option<String>,
    pub region: Option<Region>,
    pub element: Option<u32>,
    pub image: Option<String>,
    #[serde(rename = "match")]
    pub matching: Option<String>,
    pub to_text: Option<String>,
    pub to_at: Option<[f32; 2]>,
    pub via: Option<Vec<[f32; 2]>>,
    pub after_tap: Option<bool>,
    pub lift: Option<bool>,
    pub ms: Option<u64>,
    pub count: Option<u32>,
    pub direction: Option<Direction>,
    pub amount: Option<f32>,
    pub to: Option<End>,
    pub name: Option<String>,
    pub fresh: Option<bool>,
    pub url: Option<String>,
    pub keys: Option<String>,
    pub times: Option<u32>,
    pub item: Option<String>,
    pub path: Option<Vec<String>>,
    pub into: Option<String>,
    pub replace: Option<bool>,
    pub submit: Option<bool>,
    pub newlines: Option<bool>,
    pub sensitive: Option<bool>,
    pub verify: Option<bool>,
    pub code_from: Option<String>,
    pub value: Option<String>,
    pub by: Option<i32>,
    pub share: Option<f32>,
    pub scale: Option<f32>,
    pub degrees: Option<f32>,
    pub on: Option<bool>,
    pub hold: Option<bool>,
    pub side: Option<Side>,
    pub gone: Option<String>,
    pub app: Option<String>,
    pub change: Option<bool>,
    pub stable: Option<bool>,
    pub unlocked: Option<bool>,
    pub notification: Option<String>,
    pub any: Option<Vec<String>>,
    pub stop_on: Option<Vec<String>>,
    pub same_as: Option<String>,
    pub ignore: Option<Vec<Region>>,
    pub most: Option<f32>,
    pub soft: Option<bool>,
    pub save_to: Option<String>,
    #[serde(rename = "if")]
    pub only_if: Option<Condition>,
    pub expect: Option<Condition>,
    pub until: Option<Condition>,
    pub max: Option<u32>,
    pub optional: Option<bool>,
    pub ask: Option<String>,
    pub act: Option<Act>,
    pub who: Option<Vec<String>>,
    pub confirm: Option<bool>,
    pub timeout_ms: Option<u64>,
    pub settle: Option<bool>,
}

/// What an action takes. `target` stands for [`TARGET`].
#[derive(Clone, Copy, Debug)]
pub struct Usage {
    pub name: &'static str,
    /// The part of `help` it is in.
    pub area: &'static str,
    pub needs: &'static [&'static str],
    pub takes: &'static [&'static str],
    /// It does something in this version. The others say so before anything is sent.
    pub built: bool,
}

/// One of the first four, and what narrows it down.
pub const TARGET: [&str; 11] = ["text", "at", "element", "image", "frame_id", "nth", "near", "region", "match", "below", "right_of"];
/// On any action.
pub const COMMON: [&str; 6] = ["if", "expect", "optional", "ask", "timeout_ms", "settle"];

const fn has(name: &'static str, area: &'static str, needs: &'static [&'static str], takes: &'static [&'static str]) -> Usage {
    Usage { name, area, needs, takes, built: true }
}

const fn planned(name: &'static str, area: &'static str, needs: &'static [&'static str], takes: &'static [&'static str]) -> Usage {
    Usage { name, area, needs, takes, built: false }
}

pub const ACTIONS: [Usage; 40] = [
    has("tap", "touch", &["target"], &["count", "until", "max"]),
    has("double_tap", "touch", &["target"], &[]),
    has("long_press", "touch", &["target"], &["ms"]),
    has("press", "touch", &["target"], &[]),
    has("move", "touch", &["target"], &["confirm"]),
    has("release", "touch", &[], &[]),
    has("done", "touch", &[], &[]),
    has("drag", "touch", &["target"], &["to_text", "to_at", "via", "ms", "lift", "after_tap", "confirm"]),
    has("pinch", "touch", &["target"], &["scale", "degrees"]),
    has("swipe", "touch", &["direction"], &["target", "amount", "confirm", "until", "max"]),
    has("screenshot", "touch", &[], &["save_to"]),
    has("zoom", "touch", &["region"], &[]),
    has("system_menu", "touch", &["item"], &[]),
    has("keyboard", "touch", &["value"], &[]),
    has("spotlight", "touch", &[], &[]),
    has("app_switcher", "touch", &[], &[]),
    has("wait", "touch", &["ms"], &[]),
    has("key", "touch", &["keys"], &["times", "until", "max"]),
    has("home", "touch", &[], &[]),
    has("open_app", "touch", &["name"], &["fresh"]),
    has("close_app", "touch", &["name"], &[]),
    has("open_url", "touch", &["url"], &["confirm"]),
    has("scroll", "lists", &[], &["direction", "amount", "to", "target"]),
    has("scroll_to", "lists", &["target"], &["direction", "max"]),
    has("read", "lists", &[], &["text", "direction", "region", "save_to", "until", "max"]),
    has("go", "lists", &["path"], &[]),
    has("back", "lists", &[], &["times", "until"]),
    has("reveal", "lists", &["target", "side"], &[]),
    has("type", "forms", &[], &["text", "into", "at", "element", "frame_id", "nth", "near", "region", "match", "replace", "submit", "newlines", "sensitive", "verify", "code_from", "confirm"]),
    has("choose", "forms", &["target"], &["item", "path", "hold"]),
    has("pick", "forms", &["target"], &["value", "by"]),
    has("set_switch", "forms", &["target", "on"], &[]),
    has("set_slider", "forms", &["target", "share"], &["until"]),
    has("answer", "popups", &["text"], &["confirm"]),
    has("ask_user", "popups", &["act"], &["app", "who", "text", "times"]),
    has("wait_for", "checks", &[], &["text", "gone", "image", "app", "any", "stop_on", "change", "stable", "unlocked", "notification", "region"]),
    has("assert", "checks", &[], &["text", "gone", "image", "app", "any", "same_as", "ignore", "most", "region", "soft"]),
    planned("pause", "scripts", &[], &[]),
    has("skip", "scripts", &[], &[]),
    // the name that `scroll` with `to` has inside
    has("scroll_end", "", &["to"], &["target"]),
];

impl Usage {
    pub fn of(name: &str) -> Option<&'static Usage> {
        ACTIONS.iter().find(|u| u.name == name && !u.area.is_empty())
    }

    fn all(&self) -> impl Iterator<Item = &'static str> {
        let both = self.needs.iter().chain(self.takes).copied();
        both.flat_map(|f| if f == "target" { TARGET.to_vec() } else { vec![f] }).chain(COMMON)
    }

    /// `type(text?, into?)`
    pub fn line(&self) -> String {
        let v: Vec<String> = self.needs.iter().map(|n| n.to_string()).chain(self.takes.iter().map(|n| format!("{n}?"))).collect();
        format!("{}({})", self.name, v.join(", "))
    }
}

fn bad(why: impl Into<String>) -> Error {
    Error::new(Code::BadRequest, why)
}

fn take(o: &mut Map<String, Value>, names: &[&str]) -> Map<String, Value> {
    names.iter().filter_map(|n| Some((n.to_string(), o.remove(*n)?))).collect()
}

/// Checks one action before anything is sent, and makes it typed.
pub fn action(v: Value) -> Result<Action> {
    let Value::Object(mut o) = v else { return Err(bad("an action must be an object such as {\"do\": \"home\"}")) };
    // some clients send null for what they leave out
    o.retain(|_, v| !v.is_null());
    let Some(name) = o.get("do").and_then(Value::as_str).map(str::to_owned) else { return Err(bad("an action needs `do`")) };
    let u = Usage::of(&name).ok_or_else(|| bad(format!("there is no action `{name}`")))?;
    if let Some(gone) = o.remove("not_text") {
        o.entry("gone").or_insert(gone);
    }
    for c in ["if", "expect", "until"] {
        if let Some(Value::String(t)) = o.get(c) {
            let t = json!({ "text": t });
            o.insert(c.into(), t);
        }
    }
    let nested = |o: &Map<String, Value>, k: &str| o.get(k).is_some_and(Value::is_object);
    let old = match &*name {
        "drag" => nested(&o, "from") || nested(&o, "to") || o.contains_key("hold_ms"),
        "swipe" => nested(&o, "from") || o.contains_key("distance"),
        "scroll" => nested(&o, "at"),
        "scroll_to" => o.contains_key("max_scrolls"),
        "keyboard" => o.contains_key("mode"),
        _ => false,
    };
    if !old {
        if let Some(k) = o.keys().find(|k| *k != "do" && !u.all().any(|f| f == *k)) {
            return Err(bad(format!("`{name}` has no `{k}`. {}", u.line())));
        }
        let there = |n: &str| if n == "target" { TARGET[..4].iter().any(|t| o.contains_key(*t)) } else { o.contains_key(n) };
        if let Some(n) = u.needs.iter().find(|n| !there(n)) {
            let n = if *n == "target" { "text`, `at`, `element` or `image" } else { n };
            return Err(bad(format!("`{name}` needs `{n}`. {}", u.line())));
        }
        flat(&name, &mut o)?;
    }
    serde_json::from_value(Value::Object(o)).map_err(|e| bad(format!("`{name}`: {e}. {}", u.line())))
}

/// From the shared names to those of [`crate::Do`].
fn flat(name: &str, o: &mut Map<String, Value>) -> Result<()> {
    let put = |o: &mut Map<String, Value>, k: &str, v: Map<String, Value>| {
        if !v.is_empty() {
            o.insert(k.into(), v.into());
        }
    };
    let rename = |o: &mut Map<String, Value>, from: &str, to: &str| {
        if let Some(v) = o.remove(from) {
            o.insert(to.into(), v);
        }
    };
    match name {
        "drag" => {
            let frame = o.get("frame_id").cloned();
            let from = take(o, &TARGET);
            let mut to = take(o, &["to_text", "to_at"]);
            if to.len() != 1 && !(to.is_empty() && o.contains_key("via")) {
                return Err(bad("`drag` needs one of `to_text` and `to_at`"));
            }
            rename(&mut to, "to_text", "text");
            rename(&mut to, "to_at", "at");
            if to.is_empty() {
                let end = o.get_mut("via").and_then(Value::as_array_mut).and_then(Vec::pop);
                to.insert("at".into(), end.ok_or_else(|| bad("`via` is empty"))?);
            }
            if let (Some(f), true) = (frame, to.contains_key("at")) {
                to.insert("frame_id".into(), f);
            }
            put(o, "from", from);
            put(o, "to", to);
        }
        "swipe" => {
            let from = take(o, &TARGET);
            put(o, "from", from);
            rename(o, "amount", "distance");
        }
        "scroll" => {
            let at = take(o, &TARGET);
            put(o, "at", at);
            match (o.contains_key("to"), o.contains_key("direction") || o.contains_key("amount")) {
                (true, false) => drop(o.insert("do".into(), "scroll_end".into())),
                (true, true) => return Err(bad("`scroll` takes `to` or `direction`, not both")),
                (false, _) if !o.contains_key("direction") => return Err(bad("`scroll` needs `direction` or `to`")),
                _ => {}
            }
        }
        "scroll_to" => rename(o, "max", "max_scrolls"),
        "keyboard" => rename(o, "value", "mode"),
        "type" => {
            if o.contains_key("text") == o.contains_key("code_from") {
                return Err(bad("`type` needs one of `text` and `code_from`"));
            }
            o.entry("text").or_insert("".into());
            let mut into = take(o, &TARGET[1..]);
            if let Some(l) = o.remove("into") {
                if into.contains_key("at") || into.contains_key("element") {
                    return Err(bad("`type` takes one of `into`, `at` and `element`"));
                }
                into.insert("text".into(), l);
            }
            put(o, "into", into);
        }
        "choose" => {
            let last = o.remove("item");
            let path = o.entry("path").or_insert(json!([]));
            let Some(path) = path.as_array_mut() else { return Err(bad("`path` must be a list of labels")) };
            path.extend(last);
            if path.is_empty() {
                return Err(bad("`choose` needs `item`"));
            }
        }
        "pick" if o.contains_key("value") == o.contains_key("by") => return Err(bad("`pick` needs one of `value` and `by`")),
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Do, KeyboardMode, Target};

    fn made(v: Value) -> Action {
        action(v.clone()).unwrap_or_else(|e| panic!("{v}: {}", e.detail))
    }

    fn why(v: Value) -> String {
        action(v).unwrap_err().detail
    }

    fn label(s: &str) -> Target {
        Target { text: Some(s.into()), ..Target::default() }
    }

    #[test]
    fn the_table_and_the_fields_fit_together() {
        let schema = schemars::schema_for!(Item).to_value();
        let have: Vec<&String> = schema["properties"].as_object().unwrap().keys().collect();
        for u in &ACTIONS {
            for f in u.all() {
                assert!(have.iter().any(|h| *h == f), "{}: {f}", u.name);
            }
            assert_eq!(ACTIONS.iter().filter(|o| o.name == u.name).count(), 1, "{}", u.name);
        }
        for h in have {
            assert!(h == "do" || ACTIONS.iter().any(|u| u.all().any(|f| f == *h)), "nobody takes `{h}`");
        }
        // every typed action has its line here, and every line its action
        let typed = serde_json::to_string(&schemars::schema_for!(Do)).unwrap();
        // `skip` is not in the schema: it goes with `resume`, which has a description of its own. The others are only in the
        // table that the next list of tools is made from
        for u in ACTIONS.iter().filter(|u| u.built && !["skip", "set_switch", "answer", "read", "go", "back", "scroll_end", "ask_user"].contains(&u.name)) {
            assert!(typed.contains(&format!("\"const\":\"{}\"", u.name)), "{}", u.name);
        }
    }

    #[test]
    fn every_action_can_be_written() {
        for v in [
            json!({ "do": "tap", "text": "+", "until": { "text": "5", "region": [1, 2, 3, 4] }, "max": 9 }),
            json!({ "do": "double_tap", "at": [1, 2] }),
            json!({ "do": "long_press", "element": 3, "ms": 900 }),
            json!({ "do": "press", "image": "a" }),
            json!({ "do": "move", "at": [1, 2], "frame_id": 7 }),
            json!({ "do": "release" }),
            json!({ "do": "done" }),
            json!({ "do": "drag", "at": [9, 9], "to_at": [1, 9], "confirm": true }),
            json!({ "do": "swipe", "direction": "left", "at": [9, 9], "confirm": true }),
            json!({ "do": "swipe", "direction": "left", "text": "Milk", "amount": 0.3, "until": "Page 3" }),
            json!({ "do": "screenshot", "save_to": "C:\\a.png" }),
            json!({ "do": "zoom", "region": [1, 2, 3, 4] }),
            json!({ "do": "system_menu", "item": "volume_up" }),
            json!({ "do": "spotlight" }),
            json!({ "do": "app_switcher" }),
            json!({ "do": "wait", "ms": 5 }),
            json!({ "do": "key", "keys": "cmd+a", "times": 2 }),
            json!({ "do": "home", "expect": { "change": true }, "optional": true }),
            json!({ "do": "open_app", "name": "Notes", "fresh": true, "expect": "Today" }),
            json!({ "do": "close_app", "name": "Notes" }),
            json!({ "do": "open_url", "url": "https://example.com", "confirm": true }),
            json!({ "do": "read", "until": { "text": "End" }, "max": 3 }),
            json!({ "do": "read", "text": "Version" }),
            json!({ "do": "go", "path": ["General", "About"] }),
            json!({ "do": "back", "times": 2 }),
            json!({ "do": "reveal", "text": "Milk", "side": "right" }),
            json!({ "do": "pick", "at": [1, 2], "by": -3 }),
            json!({ "do": "set_switch", "text": "Wi-Fi", "on": true }),
            json!({ "do": "set_slider", "at": [1, 2], "share": 70 }),
            json!({ "do": "answer", "text": "Not Now" }),
            json!({ "do": "wait_for", "any": ["Paid"], "stop_on": ["Declined"], "timeout_ms": 9 }),
            json!({ "do": "wait_for", "unlocked": true }),
            json!({ "do": "assert", "gone": "Error", "soft": true }),
            json!({ "do": "pause" }),
            json!({ "do": "skip" }),
        ] {
            let a = made(v.clone());
            // and it crosses the pipe whole
            assert_eq!(serde_json::from_value::<Action>(serde_json::to_value(&a).unwrap()).unwrap(), a, "{v}");
        }
    }

    #[test]
    fn shared_names_become_typed_ones() {
        let Do::Drag { from, to, via, lift: true, .. } = made(json!({ "do": "drag", "at": [1, 2], "frame_id": 7, "to_at": [3, 4], "via": [[5, 6]], "lift": true })).what else { panic!() };
        assert_eq!((from.at, from.frame_id, to.at, to.frame_id, via), (Some([1.0, 2.0]), Some(7), Some([3.0, 4.0]), Some(7), vec![[5.0, 6.0]]));
        let Do::Drag { to, .. } = made(json!({ "do": "drag", "text": "A", "to_text": "B" })).what else { panic!() };
        assert_eq!(to, label("B"));
        // a path alone ends where it ends
        let Do::Drag { to, via, .. } = made(json!({ "do": "drag", "at": [0, 0], "via": [[1, 1], [2, 2]] })).what else { panic!() };
        assert_eq!((to.at, via), (Some([2.0, 2.0]), vec![[1.0, 1.0]]));
        assert_eq!(made(json!({ "do": "scroll", "to": "end", "text": "List" })).what, Do::ScrollEnd { to: End::End, at: Some(label("List")) });
        assert_eq!(made(json!({ "do": "scroll", "direction": "down", "at": [1, 2] })).what, Do::Scroll { direction: Direction::Down, amount: None, at: Some(Target { at: Some([1.0, 2.0]), ..Target::default() }) });
        assert_eq!(made(json!({ "do": "keyboard", "value": "detach" })).what, Do::Keyboard { mode: KeyboardMode::Detach });
        let a = made(json!({ "do": "scroll_to", "text": "End", "max": 40 }));
        assert!(matches!(a.what, Do::ScrollTo { max_scrolls: Some(40), .. }) && a.max.is_none());
        let Do::Type { text, into, replace: true, .. } = made(json!({ "do": "type", "text": "Rome", "into": "City", "nth": 2, "replace": true })).what else { panic!() };
        assert_eq!((&*text, into), ("Rome", Some(Target { nth: Some(2), ..label("City") })));
        let Do::Type { into: None, .. } = made(json!({ "do": "type", "text": "x" })).what else { panic!() };
        let Do::Type { code_from: Some(_), confirm: true, .. } = made(json!({ "do": "type", "code_from": "Messages", "into": "Code", "confirm": true })).what else { panic!() };
        let Do::Choose { path, .. } = made(json!({ "do": "choose", "text": "Sort", "path": ["By"], "item": "Date" })).what else { panic!() };
        assert_eq!(path, ["By", "Date"]);
        // a plain text is a condition too
        assert_eq!(made(json!({ "do": "home", "if": "Not Now" })).only_if.unwrap().text.as_deref(), Some("Not Now"));
    }

    #[test]
    fn earlier_forms_still_work() {
        let Do::Drag { from, hold_ms: 600, .. } = made(json!({ "do": "drag", "from": { "text": "A" }, "to": { "at": [1, 2] }, "hold_ms": 600 })).what else { panic!() };
        assert_eq!(from, label("A"));
        assert!(matches!(made(json!({ "do": "swipe", "direction": "up", "distance": 0.4 })).what, Do::Swipe { distance: Some(_), .. }));
        assert!(matches!(made(json!({ "do": "scroll", "direction": "up", "at": { "text": "List" } })).what, Do::Scroll { at: Some(_), .. }));
        assert!(matches!(made(json!({ "do": "keyboard", "mode": "attach" })).what, Do::Keyboard { .. }));
        assert!(matches!(made(json!({ "do": "assert", "not_text": "x" })).what, Do::Assert { gone: Some(_), .. }));
        assert_eq!(made(json!({ "do": "home", "if": { "not_text": "x" } })).only_if.unwrap().gone.as_deref(), Some("x"));
    }

    #[test]
    fn mistakes_come_back_with_the_usage() {
        let e = why(json!({ "do": "read", "label": "x" }));
        assert!(e.contains("`read` has no `label`") && e.contains("read(text?, direction?"), "{e}");
        assert!(why(json!({ "do": "press_home" })).contains("no action `press_home`"));
        assert!(why(json!({ "do": "scroll_end", "to": "end" })).contains("no action"));
        assert!(why(json!({ "do": "tap" })).contains("needs `text`, `at`"));
        assert!(why(json!({ "do": "set_switch", "text": "x" })).contains("needs `on`"));
        assert!(why(json!({ "do": "scroll" })).contains("`direction` or `to`"));
        assert!(why(json!({ "do": "scroll", "to": "end", "direction": "up" })).contains("not both"));
        assert!(why(json!({ "do": "drag", "text": "A" })).contains("`to_text` and `to_at`"));
        assert!(why(json!({ "do": "drag", "text": "A", "via": [] })).contains("empty"));
        assert!(why(json!({ "do": "type" })).contains("`code_from`"));
        assert!(why(json!({ "do": "type", "text": "x", "into": "City", "at": [1, 2] })).contains("one of"));
        assert!(why(json!({ "do": "pick", "at": [1, 2] })).contains("`by`"));
        assert!(why(json!({ "do": "choose", "text": "Sort" })).contains("`item`"));
        assert!(why(json!({ "do": "swipe", "direction": "north" })).contains("swipe(direction"));
        for v in [json!(null), json!([]), json!({}), json!({ "do": 3 })] {
            assert!(!why(v).is_empty());
        }
    }
}
