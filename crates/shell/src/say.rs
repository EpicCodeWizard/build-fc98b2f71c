//! Answers for people: a short line, a table for a list, the plain text of a screen. What comes from the phone can hold
//! anything, so nothing of it reaches the console as a control character.

use std::io::IsTerminal;

use proto::*;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::PROGRAM;
use crate::edit::{Look, fit, width, wrap};

/// Without what could move the cursor, change colours, hide or turn text round. Lines stay lines.
pub fn safe(s: &str) -> String {
    s.chars()
        .filter(|c| *c == '\n' || !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}' | '\u{2028}' | '\u{2029}' | '\u{feff}'))
        .collect()
}

/// On a console, with long lines broken between words. A file or another program gets them whole.
pub fn print(s: &str) {
    if std::io::stdout().is_terminal() {
        println!("{}", wrap(s, crate::console::size().0 - 1));
    } else {
        println!("{s}");
    }
}

fn one_line(s: &str) -> String {
    safe(&s.replace(['\n', '\r', '\t'], " ")).trim().to_string()
}

/// How the program ends, so that another one can tell what happened. In the help and the README, too.
pub fn exit_code(e: &Error) -> i32 {
    use Code::*;
    match e.code {
        Cancelled => 130,
        BadRequest => 2,
        ObserverUnavailable | NoPhone | PhoneNotReady | PhoneBusy | PhoneLocked | NotTrusted | AdminRequired | WrongUsbMode | UsbSwitchFailed | BluetoothUnavailable | BondStale | AssistivetouchOff | PhoneInUse | LockUnknown | PictureStalled => 3,
        ControlPaused => 4,
        NotPermitted if e.detail == off() => 4,
        NeedsApproval | Declined => 5,
        _ => 1,
    }
}

/// The user turned everything off: also said by the program that starts the background process.
pub fn off() -> String {
    format!("{PROGRAM} is turned off on this PC")
}

/// `sent`: whether something of it reached the phone. None: it can't have.
pub fn failure(e: &Error, sent: Option<Outcome>, look: Look) -> String {
    let head = match sent {
        Some(Outcome::Sent) => "It was sent, and then it failed",
        Some(Outcome::NotConfirmed) => "It was sent, but nothing shows that it worked",
        _ => match e.code {
            Code::Cancelled => "Stopped",
            Code::Declined => "You said no",
            Code::NeedsApproval => "It needs your yes",
            _ => "Not done",
        },
    };
    // these are written for an agent, which must not go on by itself
    let detail = match e.code {
        Code::ControlPaused => format!("you paused {PROGRAM}. `{PROGRAM} resume` ends that"),
        Code::PhoneLocked => "the iPhone is locked, or its display is off. Unlock it, and try again".into(),
        Code::PhoneBusy => format!("{}. It is free a minute after the last step of that program, or when it ends. `{PROGRAM} stop` ends it now", one_line(&e.detail).trim_end_matches('.')),
        Code::Cancelled if e.detail.contains("told to stop") => format!("`{PROGRAM} stop` ended it"),
        _ => one_line(&e.detail).replace(": ask the user first, then call again with `confirm: true`", "").replace("ask the user first, then call again with `confirm: true`. ", ""),
    };
    let mut s = format!("{}: {}", look.bad(head), detail.trim_end_matches('.'));
    if !matches!(e.code, Code::ControlPaused | Code::PhoneLocked)
        && let Some(u) = &e.user_action
    {
        s += &format!(".\n  {}", one_line(u));
    }
    if !e.closest.is_empty() {
        s += &format!("\n  There is: {}", e.closest.iter().map(|c| one_line(c)).collect::<Vec<_>>().join(", "));
    }
    s
}

fn read<T: DeserializeOwned>(v: &Value) -> Option<T> {
    serde_json::from_value(v.clone()).ok()
}

/// The error of a batch, which comes inside its answer.
pub fn failed(tool: &str, v: &Value) -> Option<Failed> {
    if tool == "batch" { read::<BatchResult>(v)?.failed } else { None }
}

