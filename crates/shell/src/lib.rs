//! `iphone-mcp shell` and `iphone-mcp do`: the iPhone from a terminal. One more client of the background process, with the
//! same rules as an agent: stop, pause, a locked phone, private screens, one user at a time, and a yes that only a person
//! can give.

#![deny(unsafe_op_in_unsafe_fn)]

pub mod complete;
pub mod console;
pub mod edit;
pub mod grammar;
pub mod link;
mod past;
pub mod run;
pub mod say;
pub mod words;

use std::io::{IsTerminal, Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use mcp::help;
use proto::wire::{Asks, Call};
use proto::{AppsCmd, Detail, ScreenArgs, View};
use serde_json::Value;

use complete::{Known, Source};
use edit::{Did, Editor, Look};
use grammar::What;
use link::Link;
use run::Person;

/// What the program is called, wherever the shell says it.
pub const PROGRAM: &str = "iphone-mcp";

/// Of `do`.
pub fn usage() -> String {
    format!(
        "\
{PROGRAM} do \"open Notes; tap 'New Note'\"     runs commands one after another, and stops at the first that fails
{PROGRAM} do --file steps.txt                 the same from a file, one command in a line, # begins a remark
... | {PROGRAM} do                            the same from another program

--json          one line of JSON for each command, for programs
--phone NAME    which iPhone, if there are several

All of it is read first: if one command isn't understood, none is run. It ends with
0  done                      3  the iPhone can't be used now: not connected, locked, or used by another program
1  a command failed, or isn't finished: a copy that isn't whole, an install that still runs
2  not understood            4  you paused {PROGRAM}, or turned it off
                             5  it needs your yes, or you said no        130  Ctrl+C

`{PROGRAM} shell` has the same commands with completion, and `help` there explains them."
    )
}

const WELCOME: &str = "Type a command, such as `open Notes` or `tap \"New Note\"`. Tab completes, `help` explains, Ctrl+C stops, Ctrl+D leaves.";

/// Commands of the program itself, only for a person at the prompt: `pause` and the like.
pub struct Program<'a> {
    pub names: &'a [&'a str],
    pub run: &'a dyn Fn(&str),
}

fn look() -> Look {
    let wanted = std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty());
    Look { colour: wanted && std::io::stdout().is_terminal() && console::understands_codes() }
}

/// It is written for an agent that works for somebody.
fn for_people(s: String) -> String {
    s.replace(": tell the user first", "").replace("the user's", "your").replace("the user unlocks", "you unlock").replace("the user", "you")
}

/// What the lines are about, and how they are written.
fn explain(about: &str, look: Look) -> String {
    let about = about.trim();
    if about.is_empty() {
        let mut s = String::new();
        for a in mcp::table::TABLE.areas() {
            let v: Vec<&str> = mcp::table::TABLE.entries.iter().filter(|e| e.area == a && words::is_word(e.name)).map(|e| e.name).collect();
            if !v.is_empty() {
                s += &format!("{} {}\n", look.grey(&format!("{a:>13}")), v.join(", "));
            }
        }
        s += &format!("{} screen, picture, phones, setup\n", look.grey(&format!("{:>13}", "the rest")));
        s += "\n`help tap` explains one of them, `help lists` a whole row, and other words are searched.\n";
        s += "`tap \"New Note\"` and `tap(\"New Note\")` are the same. Several in a line: open Notes; tap \"New Note\".\n";
        s += "A field is written with its name: type \"Rome\" into=City. Ctrl+C stops the iPhone at once.";
        return s;
    }
    let mut s = String::new();
    for c in words::named(about) {
        s += &format!("{}\n", look.name(&c.usage()));
        let more: Vec<&str> = c.fields.iter().map(|f| &*f.name).filter(|n| *n != "phone").collect();
        if !more.is_empty() {
            s += &format!("{}\n", look.grey(&format!("fields: {}", more.join(", "))));
        }
    }
    if let Some(o) = words::OWN.iter().find(|o| o.0 == words::plain(about)) {
        return format!("{}: {}", o.0, o.1);
    }
    let known = words::named(about).first().map(|c| c.name);
    s + &match known {
        Some("screen") => "The text on the screen. `screen elements` numbers what can be tapped, `picture` saves an image".to_string(),
        Some("phones") => "The iPhones this PC knows, and what each still needs".to_string(),
        Some("setup") => "Gets an iPhone ready step by step. `setup repair` mends the Bluetooth connection".to_string(),
        Some(n) => for_people(help::help(n)),
        None => for_people(help::help(about)),
    }
}

