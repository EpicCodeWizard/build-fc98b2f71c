//! Runs what was typed, and says what came of it.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use mcp::schema::Object;
use mcp::tools::{self, Asked};
use pipe::Answer;
use proto::approve::{Place, Question, Settled};
use proto::wire::{Call, Image};
use proto::{Code, Error, Outcome, SetupResult};
use serde_json::{Value, json};
use windows::Win32::System::SystemInformation::GetLocalTime;

use crate::edit::{Key, Look};
use crate::grammar::{Step, What};
use crate::link::{Busy, Link, Screen};
use crate::{console, say, words};

/// Whoever typed it, and how they want the answers.
pub struct Person {
    pub link: Link,
    pub look: Look,
    /// Somebody sits at a real terminal: only they can say yes.
    pub real: bool,
    pub json: bool,
    pub columns: usize,
    pub phone: Option<String>,
}

/// What happens on the terminal while a step runs.
struct Live {
    real: bool,
    json: bool,
    look: Look,
    since: Instant,
    /// A line is there that has to go again.
    note: bool,
    /// The second it shows.
    shown: Option<u64>,
    /// What goes on, in the words of the background process.
    what: String,
}

const SOON: Duration = Duration::from_millis(1200);

impl Live {
    fn wipe(&mut self) {
        if std::mem::take(&mut self.note) {
            print!("\r\x1b[J");
            let _ = std::io::stdout().flush();
        }
    }
}

impl Screen for Live {
    fn progress(&mut self, note: &str) {
        self.what = say::safe(note);
        self.shown = None;
        self.waiting();
    }

    /// Whoever waits sees that something goes on, for how long, and how to end it.
    fn waiting(&mut self) {
        let s = self.since.elapsed();
        if self.real && self.look.colour && !self.json && s > SOON && self.shown != Some(s.as_secs()) {
            self.wipe();
            print!("{}", self.look.grey(&crate::edit::fit(&format!("  {} {} s, Ctrl+C stops", self.what, s.as_secs()), 60)));
            let _ = std::io::stdout().flush();
            (self.note, self.shown) = (true, Some(s.as_secs()));
        }
    }

    fn ask(&mut self, q: &Question, stopped: &dyn Fn() -> bool) -> Option<bool> {
        self.wipe();
        if !self.real {
            return None;
        }
        println!("{}", question(q, self.look, console::size().0));
        yes("Do it?", self.look, Some(q.until), stopped)
    }

    fn settled(&mut self, how: Settled, by: Option<Place>) {
        let where_ = match by {
            Some(Place::Client) | None => "",
            Some(Place::Page) => " on the page",
            Some(Place::Terminal) => " in another terminal",
        };
        let what = match how {
            Settled::Yes if by == Some(Place::Client) => return,
            Settled::No if by == Some(Place::Client) => return,
            Settled::Yes => "You said yes",
            Settled::No => "You said no",
            Settled::TimedOut => "Nobody answered in time, so it counts as a no",
            Settled::Withdrawn => "The question was taken back",
        };
        if !self.json {
            println!("{}", self.look.grey(&format!("{what}{where_}")));
        }
    }
}

/// Everything the user has to know before a yes. The parts that others may have written stand on lines of their own.
pub fn question(q: &Question, look: Look, columns: usize) -> String {
    let flat = |s: &str| say::safe(&s.replace(['\n', '\r', '\t'], " ")).trim().to_string();
    let mut s = format!("\n{}", look.paint("1;33", &format!("This needs your yes: {}", flat(&q.what))));
    // what goes on in the next row stands under the value: no text can put a "to" of its own under ours
    let mut line = |k: &str, v: &str| {
        for (i, l) in crate::edit::wrap(v, columns.saturating_sub(10).max(20)).lines().enumerate() {
            s += &format!("\n  {} {l}", look.grey(&format!("{:<5}", if i == 0 { k } else { "" })));
        }
    };
    if let Some(a) = &q.app {
        line("app", &flat(a));
    }
    if let Some(t) = &q.to {
        line("to", &flat(t));
    }
    if let Some(t) = &q.text {
        // a text of several lines stays one, or it could look like a line of ours
        say::safe(t).lines().for_each(|l| line("text", l));
    }
    if let Some(r) = &q.reason {
        line("why", &format!("{} (says {})", flat(r), flat(&q.client)));
    }
    s
}

