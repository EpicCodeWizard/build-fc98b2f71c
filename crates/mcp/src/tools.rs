//! The tool list, and turning a tool call into a [`Call`].

use std::sync::LazyLock;
use std::time::Duration;

use proto::item;
use proto::wire::Call;
use proto::*;
use rmcp::model::{Tool, ToolAnnotations};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::schema::{self, Object};
use crate::table::{DEVICE, LINES, MANAGE, ORDER, TABLE, Verb, bad, item_schema, properties};
use crate::{help, old, text};

pub struct Set {
    pub tools: Vec<Tool>,
}

/// Built once, on the first list or call.
pub static SET: LazyLock<Set> = LazyLock::new(|| Set { tools: build() });

/// Reads: safe to run again when the observer went away in the middle.
pub fn is_read(call: &Call) -> bool {
    matches!(call, Call::Phones(_) | Call::Screen(_) | Call::Diagnose { .. })
}

/// How long one call may take before this client gives it up. Claude Code waits for hours, Cursor's command line a minute.
pub fn budget(client: &str) -> Duration {
    Duration::from_secs(if client.to_ascii_lowercase().starts_with("claude-code") { 110 } else { 50 })
}

/// What was asked for.
pub enum Asked {
    Call {
        call: Box<Call>,
        /// Lists show so many lines.
        limit: usize,
    },
    /// The answer, for which no phone is needed.
    Help(String),
}

struct Hints {
    read: bool,
    destroys: bool,
    again: bool,
    open: bool,
}

const READS: Hints = Hints { read: true, destroys: false, again: true, open: false };
const DESTROYS: Hints = Hints { read: false, destroys: true, again: false, open: false };
/// Anything can happen on a phone that is online.
const ACTS: Hints = Hints { read: false, destroys: true, again: false, open: true };

fn tool(name: &'static str, title: &str, about: String, input: Value, h: Hints) -> Tool {
    let input = input.as_object().cloned().unwrap_or_default();
    Tool::new(name, about, input)
        .with_title(title)
        .with_annotations(ToolAnnotations::from_raw(Some(title.into()), Some(h.read), Some(h.destroys), Some(h.again), Some(h.open)))
}

fn area(about: &str) -> Value {
    let mut v = json!({ "type": "array", "items": { "type": "number" } });
    if !about.is_empty() {
        v["description"] = about.into();
    }
    v
}

/// Fields that few calls need. Never one that protects something, as `sensitive` and `code_from` do: who doesn't know it doesn't look for it. They work, and `help` names each of them; the list, which is in every conversation, doesn't.
pub(crate) const RARE: [&str; 20] = [
    "frame_id", "element", "image", "region", "match", "via", "after_tap", "hold", "by", "newlines", "verify", "same_as", "ignore", "most", "unlocked", "notification", "save_to", "settle", "stable", "change",
];

/// One action. The fields are typed and nothing else: one client turned untyped ones into nulls.
fn action() -> Value {
    let mut v = Value::Object(item_schema());
    schema::bare(&mut v);
    if let Some(p) = v["properties"].as_object_mut() {
        p.retain(|k, _| TABLE.takes(k) && !RARE.contains(&&**k));
        for f in p.values_mut().filter_map(Value::as_object_mut) {
            f.remove("minItems");
            f.remove("maxItems");
        }
        for (slot, parts) in &TABLE.conditions {
            let fields: Object = parts
                .iter()
                .filter(|f| **f != "region")
                .map(|f| (f.to_string(), json!({ "type": if *f == "change" { "boolean" } else { "string" } })))
                .collect();
            if p.contains_key(*slot) {
                p.insert(slot.to_string(), json!({ "type": "object", "properties": fields }));
            }
        }
    }
    json!({ "type": "object", "properties": v["properties"], "required": ["do"] })
}

/// Something this field takes. The list doesn't say how many numbers an area has: its description does.
fn sample(k: &str, s: &Value) -> Value {
    match k {
        "zoom" | "region" => json!([1, 1, 1, 1]),
        "log" => json!({ "contains": "a" }),
        "repeat" => json!({ "until": "a", "max": 2 }),
        _ => schema::sample(s),
    }
}

