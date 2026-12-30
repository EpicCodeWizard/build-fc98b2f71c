//! What could come next in a line, and the grey hint behind it.

use std::ops::Range;
use std::path::Path;

use proto::item::TARGET;

use crate::grammar::split;
use crate::words::{self, Command, Kind, Slot, on_this_pc};

/// What is known of the phone right now. It fills up in the background, and an empty list only means no proposals.
#[derive(Clone, Debug, Default)]
pub struct Known {
    pub apps: Vec<String>,
    /// The texts on the screen, from top to bottom.
    pub labels: Vec<String>,
    pub phones: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Proposal {
    /// Takes the place of this part of the line.
    pub at: Range<usize>,
    pub text: String,
    /// For the list, without quotes.
    pub shown: String,
    /// In a word or two: what it is.
    pub about: String,
}

/// What a value can be taken from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Apps,
    Labels,
    Phones,
    Files,
}

pub fn source(c: &Command, field: &str) -> Option<Source> {
    Some(match field {
        "phone" => Source::Phones,
        f if on_this_pc(c.name, f) => Source::Files,
        "app" | "code_from" | "notification" => Source::Apps,
        "name" if matches!(c.name, "open_app" | "close_app") => Source::Apps,
        "text" if c.name == "type" => return None,
        "target" | "text" | "into" | "to_text" | "near" | "if" | "expect" | "until" | "gone" | "any" | "stop_on" | "find" => Source::Labels,
        "item" if c.tool == "batch" => Source::Labels,
        "path" if c.name == "go" => Source::Labels,
        _ => return None,
    })
}

/// How well it fits what is typed so far. None: not at all.
fn fits(have: &str, typed: &str) -> Option<usize> {
    let (h, t) = (have.to_lowercase(), typed.to_lowercase());
    if h.starts_with(&t) {
        Some(0)
    } else if h.split(|c: char| !c.is_alphanumeric()).any(|w| !w.is_empty() && w.starts_with(&t)) {
        Some(1)
    } else {
        (t.chars().count() > 1 && h.contains(&t)).then_some(2)
    }
}

/// In quotes if it has to be.
pub fn quoted(s: &str, always: bool) -> String {
    let odd = always || s.is_empty() || s.chars().any(|c| c.is_whitespace() || ";\"'=[]#".contains(c)) || s.bytes().all(|b| b.is_ascii_digit() || b == b',');
    match (odd, s.contains('"')) {
        (false, _) => s.into(),
        (true, false) => format!("\"{s}\""),
        (true, true) => format!("'{s}'"),
    }
}

fn files(typed: &str) -> Vec<String> {
    let cut = typed.rfind(['\\', '/']).map_or(0, |n| n + 1);
    let (dir, name) = typed.split_at(cut);
    let from = if dir.is_empty() { Path::new(".") } else { Path::new(dir) };
    let Ok(all) = std::fs::read_dir(from) else { return Vec::new() };
    let mut v: Vec<String> = all
        .take(2000)
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().into_string().ok()?;
            let end = if e.file_type().is_ok_and(|t| t.is_dir()) { "\\" } else { "" };
            n.to_lowercase().starts_with(&name.to_lowercase()).then(|| format!("{dir}{n}{end}"))
        })
        .collect();
    v.sort_by_key(|n| n.to_lowercase());
    v
}

/// Where in a line the cursor is.
struct Place<'a> {
    command: &'a Command,
    /// The field, or `target`.
    field: String,
    /// What is typed of its value.
    typed: String,
    at: Range<usize>,
    /// Names of fields fit here, too.
    names: bool,
    code: bool,
    /// The fields that have their value already.
    done: Vec<String>,
}

const MOST: usize = 8;

/// What fits at the end of `line`, the best first.
pub fn proposals(line: &str, known: &Known) -> Vec<Proposal> {
    let Some(from) = begin(line) else { return Vec::new() };
    let one = &line[from..];
    let name_end = one.find(|c: char| !c.is_alphanumeric() && c != '_' && c != '-').unwrap_or(one.len());
    if name_end == one.len() {
        return names(one, from);
    }
    // the name of what `help` is about
    if let Some(rest) = one.strip_prefix("help ") {
        return names(rest, from + 5);
    }
    let Some(p) = place(line, from) else { return Vec::new() };
    values(&p, known)
}

