//! From a line to the call an agent would make. `tap "New Note"` and `tap("New Note")` are the same thing: both become a row
//! of parts, and one function gives the parts to the fields.

use std::ops::Range;

use mcp::schema::Object;
use proto::item::TARGET;
use serde_json::{Value, json};

use crate::words::{self, Command, Kind, Slot};

/// One thing to do.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    /// As it was written.
    pub line: String,
    pub what: What,
}

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    Call { tool: &'static str, name: &'static str, args: Object },
    Help(String),
    Exit,
}

/// A line that isn't understood. Nothing of it was done.
#[derive(Clone, Debug, PartialEq)]
pub struct Wrong {
    /// The part it is about, in bytes of the whole text.
    pub at: Range<usize>,
    pub why: String,
}

type Made<T> = Result<T, Wrong>;

fn wrong<T>(at: Range<usize>, why: impl Into<String>) -> Made<T> {
    Err(Wrong { at, why: why.into() })
}

/// The quotation mark that closes this one. Word processors and phones write them in pairs.
fn closing(open: char) -> Option<char> {
    Some(match open {
        '"' | '\'' => open,
        '\u{201c}' => '\u{201d}',
        '\u{201e}' => '\u{201c}',
        '\u{2018}' => '\u{2019}',
        '\u{201a}' => '\u{2018}',
        '\u{ab}' => '\u{bb}',
        _ => return None,
    })
}

/// Where the text in quotes ends that begins at `from`, just before its closing mark. The apostrophe of "don't" closes nothing.
fn quote_end(s: &str, from: usize, code: bool) -> Option<usize> {
    let open = s[from..].chars().next()?;
    let close = closing(open)?;
    let mut it = s[from + open.len_utf8()..].char_indices().peekable();
    let base = from + open.len_utf8();
    while let Some((i, c)) = it.next() {
        if code && c == '\\' {
            it.next();
        } else if c == close || matches!(open, '\u{201c}' | '\u{201e}') && matches!(c, '"' | '\u{201d}') {
            let next = it.peek().map(|n| n.1);
            if code || !matches!(c, '\'' | '\u{2019}') || next.is_none_or(|n| !n.is_alphanumeric()) {
                return Some(base + i);
            }
        } else if c == '\n' && !code {
            return None;
        }
    }
    None
}