/// Why an answer without an error is not the end of what was asked for. None: it is done. Whoever goes on after a copy that
/// isn't whole may delete what was never copied.
pub fn unfinished(name: &str, args: &Map<String, Value>, v: &Value) -> Option<String> {
    let is = |k: &str, w: Value| v.get(k) == Some(&w);
    let action = args.get("action").and_then(Value::as_str).unwrap_or("next");
    match name {
        // a job that takes longer than one call may
        _ if v.get("job").is_some() && is("running", true.into()) => Some("It still runs. `jobs` tells when it is done".into()),
        "pull" if is("complete", false.into()) => Some("Not everything was copied".into()),
        "sleep" if is("asleep", Value::Null) => Some("Whether the iPhone is locked now is not proven".into()),
        "notifications_clear" if v.get("cleared").is_some_and(Value::is_number) && v["note"].is_string() => Some("Not all of them were cleared".into()),
        "setup" if matches!(action, "next" | "repair") && is("ready", false.into()) => Some("The iPhone is not ready yet".into()),
        // these only told what they would do
        "setup" if action != "status" && is("ready", false.into()) && is("needs_confirm", true.into()) => Some("Nothing was changed: it needs your yes".into()),
        _ => None,
    }
}

fn time(ms: f32) -> String {
    if ms < 950.0 { format!("{ms:.0} ms") } else { format!("{:.1} s", ms / 1000.0) }
}

/// What a call that worked has to say.
pub fn answer(tool: &str, name: &str, v: &Value, look: Look, columns: usize) -> String {
    let made = match tool {
        "batch" => read(v).map(|b| batch(&b, look)),
        "screen" => read(v).map(|w| view(&w)),
        "phones" => read(v.get("phones").unwrap_or(v)).map(|p: Vec<PhoneInfo>| phones(&p, look, columns)),
        "setup" => read(v).map(|r| setup(&r, look)),
        _ if name == "diagnose" => read(v).map(|d| diagnosis(&d, look)),
        _ => None,
    };
    let s = made.unwrap_or_else(|| other(v, look, columns));
    match v["on_phone"].as_str() {
        Some(n) => format!("{}\n{s}", look.grey(&format!("on {}", one_line(n)))),
        None => s,
    }
}

fn batch(b: &BatchResult, look: Look) -> String {
    let mut out = Vec::new();
    let word = if !b.skipped.is_empty() { "left out" } else { "ok" };
    out.push(format!("{} {}", look.good(word), look.grey(&time(b.ms))));
    for c in b.checks.iter() {
        let line = c.line.as_deref().map(one_line).filter(|l| !l.eq_ignore_ascii_case(c.what.trim_matches(['\'', '"'])));
        match (c.ok, line) {
            (Some(true), Some(l)) => out.push(format!("  {}", look.grey(&format!("found in: {l}")))),
            (Some(true), None) => {}
            (ok, l) => out.push(format!("  {}: {}{}", one_line(&c.what), look.bad(if ok.is_some() { "no" } else { "can't tell" }), l.map(|l| format!(", there is {l}")).unwrap_or_default())),
        }
    }
    let told = |n: &&String| !n.contains("was found in '");
    out.extend(b.notes.iter().filter(told).map(|n| format!("  {}", one_line(n))));
    out.extend(b.reads.iter().map(|r| safe(r).trim_end().to_string()));
    out.extend(b.video.iter().map(|v| format!("  video: {v}")));
    out.join("\n")
}

fn view(w: &View) -> String {
    let mut out: Vec<String> = Vec::new();
    if let Some(t) = &w.text {
        out.push(safe(t).trim_end().into());
    }
    let place = |r: &Region| format!("{:.0},{:.0}", r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
    out.extend(w.lines.iter().map(|l| format!("{:>9}  {}", place(&l.bounds), one_line(&l.text))));
    out.extend(w.elements.iter().map(|e| format!("{:>3}. {:>9}  {:<7} {}", e.id, place(&e.bounds), e.kind, one_line(&e.label))));
    if let Some(t) = &w.template {
        out.push(format!("Kept as {t}: tap image={t}"));
    }
    // the reminder is for an agent that has the picture before its eyes
    out.extend(w.note.iter().filter(|n| !(w.text.is_some() && n.contains("picture"))).map(|n| one_line(n)));
    if out.iter().all(|l| l.is_empty()) {
        out = vec!["No text was found on the screen. `picture` saves what it looks like".into()];
    }
    out.join("\n")
}

fn state(s: PhoneState) -> &'static str {
    match s {
        PhoneState::Ready => "ready",
        PhoneState::Unplugged => "not connected",
        _ => "not ready yet",
    }
}

fn phones(p: &[PhoneInfo], look: Look, columns: usize) -> String {
    if p.is_empty() {
        return "No iPhone is known yet. `setup` connects one".into();
    }
    let rows: Vec<Vec<String>> = p
        .iter()
        .map(|p| {
            let held = p.controlled_by.as_deref().map(|c| format!("used by {}", one_line(c))).unwrap_or_default();
            let locked = if p.locked == Some(true) { "locked" } else { "" };
            vec![one_line(&p.name), p.model.clone(), format!("iOS {}", p.ios), state(p.state).into(), locked.into(), held]
        })
        .collect();
    let mut s = grid(&[], &rows, look, columns);
    for p in p.iter().filter(|p| p.state != PhoneState::Ready) {
        if let Some(n) = &p.next_step {
            s += &format!("\n{}: {}", one_line(&p.name), one_line(n));
        }
    }
    s
}

