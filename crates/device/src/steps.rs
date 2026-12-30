//! The log of a few steps: only lines that pass the filter are kept, and private-looking parts of them are cut out.

use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use phone::{Level, LogFilter, LogLine, StepLines};
use proto::{Error, Result};
use tokio::sync::watch;

use crate::error::*;
use crate::link::{quiet, runtime, Link};
use crate::trace::{parse, processes, Feed, Parsed, Record};

const LINES: usize = 40;
const LONG: usize = 200;
const OPENS: Duration = Duration::from_secs(12);
/// After the last step: until nothing passed for the first of these, but no longer than the second.
const CALM: Duration = Duration::from_millis(300);
const LATE: Duration = Duration::from_millis(1500);
/// A process that ended leaves a silent stream. After this long, look whether it runs under another id.
const SILENT: Duration = Duration::from_secs(2);

#[derive(Default)]
struct State {
    step: usize,
    out: StepLines,
    last: Option<Instant>,
    open: bool,
    failed: Option<Error>,
}

struct Shared {
    f: LogFilter,
    state: Mutex<State>,
    news: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn take(&self, r: &Record) {
        let f = &self.f;
        let of = f.process.as_ref().is_none_or(|p| r.process.eq_ignore_ascii_case(p));
        if r.level < f.least || !of || !f.contains.as_ref().is_none_or(|c| r.message.to_lowercase().contains(c)) {
            return;
        }
        let text = tidy(&r.message, &f.hide);
        let mut s = self.lock();
        s.last = Some(Instant::now());
        let step = s.step;
        s.out.passed += 1;
        if let Some(l) = s.out.lines.last_mut().filter(|l| l.step == step && l.level == r.level && l.text == text && *l.process == r.process) {
            l.times += 1;
        } else if s.out.lines.len() < f.max.unwrap_or(LINES).clamp(1, LINES) {
            s.out.lines.push(LogLine { step, process: tidy(&r.process, &[]), level: r.level, category: tidy(&r.category, &[]), text, times: 1 });
        }
    }

    fn gap(&self) {
        let mut s = self.lock();
        let step = s.step;
        if s.out.gaps.last() != Some(&step) {
            s.out.gaps.push(step);
        }
    }
}

pub(crate) struct Steps {
    sh: Arc<Shared>,
    _stop: watch::Sender<()>,
}

impl Steps {
    pub fn open(link: Arc<Link>, mut f: LogFilter) -> Result<Steps> {
        let some = |s: &mut Option<String>| *s = s.take().map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
        some(&mut f.process);
        some(&mut f.contains);
        if f.process.is_none() && f.contains.is_none() {
            return Err(bad("The log needs a filter: give `process` or `contains`. It has lines of every app on the iPhone."));
        }
        f.contains = f.contains.map(|c| c.to_lowercase());
        // a single letter to hide would take every text apart
        f.hide.retain(|h| h.chars().count() > 2);
        let sh = Arc::new(Shared { f, state: Mutex::default(), news: Condvar::new() });
        let (stop, stopped) = watch::channel(());
        let s = sh.clone();
        std::thread::Builder::new()
            .name("step-log".into())
            .spawn(move || runtime().block_on(quiet(follow(link, s, stopped))))
            .map_err(|_| error(proto::Code::Internal, "Could not start reading the iPhone's log."))?;
        let steps = Steps { sh, _stop: stop };
        let end = Instant::now() + OPENS;
        let mut g = steps.sh.lock();
        while !g.open && g.failed.is_none() && Instant::now() < end {
            g = steps.sh.news.wait_timeout(g, Duration::from_millis(100)).unwrap_or_else(|e| e.into_inner()).0;
        }
        let (open, failed) = (g.open, g.failed.take());
        drop(g);
        match failed {
            Some(e) => Err(e),
            None if open => Ok(steps),
            None => Err(timed_out().error()),
        }
    }
}

/// The one process the phone can filter by. None: it doesn't run, or several have the name, so the PC has to.
async fn only(link: &Link, name: Option<&str>) -> std::result::Result<Option<u32>, Fail> {
    let Some(name) = name else { return Ok(None) };
    let mut v = processes(link).await?.into_iter().filter(|p| p.name.eq_ignore_ascii_case(name));
    Ok(v.next().filter(|_| v.next().is_none()).map(|p| p.pid))
}