fn is_name(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

/// `name(` at the beginning: the length of the name.
fn call_name(s: &str) -> Option<usize> {
    let n = s.find(|c: char| !is_name(c))?;
    (n > 0 && s[n..].starts_with('(')).then_some(n)
}

/// The single commands of a text: by line, or with `;` in between.
pub fn split(s: &str) -> Vec<Range<usize>> {
    let mut v = Vec::new();
    let mut start = 0;
    while start < s.len() {
        let lead = s[start..].len() - s[start..].trim_start().len();
        let from = start + lead;
        let code = call_name(&s[from..]).is_some();
        let (mut i, mut deep, mut before) = (from, 0i32, ' ');
        let comment = s[from..].starts_with('#');
        while let Some(c) = s[i..].chars().next() {
            let opens = !comment && closing(c).is_some() && !before.is_alphanumeric();
            if let Some(e) = opens.then(|| quote_end(s, i, code)).flatten() {
                before = c;
                i = e + s[e..].chars().next().map_or(0, char::len_utf8);
                continue;
            }
            if code {
                deep += matches!(c, '(' | '[' | '{') as i32 - matches!(c, ')' | ']' | '}') as i32;
            }
            if deep <= 0 && (c == '\n' || c == ';' && !comment) {
                break;
            }
            before = c;
            i += c.len_utf8();
        }
        let end = from + s[from..i].trim_end().len();
        if end > from && !comment {
            v.push(from..end);
        }
        start = i + 1;
    }
    v
}

/// A part of a line.
#[derive(Clone, Debug)]
struct Part {
    at: Range<usize>,
    /// The name before `=`, and where it ends.
    key: Option<String>,
    text: String,
    quoted: bool,
    /// Lists, objects and nothing, which only the form of a function has.
    value: Option<Value>,
}

impl Part {
    /// As it was written, for the message.
    fn shown(&self) -> String {
        self.text.chars().take(40).collect()
    }
}

/// `into="First name"`, `count=2`, `word`.
fn part(s: &str, at: Range<usize>) -> Made<Part> {
    let from = at.start;
    let rest = &s[at.clone()];
    let key = rest.find(|c: char| !is_name(c)).filter(|n| *n > 0 && rest[*n..].starts_with('=') && rest.starts_with(|c: char| c.is_alphabetic()));
    let v = from + key.map_or(0, |n| n + 1);
    let key = key.map(|n| rest[..n].to_string());
    let first = s[v..at.end].chars().next();
    let close = first.filter(|c| closing(*c).is_some()).map(|c| (c, quote_end(&s[..at.end], v, false)));
    Ok(match close {
        Some((c, Some(e))) => Part { at: from..e + s[e..].chars().next().map_or(0, char::len_utf8), key, text: s[v + c.len_utf8()..e].into(), quoted: true, value: None },
        Some((c, None)) if c != '\'' && c != '\u{2018}' => return wrong(v..at.end, format!("The {c} is never closed")),
        _ => {
            // `region=[1, 2, 3, 4]` is one part, spaces or not
            let list = s[v..at.end].starts_with('[').then(|| s[v..at.end].find(']')).flatten().map(|n| v + n + 1);
            let end = list.unwrap_or_else(|| s[from..at.end].find(char::is_whitespace).map_or(at.end, |n| from + n));
            Part { at: from..end, key, text: s[v.min(end)..end].into(), quoted: false, value: None }
        }
    })
}

fn parts(s: &str, at: Range<usize>) -> Made<Vec<Part>> {
    let mut v = Vec::new();
    let mut i = at.start;
    loop {
        i += s[i..at.end].len() - s[i..at.end].trim_start().len();
        if i >= at.end {
            return Ok(v);
        }
        let p = part(s, i..at.end)?;
        i = p.at.end;
        v.push(p);
    }
}

/// Everything in this text, or the first thing that isn't understood. Nothing is done before all of it is.
pub fn read(s: &str) -> Made<Vec<Step>> {
    split(s).into_iter().map(|r| one(s, r)).collect()
}

/// What stands before the first `exit`, and whether there is one. Nothing behind it is meant to run.
pub fn up_to_exit(v: &[Step]) -> (&[Step], bool) {
    let n = v.iter().position(|s| s.what == What::Exit);
    (&v[..n.unwrap_or(v.len())], n.is_some())
}

fn one(s: &str, at: Range<usize>) -> Made<Step> {
    let line = s[at.clone()].to_string();
    let what = match call_name(&line) {
        Some(n) => function(s, at.start..at.start + n, at)?,
        None => plain_words(s, at)?,
    };
    Ok(Step { line, what })
}

/// How many words are the name, and the name: `wait for` is `wait_for`, and `open App Store` opens "App Store".
fn name_of(w: &[&str]) -> Option<(usize, String)> {
    let joined = |n: usize| (w.len() >= n).then(|| words::plain(&w[..n].join("_")));
    let first = joined(1)?;
    let short = words::ALIASES.iter().find(|a| a.0 == first).map(|a| a.1);
    for n in [3, 2] {
        let Some(j) = joined(n) else { continue };
        let Some(c) = words::named(&j).into_iter().next() else { continue };
        // "scroll to end" is no search for the word "end"
        let to_the_end = j == "scroll_to" && w.len() == 3 && ["end", "top"].contains(&&*w[2].to_lowercase());
        // "open app Notes", but App Store is a name
        let an_app = first == "open" && w[1] == "app" && w.len() == 3 && !w[2].eq_ignore_ascii_case("store");
        if (Some(c.name) != short || an_app) && !to_the_end {
            return Some((n, j));
        }
    }
    words::is_word(&first).then_some((1, first))
}

fn unknown(at: Range<usize>, name: &str) -> Wrong {
    let shown: String = name.chars().take(40).collect();
    if ["print", "for", "if", "def", "import", "while", "from"].contains(&name) {
        return Wrong { at, why: format!("`{shown}` is Python, and only single commands work here. `screen` shows the texts on the iPhone") };
    }
    let near = words::close_to(name);
    let why = if near.is_empty() { format!("there is no command `{shown}`. `help` lists them") } else { format!("there is no command `{shown}`. Did you mean {}?", near.join(", ")) };
    Wrong { at, why }
}

/// What comes behind a command that is named: `picture` is a look that ends in a file.
fn own(name: &str, rest: &str) -> Option<What> {
    Some(match name {
        "help" => What::Help(rest.trim().trim_matches(['"', '\'']).into()),
        "exit" | "quit" => What::Exit,
        _ => return None,
    })
}

fn plain_words(s: &str, at: Range<usize>) -> Made<What> {
    let text = &s[at.clone()];
    let bare: Vec<&str> = text.split_whitespace().take(3).collect();
    let Some((n, name)) = name_of(&bare) else {
        let w = bare[0];
        return Err(unknown(at.start..at.start + w.len(), w));
    };
    let end = bare[..n].iter().fold(at.start, |i, w| i + s[i..at.end].find(w).unwrap_or(0) + w.len());
    if let Some(o) = own(&name, &s[end..at.end]) {
        return Ok(o);
    }
    let p = parts(s, end..at.end)?;
    let first = p.first().map(|p| p.text.to_lowercase()).unwrap_or_default();
    build(s, at.start..end, &name, web(&name, &first), p, true)
}

/// `open https://example.com` opens the page.
fn web(name: &str, first: &str) -> bool {
    name == "open" && (first.starts_with("http://") || first.starts_with("https://"))
}

fn build(s: &str, at: Range<usize>, name: &str, web: bool, parts: Vec<Part>, joins: bool) -> Made<What> {
    let picture = name == "picture";
    let name = if web { "open_url" } else if picture { "screen" } else { name };
    let all = words::named(name);
    let mut last = None;
    for c in &all {
        match give(s, at.clone(), c, parts.clone(), joins, picture) {
            Ok(mut args) => {
                if picture {
                    args.insert("detail".into(), "image".into());
                    args.entry("save_to").or_insert("".into());
                }
                return Ok(What::Call { tool: c.tool, name: c.name, args });
            }
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| unknown(at, name)))
}

fn number(t: &str) -> Option<Value> {
    let t = t.trim().trim_end_matches('%');
    if let Ok(n) = t.parse::<i64>() {
        return Some(json!(n));
    }
    t.parse::<f64>().ok().filter(|f| f.is_finite()).map(|f| json!(f))
}

fn numbers(t: &str) -> Option<Vec<Value>> {
    let t = t.trim().trim_start_matches(['[', '(']).trim_end_matches([']', ')']);
    t.split(|c: char| c == ',' || c.is_whitespace()).filter(|p| !p.is_empty()).map(number).collect()
}

fn time(t: &str, unit: u32) -> Option<Value> {
    let t = t.trim().to_lowercase();
    let n = t.find(|c: char| c.is_alphabetic()).unwrap_or(t.len());
    let f: f64 = t[..n].trim().parse().ok().filter(|f: &f64| *f >= 0.0 && *f < 1e7)?;
    let seconds = match &t[n..] {
        "" => return Some(json!(f.round() as u64)),
        "ms" => f / 1000.0,
        "s" | "sec" | "second" | "seconds" => f,
        "m" | "min" | "minute" | "minutes" => f * 60.0,
        _ => return None,
    };
    Some(json!((seconds * unit as f64).round() as u64))
}

/// Yes and no as people write them.
fn yes(t: &str) -> Option<bool> {
    match &*t.trim().to_lowercase() {
        "on" | "yes" | "true" | "1" | "y" => Some(true),
        "off" | "no" | "false" | "0" | "n" => Some(false),
        _ => None,
    }
}

/// None: it doesn't fit.
fn convert(kind: &Kind, p: &Part) -> Option<Value> {
    if let Some(v) = &p.value {
        let fits = match kind {
            Kind::Place(_) | Kind::List(_) | Kind::Way => v.is_array(),
            Kind::When => v.is_object(),
            _ => false,
        };
        return fits.then(|| v.clone());
    }
    let t = &p.text;
    match kind {
        Kind::Text | Kind::Word | Kind::When => Some(json!(t)),
        Kind::Number => number(t),
        Kind::Yes => yes(t).map(Value::from),
        Kind::Choice(c) => c.iter().find(|c| words::plain(c) == words::plain(t)).map(|c| json!(c)),
        Kind::Place(n) => numbers(t).filter(|v| v.len() == *n).map(Value::from),
        Kind::List(few) => {
            let v: Vec<String> = t.trim_start_matches('[').trim_end_matches(']').split(',').map(|x| x.trim().trim_matches(['"', '\'']).to_string()).filter(|x| !x.is_empty()).collect();
            (few.is_empty() || v.iter().all(|x| few.contains(x))).then(|| json!(v))
        }
        Kind::Way => serde_json::from_str::<Value>(t).ok().filter(Value::is_array),
        Kind::Time(unit) => time(t, *unit),
    }
}

fn expects(kind: &Kind) -> String {
    match kind {
        Kind::Choice(c) => c.join(", "),
        Kind::List(c) if !c.is_empty() => c.join(", "),
        Kind::Yes => "on or off".into(),
        Kind::Number => "a number".into(),
        Kind::Time(_) => "a time such as 2s or 500ms".into(),
        Kind::Place(2) => "a place such as 100,200".into(),
        Kind::Place(n) => format!("{n} numbers such as 0,100,300,200"),
        _ => "another kind of value".into(),
    }
}

fn free(c: &Command, name: &str) -> bool {
    name == "target" || c.field(name).is_some_and(|f| matches!(f.kind, Kind::Text | Kind::Word | Kind::List(_) | Kind::When))
}

struct Giving<'a> {
    s: &'a str,
    c: &'a Command,
    args: Object,
    /// Bare words next to each other are one text.
    joins: bool,
}

