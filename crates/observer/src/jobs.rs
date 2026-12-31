//! Copies and installs that take longer than a client waits for an answer: they go on, and `jobs` tells how far they are.
//! They end with this process, so their names are on disk as long as they run: the next process says what was cut off.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use pipe::{Answer, Client};
use proto::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::clients::Here;
use crate::{Ask, lock};

/// How long the end of one is kept for somebody to ask.
const KEEP: Duration = Duration::from_secs(600);
/// Kept back from the time of a call.
const SPARE: Duration = Duration::from_millis(500);

#[derive(Default)]
struct State {
    percent: f64,
    end: Option<(Instant, Result<Value>)>,
}

struct Job {
    id: String,
    client: u64,
    name: String,
    what: String,
    began: Instant,
    state: Mutex<State>,
    news: Condvar,
}

impl Job {
    fn line(&self) -> String {
        let s = lock(&self.state);
        let how = match &s.end {
            None if s.percent > 0.0 => format!("{:.0}% after {} s", s.percent, self.began.elapsed().as_secs()),
            None => format!("running for {} s", self.began.elapsed().as_secs()),
            Some((_, Ok(v))) => format!("done: {v}"),
            Some((_, Err(e))) => format!("failed: {}", e.detail),
        };
        format!("{} {}: {how}", self.id, self.what)
    }
}

/// What the next process has to know of one that runs, or that was cut off and nobody asked for yet.
#[derive(Serialize, Deserialize)]
struct Left {
    id: String,
    client: String,
    what: String,
}

fn cut_off() -> Error {
    Error::new(Code::Cancelled, "cut off, because the background process of iphone-mcp ended while it ran. It is not known how far it came: check, and start it again if it is still wanted")
}

#[derive(Default)]
pub(crate) struct Jobs {
    all: Mutex<Vec<Arc<Job>>>,
    count: AtomicU64,
    file: Option<PathBuf>,
    pub(crate) here: Arc<Here>,
}

impl Jobs {
    pub(crate) fn new(file: Option<PathBuf>) -> Jobs {
        let left = file.as_ref().and_then(|f| std::fs::read(f).ok()).and_then(|b| serde_json::from_slice::<Vec<Left>>(&b).ok()).unwrap_or_default();
        // no number twice, or the end of a new one would pass for that of an old one
        let most = left.iter().filter_map(|l| l.id.trim_start_matches('j').parse().ok()).max().unwrap_or(0);
        let ended = |l: Left| Arc::new(Job { id: l.id, client: 0, name: l.client, what: l.what, began: Instant::now(), state: Mutex::new(State { percent: 0.0, end: Some((Instant::now(), Err(cut_off()))) }), news: Condvar::new() });
        Jobs { all: Mutex::new(left.into_iter().map(ended).collect()), count: AtomicU64::new(most), file, here: Arc::default() }
    }

    /// The process ends: whoever waits for one hears it now.
    pub(crate) fn cut(&self) {
        for j in lock(&self.all).iter() {
            lock(&j.state).end.get_or_insert_with(|| (Instant::now(), Err(cut_off())));
            j.news.notify_all();
        }
        // the file stays as it is, with their names
    }

    /// Those that run, and those that were cut off and not asked for.
    fn note(&self, all: &[Arc<Job>]) {
        let Some(f) = &self.file else { return };
        let open = |j: &&Arc<Job>| lock(&j.state).end.as_ref().is_none_or(|e| matches!(&e.1, Err(e) if e.code == Code::Cancelled));
        let left: Vec<Left> = all.iter().filter(open).map(|j| Left { id: j.id.clone(), client: j.name.clone(), what: j.what.clone() }).collect();
        let new = f.with_extension("new");
        let r = std::fs::write(&new, serde_json::to_vec(&left).unwrap_or_default()).and_then(|()| std::fs::rename(&new, f));
        if let Err(e) = r {
            tracing::warn!("the list of running copies can't be kept: {e}");
        }
    }

