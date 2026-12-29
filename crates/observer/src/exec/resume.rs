//! What became of the batches of the last ten minutes: to go on with one that stopped, and to tell a client whose answer got
//! lost what was sent. In memory only.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pipe::Client;
use proto::*;

use super::check::called;
use crate::lock;
use crate::memory::Sight;

const KEEP: Duration = Duration::from_secs(600);
const MOST: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum State {
    NotRun,
    Running,
    Skipped,
    Done,
    /// With `expect` or `until`.
    Proven,
    Failed,
}

/// One batch.
pub(crate) struct Run {
    pub(crate) id: String,
    client: u64,
    name: String,
    pub(crate) udid: String,
    /// Typed text goes as soon as it is typed, and sensitive text is never in here.
    pub(crate) actions: Vec<Action>,
    /// And whether input of the step went out.
    pub(crate) states: Vec<(State, bool)>,
    /// What the agent saw before it: coordinates mean this.
    sight: Sight,
    ended: Option<Instant>,
    /// Nobody got its answer, and nobody was told so.
    lost: bool,
    /// Another batch went on with it.
    used: bool,
}

impl Run {
    pub(crate) fn step(&mut self, i: usize, s: State, sent: bool) {
        if let Some(x) = self.states.get_mut(i) {
            *x = (s, sent);
        }
        if let (true, Some(Action { what: Do::Type { text, .. }, .. })) = (matches!(s, State::Done | State::Proven), self.actions.get_mut(i)) {
            text.clear();
        }
    }

    /// The step it stopped or was cut off at.
    fn stopped(&self) -> Option<usize> {
        self.states.iter().position(|s| matches!(s.0, State::Running | State::Failed)).or_else(|| self.states.iter().position(|s| s.0 == State::NotRun))
    }

    fn lines(&self) -> Vec<String> {
        let say = |(s, sent): (State, bool)| match (s, sent) {
            (State::NotRun, _) => "not run",
            (State::Running, true) => "cut off, SENT",
            (State::Running, false) => "cut off, not sent",
            (State::Skipped, _) => "skipped",
            (State::Done, _) => "done",
            (State::Proven, _) => "done and proven",
            (State::Failed, true) => "failed, SENT",
            (State::Failed, false) => "failed, not sent",
        };
        self.actions.iter().zip(&self.states).enumerate().map(|(i, (a, s))| format!("{i} {}: {}", called(&a.what), say(*s))).collect()
    }

    fn old(&self) -> bool {
        self.ended.is_some_and(|t| t.elapsed() > KEEP)
    }
}

/// A batch that runs now. Dropped without an end, as after a panic, its answer got lost.
pub(crate) struct Live(pub(crate) Arc<Mutex<Run>>);

impl Live {
    /// `lost`: the client was gone by then.
    pub(crate) fn end(&self, lost: bool) {
        let mut r = lock(&self.0);
        (r.ended, r.lost) = (Some(Instant::now()), lost);
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        let mut r = lock(&self.0);
        if r.ended.is_none() {
            (r.ended, r.lost) = (Some(Instant::now()), true);
        }
    }
}

/// What a batch with `resume` runs.
pub(crate) struct Rest {
    pub(crate) udid: String,
    pub(crate) actions: Vec<Action>,
    /// States of the steps before `from` are kept.
    pub(crate) states: Vec<(State, bool)>,
    pub(crate) from: usize,
    /// So many steps from there on are new, and mean the picture the agent has now.
    pub(crate) new: usize,
    pub(crate) sight: Sight,
    of: Arc<Mutex<Run>>,
}

impl Rest {
    /// From here on it is another batch that can be gone on with.
    pub(crate) fn begins(&self) {
        lock(&self.of).used = true;
    }
}

#[derive(Default)]
pub(crate) struct Runs {
    all: Mutex<VecDeque<Arc<Mutex<Run>>>>,
    count: AtomicU64,
}

fn no(code: Code, why: String) -> Error {
    Error::new(code, format!("{why}. Nothing was sent"))
}

impl Runs {
    pub(crate) fn start(&self, c: &Client, udid: &str, actions: &[Action], states: Option<Vec<(State, bool)>>, sight: Sight) -> Live {
        let mut actions = actions.to_vec();
        for a in &mut actions {
            if let Do::Type { text, sensitive: true, .. } = &mut a.what {
                text.clear();
            }
        }
        let states = states.unwrap_or_else(|| vec![(State::NotRun, false); actions.len()]);
        let run = Run { id: format!("r{}", self.count.fetch_add(1, Relaxed) + 1), client: c.id, name: c.name.clone(), udid: udid.into(), actions, states, sight, ended: None, lost: false, used: false };
        let run = Arc::new(Mutex::new(run));
        let mut all = lock(&self.all);
        all.retain(|r| !lock(r).old());
        while all.len() >= MOST {
            all.pop_front();
        }
        all.push_back(run.clone());
        Live(run)
    }