impl Giving<'_> {
    fn put(&mut self, field: &str, p: &Part) -> Made<()> {
        if matches!(&p.value, Some(Value::Null)) {
            return Ok(());
        }
        let Some(f) = self.c.field(field) else { return wrong(p.at.clone(), format!("`{}` has no `{field}`", self.c.name)) };
        match convert(&f.kind, p) {
            Some(v) => {
                self.args.insert(field.into(), v);
                Ok(())
            }
            None => wrong(p.at.clone(), format!("`{}` doesn't fit: `{field}` is {}", p.shown(), expects(&f.kind))),
        }
    }

    /// Several bare parts as they were written, with the spaces between them.
    fn joined(&self, v: &[Part]) -> Part {
        if v.len() == 1 {
            return v[0].clone();
        }
        let at = v[0].at.start..v[v.len() - 1].at.end;
        Part { text: self.s[at.clone()].into(), at, key: None, quoted: false, value: None }
    }

    /// A slot that takes any text.
    fn text(&mut self, slot: &Slot, v: &[Part]) -> Made<()> {
        let name = &*slot.names[0];
        let p = self.joined(v);
        if name == "target" || slot.names.iter().any(|n| n == "to_at") {
            let (label, place) = if name == "target" { ("text", "at") } else { ("to_text", "to_at") };
            if let Some(Value::Object(o)) = &p.value {
                self.args.extend(o.clone());
                return Ok(());
            }
            let two = if p.quoted { None } else { p.value.as_ref().map(|v| v.to_string()).or(Some(p.text.clone())).and_then(|t| numbers(&t)).filter(|n| n.len() == 2) };
            return match two {
                Some(n) => {
                    self.args.insert(place.into(), n.into());
                    Ok(())
                }
                None => self.put(label, &p),
            };
        }
        if let Some(Kind::List(few)) = self.c.field(name).map(|f| f.kind.clone())
            && few.is_empty()
            && p.value.is_none()
        {
            // General > About, or each in its own quotes
            let list: Vec<String> = match v.iter().any(|p| p.quoted) || !self.joins {
                true => v.iter().filter(|p| p.quoted || p.text != ">").map(|p| p.text.clone()).collect(),
                false => p.text.split('>').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect(),
            };
            self.args.insert(name.into(), json!(list));
            return Ok(());
        }
        self.put(name, &p)
    }

    /// Whether the call has something for this slot already.
    fn filled(&self, s: &Slot) -> bool {
        let given = |n: &str| self.args.contains_key(n);
        s.names.iter().any(|n| if n == "target" { TARGET[..4].iter().any(|t| given(t)) } else { given(n) })
    }
}