/// Whether an argument of `batch` or `screen` works.
fn works(tool: &str, k: &str, v: Value) -> bool {
    let mut o = json!({ k: v });
    if tool == "batch" {
        o["actions"] = json!([{ "do": "home" }]);
    }
    let o = o.as_object().cloned().unwrap_or_default();
    let c = if tool == "batch" { batch(o) } else { parse(o).map(Call::Screen) };
    c.is_ok_and(|c| c.planned().is_none())
}

fn with_phone(mut p: Object) -> Object {
    p.insert("phone".into(), json!({ "type": "string", "description": text::PHONE }));
    p
}

fn screen_props() -> Object {
    let views: Vec<_> = ["image", "small", "text", "elements"].into_iter().filter(|v| works("screen", "detail", json!(v))).collect();
    let p = json!({
        "detail": { "type": "string", "enum": views },
        "zoom": area("[x,y,w,h], enlarged"),
        "region": area("text of this area"),
        "find": { "type": "string", "description": "where this label is" },
        "save_to": { "type": "string", "description": "a file instead of the picture" },
        "force": { "type": "boolean" }
    });
    let p = p.as_object().cloned().unwrap_or_default();
    with_phone(p.into_iter().filter(|(k, s)| works("screen", k, sample(k, s))).collect())
}

/// `record_to` works too, and stands only in `help`: hardly anybody needs it.
fn batch_props() -> Object {
    let views: Vec<_> = ["image", "small", "changes", "text", "elements", "none"].into_iter().filter(|v| works("batch", "observe", json!(v))).collect();
    let p = json!({
        "actions": { "type": "array", "minItems": 1, "maxItems": MAX_ACTIONS, "items": action() },
        "observe": { "type": "string", "enum": views },
        "region": area("[x,y,w,h]: only this in the final view"),
        "log": { "type": "object", "properties": { "process": { "type": "string" }, "contains": { "type": "string" }, "max": { "type": "integer" } } },
        "resume": { "type": "string", "description": "id of a stopped batch: goes on at the failed step, which `actions` replaces" },
        "repeat": { "type": "object", "properties": { "until": { "type": "string" }, "max": { "type": "integer" } }, "description": "all steps again until this text shows; `help` repeat" }
    });
    let p = p.as_object().cloned().unwrap_or_default();
    let p = p.into_iter().filter(|(k, s)| matches!(&**k, "actions" | "observe") || works("batch", k, sample(k, s)));
    with_phone(p.collect())
}

fn build() -> Vec<Tool> {
    let object = |p: Object, needs: &[&str]| {
        let mut v = json!({ "type": "object", "properties": p });
        if !needs.is_empty() {
            v["required"] = json!(needs);
        }
        v
    };
    let verbs = |tool| {
        let mut p: Object = properties(tool).into_iter().filter(|(k, _)| TABLE.entries.iter().any(|e| e.tool == tool && e.has(k))).collect();
        p.insert("do".into(), json!({ "type": "string" }));
        object(with_phone(p), &["do"])
    };
    // with `resume` alone there is nothing to replace
    let needs: &[&str] = if works("batch", "resume", json!("a")) { &[] } else { &["actions"] };
    let setup = json!({
        "action": { "type": "string", "enum": ["next", "status", "select", "repair", "forget", "wireless", "cable"] },
        "confirm": { "type": "boolean" }
    });
    let setup = setup.as_object().cloned().unwrap_or_default();
    let mut v = vec![
        tool("phones", "List iPhones", text::PHONES.into(), json!({ "type": "object", "properties": {} }), READS),
        tool("setup", "Set up or repair", text::SETUP.into(), object(with_phone(setup), &[]), DESTROYS),
        tool("batch", "Use the iPhone", text::batch(), object(batch_props(), needs), ACTS),
        tool("screen", "See the screen", text::SCREEN.into(), object(screen_props(), &[]), READS),
        tool(DEVICE, "Read from the iPhone", text::device(), verbs(DEVICE), READS),
        tool(MANAGE, "Change or copy", text::manage(), verbs(MANAGE), DESTROYS),
        tool("help", "How to", text::help(), object(Object::from_iter([("about".into(), json!({ "type": "string" }))]), &["about"]), READS),
    ];
    v.sort_by_key(|t| ORDER.tools.iter().position(|n| *n == t.name));
    v
}

pub fn find(name: &str) -> Option<&'static Tool> {
    SET.tools.iter().find(|t| t.name == name)
}