pub fn setup(r: &SetupResult, look: Look) -> String {
    let mut out: Vec<String> = r.notes.iter().map(|n| one_line(n)).collect();
    out.extend(r.step.iter().map(|s| one_line(s)));
    if r.ready {
        out.push(look.good("Ready to use"));
    }
    out.join("\n")
}

fn diagnosis(d: &Diagnosis, look: Look) -> String {
    let mut out: Vec<String> = d.checks.iter().map(|c| format!("{} {}: {}", match c.ok { Some(true) => look.good("ok  "), Some(false) => look.bad("look"), None => look.grey("?   ") }, c.name, one_line(&c.detail))).collect();
    out.push(match &d.cause {
        None if d.healthy && d.checks.iter().any(|c| c.ok.is_none()) => "Nothing wrong was found. What has a `?` wasn't tested".into(),
        None if d.healthy => "Everything works".into(),
        None => "Something is wrong, but no single cause was found".into(),
        Some(e) => failure(e, None, look),
    });
    if let Some(f) = d.fix.and_then(|f| serde_json::to_value(f).ok()) {
        out.push(format!("`setup {}` can fix this", f.as_str().unwrap_or_default()));
    }
    out.join("\n")
}

// everything else

/// In front, in this order. The rest follows as it comes.
const FIRST: [&str; 9] = ["id", "date", "app", "name", "title", "message", "label", "count", "size"];
/// Not for people, or said by another column.
const HIDDEN: [&str; 7] = ["on_phone", "app_id", "category", "pre_existing", "file_sharing", "storage_note", "complete"];

fn heading(k: &str) -> String {
    let k = k.trim_end_matches("_bytes");
    match k {
        "bundle_id" => "ID".into(),
        // the kinds of files on the phone are names here, too
        k => one_line(&k.replace('_', " ")),
    }
}

fn bytes(n: u64) -> String {
    let (mut f, mut i) = (n as f64, 0);
    while f >= 999.5 && i < 4 {
        (f, i) = (f / 1000.0, i + 1);
    }
    let unit = ["bytes", "KB", "MB", "GB", "TB"][i];
    if i == 0 || f >= 99.5 { format!("{f:.0} {unit}") } else { format!("{f:.1} {unit}") }
}

/// `20261227T194500` as `27 Dec 19:45`.
fn date(d: &str) -> Option<String> {
    let b = d.as_bytes();
    if b.len() < 13 || b[8] != b'T' || !b.iter().take(13).enumerate().all(|(i, c)| i == 8 || c.is_ascii_digit()) {
        return None;
    }
    let month = d[4..6].parse::<usize>().ok().and_then(|m| ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"].get(m.wrapping_sub(1)).copied())?;
    Some(format!("{} {month} {}:{}", d[6..8].trim_start_matches('0'), &d[9..11], &d[11..13]))
}

fn cell(k: &str, v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => if *b { "yes" } else { "no" }.into(),
        Value::Number(n) => match n.as_u64().filter(|_| k == "size" || k == "bytes" || k.ends_with("_bytes")) {
            Some(n) => bytes(n),
            None => n.as_f64().filter(|_| n.is_f64()).map_or_else(|| n.to_string(), |f| format!("{}", (f * 100.0).round() / 100.0)),
        },
        Value::String(s) => date(s).unwrap_or_else(|| one_line(s)),
        Value::Array(a) => a.iter().map(|x| cell("", x)).collect::<Vec<_>>().join(", "),
        Value::Object(o) => o.iter().filter(|(_, v)| !v.is_null()).map(|(k, v)| format!("{} {}", heading(k), cell(k, v))).collect::<Vec<_>>().join(", "),
    }
}