/// The start of the command that the cursor is in.
fn begin(line: &str) -> Option<usize> {
    let last = split(line).pop();
    let open = |r: &Range<usize>| line[r.end..].chars().all(|c| c == ' ');
    match last {
        Some(r) if open(&r) => Some(r.start),
        _ if line.trim_start().starts_with('#') => None,
        _ => Some(line.len()),
    }
}

fn names(typed: &str, from: usize) -> Vec<Proposal> {
    if typed.contains(' ') {
        return Vec::new();
    }
    let t = words::plain(typed);
    let own = words::OWN.iter().map(|o| (o.0.to_string(), o.1.to_string()));
    let aliases = words::ALIASES.iter().take(2).map(|a| (a.0.to_string(), format!("the same as {}", a.1)));
    let all = aliases.chain(words::COMMANDS.iter().map(|c| (c.name.to_string(), c.usage()))).chain(own);
    let mut v: Vec<_> = all.filter_map(|(n, u)| Some((fits(&n.replace('_', " "), &t.replace('_', " "))?, n, u))).collect();
    v.sort_by_key(|x| x.0);
    v.dedup_by(|a, b| a.1 == b.1);
    v.truncate(MOST);
    v.into_iter().map(|(_, n, about)| Proposal { at: from..from + typed.len(), text: format!("{n} "), shown: n, about }).collect()
}

/// Follows the line up to its end. None: its command isn't known.
fn place(line: &str, from: usize) -> Option<Place<'static>> {
    let one = &line[from..];
    let n = one.find(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')?;
    let code = one[n..].starts_with('(');
    let (command, mut i) = if code {
        (words::named(&one[..n]).into_iter().next()?, from + n + 1)
    } else {
        let w: Vec<&str> = one.split_whitespace().take(3).collect();
        let whole = |k: usize| words::named(&w[..k].join("_")).into_iter().next().filter(|_| one.ends_with(' ') || one.split_whitespace().count() > k);
        let short = words::ALIASES.iter().any(|a| a.0 == words::plain(w[0]));
        let k = if w.len() > 1 && !short && whole(2).is_some() { 2 } else { 1 };
        let c = if words::plain(w[0]) == "picture" { words::named("screen").into_iter().next()? } else { whole(k)? };
        (c, w[..k].iter().fold(from, |i, w| i + line[i..].find(w).unwrap_or(0) + w.len()))
    };
    let picture = !code && one.starts_with("picture");
    let mut done: Vec<String> = Vec::new();
    // where the bare words began that are one text
    let mut run: Option<(usize, String)> = None;
    loop {
        while line[i..].starts_with([' ', ',']) {
            i += 1;
        }
        let rest = &line[i..];
        let key = rest.find(|c: char| !c.is_alphanumeric() && c != '_').filter(|k| *k > 0 && rest[*k..].starts_with('=')).filter(|k| command.field(&rest[..*k]).is_some());
        let value = i + key.map_or(0, |k| k + 1);
        let v = &line[value..];
        let q = v.chars().next().filter(|c| matches!(c, '"' | '\''));
        let inside = q.is_some_and(|q| !v[1..].contains(q));
        let end = match q {
            Some(q) if !inside => value + 1 + v[1..].find(q).unwrap_or(0) + 1,
            Some(_) => line.len(),
            None => value + v.find([' ', ',']).unwrap_or(v.len()),
        };
        let slot = || -> Option<&Slot> { command.slots.iter().find(|s| !s.names.iter().any(|n| done.contains(n))) };
        let field = match key {
            Some(k) => rest[..k].to_string(),
            None if picture => "save_to".into(),
            None => run.as_ref().map(|r| r.1.clone()).or_else(|| slot().map(|s| s.names[0].clone())).unwrap_or_default(),
        };
        if end >= line.len() {
            // the last one: this is what is being typed
            let start = match (&run, key) {
                (Some(r), None) => r.0,
                _ => value,
            };
            let typed = line[start..].trim_start_matches(['"', '\'']).to_string();
            return Some(Place { command, field, typed, at: start..line.len(), names: key.is_none() && q.is_none(), code, done });
        }
        let free = field == "target" || command.field(&field).is_some_and(|f| matches!(f.kind, Kind::Text));
        if key.is_none() && q.is_none() && free && !code {
            run.get_or_insert((i, field));
        } else {
            run = None;
            done.push(field);
        }
        i = end;
    }
}