// the prompt

/// What the phone shows and has, fetched in the background while somebody types.
#[derive(Default)]
struct Fetch {
    known: Known,
    apps: Option<std::sync::mpsc::Receiver<proto::Result<pipe::Answer>>>,
    labels: Option<std::sync::mpsc::Receiver<proto::Result<pipe::Answer>>>,
    apps_at: Option<Instant>,
    labels_at: Option<Instant>,
}

/// A screen can change by itself, and nobody looks at a list for longer.
const LABELS_OLD: Duration = Duration::from_secs(4);
const APPS_OLD: Duration = Duration::from_secs(300);

/// All that can be opened.
pub fn all_apps(phone: Option<String>) -> Call {
    Call::Apps { phone, cmd: AppsCmd::List { system: true, query: None, running: false, sizes: false, place: false, limit: None } }
}

pub fn names_of(v: &Value) -> Vec<String> {
    let all = v["apps"].as_array().or(v["phones"].as_array()).into_iter().flatten();
    let mut n: Vec<String> = all.filter_map(|a| a["name"].as_str()).map(say::safe).filter(|n| !n.is_empty()).collect();
    n.sort_by_key(|n| n.to_lowercase());
    n.dedup();
    n
}

pub fn labels_of(v: Value) -> Vec<String> {
    let w: View = serde_json::from_value(v).unwrap_or_default();
    let mut out: Vec<String> = Vec::new();
    for l in w.lines {
        let t = say::safe(&l.text).trim().to_string();
        if t.chars().count() > 1 && t.chars().count() <= 60 && !out.contains(&t) {
            out.push(t);
        }
    }
    out
}

impl Fetch {
    /// Asks for what the line needs and isn't there yet. Looking takes the phone from nobody.
    fn want(&mut self, line: &str, link: &Link, phone: Option<&str>) {
        let phone = || phone.map(str::to_owned);
        let old = |at: Option<Instant>, most: Duration| at.is_none_or(|t: Instant| t.elapsed() > most);
        match complete::wants(line) {
            Some(Source::Apps) if self.apps.is_none() && old(self.apps_at, APPS_OLD) => {
                self.apps_at = Some(Instant::now());
                self.apps = link.quietly(all_apps(phone()));
            }
            Some(Source::Labels) if self.labels.is_none() && old(self.labels_at, LABELS_OLD) => {
                self.labels_at = Some(Instant::now());
                self.labels = link.quietly(Call::Screen(ScreenArgs { phone: phone(), detail: Some(Detail::Text), boxes: true, ..ScreenArgs::default() }));
            }
            Some(Source::Phones) if self.known.phones.is_empty() => {
                if let Some(Ok(Ok(a))) = link.quietly(Call::Phones(Default::default())).map(|r| r.recv_timeout(Duration::from_millis(500))) {
                    self.known.phones = names_of(&a.body);
                }
            }
            _ => {}
        }
    }

    /// Whether something new has come.
    fn came(&mut self) -> bool {
        let mut new = false;
        if let Some(r) = self.apps.as_ref().and_then(|r| r.try_recv().ok()) {
            self.apps = None;
            self.known.apps = r.map(|a| names_of(&a.body)).unwrap_or_default();
            new = true;
        }
        if let Some(r) = self.labels.as_ref().and_then(|r| r.try_recv().ok()) {
            self.labels = None;
            // an error, as of a locked phone, means that nothing may be shown
            self.known.labels = r.map(|a| labels_of(a.body)).unwrap_or_default();
            new = true;
        }
        new
    }

    /// After a command the screen is another one.
    fn forget_screen(&mut self) {
        (self.known.labels, self.labels_at, self.labels) = (Vec::new(), None, None);
    }
}

const PROMPT: &str = "iphone> ";

enum Line {
    Run(String),
    Leave,
}

fn read_line(e: &mut Editor, f: &mut Fetch, link: &Link, look: Look) -> Option<Line> {
    let mut raw = console::Raw::new()?;
    let mut new = true;
    loop {
        if new {
            let (columns, rows) = console::size();
            console::draw(&e.show(PROMPT, columns, rows, look, &f.known));
        }
        f.want(&e.text[..e.cursor], link, None);
        new = f.came();
        if new {
            e.refresh(&f.known);
        }
        let Some(k) = raw.key_within(if new { 0 } else { 50 }) else { continue };
        let before = e.text.clone();
        match e.press(k, &f.known) {
            Did::Nothing => {}
            Did::Changed => new = true,
            Did::Clear => {
                console::clear();
                new = true;
            }
            Did::Run(l) => {
                console::keep(&format!("{}{l}", look.grey(PROMPT)));
                return Some(Line::Run(l));
            }
            Did::Dropped => {
                console::keep(&format!("{}{before}", look.grey(PROMPT)));
                return Some(Line::Run(String::new()));
            }
            Did::Leave => {
                console::keep("");
                return Some(Line::Leave);
            }
        }
    }
}

