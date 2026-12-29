//! A crash report in a few lines. Since iOS 15 a report is one line of JSON about it, then the report itself as JSON.
//! Apple documents both, and calls the description partly out of date, so every key may be missing.

use std::time::{Duration, Instant};

use phone::{CrashAsk, CrashShort};
use proto::Result;
use serde_json::Value;

use crate::error::*;
use crate::steps::tidy;
use crate::Phone;

/// Enough for the first line of any report seen.
const FIRST: usize = 16 << 10;
/// Reports of memory trouble and stackshots get to 50 MB.
const MOST: usize = 8 << 20;
/// Reports whose first line is read. More than these only costs time: the newest come first.
const LOOKS: usize = 60;
const FRAMES: usize = 6;

struct Head {
    app: String,
    bundle_id: String,
    version: String,
    build: String,
    bug: String,
    time: String,
    /// Seconds since 1970.
    at: Option<i64>,
}

fn string(v: &Value, k: &str) -> String {
    match v.get(k) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// `2026-12-27 19:40:11.00 +0100`
fn seconds(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_str(s.trim(), "%Y-%m-%d %H:%M:%S%.f %z").ok().map(|t| t.timestamp())
}

fn first_line(b: &[u8]) -> &[u8] {
    b.split(|c| *c == b'\n').next().unwrap_or(b)
}

fn head(b: &[u8]) -> Option<Head> {
    let v: Value = serde_json::from_slice(first_line(b)).ok()?;
    v.as_object()?;
    let time = string(&v, "timestamp");
    Some(Head {
        app: Some(string(&v, "app_name")).filter(|s| !s.is_empty()).unwrap_or_else(|| string(&v, "name")),
        bundle_id: string(&v, "bundleID"),
        version: string(&v, "app_version"),
        build: string(&v, "build_version"),
        bug: string(&v, "bug_type"),
        at: seconds(&time),
        time,
    })
}

/// 309 is the only kind that is taken apart. The others are named as far as they are known.
fn kind(bug: &str) -> String {
    match bug {
        "309" => "crash",
        "109" => "crash, in the form before iOS 15",
        "298" => "memory (iOS ended apps to get some)",
        "288" => "stackshot",
        "210" => "the whole phone restarted",
        "228" | "298.1" => "hang",
        "" => "unknown",
        other => return format!("type {other}"),
    }
    .into()
}

fn hex(v: Option<&Value>) -> Option<String> {
    let n = v?.as_u64()?;
    let known = match n {
        0x8bad_f00d => " (took too long to start, stop or come back)",
        0xdead_10cc => " (kept a file or database locked in the background)",
        0xbaad_ca11 => " (did not report a call it was woken for)",
        0xc00_010ff => " (the phone was too hot)",
        0xdead_fa11 => " (force quit)",
        _ => "",
    };
    Some(format!("0x{n:x}{known}"))
}

fn join(v: &[&str]) -> String {
    v.iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" ")
}

/// The body of a 309 report.
fn fill(c: &mut CrashShort, v: &Value) {
    let text = |v: Option<&Value>, k: &str| v.map(|v| string(v, k)).unwrap_or_default();
    let exc = v.get("exception");
    c.exception = tidy(&join(&[&text(exc, "type"), &text(exc, "signal"), &text(exc, "subtype")]), &[]);
    let end = v.get("termination");
    // of a plain signal it only says the same once more
    if end.is_some_and(|e| string(e, "namespace") != "SIGNAL") {
        c.reason = tidy(&join(&[&text(end, "namespace"), &hex(end.and_then(|e| e.get("code"))).unwrap_or_default()]), &[]);
    }
    // every abort says the first of these, and only some say more
    let said = v.get("asi").and_then(Value::as_object).and_then(|o| {
        let all: Vec<&str> = o.values().filter_map(Value::as_array).flatten().filter_map(Value::as_str).collect();
        all.iter().find(|s| !s.starts_with("abort()")).or(all.first()).copied()
    });
    let exception = v.get("exceptionReason").map(|r| string(r, "composed_message")).filter(|s| !s.is_empty());
    c.message = exception.or_else(|| said.map(str::to_owned)).map(|s| tidy(&s, &[])).unwrap_or_default();

    let images = v.get("usedImages").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let process = string(v, "procName");
    let own = |i: &Value| {
        let (name, path) = (string(i, "name"), string(i, "path"));
        // the app and what it brought along, but not Apple's libraries nor Swift's in the same folder
        !process.is_empty() && name == process || path.contains(".app/") && !path.starts_with("/System/") && !name.starts_with("libswift")
    };
    let thread = v.get("faultingThread").and_then(Value::as_u64);
    c.thread = thread.and_then(|t| u32::try_from(t).ok());
    // of an uncaught exception the thread shows only its end, and this shows where it came from
    let frames = [
        v.get("lastExceptionBacktrace"),
        thread.and_then(|t| v.get("threads")?.get(usize::try_from(t).ok()?)?.get("frames")),
    ];
    for list in frames.into_iter().flatten().filter_map(Value::as_array) {
        for f in list {
            let Some(i) = f.get("imageIndex").and_then(Value::as_u64).and_then(|i| images.get(usize::try_from(i).ok()?)).filter(|i| own(i)) else { continue };
            if c.image_uuid.is_empty() {
                c.image_uuid = string(i, "uuid");
            }
            let name = string(i, "name");
            let offset = |k: &str| f.get(k).and_then(Value::as_u64);
            let line = match string(f, "symbol") {
                s if s.is_empty() => format!("{name}+0x{:x}", offset("imageOffset").unwrap_or(0)),
                s => format!("{name} {}+{}", tidy(&s, &[]), offset("symbolLocation").unwrap_or(0)),
            };
            c.frames.push(line);
            if c.frames.len() == FRAMES {
                return;
            }
        }
        if !c.frames.is_empty() {
            return;
        }
    }
}