    /// Runs `work`, which is given a way to tell its percentage. The answer is its own if it is done in time, else where to
    /// ask for it. `what` is shown to the client: "Installing a.ipa".
    pub(crate) fn run(self: &Arc<Self>, ask: &Ask, what: String, work: impl FnOnce(&dyn Fn(f64)) -> Result<Value> + Send + 'static) -> Result<Answer> {
        let id = format!("j{}", self.count.fetch_add(1, Relaxed) + 1);
        let job = Arc::new(Job { id, client: ask.client.id, name: ask.client.name.clone(), what, began: Instant::now(), state: Mutex::default(), news: Condvar::new() });
        {
            let mut all = lock(&self.all);
            // what a process that is gone left behind waits until it is asked for
            all.retain(|j| j.client == 0 || lock(&j.state).end.as_ref().is_none_or(|e| e.0.elapsed() < KEEP));
            all.push(job.clone());
            self.note(&all);
        }
        let (j, me) = (job.clone(), self.clone());
        let spawned = std::thread::Builder::new().name("job".into()).spawn(move || {
            let tell = |p: f64| {
                lock(&j.state).percent = p;
                j.news.notify_all();
            };
            let r = pipe::guarded(|| work(&tell)).unwrap_or_else(|| Err(Error::new(Code::Internal, "It failed inside iphone-mcp")));
            lock(&j.state).end.get_or_insert((Instant::now(), r));
            me.note(&lock(&me.all));
            j.news.notify_all();
        });
        if let Err(e) = spawned {
            self.forget(&job);
            return Err(Error::new(Code::Internal, format!("It could not be started: {e}")));
        }
        self.wait(ask, &job)
    }

