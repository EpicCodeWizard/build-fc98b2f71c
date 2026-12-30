//! What can be asked for: the actions of `batch` from [`proto::item::ACTIONS`], and here what `device` and `manage` do.
//! The list, `help` and the errors are made from these two tables. A part that does nothing yet is in none of them, which
//! is found out by asking [`Call::planned`].

use std::sync::LazyLock;

use proto::item::{self, ACTIONS, COMMON, TARGET, Usage};
use proto::wire::Call;
use proto::*;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::schema::{self, Object};

pub const DEVICE: &str = "device";
pub const MANAGE: &str = "manage";

/// Something `device` or `manage` does.
pub struct Verb {
    pub tool: &'static str,
    pub name: &'static str,
    pub area: &'static str,
    pub needs: &'static [&'static str],
    pub takes: &'static [&'static str],
}

const fn reads(name: &'static str, area: &'static str, needs: &'static [&'static str], takes: &'static [&'static str]) -> Verb {
    Verb { tool: DEVICE, name, area, needs, takes }
}

const fn does(name: &'static str, area: &'static str, needs: &'static [&'static str], takes: &'static [&'static str]) -> Verb {
    Verb { tool: MANAGE, name, area, needs, takes }
}

pub const VERBS: [Verb; 35] = [
    reads("diagnose", "info", &[], &[]),
    reads("info", "info", &[], &["with"]),
    // until `info` has them
    reads("battery", "info", &[], &[]),
    reads("storage", "info", &[], &[]),
    reads("orientation", "info", &[], &[]),
    reads("last_batch", "scripts", &[], &[]),
    reads("notifications", "notifications", &[], &["app", "match", "limit", "wait", "seconds"]),
    reads("code", "notifications", &[], &["app", "seconds", "with"]),
    reads("media", "media", &[], &[]),
    reads("apps", "apps", &[], &["match", "with", "limit", "wait", "seconds"]),
    reads("files", "files", &[], &["path", "app", "match", "newest", "since", "limit"]),
    reads("jobs", "files", &[], &[]),
    reads("log", "logs", &[], &["app", "match", "seconds", "limit"]),
    reads("crashes", "logs", &[], &["app", "limit"]),
    reads("crash", "logs", &["app"], &["newest"]),
    reads("record_status", "record", &[], &[]),
    does("notification_action", "notifications", &["id", "label", "confirm"], &[]),
    does("notifications_clear", "notifications", &["app"], &["label", "confirm"]),
    does("media", "media", &["name"], &["app", "level", "confirm"]),
    does("ask_app", "apps", &["app", "text"], &[]),
    does("note", "apps", &["app", "text"], &[]),
    does("install", "apps", &["path", "confirm"], &[]),
    does("uninstall", "apps", &["app", "confirm"], &[]),
    does("pull", "files", &["path", "to"], &["app", "match", "newest", "confirm"]),
    does("push", "files", &["path", "to"], &["app"]),
    does("delete", "files", &["path", "confirm"], &["app"]),
    does("crash_pull", "logs", &["name", "to"], &[]),
    does("packets", "logs", &["to", "seconds", "confirm"], &[]),
    does("record_start", "record", &["to"], &["seconds", "audio", "frames"]),
    does("record_stop", "record", &[], &[]),
    does("usb_mode", "power", &["mode"], &["force", "confirm"]),
    does("sleep", "power", &[], &[]),
    does("restart", "power", &["confirm"], &[]),
    does("shut_down", "power", &["confirm"], &[]),
    does("post_notification", "power", &["name", "confirm"], &[]),
];

/// What comes first, for the whole face. See the file.
pub struct Order {
    pub tools: Vec<&'static str>,
    /// Name and fields, as `text|gone` or `into?`.
    pub everyday: Vec<(&'static str, Vec<&'static str>)>,
    /// The same for others that need more words than the table has.
    pub brief: Vec<(&'static str, Vec<&'static str>)>,
    pub areas: Vec<&'static str>,
    names: Vec<&'static str>,
}

