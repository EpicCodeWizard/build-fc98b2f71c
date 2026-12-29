//! JSON schemas for tool arguments and results, made from the `proto` types.
//!
//! Clients differ in what they accept: some reject `$ref`, and the model API rejects `oneOf` at
//! the top of a tool's input. So everything is inlined, and a tagged enum becomes one flat object:
//! its tag lists every variant with its fields, and each field appears once. That is also far
//! shorter for the model to read than one schema per variant.

use std::collections::BTreeMap;

use schemars::generate::SchemaSettings;
use schemars::JsonSchema;
use serde_json::{Map, Value, json};

pub type Object = Map<String, Value>;

/// How a flattened tag names the fields of [`proto::Target`] together.
const TARGET: &str = "target";
/// What every copy of `Target`'s schema starts with.
const TARGET_DOC: &str = "What an action points at.";

pub fn of<T: JsonSchema>() -> Object {
    let mut s = SchemaSettings::draft2020_12();
    s.inline_subschemas = true;
    s.meta_schema = None;
    let v = s.into_generator().into_root_schema_for::<T>().to_value();
    match v {
        Value::Object(mut o) => {
            for k in ["title", "$defs"] {
                o.remove(k);
            }
            let mut v = Value::Object(o);
            tidy(&mut v);
            match v {
                Value::Object(o) => o,
                _ => Object::new(),
            }
        }
        _ => Object::new(),
    }
}

/// Drops what only costs tokens: `format`, `default: null`, the `null` half of an optional field;
/// and turns enums of documented strings into one string enum with one description.
fn tidy(v: &mut Value) {
    match v {
        Value::Array(a) => a.iter_mut().for_each(tidy),
        Value::Object(o) => {
            for (k, v) in o.iter_mut() {
                // a property may itself be called `format`
                if k == "properties" {
                    if let Value::Object(p) = v {
                        p.values_mut().for_each(tidy);
                    }
                } else if k != "enum" && k != "const" && k != "default" {
                    tidy(v);
                }
            }
            if o.get("format").is_some_and(Value::is_string) {
                o.remove("format");
            }
            if o.get("minimum").is_some_and(|m| *m == json!(0)) {
                o.remove("minimum");
            }
            if let Some(Value::Array(e)) = o.get_mut("enum") {
                e.retain(|v| !v.is_null());
            }
            if o.get("default").is_some_and(|d| d.is_null() || *d == json!(false)) {
                o.remove("default");
            }
            if let Some(Value::Array(t)) = o.get_mut("type") {
                t.retain(|t| t != "null");
                if t.len() == 1 {
                    let one = t.remove(0);
                    o.insert("type".into(), one);
                }
            }
            if let Some(Value::Array(any)) = o.get_mut("anyOf") {
                any.retain(|s| s.get("type").is_none_or(|t| t != "null"));
                if any.len() == 1
                    && let Value::Object(inner) = any.remove(0)
                {
                    o.remove("anyOf");
                    for (k, v) in inner {
                        o.entry(k).or_insert(v);
                    }
                }
            }
            string_enum(o);
        }
        _ => {}
    }
}

fn string_enum(o: &mut Object) {
    let Some(Value::Array(vs)) = o.get("oneOf") else { return };
    let mut names = Vec::new();
    let mut docs = Vec::new();
    for v in vs {
        let doc = v.get("description").and_then(Value::as_str);
        let these: Vec<&str> = match (v.get("const"), v.get("enum")) {
            (Some(c), _) => c.as_str().into_iter().collect(),
            (_, Some(Value::Array(e))) => e.iter().filter_map(Value::as_str).collect(),
            _ => return,
        };
        if let (Some(d), [n]) = (doc, &these[..]) {
            docs.push(format!("`{n}`: {d}"));
        }
        names.extend(these.into_iter().map(str::to_string));
    }
    o.remove("oneOf");
    o.insert("type".into(), "string".into());
    o.insert("enum".into(), names.into());
    if !docs.is_empty() {
        let had = o.get("description").and_then(Value::as_str).map(|d| format!("{d} "));
        o.insert("description".into(), (had.unwrap_or_default() + &docs.join(" ")).into());
    }
}

fn props(o: &Object) -> impl Iterator<Item = (&String, &Value)> {
    o.get("properties").and_then(Value::as_object).into_iter().flatten()
}

fn required(o: &Object, k: &str) -> bool {
    o.get("required").and_then(Value::as_array).is_some_and(|r| r.iter().any(|x| x == k))
}

fn is_target(o: &Object) -> bool {
    o.get("description").and_then(Value::as_str).is_some_and(|d| d.starts_with(TARGET_DOC))
}

/// Shortens a `Target` inside another field: the outer object explains the same fields already.
fn short_target(v: &Value) -> Value {
    let nested = |o: &Object| ["at", "nth", "element"].iter().all(|f| props(o).any(|(k, _)| k == f));
    let Some(o) = v.as_object().filter(|o| nested(o)) else { return v.clone() };
    let p: Object = props(o).map(|(k, v)| (k.clone(), bare(v))).collect();
    let doc = o.get("description").and_then(Value::as_str).filter(|_| !is_target(o)).unwrap_or("A target.");
    json!({ "type": "object", "description": doc, "properties": p })
}

