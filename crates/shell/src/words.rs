//! What can be typed: the commands and their fields, taken from the tables the tools are made of. Only the few words that
//! are the shell's own stand here.

use std::sync::LazyLock;

use mcp::schema::{self, Object};
use mcp::table::{self, DEVICE, MANAGE, ORDER, TABLE, Verb};
use mcp::{help, tools};
use proto::item::TARGET;
use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Text,
    /// One word: a key or an address.
    Word,
    Number,
    Yes,
    Choice(Vec<String>),
    /// So many numbers.
    Place(usize),
    List(Vec<String>),
    /// Places, one after another.
    Way,
    /// A text that has to be there, or an object with more.
    When,
    /// So many of the field's own unit are a second.
    Time(u32),
}

#[derive(Clone, Debug)]
pub struct Field {
    pub name: String,
    pub kind: Kind,
}

/// One place in a line that is written without the name of its field.
#[derive(Clone, Debug)]
pub struct Slot {
    /// One of these. `target` stands for a label or a place.
    pub names: Vec<String>,
    pub needed: bool,
}

pub struct Command {
    /// The tool it belongs to.
    pub tool: &'static str,
    pub name: &'static str,
    pub fields: Vec<Field>,
    pub slots: Vec<Slot>,
}

/// Other words for the same.
pub const ALIASES: &[(&str, &str)] = &[
    ("open", "open_app"),
    ("close", "close_app"),
    ("click", "tap"),
    ("tap_text", "tap"),
    ("type_text", "type"),
    ("wait_for_text", "wait_for"),
    ("go_back", "back"),
    ("go_home", "home"),
];

/// The shell's own.
pub const OWN: &[(&str, &str)] = &[("picture", "saves a picture of the screen: picture [file]"), ("help", "how to use a command: help tap"), ("exit", "leaves")];

/// It goes with an id that only a batch of an agent has.
const NOT_HERE: [&str; 1] = ["skip"];

/// Which fields are files on this PC. The background process has another folder, so they get their whole path here.
pub fn on_this_pc(command: &str, field: &str) -> bool {
    field == "save_to" || PC_FILES.contains(&(command, field))
}

const PC_FILES: &[(&str, &str)] = &[("pull", "to"), ("record_start", "to"), ("crash_pull", "to"), ("packets", "to"), ("push", "path"), ("install", "path")];

