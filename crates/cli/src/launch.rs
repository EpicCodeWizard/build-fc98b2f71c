//! Starting the observer so that nothing ties it to the MCP client: neither its pipes, nor its
//! job, nor its app package.
//!
//! In a package (Claude Desktop is one) the observer would keep its files where only that package
//! sees them, and one started by another client would know nothing of the phone, not even how
//! whether the user paused it. Windows decides that by the policy the *parent* was started
//! with, so the shim can't start the observer outside: it starts [`OUTSIDE`] with that policy,
//! and that starts the observer.
//!
//! Nor may it have the client's rights: every program of the user can talk to the observer, and one that runs as
//! administrator would do for them what only administrators may. From an elevated client it starts as a child of the
//! user's shell, whose rights it then has.

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;

use pipe::win::{Owned, wide};
use winbase::package;
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId};
use windows::core::{PCWSTR, PWSTR};

/// The step in between.
pub const OUTSIDE: &str = "start-outside";
/// Exit code of [`OUTSIDE`] and of the observer: still in the package, so nothing was started.
pub const STILL_INSIDE: i32 = 3;
/// PROCESS_CREATION_DESKTOP_APP_BREAKAWAY_ENABLE_PROCESS_TREE: children of the new process run
/// outside of the package, whatever policy its own parents had.
const CHILDREN_OUTSIDE: u32 = 1;
const ELEVATED: &str = "this program runs as administrator, and the background process must not, as every program of yours can talk to it. \
    Start the MCP client without \"Run as administrator\", or run `iphone-mcp start` in an ordinary terminal first";
const ELEVATED_LINK: &str = "this terminal runs as administrator, and remote access must not. Run the command in an ordinary terminal";
/// Exit code of the observer, or of the link to the relay, that was started elevated.
pub const TOO_MUCH: i32 = 4;
/// [`OUTSIDE`] only starts a process.
const HOP_MS: u32 = 15_000;

struct Child {
    process: Owned,
    thread: Owned,
}

/// Starts `iphone-mcp.exe observe`. Returns before it is ready.
pub fn observer() -> Result<(), String> {
    if winbase::elevate::above_the_user() {
        return below(shell(), "observe");
    }
    match package::identity() {
        None => start("observe", PROCESS_CREATION_FLAGS(0), None).map(drop).map_err(|e| e.to_string()),
        Some(p) => {
            tracing::info!("started by {p}: the background process starts outside of it");
            hopped(start(OUTSIDE, PROCESS_CREATION_FLAGS(0), Some(Attribute::Policy(CHILDREN_OUTSIDE))).map(|c| ended(&c)).map_err(|e| e.to_string())?)
        }
    }
}

/// Starts the process that holds the link to the relay. Only the user's own command does, from outside of any package.
/// What the internet talks to never runs as administrator.
pub fn remote_link() -> Result<(), String> {
    remote_link_from(winbase::elevate::above_the_user(), shell)
}

fn remote_link_from(above: bool, shell: impl FnOnce() -> Option<Owned>) -> Result<(), String> {
    if above {
        return below(shell(), crate::remote::VERB).map_err(|_| ELEVATED_LINK.into());
    }
    start(crate::remote::VERB, PROCESS_CREATION_FLAGS(0), None).map(drop).map_err(|e| e.to_string())
}

/// What the observer says when it finds itself elevated.
pub fn elevated() -> &'static str {
    ELEVATED
}