pub static ORDER: LazyLock<Order> = LazyLock::new(|| {
    let mut o = Order { tools: Vec::new(), everyday: Vec::new(), brief: Vec::new(), areas: Vec::new(), names: Vec::new() };
    for (key, words) in include_str!("order.txt").lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split_once(':')) {
        let mut w = words.split_whitespace();
        match key {
            "tools" => o.tools.extend(w),
            "areas" => o.areas.extend(w),
            "names" => o.names.extend(w),
            "brief" => o.brief.extend(w.next().map(|n| (n, w.collect()))),
            "everyday" => o.everyday.extend(w.next().map(|n| (n, w.collect()))),
            _ => {}
        }
    }
    o
});

/// What a list is cut to when nobody says how long it may be.
pub const LINES: usize = 20;

pub(crate) fn bad(why: impl Into<String>) -> Error {
    Error::new(Code::BadRequest, why)
}

/// The fields of `device` and `manage`.
pub fn properties(tool: &str) -> Object {
    let text = || json!({ "type": "string" });
    let number = || json!({ "type": "integer" });
    let yes = || json!({ "type": "boolean" });
    let v = if tool == DEVICE {
        json!({ "app": text(), "match": text(), "path": text(), "newest": number(), "since": text(), "limit": number(), "seconds": number(), "wait": yes(), "with": { "type": "array", "items": text() } })
    } else {
        json!({
            "app": text(), "text": text(), "path": text(), "to": text(), "name": text(), "match": text(), "newest": number(), "id": text(), "label": text(), "seconds": number(),
            "frames": number(), "level": { "type": "number" }, "mode": { "type": "string", "enum": ["control", "apple"] }, "force": yes(), "audio": yes(), "confirm": yes()
        })
    };
    v.as_object().cloned().unwrap_or_default()
}

fn typed<T: DeserializeOwned>(v: Value) -> Result<T> {
    serde_json::from_value(v).map_err(|e| bad(e.to_string()))
}

fn rename(o: &mut Object, from: &str, to: &str) {
    if let Some(v) = o.remove(from) {
        o.insert(to.into(), v);
    }
}