/// Without a console that understands where to put the cursor: a plain line, and no completion.
fn plain_line() -> Option<Line> {
    print!("{PROMPT}");
    let _ = std::io::stdout().flush();
    let mut s = String::new();
    match std::io::stdin().read_line(&mut s) {
        Ok(n) if n > 0 => Some(Line::Run(s.trim().into())),
        _ => Some(Line::Leave),
    }
}

/// `iphone-mcp shell`. `history`: the file for it.
pub fn shell(link: Link, history: Option<&Path>, program: Program) -> i32 {
    if !console::is_real() {
        eprintln!("{PROGRAM}: `shell` is for a person at a terminal. `{PROGRAM} do` runs commands from a program or a file.");
        return 2;
    }
    let codes = console::understands_codes();
    let look = look();
    link::listen(true);
    say::print(&format!("{PROGRAM} {}. {WELCOME}", env!("CARGO_PKG_VERSION")));
    let mut p = Person { link, look, real: true, json: false, columns: console::size().0, phone: None };
    // the first command is quicker for it, and what is wrong is said at once
    if let Err(e) = p.link.open() {
        say::print(&say::failure(&e, None, look));
    }
    let mut e = Editor::new(history.map(past::load).unwrap_or_default());
    let mut f = Fetch::default();
    loop {
        link::fresh();
        let line = match if codes { read_line(&mut e, &mut f, &p.link, look) } else { plain_line() } {
            Some(Line::Run(l)) => l,
            Some(Line::Leave) | None => return 0,
        };
        if line.is_empty() {
            continue;
        }
        let word = words::plain(&line);
        if program.names.contains(&&*word) {
            (program.run)(&word);
            continue;
        }
        let steps = match grammar::read(&line) {
            Ok(s) => s,
            Err(w) => {
                println!("{}", pointed(&line, &w, look));
                e.history.push(line);
                continue;
            }
        };
        if e.history.last() != Some(&line) && !past::is_secret(&steps) {
            e.history.push(line);
        }
        if let Some(h) = history {
            past::keep(h, &steps);
        }
        let (steps, leaves) = grammar::up_to_exit(&steps);
        for s in steps {
            if let What::Help(about) = &s.what {
                say::print(&explain(about, look));
            }
        }
        p.columns = console::size().0;
        // after a failure the rest of the line doesn't run, and `exit` is a part of it
        if p.steps(steps) == 0 && leaves {
            return 0;
        }
        f.forget_screen();
    }
}

/// The line with a mark under the part that isn't understood.
fn pointed(line: &str, w: &grammar::Wrong, look: Look) -> String {
    let at = w.at.start.min(line.len());
    let marks = edit::width(&line[at..w.at.end.clamp(at, line.len())]).clamp(1, 40);
    format!("{}{}\n{}", " ".repeat(edit::width(PROMPT) + edit::width(&line[..at])), look.bad(&"^".repeat(marks)), w.why)
}

// without a prompt

struct Wanted {
    json: bool,
    phone: Option<String>,
    file: Option<String>,
    text: Vec<String>,
}

fn wanted(args: &[String]) -> Result<Wanted, String> {
    let mut w = Wanted { json: false, phone: None, file: None, text: Vec::new() };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        // behind the first command everything belongs to the commands
        match &**a {
            _ if !w.text.is_empty() => w.text.push(a.clone()),
            "--json" => w.json = true,
            "--phone" => w.phone = Some(it.next().ok_or("--phone needs a name")?.clone()),
            "--file" | "-f" => w.file = Some(it.next().ok_or("--file needs a file")?.clone()),
            "--" | "-" => {}
            o if o.starts_with("--") => return Err(format!("there is no option {o}")),
            _ => w.text.push(a.clone()),
        }
    }
    if w.file.is_some() && !w.text.is_empty() {
        return Err("either --file or commands, not both".into());
    }
    Ok(w)
}