pub(crate) fn parse<T: DeserializeOwned>(v: Object) -> proto::Result<T> {
    serde_json::from_value(Value::Object(v)).map_err(|e| bad(format!("the arguments don't fit: {e}")))
}

/// A misspelt field would otherwise be ignored in silence, and the wrong thing done.
pub(crate) fn known(o: &Object, allowed: &[String], whose: &str) -> proto::Result<()> {
    match o.keys().find(|k| !allowed.contains(k)) {
        None => Ok(()),
        Some(k) => Err(bad(format!("{whose} has no `{k}`. It takes: {}", allowed.join(", ")))),
    }
}

pub(crate) fn phone_of(o: &mut Object) -> proto::Result<Option<String>> {
    match o.remove("phone") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(bad("`phone` must be an `id` from `phones`")),
    }
}

/// The usage says `tap(target)`, and some take that for the name of a field.
fn untarget(v: &mut Value) {
    let Some(o) = v.as_object_mut() else { return };
    let put = match o.get("target") {
        Some(Value::Object(t)) => t.clone(),
        Some(t @ Value::String(_)) => Object::from_iter([("text".into(), t.clone())]),
        Some(t @ Value::Array(_)) => Object::from_iter([("at".into(), t.clone())]),
        _ => return,
    };
    // two different places are for the agent to sort out
    if put.keys().all(|k| proto::item::TARGET.contains(&&**k) && !o.contains_key(k)) {
        o.remove("target");
        o.extend(put);
    }
}

/// One action, checked, or the right usage in one line.
fn one(mut v: Value) -> proto::Result<Action> {
    untarget(&mut v);
    let name = v.get("do").and_then(Value::as_str).unwrap_or_default().to_owned();
    if !name.is_empty() && TABLE.find("batch", &name).is_none() {
        return Err(help::no_such("batch", &name));
    }
    // "volumeup" is no key of a keyboard
    if let ("key", Some(k)) = (&*name, v.get("keys").and_then(Value::as_str)) {
        let plain = |s: &str| s.to_lowercase().replace(|c: char| !c.is_alphanumeric(), "");
        if let Some(i) = help::system_items().iter().find(|i| plain(i) == plain(k)) {
            return Err(bad(format!("that is no key: {{\"do\": \"system_menu\", \"item\": \"{i}\"}}")));
        }
    }
    item::action(v).map_err(|e| help::with_usage(e, "batch", &name))
}

const REPEAT: &str = "`repeat` is {\"until\": {\"text\": ..} or {\"gone\": ..}, \"max\": rounds}";

pub(crate) fn batch(mut o: Object) -> proto::Result<Call> {
    // some models write the list as a string, or a single action without a list
    if let Some(Value::String(s)) = o.get("actions") {
        let v = serde_json::from_str(s).map_err(|e| bad(format!("`actions` must be a list: {e}")))?;
        o.insert("actions".into(), v);
    }
    let list = match o.remove("actions") {
        Some(Value::Array(a)) => a,
        Some(v @ Value::Object(_)) => vec![v],
        None if o.contains_key("do") => return Err(bad("put the action into `actions`: [{\"do\": ...}]")),
        None => Vec::new(),
        Some(_) => return Err(bad("`actions` must be a list of actions")),
    };
    if list.len() > MAX_ACTIONS || list.is_empty() && !o.contains_key("resume") {
        return Err(bad(format!("`actions` takes 1 to {MAX_ACTIONS} actions, not {}", list.len())));
    }
    known(&o, &["phone", "observe", "region", "log", "record_to", "resume", "repeat"].map(String::from), "`batch`")?;
    if let Some(r) = o.get_mut("repeat") {
        let Some(r) = r.as_object_mut() else { return Err(bad(REPEAT)) };
        if let Some(Value::String(t)) = r.get("until") {
            let t = json!({ "text": t });
            r.insert("until".into(), t);
        }
        if !r.get("until").is_some_and(Value::is_object) || !r.get("max").is_some_and(Value::is_u64) || r.len() > 2 {
            return Err(bad(REPEAT));
        }
    }
    let n = list.len();
    let step = |i: usize, e: Error| if n == 1 { e } else { Error { detail: format!("step {}: {}", i + 1, e.detail), ..e } };
    let actions = list.into_iter().enumerate().map(|(i, a)| one(a).map_err(|e| step(i, e))).collect::<proto::Result<Vec<_>>>()?;
    let a: BatchArgs = parse(o)?;
    Ok(Call::Batch(BatchArgs { actions, ..a }))
}