/// `whole`: this is all of the file.
fn short(file: &str, b: &[u8], whole: bool) -> Option<CrashShort> {
    let h = head(b)?;
    let mut c = CrashShort { file: file.into(), kind: kind(&h.bug), app: h.app, bundle_id: h.bundle_id, version: h.version, build: h.build, time: h.time, ..CrashShort::default() };
    if h.bug == "309" {
        let body = b.get(first_line(b).len() + 1..).unwrap_or(&[]);
        match serde_json::from_slice::<Value>(body) {
            Ok(v) if whole => fill(&mut c, &v),
            _ => c.kind = "crash, but its report could not be read".into(),
        }
    }
    Some(c)
}

impl Head {
    fn is_of(&self, app: &str) -> bool {
        [&self.app, &self.bundle_id].iter().any(|n| !n.is_empty() && n.eq_ignore_ascii_case(app))
    }
}

/// `MyApp-2026-12-27-194011.ips` may be about `MyApp`. The first line decides; this only sets the order of looking.
fn hints(file: &str, app: &str) -> bool {
    let f = file.rsplit('/').next().unwrap_or(file).to_lowercase();
    let last = app.rsplit('.').next().unwrap_or(app).to_lowercase();
    f.starts_with(&last) || f.starts_with(&app.to_lowercase())
}