fn grid(head: &[String], rows: &[Vec<String>], look: Look, columns: usize) -> String {
    let n = rows.iter().map(Vec::len).max().unwrap_or(0);
    let widest = |i: usize| rows.iter().map(|r| r.get(i).map_or(0, |c| width(c))).chain(head.get(i).map(|h| width(h))).max().unwrap_or(0);
    let mut w: Vec<usize> = (0..n).map(widest).collect();
    // the widest gives way until it fits
    while w.iter().sum::<usize>() + 2 * n > columns.max(40) {
        let Some(i) = (0..n).max_by_key(|i| w[*i]).filter(|i| w[*i] > 8) else { break };
        w[i] -= 1;
    }
    let line = |r: &[String]| {
        let mut s = String::new();
        for (i, c) in r.iter().enumerate().filter(|(i, _)| w[*i] > 0) {
            let c = fit(c, w[i]);
            s += &c;
            s += &" ".repeat(w[i].saturating_sub(width(&c)) + 2);
        }
        s.trim_end().to_string()
    };
    let head = (!head.is_empty()).then(|| look.grey(&line(head)));
    head.into_iter().chain(rows.iter().map(|r| line(r))).collect::<Vec<_>>().join("\n")
}

fn table(a: &[Value], look: Look, columns: usize) -> String {
    let mut keys: Vec<&str> = Vec::new();
    for o in a.iter().filter_map(Value::as_object) {
        keys.extend(o.keys().map(|k| &**k).filter(|k| !HIDDEN.contains(k)).filter(|k| !keys.contains(k)).collect::<Vec<_>>());
    }
    let said = |v: &Value| !matches!(v, Value::Null | Value::Bool(false)) && v.as_str() != Some("");
    keys.retain(|k| *k != "dir" && a.iter().any(|v| said(&v[*k])));
    keys.sort_by_key(|k| FIRST.iter().position(|f| f == k).unwrap_or(FIRST.len()));
    let rows: Vec<Vec<String>> = a
        .iter()
        .map(|v| {
            let folder = |k: &str| if k == "name" && v["dir"] == true { "/" } else { "" };
            keys.iter().map(|k| if said(&v[*k]) { cell(k, &v[*k]) + folder(k) } else { String::new() }).collect()
        })
        .collect();
    grid(&keys.iter().map(|k| heading(k)).collect::<Vec<_>>(), &rows, look, columns)
}