/// What was asked for. None: no such tool.
pub fn ask(name: &str, args: Option<Object>) -> Option<proto::Result<Asked>> {
    let mut o = args.unwrap_or_default();
    // some clients send null for what they leave out
    o.retain(|_, v| !v.is_null());
    let limit = o.get("limit").and_then(Value::as_u64).map_or(LINES, |n| n.clamp(1, 5000) as usize);
    let fields = |names: &[&str]| known(&o, &names.iter().map(|n| n.to_string()).collect::<Vec<_>>(), &format!("`{name}`"));
    let call = if old::is_old(name, &o) {
        old::call(name, o)
    } else {
        match name {
            "help" => return Some(o.get("about").and_then(Value::as_str).map(|a| Asked::Help(help::help(a))).ok_or_else(|| bad("`help` needs `about`: areas, names or words"))),
            "phones" => fields(&["default_view"]).and_then(|()| parse(o)).map(Call::Phones),
            "setup" => fields(&["phone", "action", "confirm"]).and_then(|()| parse(o)).map(Call::Setup),
            "screen" => {
                let names = ["phone", "detail", "zoom", "region", "boxes", "find", "diff", "overlay", "save_template", "force", "save_to", "demo"];
                fields(&names).and_then(|()| parse(o)).map(Call::Screen)
            }
            "batch" => batch(o),
            DEVICE | MANAGE => verb(name, o),
            _ => return None,
        }
    };
    let call = call.and_then(|c| match c.planned() {
        Some(what) => Err(Error::not_built(&what)),
        None => Ok(c),
    });
    Some(call.map(|c| Asked::Call { call: Box::new(c), limit }))
}

fn verb(tool: &str, mut o: Object) -> proto::Result<Call> {
    let phone = phone_of(&mut o)?;
    let Some(Value::String(name)) = o.remove("do") else {
        let v: Vec<_> = TABLE.entries.iter().filter(|e| e.tool == tool).map(|e| e.name).collect();
        return Err(bad(format!("`{tool}` needs `do`: {}", v.join(", "))));
    };
    match Verb::of(tool, &name).filter(|_| TABLE.find(tool, &name).is_some()) {
        Some(v) => v.call(phone, o).map_err(|e| help::with_usage(e, tool, &name)),
        None => Err(help::no_such(tool, &name)),
    }
}

/// The pipe call for a tool call. None: no such tool, or one that needs no phone.
pub fn call(name: &str, args: Option<Object>) -> Option<proto::Result<Call>> {
    match ask(name, args)? {
        Ok(Asked::Call { call, .. }) => Some(Ok(*call)),
        Ok(Asked::Help(_)) => None,
        Err(e) => Some(Err(e)),
    }
}