async fn follow(link: Arc<Link>, sh: Arc<Shared>, mut stop: watch::Receiver<()>) {
    loop {
        let r = tokio::select! {
            r = stream(&link, &sh) => r,
            _ = stop.changed() => return,
        };
        {
            let mut s = sh.lock();
            if !s.open {
                s.failed = Some(r.err().map_or_else(|| timed_out().error(), Fail::error));
                sh.news.notify_all();
                return;
            }
        }
        // said, and gone on with: the steps themselves don't need the log
        sh.gap();
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_millis(200)) => {}
            _ = stop.changed() => return,
        }
    }
}

async fn stream(link: &Link, sh: &Shared) -> std::result::Result<(), Fail> {
    let name = sh.f.process.as_deref();
    let pid = only(link, name).await?;
    let mut feed = Feed::open(link, pid, sh.f.least < Level::Notice).await?;
    {
        let mut s = sh.lock();
        if s.open {
            // what came between the two streams is lost, also when a step changed meanwhile
            drop(s);
            sh.gap();
        } else {
            s.open = true;
            sh.news.notify_all();
        }
    }
    loop {
        match tokio::time::timeout(SILENT, feed.next()).await {
            Ok(Some(b)) => match parse(&b) {
                Parsed::Log(r) => sh.take(&r),
                Parsed::Bad => sh.lock().out.unreadable += 1,
                Parsed::Other => {}
            },
            Ok(None) => return Ok(()),
            Err(_) => {
                if pid.is_some() && only(link, name).await? != pid {
                    return Ok(());
                }
            }
        }
    }
}

impl phone::StepLog for Steps {
    fn step(&self, n: usize) {
        self.sh.lock().step = n;
    }

    fn finish(self: Box<Self>) -> StepLines {
        let start = Instant::now();
        loop {
            std::thread::sleep(Duration::from_millis(20));
            let mut s = self.sh.lock();
            let since = s.last.map_or(start, |l| l.max(start));
            if since.elapsed() >= CALM || start.elapsed() >= LATE {
                return std::mem::take(&mut s.out);
            }
        }
    }
}

/// One line without what looks like an address, a number or a key, at most 200 characters long.
pub(crate) fn tidy(s: &str, hide: &[String]) -> String {
    let mut s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    for h in hide {
        s = s.replace(h.as_str(), "[hidden]");
    }
    let inside = |c: char| c.is_ascii_alphanumeric() || "._%+-@:/?&=#~".contains(c);
    let mut out = String::with_capacity(s.len());
    let mut rest = s.as_str();
    while let Some(c) = rest.chars().next() {
        let n = if inside(c) { rest.find(|c| !inside(c)).unwrap_or(rest.len()) } else { c.len_utf8() };
        let (word, r) = rest.split_at(n);
        if n > 1 { token(word, &mut out) } else { out.push_str(word) }
        rest = r;
    }
    if out.chars().count() > LONG {
        out = out.chars().take(LONG - 1).chain(['\u{2026}']).collect();
    }
    out
}

fn token(w: &str, out: &mut String) {
    if let Some((scheme, r)) = w.split_once("://") {
        let end = r.find(['?', '#']).unwrap_or(r.len());
        let (host, path) = r[..end].split_at(r[..end].find('/').unwrap_or(end));
        out.push_str(scheme);
        out.push_str("://");
        // a name and password may stand before the host
        out.push_str(host.rsplit('@').next().unwrap_or(host));
        path.split_inclusive('/').for_each(|p| piece(p, out));
        if end < r.len() {
            out.push_str("?[cut]");
        }
        return;
    }
    if w.split_once('@').is_some_and(|(a, b)| !a.is_empty() && b.contains('.')) {
        out.push_str("[mail]");
        return;
    }
    w.split_inclusive(['/', ':', '=', '&', '?', '#', '@', '~', '%']).for_each(|p| piece(p, out));
}