fn other(v: &Value, look: Look, columns: usize) -> String {
    let o: Map<String, Value> = match v {
        Value::Null => return look.good("ok"),
        Value::Object(o) => o.clone(),
        Value::Array(a) => return table(a, look, columns),
        v => return cell("", v),
    };
    let mut out: Vec<String> = Vec::new();
    let mut end: Vec<String> = Vec::new();
    for (k, v) in o.iter().filter(|(k, v)| !v.is_null() && !HIDDEN.contains(&&***k)) {
        match v {
            Value::Array(a) if a.is_empty() => end.push(format!("No {}", heading(k))),
            Value::Array(a) if a.iter().any(Value::is_object) => end.push(table(a, look, columns)),
            Value::Array(a) if k == "lines" => end.extend(a.iter().map(|l| cell("", l))),
            Value::String(s) if k == "note" => end.push(one_line(s)),
            Value::Object(o) if o.is_empty() => {}
            Value::Object(o) if o.contains_key("message") => end.push(table(std::slice::from_ref(v), look, columns)),
            Value::Number(n) if k == "more" => end.extend((n.as_u64() != Some(0)).then(|| format!("{n} more: `limit` or `match`"))),
            Value::Bool(false) if k == "cut_off" => {}
            v => out.push(format!("{} {}", look.grey(&format!("{}:", heading(k))), cell(k, v))),
        }
    }
    out.extend(end);
    if out.is_empty() { look.good("ok") } else { out.join("\n") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const PLAIN: Look = Look { colour: false };

    #[test]
    fn lists_are_tables() {
        let v = json!({ "apps": [
            { "bundle_id": "a.notes", "name": "Notes", "version": "1", "system": false, "file_sharing": true },
            { "bundle_id": "a.uber", "name": "Überweisung", "version": "2.0", "system": false, "file_sharing": false }
        ] });
        let t = answer("device", "apps", &v, PLAIN, 80);
        assert_eq!(t, "name         ID       version\nNotes        a.notes  1\nÜberweisung  a.uber   2.0");
        let t = answer("device", "files", &json!({ "total": 2, "bytes": 1_500_000, "files": [{ "name": "A", "dir": true }, { "name": "b.jpg", "size": 1_400_000, "made": "20261227T194500" }], "note": null }), PLAIN, 80);
        assert!(t.contains("bytes: 1.5 MB\n") && t.ends_with("\nname   size    made\nA/\nb.jpg  1.4 MB  27 Dec 19:45"), "{t}");
        assert_eq!(answer("device", "apps", &json!({ "apps": [] }), PLAIN, 80), "No apps");
        assert_eq!(answer("manage", "sleep", &json!(null), PLAIN, 80), "ok");
    }

    #[test]
    fn half_done_is_not_done() {
        let none = Map::new();
        let [status, wireless] = ["status", "wireless"].map(|a| json!({ "action": a }).as_object().cloned().unwrap());
        for (name, args, v) in [
            ("pull", &none, json!({ "saved": ["a"], "complete": false, "failed": [{ "name": "b", "why": "gone" }] })),
            ("pull", &none, json!({ "job": "j1", "running": true, "percent": 40 })),
            ("install", &none, json!({ "job": "j2", "running": true, "percent": 4 })),
            ("sleep", &none, json!({ "asleep": null, "note": "Not proven" })),
            ("notifications_clear", &none, json!({ "app": "Mail", "cleared": 2, "left": 7, "note": "It stopped" })),
            ("setup", &none, json!({ "ready": false, "step": "Unlock it" })),
            ("setup", &wireless, json!({ "ready": false, "needs_confirm": true, "step": "Ask the user" })),
        ] {
            assert!(unfinished(name, args, &v).is_some(), "{name} {v}");
        }
        for (name, args, v) in [
            ("pull", &none, json!({ "saved": ["a"], "complete": true })),
            ("sleep", &none, json!({ "asleep": true, "note": "It says so" })),
            ("notifications_clear", &none, json!({ "app": "Mail", "cleared": 2, "left": 0, "note": null })),
            // without a yes it only counts, and that is all that was asked for
            ("notifications_clear", &none, json!({ "app": "Mail", "labels": [], "note": "Nothing was pressed" })),
            ("setup", &none, json!({ "ready": true })),
            ("setup", &status, json!({ "ready": false, "needs_confirm": true })),
            // it can be chosen on the iPhone now, and that is the iPhone's part
            ("setup", &wireless, json!({ "ready": false, "needs_confirm": false })),
            ("notifications", &none, json!({ "apps": [], "complete": false })),
            ("apps", &none, json!({ "apps": [{ "name": "a", "running": true }] })),
        ] {
            assert_eq!(unfinished(name, args, &v), None, "{name} {v}");
        }
    }

    #[test]
    fn a_wide_table_fits() {
        let v = json!([{ "app": "Mail", "title": "x".repeat(200), "message": "漢字".repeat(100) }]);
        for l in answer("device", "notifications", &v, PLAIN, 60).lines() {
            assert!(width(l) <= 60, "{l}");
        }
    }

    /// A page or a notification can hold what a console obeys.
    #[test]
    fn nothing_from_the_phone_commands_the_console() {
        let evil = "a\x1b]0;x\x07\x1b[2Jb\u{202e}c\u{9b}31m";
        for (tool, v) in [
            ("screen", json!({ "text": evil })),
            ("batch", json!({ "ok": true, "completed": 1, "notes": [evil], "reads": [evil], "checks": [{ "index": 0, "what": evil, "ok": true, "line": evil }] })),
            ("device", json!({ "apps": [{ "name": evil, "bundle_id": evil }], "note": evil, evil: evil, "lines": [evil] })),
            ("phones", json!({ "phones": [{ "id": evil, "name": evil, "model": "m", "ios": "26", "state": "ready", "notifications": "on" }] })),
        ] {
            let t = answer(tool, "x", &v, PLAIN, 80);
            assert!(!t.is_empty() && !t.chars().any(|c| c.is_control() && c != '\n' || c == '\u{202e}'), "{tool}: {t:?}");
        }
        let e = Error::new(Code::TargetNotFound, evil).closest(vec![evil.into()]);
        assert!(!failure(&e, None, PLAIN).contains('\x1b'));
    }

    #[test]
    fn a_failure_says_whether_it_was_sent_and_what_to_do() {
        let e = Error::new(Code::TargetNotFound, "No text matching 'Nots'").closest(vec!["Notes".into()]);
        assert_eq!(failure(&e, Some(Outcome::NotSent), PLAIN), "Not done: No text matching 'Nots'\n  There is: Notes");
        assert!(failure(&e, Some(Outcome::Sent), PLAIN).starts_with("It was sent, and then it failed"));
        let e = Error::new(Code::PhoneBusy, "claude-code is controlling this phone");
        let t = failure(&e, None, PLAIN);
        assert!(t.contains("claude-code") && t.contains(&format!("{PROGRAM} stop")), "{t}");
        assert_eq!([exit_code(&e), exit_code(&Error::new(Code::PhoneLocked, "")), exit_code(&Error::new(Code::ControlPaused, "")), exit_code(&Error::new(Code::Declined, ""))], [3, 3, 4, 5]);
    }
}