impl Phone {
    pub(crate) async fn crashes_of(&self, ask: &CrashAsk, stop: &dyn Fn() -> bool) -> Result<Vec<CrashShort>> {
        let app = ask.app.trim();
        if app.is_empty() {
            return Err(bad("Say which app: crash reports of others are none of this question's business."));
        }
        let end = Instant::now() + ask.wait.min(Duration::from_secs(60));
        loop {
            let v = self.look_for_crashes(app, ask).await?;
            if !v.is_empty() || Instant::now() >= end || stop() {
                return Ok(v);
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }

    async fn look_for_crashes(&self, app: &str, ask: &CrashAsk) -> Result<Vec<CrashShort>> {
        let mut files = self.crash_list().await?;
        // written at the crash or later, so an older file can't be about a newer crash. A file without a date may be
        files.retain(|(n, s)| n.contains(".ips") && ask.since.is_none_or(|t| s.modified.is_none_or(|m| m.div_euclid(1_000_000_000) >= t)));
        files.sort_by_key(|(n, _)| !hints(n, app));
        files.truncate(LOOKS);
        let most = ask.newest.unwrap_or(1).clamp(1, 10);
        self.link
            .again(async || {
                let mut a = self.crash_files().await?;
                let mut fit = Vec::new();
                for (n, s) in &files {
                    let path = format!("/{n}");
                    let start = match a.read_start(&path, FIRST).await {
                        Ok(b) => b,
                        // gone since, or not to be read: not worth losing the others
                        Err(Fail::Final(_)) => continue,
                        Err(e) => return Err(e),
                    };
                    let Some(h) = head(&start).filter(|h| h.is_of(app)) else { continue };
                    if ask.since.is_some_and(|t| h.at.is_none_or(|at| at < t)) {
                        continue;
                    }
                    fit.push((h.at.or(s.modified.map(|m| m.div_euclid(1_000_000_000))), n, path, s.size));
                }
                fit.sort_by_key(|f| std::cmp::Reverse(f.0));
                let mut out = Vec::new();
                for (_, n, path, size) in fit.into_iter().take(most) {
                    let b = a.read_start(&path, MOST).await?;
                    out.extend(short(n, &b, b.len() as u64 == size));
                }
                Ok(out)
            })
            .await
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::fuzz::{bytes, Rng};

    const HEAD: &str = r#"{"app_name":"MyApp","timestamp":"2026-12-27 19:40:11.00 +0100","app_version":"1.4","build_version":"52","bug_type":"309","bundleID":"com.x.myapp","os_version":"iPhone OS 26.4.2","name":"MyApp"}"#;
    const BODY: &str = r#"{
      "procName":"MyApp","exception":{"type":"EXC_CRASH","signal":"SIGABRT","codes":"0x0, 0x0"},
      "termination":{"namespace":"SIGNAL","code":6},
      "asi":{"libsystem_c.dylib":["abort() called"],"CoreFoundation":["index 3 beyond bounds [0 .. 2] for jo@example.com"]},
      "faultingThread":0,
      "threads":[{"frames":[{"imageIndex":1,"imageOffset":5},{"imageIndex":0,"imageOffset":107200}]}],
      "lastExceptionBacktrace":[{"imageIndex":1,"imageOffset":9,"symbol":"__exceptionPreprocess"},{"imageIndex":0,"imageOffset":4096,"symbol":"load(_:)","symbolLocation":12},{"imageIndex":0,"imageOffset":107200},{"imageIndex":99,"imageOffset":1}],
      "usedImages":[{"name":"MyApp","path":"/private/var/containers/Bundle/Application/X/MyApp.app/MyApp","uuid":"u-1"},{"name":"CoreFoundation","path":"/System/Library/Frameworks/CoreFoundation","uuid":"u-2"}]}"#;

    #[test]
    fn a_crash() {
        let c = short("MyApp-1.ips", format!("{HEAD}\n{BODY}").as_bytes(), true).unwrap();
        assert_eq!((&*c.app, &*c.bundle_id, &*c.version, &*c.build, &*c.kind), ("MyApp", "com.x.myapp", "1.4", "52", "crash"));
        assert_eq!((&*c.exception, &*c.reason, c.thread, &*c.image_uuid), ("EXC_CRASH SIGABRT", "", Some(0), "u-1"));
        assert_eq!(c.frames, ["MyApp load(_:)+12", "MyApp+0x1a2c0"]);
        assert!(!c.message.contains('@'));
        // no exception was thrown: the thread's own frames
        let c = short("x", format!("{HEAD}\n{}", BODY.replace("lastExceptionBacktrace", "other")).as_bytes(), true).unwrap();
        assert_eq!(c.frames, ["MyApp+0x1a2c0"]);
        let c = short("x", format!("{HEAD}\n{}", BODY.replace(r#""SIGNAL","code":6"#, r#""SPRINGBOARD","code":2343432205"#)).as_bytes(), true).unwrap();
        assert!(c.reason.starts_with("SPRINGBOARD 0x8badf00d (took too long"), "{}", c.reason);
    }

    #[test]
    fn other_kinds_and_cut_reports() {
        let c = short("x", HEAD.replace("309", "298").as_bytes(), true).unwrap();
        assert!(c.kind.starts_with("memory") && c.frames.is_empty());
        assert_eq!(short("x", HEAD.replace("309", "777").as_bytes(), true).unwrap().kind, "type 777");
        assert!(short("x", b"Incident Identifier: 1\n", true).is_none());
        let all = format!("{HEAD}\n{BODY}");
        for i in 0..all.len() {
            let c = short("x", &all.as_bytes()[..i], true);
            assert!(c.is_none_or(|c| c.frames.is_empty() && c.kind.contains("could not be read")), "{i}");
        }
        assert!(short("x", all.as_bytes(), false).unwrap().kind.contains("could not be read"));
    }

    #[test]
    fn random_reports() {
        let mut r = Rng(14);
        let good = format!("{HEAD}\n{BODY}").into_bytes();
        for i in 0..10_000 {
            let mut b = good.clone();
            for _ in 0..3 {
                let at = r.next() as usize % b.len();
                b[at] = b"0{}[]\",9:"[r.next() as usize % 9];
            }
            if i % 5 == 0 {
                b = bytes(&mut r, 200);
            }
            short("x", &b, true);
        }
    }

    #[test]
    fn times_and_names() {
        assert_eq!(seconds("2026-12-27 19:40:11.00 +0100"), Some(1_798_396_811));
        assert_eq!(seconds("2026-12-27 19:40:11 +0000"), Some(1_798_400_411));
        assert_eq!(seconds("yesterday"), None);
        let h = head(HEAD.as_bytes()).unwrap();
        assert!(h.is_of("myapp") && h.is_of("com.x.MyApp") && !h.is_of("com.x") && !h.is_of("My"));
        assert!(hints("Retired/MyApp-2026.ips", "com.x.myapp") && !hints("Other-1.ips", "com.x.myapp"));
    }
}
