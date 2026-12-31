//! A version from before the new name knows nothing of this one: other pipe, other lock. Both would use the phone at the same
//! time, so the old one ends first, and then this one holds its lock as long as it lives. A client that still starts the old
//! version starts one that finds its lock taken and leaves.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use pipe::client::{ConnectError, FINISH};
use pipe::win::Single;
use pipe::{Connection, Hello};

/// An old one that lets go may have to switch the driver back.
const RETIRE: Duration = Duration::from_secs(45);
/// In all, however often a client starts it again meanwhile.
const MOST: Duration = Duration::from_secs(90);

/// The lock of the version from before, for the life of this process. None: this program never had another name.
pub fn end_the_old_one() -> Result<Option<Single>, String> {
    let Some(name) = winbase::before::name() else { return Ok(None) };
    let (pipe, lock) = (pipe::observer_pipe_of(name)?, winbase::instance::name(&format!(r"Local\{name}.observer")));
    let until = Instant::now() + MOST;
    let mut last = String::from("it is starting");
    loop {
        // it goes for builds that aren't older than itself, and never by the user's `stop`
        match Connection::open(&pipe, &Hello { client: "iphone-mcp update".into(), build: u64::MAX }) {
            Ok(c) if c.end(FINISH, RETIRE) => tracing::info!("the version from before has ended"),
            Ok(c) => match pipe::win::end_process(c.pid) {
                Ok(()) => tracing::info!("the version from before did not end by itself, so it was ended"),
                Err(e) => last = e,
            },
            Err(ConnectError::Stuck(pid)) => last = pipe::win::end_process(pid).err().unwrap_or(last),
            Err(ConnectError::Missing) => {
                if let Some(l) = Single::take(&lock)? {
                    return Ok(Some(l));
                }
            }
            Err(ConnectError::Other(e)) => last = e,
        }
        if Instant::now() >= until {
            return Err(format!("An older version of this program, {name}, still runs and does not end ({last}). Both would use the iPhone at the same time, so this one does nothing. End {name}.exe in Task Manager, or restart the PC"));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The data of the version from before becomes ours. Only while its lock is held, so that none of it runs. What is left of the old
/// folder is named. A test copy that shares its folder with the real program moves nothing.
pub fn bring_the_data() -> Result<Vec<PathBuf>, String> {
    let Some(local) = winbase::setup::sys::local_app_data().filter(|_| !winbase::instance::active() || winbase::setup::sys::apart()) else { return Ok(Vec::new()) };
    match winbase::before::folders(&local) {
        (ours, Some(before)) => winbase::before::bring(&ours, &before),
        _ => Ok(Vec::new()),
    }
}

/// What the installer calls once this version is there as a whole.
pub const CLEAR: &str = "clear-before";

/// The program folder of the version from before. Err: what is still in use there; the next start tries it again.
pub fn clear_the_program(asked: bool) -> Result<(), Vec<PathBuf>> {
    let dir = std::env::current_exe().ok().filter(|_| !winbase::instance::active()).and_then(|e| winbase::before::install(&e));
    let left = dir.map(|d| winbase::before::clear(&d, asked)).unwrap_or_default();
    if left.is_empty() { Ok(()) } else { Err(left) }
}

/// For a command that reads or writes our data before the background process of this version has ever run.
pub fn settled() -> Result<(), String> {
    let Some(name) = winbase::before::name() else { return Ok(()) };
    let lock = Single::take(&winbase::instance::name(&format!(r"Local\{name}.observer")))?;
    // held by a new background process, which has brought the data, or by an old one
    let ours = || Connection::open(&pipe::observer_pipe()?, &Hello { client: "iphone-mcp".into(), build: 0 }).map(drop).map_err(|_| String::new());
    match lock {
        Some(_l) => bring_the_data().map(drop),
        None if ours().is_ok() => Ok(()),
        None => Err(format!("an older version, {name}, still runs and has the data. `iphone-mcp start` takes over from it")),
    }
}

/// For a word of the user's that ends what runs: `stop`, `pause`, `release` and `uninstall` mean the old version, too. Nothing of
/// it is waited for.
pub fn end_it_now() -> Result<(), String> {
    let Some(name) = winbase::before::name() else { return Ok(()) };
    match Connection::open(&pipe::observer_pipe_of(name)?, &Hello { client: "iphone-mcp stop".into(), build: u64::MAX }) {
        Ok(c) => c.end_surely(RETIRE),
        Err(ConnectError::Stuck(pid)) => pipe::win::end_process(pid),
        Err(ConnectError::Missing) => Ok(()),
        Err(ConnectError::Other(e)) => Err(e),
    }
}