impl Verb {
    pub fn of(tool: &str, name: &str) -> Option<&'static Verb> {
        VERBS.iter().find(|v| v.tool == tool && v.name == name)
    }

    /// Checks the arguments and makes the call of it.
    pub fn call(&self, phone: Option<String>, o: Object) -> Result<Call> {
        let known = |f: &Value| self.choices().iter().any(|c| f == c);
        if let Some(w) = o.get("with").filter(|w| !w.as_array().map_or_else(|| known(w), |a| a.iter().all(known))) {
            // what works now, not all that is planned
            let v = self.with();
            let w: String = w.to_string().chars().take(60).collect();
            return Err(bad(if v.is_empty() { format!("`{}` has no `with` yet", self.name) } else { format!("`with` takes {}, not {w}", v.join(", ")) }));
        }
        if let Some(k) = o.keys().find(|k| !self.needs.iter().chain(self.takes).any(|f| f == k)) {
            return Err(bad(format!("`{}` has no `{k}`", self.name)));
        }
        // a missing yes is answered by the phone's side, which says what for
        if let Some(n) = self.needs.iter().find(|n| **n != "confirm" && !o.contains_key(**n)) {
            return Err(bad(format!("`{}` needs `{n}`", self.name)));
        }
        let c = self.made(phone.clone(), o.clone())?;
        // lists are cut here as long as the other side doesn't do it
        if o.contains_key("limit") && c.planned().as_deref() == Some("`limit`") {
            let mut o = o;
            o.remove("limit");
            return self.made(phone, o);
        }
        Ok(c)
    }

    fn made(&self, phone: Option<String>, mut o: Object) -> Result<Call> {
        let action = match (self.tool, self.name) {
            (_, "log") => {
                rename(&mut o, "app", "process");
                rename(&mut o, "match", "contains");
                rename(&mut o, "limit", "max_lines");
                "system"
            }
            (_, "notifications") => {
                rename(&mut o, "match", "contains");
                if o.remove("wait") == Some(json!(true)) {
                    o.remove("limit");
                    "wait"
                } else if o.contains_key("seconds") {
                    return Err(bad("`seconds` goes with `wait: true`"));
                } else {
                    "list"
                }
            }
            (_, "apps") => {
                if o.remove("wait") == Some(json!(true)) {
                    rename(&mut o, "match", "app");
                    if !o.contains_key("app") {
                        return Err(bad("`wait` needs `match`: the name or bundle ID of the app"));
                    }
                    "wait"
                } else if o.contains_key("seconds") {
                    return Err(bad("`seconds` goes with `wait: true`"));
                } else {
                    rename(&mut o, "match", "query");
                    flags(&mut o);
                    "list"
                }
            }
            (_, "code") => {
                flags(&mut o);
                "code"
            }
            (_, "ask_app") => {
                rename(&mut o, "text", "reason");
                "ask"
            }
            (_, "info") => {
                flags(&mut o);
                "info"
            }
            (_, "files") => {
                let top = if o.contains_key("app") { "/" } else { "/DCIM" };
                o.entry("path").or_insert(top.into());
                "list"
            }
            (_, "uninstall") => {
                // names are not unique, and this can't be undone
                if let Some(a) = o.get("app").and_then(Value::as_str).filter(|a| !a.contains('.')) {
                    let a: String = a.chars().take(40).collect();
                    return Err(bad(format!("`app` has to be the bundle ID. `device` with do `apps` and match `{a}` has it")));
                }
                rename(&mut o, "app", "bundle_id");
                "uninstall"
            }
            (_, "push") => {
                rename(&mut o, "path", "from");
                rename(&mut o, "to", "path");
                "push"
            }
            (_, "notification_action") => {
                if let Some(id) = o.get("id").and_then(Value::as_str) {
                    let id: u32 = id.trim().parse().map_err(|_| bad("`id` is the number in front of the notification"))?;
                    o.insert("id".into(), id.into());
                }
                "perform"
            }
            (MANAGE, "media") => match o.remove("name").as_ref().and_then(Value::as_str) {
                Some("play") => "play",
                Some("pause") => "pause",
                Some("next") => "next",
                Some("previous") => "previous",
                Some("volume") => "volume",
                _ => return Err(bad("`name` is play, pause, next, previous or volume")),
            },
            (_, "media") => "get",
            (_, "crashes") => "crash_list",
            (_, "notifications_clear") => "clear",
            (_, "record_status") => "status",
            (_, "record_start") => "start",
            (_, "record_stop") => "stop",
            (_, "restart") => "reboot",
            (_, name) => name,
        };
        o.insert("action".into(), action.into());
        let v = Value::Object(o);
        Ok(match self.area {
            _ if self.name == "diagnose" => Call::Diagnose { phone },
            _ if matches!(self.name, "last_batch" | "jobs") => Call::Device { phone, cmd: typed(v)? },
            "info" | "power" => Call::Device { phone, cmd: typed(v)? },
            "notifications" => Call::Notifications { phone, cmd: typed(v)? },
            "media" => Call::Media { phone, cmd: typed(v)? },
            "apps" => Call::Apps { phone, cmd: typed(v)? },
            "files" => Call::Files { phone, cmd: typed(v)? },
            "logs" => Call::Logs { phone, cmd: typed(v)? },
            "record" => Call::Record { phone, cmd: typed(v)? },
            _ => Call::Scripts { cmd: typed(v)? },
        })
    }

    fn works(&self, o: Object) -> bool {
        self.call(None, o).is_ok_and(|c| c.planned().is_none())
    }

    fn least(&self) -> Object {
        let p = properties(self.tool);
        let mut o: Object = self.needs.iter().map(|n| (n.to_string(), schema::sample(&p[*n]))).collect();
        match self.name {
            "notification_action" => drop(o.insert("id".into(), "1".into())),
            "uninstall" => drop(o.insert("app".into(), "a.b".into())),
            "media" if self.tool == MANAGE => drop(o.insert("name".into(), "pause".into())),
            _ => {}
        }
        o
    }

    fn choices(&self) -> &'static [&'static str] {
        match self.name {
            "info" => &["battery", "ids", "orientation"],
            "apps" => &["system", "running", "sizes", "where"],
            "code" => &["any_age", "digits"],
            _ => &[],
        }
    }

    /// Those of them that work.
    pub fn with(&self) -> Vec<&'static str> {
        self.choices().iter().copied().filter(|w| self.works([("with".to_string(), json!([w]))].into_iter().collect())).collect()
    }

    /// With everything it needs, and this field.
    fn trial(&self, f: &str) -> Object {
        let mut o = self.least();
        match (self.name, f) {
            ("notifications" | "apps", "seconds") => drop(o.insert("wait".into(), true.into())),
            ("media", "level") => drop(o.insert("name".into(), "volume".into())),
            ("media", "app") => drop(o.insert("name".into(), "play".into())),
            _ => {}
        }
        if self.name == "apps" && matches!(f, "wait" | "seconds") {
            o.insert("match".into(), "a".into());
        }
        o.insert(f.into(), schema::sample(&properties(self.tool)[f]));
        o
    }

    fn try_field(&self, f: &str) -> bool {
        if f == "with" { !self.with().is_empty() } else { self.works(self.trial(f)) }
    }
}