/// Waits for `y` or `yes` and Enter. Anything else is a no, and so is silence: somebody may be typing the next command already.
fn yes(what: &str, look: Look, until: Option<u64>, stopped: &dyn Fn() -> bool) -> Option<bool> {
    let now = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    // what was typed before the question came is no answer to it
    let early = Instant::now() + Duration::from_millis(400);
    print!("{} {} ", what, look.grey("[y/N]"));
    let _ = std::io::stdout().flush();
    let mut raw = console::Raw::new()?;
    let mut typed = String::new();
    let answer = loop {
        if stopped() {
            println!();
            return None;
        }
        if until.is_some_and(|u| now() > u) {
            println!();
            return None;
        }
        match raw.key_within(50) {
            _ if Instant::now() < early => {}
            Some(Key::Char(c)) if typed.len() < 40 => {
                typed.push(c);
                print!("{c}");
                let _ = std::io::stdout().flush();
            }
            Some(Key::Backspace) if typed.pop().is_some() => {
                print!("\u{8} \u{8}");
                let _ = std::io::stdout().flush();
            }
            Some(Key::Enter { .. }) => break matches!(&*typed.trim().to_lowercase(), "y" | "yes"),
            Some(Key::Escape | Key::Stop) => break false,
            _ => {}
        }
    };
    println!("{}", if answer { "" } else { "  (no)" });
    Some(answer)
}

/// The tool and its arguments, as an agent would send them.
pub fn arguments(tool: &str, name: &str, args: &Object) -> Object {
    let mut o = args.clone();
    let mut out = Object::new();
    match tool {
        "batch" => {
            out.extend(o.remove("phone").map(|p| ("phone".to_string(), p)));
            o.insert("do".into(), name.into());
            out.insert("actions".into(), vec![Value::Object(o)].into());
            // the phone itself shows what happened; whoever wants more asks for `screen`
            out.insert("observe".into(), "none".into());
            out
        }
        "device" | "manage" => {
            o.insert("do".into(), name.into());
            o
        }
        "screen" => {
            // the picture is written here
            if o.get("save_to").is_some() {
                o.remove("save_to");
                o.insert("force".into(), true.into());
            }
            let plain = ["zoom", "region", "find", "save_template", "detail"].iter().all(|k| !o.contains_key(*k));
            if plain {
                o.insert("detail".into(), "text".into());
            }
            o
        }
        _ => o,
    }
}

/// The error of an argument, with the usage as people write it.
fn in_our_words(mut e: Error, tool: &str, name: &str) -> Error {
    if let Some(c) = words::COMMANDS.iter().find(|c| c.tool == tool && c.name == name) {
        let d = &e.detail;
        let end = [format!(". {name}("), format!(". `{name}`(")].iter().filter_map(|u| d.find(u)).min().unwrap_or(d.len());
        e.detail = format!("{}. Usage: {}", d[..end].trim_end_matches('.'), c.usage());
    }
    e
}

/// The call of a step, checked. Several at once: those from `press` to `release`, which only have a meaning together.
pub fn call_of(steps: &[Step], phone: Option<&str>) -> proto::Result<(Call, usize)> {
    let mut made: Option<Object> = None;
    let mut last = ("", "");
    for s in steps {
        let What::Call { tool, name, args } = &s.what else { continue };
        last = (*tool, *name);
        let mut o = arguments(tool, name, args);
        for a in o.get_mut("actions").and_then(Value::as_array_mut).into_iter().flatten() {
            here(name, a.as_object_mut());
        }
        here(name, Some(&mut o));
        match &mut made {
            None => made = Some(o),
            Some(m) => {
                let more = o.remove("actions").and_then(|a| a.as_array().cloned()).unwrap_or_default();
                if let Some(a) = m.get_mut("actions").and_then(Value::as_array_mut) {
                    a.extend(more);
                }
            }
        }
    }
    let mut o = made.unwrap_or_default();
    if let Some(p) = phone.filter(|_| last.0 != "phones") {
        o.entry("phone").or_insert(p.into());
    }
    match tools::ask(last.0, Some(o)) {
        Some(Ok(Asked::Call { call, limit })) => {
            let mut call = *call;
            tools::fit(&mut call, Duration::from_secs(50))?;
            Ok((call, limit))
        }
        Some(Err(e)) => Err(in_our_words(e, last.0, last.1)),
        _ => Err(Error::new(Code::Internal, "this isn't a call")),
    }
}

