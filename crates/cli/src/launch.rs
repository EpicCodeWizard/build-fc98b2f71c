//! Starting the observer so that nothing ties it to the MCP client: neither its pipes, nor its
//! job, nor its app package.
//!
//! In a package (Claude Desktop is one) the observer would keep its files where only that package
//! sees them, and one started by another client would know nothing of the phone, not even how
//! whether the user paused it. Windows decides that by the policy the *parent* was started
//! with, so the shim can't start the observer outside: it starts [`OUTSIDE`] with that policy,
//! and that starts the observer.

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;

use pipe::win::{Owned, wide};
use winbase::package;
use windows::Win32::Foundation::WAIT_OBJECT_0;
use windows::Win32::System::Threading::*;
use windows::core::{PCWSTR, PWSTR};

/// The step in between.
pub const OUTSIDE: &str = "start-outside";
/// Exit code of [`OUTSIDE`] and of the observer: still in the package, so nothing was started.
pub const STILL_INSIDE: i32 = 3;
/// PROCESS_CREATION_DESKTOP_APP_BREAKAWAY_ENABLE_PROCESS_TREE: children of the new process run
/// outside of the package, whatever policy its own parents had.
const CHILDREN_OUTSIDE: u32 = 1;
/// [`OUTSIDE`] only starts a process.
const HOP_MS: u32 = 15_000;

struct Child {
    process: Owned,
    thread: Owned,
}

/// Starts `iphone-mcp.exe observe`. Returns before it is ready.
pub fn observer() -> Result<(), String> {
    match package::identity() {
        None => start("observe", PROCESS_CREATION_FLAGS(0), None).map(drop).map_err(|e| e.to_string()),
        Some(p) => {
            tracing::info!("started by {p}: the background process starts outside of it");
            hopped(start(OUTSIDE, PROCESS_CREATION_FLAGS(0), Some(CHILDREN_OUTSIDE)).map(|c| ended(&c)).map_err(|e| e.to_string())?)
        }
    }
}

/// [`observer`], with an error that a call can end with.
pub fn ready() -> proto::Result<()> {
    observer().map_err(|e| proto::Error::new(proto::Code::ObserverUnavailable, format!("the background process could not start: {e}")))
}

fn ended(c: &Child) -> Option<i32> {
    let mut code = 0;
    // SAFETY: a live handle and a valid out pointer.
    unsafe { (WaitForSingleObject(c.process.0, HOP_MS) == WAIT_OBJECT_0 && GetExitCodeProcess(c.process.0, &mut code).is_ok()).then_some(code as i32) }
}

fn hopped(code: Option<i32>) -> Result<(), String> {
    match code {
        Some(0) => Ok(()),
        Some(STILL_INSIDE) => Err("the background process can't run inside the MCP client's app package, as it would lose sight of its own files. \
            Open a terminal, run `iphone-mcp start`, and try again while it runs"
            .into()),
        Some(c) => Err(format!("the background process did not start (step in between: {c})")),
        None => Err("the background process did not start in time".into()),
    }
}

/// [`OUTSIDE`]: runs in the package, and what it starts doesn't.
pub fn outside() -> i32 {
    let c = match start("observe", CREATE_SUSPENDED, None) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("iphone-mcp: {e}");
            return 1;
        }
    };
    let stays = still_inside(package::redirected().is_some(), package::identity_of(c.process.0).is_some());
    // SAFETY: our own child, not yet running, and its first thread.
    unsafe {
        if stays {
            let _ = TerminateProcess(c.process.0, STILL_INSIDE as u32);
            return STILL_INSIDE;
        }
        ResumeThread(c.thread.0);
    }
    0
}

/// A package that doesn't redirect AppData is no harm.
fn still_inside(we_are_redirected: bool, child_has_a_package: bool) -> bool {
    we_are_redirected && child_has_a_package
}