/// Gives the parts of a line to the fields of a command.
fn give(s: &str, at: Range<usize>, c: &Command, parts: Vec<Part>, joins: bool, picture: bool) -> Made<Object> {
    let mut g = Giving { s, c, args: Object::new(), joins };
    let mut rest: Vec<Part> = Vec::new();
    let mut gap = false;
    for mut p in parts {
        let key = p.key.clone().map(|k| k.to_lowercase());
        match key {
            // `tap(target="Edit")`
            Some(k) if k == "target" && c.slots.iter().any(|s| s.names[0] == "target") => {
                p.key = None;
                g.text(&Slot { names: vec!["target".into()], needed: true }, &[p])?;
                gap = true;
            }
            Some(k) if c.field(&k).is_some() => {
                g.put(&k, &p)?;
                gap = true;
            }
            Some(k) => {
                let near = c.fields.iter().map(|f| (words::mistakes(&f.name, &k), &f.name)).filter(|(d, n)| *d <= 2 && *d * 3 < n.len() + 1).min();
                if !joins || near.is_some() || p.quoted {
                    let more = near.map(|n| format!(". Did you mean `{}`?", n.1)).unwrap_or_else(|| format!(". It takes: {}", takes(c)));
                    let text = if joins { " If it belongs to the text, put all of the text in quotes" } else { "" };
                    return wrong(p.at, format!("`{}` has no `{k}`{more}{text}", c.name));
                }
                // an ordinary word with a = in it
                p.text = s[p.at.clone()].into();
                p.key = None;
                rest.push(p);
            }
            None => {
                if gap && !rest.is_empty() && !p.quoted && rest.last().is_some_and(|l| !l.quoted) && joins {
                    return wrong(p.at.clone(), format!("`{}` stands behind a field. Write the text first, or put it in quotes", p.shown()));
                }
                gap = false;
                rest.push(p);
            }
        }
    }
    if picture {
        if !rest.is_empty() {
            let p = g.joined(&rest);
            g.put("save_to", &p)?;
        }
        return Ok(g.args);
    }
    positional(&mut g, rest)?;
    if g.args.is_empty() && c.slots.iter().any(|s| s.needed) {
        return wrong(at, format!("`{}` needs more: {}", c.name, c.usage()));
    }
    if c.name == "wait" && g.args.get("ms").and_then(Value::as_u64).is_some_and(|n| n > 0 && n < 50) {
        let n = &g.args["ms"];
        return wrong(at, format!("that is {n} thousandths of a second. Write `wait {n}s` for seconds, or `wait {n}ms`"));
    }
    Ok(g.args)
}