/// As editors and PowerShell write it. Text in another alphabet of Windows would be typed wrongly, so it is refused.
fn decode(b: &[u8]) -> Result<String, String> {
    let b = b.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(b);
    match b {
        [0xff, 0xfe, rest @ ..] => String::from_utf16(&rest.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()).map_err(|_| "it is damaged".into()),
        _ => String::from_utf8(b.to_vec()).map_err(|_| "it isn't saved as UTF-8, so letters such as ü would come out wrong. Save it as UTF-8".into()),
    }
}

/// `iphone-mcp do`. The exit code is in [`usage`].
pub fn run(link: Link, args: &[String]) -> i32 {
    let fail = |why: String| {
        eprintln!("{PROGRAM}: {why}");
        2
    };
    if matches!(args, [a] if ["--help", "-h", "help"].contains(&&**a)) {
        println!("{}", usage());
        return 0;
    }
    let w = match wanted(args) {
        Ok(w) => w,
        Err(e) => return fail(format!("{e}\n\n{}", usage())),
    };
    let mut from_stdin = false;
    let text = if let Some(f) = &w.file {
        match std::fs::read(f).map_err(|e| e.to_string()).and_then(|b| decode(&b)) {
            Ok(t) => t,
            Err(e) => return fail(format!("{f}: {e}")),
        }
    } else if !w.text.is_empty() {
        w.text.join(" ")
    } else if std::io::stdin().is_terminal() {
        return fail(format!("there is nothing to do\n\n{}", usage()));
    } else {
        from_stdin = true;
        let mut b = Vec::new();
        match std::io::stdin().read_to_end(&mut b).map_err(|e| e.to_string()).and_then(|_| decode(&b)) {
            Ok(t) => t,
            Err(e) => return fail(format!("standard input: {e}")),
        }
    };
    let steps = match grammar::read(&text) {
        Ok(s) if s.is_empty() => return fail("there is nothing to do".into()),
        Ok(s) => s,
        Err(e) => {
            let line = text[..e.at.start.min(text.len())].matches('\n').count() + 1;
            let part: String = text.get(e.at.clone()).unwrap_or_default().chars().take(60).collect();
            if w.json {
                println!("{}", serde_json::json!({ "ok": false, "line": line, "error": { "code": "bad_request", "detail": e.why } }));
            }
            return fail(format!("line {line}, at `{part}`: {}. Nothing was run", e.why.trim_end_matches('.')));
        }
    };
    link::listen(false);
    let look = look();
    let (steps, _) = grammar::up_to_exit(&steps);
    for s in steps {
        if let What::Help(about) = &s.what {
            say::print(&explain(about, look));
        }
    }
    // a program that starts this one has pipes here, so it can never give the answer
    let real = !from_stdin && console::is_real();
    let mut p = Person { link, look, real, json: w.json, columns: console::size().0, phone: w.phone };
    p.steps(steps)
}

/// Whether the background process may ask here.
pub(crate) fn asks(real: bool) -> Asks {
    if real { Asks::Now } else { Asks::No }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_come_before_the_commands() {
        let v = |a: &[&str]| wanted(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let w = v(&["--json", "--phone", "Anna", "type", "--json"]).unwrap();
        assert!(w.json && w.phone.as_deref() == Some("Anna") && w.text == ["type", "--json"]);
        assert!(v(&["--file"]).is_err() && v(&["--yes"]).is_err() && v(&["--file", "a", "home"]).is_err());
    }

    #[test]
    fn files_as_windows_writes_them() {
        let wide: Vec<u8> = [0xff, 0xfe].into_iter().chain("type Grüße".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        assert_eq!(decode(&wide).unwrap(), "type Grüße");
        assert_eq!(decode("\u{feff}home".as_bytes()).unwrap(), "home");
        assert!(decode(b"type Gr\xfc\xdfe").unwrap_err().contains("UTF-8"));
    }

    #[test]
    fn the_mark_stands_under_the_part() {
        let l = "home; tapp 漢";
        let w = grammar::read(l).unwrap_err();
        let s = pointed(l, &w, Look { colour: false });
        assert!(s.starts_with(&format!("{}^^^^\n", " ".repeat(8 + 6))) && s.contains("Did you mean tap"), "{s}");
    }

    #[test]
    fn help_names_everything_that_works_once() {
        let s = explain("", Look { colour: false });
        for c in words::COMMANDS.iter() {
            assert!(s.contains(c.name), "{}", c.name);
        }
        assert!(explain("tap", Look { colour: false }).starts_with("tap <label or x y>"));
        assert!(!s.contains("skip"));
    }
}