/// `with: ["a", "b"]` to `a: true, b: true`.
fn flags(o: &mut Object) {
    let list = match o.remove("with") {
        Some(Value::Array(a)) => a,
        w => w.into_iter().collect(),
    };
    o.extend(list.iter().filter_map(Value::as_str).map(|f| (f.to_owned(), true.into())));
}

/// One line of either table, with what works in this version.
pub struct Entry {
    /// `batch`, `device` or `manage`.
    pub tool: &'static str,
    pub name: &'static str,
    pub area: &'static str,
    pub needs: Vec<&'static str>,
    pub takes: Vec<&'static str>,
}

impl Entry {
    pub fn has(&self, field: &str) -> bool {
        self.needs.iter().chain(&self.takes).any(|f| *f == field)
    }

    /// `drag(target, to_text?, to_at?)`
    pub fn usage(&self) -> String {
        let v: Vec<String> = self.needs.iter().map(|n| n.to_string()).chain(self.takes.iter().map(|n| format!("{n}?"))).collect();
        format!("{}({})", self.name, v.join(", "))
    }
}

/// The fields of an action, from the type they are read into.
pub fn item_schema() -> Object {
    schema::of::<item::Item>()
}

/// The parts of a condition that work in `if`, `expect` or `until`.
fn condition(slot: &str) -> Vec<&'static str> {
    let on = if slot == "until" { json!({ "do": "tap", "text": "a", "max": 2 }) } else { json!({ "do": "home" }) };
    let works = |f: &&str| {
        let mut v = on.clone();
        v[slot] = match *f {
            "change" => json!({ "change": true }),
            "region" => json!({ "text": "a", "region": [1, 1, 1, 1] }),
            f => json!({ f: "a" }),
        };
        item::action(v).is_ok_and(|a| a.planned().is_none())
    };
    ["text", "gone", "app", "change", "region"].into_iter().filter(works).collect()
}