fn names(v: &Value) -> Vec<String> {
    v["enum"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect()
}

/// What a plain text can be, where the schema of the action doesn't say it.
fn choices(command: &str, field: &str) -> Vec<String> {
    match (command, field) {
        ("system_menu", "item") => help::system_items(),
        ("keyboard", "value") => names(&Value::Object(schema::of::<proto::KeyboardMode>())),
        (_, "match") if TABLE.entries.iter().any(|e| e.tool == "batch" && e.name == command) => names(&Value::Object(schema::of::<proto::TextMatch>())),
        _ => Vec::new(),
    }
}

fn kind(command: &str, field: &str, s: &Value) -> Kind {
    let few = names(s);
    match s["type"].as_str() {
        _ if !few.is_empty() => Kind::Choice(few),
        Some("integer" | "number") => match field {
            f if f == "ms" || f.ends_with("_ms") => Kind::Time(1000),
            "seconds" => Kind::Time(1),
            _ => Kind::Number,
        },
        Some("boolean") => Kind::Yes,
        Some("array") => match (s["items"]["type"].as_str(), s["minItems"].as_u64()) {
            (Some("number"), Some(n)) => Kind::Place(n as usize),
            (Some("array"), _) => Kind::Way,
            _ => Kind::List(Vec::new()),
        },
        Some("object") => Kind::When,
        _ if matches!(field, "keys" | "url") => Kind::Word,
        _ => match choices(command, field) {
            c if c.is_empty() => Kind::Text,
            c => Kind::Choice(c),
        },
    }
}

impl Command {
    /// `names`: with `target` for all that names a place.
    fn new(tool: &'static str, name: &'static str, needs: &[&str], takes: &[&str], all: &Object) -> Command {
        let both = needs.iter().chain(takes).copied();
        let mut fields: Vec<Field> = Vec::new();
        for f in both.flat_map(|f| if f == "target" { TARGET.to_vec() } else { vec![f] }) {
            if let Some(s) = all.get(f).filter(|_| fields.iter().all(|x| x.name != f)) {
                fields.push(Field { name: f.into(), kind: kind(name, f, s) });
            }
        }
        let has = |f: &str| f == "target" || fields.iter().any(|x| x.name == f);
        let mut slots: Vec<Slot> = Vec::new();
        // the order that agents are told comes first: it knows of `text|gone`
        let told = ORDER.everyday.iter().chain(&ORDER.brief).find(|e| e.0 == name && tool == "batch").map(|e| e.1.clone()).unwrap_or_default();
        let told = told.iter().map(|f| (f.trim_end_matches('?'), !f.ends_with('?')));
        for (f, needed) in told.chain(needs.iter().map(|f| (*f, true))).chain(takes.iter().map(|f| (*f, false))) {
            let of: Vec<String> = f
                .split('|')
                .filter(|n| has(n))
                // a label where any target will do
                .map(|n| if needs.contains(&"target") && TARGET[..4].contains(&n) { "target".into() } else { n.to_string() })
                .collect();
            let there = slots.iter().any(|s| s.names.iter().any(|n| of.contains(n)));
            // a yes is always written with its name
            if !of.is_empty() && !there && of[0] != "confirm" {
                slots.push(Slot { names: of, needed });
            }
        }
        Command { tool, name, fields, slots }
    }

    pub fn field(&self, name: &str) -> Option<&Field> {
        self.fields.iter().find(|f| f.name == name)
    }

    /// `tap <label or x y> [count]`, for people.
    pub fn usage(&self) -> String {
        let mut s = String::from(self.name);
        for slot in self.slots.iter().filter(|s| s.needed || !self.plain(s)).take(4) {
            let n: Vec<String> = slot.names.iter().map(|n| self.says(n)).collect();
            let n = n.join(" or ");
            s += &if slot.needed { format!(" <{n}>") } else { format!(" [{n}]") };
        }
        s
    }

    /// Switches and conditions, which only make a hint long.
    fn plain(&self, s: &Slot) -> bool {
        // `max` only goes with `until`
        s.names[0] == "max" || s.names[0] != "target" && self.field(&s.names[0]).is_none_or(|f| matches!(f.kind, Kind::Yes | Kind::When | Kind::Place(_) | Kind::Way) || TARGET[1..].contains(&&*f.name))
    }

    fn says(&self, field: &str) -> String {
        if field == "target" {
            return "label or x y".into();
        }
        match self.field(field).map(|f| &f.kind) {
            Some(Kind::Choice(c)) if c.len() <= 4 => c.join("|"),
            Some(Kind::Yes) => "on|off".into(),
            Some(Kind::Time(_)) => "time, such as 2s".into(),
            _ => field.replace('_', " "),
        }
    }
}

/// Everything that works in this version, the most used first.
pub static COMMANDS: LazyLock<Vec<Command>> = LazyLock::new(|| {
    let item = table::item_schema().get("properties").and_then(Value::as_object).cloned().unwrap_or_default();
    let mut v: Vec<Command> = Vec::new();
    let common: Vec<&str> = TABLE.common.clone();
    let with_phone = |c: &mut Command| c.fields.push(Field { name: "phone".into(), kind: Kind::Text });
    for e in TABLE.entries.iter().filter(|e| !NOT_HERE.contains(&e.name)) {
        let mut c = if e.tool == "batch" {
            let mut c = Command::new("batch", e.name, &e.needs, &e.takes, &item);
            c.fields.extend(common.iter().filter_map(|f| Some(Field { name: f.to_string(), kind: kind(e.name, f, item.get(*f)?) })));
            c
        } else {
            let mut c = Command::new(e.tool, e.name, &e.needs, &e.takes, &table::properties(e.tool));
            let with: Vec<String> = Verb::of(e.tool, e.name).map(|v| v.with().iter().map(|w| w.to_string()).collect()).unwrap_or_default();
            c.fields.iter_mut().filter(|f| f.name == "with").for_each(|f| f.kind = Kind::List(with.clone()));
            c
        };
        with_phone(&mut c);
        v.push(c);
    }
    for t in &tools::SET.tools {
        let (name, order): (&'static str, &[&str]) = match &*t.name {
            "screen" => ("screen", &["detail", "find"]),
            "phones" => ("phones", &[]),
            "setup" => ("setup", &["action"]),
            _ => continue,
        };
        let mut p = t.input_schema["properties"].as_object().cloned().unwrap_or_default();
        if name == "screen" {
            p.entry("save_to").or_insert(json!({ "type": "string" }));
        }
        let rest: Vec<&str> = order.iter().copied().chain(p.keys().map(|k| &**k)).filter(|k| p.contains_key(*k)).collect();
        let mut c = Command::new(name, name, &[], &rest, &p);
        c.slots.retain(|s| order.contains(&&*s.names[0]));
        v.push(c);
    }
    v
});

/// Of a name as people write it: `Open App`, `open-app`.
pub fn plain(s: &str) -> String {
    s.to_lowercase().replace(['-', ' '], "_")
}

/// Those with this name. `media` can be read and changed, and is there twice.
pub fn named(name: &str) -> Vec<&'static Command> {
    let n = plain(name);
    let n = ALIASES.iter().find(|a| a.0 == n).map_or(&*n, |a| a.1);
    COMMANDS.iter().filter(|c| c.name == n).collect()
}