fn takes(c: &Command) -> String {
    c.fields.iter().map(|f| &*f.name).collect::<Vec<_>>().join(", ")
}

fn positional(g: &mut Giving, mut v: Vec<Part>) -> Made<()> {
    let c = g.c;
    // scroll to end
    if let [name, value, ..] = &v[..]
        && g.joins
        && !name.quoted
        && let Some(f) = c.field(&name.text).filter(|f| matches!(f.kind, Kind::Choice(_)))
        && let Some(x) = convert(&f.kind, value)
    {
        g.args.insert(f.name.clone(), x);
        v.drain(..2);
    }
    let slots: Vec<&Slot> = c.slots.iter().filter(|s| !g.filled(s)).collect();
    // drag A to B, pull /DCIM/1.jpg to C:\1.jpg
    let to = |p: &Part| g.joins && !p.quoted && p.text.eq_ignore_ascii_case("to");
    if let (Some(first), Some(second)) = (slots.first(), slots.get(1).filter(|s| s.needed && s.names[0].starts_with("to")))
        && v.iter().filter(|p| to(p)).count() == 1
        && let Some(i) = v.iter().position(to).filter(|i| *i > 0 && i + 1 < v.len())
    {
        let both = [(*first, &v[..i]), (*second, &v[i + 1..])];
        for (slot, part) in both {
            if part.len() > 1 && part.iter().any(|p| p.quoted) {
                return wrong(part[0].at.clone(), "I can't tell what belongs together here. Put each text in quotes");
            }
            g.text(slot, part)?;
        }
        return Ok(());
    }
    let mut had_text = false;
    for (n, slot) in slots.iter().enumerate() {
        let Some(p) = v.first() else { return Ok(()) };
        // of several names only a text goes without its own
        let name = &*slot.names[0];
        if !free(c, name) {
            let Some(f) = c.field(name) else { continue };
            // a place written as 100 200
            if let Kind::Place(k) = f.kind {
                let t: Vec<&str> = v.iter().take_while(|p| !p.quoted && p.value.is_none()).take(k).map(|p| &*p.text).collect();
                let many = t.len();
                if many > 1 && numbers(&t.join(" ")).is_some_and(|x| x.len() == k) {
                    g.args.insert(name.into(), numbers(&t.join(" ")).unwrap_or_default().into());
                    v.drain(..many);
                    continue;
                }
            }
            // system_menu volume up
            let more = (2..=3).rev().filter(|k| g.joins && matches!(f.kind, Kind::Choice(_)) && v.len() >= *k && v[..*k].iter().all(|p| !p.quoted));
            let words = more.map(|k| (k, convert(&f.kind, &g.joined(&v[..k])))).find(|x| x.1.is_some());
            if let Some((k, Some(x))) = words {
                g.args.insert(name.into(), x);
                v.drain(..k);
                continue;
            }
            match convert(&f.kind, p) {
                Some(x) => {
                    g.args.insert(name.into(), x);
                    v.remove(0);
                }
                None if slot.needed => return wrong(p.at.clone(), format!("`{}` doesn't fit: `{name}` is {}", p.shown(), expects(&f.kind))),
                None => {}
            }
            continue;
        }
        if had_text && !slot.needed {
            continue;
        }
        had_text = true;
        let after: Vec<&&Slot> = slots[n + 1..].iter().filter(|s| s.needed).collect();
        let bare = v.iter().take_while(|p| !p.quoted && p.value.is_none()).count();
        let pair = v.len() > 1 && slot.names.iter().any(|x| x == "target" || x == "to_text") && v[..2].iter().all(|p| !p.quoted && p.value.is_none() && number(&p.text).is_some());
        let one_word = matches!(c.field(name).map(|f| &f.kind), Some(Kind::Word));
        let list = matches!(c.field(name).map(|f| &f.kind), Some(Kind::List(_)));
        let take = if pair && v.len() - 2 >= after.len() {
            2
        } else if list && (p.quoted || !g.joins) && p.value.is_none() {
            v.len()
        } else if bare == 0 || one_word || !g.joins {
            1
        } else if after.is_empty() {
            bare
        } else if after.iter().any(|s| free(c, &s.names[0])) {
            if bare == v.len() && bare != 1 + after.len() {
                let at = v[0].at.start..v[v.len() - 1].at.end;
                return wrong(at, format!("I can't tell where one text ends and the next begins. Put each in quotes: {}", c.usage()));
            }
            1
        } else {
            // the last ones are for what still has to come
            bare.min(v.len().saturating_sub(after.len())).max(1)
        };
        let part: Vec<Part> = v.drain(..take).collect();
        if pair && take == 2 {
            let mut p = part[0].clone();
            p.text = format!("{},{}", part[0].text, part[1].text);
            g.text(slot, &[p])?;
        } else {
            g.text(slot, &part)?;
        }
    }
    // open "Notes" fresh
    while let Some(p) = v.first() {
        match c.field(&words::plain(&p.text)).filter(|f| !p.quoted && f.kind == Kind::Yes && f.name != "confirm") {
            Some(f) => {
                g.args.insert(f.name.clone(), true.into());
                v.remove(0);
            }
            None => return wrong(p.at.clone(), format!("I don't know what `{}` belongs to. Put a text of several words in quotes, or write the field: {}. It takes: {}", p.shown(), c.usage(), takes(c))),
        }
    }
    Ok(())
}

