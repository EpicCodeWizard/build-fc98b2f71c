//! The background process: one per logon session, alive while anybody needs a phone.

use std::path::PathBuf;
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pipe::hold::Hold;
use pipe::win::Single;
use pipe::{Server, Service, guarded, is_guarded};

use crate::{engine, session};

const MUTEX: &str = r"Local\iphone-mcp.observer";
/// Minutes without a client before it exits. Set it in the MCP client's `env`.
const IDLE_ENV: &str = "IPHONE_MCP_IDLE_MINUTES";
/// A retiring service may have to switch the phone's driver back.
const RETIRE: Duration = Duration::from_secs(45);
// its steps have their own limits and names; this one is for a mistake in there
const _: () = assert!(observer::ending::WITHIN.as_secs() < RETIRE.as_secs());

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    Idle,
    /// A newer build takes over.
    Replaced,
    Panic,
}

pub fn run() -> i32 {
    // the last line: its files would be other ones than those of an observer outside
    if winbase::package::redirected().is_some() {
        eprintln!("iphone-mcp: this runs in an app package that keeps its files apart. Start it from an ordinary terminal.");
        return crate::launch::STILL_INSIDE;
    }
    match Single::take(&winbase::instance::name(MUTEX)) {
        Ok(Some(_single)) => match guarded(serve) {
            Some(Ok(())) => 0,
            Some(Err(e)) => {
                tracing::error!("{e}");
                1
            }
            None => 101,
        },
        // another shim was faster
        Ok(None) => 0,
        Err(_) => 1,
    }
}

fn idle_limit() -> Duration {
    minutes(std::env::var(IDLE_ENV).ok().as_deref())
}

fn minutes(v: Option<&str>) -> Duration {
    let m = v.and_then(|v| v.trim().parse::<f64>().ok()).filter(|m| (0.0..=1e6).contains(m)).unwrap_or(30.0);
    Duration::from_secs_f64(m * 60.0)
}

fn serve() -> Result<(), String> {
    let (tx, rx) = channel();
    let retire = tx.clone();
    let server = Server::open(&pipe::observer_pipe()?, pipe::build_id(), move || {
        let _ = retire.send(Stop::Replaced);
    })?;
    // the pipe is there, so a `stop` that comes now is heard. One that came before has left its mark: a call that was on its
    // way then may not start us against the user's word
    if Hold::ours().is_some_and(|h| h.is_off()) {
        return Ok(());
    }
    log_to_file();
    watch_panics(tx.clone());
    tracing::info!("started, version {}", env!("CARGO_PKG_VERSION"));

    let service = engine::start()?;
    if Hold::ours().is_some_and(|h| h.is_paused()) {
        tracing::info!("still paused");
        service.paused(true);
    }
    // from here on calls run
    server.set_service(service.clone());
    let end = Ending { service: service.clone(), done: Arc::default() };
    let ear = session::listen(end.clone());
    let decided = service.clone();
    server.when_decided(move || {
        let on = Hold::ours().is_some_and(|h| h.is_paused());
        tracing::info!("{}", if on { "paused by the user" } else { "resumed by the user" });
        decided.paused(on);
    });
    // whoever paused it between the look above and here
    service.paused(Hold::ours().is_some_and(|h| h.is_paused()));

    let limit = idle_limit();
    let why = loop {
        match rx.recv_timeout((limit / 4).clamp(Duration::from_millis(50), Duration::from_secs(5))) {
            Ok(why) => break why,
            Err(RecvTimeoutError::Disconnected) => break Stop::Panic,
            Err(RecvTimeoutError::Timeout) => {
                if server.alone_for().is_some_and(|t| t >= limit) && !guarded(|| service.status().busy).unwrap_or(false) {
                    break Stop::Idle;
                }
            }
        }
    };
    tracing::info!("stopping: {why:?}");
    // lets go of keys and touches at once, and then waits for a call that hangs
    server.stop(Duration::from_secs(10));
    end.run();
    drop(ear);
    tracing::info!("stopped");
    Ok(())
}

/// Lets go of the phone, once, whoever asks first: the main loop or Windows shutting down.
#[derive(Clone)]
pub struct Ending {
    service: Arc<dyn Service>,
    done: Arc<Mutex<bool>>,
}

impl Ending {
    /// One that has nothing left to do.
    #[cfg(test)]
    pub fn nothing() -> Ending {
        Ending { service: engine::nothing(), done: Arc::new(Mutex::new(true)) }
    }

    pub fn run(&self) {
        let mut done = self.done.lock().unwrap_or_else(|e| e.into_inner());
        if *done {
            return;
        }
        *done = true;
        let (tx, rx) = channel::<()>();
        let s = self.service.clone();
        let _ = std::thread::Builder::new().name("retire".into()).spawn(move || {
            guarded(|| s.retire());
            drop(tx);
        });
        // whatever is left ends with this process; the phone stays on our driver
        if rx.recv_timeout(RETIRE) == Err(RecvTimeoutError::Timeout) {
            tracing::error!("letting go of the phone takes too long: exiting anyway");
        }
    }
}

/// A panic outside a call leaves a thread missing that somebody counts on: release everything
/// and start afresh with the next call. Logs only where, as a message could quote the phone.
fn watch_panics(tx: Sender<Stop>) {
    std::panic::set_hook(Box::new(move |info| {
        let at = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        let thread = std::thread::current();
        tracing::error!("panic in {} at {at}", thread.name().unwrap_or("a thread"));
        if !is_guarded() {
            let _ = tx.send(Stop::Panic);
        }
    }));
}

fn logs_dir() -> Option<PathBuf> {
    Some(winbase::setup::sys::local_app_data()?.join("iphone-mcp").join("logs"))
}

/// Our crates only: others may log what they send.
fn log_to_file() {
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::{Layer, filter::Targets, util::SubscriberInitExt};
    // a test copy leaves nothing behind
    let Some(dir) = logs_dir().filter(|_| !winbase::instance::active()) else { return };
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("observer.log");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 5 << 20) {
        let _ = std::fs::rename(&path, path.with_extension("old.log"));
    }
    let Ok(f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) else { return };
    let ours = ["iphone_mcp", "observer", "pipe", "setup", "usb", "bt", "capture", "eyes", "device", "vision", "input", "phone"];
    let filter = Targets::new().with_targets(ours.map(|t| (t, tracing::Level::INFO)));
    let layer = tracing_subscriber::fmt::layer().with_ansi(false).with_writer(Mutex::new(f)).with_filter(filter);
    let _ = tracing_subscriber::registry().with(layer).try_init();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_minutes() {
        assert_eq!(minutes(None), Duration::from_secs(1800));
        assert_eq!(minutes(Some(" 0.5 ")), Duration::from_secs(30));
        for bad in ["", "x", "-1", "NaN", "inf"] {
            assert_eq!(minutes(Some(bad)), Duration::from_secs(1800), "{bad}");
        }
    }
}
