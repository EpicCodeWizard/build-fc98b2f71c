//! The user wants the phone back: from then on nothing goes out but what lets go, every wait ends, and
//! the session closes by itself, so that the phone's own keyboard comes back too.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::say;

static HALT: AtomicBool = AtomicBool::new(false);
static LETTING_GO: AtomicBool = AtomicBool::new(false);
const LOOK: Duration = Duration::from_millis(5);
pub const WHY: &str = "the user wants the phone: nothing more is sent";

pub fn halted() -> bool {
    HALT.load(Ordering::Acquire)
}

/// Before every report. Ok only while the phone is ours, or for letting go.
pub fn may_send() -> Result<(), String> {
    if halted() && !LETTING_GO.load(Ordering::Acquire) { Err(WHY.into()) } else { Ok(()) }
}

/// Runs what releases buttons and keys, also after a halt.
pub fn let_go(f: impl FnOnce()) {
    LETTING_GO.store(true, Ordering::Release);
    f();
    LETTING_GO.store(false, Ordering::Release);
}

/// Sleeps, but no longer than until the halt.
pub fn pause(d: Duration) {
    let end = Instant::now() + d;
    while !halted() {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        std::thread::sleep(left.min(LOOK));
    }
}

fn wanted(dir: &Path) -> bool {
    ["DROP", "STOP"].iter().any(|f| dir.join(f).exists())
}

/// Watches for the files DROP and STOP in M0_HALT_DIR. Err: no folder is named, or the phone is
/// wanted already. Then nothing may be started.
pub fn watch() -> Result<(), String> {
    let dir = std::env::var_os("M0_HALT_DIR").map(PathBuf::from).ok_or("M0_HALT_DIR has to name the folder for DROP and STOP")?;
    if !dir.is_dir() {
        return Err("M0_HALT_DIR is no folder".into());
    }
    if wanted(&dir) {
        return Err(WHY.into());
    }
    std::thread::Builder::new()
        .name("halt".into())
        .spawn(move || {
            while !wanted(&dir) {
                std::thread::sleep(LOOK);
            }
            HALT.store(true, Ordering::Release);
            say!("HALT");
        })
        .map(drop)
        .map_err(|e| e.to_string())
}

/// The next command, or None at the end of the input and at a halt, whichever comes first.
pub fn next_line(rx: &std::sync::mpsc::Receiver<String>) -> Option<String> {
    use std::sync::mpsc::RecvTimeoutError::*;
    while !halted() {
        match rx.recv_timeout(LOOK) {
            Ok(l) => return Some(l),
            Err(Timeout) => {}
            Err(Disconnected) => return None,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One test: the switch is one for the whole process.
    #[test]
    fn a_drop_file_ends_everything_at_once_but_letting_go() {
        let dir = std::env::temp_dir().join(format!("m0-halt-{}", std::process::id()));
        std::env::remove_var("M0_HALT_DIR");
        assert!(watch().is_err(), "never without a way to stop it");
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("M0_HALT_DIR", &dir);
        std::fs::write(dir.join("STOP"), "").unwrap();
        assert_eq!(watch().unwrap_err(), WHY, "wanted before the start");
        std::fs::remove_file(dir.join("STOP")).unwrap();
        watch().unwrap();
        assert!(may_send().is_ok());
        let t = Instant::now();
        pause(Duration::from_millis(30));
        assert!(t.elapsed() >= Duration::from_millis(30));

        // one waits in a long hold, one for a command that never comes
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let hold = std::thread::spawn(|| pause(Duration::from_secs(60)));
        let line = std::thread::spawn(move || next_line(&rx));
        std::thread::sleep(Duration::from_millis(50));
        let t = Instant::now();
        std::fs::write(dir.join("DROP"), "").unwrap();
        hold.join().unwrap();
        assert_eq!(line.join().unwrap(), None);
        assert!(t.elapsed() < Duration::from_millis(500), "{:?}", t.elapsed());
        assert!(may_send().is_err());
        let mut went = false;
        let_go(|| went = may_send().is_ok());
        assert!(went && may_send().is_err());
        drop(tx);
        let _ = std::fs::remove_dir_all(dir);
    }
}