// the form of a function

struct Code<'a> {
    s: &'a str,
    i: usize,
    end: usize,
}

impl Code<'_> {
    fn space(&mut self) {
        let r = &self.s[self.i..self.end];
        self.i += r.len() - r.trim_start().len();
    }

    fn peek(&self) -> Option<char> {
        self.s[self.i..self.end].chars().next()
    }

    fn eat(&mut self, c: char) -> bool {
        self.space();
        let yes = self.peek() == Some(c);
        if yes {
            self.i += c.len_utf8();
        }
        yes
    }

    /// A text without its quotes. Only what would end it is escaped, so that C:\new stays what it is.
    fn quoted(&mut self) -> Made<String> {
        let from = self.i;
        let open = self.peek().map_or(1, char::len_utf8);
        let Some(e) = quote_end(&self.s[..self.end], from, true) else {
            return wrong(from..self.end, "this text is never closed. A \\ before the closing quotation mark has to be written twice");
        };
        let mut t = String::new();
        let mut it = self.s[from + open..e].chars().peekable();
        while let Some(c) = it.next() {
            match it.peek() {
                Some(n @ ('"' | '\'' | '\\')) if c == '\\' => {
                    t.push(*n);
                    it.next();
                }
                _ => t.push(c),
            }
        }
        self.i = e + self.s[e..].chars().next().map_or(0, char::len_utf8);
        Ok(t)
    }

    fn value(&mut self) -> Made<Part> {
        self.space();
        let from = self.i;
        let make = |at, text: String, quoted, value| Part { at, key: None, text, quoted, value };
        match self.peek() {
            Some(c) if closing(c).is_some() => {
                let t = self.quoted()?;
                Ok(make(from..self.i, t, true, None))
            }
            Some('[' | '(') => {
                let close = if self.peek() == Some('[') { ']' } else { ')' };
                self.i += 1;
                let mut v = Vec::new();
                while !self.eat(close) {
                    v.push(json_of(self.value()?));
                    if !self.eat(',') && self.peek() != Some(close) {
                        return wrong(from..self.end, format!("this list needs a , or a {close}"));
                    }
                }
                Ok(make(from..self.i, self.s[from..self.i].into(), false, Some(v.into())))
            }
            Some('{') => {
                self.i += 1;
                let mut o = Object::new();
                while !self.eat('}') {
                    let k = self.value()?;
                    if !self.eat(':') {
                        return wrong(k.at, "a : is missing behind this name");
                    }
                    o.insert(k.text, json_of(self.value()?));
                    if !self.eat(',') && self.peek() != Some('}') {
                        return wrong(from..self.end, "these braces need a , or a }");
                    }
                }
                Ok(make(from..self.i, self.s[from..self.i].into(), false, Some(o.into())))
            }
            _ => {
                let r = &self.s[from..self.end];
                let n = r.find([',', ')', ']', '}', '=', ':']).unwrap_or(r.len());
                let t = r[..n].trim_end();
                if t.is_empty() {
                    return wrong(from..(from + 1).min(self.end).max(from), "something is missing here");
                }
                self.i = from + n;
                let none = matches!(t, "None" | "null").then_some(Value::Null);
                Ok(make(from..from + t.len(), t.into(), false, none))
            }
        }
    }
}