    /// Of this connection, or of an earlier one of the same client.
    fn mine(&self, c: &Client, pass: impl Fn(&Run) -> bool) -> Option<Arc<Mutex<Run>>> {
        let all = lock(&self.all);
        let find = |own: &dyn Fn(&Run) -> bool| {
            all.iter().rev().find(|r| {
                let r = lock(r);
                !r.old() && own(&r) && pass(&r)
            })
        };
        find(&|r| r.client == c.id).or_else(|| find(&|r| r.name == c.name)).cloned()
    }

    /// The rest of a stopped batch. `new` stands in the place of the step it stopped at.
    pub(crate) fn rest(&self, c: &Client, id: &str, new: &[Action]) -> Result<Rest> {
        let of = self.mine(c, |r| r.id.eq_ignore_ascii_case(id.trim())).ok_or_else(|| no(Code::BadRequest, format!("There is no stopped batch '{id}' of the last ten minutes: send the steps that are left")))?;
        let r = lock(&of);
        if r.ended.is_none() {
            return Err(no(Code::BadRequest, format!("The batch '{id}' is still running")));
        }
        if r.used {
            return Err(no(Code::BadRequest, format!("The batch '{id}' was gone on with already: use the id of the newer one")));
        }
        let Some(k) = r.stopped() else { return Err(no(Code::BadRequest, format!("The batch '{id}' ran to its end"))) };
        let (mut actions, mut states) = (r.actions.clone(), r.states.clone());
        let skip = new.len() == 1 && new[0].what == Do::Skip;
        if !skip && new.iter().any(|a| a.what == Do::Skip) {
            return Err(no(Code::BadRequest, "`skip` stands alone".into()));
        }
        let (from, fresh) = if skip {
            states[k].0 = State::Skipped;
            (k + 1, 0)
        } else if new.is_empty() {
            if states[k].1 {
                let what = called(&actions[k].what);
                return Err(no(Code::NotPermitted, format!("Step {k}, {what}, was sent and may have worked, so it isn't sent again by itself. Look first. Then give {{\"do\": \"skip\"}} in `actions` if it worked, or the step to do in its place")));
            }
            (k, 0)
        } else {
            actions.splice(k..=k, new.iter().cloned());
            states.splice(k..=k, new.iter().map(|_| (State::NotRun, false)));
            (k, new.len())
        };
        states.iter_mut().skip(from).for_each(|s| *s = (State::NotRun, false));
        // of the steps that were there before
        if let Some(i) = (from + fresh..actions.len()).find(|&i| matches!(&actions[i].what, Do::Type { sensitive: true, code_from: None, .. })) {
            return Err(no(Code::BadRequest, format!("Step {i} types a sensitive text, which is not kept: send the steps that are left as a new batch")));
        }
        let (udid, sight) = (r.udid.clone(), r.sight.clone());
        drop(r);
        Ok(Rest { udid, actions, states, from, new: fresh, sight, of })
    }

    /// For the next answer of a connection that gave up on its last batch, once.
    pub(crate) fn cut_off(&self, c: &Client) -> Option<(String, Arc<Mutex<Run>>)> {
        let run = self.mine(c, |r| r.client == c.id && r.lost)?;
        let r = lock(&run);
        let line = match r.stopped() {
            Some(i) => {
                let sent = if r.states[i].1 { "it was SENT, so don't send it again before you know" } else { "nothing of it was sent" };
                let before = if i > 0 { ". The steps before it were done" } else { "" };
                format!("The answer to your batch {} got lost. It ended at step {i}, {}: {sent}{before}. `last_batch` lists all steps", r.id, called(&r.actions[i].what))
            }
            None => format!("The answer to your batch {} got lost, but all its steps were done", r.id),
        };
        drop(r);
        Some((line, run))
    }

    pub(crate) fn told(run: &Mutex<Run>) {
        lock(run).lost = false;
    }