    fn wait(&self, ask: &Ask, job: &Arc<Job>) -> Result<Answer> {
        let mut told = -1.0;
        let mut s = lock(&job.state);
        loop {
            if let Some((_, r)) = &s.end {
                let r = r.clone();
                drop(s);
                // told here, so nobody has to ask
                self.forget(job);
                return r.map(|body| Answer { body, images: Vec::new() });
            }
            let percent = s.percent;
            if (ask.cancelled)() {
                return Err(Error::new(Code::Cancelled, format!("Nobody waits for it any more, but it can't be stopped half way and goes on as {}", job.id)));
            }
            if Instant::now() + SPARE >= ask.until {
                let note = format!("It takes longer than one call may, and goes on. `jobs` tells when it is done, as {}. Don't start it again", job.id);
                return Ok(Answer { body: json!({ "job": job.id, "running": true, "percent": percent.round() as u32, "note": note }), images: Vec::new() });
            }
            if percent > told {
                told = percent;
                drop(s);
                (ask.progress)(percent, 100.0, job.what.clone());
                s = lock(&job.state);
                continue;
            }
            s = job.news.wait_timeout(s, Duration::from_millis(100)).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    fn forget(&self, job: &Arc<Job>) {
        let mut all = lock(&self.all);
        all.retain(|j| !Arc::ptr_eq(j, job));
        self.note(&all);
    }

    /// Work that has to outlive its client.
    pub(crate) fn busy(&self) -> bool {
        lock(&self.all).iter().any(|j| lock(&j.state).end.is_none())
    }

    /// Those of this client, also from an earlier connection that is gone. File names are in there, so nobody else's.
    pub(crate) fn list(&self, c: &Client) -> Value {
        let mut held = lock(&self.all);
        let all: Vec<_> = held.iter().filter(|j| self.here.owns(c, j.client, &j.name)).cloned().collect();
        // said once: what a process that is gone left behind needs no second mention, unless it may be for another window
        let twin = self.here.has_twin(c);
        held.retain(|j| twin || j.client != 0 || j.name != c.name);
        self.note(&held);
        json!({ "jobs": all.iter().map(|j| j.line()).collect::<Vec<_>>() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    fn client(id: u64, name: &str) -> Client {
        Client { id, name: name.into(), pid: 1 }
    }

    fn ask<'a>(c: &'a Client, progress: &'a dyn Fn(f64, f64, String), cancelled: &'a dyn Fn() -> bool, secs: f64) -> Ask<'a> {
        Ask { client: c, asks: Default::default(), show: &|_| (), progress, cancelled, at: Instant::now(), until: Instant::now() + Duration::from_secs_f64(secs) }
    }

    fn until(f: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(60);
        while !f() {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn jobs() -> Arc<Jobs> {
        Arc::default()
    }

    /// The process ends in the middle of one: the caller hears it, and so does whoever asks the next process, once.
    #[test]
    fn one_that_was_cut_off_is_told() {
        let dir = std::env::temp_dir().join(format!("iphone-mcp-jobs-{}", pipe::win::random_token()));
        std::fs::create_dir_all(&dir).unwrap();
        let (file, me) = (dir.join("jobs.json"), client(1, "a"));
        let first = Arc::new(Jobs::new(Some(file.clone())));
        let (tx, rx) = channel::<()>();
        let work = move |_: &dyn Fn(f64)| {
            let _ = rx.recv();
            Ok(json!(1))
        };
        first.run(&ask(&me, &|_, _, _| {}, &|| false, 0.6), "Installing a.ipa".into(), work).unwrap();
        // killed, without a chance to say anything
        let next = Arc::new(Jobs::new(Some(file.clone())));
        // two windows are open now, and nobody knows whose it was: it is told to both
        next.here.came(&client(4, "a"));
        next.here.came(&client(5, "a"));
        assert!(next.list(&client(4, "a"))["jobs"][0].is_string());
        next.here.left(4);
        let line = next.list(&client(5, "a"))["jobs"][0].as_str().unwrap().to_owned();
        assert!(line.starts_with("j1 Installing a.ipa: failed: cut off") && line.contains("check"), "{line}");
        assert_eq!((next.list(&client(5, "a"))["jobs"].clone(), next.busy()), (json!([]), false));
        assert!(Jobs::new(Some(file.clone())).list(&me)["jobs"] == json!([]), "told is told");
        // an orderly end while somebody waits
        let (tx2, rx2) = channel::<()>();
        let n = next.clone();
        let j = std::thread::spawn(move || {
            let me = client(6, "a");
            let work = move |_: &dyn Fn(f64)| {
                let _ = rx2.recv();
                Ok(json!(1))
            };
            n.run(&ask(&me, &|_, _, _| {}, &|| false, 60.0), "Copying b".into(), work).map(drop)
        });
        until(|| next.busy());
        next.cut();
        assert!(j.join().unwrap().unwrap_err().detail.contains("cut off"));
        drop((tx, tx2));
        // one that ended well leaves nothing, and no number comes twice
        let last = Arc::new(Jobs::new(Some(file.clone())));
        last.run(&ask(&me, &|_, _, _| {}, &|| false, 60.0), "Copying c".into(), |_| Ok(json!(1))).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "[]");
        // and a file that nobody can read is no reason to fail
        std::fs::write(&file, "{").unwrap();
        assert!(!Jobs::new(Some(file)).busy());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_quick_one_answers_by_itself() {
        let (jobs, me, seen) = (jobs(), client(1, "a"), Mutex::new(Vec::new()));
        let a = jobs.run(&ask(&me, &|p, _, _| lock(&seen).push(p), &|| false, 60.0), "Copying".into(), |tell| {
            for p in [10.0, 50.0] {
                tell(p);
                std::thread::sleep(Duration::from_millis(150));
            }
            Ok(json!({ "bytes": 5 }))
        });
        assert_eq!(a.unwrap().body["bytes"], 5);
        assert!(lock(&seen).windows(2).all(|w| w[0] < w[1]));
        assert!(!jobs.busy() && jobs.list(&me)["jobs"] == json!([]));
        let e = jobs.run(&ask(&me, &|_, _, _| {}, &|| false, 60.0), "Copying".into(), |_| Err(Error::new(Code::DeviceError, "no")));
        assert_eq!(e.map(drop).unwrap_err().detail, "no");
        assert!(jobs.run(&ask(&me, &|_, _, _| {}, &|| false, 60.0), "Copying".into(), |_| panic!("inside")).is_err());
    }

    #[test]
    fn a_long_one_goes_on_and_can_be_asked_for() {
        let (jobs, me) = (jobs(), client(1, "a"));
        let (tx, rx) = channel::<()>();
        let work = move |tell: &dyn Fn(f64)| {
            tell(40.0);
            rx.recv().unwrap();
            Ok(json!({ "installed": true }))
        };
        let a = jobs.run(&ask(&me, &|_, _, _| {}, &|| false, 0.9), "Installing a.ipa".into(), work).unwrap().body;
        assert!(a["running"] == true && a["job"] == "j1" && a["percent"] == 40, "{a}");
        assert!(jobs.busy() && jobs.list(&me)["jobs"][0].as_str().unwrap().contains("40%"));
        assert_eq!(jobs.list(&client(2, "b"))["jobs"], json!([]));
        // another window of the same client, while the first is there
        jobs.here.came(&me);
        assert_eq!(jobs.list(&client(2, "a"))["jobs"], json!([]));
        jobs.here.left(1);
        tx.send(()).unwrap();
        until(|| !jobs.busy());
        // a new connection of the same client learns the end
        assert_eq!(jobs.list(&client(2, "a"))["jobs"][0], "j1 Installing a.ipa: done: {\"installed\":true}");
    }

    #[test]
    fn a_client_that_leaves_does_not_break_it() {
        let (jobs, me) = (jobs(), client(1, "a"));
        let (tx, rx) = channel::<()>();
        let e = jobs.run(&ask(&me, &|_, _, _| {}, &|| true, 60.0), "Copying".into(), move |_| {
            rx.recv().unwrap();
            Ok(json!(1))
        });
        assert!(e.map(drop).unwrap_err().detail.contains("goes on as j1") && jobs.busy());
        tx.send(()).unwrap();
        until(|| !jobs.busy());
    }
}