fn json_of(p: Part) -> Value {
    match (p.value, p.quoted) {
        (Some(v), _) => v,
        (None, true) => json!(p.text),
        (None, false) => match &*p.text {
            "True" | "true" => json!(true),
            "False" | "false" => json!(false),
            t => number(t).unwrap_or_else(|| json!(t)),
        },
    }
}

fn function(s: &str, name: Range<usize>, at: Range<usize>) -> Made<What> {
    let n = words::plain(&s[name.clone()]);
    if !words::is_word(&n) {
        return Err(unknown(name.clone(), &s[name]));
    }
    let mut c = Code { s, i: name.end + 1, end: at.end };
    let mut v: Vec<Part> = Vec::new();
    while !c.eat(')') {
        if c.i >= c.end {
            return wrong(name.end..at.end, "a ) is missing at the end");
        }
        let mut p = c.value()?;
        if !p.quoted && p.value.is_none() && c.eat('=') {
            let (key, from) = (p.text, p.at.start);
            p = c.value()?;
            (p.key, p.at.start) = (Some(key), from);
        } else if v.iter().any(|p| p.key.is_some()) {
            return wrong(p.at, "what has no name comes before what has one");
        }
        v.push(p);
        c.space();
        if !c.eat(',') && c.i < c.end && c.peek() != Some(')') {
            return wrong(c.i..at.end, "a , or a ) is missing here");
        }
    }
    c.space();
    if c.i < at.end {
        return wrong(c.i..at.end, "there is something behind the )");
    }
    if let Some(o) = own(&n, v.first().map_or("", |p| &p.text)) {
        return Ok(o);
    }
    let first = v.first().map(|p| p.text.to_lowercase()).unwrap_or_default();
    build(s, name, &n, web(&n, &first), v, false)
}