    pub(crate) fn last(&self, c: &Client) -> serde_json::Value {
        let Some(run) = self.mine(c, |_| true) else { return serde_json::json!({ "batch": null, "note": "No batch of this client in the last ten minutes" }) };
        let r = lock(&run);
        serde_json::json!({ "batch": r.id, "running": r.ended.is_none(), "seconds_ago": r.ended.map(|t| t.elapsed().as_secs()), "steps": r.lines() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client(id: u64, name: &str) -> Client {
        Client { id, name: name.into(), pid: 1 }
    }

    fn steps(s: &str) -> Vec<Action> {
        serde_json::from_str(s).unwrap()
    }

    const FOUR: &str = r#"[{"do":"tap","text":"A"},{"do":"type","text":"hello"},{"do":"tap","text":"Send"},{"do":"tap","text":"B"}]"#;

    /// Stopped at its third step.
    fn stopped(runs: &Runs, c: &Client, sent: bool) -> String {
        let l = runs.start(c, "u", &steps(FOUR), None, Sight::default());
        let id = {
            let mut r = lock(&l.0);
            r.step(0, State::Done, true);
            r.step(1, State::Done, true);
            r.step(2, State::Failed, sent);
            r.id.clone()
        };
        l.end(false);
        id
    }

    #[test]
    fn a_sent_step_is_not_repeated_by_itself() {
        let (runs, me) = (Runs::default(), client(1, "a"));
        let id = stopped(&runs, &me, true);
        let e = runs.rest(&me, &id, &[]).map(|r| r.from).unwrap_err();
        assert!(e.code == Code::NotPermitted && e.detail.contains("'Send'") && e.detail.contains("skip"), "{e:?}");
        let r = runs.rest(&me, &id, &steps(r#"[{"do":"skip"}]"#)).map_err(|e| e.detail).unwrap();
        assert_eq!((r.from, r.actions.len(), r.states[2].0, r.states[3].0), (3, 4, State::Skipped, State::NotRun));
        let r = runs.rest(&me, &id, &steps(r#"[{"do":"home"},{"do":"tap","text":"Send"}]"#)).map_err(|e| e.detail).unwrap();
        assert_eq!((r.from, r.new, r.actions.len(), r.states.len()), (2, 2, 5, 5));
        assert_eq!(r.actions[4].what, steps(FOUR)[3].what);
        // once
        r.begins();
        assert!(runs.rest(&me, &id, &steps(r#"[{"do":"skip"}]"#)).map(|r| r.from).unwrap_err().detail.contains("already"));
    }

    #[test]
    fn one_that_was_not_sent_is_simply_run() {
        let (runs, me) = (Runs::default(), client(1, "a"));
        let id = stopped(&runs, &me, false);
        let r = runs.rest(&me, &id.to_uppercase(), &[]).map_err(|e| e.detail).unwrap();
        assert_eq!((r.from, r.new, r.states[1].0, r.states[2]), (2, 0, State::Done, (State::NotRun, false)));
        // somebody else's batch is none of his business, a new connection of the same client's is
        assert!(runs.rest(&client(2, "b"), &id, &[]).is_err() && runs.rest(&client(3, "a"), &id, &[]).is_ok());
        assert!(runs.rest(&me, "r99", &[]).is_err());
    }

    #[test]
    fn typed_text_goes_and_sensitive_text_is_never_kept() {
        let (runs, me) = (Runs::default(), client(1, "a"));
        stopped(&runs, &me, true);
        assert!(!runs.last(&me).to_string().contains("hello"));
        let all = lock(&runs.all);
        assert!(matches!(&lock(&all[0]).actions[1].what, Do::Type { text, .. } if text.is_empty()));
        drop(all);
        let l = runs.start(&me, "u", &steps(r#"[{"do":"home"},{"do":"type","text":"hunter2","sensitive":true}]"#), None, Sight::default());
        lock(&l.0).step(0, State::Failed, false);
        l.end(false);
        let id = lock(&l.0).id.clone();
        assert!(!format!("{:?}", lock(&l.0).actions).contains("hunter2"));
        assert!(runs.rest(&me, &id, &[]).map(|r| r.from).unwrap_err().detail.contains("not kept"));
        // it may come with the new steps
        let new = steps(r#"[{"do":"type","text":"hunter2","sensitive":true}]"#);
        let l = runs.start(&me, "u", &steps(r#"[{"do":"home"},{"do":"home"}]"#), None, Sight::default());
        lock(&l.0).step(0, State::Failed, false);
        l.end(false);
        let id = lock(&l.0).id.clone();
        assert!(runs.rest(&me, &id, &new).is_ok());
    }

    #[test]
    fn a_lost_answer_is_told_once_and_only_to_its_connection() {
        let (runs, me) = (Runs::default(), client(1, "a"));
        let l = runs.start(&me, "u", &steps(FOUR), None, Sight::default());
        {
            let mut r = lock(&l.0);
            r.step(0, State::Done, true);
            r.step(1, State::Running, true);
        }
        assert!(runs.cut_off(&me).is_none(), "it still runs");
        // as when it panicked
        drop(l);
        assert!(runs.cut_off(&client(2, "a")).is_none());
        let (line, run) = runs.cut_off(&me).unwrap();
        assert!(line.contains("step 1, `type`") && line.contains("SENT") && !line.contains("hello"), "{line}");
        Runs::told(&run);
        assert!(runs.cut_off(&me).is_none());
        let v = runs.last(&client(2, "a"));
        assert_eq!(v["steps"][1], "1 `type`: cut off, SENT");
        assert!(runs.last(&client(2, "b"))["batch"].is_null());
    }

    #[test]
    fn only_the_newest_are_kept() {
        let (runs, me) = (Runs::default(), client(1, "a"));
        (0..40).for_each(|_| drop(stopped(&runs, &me, false)));
        assert_eq!(lock(&runs.all).len(), MOST);
        assert!(runs.rest(&me, "r1", &[]).is_err() && runs.rest(&me, "r40", &[]).is_ok());
    }
}
