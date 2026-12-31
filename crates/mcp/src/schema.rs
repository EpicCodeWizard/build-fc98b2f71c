//! JSON schemas for tool arguments, made from the `proto` types.
//!
//! Clients differ in what they accept: some reject `$ref`, and the model API rejects `oneOf` at
//! the top of a tool's input. So everything is inlined.

use schemars::generate::SchemaSettings;
use schemars::JsonSchema;
use serde_json::{Map, Value, json};

pub type Object = Map<String, Value>;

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

/// The names of its fields, those of every variant of a tagged enum included.
pub fn fields(o: &Object) -> Vec<String> {
    let all = o.get("oneOf").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_object);
    let mut v: Vec<String> = all.chain([o]).filter_map(|o| o.get("properties")?.as_object()).flat_map(|p| p.keys().cloned()).collect();
    v.sort();
    v.dedup();
    v
}

/// Without a word of explanation: the names say it, and `help` says the rest.
pub fn bare(v: &mut Value) {
    match v {
        Value::Array(a) => a.iter_mut().for_each(bare),
        Value::Object(o) => {
            for k in ["description", "default", "title"] {
                // a field may itself be called that
                if o.get(k).is_some_and(|d| !d.is_object()) {
                    o.remove(k);
                }
            }
            o.values_mut().for_each(bare);
        }
        _ => {}
    }
}

/// A value that fits, to try a field with.
pub fn sample(s: &Value) -> Value {
    if let Some(v) = s["enum"].as_array().and_then(|e| e.first()) {
        return v.clone();
    }
    match s["type"].as_str() {
        Some("string") => json!("a"),
        Some("integer") => json!(1),
        Some("number") => json!(0.5),
        Some("boolean") => json!(true),
        Some("array") => Value::Array(vec![sample(&s["items"]); s["minItems"].as_u64().unwrap_or(1) as usize]),
        _ => json!({ "text": "a" }),
    }
}
