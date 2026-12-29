//! The system log, crash reports and network packets.

use super::*;
use phone::{CrashAsk, CrashShort, Level, LogFilter, StepLines, StepLog};

const MAX_LOG_LINES: usize = 5000;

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
/// `hide`: what was typed as `sensitive`. For `log` of a batch, which nothing calls yet.
#[allow(dead_code)]
pub(crate) fn step_log(u: &Unit, w: &LogWish, hide: Vec<String>) -> Result<Box<dyn StepLog>> {
    let f = LogFilter { process: w.process.clone(), contains: w.contains.clone(), max: w.max.map(|n| n as usize), hide, ..LogFilter::default() };
    u.usb()?.log_steps(f)
}

/// `3|MyApp|E|net|message x2`, and what the reader has to know. Steps are numbered as the batch does.
#[allow(dead_code)]
pub(crate) fn step_lines(l: StepLines) -> Vec<String> {
    let letter = |l: Level| match l {
        Level::Debug => 'D',
        Level::Info => 'I',
        Level::Notice => 'N',
        Level::Error => 'E',
        Level::Fault => 'F',
    };
    let shown: usize = l.lines.iter().map(|l| l.times as usize).sum();
    let mut v: Vec<String> = l.lines.iter().map(|l| format!("{}|{}|{}|{}|{}{}", l.step, l.process, letter(l.level), l.category, l.text, if l.times > 1 { format!(" x{}", l.times) } else { String::new() })).collect();
    if shown < l.passed {
        v.push(format!("({} more lines passed the filter)", l.passed - shown));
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
        match cmd {
            LogsCmd::System { seconds, process, contains, max_lines } => {
                let most = (max_lines.unwrap_or(200) as usize).clamp(1, MAX_LOG_LINES);
                let lines = std::cell::RefCell::new(Vec::new());
                let over = until(seconds.unwrap_or(5).clamp(1, 60));
                u.usb()?.syslog(process.as_deref(), contains.as_deref(), &mut |l| {
                    let mut v = lines.borrow_mut();
                    if v.len() < most {
                        v.push(l);
                    }
                }, &|| over() || lines.borrow().len() >= most)?;
                let lines = lines.into_inner();
                answer(json!({ "cut_off": lines.len() >= most, "lines": lines }))
            }
            LogsCmd::Crash { app, newest } => {
                let v = u.usb()?.crash_short(&CrashAsk { app, newest: newest.map(|n| n as usize), ..CrashAsk::default() }, ask.cancelled)?;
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
                let total = v.len();
                v.truncate(limit.unwrap_or(20).clamp(1, 200) as usize);
                answer(json!({ "total": total, "reports": entries(v) }))
            }
            LogsCmd::CrashPull { name, to } => {
                let to = local(&to)?;
                let n = u.usb()?.crash_pull(&name, &to)?;
                answer(json!({ "saved_to": to, "bytes": n }))
            }
            LogsCmd::Packets { seconds, to, confirm } => {
                ask_first(confirm, "This records what the phone sends and receives")?;
                let _busy = Busy::new(&u);
                let to = local(&to)?;
                let n = u.usb()?.packets(&to, &until(seconds.clamp(1, 110)))?;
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
        assert_eq!(step_lines(l), ["1|MyApp|E|net|a", "3|MyApp|E|net|b x2", "(6 more lines passed the filter)", "(the log was interrupted during step 2, 3: lines may be missing)"]);
        assert!(step_lines(StepLines::default()).is_empty());
    }
}