/// Without separators, but for one at the end.
fn piece(p: &str, out: &mut String) {
    let body = p.trim_end_matches(['/', ':', '=', '&', '?', '#', '@', '~', '%']);
    let digits = body.bytes().filter(u8::is_ascii_digit).count();
    let letters = |f: fn(&u8) -> bool| body.bytes().any(|b| f(&b));
    let hex = body.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-');
    let run = body.split(|c: char| !c.is_ascii_digit()).map(str::len).max().unwrap_or(0);
    // phone and card numbers come in groups
    let number = digits >= 7 && body.bytes().all(|b| b.is_ascii_digit() || b"-.+".contains(&b));
    if hex && digits > 0 && body.len() >= 16 {
        out.push_str("[id]");
    } else if number || run >= 7 {
        out.push_str("[number]");
    } else if body.len() >= 24 && digits > 0 && letters(u8::is_ascii_uppercase) && letters(u8::is_ascii_lowercase) && !body.contains('.') {
        out.push_str("[key]");
    } else {
        out.push_str(body);
    }
    out.push_str(&p[body.len()..]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fuzz::{bytes, Rng};

    #[test]
    fn private_parts_are_cut_out() {
        for (a, b) in [
            ("loaded 12 rows in 3.25 s", "loaded 12 rows in 3.25 s"),
            ("GET https://api.example.com/v1/users/1234567?token=abc&x=1 done", "GET https://api.example.com/v1/users/[number]?[cut] done"),
            ("open ftp://bob:pw@host.example/dir/", "open ftp://host.example/dir/"),
            ("mail from jo.doe+x@example.com, ok", "mail from [mail], ok"),
            ("call +49-170-1234567 now", "call [number] now"),
            ("id 5F2C8D1A-1111-2222-3333-444455556666!", "id [id]!"),
            ("sha 0123456789abcdef0123", "sha [id]"),
            ("Bearer=eyJhbGciOiJIUzI1NiIsInR5cCI6", "Bearer=[key]"),
            ("two\n lines\tand  spaces", "two lines and spaces"),
            ("typed hunter22 here", "typed [hidden] here"),
            ("caf\u{e9} \u{1f600} fine", "caf\u{e9} \u{1f600} fine"),
            ("index 3 beyond bounds [0 .. 2]", "index 3 beyond bounds [0 .. 2]"),
            ("UITableViewControllerWrapperView", "UITableViewControllerWrapperView"),
        ] {
            assert_eq!(tidy(a, &["hunter22".into()]), b);
        }
        let long = tidy(&"\u{e9}x ".repeat(500), &[]);
        assert!(long.chars().count() == LONG && long.ends_with('\u{2026}'));
    }

    #[test]
    fn random_text() {
        let mut r = Rng(13);
        for _ in 0..20_000 {
            let s = String::from_utf8_lossy(&bytes(&mut r, 300)).into_owned();
            assert!(tidy(&s, &[]).chars().count() <= LONG);
        }
    }

    #[test]
    fn folding_limits_and_steps() {
        let sh = Shared { f: LogFilter { process: Some("myapp".into()), max: Some(3), ..LogFilter::default() }, state: Mutex::default(), news: Condvar::new() };
        let r = |process: &'static str, level, message: &'static str| Record { pid: 1, at: 0, level, process: process.into(), category: "".into(), message: message.into() };
        sh.take(&r("MyApp", Level::Notice, "a"));
        sh.take(&r("MyApp", Level::Notice, "a"));
        sh.take(&r("Other", Level::Fault, "secret"));
        sh.take(&r("MyApp", Level::Debug, "small"));
        sh.lock().step = 2;
        sh.gap();
        sh.gap();
        for m in ["a", "b", "c", "d"] {
            sh.take(&r("MyApp", Level::Error, m));
        }
        let o = std::mem::take(&mut sh.lock().out);
        assert_eq!(o.lines.iter().map(|l| (l.step, &*l.text, l.times)).collect::<Vec<_>>(), [(0, "a", 2), (2, "a", 1), (2, "b", 1)]);
        assert_eq!((o.passed, o.gaps), (6, vec![2]));
    }
}