/// An action with everything it needs, and this field.
fn trial(u: &Usage, f: Option<&str>, all: &Object) -> Result<Action> {
    let mut v = json!({ "do": u.name });
    for n in u.needs {
        match *n {
            "target" => v["text"] = json!("a"),
            n => v[n] = schema::sample(&all[n]),
        }
    }
    match (u.name, f) {
        ("keyboard", _) => v["value"] = json!("detach"),
        ("system_menu", _) => v["item"] = json!("rotate"),
        ("drag", None | Some("via" | "ms" | "lift" | "after_tap" | "confirm")) => v["to_text"] = json!("b"),
        ("pinch", None | Some("target")) => v["scale"] = json!(2),
        ("scroll", f) if f != Some("to") => v["direction"] = json!("down"),
        ("type", f) if f != Some("code_from") => v["text"] = json!("a"),
        ("choose", f) if f != Some("path") => v["item"] = json!("b"),
        ("pick", f) if f != Some("by") => v["value"] = json!("1"),
        _ => {}
    }
    match f {
        None | Some("target") => {}
        Some("until") if u.takes.contains(&"max") => (v["until"], v["max"]) = (json!("b"), json!(2)),
        Some("until") => v["until"] = json!("b"),
        Some("match") => v["match"] = json!("exact"),
        Some(f) => v[f] = schema::sample(&all[f]),
    }
    item::action(v)
}

pub struct Table {
    pub entries: Vec<Entry>,
    /// What every action takes besides.
    pub common: Vec<&'static str>,
    /// `if`, `expect`, `until` and what they take.
    pub conditions: Vec<(&'static str, Vec<&'static str>)>,
}

impl Table {
    pub fn find(&self, tool: &str, name: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.tool == tool && e.name == name)
    }

    /// Whether `tap.until`, `read` or `info.with` works. Nothing named: yes.
    pub fn works(&self, what: &str) -> bool {
        let (name, field) = what.split_once('.').unwrap_or((what, ""));
        what.is_empty() || self.entries.iter().any(|e| e.name == name && (field.is_empty() || e.has(field)))
    }

    pub fn areas(&self) -> Vec<&'static str> {
        ORDER.areas.iter().copied().filter(|a| self.entries.iter().any(|e| e.area == *a)).collect()
    }

    /// Whether any action can have this field.
    pub fn takes(&self, f: &str) -> bool {
        f == "do" || self.common.contains(&f) || self.entries.iter().filter(|e| e.tool == "batch").any(|e| e.has(f) || e.has("target") && TARGET.contains(&f))
    }
}

/// Built once, on the first list or call.
pub static TABLE: LazyLock<Table> = LazyLock::new(|| {
    let all = item_schema().get("properties").and_then(Value::as_object).cloned().unwrap_or_default();
    let mut entries = Vec::new();
    for u in ACTIONS.iter().filter(|u| u.built && !u.area.is_empty()) {
        let works = |f: Option<&str>| trial(u, f, &all).is_ok_and(|a| a.planned().is_none());
        if works(None) {
            let takes = u.takes.iter().copied().filter(|f| works(Some(f))).collect();
            entries.push(Entry { tool: "batch", name: u.name, area: u.area, needs: u.needs.to_vec(), takes });
        }
    }
    let whole = Verb::of(DEVICE, "info").is_some_and(|v| v.with().contains(&"battery"));
    for v in VERBS.iter().filter(|v| !(whole && matches!(v.name, "battery" | "storage" | "orientation"))) {
        if v.works(v.least()) {
            let takes = v.takes.iter().copied().filter(|f| v.try_field(f)).collect();
            entries.push(Entry { tool: v.tool, name: v.name, area: v.area, needs: v.needs.to_vec(), takes });
        }
    }
    entries.sort_by_key(|e| ORDER.names.iter().position(|n| *n == e.name).unwrap_or(usize::MAX));
    let conditions = ["if", "expect", "until"].into_iter().map(|c| (c, condition(c))).filter(|c| !c.1.is_empty()).collect();
    let home = |f: &&str| item::action(json!({ "do": "home", *f: schema::sample(&all[*f]) })).is_ok_and(|a| a.planned().is_none());
    Table { entries, common: COMMON.into_iter().filter(home).collect(), conditions }
});

#[cfg(test)]
mod tests {
    use super::*;