fn values(p: &Place, known: &Known) -> Vec<Proposal> {
    let c = p.command;
    let kind = c.field(&p.field).map(|f| &f.kind);
    let needed = c.slots.iter().any(|s| s.needed && s.names[0] == p.field);
    let mut v: Vec<(usize, String, String)> = Vec::new();
    let mut add = |have: &str, about: &str| {
        if let Some(n) = fits(have, &p.typed) {
            v.push((n, have.into(), about.into()));
        }
    };
    match kind {
        Some(Kind::Choice(few) | Kind::List(few)) if !few.is_empty() => few.iter().for_each(|x| add(x, "")),
        // nobody would know what an "on" behind an app's name is for: that one is proposed by its name
        Some(Kind::Yes) if p.names && !needed => {}
        Some(Kind::Yes) => ["on", "off"].iter().for_each(|x| add(x, "")),
        _ => match source(c, &p.field) {
            Some(Source::Apps) => known.apps.iter().for_each(|x| add(x, "app")),
            Some(Source::Labels) => known.labels.iter().for_each(|x| add(x, "on the screen")),
            Some(Source::Phones) => known.phones.iter().for_each(|x| add(x, "iPhone")),
            Some(Source::Files) => files(&p.typed).iter().for_each(|x| add(x, "")),
            None => {}
        },
    }
    // the file names are in order already
    v.sort_by_key(|x| x.0);
    let mut out: Vec<Proposal> = v
        .into_iter()
        .map(|(_, have, about)| {
            let folder = have.ends_with('\\');
            let mut text = quoted(&have, p.code);
            if folder && text.starts_with('"') {
                // the cursor stays inside
                text.pop();
            }
            Proposal { at: p.at.clone(), text: text + if folder || p.code { "" } else { " " }, shown: have, about }
        })
        .collect();
    out.dedup_by(|a, b| a.shown == b.shown);
    out.truncate(MOST);
    let word = p.typed.rsplit(' ').next().unwrap_or_default();
    // `open sett` is on its way to an app and to no field, also while the apps aren't known yet
    let first = !p.typed.is_empty() && !p.typed.contains(' ') && source(c, &p.field) == Some(Source::Apps) && needed;
    if p.names && !first && !p.code && (!word.is_empty() || p.typed.is_empty()) && !(p.typed.is_empty() && !out.is_empty()) {
        // a field by its name, for the last word only
        let at = p.at.end - word.len()..p.at.end;
        // what can't be left out is just written; the rest may as well have its name
        let given = |f: &str| p.done.iter().any(|d| d == f) || needed && f == p.field || p.done.iter().any(|d| d == "target") && TARGET[..4].contains(&f);
        let odd = |f: &str| f == "do" || f == "confirm" || word.is_empty() && p.field == "target" && TARGET.contains(&f);
        let more = c.fields.iter().filter(|f| f.name.starts_with(word) && !given(&f.name) && !odd(&f.name));
        let room = MOST.saturating_sub(out.len());
        out.extend(more.take(room).map(|f| Proposal { at: at.clone(), text: format!("{}=", f.name), shown: format!("{}=", f.name), about: "field".into() }));
    }
    out
}

/// What the cursor is at asks for things from the phone that may have to be fetched.
pub fn wants(line: &str) -> Option<Source> {
    let p = place(line, begin(line)?)?;
    source(p.command, &p.field)
}