/// One variant of a tagged enum.
#[derive(Clone, Debug, PartialEq)]
pub struct Variant {
    pub name: String,
    pub fields: Vec<String>,
}

/// Flattens `{properties, oneOf: [variants tagged by `tag`]}` into one object. `target`: the
/// fields to call "target" in the summary when a variant has them all.
pub fn flatten(mut o: Object, tag: &str, target: &[String]) -> (Object, Vec<Variant>) {
    let Some(Value::Array(vs)) = o.remove("oneOf") else { return (o, Vec::new()) };
    let common: Vec<String> = props(&o).map(|(k, _)| k.clone()).collect();
    let mut merged: Map<String, Value> = Map::new();
    // who uses each field, by what they say about it
    let mut uses: BTreeMap<String, Vec<(String, Vec<String>)>> = BTreeMap::new();
    let (mut variants, mut lines) = (Vec::new(), Vec::new());
    for v in vs.iter().filter_map(Value::as_object) {
        let t = v.get("properties").and_then(|p| p.get(tag));
        let Some(name) = t.and_then(|t| t.get("const")).and_then(Value::as_str) else { continue };
        let has_target = !target.is_empty() && target.iter().all(|f| props(v).any(|(k, _)| k == f));
        let mut sig = Vec::new();
        if has_target {
            sig.push(TARGET.to_string());
        }
        let mut fields = common.clone();
        for (k, s) in props(v).filter(|(k, _)| *k != tag) {
            fields.push(k.clone());
            let in_target = has_target && target.contains(k);
            if !in_target {
                sig.push(if required(v, k) { k.clone() } else { format!("{k}?") });
            }
            let s = short_target(s);
            let doc = s.get("description").and_then(Value::as_str).unwrap_or_default().to_string();
            let who = if in_target { TARGET } else { name }.to_string();
            let docs = uses.entry(k.clone()).or_default();
            match docs.iter_mut().find(|d| d.0 == doc) {
                Some((_, w)) if w.contains(&who) => {}
                Some((_, w)) => w.push(who),
                None => docs.push((doc, vec![who])),
            }
            add(&mut merged, k, &s);
        }
        let doc = match is_target(v) {
            true => "",
            false => v.get("description").and_then(Value::as_str).unwrap_or_default(),
        };
        sig.sort_by_key(|s| s.ends_with('?'));
        let sig = if sig.is_empty() { String::new() } else { format!("({})", sig.join(", ")) };
        lines.push(if doc.is_empty() { format!("{name}{sig}") } else { format!("{name}{sig}: {doc}") });
        variants.push(Variant { name: name.into(), fields });
    }
    let mut properties = Map::new();
    let names: Vec<&str> = variants.iter().map(|v| v.name.as_str()).collect();
    properties.insert(tag.into(), json!({ "type": "string", "enum": names, "description": lines.join("\n") }));
    for (k, mut s) in merged {
        // the names say whose field it is; every target explains itself
        let docs = uses.remove(&k).unwrap_or_default();
        let lines: Vec<String> = docs
            .iter()
            .map(|(d, who)| match (d.is_empty(), docs.len() == 1 && (who[0] == TARGET || who.len() == variants.len())) {
                (_, true) => d.clone(),
                (true, _) => who.join(", "),
                _ => format!("{}: {d}", who.join(", ")),
            })
            .collect();
        if let Some(s) = s.as_object_mut().filter(|_| lines.iter().any(|l| !l.is_empty())) {
            s.insert("description".into(), lines.join("\n").into());
        }
        properties.insert(k, s);
    }
    if let Some(Value::Object(p)) = o.remove("properties") {
        for (k, v) in p {
            properties.insert(k, v);
        }
    }
    o.insert("type".into(), "object".into());
    o.insert("properties".into(), properties.into());
    o.insert("required".into(), json!([tag]));
    (o, variants)
}

fn bare(s: &Value) -> Value {
    let mut s = s.clone();
    if let Some(o) = s.as_object_mut() {
        o.remove("description");
        o.remove("default");
    }
    s
}

/// Adds a field seen in one more variant: the same schema once, different ones as `anyOf`.
/// Descriptions are written afterwards.
fn add(all: &mut Map<String, Value>, k: &str, s: &Value) {
    let Some(have) = all.get_mut(k) else {
        all.insert(k.into(), s.clone());
        return;
    };
    let (a, b) = (bare(have), bare(s));
    let out = match a.get("anyOf").and_then(Value::as_array) {
        _ if a == b => a,
        Some(any) if any.contains(&b) => a,
        Some(any) => {
            let any: Vec<Value> = any.iter().cloned().chain(Some(b)).collect();
            json!({ "anyOf": any })
        }
        None => json!({ "anyOf": [a, b] }),
    };
    *have = out;
}

/// Puts `extra` properties in front of an object schema.
pub fn with(o: Object, extra: Value) -> Object {
    let mut o = o;
    let mut p = extra.as_object().cloned().unwrap_or_default();
    if let Some(Value::Object(old)) = o.remove("properties") {
        for (k, v) in old {
            p.entry(k).or_insert(v);
        }
    }
    o.insert("type".into(), "object".into());
    o.insert("properties".into(), p.into());
    o
}