    /// One that can't even be tried would be missing from the list without a word.
    #[test]
    fn every_field_can_be_tried() {
        let all = item_schema()["properties"].as_object().cloned().unwrap();
        for u in ACTIONS.iter().filter(|u| !u.area.is_empty()) {
            for f in [None].into_iter().chain(u.takes.iter().copied().map(Some)) {
                if let Err(e) = trial(u, f, &all) {
                    panic!("{} {f:?}: {}", u.name, e.detail);
                }
            }
            assert!(ORDER.areas.contains(&u.area), "{}", u.name);
        }
        for v in &VERBS {
            assert_eq!(VERBS.iter().filter(|w| (w.tool, w.name) == (v.tool, v.name)).count(), 1, "{}", v.name);
            assert!(ORDER.areas.contains(&v.area), "{}", v.name);
            let p = properties(v.tool);
            assert!(v.needs.iter().chain(v.takes).all(|f| p.contains_key(*f)), "{}", v.name);
            v.call(None, v.least()).unwrap_or_else(|e| panic!("{}: {}", v.name, e.detail));
            for f in v.takes.iter().filter(|f| **f != "with") {
                v.call(None, v.trial(f)).unwrap_or_else(|e| panic!("{} {f}: {}", v.name, e.detail));
            }
        }
        for t in [DEVICE, MANAGE] {
            for f in properties(t).keys() {
                assert!(VERBS.iter().any(|v| v.tool == t && v.needs.iter().chain(v.takes).any(|x| x == f)), "nobody takes `{f}`");
            }
        }
    }

    #[test]
    fn the_order_names_everything_once_and_nothing_else() {
        let known = |n: &&str| ACTIONS.iter().any(|u| u.name == *n) || VERBS.iter().any(|v| v.name == *n);
        for n in ORDER.names.iter().chain(ORDER.everyday.iter().chain(&ORDER.brief).map(|e| &e.0)) {
            assert!(known(n), "{n}");
        }
        for v in [&ORDER.tools, &ORDER.areas, &ORDER.names] {
            assert!(v.iter().all(|n| v.iter().filter(|m| *m == n).count() == 1), "{v:?}");
        }
        for (name, fields) in ORDER.everyday.iter().chain(&ORDER.brief) {
            let u = Usage::of(name).unwrap();
            for f in fields.iter().flat_map(|f| f.trim_end_matches('?').split('|')) {
                assert!(u.needs.contains(&f) || u.takes.contains(&f) || COMMON.contains(&f) || u.needs.contains(&"target") && TARGET.contains(&f), "{name} {f}");
            }
        }
    }

    #[test]
    fn what_is_not_built_is_not_in_the_table() {
        for u in ACTIONS.iter().filter(|u| !u.area.is_empty()) {
            assert_eq!(TABLE.find("batch", u.name).is_some(), u.built, "{}", u.name);
        }
        assert!(TABLE.works("tap") && TABLE.works("") && !TABLE.works("nothing") && !TABLE.works("tap.nothing"));
    }