/// The user's desktop, which runs with the user's ordinary rights. None: there is none, or it is another account's, as
/// after a prompt that asked for an administrator's password.
fn shell() -> Option<Owned> {
    let mut pid = 0;
    // SAFETY: plain queries; the handle is owned at once.
    let p = unsafe {
        let w = GetShellWindow();
        if w.is_invalid() || GetWindowThreadProcessId(w, Some(&mut pid)) == 0 {
            return None;
        }
        Owned(OpenProcess(PROCESS_CREATE_PROCESS | PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?)
    };
    let same = pipe::win::logon_sid_of(p.0).is_ok_and(|s| pipe::win::logon_sid().is_ok_and(|me| me == s));
    same.then_some(p)
}

/// Starts `verb` as a child of `parent`, and lets it run only if it has no more rights than the user.
fn below(parent: Option<Owned>, verb: &str) -> Result<(), String> {
    let p = parent.ok_or(ELEVATED)?;
    let c = start(verb, CREATE_SUSPENDED, Some(Attribute::Parent(p.0))).map_err(|e| {
        tracing::warn!("the background process could not start below the shell: {e}");
        ELEVATED
    })?;
    // SAFETY: our own child, not yet running, and its first thread.
    unsafe {
        if winbase::elevate::process_above_the_user(c.process.0) != Some(false) {
            let _ = TerminateProcess(c.process.0, TOO_MUCH as u32);
            return Err(ELEVATED.into());
        }
        ResumeThread(c.thread.0);
    }
    Ok(())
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
fn start(verb: &str, extra: PROCESS_CREATION_FLAGS, attribute: Option<Attribute>) -> windows::core::Result<Child> {
    let exe = std::env::current_exe()?;
    let app: Vec<u16> = exe.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut line = wide(&format!("{} {verb}", winbase::elevate::quote_arg(&exe.to_string_lossy())));
    // not the client's project folder, which would stay in use
    let dir = wide(&winbase::setup::sys::system_root().to_string_lossy());
    let list = attribute.map(List::new).transpose()?;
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

#[derive(Clone, Copy)]
enum Attribute {
    /// PROC_THREAD_ATTRIBUTE_DESKTOP_APP_POLICY
    Policy(u32),
    /// PROC_THREAD_ATTRIBUTE_PARENT_PROCESS: whose rights and job the new process gets. Has to stay open meanwhile.
    Parent(HANDLE),
}

/// An attribute list with one attribute.
struct List {
    room: Vec<usize>,
    /// Has to stay where it is as long as the list.
    value: Box<usize>,
}

impl List {
    fn new(a: Attribute) -> windows::core::Result<List> {
        // the low bytes of a number come first
        let (kind, value, len) = match a {
            Attribute::Policy(p) => (PROC_THREAD_ATTRIBUTE_DESKTOP_APP_POLICY, p as usize, size_of::<u32>()),
            Attribute::Parent(h) => (PROC_THREAD_ATTRIBUTE_PARENT_PROCESS, h.0 as usize, size_of::<HANDLE>()),
        };
        let mut size = 0;
        // SAFETY: a size query, then a buffer of that size, aligned for pointers. The value is on the heap and
        // lives as long as the list.
        unsafe {
            let _ = InitializeProcThreadAttributeList(None, 1, None, &mut size);
            let mut room = vec![0usize; size.div_ceil(size_of::<usize>()).max(1)];
            let list = LPPROC_THREAD_ATTRIBUTE_LIST(room.as_mut_ptr().cast());
            InitializeProcThreadAttributeList(Some(list), 1, None, &mut size)?;
            // from here on `drop` deletes it
            let p = List { room, value: Box::new(value) };
            UpdateProcThreadAttribute(p.list(), 0, kind as usize, Some((&raw const *p.value).cast::<c_void>()), len, None, None)?;
            Ok(p)
        }
    }

    fn list(&self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        LPPROC_THREAD_ATTRIBUTE_LIST(self.room.as_ptr().cast_mut().cast())
    }
}

impl Drop for List {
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
        assert!(!List::new(Attribute::Policy(CHILDREN_OUTSIDE)).unwrap().list().is_invalid());
    }

    /// Without an elevated client: that a process can be made below the shell, and has the user's ordinary rights.
    #[test]
    fn below_the_shell_a_process_has_the_users_rights() {
        // a PC without a desktop, such as a build machine
        let Some(p) = shell() else { return };
        // this test program, asked for a test that doesn't exist
        let c = start("--exact no-such-test", CREATE_SUSPENDED | CREATE_NO_WINDOW, Some(Attribute::Parent(p.0))).unwrap();
        assert_eq!(winbase::elevate::process_above_the_user(c.process.0), Some(false));
        assert_eq!(pipe::win::logon_sid_of(c.process.0).unwrap(), pipe::win::logon_sid().unwrap());
        // SAFETY: our own child.
        unsafe { ResumeThread(c.thread.0) };
        assert_eq!(ended(&c), Some(0));
    }

    /// The same for what the internet talks to.
    #[test]
    fn the_link_to_the_relay_never_starts_as_administrator() {
        assert_eq!(remote_link_from(true, || None), Err(ELEVATED_LINK.to_string()));
    }

    #[test]
    fn without_a_shell_it_is_refused_in_plain_words() {
        let e = below(None, "observe").unwrap_err();
        assert!(e.contains("as administrator") && e.contains("`iphone-mcp start`"));
    }
}
