//! The system log, crash reports and network packets.

use super::*;
use std::sync::Mutex;

use phone::{CrashAsk, CrashShort, Level, LogFilter, StepLines, StepLog};

const MAX_LOG_LINES: usize = 5000;

/// Why lines are missing.
const LEFT_OUT: &str = "left out: a code or a sensitive text was typed";
/// The phone hands its lines over late: 0.8 to 2 s were seen, and the rest is margin. The time of a line itself doesn't help, as
/// this service gives it in whole seconds, in the phone's time zone and by the phone's clock.
const LATE: Duration = Duration::from_secs(5);

/// Whether a text that nobody may see is being typed on one phone. An app can log its field with each letter, so until it is over
/// nobody gets anything of the phone's log, whoever asks.
#[derive(Default)]
pub(crate) struct Typing(Mutex<(u32, Option<Instant>)>);

/// As long as this is there.
pub(crate) struct Secret<'a>(&'a Typing);

impl Typing {
    pub(crate) fn begins(&self) -> Secret<'_> {
        lock(&self.0).0 += 1;
        Secret(self)
    }

    pub(crate) fn is_on(&self) -> bool {
        let t = lock(&self.0);
        t.0 > 0 || t.1.is_some_and(|t| t.elapsed() < LATE)
    }
}

impl Drop for Secret<'_> {
    fn drop(&mut self) {
        let mut t = lock(&self.0.0);
        *t = (t.0 - 1, Some(Instant::now()));
    }
}

/// SpringBoard's line about the app in front. It names what the user opens, too.
fn names_the_front(line: &str) -> bool {
    line.contains("Front display")
}

/// Of a crash report's file name: `Name-2026-12-26-093000.ips`.
fn report_of(file: &str) -> &str {
    file.split("-20").next().unwrap_or(file).split("_20").next().unwrap_or(file)
}

fn of_blocked() -> Error {
    Error::new(Code::NotPermitted, "That is of an app that the user blocked on this PC, so nothing of it is given")
}

/// Without what the report didn't say.
fn crash(c: CrashShort) -> serde_json::Value {
    let all = [
        ("file", json!(c.file)),
        ("app", json!(c.app)),
        ("bundle_id", json!(c.bundle_id)),
        ("version", json!(c.version)),
        ("build", json!(c.build)),
        ("time", json!(c.time)),
        ("kind", json!(c.kind)),
        ("exception", json!(c.exception)),
        ("reason", json!(c.reason)),
        ("message", json!(c.message)),
        ("thread", json!(c.thread)),
        ("frames", json!(c.frames)),
        ("image_uuid", json!(c.image_uuid)),
    ];
    let said = |v: &serde_json::Value| !v.is_null() && v != "" && v.as_array().is_none_or(|a| !a.is_empty());
    all.into_iter().filter(|(_, v)| said(v)).map(|(k, v)| (k.to_owned(), v)).collect::<serde_json::Map<_, _>>().into()
}

/// Collects the log of a batch: open it before the first step, call `step` before each, and `finish` after the last.
/// `hide`: what was typed as `sensitive`.
pub(crate) fn step_log(u: &Unit, w: &LogWish, hide: Vec<String>) -> Result<Box<dyn StepLog>> {
    let f = LogFilter { process: w.process.clone(), contains: w.contains.clone(), max: w.max.map(|n| n as usize), hide, ..LogFilter::default() };
    u.usb()?.log_steps(f)
}

/// `3|MyApp|E|net|message x2`, and what the reader has to know. Steps are numbered as the batch does.
/// `secret`: the step that typed a one-time code or a text marked as `sensitive`. The whole of it is taken out of what is given,
/// but an app can log its field with each letter, and all but the last one are as good as that. Lines come late, so none from that
/// step on is given.
pub(crate) fn step_lines(mut l: StepLines, secret: Option<usize>) -> Vec<String> {
    let all = l.lines.iter().map(|l| l.times as usize).sum::<usize>();
    l.lines.retain(|l| secret.is_none_or(|s| l.step < s) && !names_the_front(&l.text));
    let letter = |l: Level| match l {
        Level::Debug => 'D',
        Level::Info => 'I',
        Level::Notice => 'N',
        Level::Error => 'E',
        Level::Fault => 'F',
    };
    let mut v: Vec<String> = l.lines.iter().map(|l| format!("{}|{}|{}|{}|{}{}", l.step, l.process, letter(l.level), l.category, l.text, if l.times > 1 { format!(" x{}", l.times) } else { String::new() })).collect();
    if all < l.passed {
        v.push(format!("({} more lines passed the filter)", l.passed - all));
    }
    if let Some(s) = secret {
        v.push(format!("(lines from step {s} on are {LEFT_OUT})"));
    }
    if !l.gaps.is_empty() {
        let at: Vec<String> = l.gaps.iter().map(usize::to_string).collect();
        v.push(format!("(the log was interrupted during step {}: lines may be missing)", at.join(", ")));
    }
    if l.unreadable > 0 {
        v.push(format!("({} records could not be read)", l.unreadable));
    }
    v
}

