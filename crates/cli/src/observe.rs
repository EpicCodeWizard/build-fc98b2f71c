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
    // every program of the user can talk to it, so it may do no more than they
    if winbase::elevate::above_the_user() {
        eprintln!("iphone-mcp: {}.", crate::launch::elevated());
        return crate::launch::TOO_MUCH;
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
    // before anything touches a phone, and held until this process ends. The log comes after it, as it lies in the same folder
    let old = crate::takeover::end_the_old_one().and_then(|l| Ok((l, crate::takeover::bring_the_data()?)));
    log_to_file();
    watch_panics(tx.clone());
    tracing::info!("started, version {}", env!("CARGO_PKG_VERSION"));
    let _old = match old {
        Ok((l, left)) => {
            if let Err(f) = crate::takeover::clear_the_program(false) {
                tracing::info!("the program folder of the version from before is still in use: {} files", f.len());
            }
            left.iter().for_each(|f| tracing::warn!("left where the version from before had it, as there is a newer one: {}", f.display()));
            l
        }
        Err(e) => return refuse(server, &rx, tx, e),
    };
    // that can take a while, and the user may have said stop meanwhile
    if Hold::ours().is_some_and(|h| h.is_off()) {
        return Ok(());
    }

    let engine::Engine { service, source } = engine::start()?;
    // read and set in one go, or what was read earlier could win over the user's last word
    let (decided, one) = (service.clone(), Mutex::new(()));
    let heed = Arc::new(move || {
        let _one = one.lock().unwrap_or_else(|e| e.into_inner());
        let on = Hold::ours().is_some_and(|h| h.is_paused());
        tracing::info!("{}", if on { "paused by the user" } else { "not paused" });
        decided.paused(on);
        decided.paused_phones(Hold::ours().map(|h| h.paused_names()).unwrap_or_default());
        if on && Hold::ours().is_some_and(|h| h.is_for_user()) {
            decided.paused_for_user();
        }
    });
    let h = heed.clone();
    server.when_decided(move || h());
    let page = Arc::new(view::View::new(source, Arc::new(Buttons { heed: heed.clone(), stop: Box::new(server.stop_now()) }), view::Limits::default()));
    let p = page.clone();
    server.when_viewed(move |control| if control { p.open_control() } else { p.open() }.map_err(|e| proto::Error::new(proto::Code::Internal, e)));
    heed();
    // from here on calls run
    server.set_service(service.clone());
    let end = Ending { service: service.clone(), done: Arc::default() };
    let ear = session::listen(end.clone());
    let stop = server.stop_now();
    if let Some(Err(e)) = Hold::ours().map(|h| h.watch(move || {
        tracing::info!("the user's stop is written down");
        stop();
    })) {
        tracing::warn!("a stop is heard over the pipe only: {e}");
    }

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
    page.close();
    // lets go of keys and touches at once, and then waits for a call that hangs
    server.stop(Duration::from_secs(10));
    end.run();
    drop(ear);
    tracing::info!("stopped");
    Ok(())
}

/// Tells the first caller why, and leaves. Nothing was touched.
fn refuse(server: Server, rx: &std::sync::mpsc::Receiver<Stop>, tx: Sender<Stop>, why: String) -> Result<(), String> {
    server.set_service(engine::refusing(why.clone(), move || _ = tx.send(Stop::Idle)));
    let _ = rx.recv_timeout(Duration::from_secs(60));
    // the answer is on its way
    std::thread::sleep(Duration::from_millis(300));
    server.stop(Duration::from_secs(1));
    Err(why)
}

/// Drop on the live page is `iphone-mcp stop`, and Pause is `iphone-mcp pause`: written down first, so that it outlasts us.
struct Buttons {
    heed: Arc<dyn Fn() + Send + Sync>,
    stop: Box<dyn Fn() + Send + Sync>,
}

impl view::Buttons for Buttons {
    fn drop_phone(&self) -> Result<(), String> {
        let noted = Hold::ours().is_some_and(|h| h.turn_off().is_ok());
        (self.stop)();
        if noted { Ok(()) } else { Err("It lets go now, but Windows did not take the note that it is off, so an agent's next call can start it again.".into()) }
    }
    fn pause(&self) -> Result<(), String> {
        Hold::ours().ok_or("Windows names no folder for its data.")?.pause(true).map_err(|e| format!("It could not be written down: {e}."))?;
        (self.heed)();
        Ok(())
    }
    fn pause_for_user(&self) -> Result<(), String> {
        Hold::ours().ok_or("Windows names no folder for its data.")?.pause_for_user().map_err(|e| format!("It could not be written down: {e}."))?;
        (self.heed)();
        Ok(())
    }
    fn is_off(&self) -> bool {
        Hold::ours().is_some_and(|h| h.is_off())
    }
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

/// A log that begins anew when it is full, however long the process runs. The one before is kept.
struct Capped {
    path: PathBuf,
    most: u64,
    file: Option<std::fs::File>,
    len: u64,
}

impl Capped {
    fn new(path: PathBuf, most: u64) -> Capped {
        let mut c = Capped { path, most, file: None, len: 0 };
        c.open();
        c
    }

    fn open(&mut self) {
        self.file = std::fs::OpenOptions::new().create(true).append(true).open(&self.path).ok();
        self.len = self.file.as_ref().and_then(|f| f.metadata().ok()).map_or(0, |m| m.len());
    }
}

impl std::io::Write for Capped {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if self.len > self.most {
            // Windows renames no file that is open
            self.file = None;
            let _ = std::fs::rename(&self.path, self.path.with_extension("old.log"));
            self.open();
            // it could not be moved, for example because somebody reads it: not at every line again
            self.len = if self.len > self.most { 0 } else { self.len };
        }
        if let Some(f) = &mut self.file {
            f.write_all(b)?;
            self.len += b.len() as u64;
        }
        Ok(b.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Our crates only: others may log what they send.
fn log_to_file() {
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::{Layer, filter::Targets, util::SubscriberInitExt};
    // a test copy leaves nothing behind
    let Some(dir) = logs_dir().filter(|_| !winbase::instance::active()) else { return };
    let _ = std::fs::create_dir_all(&dir);
    let f = Capped::new(dir.join("observer.log"), 5 << 20);
    let ours = ["iphone_mcp", "view", "observer", "pipe", "setup", "usb", "bt", "capture", "eyes", "device", "vision", "input", "phone"];
    let filter = Targets::new().with_targets(ours.map(|t| (t, tracing::Level::INFO)));
    let layer = tracing_subscriber::fmt::layer().with_ansi(false).with_writer(Mutex::new(f)).with_filter(filter);
    let _ = tracing_subscriber::registry().with(layer).try_init();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_stays_small_while_it_runs() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("iphone-mcp-log-{}", pipe::win::random_token()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("observer.log");
        let mut c = Capped::new(path.clone(), 100);
        for i in 0..50 {
            writeln!(c, "line {i:04}").unwrap();
        }
        drop(c);
        let (new, old) = (std::fs::read_to_string(&path).unwrap(), std::fs::read_to_string(path.with_extension("old.log")).unwrap());
        assert!(new.len() < 130 && old.len() < 130 && new.ends_with("line 0049\n") && !old.is_empty(), "{} {}", new.len(), old.len());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn idle_minutes() {
        assert_eq!(minutes(None), Duration::from_secs(1800));
        assert_eq!(minutes(Some(" 0.5 ")), Duration::from_secs(30));
        for bad in ["", "x", "-1", "NaN", "inf"] {
            assert_eq!(minutes(Some(bad)), Duration::from_secs(1800), "{bad}");
        }
    }
}