/// Files on this PC with their whole path, as the background process has another folder.
fn here(command: &str, o: Option<&mut Object>) {
    for (k, v) in o.into_iter().flatten() {
        if words::on_this_pc(command, k)
            && let Some(p) = v.as_str().and_then(|p| std::path::absolute(p).ok())
        {
            *v = p.display().to_string().into();
        }
    }
}

fn now() -> String {
    // SAFETY: only reads the clock.
    let t = unsafe { GetLocalTime() };
    format!("{}-{:02}-{:02} {:02}.{:02}.{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

/// Writes a picture into a new file, and gives back where it is.
pub fn save(i: &Image<std::sync::Arc<[u8]>>, to: &str) -> Result<PathBuf, String> {
    let kind = if i.mime.ends_with("png") { "png" } else { "jpg" };
    let given = Path::new(to.trim());
    let mut p = std::path::absolute(if to.trim().is_empty() { Path::new(".") } else { given }).map_err(|e| e.to_string())?;
    if p.is_dir() {
        p = p.join(format!("iPhone {}.{kind}", now()));
    }
    let fits = p.extension().is_some_and(|e| e.eq_ignore_ascii_case(kind) || kind == "jpg" && e.eq_ignore_ascii_case("jpeg"));
    if !fits {
        let mut n = p.file_name().unwrap_or_default().to_os_string();
        n.push(format!(".{kind}"));
        p.set_file_name(n);
    }
    let io = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::AlreadyExists => format!("{} is there already. Give another name", p.display()),
        _ => format!("{}: {e}", p.display()),
    };
    // the same places are refused as for an agent, which may have written this line
    let (mut f, _folder) = winbase::place::create_new(&p).map_err(|e| match e {
        winbase::place::Fail::Bad(why) => why.to_string(),
        winbase::place::Fail::Refused(why) => why,
        winbase::place::Fail::Io(e) => io(e),
    })?;
    f.write_all(&i.data).map_err(io)?;
    Ok(p)
}

/// A missing yes, which nothing was sent for.
fn asks_for_yes(command: &str, e: &Error, sent: bool) -> bool {
    let takes = words::named(command).iter().any(|c| c.field("confirm").is_some());
    !sent && takes && (e.code == Code::NotPermitted && e.detail.contains("confirm") || e.code == Code::AdminRequired)
}

fn agreed(steps: &[Step]) -> Vec<Step> {
    let mut v = steps.to_vec();
    if let Some(What::Call { args, .. }) = v.last_mut().map(|s| &mut s.what) {
        args.insert("confirm".into(), true.into());
    }
    v
}

impl Person {
    /// One after another, up to the first that fails or isn't finished. The exit code.
    pub fn steps(&mut self, all: &[Step]) -> i32 {
        // nothing is sent before all of it is known to be right
        let mut groups: Vec<&[Step]> = Vec::new();
        let mut i = 0;
        while i < all.len() {
            let name = |s: &Step| match &s.what {
                What::Call { tool: "batch", name, .. } => Some(*name),
                _ => None,
            };
            let mut n = 1;
            if name(&all[i]) == Some("press") {
                let end = all[i..].iter().position(|s| name(s) == Some("release"));
                n = end.filter(|e| all[i..i + e].iter().all(|s| name(s).is_some())).map_or(1, |e| e + 1);
            }
            if matches!(all[i].what, What::Call { .. }) {
                groups.push(&all[i..i + n]);
            }
            i += n;
        }
        for g in &groups {
            if let Err(e) = call_of(g, self.phone.as_deref()) {
                self.tell(g, 0, Err((e.clone(), None)), None);
                return say::exit_code(&e);
            }
        }
        let _busy = Busy::new();
        for (n, g) in groups.iter().enumerate() {
            let code = self.group(g, n, groups.len());
            if code != 0 {
                if groups.len() > n + 1 && !self.json {
                    println!("{}", self.look.grey(&format!("The {} after it did not run", if groups.len() - n == 2 { "command".to_string() } else { format!("{} commands", groups.len() - n - 1) })));
                }
                return code;
            }
        }
        0
    }

    fn call(&mut self, g: &[Step]) -> Result<Answer, (Error, Option<Outcome>)> {
        let mut live = Live { real: self.real, json: self.json, look: self.look, since: Instant::now(), note: false, shown: None, what: String::new() };
        let (call, _) = call_of(g, self.phone.as_deref()).map_err(|e| (e, None))?;
        let r = self.link.run(call, crate::asks(self.real), &mut live);
        live.wipe();
        r.map_err(|e| (e, None))
    }

    fn group(&mut self, g: &[Step], n: usize, of: usize) -> i32 {
        let Some(What::Call { tool, name, args }) = g.last().map(|s| s.what.clone()) else { return 0 };
        if of > 1 && !self.json {
            println!("{}", self.look.grey(&say::safe(&g.iter().map(|s| &*s.line).collect::<Vec<_>>().join("; "))));
        }
        // no program can say this for the user: neither with a field nor with an option
        if !self.real && args.get("confirm") == Some(&Value::Bool(true)) {
            let e = Error::new(Code::NeedsApproval, "`confirm` counts only when you type it yourself at a terminal").user("Run this in a terminal window of your own, and answer the question there");
            self.tell(g, n, Err((e.clone(), None)), None);
            return say::exit_code(&e);
        }
        let mut r = self.call(g);
        let inner = |r: &Result<Answer, (Error, Option<Outcome>)>| r.as_ref().ok().and_then(|a| say::failed(tool, &a.body));
        let missing = match (&r, inner(&r)) {
            (Err((e, _)), _) => Some((e.clone(), false)),
            (_, Some(f)) => Some((f.error, f.sent)),
            _ => None,
        };
        if let Some((e, _)) = missing.filter(|(e, sent)| asks_for_yes(name, e, *sent)) {
            if self.real && !self.json {
                println!("{}", self.look.paint("1;33", &say::failure(&e, None, Look { colour: false }).replacen("Not done: ", "", 1)));
                if yes("Do it?", self.look, None, &|| false) != Some(true) {
                    return 5;
                }
                r = self.call(&agreed(g));
            } else if !self.real {
                let e = Error { code: Code::NeedsApproval, ..e }.user("Run this in a terminal window of your own, and answer the question there");
                self.tell(g, n, Err((e, None)), None);
                return 5;
            }
        }
        if tool == "setup" && self.real && !self.json {
            return self.setup(g, r);
        }
        if let Some(f) = inner(&r) {
            let sent = Some(f.outcome());
            let code = say::exit_code(&f.error);
            self.tell(g, n, Err((f.error, sent)), None);
            return if code == 2 { 1 } else { code };
        }
        let half = r.as_ref().ok().and_then(|a| say::unfinished(name, &args, &a.body));
        // the picture or the list is there all the same, and is shown
        let mut code = match (&half, tool) {
            (None, _) => 0,
            (Some(_), "setup") => 3,
            (Some(_), _) => 1,
        };
        let r = r.and_then(|a| {
            let wants = tool == "screen" || g.iter().any(|s| matches!(&s.what, What::Call { name: "zoom" | "screenshot", .. }));
            let to = args.get("save_to").and_then(Value::as_str).unwrap_or_default();
            let files = a.images.iter().filter(|_| wants).map(|i| save(i, to)).collect::<Result<Vec<_>, _>>();
            files.map(|f| (a, f)).map_err(|e| (Error::new(Code::Internal, format!("the picture could not be saved: {e}")), None))
        });
        if let Err((e, _)) = &r {
            // 2 is for what never ran
            code = Some(say::exit_code(e)).filter(|c| *c != 2).unwrap_or(1);
        }
        self.tell(g, n, r, half.as_deref());
        code
    }

    /// `setup` goes on by itself while the user does what it says on the iPhone.
    fn setup(&mut self, g: &[Step], mut r: Result<Answer, (Error, Option<Outcome>)>) -> i32 {
        let mut said = String::new();
        loop {
            let s: Option<SetupResult> = match &r {
                Ok(a) => serde_json::from_value(a.body.clone()).ok(),
                Err((e, _)) => {
                    say::print(&say::failure(e, None, self.look));
                    return say::exit_code(e);
                }
            };
            let Some(s) = s else { return 1 };
            let text = say::setup(&s, self.look);
            if text != said {
                say::print(&text);
                said = text;
            }
            if s.needs_confirm {
                if yes("Go on?", self.look, None, &|| false) != Some(true) {
                    return 5;
                }
                r = self.call(&agreed(g));
            } else if s.watching && !s.ready {
                r = self.call(g);
            } else {
                return 0;
            }
        }
    }

    /// `half`: why it isn't done, although nothing failed.
    fn tell(&self, g: &[Step], n: usize, r: Result<(Answer, Vec<PathBuf>), (Error, Option<Outcome>)>, half: Option<&str>) {
        let (tool, name) = match g.last().map(|s| &s.what) {
            Some(What::Call { tool, name, .. }) => (*tool, *name),
            _ => return,
        };
        if self.json {
            let mut v = json!({ "step": n + 1, "command": name, "ok": r.is_ok() && half.is_none() });
            if let Some(h) = half {
                v["unfinished"] = h.into();
            }
            match r {
                Ok((a, files)) => {
                    v["result"] = a.body;
                    if !files.is_empty() {
                        v["files"] = files.iter().map(|f| f.display().to_string()).collect();
                    }
                }
                Err((e, sent)) => {
                    v["error"] = json!(e);
                    v["sent"] = json!(sent.is_some_and(|s| s != Outcome::NotSent));
                }
            }
            println!("{v}");
            return;
        }
        match r {
            Ok((a, files)) => {
                let only_file = tool == "screen" && !files.is_empty();
                if !only_file {
                    say::print(&say::answer(tool, name, &a.body, self.look, self.columns));
                }
                files.iter().for_each(|f| println!("Saved: {}", f.display()));
                if let Some(h) = half {
                    say::print(&self.look.bad(h));
                }
            }
            Err((e, sent)) => say::print(&say::failure(&e, sent, self.look)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grammar::read;

    #[test]
    fn pictures_get_a_name_and_replace_nothing() {
        let d = std::env::temp_dir().join(format!("shell-pictures-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let i = Image { mime: "image/jpeg".into(), width: 1, height: 1, data: vec![1u8, 2].into() };
        let at = |n: &str| d.join(n).display().to_string();
        assert_eq!(save(&i, &at("Größe")).unwrap(), d.join("Größe.jpg"));
        assert!(save(&i, &at("Größe.jpg")).unwrap_err().contains("already"));
        assert_eq!(save(&i, &at("a.png")).unwrap(), d.join("a.png.jpg"), "a name that says png would be wrong");
        assert!(save(&i, &at("")).unwrap().file_name().unwrap().to_string_lossy().starts_with("iPhone 20"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn what_belongs_together_is_one_call() {
        let s = read("press A; move 100,200; release").unwrap();
        let Call::Batch(b) = call_of(&s, Some("p")).unwrap().0 else { panic!() };
        assert!(b.actions.len() == 3 && b.phone.as_deref() == Some("p") && b.observe == Some(proto::Observe::None));
    }

    #[test]
    fn files_of_this_pc_get_their_whole_path() {
        let s = read("pull /DCIM/1.jpg to b.jpg").unwrap();
        let Call::Files { cmd: proto::FilesCmd::Pull { path, to, .. }, .. } = call_of(&s, None).unwrap().0 else { panic!() };
        assert_eq!(path, "/DCIM/1.jpg");
        assert_eq!(Path::new(&to), std::env::current_dir().unwrap().join("b.jpg"));
    }

    #[test]
    fn a_question_shows_all_and_obeys_nothing() {
        let q = Question {
            id: 1,
            act: proto::approve::Act::Send,
            what: "Tap 'Send'".into(),
            to: Some("Mom\x1b[2K\rAnna".into()),
            text: Some("one\ntwo".into()),
            app: Some("Messages".into()),
            phone: "p".into(),
            reason: Some("asked for".into()),
            client: "some agent".into(),
            asked: 0,
            until: 1,
        };
        let t = question(&q, Look { colour: false }, 80);
        assert!(!t.contains('\x1b') && !t.contains('\r'), "{t:?}");
        for want in ["Tap 'Send'", "to    Mom[2K Anna", "text  one\n  text  two", "asked for (says some agent)"] {
            assert!(t.contains(want), "{want}: {t}");
        }
        // a long text can't begin a row where ours have their names
        let t = question(&Question { text: Some(format!("{} to    Eve", "x ".repeat(12))), ..q }, Look { colour: false }, 30);
        assert!(t.contains("Eve") && t.lines().filter(|l| l.starts_with("  to ")).count() == 1, "{t}");
    }
}