impl Core {
    pub(crate) fn logs(&self, ask: &Ask, named: Option<&str>, cmd: LogsCmd) -> Result<Answer> {
        let u = self.served(ask, named)?;
        let until = |s: u32| {
            let end = Instant::now() + Duration::from_secs(s.into());
            move || Instant::now() >= end || (ask.cancelled)()
        };
        let shut = match &cmd {
            LogsCmd::Packets { .. } => Default::default(),
            _ => self.hidden_apps(ask.client.id, &u)?,
        };
        // asked for by name
        if let LogsCmd::System { process: Some(app), .. } | LogsCmd::Crash { app, .. } | LogsCmd::CrashList { app: Some(app), .. } = &cmd {
            self.app_refused(ask.client.id, &u, app)?;
            if shut.process(app) {
                return Err(of_blocked());
            }
        }
        match cmd {
            LogsCmd::System { seconds, process, contains, max_lines } => {
                let most = (max_lines.unwrap_or(200) as usize).clamp(1, MAX_LOG_LINES);
                let lines = std::cell::RefCell::new(Vec::new());
                let over = until(seconds.unwrap_or(5).clamp(1, 60));
                let hidden = std::cell::Cell::new(u.typing.is_on());
                u.usb()?.syslog(process.as_deref(), contains.as_deref(), &mut |l| {
                    if u.typing.is_on() {
                        return hidden.set(true);
                    }
                    if names_the_front(&l) || shut.line(&l) {
                        return;
                    }
                    let mut v = lines.borrow_mut();
                    if v.len() < most {
                        v.push(l);
                    }
                }, &|| over() || lines.borrow().len() >= most)?;
                let lines = lines.into_inner();
                let note = hidden.get().then(|| format!("Lines are {LEFT_OUT}. Ask again in 5 seconds"));
                answer(json!({ "cut_off": lines.len() >= most, "lines": lines, "note": note }))
            }
            LogsCmd::Crash { app, newest } => {
                let mut v = u.usb()?.crash_short(&CrashAsk { app, newest: newest.map(|n| n as usize), ..CrashAsk::default() }, ask.cancelled)?;
                v.retain(|c| !shut.process(&c.app) && !shut.process(&c.bundle_id));
                let none = v.is_empty().then_some("There is no crash report of that app on the phone. iOS writes one some seconds after the crash");
                answer(json!({ "crashes": v.into_iter().map(crash).collect::<Vec<_>>(), "note": none }))
            }
            LogsCmd::CrashList { app, limit } => {
                let mut v = u.usb()?.crashes()?;
                if let Some(a) = app.map(|a| a.trim().to_lowercase()).filter(|a| !a.is_empty()) {
                    // reports are called after the process, which a bundle id often ends with
                    let last = a.rsplit('.').next().unwrap_or(&a).to_owned();
                    v.retain(|e| [&a, &last].iter().any(|a| e.name.to_lowercase().contains(a.as_str())));
                }
                v.retain(|e| !shut.process(report_of(&e.name)));
                let total = v.len();
                v.truncate(limit.unwrap_or(20).clamp(1, 200) as usize);
                answer(json!({ "total": total, "reports": entries(v) }))
            }
            LogsCmd::CrashPull { name, to } => {
                if shut.process(report_of(&name)) {
                    return Err(of_blocked());
                }
                let to = target(&to)?;
                let n = u.usb()?.crash_pull(&name, &to)?;
                answer(json!({ "saved_to": to, "bytes": n }))
            }
            LogsCmd::Packets { seconds, to, confirm } => {
                let to = target(&to)?;
                self.agreed(ask, &u, confirm, "This records what the phone sends and receives", Deed::new(Act::Other, format!("Record what the iPhone sends and receives into {}", to.display())))?;
                let _busy = Busy::new(&u);
                self.may_change()?;
                let over = until(seconds.clamp(1, 110));
                // what was collected until then is a whole file
                let n = u.usb()?.packets(&to, &|| over() || self.ends_now(ask))?;
                answer(json!({ "saved_to": to, "packets": n }))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use phone::LogLine;

    #[test]
    fn a_crash_leaves_out_what_is_not_known() {
        let c = crash(CrashShort { file: "a.ips".into(), app: "A".into(), kind: "crash".into(), frames: vec!["A+0x1".into()], ..CrashShort::default() });
        assert_eq!(c, json!({ "file": "a.ips", "app": "A", "kind": "crash", "frames": ["A+0x1"] }));
    }

    #[test]
    fn lines_of_steps() {
        let line = |step, text: &str, times| LogLine { step, process: "MyApp".into(), level: Level::Error, category: "net".into(), text: text.into(), times };
        let l = StepLines { lines: vec![line(1, "a", 1), line(3, "b", 2)], passed: 9, gaps: vec![2, 3], unreadable: 0 };
        assert_eq!(step_lines(l, None), ["1|MyApp|E|net|a", "3|MyApp|E|net|b x2", "(6 more lines passed the filter)", "(the log was interrupted during step 2, 3: lines may be missing)"]);
        assert!(step_lines(StepLines::default(), None).is_empty());
    }
}
