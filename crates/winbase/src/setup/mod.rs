//! The shape every feature's `setup` module shares: step metadata, typed step results, the
//! read-only check report, options and the progress log. Windows helpers the steps use (services,
//! processes, signatures, registry) are in [`sys`].
//!
//! A step is one public function `fn(&Opts, &Log) -> Outcome`: small, idempotent (a second call
//! answers [`Outcome::AlreadyDone`]), never prints, and reports progress through the [`Log`].
//! Each has a matching read-only check. A feature's `install`/`uninstall` call its steps in a
//! fixed order.

#[cfg(windows)]
pub mod net;
#[cfg(windows)]
pub mod pnp;
#[cfg(windows)]
pub mod sys;

use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

/// Static facts about one step, for listing and for the guided setup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    pub id: &'static str,
    pub title: &'static str,
    /// Needs an elevated process.
    pub admin: bool,
}

/// What one step did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Done(String),
    AlreadyDone(String),
    Skipped(String),
    /// A short user-facing message.
    Failed(String),
}

impl Outcome {
    pub fn failed(&self) -> bool {
        matches!(self, Outcome::Failed(_))
    }

    pub fn message(&self) -> &str {
        match self {
            Outcome::Done(m) | Outcome::AlreadyDone(m) | Outcome::Skipped(m) | Outcome::Failed(m) => m,
        }
    }

    pub fn word(&self) -> &'static str {
        match self {
            Outcome::Done(_) => "done",
            Outcome::AlreadyDone(_) => "already done",
            Outcome::Skipped(_) => "skipped",
            Outcome::Failed(_) => "failed",
        }
    }

}

/// One line of a read-only check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub id: &'static str,
    pub title: String,
    pub ok: bool,
    /// False: optional, never makes the report fail.
    pub required: bool,
    pub detail: String,
}

/// What `check()` returns: every requirement, installed or missing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SetupReport {
    pub items: Vec<Item>,
}

impl SetupReport {
    pub fn push(&mut self, id: &'static str, title: impl Into<String>, ok: bool, required: bool, detail: impl Into<String>) {
        self.items.push(Item {
            id,
            title: title.into(),
            ok,
            required,
            detail: detail.into(),
        });
    }

    /// Every required item is in place.
    pub fn ok(&self) -> bool {
        self.items.iter().all(|i| i.ok || !i.required)
    }

    pub fn get(&self, id: &str) -> Option<&Item> {
        self.items.iter().find(|i| i.id == id)
    }

    pub fn is_ok(&self, id: &str) -> bool {
        self.get(id).is_some_and(|i| i.ok)
    }

    pub fn missing(&self) -> impl Iterator<Item = &Item> {
        self.items.iter().filter(|i| !i.ok && i.required)
    }

    /// One line per item: `ok`, `missing` or `missing (optional)`, the title and the detail.
    pub fn text(&self) -> String {
        let mut s = String::new();
        for i in &self.items {
            let state = if i.ok {
                "ok"
            } else if i.required {
                "missing"
            } else {
                "missing (optional)"
            };
            s.push_str(&format!("{state:<18} {}: {}\n", i.title, i.detail));
        }
        s
    }
}

/// Choices for the driver steps.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Opts {
    /// The phone's USB product id (hex) when no phone is plugged in.
    pub product_id: Option<String>,
    /// The one phone to act on, by PnP instance id. None: the only one plugged in.
    pub device: Option<String>,
}

type Sink = Box<dyn Fn(&str) + Send + Sync>;

/// One step and the call that runs it, for [`run_steps`].
pub type StepCall<'a> = (&'a Step, Box<dyn FnOnce() -> Outcome + 'a>);

/// Progress lines of a setup run: kept in memory, appended to a file, and passed to a callback.
#[derive(Default)]
pub struct Log {
    file: Mutex<Option<File>>,
    lines: Mutex<Vec<String>>,
    sink: Option<Sink>,
}

impl Log {
    pub fn new() -> Log {
        Log::default()
    }

    /// Also writes every line to `path` (created, truncated).
    pub fn to_file(path: &Path) -> std::io::Result<Log> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        Ok(Log {
            file: Mutex::new(Some(File::create(path)?)),
            ..Log::default()
        })
    }

    /// Calls `f` with every line, on the calling thread.
    pub fn with_sink(mut self, f: impl Fn(&str) + Send + Sync + 'static) -> Log {
        self.sink = Some(Box::new(f));
        self
    }

    pub fn line(&self, s: impl AsRef<str>) {
        let s = s.as_ref();
        if let Some(f) = self.file.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            let _ = writeln!(f, "{s}");
            let _ = f.flush();
        }
        if let Some(sink) = &self.sink {
            sink(s);
        }
        self.lines
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(s.to_string());
    }

    pub fn warn(&self, s: impl AsRef<str>) {
        self.line(format!("warning: {}", s.as_ref()));
    }

    pub fn lines(&self) -> Vec<String> {
        self.lines.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Runs one step, logging its title and outcome.
    pub fn step(&self, s: &Step, f: impl FnOnce() -> Outcome) -> Outcome {
        self.line(format!("== {}", s.title));
        let o = f();
        self.line(format!("{}: {}", o.word(), o.message()));
        o
    }
}

/// Runs `steps` in order; with `stop_on_failure` the first failure ends the run.
/// Err holds every failure message.
pub fn run_steps(
    log: &Log,
    stop_on_failure: bool,
    steps: Vec<StepCall<'_>>,
) -> Result<(), String> {
    let mut failures = Vec::new();
    for (s, f) in steps {
        let o = log.step(s, f);
        if let Outcome::Failed(m) = o {
            failures.push(format!("{}: {m}", s.title));
            if stop_on_failure {
                break;
            }
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("; "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_required_only() {
        let mut r = SetupReport::default();
        r.push("a", "A", true, true, "x");
        r.push("b", "B", false, false, "y");
        assert!(r.ok());
        r.push("c", "C", false, true, "z");
        assert!(!r.ok());
        assert_eq!(r.missing().count(), 1);
        assert!(r.text().contains("missing (optional) B: y"));
    }

    #[test]
    fn steps_stop_or_continue() {
        const A: Step = Step { id: "a", title: "A", admin: false };
        const B: Step = Step { id: "b", title: "B", admin: false };
        let log = Log::new();
        let ran = std::cell::Cell::new(0);
        let r = run_steps(
            &log,
            true,
            vec![
                (&A, Box::new(|| Outcome::Failed("no".into()))),
                (&B, Box::new(|| {
                    ran.set(1);
                    Outcome::Done(String::new())
                })),
            ],
        );
        assert_eq!(r.unwrap_err(), "A: no");
        assert_eq!(ran.get(), 0);
        let r = run_steps(
            &log,
            false,
            vec![
                (&A, Box::new(|| Outcome::Failed("no".into()))),
                (&B, Box::new(|| {
                    ran.set(2);
                    Outcome::AlreadyDone(String::new())
                })),
            ],
        );
        assert!(r.is_err());
        assert_eq!(ran.get(), 2);
        assert!(log.lines().iter().any(|l| l == "already done: "));
    }
}