/// Grey behind the line: the rest of the best proposal, or what the command still takes.
pub fn hint(line: &str, known: &Known) -> String {
    if line.trim().is_empty() {
        return String::new();
    }
    let all = proposals(line, known);
    if let Some(p) = all.first() {
        let typed = &line[p.at.clone()];
        let t = p.text.trim_end();
        // as it stands there: `open no` with "Notes"
        let rest = |t: &str| (!typed.is_empty() && t.len() > typed.len() && t.is_char_boundary(typed.len()) && t[..typed.len()].eq_ignore_ascii_case(typed)).then(|| t[typed.len()..].to_string());
        if let Some(r) = rest(t).or_else(|| rest(&p.shown)) {
            return r;
        }
    }
    let Some(from) = begin(line) else { return String::new() };
    let one = &line[from..];
    let first = one.split([' ', '(']).next().unwrap_or_default();
    let Some(c) = words::named(first).into_iter().next().filter(|_| one.ends_with(' ') && one.split_whitespace().count() == 1) else { return String::new() };
    c.usage()[c.name.len()..].trim_start().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known() -> Known {
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect();
        Known { apps: v(&["Notes", "Input Probe", "Überweisung", "Calendar"]), labels: v(&["New Note", "Wi-Fi", "Say \"hi\"", "Größe 😀", "100"]), phones: v(&["Anna's iPhone"]) }
    }

    fn all(line: &str) -> Vec<String> {
        proposals(line, &known()).into_iter().map(|p| format!("{}{}", &line[..p.at.start], p.text)).collect()
    }

    #[test]
    fn names_come_first_and_only_those_that_work() {
        assert!(all("op").contains(&"open ".to_string()) && all("op").contains(&"open_app ".to_string()), "{:?}", all("op"));
        assert_eq!(all("picture")[0], "picture ");
        assert_eq!(all("home; ta")[0], "home; tap ");
        // what isn't built, and what only goes on in the middle of an agent's batch
        for no in proto::item::ACTIONS.iter().filter(|u| !u.built).map(|u| u.name).chain(["skip"]) {
            assert!(all(no).iter().all(|p| p.trim_end() != no), "{no}: {:?}", all(no));
        }
    }

    #[test]
    fn values_come_from_where_they_belong() {
        assert_eq!(all("open no")[0], "open Notes ");
        assert_eq!(all("open input p")[0], "open \"Input Probe\" ");
        assert_eq!(all("open über")[0], "open Überweisung ");
        assert_eq!(all("tap new n")[0], "tap \"New Note\" ");
        assert_eq!(all("tap \"New")[0], "tap \"New Note\" ");
        assert_eq!(all("tap say")[0], "tap 'Say \"hi\"' ");
        assert_eq!(all("tap grö")[0], "tap \"Größe 😀\" ");
        // or it would be a place
        assert_eq!(all("tap 10")[0], "tap \"100\" ");
        assert_eq!(all("scroll d")[0], "scroll down ");
        assert_eq!(all("scroll to=")[0..2], ["scroll to=top ", "scroll to=end "]);
        assert_eq!(all("set_switch \"Wi-Fi\" o")[0..2], ["set_switch \"Wi-Fi\" on ", "set_switch \"Wi-Fi\" off "]);
        assert_eq!(all("wait for new")[0], "wait for \"New Note\" ");
        assert_eq!(all("type hello into=wi")[0], "type hello into=Wi-Fi ");
        assert_eq!(all("open_app(\"no")[0], "open_app(\"Notes\"");
        assert_eq!(all("home phone=an")[0], "home phone=\"Anna's iPhone\" ");
        assert!(all("info with=").contains(&"info with=battery ".to_string()));
        assert!(all("system_menu vol").contains(&"system_menu volume_up ".to_string()));
        assert!(proposals("open sett", &Known::default()).is_empty(), "nothing instead of a field");
        assert_eq!(all("open \"Notes\" fre")[0], "open \"Notes\" fresh=");
        let next = all("open \"Notes\" ");
        assert!(next.contains(&"open \"Notes\" fresh=".to_string()) && !next.iter().any(|p| p.contains("name=") || p.ends_with(" on ")), "{next:?}");
        assert_eq!(all("scroll down am")[0], "scroll down amount=");
        // what is typed is nobody's business
        assert!(all("type new").iter().all(|p| !p.contains("New Note")), "{:?}", all("type new"));
        assert!(all("type hello re").contains(&"type hello replace=".to_string()));
    }

    #[test]
    fn hints_are_the_rest_or_the_usage() {
        let h = |l| hint(l, &known());
        assert_eq!(h("open No"), "tes");
        assert_eq!(h("open no"), "tes");
        assert_eq!(h("tap "), "<label or x y> [count]");
        assert_eq!(h(""), "");
        assert_eq!(wants("tap ne"), Some(Source::Labels));
        assert_eq!(wants("open n"), Some(Source::Apps));
        assert_eq!(wants("type he"), None);
    }

    #[test]
    fn files_of_this_pc() {
        let d = std::env::temp_dir().join(format!("shell files {}", std::process::id()));
        std::fs::create_dir_all(d.join("sub")).unwrap();
        std::fs::write(d.join("app one.ipa"), "").unwrap();
        let p = d.display().to_string();
        assert_eq!(all(&format!("install \"{p}\\app"))[0], format!("install \"{p}\\app one.ipa\" "));
        assert_eq!(all(&format!("install \"{p}\\su"))[0], format!("install \"{p}\\sub\\"));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