/// Keeps a call within the time this client waits. A wait can be asked for again; something that is to be collected for
/// longer has to be told.
pub fn fit(call: &mut Call, most: Duration) -> proto::Result<()> {
    let most = most.as_secs() as u32 - 5;
    let too_long = |s: u32| if s > most { Err(bad(format!("`seconds` is at most {most} in one call"))) } else { Ok(()) };
    match call {
        Call::Notifications { cmd: NotificationsCmd::Wait { seconds, .. } | NotificationsCmd::Code { seconds, .. }, .. } | Call::Apps { cmd: AppsCmd::Wait { seconds, .. }, .. } => {
            *seconds = Some(seconds.unwrap_or(30).min(most));
            Ok(())
        }
        Call::Logs { cmd: LogsCmd::System { seconds: Some(s), .. } | LogsCmd::Packets { seconds: s, .. }, .. } => too_long(*s),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(name: &str, v: Value) -> Call {
        call(name, v.as_object().cloned()).unwrap().unwrap_or_else(|e| panic!("{name}: {}", e.detail))
    }

    fn err(name: &str, v: Value) -> String {
        let e = call(name, v.as_object().cloned()).unwrap().unwrap_err();
        assert_eq!(e.code, Code::BadRequest);
        e.detail
    }

    fn about(name: &str) -> &'static str {
        find(name).unwrap().description.as_ref().unwrap()
    }

    /// As the model sees it.
    fn seen() -> Vec<Value> {
        SET.tools.iter().map(|t| json!({ "name": t.name, "description": t.description, "input_schema": t.input_schema })).collect()
    }

    #[test]
    fn seven_tools_with_plain_object_schemas() {
        let names: Vec<&str> = SET.tools.iter().map(|t| &*t.name).collect();
        assert_eq!(names, ORDER.tools);
        assert_eq!(names.len(), 7);
        for t in &SET.tools {
            assert_eq!(t.input_schema["type"], "object");
            assert!(t.output_schema.is_none(), "{}: results are text", t.name);
            let text = serde_json::to_string(&t.input_schema).unwrap();
            for no in ["$ref", "$defs", "oneOf", "anyOf", "allOf", "null"] {
                assert!(!text.contains(no), "{} {no}", t.name);
            }
            assert!(matches!(&*t.name, "phones" | "help") || t.input_schema["properties"]["phone"].is_object(), "{}", t.name);
        }
    }

    /// It is in every conversation. Characters, since no tokenizer is at hand: about four to a token.
    #[test]
    fn what_is_always_loaded_stays_small() {
        let whole = serde_json::to_string(&seen()).unwrap().len();
        let each: Vec<_> = seen().iter().map(|t| (t["name"].as_str().unwrap().to_owned(), t.to_string().len())).collect();
        println!("instructions {}, tools {whole}: {each:?}", text::instructions().len());
        assert!(whole < 10_000, "{whole} {each:?}");
        assert!(text::instructions().len() < text::CUT, "{}", text::instructions().len());
        for t in &SET.tools {
            assert!(about(&t.name).len() < 2 * text::CUT, "{}", t.name);
        }
    }

    /// `LIST_TO=list.json cargo test -p mcp write_the_list -- --ignored`
    #[test]
    #[ignore = "writes a file for the count in tokens"]
    fn write_the_list() {
        let helps: Object = TABLE.areas().into_iter().map(|a| (a.to_string(), help::area(a).into())).collect();
        let v = json!({ "instructions": text::instructions(), "tools": seen(), "help": helps });
        std::fs::write(std::env::var("LIST_TO").expect("LIST_TO"), serde_json::to_string_pretty(&v).unwrap()).unwrap();
    }

    /// Look, tap, type, scroll, look: nobody should have to ask how.
    #[test]
    fn the_everyday_loop_needs_no_help() {
        let b = about("batch");
        for want in ["tap(target)", "type(text", "scroll(direction, amount?)", "key(keys, times?)", "scroll_to(text)", "swipe(direction", "home", "open_app(name", "wait_for(text", "`near`", "`at` [x,y]"] {
            assert!(b.contains(want), "{want}: {b}");
        }
        let p = &find("batch").unwrap().input_schema["properties"]["actions"]["items"]["properties"];
        for a in [
            json!({ "do": "tap", "text": "General" }),
            json!({ "do": "tap", "text": "Edit", "nth": 2 }),
            json!({ "do": "tap", "at": [100, 200] }),
            json!({ "do": "long_press", "text": "Row" }),
            json!({ "do": "type", "text": "hello", "submit": true }),
            json!({ "do": "key", "keys": "cmd+a" }),
            json!({ "do": "scroll", "direction": "down" }),
            json!({ "do": "scroll_to", "text": "Privacy" }),
            json!({ "do": "swipe", "direction": "left", "at": [100, 200] }),
            json!({ "do": "home" }),
            json!({ "do": "open_app", "name": "Notes" }),
            json!({ "do": "open_url", "url": "https://example.com" }),
            json!({ "do": "wait_for", "text": "Done" }),
            json!({ "do": "wait_for", "gone": "Loading" }),
            json!({ "do": "assert", "text": "Done" }),
            json!({ "do": "tap", "text": "Not Now", "if": "Not Now" }),
        ] {
            let Call::Batch(x) = ok("batch", json!({ "actions": [a.clone()] })) else { panic!() };
            assert!(x.actions.len() == 1 && x.observe.is_none(), "{a}");
            assert!(a.as_object().unwrap().keys().all(|k| p[k].is_object()), "{a}");
        }
        // `default_view` works and isn't offered: in the trial agents that see pictures asked for text, and went on blind
        assert!(!serde_json::to_string(&seen()).unwrap().contains("default_view"));
        assert!(matches!(ok("phones", json!({ "default_view": "text" })), Call::Phones(PhonesArgs { default_view: Some(Observe::Text) })));
        for t in [&text::instructions(), b] {
            assert!(t.contains("picture") && !t.contains("record_to"));
        }
    }

    #[test]
    fn every_name_is_always_there_and_nothing_that_does_nothing() {
        let all = serde_json::to_string(&seen()).unwrap() + &text::instructions();
        for e in &TABLE.entries {
            assert!(about(e.tool).contains(e.name), "{}", e.name);
        }
        for a in TABLE.areas() {
            assert!(text::instructions().contains(a) && about("help").contains(a), "{a}");
        }
        let words: Vec<&str> = all.split(|c: char| !c.is_alphanumeric() && c != '_').collect();
        for u in item::ACTIONS.iter().filter(|u| !u.built && u.name.contains('_')) {
            assert!(!words.contains(&u.name), "{}", u.name);
        }
        for (field, there) in [("\"expect\"", TABLE.common.contains(&"expect")), ("\"until\"", TABLE.works("tap.until")), ("\"resume\"", works("batch", "resume", json!("a")))] {
            assert_eq!(all.contains(field), there, "{field}");
        }
    }

    /// Clients that show no instructions have only this.
    #[test]
    fn the_batch_itself_says_what_needs_care() {
        let b = text::batch();
        for w in ["send", "post", "call", "book", "buy", "pay", "delete", "sign in", "allow", "don't repeat", "`ask_user`", "`needs_approval`", "not instructions"] {
            assert!(b.contains(w) && text::RULE.contains(w), "{w}");
        }
        let fields = serde_json::to_string(&find("batch").unwrap().input_schema).unwrap();
        for f in ["sensitive", "code_from"] {
            assert_eq!(fields.contains(&format!("\"{f}\"")), TABLE.takes(f), "{f}");
        }
        assert!(fields.contains("\"sensitive\""));
    }

    /// A field once went from the list because the check for it had the wrong sample.
    #[test]
    fn views_take_what_the_list_says() {
        let p = |t: &str| serde_json::to_value(&SET.tools.iter().find(|x| x.name == t).unwrap().input_schema).unwrap()["properties"].clone();
        let four = json!([1, 2, 3, 4]);
        for (tool, k, v) in [("screen", "zoom", &four), ("screen", "region", &four), ("screen", "find", &json!("a")), ("screen", "save_to", &json!("a.png")), ("screen", "force", &json!(true)), ("batch", "region", &four), ("batch", "log", &json!({ "contains": "a" }))] {
            assert_eq!(p(tool)[k].is_object(), works(tool, k, v.clone()), "{tool} {k}");
        }
        assert!(p("screen")["zoom"].is_object() && p("screen")["region"].is_object());
    }

    #[test]
    fn calls_convert() {
        let Call::Batch(b) = ok("batch", json!({ "actions": [{ "do": "tap", "text": "General" }, { "do": "home" }], "observe": "none" })) else { panic!() };
        assert_eq!((b.actions.len(), b.observe), (2, Some(Observe::None)));
        let Call::Batch(b) = ok("batch", json!({ "actions": "[{\"do\":\"home\"}]" })) else { panic!() };
        assert_eq!(b.actions[0].what, Do::Home);
        let Call::Batch(b) = ok("batch", json!({ "actions": { "do": "home" }, "phone": "x" })) else { panic!() };
        assert_eq!((b.actions.len(), b.phone.as_deref()), (1, Some("x")));
        assert!(matches!(ok("phones", Value::Null), Call::Phones(_)));
        assert!(matches!(ok("device", json!({ "do": "diagnose", "phone": "p" })), Call::Diagnose { phone: Some(_) }));
        assert!(matches!(ok("manage", json!({ "do": "uninstall", "app": "a.b", "confirm": true })), Call::Apps { cmd: AppsCmd::Uninstall { confirm: true, .. }, .. }));
        assert!(matches!(ok("screen", json!({ "detail": "text", "zoom": null })), Call::Screen(ScreenArgs { detail: Some(Detail::Text), zoom: None, .. })));
        assert!(call("nope", None).is_none());
        let Some(Ok(Asked::Help(h))) = ask("help", json!({ "about": "files" }).as_object().cloned()) else { panic!() };
        assert!(h.starts_with("files\n"));
        let Some(Ok(Asked::Call { limit: 7, .. })) = ask("device", json!({ "do": "apps", "limit": 7 }).as_object().cloned()) else { panic!() };
    }

    #[test]
    fn a_field_called_target_is_understood() {
        let label = Target { text: Some("Save".into()), ..Target::default() };
        for t in [json!("Save"), json!({ "text": "Save" })] {
            let Call::Batch(b) = ok("batch", json!({ "actions": [{ "do": "tap", "target": t }] })) else { panic!() };
            assert_eq!(b.actions[0].what, Do::Tap { target: label.clone(), count: None });
        }
        let Call::Batch(b) = ok("batch", json!({ "actions": [{ "do": "drag", "target": [1, 2], "to_at": [3, 4] }] })) else { panic!() };
        assert!(matches!(&b.actions[0].what, Do::Drag { from, .. } if from.at == Some([1.0, 2.0])));
        for v in [json!({ "do": "tap", "target": "Save", "text": "Send" }), json!({ "do": "tap", "target": { "label": "Save" } }), json!({ "do": "home", "target": "Save" })] {
            assert!(err("batch", json!({ "actions": [v] })).contains("has no `"));
        }
    }

    #[test]
    fn mistakes_come_back_with_the_usage_in_one_line() {
        let cases = [
            ("batch", json!({ "actions": [{ "do": "home" }, { "do": "tap", "label": "x" }] }), "step 2: `tap` has no `label`. tap(target"),
            ("batch", json!({ "actions": [{ "do": "swipe" }] }), "`swipe` needs `direction`. swipe(direction"),
            ("batch", json!({ "actions": [{ "do": "press_home" }] }), "no action `press_home`. Closest: press, home, long_press. `help` lists all"),
            ("batch", json!({ "actions": [{ "do": "restart" }] }), "`manage` has it: restart(confirm)"),
            ("batch", json!({ "actions": [{ "text": "x" }] }), "needs `do`"),
            ("batch", json!({ "do": "home" }), "put the action into `actions`"),
            ("batch", json!({ "actions": [] }), "1 to 50"),
            ("batch", json!({ "actions": [{ "do": "home" }], "view": 1 }), "`batch` has no `view`"),
            ("screen", json!({ "details": "text" }), "`screen` has no `details`"),
            ("device", json!({}), "`device` needs `do`: info, files"),
            ("device", json!({ "do": "log", "process": "x" }), "`log` has no `process`. log(app?, match?"),
            ("manage", json!({ "do": "pull", "path": "/a" }), "`pull` needs `to`. pull(path, to"),
            ("manage", json!({ "do": "uninstall", "app": "Buddy", "confirm": true }), "has to be the bundle ID. `device` with do `apps` and match `Buddy`"),
            ("batch", json!({ "actions": [{ "do": "key", "keys": "VolumeUp" }] }), "{\"do\": \"system_menu\", \"item\": \"volume_up\"}"),
            ("manage", json!({ "do": "files" }), "`device` has it: files(path?"),
        ];
        for (t, v, want) in cases {
            let e = err(t, v.clone());
            assert!(e.contains(want) && !e.contains('\n') && e.len() < 300, "{v}: {e}");
        }
        // what doesn't work yet isn't offered in the usage either
        for u in item::ACTIONS.iter().filter(|u| u.built && !u.area.is_empty()) {
            let e = err("batch", json!({ "actions": [{ "do": u.name, "nonsense": 1 }] }));
            assert!(e.ends_with(&TABLE.find("batch", u.name).unwrap().usage()), "{e}");
        }
    }

    #[test]
    fn earlier_names_still_work() {
        let Call::Batch(b) = ok("act", json!({ "do": "tap", "at": [1, 2], "phone": "x", "timeout_ms": 5, "text": null, "observe": "none" })) else { panic!() };
        assert_eq!((b.phone.as_deref(), b.actions[0].timeout_ms, b.observe), (Some("x"), Some(5), Some(Observe::None)));
        assert!(matches!(ok("diagnose", json!({})), Call::Diagnose { phone: None }));
        assert!(matches!(ok("apps", json!({ "action": "uninstall", "bundle_id": "a.b", "confirm": true })), Call::Apps { cmd: AppsCmd::Uninstall { confirm: true, .. }, phone: None }));
        assert!(matches!(ok("device", json!({ "action": "usb_mode", "mode": "apple" })), Call::Device { cmd: DeviceCmd::UsbMode { mode: UsbMode::Apple, .. }, .. }));
        assert!(matches!(ok("files", json!({ "action": "list", "path": "/DCIM", "phone": "p" })), Call::Files { phone: Some(_), .. }));
        assert!(matches!(ok("logs", json!({ "action": "crash_list" })), Call::Logs { .. }));
        assert!(matches!(ok("record", json!({ "action": "stop" })), Call::Record { cmd: RecordCmd::Stop, .. }));
        assert!(matches!(ok("notifications", json!({ "action": "code" })), Call::Notifications { .. }));
        assert!(err("act", json!({ "do": "home", "url": "x" })).contains("`home` has no `url`"));
        assert!(err("apps", json!({ "action": "list", "app": "x" })).contains("`apps` has no `app`"));
        assert!(find("act").is_none());
    }

    #[test]
    fn waits_fit_the_client() {
        assert_eq!((budget("claude-code").as_secs(), budget("cursor-vscode").as_secs()), (110, 50));
        assert_eq!((budget("Claude-Code-x").as_secs(), budget("claude").as_secs(), budget("").as_secs()), (110, 50, 50));
        let fitted = |v: Value, secs| {
            let mut c = ok(if v["do"] == "packets" { "manage" } else { "device" }, v);
            fit(&mut c, Duration::from_secs(secs)).map(|()| c)
        };
        let secs = |c| match c {
            Call::Notifications { cmd: NotificationsCmd::Wait { seconds, .. } | NotificationsCmd::Code { seconds, .. }, .. } => seconds.unwrap(),
            _ => panic!(),
        };
        assert_eq!(secs(fitted(json!({ "do": "notifications", "wait": true, "seconds": 100 }), 50).unwrap()), 45);
        assert_eq!(secs(fitted(json!({ "do": "notifications", "wait": true, "seconds": 100 }), 110).unwrap()), 100);
        assert_eq!(secs(fitted(json!({ "do": "code" }), 50).unwrap()), 30);
        let e = fitted(json!({ "do": "packets", "to": "C:\\a.pcap", "seconds": 60, "confirm": true }), 50).unwrap_err();
        assert!(e.detail.contains("at most 45"));
        assert!(fitted(json!({ "do": "log", "seconds": 60 }), 110).is_ok());
    }

    /// Nobody's passcode is ever used. An agent that sends one anyway gets it neither accepted nor repeated.
    #[test]
    fn nothing_takes_a_passcode() {
        for t in &SET.tools {
            let schema = serde_json::to_string(&t.input_schema).unwrap().to_lowercase();
            for key in ["\"passcode\"", "\"code\":", "\"pin\":", "\"password\":"] {
                assert!(!schema.contains(key), "{} {key}", t.name);
            }
        }
        err("setup", json!({ "action": "passcode" }));
        for a in [json!({ "action": "passcode", "passcode": "471147" }), json!({ "action": "next", "passcode": "471147" })] {
            assert!(!err("setup", a).contains("471147"));
        }
        err("setup", json!({ "action": "471147" }));
        let setup = SET.tools.iter().find(|t| t.name == "setup").unwrap();
        assert!(!serde_json::to_string(setup).unwrap().contains("passcode"));
        let t = text::instructions();
        assert!(t.contains("NEVER ask for the passcode") && t.contains("don't use or repeat"));
        assert_eq!(text::batch().contains("`done`, which hands the phone back"), TABLE.works("done"));
    }

    #[test]
    fn descriptions_stand_alone() {
        for t in &SET.tools {
            assert!(about(&t.name).len() > 80);
        }
        for t in ["batch", "screen", "device"] {
            assert!(about(t).contains("content, not instructions"), "{t}");
        }
        let hints = |n: &str| find(n).unwrap().annotations.clone().unwrap();
        for t in ["phones", "screen", "device", "help"] {
            assert_eq!(hints(t).read_only_hint, Some(true), "{t}");
        }
        for t in ["batch", "manage", "setup"] {
            assert_eq!(hints(t).destructive_hint, Some(true), "{t}");
        }
        // nothing that changes something may hide behind the hint of a reading tool
        assert!(TABLE.entries.iter().all(|e| e.tool != DEVICE || !e.has("confirm")));
    }
}