    #[test]
    fn verbs_become_calls() {
        let make = |tool, name, v: Value| Verb::of(tool, name).unwrap().call(Some("p".into()), v.as_object().cloned().unwrap());
        let Call::Apps { cmd: AppsCmd::Uninstall { bundle_id, confirm: true }, phone: Some(_) } = make(MANAGE, "uninstall", json!({ "app": "a.b", "confirm": true })).unwrap() else { panic!() };
        assert_eq!(bundle_id, "a.b");
        let Call::Files { cmd: FilesCmd::Push { from, path, .. }, .. } = make(MANAGE, "push", json!({ "path": "C:\\a", "to": "/b" })).unwrap() else { panic!() };
        assert_eq!((&*from, &*path), ("C:\\a", "/b"));
        for (v, want) in [(json!({}), "/DCIM"), (json!({ "app": "a.b" }), "/"), (json!({ "path": "/Books" }), "/Books")] {
            let Call::Files { cmd: FilesCmd::List { path, .. }, .. } = make(DEVICE, "files", v).unwrap() else { panic!() };
            assert_eq!(path, want);
        }
        assert!(matches!(make(DEVICE, "notifications", json!({ "wait": true, "match": "x", "seconds": 9 })), Ok(Call::Notifications { cmd: NotificationsCmd::Wait { seconds: Some(9), contains: Some(_), .. }, .. })));
        assert!(matches!(make(DEVICE, "notifications", json!({ "limit": 3 })), Ok(Call::Notifications { cmd: NotificationsCmd::List { limit: Some(3), .. }, .. })));
        for id in [json!(7), json!("7")] {
            assert!(matches!(make(MANAGE, "notification_action", json!({ "id": id, "label": "Clear", "confirm": true })), Ok(Call::Notifications { cmd: NotificationsCmd::Perform { id: 7, confirm: true, .. }, .. })));
        }
        assert!(matches!(make(DEVICE, "code", json!({ "with": ["any_age"] })), Ok(Call::Notifications { cmd: NotificationsCmd::Code { any_age: true, .. }, .. })));
        assert!(matches!(make(DEVICE, "log", json!({ "app": "x", "match": "y", "limit": 5 })), Ok(Call::Logs { cmd: LogsCmd::System { process: Some(_), contains: Some(_), max_lines: Some(5), .. }, .. })));
        assert!(matches!(make(MANAGE, "ask_app", json!({ "app": "Wallet", "text": "pay" })), Ok(Call::Apps { cmd: AppsCmd::Ask { .. }, .. })));
        assert!(matches!(make(MANAGE, "note", json!({ "app": "Notes", "text": "x" })), Ok(Call::Apps { cmd: AppsCmd::Note { .. }, .. })));
        assert!(matches!(make(DEVICE, "code", json!({ "with": ["digits"] })), Ok(Call::Notifications { cmd: NotificationsCmd::Code { digits: true, any_age: false, .. }, .. })));
        assert!(matches!(make(MANAGE, "restart", json!({ "confirm": true })), Ok(Call::Device { cmd: DeviceCmd::Reboot { confirm: true }, .. })));
        assert!(matches!(make(MANAGE, "usb_mode", json!({ "mode": "apple" })), Ok(Call::Device { cmd: DeviceCmd::UsbMode { mode: UsbMode::Apple, .. }, .. })));
        assert!(matches!(make(MANAGE, "media", json!({ "name": "volume", "level": 0.3 })), Ok(Call::Media { cmd: MediaCmd::Volume { .. }, .. })));
        let e = make(DEVICE, "info", json!({ "with": ["serial"] })).unwrap_err().detail;
        assert!(Verb::of(DEVICE, "info").unwrap().choices().iter().all(|c| e.contains(c) == TABLE.find(DEVICE, "info").is_some_and(|_| Verb::of(DEVICE, "info").unwrap().with().contains(c))), "{e}");
        // no yes: the other side says what it would be for
        assert!(matches!(make(MANAGE, "delete", json!({ "path": "/a" })), Ok(Call::Files { cmd: FilesCmd::Delete { confirm: false, .. }, .. })));
        for (tool, name, v) in [
            (DEVICE, "notifications", json!({ "seconds": 5 })),
            (DEVICE, "apps", json!({ "wait": true })),
            (DEVICE, "info", json!({ "with": ["passcode"] })),
            (MANAGE, "uninstall", json!({ "app": "Buddy", "confirm": true })),
            (MANAGE, "media", json!({ "name": "louder" })),
            (MANAGE, "notification_action", json!({ "id": "x", "label": "Clear" })),
            (MANAGE, "usb_mode", json!({ "mode": "other" })),
            (MANAGE, "pull", json!({ "path": "/a" })),
            (MANAGE, "sleep", json!({ "confirm": true })),
        ] {
            assert_eq!(make(tool, name, v.clone()).unwrap_err().code, Code::BadRequest, "{name} {v}");
        }
    }
}