pub fn is_word(name: &str) -> bool {
    !named(name).is_empty() || OWN.iter().any(|o| o.0 == plain(name)) || matches!(&*plain(name), "quit")
}

/// How many letters are wrong. Two that changed places are one mistake.
pub fn mistakes(a: &str, b: &str) -> usize {
    let sorted = |s: &str| {
        let mut v: Vec<char> = s.chars().collect();
        v.sort();
        v
    };
    if a != b && sorted(a) == sorted(b) { 1 } else { help::distance(a, b) }
}

/// The closest names to one that nobody has.
pub fn close_to(name: &str) -> Vec<String> {
    let n = plain(name);
    let mut v: Vec<(usize, String)> = Vec::new();
    for t in ["batch", DEVICE, MANAGE] {
        v.extend(help::closest(t, &n).into_iter().filter(|c| !NOT_HERE.contains(c)).map(|c| (mistakes(c, &n), c.to_string())));
    }
    let own = ALIASES.iter().map(|a| a.0).chain(OWN.iter().map(|o| o.0)).chain(["screen", "phones", "setup"]);
    v.extend(own.map(|o| (mistakes(o, &n), o.to_string())).filter(|(d, o)| *d <= 1 || *d * 2 < o.len()));
    v.sort();
    v.dedup_by(|a, b| a.1 == b.1);
    v.into_iter().map(|x| x.1).take(3).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Everything else comes from the tables. What is named here by hand has to follow when something there is renamed or goes.
    #[test]
    fn what_is_named_by_hand_is_in_the_tables() {
        for (word, of) in ALIASES {
            assert!(!named(of).is_empty(), "{word}: there is no {of}");
            assert!(COMMANDS.iter().all(|c| c.name != *word), "{word} is a command itself");
        }
        for (word, _) in OWN {
            assert!(named(word).is_empty(), "{word} is a command itself");
        }
        let has = |c: &str, f: &str| assert!(named(c).iter().any(|c| f.is_empty() || c.field(f).is_some()), "{c}.{f}");
        for (c, f) in PC_FILES {
            has(c, f);
        }
        // those that the shell treats in a way of their own
        for (c, f) in [
            ("open_app", "name"), ("close_app", "name"), ("open_url", "url"), ("wait", "ms"), ("press", ""), ("release", ""), ("zoom", ""), ("screenshot", ""), ("type", "text"), ("type", "sensitive"), ("type", "code_from"),
            ("code", "app"), ("go", "path"), ("choose", "item"), ("system_menu", "item"), ("keyboard", "value"), ("key", "keys"), ("scroll", "to"), ("wait_for", "notification"), ("screen", "detail"), ("screen", "find"), ("setup", "action"),
        ] {
            has(c, f);
        }
        // a place on this PC that nobody thought of here would be taken from another folder
        for c in COMMANDS.iter().filter(|c| c.tool == MANAGE && c.field("to").is_some()) {
            assert!(on_this_pc(c.name, "to") || c.name == "push", "{}", c.name);
        }
    }

    /// And the other way round: whatever the tables gain is a command here without a line of ours.
    #[test]
    fn nothing_of_the_tables_is_missing() {
        for e in TABLE.entries.iter().filter(|e| !NOT_HERE.contains(&e.name)) {
            let c = COMMANDS.iter().find(|c| c.tool == e.tool && c.name == e.name).unwrap_or_else(|| panic!("{}", e.name));
            for f in e.needs.iter().chain(&e.takes).filter(|f| **f != "target") {
                assert!(c.field(f).is_some(), "{}.{f}", e.name);
            }
        }
    }
}