/// Not `std::process::Command`: it lets the child inherit our stdin and stdout, and the MCP
/// client would then wait for the observer to close them.
fn start(verb: &str, extra: PROCESS_CREATION_FLAGS, policy: Option<u32>) -> windows::core::Result<Child> {
    let exe = std::env::current_exe()?;
    let app: Vec<u16> = exe.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut line = wide(&format!("{} {verb}", winbase::elevate::quote_arg(&exe.to_string_lossy())));
    // not the client's project folder, which would stay in use
    let dir = wide(&winbase::setup::sys::system_root().to_string_lossy());
    let list = policy.map(Policy::new).transpose()?;
    let mut base = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_UNICODE_ENVIRONMENT | extra;
    let mut si = STARTUPINFOEXW::default();
    si.StartupInfo.cb = size_of::<STARTUPINFOW>() as u32;
    if let Some(l) = &list {
        si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        si.lpAttributeList = l.list();
        base |= EXTENDED_STARTUPINFO_PRESENT;
    }
    let mut start = |flags| {
        let mut pi = PROCESS_INFORMATION::default();
        // SAFETY: every string is terminated and outlives the call, as does the attribute list; no handle is
        // inherited. The startup info is read up to `cb`.
        unsafe { CreateProcessW(PCWSTR(app.as_ptr()), Some(PWSTR(line.as_mut_ptr())), None, None, false, flags, None, PCWSTR(dir.as_ptr()), (&raw const si).cast::<STARTUPINFOW>(), &mut pi) }?;
        windows::core::Result::Ok(Child { process: Owned(pi.hProcess), thread: Owned(pi.hThread) })
    };
    // some clients put their servers in a job that dies with them; not every job lets go
    start(base | CREATE_BREAKAWAY_FROM_JOB).or_else(|_| start(base))
}

/// An attribute list with only PROC_THREAD_ATTRIBUTE_DESKTOP_APP_POLICY.
struct Policy {
    room: Vec<usize>,
    /// Has to stay where it is as long as the list.
    value: Box<u32>,
}

impl Policy {
    fn new(value: u32) -> windows::core::Result<Policy> {
        let mut size = 0;
        // SAFETY: a size query, then a buffer of that size, aligned for pointers. The value is on the heap and
        // lives as long as the list.
        unsafe {
            let _ = InitializeProcThreadAttributeList(None, 1, None, &mut size);
            let mut room = vec![0usize; size.div_ceil(size_of::<usize>()).max(1)];
            let list = LPPROC_THREAD_ATTRIBUTE_LIST(room.as_mut_ptr().cast());
            InitializeProcThreadAttributeList(Some(list), 1, None, &mut size)?;
            // from here on `drop` deletes it
            let p = Policy { room, value: Box::new(value) };
            UpdateProcThreadAttribute(p.list(), 0, PROC_THREAD_ATTRIBUTE_DESKTOP_APP_POLICY as usize, Some((&raw const *p.value).cast::<c_void>()), size_of::<u32>(), None, None)?;
            Ok(p)
        }
    }

    fn list(&self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        LPPROC_THREAD_ATTRIBUTE_LIST(self.room.as_ptr().cast_mut().cast())
    }
}

impl Drop for Policy {
    fn drop(&mut self) {
        // SAFETY: initialised in `new`, deleted only here.
        unsafe { DeleteProcThreadAttributeList(self.list()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_private_appdata_is_a_reason_to_stop() {
        assert!(still_inside(true, true));
        for ok in [(false, false), (false, true), (true, false)] {
            assert!(!still_inside(ok.0, ok.1));
        }
    }

    #[test]
    fn what_the_step_in_between_says() {
        assert!(hopped(Some(0)).is_ok());
        assert!(hopped(Some(STILL_INSIDE)).unwrap_err().contains("terminal"));
        assert!(hopped(Some(1)).is_err() && hopped(None).is_err());
    }

    #[test]
    fn the_attribute_list_is_accepted() {
        assert!(!Policy::new(CHILDREN_OUTSIDE).unwrap().list().is_invalid());
    }
}
